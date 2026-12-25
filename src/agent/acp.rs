//! An Agent Client Protocol (v1) client, for agents whose makers ship ACP as their official
//! integration: Antigravity (`agy acp`), OpenCode (`opencode acp`) and GitHub Copilot CLI
//! (`copilot --acp`). Molly advertises every client capability it serves — file reads and
//! writes, terminals, terminal sign-in and plan updates — and maps the session updates onto
//! the timeline: message and thought chunks, tool calls with diffs and live terminals, plans,
//! permission requests with the agent's own options, modes, config options, slash commands,
//! usage and titles. Sign-in always happens in the agent's own flow.

use std::collections::{HashMap, VecDeque};
use std::path::{Path, PathBuf};
use std::process::Command;

use serde_json::{Value, json};

use super::conn::{Cmd, Driver, Input, Io, Logged, Note};
use super::terminal::Terminals;
use super::{AgentEvent, SpawnConfig, ToolPatch, TurnConfig, diff};
use crate::state::Permission;
use crate::thread::{
    ApprovalOption, AuthMethod, Choice, Control, ControlKind, FieldKind, FileDiff, FormField, OptionKind, PlanEntry,
    PlanStatus, Prompt, SlashCommand, TerminalLogin, ToolState, Usage,
};

pub const PROTOCOL_VERSION: u64 = 1;
const MODE_ID: &str = "__mode";
pub(super) const MODEL_ID: &str = "__model";
/// JSON-RPC's answer to a request the client cancelled with `$/cancel_request`.
const REQUEST_CANCELLED: i64 = -32800;
/// How long a cancelled sign-in has to end before Molly ends the agent instead.
const CANCEL_GRACE: std::time::Duration = std::time::Duration::from_secs(3);

/// The tool Molly's own guard names when an agent wants to run a command in another folder.
pub(crate) const OUTSIDE_COMMAND: &str = "Run a command outside this chat’s folder";

struct Callback {
    id: Value,
    method: String,
    params: Value,
    path: PathBuf,
}

/// A change the person was asked about: where the file really is, and all it would hold afterwards.
struct SeenWrite {
    path: PathBuf,
    text: String,
}

/// What each file a permission changes would hold, for [`Acp::already_allowed`]. Agents send the
/// whole file or only the lines that change; a change that doesn't fit the file as it is now
/// leaves nothing certain, so it isn't one.
fn seen_writes(call: &Value, cwd: &str) -> Vec<SeenWrite> {
    call["content"]
        .as_array()
        .into_iter()
        .flatten()
        .filter(|c| c["type"] == "diff")
        .filter_map(|c| {
            let path = Path::new(cwd).join(c["path"].as_str()?);
            if crate::other_computers::outside(&path, Some(cwd.as_ref())) {
                return None;
            }
            let path = callback_path(&path, true).ok()?;
            let (old, new) = (c["oldText"].as_str().unwrap_or(""), c["newText"].as_str()?);
            let now = text_at(&path)?;
            let text = if now.trim_end() == old.trim_end() {
                new.to_owned()
            } else if !old.is_empty() && now.matches(old).count() == 1 {
                now.replacen(old, new, 1)
            } else {
                return None;
            };
            Some(SeenWrite { path, text })
        })
        .collect()
}

/// The text in a file, empty where there is none yet. `None` for what isn't a plain text file of a
/// size worth showing: reading a pipe would never end.
fn text_at(path: &Path) -> Option<String> {
    match path.metadata() {
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Some(String::new()),
        Ok(meta) if meta.is_file() && meta.len() <= 2_000_000 => std::fs::read_to_string(path).ok(),
        _ => None,
    }
}

fn callback_path(path: &Path, create: bool) -> std::io::Result<PathBuf> {
    match path.canonicalize() {
        Err(err)
            if create
                && err.kind() == std::io::ErrorKind::NotFound
                && path.symlink_metadata().is_err_and(|e| e.kind() == std::io::ErrorKind::NotFound) =>
        {
            let (Some(parent), Some(name)) = (path.parent(), path.file_name()) else { return Err(err) };
            Ok(callback_path(parent, true)?.join(name))
        }
        result => result,
    }
}

/// The commands an ACP agent lists (`available_commands_update`, or `session/new`'s own).
pub(crate) fn slash_commands(list: &serde_json::Value) -> Vec<SlashCommand> {
    list.as_array()
        .into_iter()
        .flatten()
        .filter_map(|c| {
            Some(SlashCommand {
                name: c["name"].as_str()?.to_owned(),
                description: c["description"].as_str().unwrap_or("").to_owned(),
                hint: c["input"]["hint"].as_str().unwrap_or("").to_owned(),
            })
        })
        .collect()
}

pub fn command(bin: &Path, args: &[&str], cfg: &SpawnConfig) -> Command {
    let mut cmd = crate::desktop::command(bin);
    cmd.args(args).current_dir(&cfg.cwd);
    cmd
}

#[derive(Debug, Clone, Copy, PartialEq)]
enum Phase {
    Initializing,
    Opening,
    Ready,
    /// The agent wants the user signed in before it opens a session.
    NeedsSignIn,
    Failed,
}

#[derive(Debug)]
enum Pending {
    Initialize,
    Authenticate,
    /// The sign-in the agent already holds, before the first session.
    SavedSignIn,
    Open {
        kind: &'static str,
    },
    Prompt,
    SetConfig {
        model: Option<(String, String)>,
        turn_setting: bool,
    },
    SetModel {
        id: String,
        value: String,
    },
    /// `session/close`: the chat's session is ending.
    Close,
    Other,
}

pub struct Acp {
    provider: &'static str,
    cwd: String,
    path_env: Option<String>,
    resume: Option<String>,
    /// MCP servers to open sessions with.
    mcp: Vec<crate::mcp::McpServer>,
    /// The user heard which servers this agent can't take.
    mcp_told: bool,
    first: TurnConfig,
    /// The message being streamed, where the agent names them.
    message: Option<String>,
    next_id: u64,
    pending: HashMap<u64, Pending>,
    checkout: Option<PathBuf>,
    callback_full_access: bool,
    callbacks: HashMap<String, Callback>,
    /// What each open permission would write, with the answers that allow it.
    would_write: HashMap<String, (Vec<String>, Vec<SeenWrite>)>,
    /// Writes the person allowed this turn that the agent hasn't asked Molly to make yet.
    may_write: Vec<SeenWrite>,
    phase: Phase,
    caps: Value,
    auth: Vec<AuthMethod>,
    session: Option<String>,
    prompting: bool,
    queue: VecDeque<Prompt>,
    seq: u64,
    stopping: bool,
    /// The usage limit that stopped the prompt, as the agent's log said it.
    limited: Option<String>,
    /// `session/load` replays the conversation Molly already shows; skip it.
    replaying: bool,
    permissions: HashMap<String, Value>,
    /// Open forms (elicitations): card key → JSON-RPC id, and the elicitation id a page form
    /// completes with.
    forms: HashMap<String, (Value, Option<String>)>,
    /// The questions each of OpenCode's forms asks, by card key.
    asking: HashMap<String, Vec<FormField>>,
    terminals: Terminals,
    /// Terminal id → the tool call that shows it.
    terminal_tools: HashMap<String, String>,
    controls: Vec<Control>,
    next_controls: VecDeque<(String, String)>,
    /// A sign-in picked before the agent finished starting; sent once it has.
    pending_auth: Option<String>,
    /// An API key is set for this agent.
    key: bool,
    /// The `authenticate` request still waiting on the agent (it waits on the browser).
    auth_request: Option<u64>,
    /// A terminal sign-in the user hasn't given up on.
    login_waiting: bool,
    /// Why `initialize` failed, once it has.
    start_error: Option<String>,
    /// Makes approval ids unique across sessions (they key cards in the timeline).
    nonce: String,
    /// What each tool call is (name, summary), for permission requests that only name its id.
    calls: HashMap<String, (String, String)>,
    /// Each open tool call's latest arguments, for its permission card.
    inputs: HashMap<String, Value>,
    /// The controls saved with the chat, applied once the session opens.
    saved: Vec<Control>,
    /// A model is being picked: the chat's level is chosen again once its own levels are known.
    effort_follows: bool,
}

impl Acp {
    pub fn new(provider: &'static str, cfg: &SpawnConfig, path_env: Option<String>, hub: u64) -> Acp {
        Acp {
            provider,
            cwd: cfg.cwd.clone(),
            path_env,
            resume: cfg.resume.clone(),
            mcp: cfg.mcp.clone(),
            mcp_told: false,
            first: cfg.turn.clone(),
            message: None,
            next_id: 1,
            pending: HashMap::new(),
            checkout: Path::new(&cfg.cwd).canonicalize().ok(),
            callback_full_access: cfg.turn.permission == Permission::FullAccess && !cfg.turn.plan,
            callbacks: HashMap::new(),
            would_write: HashMap::new(),
            may_write: Vec::new(),
            phase: Phase::Initializing,
            caps: Value::Null,
            auth: Vec::new(),
            session: None,
            prompting: false,
            queue: VecDeque::new(),
            seq: 0,
            stopping: false,
            limited: None,
            replaying: false,
            permissions: HashMap::new(),
            forms: HashMap::new(),
            asking: HashMap::new(),
            terminals: Terminals::new(hub),
            terminal_tools: HashMap::new(),
            controls: Vec::new(),
            next_controls: VecDeque::new(),
            pending_auth: None,
            key: false,
            auth_request: None,
            login_waiting: false,
            start_error: None,
            nonce: super::nonce(),
            calls: HashMap::new(),
            inputs: HashMap::new(),
            saved: cfg.saved_controls.clone(),
            effort_follows: false,
        }
    }

    pub fn with_key(self, key: bool) -> Acp {
        Acp { key, ..self }
    }

    /// As if a prompt were running (driver tests).
    #[cfg(all(test, unix))]
    pub fn prompting_for_test(&mut self) {
        self.prompting = true;
    }

    fn request(&mut self, io: &Io, method: &str, params: Value, what: Pending) -> u64 {
        let id = self.next_id;
        self.next_id += 1;
        self.pending.insert(id, what);
        io.send(&json!({ "id": id, "jsonrpc": "2.0", "method": method, "params": params }));
        id
    }

    fn notify(io: &Io, method: &str, params: Value) {
        io.send(&json!({ "jsonrpc": "2.0", "method": method, "params": params }));
    }

    fn reply(io: &Io, id: &Value, result: Value) {
        io.send(&json!({ "jsonrpc": "2.0", "id": id, "result": result }));
    }

    fn reply_error(io: &Io, id: &Value, code: i64, message: &str) {
        io.send(&json!({ "jsonrpc": "2.0", "id": id, "error": { "code": code, "message": message } }));
    }

    fn name(&self) -> &'static str {
        super::provider_name(self.provider)
    }

    /// The user's MCP servers as this agent can take them; a note names any it can't.
    fn mcp_servers(&mut self, io: &Io) -> Value {
        let caps = &self.caps["mcpCapabilities"];
        let (http, sse) = (caps["http"].as_bool() == Some(true), caps["sse"].as_bool() == Some(true));
        let mut skipped = Vec::new();
        let list: Vec<Value> = self
            .mcp
            .iter()
            .filter_map(|s| {
                let entry = s.acp_entry(http, sse);
                if entry.is_none() {
                    skipped.push(s.name.clone());
                }
                entry
            })
            .collect();
        if !skipped.is_empty() && !std::mem::replace(&mut self.mcp_told, true) {
            io.emit(AgentEvent::Notice {
                text: format!(
                    "{} can't reach {} over the web, so this chat runs without {}.",
                    self.name(),
                    skipped.join(", "),
                    if skipped.len() == 1 { "it" } else { "them" }
                ),
                error: false,
            });
        }
        Value::Array(list)
    }

    /// Opens the first session, or starts the sign-in picked while the agent was starting.
    fn first_session(&mut self, io: &Io) {
        if let Some(method_id) = self.pending_auth.take() {
            self.phase = Phase::NeedsSignIn;
            self.send_authenticate(io, method_id);
        } else {
            self.open_session(io);
        }
    }

    fn open_session(&mut self, io: &Io) {
        self.cancel_callbacks(io);
        self.session = None;
        self.terminals.release_all();
        self.terminal_tools.clear();
        self.phase = Phase::Opening;
        self.effort_follows = false;
        let base = json!({ "cwd": self.cwd, "mcpServers": self.mcp_servers(io) });
        let session_caps = &self.caps["sessionCapabilities"];
        match self.resume.clone() {
            Some(id) if session_caps["resume"].is_object() => {
                let mut p = base;
                p["sessionId"] = json!(id);
                self.request(io, "session/resume", p, Pending::Open { kind: "resume" });
            }
            Some(id) if self.caps["loadSession"].as_bool() == Some(true) => {
                let mut p = base;
                p["sessionId"] = json!(id);
                self.replaying = true;
                self.request(io, "session/load", p, Pending::Open { kind: "load" });
            }
            Some(_) => self.lose_session(io),
            None => {
                self.request(io, "session/new", base, Pending::Open { kind: "new" });
            }
        }
    }

    /// The saved session won't open: Molly starts again with what it has of the conversation.
    fn lose_session(&mut self, io: &Io) {
        self.phase = Phase::Failed;
        io.emit(AgentEvent::ResumeLost { prompts: self.queue.drain(..).collect() });
    }

    fn send_prompt(&mut self, io: &Io, prompt: Prompt) {
        let Some(sid) = self.session.clone() else {
            return;
        };
        self.prompting = true;
        let (permission, plan) = prompt.access.unwrap_or((self.first.permission, self.first.plan));
        // Full access waives path approval, not session ownership. A working directory
        // check governs where a terminal starts; it does not sandbox the command.
        self.callback_full_access = permission == Permission::FullAccess && !plan;
        let blocks = prompt_blocks(&prompt, self.caps["promptCapabilities"]["image"].as_bool() == Some(true));
        self.request(io, "session/prompt", json!({ "sessionId": sid, "prompt": blocks }), Pending::Prompt);
    }

    /// Full access answers for the person, until they pick a stricter one of the agent's own modes.
    fn waives_approval(&self) -> bool {
        self.callback_full_access
            && (super::composer_drives_mode(self.provider)
                || self.controls.iter().find(|c| c.kind == ControlKind::Mode).is_none_or(|mode| {
                    Self::permission_mode(&mode.choices, Permission::FullAccess, false)
                        .is_none_or(|full| full == mode.current)
                }))
    }

    /// `authenticate`, once the agent has answered `initialize`.
    fn authenticate(&mut self, io: &Io, method_id: String) {
        if self.phase == Phase::Initializing {
            self.pending_auth = Some(method_id);
        } else {
            self.send_authenticate(io, method_id);
        }
    }

    /// A new sign-in replaces one still waiting (a second click, or another method), so the
    /// agent never runs two browser sign-ins at once.
    fn send_authenticate(&mut self, io: &Io, method_id: String) {
        if let Some(old) = self.auth_request.take() {
            Self::notify(io, "$/cancel_request", json!({ "requestId": old }));
        }
        self.auth_request =
            Some(self.request(io, "authenticate", json!({ "methodId": method_id }), Pending::Authenticate));
    }

    /// The user gave up on the sign-in: the agent is asked to drop it, and if it hasn't within
    /// `CANCEL_GRACE`, Molly ends the agent so the next try starts clean.
    fn cancel_sign_in(&mut self, io: &Io) {
        self.pending_auth = None;
        self.login_waiting = false;
        if let Some(id) = self.auth_request {
            Self::notify(io, "$/cancel_request", json!({ "requestId": id }));
            let inbox = io.inbox();
            std::thread::spawn(move || {
                std::thread::sleep(CANCEL_GRACE);
                let _ = inbox.send(Input::Note(Note::CancelGrace(id)));
            });
        }
    }

    /// Sign-in finished: open the session and send any prompts that haven't reached it yet.
    fn signed_in(&mut self, io: &Io) {
        io.emit(AgentEvent::SignedIn);
        if self.phase != Phase::NeedsSignIn {
            return;
        }
        if !self.queue.is_empty() {
            io.emit(AgentEvent::Working);
        }
        self.open_session(io);
    }

    /// Waits on a helper thread for a terminal sign-in's exit code.
    fn await_login(io: &Io, method_id: String, status: std::path::PathBuf, confirm: bool) {
        let inbox = io.inbox();
        std::thread::spawn(move || {
            if let Some(code) = super::own_login::ended(&status) {
                let _ = inbox.send(Input::Note(Note::Login { method_id, code, confirm }));
            }
        });
    }

    fn next_or_idle(&mut self, io: &Io) {
        if !self.queue.is_empty() {
            self.pump_prompt(io);
        } else {
            self.stopping = false;
            io.emit(AgentEvent::Idle { through: self.seq });
        }
    }

    fn pump_prompt(&mut self, io: &Io) {
        if self.phase != Phase::Ready
            || self.prompting
            || self.queue.is_empty()
            || self
                .pending
                .values()
                .any(|p| matches!(p, Pending::SetModel { .. } | Pending::SetConfig { turn_setting: true, .. }))
        {
            return;
        }
        while let Some((id, value)) = self.next_controls.pop_front() {
            if let Some(c) = self.controls.iter().find(|c| c.id == id) {
                let turn_setting = matches!(c.kind, ControlKind::Model | ControlKind::Effort);
                self.set_control(io, &id, &value);
                if turn_setting {
                    return;
                }
            }
        }
        if let Some(prompt) = self.queue.pop_front() {
            self.send_prompt(io, prompt);
        }
    }

    /// Ends every queued prompt without running it (the session couldn't open).
    fn fail_queue(&mut self, io: &Io, error: Option<String>) {
        let had = !self.queue.is_empty();
        self.queue.clear();
        if had {
            io.emit(AgentEvent::TurnDone { error, stopped: false });
        }
        io.emit(AgentEvent::Idle { through: self.seq });
    }

    fn emit_controls(&self, io: &Io) {
        io.emit(AgentEvent::Controls(self.controls.clone()));
    }

    fn apply_chat_model(&mut self, io: &Io) -> bool {
        if let Some(want) = self.first.model.clone()
            && let Some(live) = self.controls.iter().find(|c| c.kind == ControlKind::Model)
            && live.current != want
            && live.choices.iter().any(|ch| ch.value == want)
        {
            let id = live.id.clone();
            self.set_control(io, &id, &want);
            return true;
        }
        false
    }

    /// Puts the model at the level the chat was asked to think at, or its nearest one.
    fn apply_effort(&mut self, io: &Io) {
        let Some(level) = self.controls.iter().find(|c| c.kind == ControlKind::Effort) else {
            return;
        };
        let want = self.first.effort.as_str();
        if want.is_empty() {
            return;
        }
        let ranked: Vec<String> = level
            .choices
            .iter()
            .filter(|c| !c.value.eq_ignore_ascii_case("default"))
            .map(|c| c.value.clone())
            .collect();
        let pick = level
            .choices
            .iter()
            .find(|c| c.value.eq_ignore_ascii_case(want))
            .map(|c| c.value.clone())
            .or_else(|| super::models::nearest_effort(&ranked, want));
        if let Some(value) = pick.filter(|v| *v != level.current) {
            let id = level.id.clone();
            self.set_control(io, &id, &value);
        }
    }

    fn set_control(&mut self, io: &Io, id: &str, value: &str) {
        let Some(sid) = self.session.clone() else {
            return;
        };
        let Some(c) = self.controls.iter_mut().find(|c| c.id == id) else {
            return;
        };
        let is_model = c.kind == ControlKind::Model;
        let turn_setting = is_model || c.kind == ControlKind::Effort;
        if !is_model {
            c.current = value.to_owned();
        }
        let boolean = c.boolean;
        // Another model starts at a level of its own.
        self.effort_follows |= is_model;
        match id {
            MODE_ID => {
                self.request(io, "session/set_mode", json!({ "sessionId": sid, "modeId": value }), Pending::Other);
            }
            MODEL_ID => {
                self.request(
                    io,
                    "session/set_model",
                    json!({ "sessionId": sid, "modelId": value }),
                    Pending::SetModel { id: id.to_owned(), value: value.to_owned() },
                );
            }
            _ => {
                let mut p = json!({ "sessionId": sid, "configId": id, "value": value });
                if boolean {
                    p["type"] = json!("boolean");
                    p["value"] = json!(value == "true");
                }
                let model = is_model.then(|| (id.to_owned(), value.to_owned()));
                self.request(io, "session/set_config_option", p, Pending::SetConfig { model, turn_setting });
            }
        }
        self.emit_controls(io);
    }

    /// The level this chat last had is the one it goes on with. Whether it had one.
    fn keep_saved_effort(&mut self) -> bool {
        let saved = self
            .saved
            .iter()
            .find(|c| c.kind == ControlKind::Effort && !c.current.is_empty())
            .map(|c| c.current.clone());
        let had = saved.is_some();
        if let Some(level) = saved {
            self.first.effort = level;
        }
        had
    }

    /// Starts the session in the composer's mode when the agent has a matching one.
    fn apply_first_settings(&mut self, io: &Io) {
        let t = self.first.clone();
        // A chat that already picked its own model or level keeps it: for ACP agents those
        // controls, not the composer's settings, are where the choice lives.
        let supported = |saved: &Control, controls: &[Control]| {
            controls
                .iter()
                .find(|l| l.id == saved.id)
                .is_some_and(|l| l.choices.iter().any(|ch| ch.value == saved.current))
        };
        let keeps_mode = self.saved.iter().any(|c| c.kind == ControlKind::Mode && supported(c, &self.controls));
        self.keep_saved_effort();
        if !keeps_mode && let Some(mode) = self.controls.iter().find(|c| c.kind == ControlKind::Mode) {
            let pick = if super::composer_drives_mode(self.provider) {
                Self::plan_or_work(&mode.choices, t.plan)
            } else {
                Self::permission_mode(&mode.choices, t.permission, t.plan)
            };
            if let Some(value) = pick.filter(|v| *v != mode.current) {
                let id = mode.id.clone();
                self.set_control(io, &id, &value);
            }
        }
        self.apply_chat_model(io);
        for c in self.saved.clone() {
            // The level waits for the model, whose levels replace the ones on offer now.
            if c.kind == ControlKind::Effort || c.kind == ControlKind::Model && t.model.is_some() {
                continue;
            }
            if !supported(&c, &self.controls) || self.controls.iter().any(|l| l.id == c.id && l.current == c.current) {
                continue;
            }
            let (id, value) = (c.id.clone(), c.current.clone());
            self.set_control(io, &id, &value);
        }
        if !self.effort_follows {
            self.apply_effort(io);
        }
        // The chat's menu shows the values the session now runs with, not the agent's defaults.
        self.emit_controls(io);
    }

    /// For an agent the composer's Chat/Plan toggle drives: its plan mode, or its first other one.
    pub fn plan_or_work(choices: &[Choice], plan: bool) -> Option<String> {
        let planning = |ch: &&Choice| {
            ["plan", "read-only", "readonly"]
                .iter()
                .any(|w| ch.value.to_lowercase().contains(w) || ch.name.to_lowercase().contains(w))
        };
        if plan { choices.iter().find(planning) } else { choices.iter().find(|ch| !planning(ch)) }
            .map(|ch| ch.value.clone())
    }

    /// Before a message, puts an agent the composer drives in Plan or out of it, as the toggle is.
    fn follow_composer_mode(&mut self, io: &Io, plan: bool) {
        let Some(mode) = self.controls.iter().find(|c| c.kind == ControlKind::Mode) else { return };
        if let Some(value) = Self::plan_or_work(&mode.choices, plan).filter(|v| *v != mode.current) {
            let id = mode.id.clone();
            self.set_control(io, &id, &value);
        }
    }

    /// The agent's own mode for a composer permission (and Chat/Plan): the first choice whose
    /// value or name says it. `None` leaves the agent's mode as it was.
    pub fn permission_mode(choices: &[Choice], permission: Permission, plan: bool) -> Option<String> {
        let want = |words: &[&str]| {
            choices
                .iter()
                .find(|ch| {
                    words.iter().any(|w| ch.value.to_lowercase().contains(w) || ch.name.to_lowercase().contains(w))
                })
                .map(|ch| ch.value.clone())
        };
        if plan {
            return want(&["plan", "read-only", "readonly"]);
        }
        // Beside an Agent mode, Ask only answers questions: Agent is the one that asks before it acts.
        if matches!(permission, Permission::Supervised | Permission::Auto)
            && choices.iter().any(|ch| ch.value.eq_ignore_ascii_case("ask"))
            && let Some(agent) = choices.iter().find(|ch| ch.value.eq_ignore_ascii_case("agent"))
        {
            return Some(agent.value.clone());
        }
        match permission {
            Permission::Supervised | Permission::Auto => want(&["manual", "ask", "supervised", "default"]),
            Permission::AcceptEdits => want(&["assisted", "accept", "auto-edit", "autoedit", "auto edit", "build"]),
            Permission::FullAccess => want(&[
                "allow all",
                "allow-all",
                "allowall",
                "yolo",
                "bypass",
                "full access",
                "full-access",
                "auto",
                "build",
            ]),
        }
    }

    /// Asks the agent to free the session (ACP `session/close`), then ends the connection.
    fn close_session(&mut self, io: &Io) {
        self.cancel_callbacks(io);
        let Some(sid) = self.session.take() else {
            let _ = io.inbox().send(Input::Eof);
            return;
        };
        if !self.caps["sessionCapabilities"]["close"].is_object() {
            let _ = io.inbox().send(Input::Eof);
            return;
        }
        self.request(io, "session/close", json!({ "sessionId": sid }), Pending::Close);
    }

    fn on_response(&mut self, id: u64, v: &Value, io: &Io) {
        let what = self.pending.remove(&id).unwrap_or(Pending::Other);
        let err = v.get("error").filter(|e| !e.is_null());
        let message = err.map(|e| e["message"].as_str().unwrap_or("The agent didn’t say what went wrong.").to_owned());
        let result = &v["result"];
        match what {
            Pending::Initialize => {
                let version = result["protocolVersion"].as_u64().unwrap_or(0);
                let failed = match message {
                    Some(m) => Some(m),
                    None if version != PROTOCOL_VERSION => Some(format!(
                        "this version doesn’t work with Molly (it uses ACP {version}, Molly uses {PROTOCOL_VERSION}). Update the agent or Molly"
                    )),
                    None => None,
                };
                if let Some(why) = failed {
                    // Molly ends this process; the next message starts a fresh one.
                    self.phase = Phase::Failed;
                    self.queue.clear();
                    self.start_error = Some(why.clone());
                    io.emit(AgentEvent::StartFailed { why });
                    return;
                }
                self.caps = result["agentCapabilities"].clone();
                self.auth = auth_methods(&result["authMethods"]);
                match saved_sign_in(self.provider, &result["authMethods"], self.key) {
                    Some(params) if self.pending_auth.is_none() => {
                        self.request(io, "authenticate", params, Pending::SavedSignIn);
                    }
                    _ => self.first_session(io),
                }
            }
            // One that no longer works shows when the session opens: the agent asks for another.
            Pending::SavedSignIn => self.first_session(io),
            Pending::Authenticate => {
                // A sign-in a newer one replaced ends quietly.
                if self.auth_request != Some(id) {
                    return;
                }
                self.auth_request = None;
                match (err, message) {
                    (Some(e), Some(m)) => {
                        let cancelled = e["code"].as_i64() == Some(REQUEST_CANCELLED);
                        io.emit(AgentEvent::SignInEnded {
                            error: (!cancelled).then(|| format!("Sign-in didn't finish: {m}")),
                        });
                    }
                    _ => self.signed_in(io),
                }
            }
            Pending::Open { kind } => {
                self.replaying = false;
                if let Some(e) = err {
                    let code = e["code"].as_i64().unwrap_or(0);
                    if code == -32000 {
                        // auth_required: offer the agent's own sign-in methods.
                        self.phase = Phase::NeedsSignIn;
                        io.emit(AgentEvent::SignIn(self.auth.clone()));
                        io.emit(AgentEvent::TurnDone { error: None, stopped: false });
                        io.emit(AgentEvent::Idle { through: self.seq });
                        return;
                    }
                    if kind != "new" {
                        return self.lose_session(io);
                    }
                    self.phase = Phase::Failed;
                    let m = message.unwrap_or_default();
                    self.fail_queue(io, Some(format!("{} couldn’t start a conversation: {m}", self.name())));
                    return;
                }
                let sid = result["sessionId"]
                    .as_str()
                    .filter(|id| !id.is_empty())
                    .map(str::to_owned)
                    .or_else(|| self.resume.clone().filter(|id| kind != "new" && !id.is_empty()));
                let Some(sid) = sid else {
                    self.phase = Phase::Failed;
                    self.fail_queue(io, Some(format!("{} didn’t open a conversation.", self.name())));
                    return;
                };
                self.session = Some(sid.clone());
                io.emit(AgentEvent::Session(sid));
                self.controls = controls(result);
                self.emit_controls(io);
                if kind == "new" {
                    self.apply_first_settings(io);
                } else {
                    // Picked while the agent wasn't running, so the session doesn't know yet.
                    let had = self.keep_saved_effort();
                    if !self.apply_chat_model(io) && had {
                        self.apply_effort(io);
                    }
                }
                self.phase = Phase::Ready;
                self.pump_prompt(io);
            }
            Pending::Prompt => {
                self.prompting = false;
                let limited = self.limited.take();
                self.cancel_callbacks(io);
                if self.provider == "opencode" && err.is_some_and(|e| had_begun(&e["data"]) || reset_midway(e)) {
                    io.emit(AgentEvent::Begun);
                }
                if err.is_some_and(|e| e["code"].as_i64() == Some(-32000)) {
                    // A dispatched prompt may already have produced side effects.
                    self.phase = Phase::NeedsSignIn;
                    self.queue.clear();
                    io.emit(AgentEvent::SignIn(self.auth.clone()));
                    let error = (!self.stopping).then(|| {
                        "Your sign-in ran out while the agent worked, and Molly won’t send your message again by itself. Sign in, look over any changes, then send it.".into()
                    });
                    io.emit(AgentEvent::TurnDone { error, stopped: self.stopping });
                    self.next_or_idle(io);
                    return;
                }
                // Molly ended it over the limit, whatever the agent calls that: OpenCode says `end_turn`.
                if let Some(why) = limited.filter(|_| !self.stopping) {
                    io.emit(AgentEvent::TurnDone { error: Some(format!("{why}.")), stopped: false });
                    self.next_or_idle(io);
                    return;
                }
                let stopped = self.stopping || result["stopReason"] == "cancelled";
                if !stopped && prompt_limit(err) {
                    // ACP has no limit field: only a message that clearly says so counts. OpenCode 2
                    // adds how long until it resets, and others say it in words.
                    let said = || err.and_then(|e| crate::limits::wait_in(e["message"].as_str()?)?.try_into().ok());
                    let wait = err.and_then(|e| e["data"]["retryAfterMs"].as_u64()).map(|ms| ms / 1000).or_else(said);
                    io.emit(AgentEvent::Limit {
                        resets_at: wait.map(|wait| (crate::clock::now().max(0) as u64).saturating_add(wait)),
                    });
                    io.emit(AgentEvent::TurnDone { error: None, stopped: false });
                    self.next_or_idle(io);
                    return;
                }
                let error = match (message, result["stopReason"].as_str()) {
                    (Some(m), _) => Some(m),
                    (None, Some("refusal")) => Some(format!("{} declined this request.", self.name())),
                    (None, Some("max_tokens")) => {
                        Some("The reply reached the model’s length limit. Ask the agent to go on.".to_owned())
                    }
                    (None, Some("max_turn_requests")) => {
                        Some("The agent reached its limit for one turn. Ask it to go on.".to_owned())
                    }
                    _ => None,
                };
                io.emit(AgentEvent::TurnDone { error: if stopped { None } else { error }, stopped });
                self.next_or_idle(io);
            }
            Pending::Close => {
                // The session is freed (or was already gone); the connection has nothing left.
                let _ = io.inbox().send(Input::Eof);
            }
            Pending::SetConfig { model, turn_setting } => {
                let has_options = result["configOptions"].is_array();
                if has_options {
                    let mut next = config_controls(&result["configOptions"]);
                    // Keep the mode and model controls that live outside config options.
                    next.extend(self.controls.iter().filter(|c| c.id == MODE_ID || c.id == MODEL_ID).cloned());
                    self.controls = next;
                }
                let selecting_model = model.is_some();
                if message.is_none()
                    && let Some((id, value)) = model
                    && let Some(c) = self.controls.iter_mut().find(|c| c.id == id)
                {
                    if !has_options {
                        c.current = value;
                    }
                    io.emit(AgentEvent::ModelSelected(c.current.clone()));
                }
                if has_options || selecting_model && message.is_none() {
                    self.emit_controls(io);
                }
                if selecting_model && std::mem::take(&mut self.effort_follows) {
                    self.apply_effort(io);
                }
                if let Some(m) = message {
                    io.emit(AgentEvent::Notice { text: m, error: true });
                }
                if turn_setting {
                    self.pump_prompt(io);
                }
            }
            Pending::SetModel { id, value } => {
                if let Some(m) = message {
                    io.emit(AgentEvent::Notice { text: m, error: true });
                } else if let Some(c) = self.controls.iter_mut().find(|c| c.id == id) {
                    c.current = value;
                    io.emit(AgentEvent::ModelSelected(c.current.clone()));
                    self.emit_controls(io);
                }
                if std::mem::take(&mut self.effort_follows) {
                    self.apply_effort(io);
                }
                self.pump_prompt(io);
            }
            Pending::Other => {
                if let Some(m) = message {
                    io.emit(AgentEvent::Notice { text: m, error: true });
                }
            }
        }
    }

    /// Whether the person just allowed this very write when the agent asked for it, so Molly's own
    /// guard needn't ask again. Each yes counts for one write of what it showed.
    fn already_allowed(&mut self, method: &str, path: &Path, params: &Value) -> bool {
        if method != "fs/write_text_file" {
            return false;
        }
        let text = params["content"].as_str().unwrap_or("");
        let found = self.may_write.iter().position(|w| w.path == path && w.text.trim_end() == text.trim_end());
        found.map(|at| self.may_write.swap_remove(at)).is_some()
    }

    /// The turn is over: nothing it asked for is still wanted, and nothing allowed in it carries on.
    fn cancel_callbacks(&mut self, io: &Io) {
        self.would_write.clear();
        self.may_write.clear();
        for (key, call) in self.callbacks.drain() {
            Self::reply_error(io, &call.id, REQUEST_CANCELLED, "Request cancelled");
            io.emit(AgentEvent::ApprovalGone { request_id: key });
        }
    }

    fn owns_callback(&self, p: &Value) -> bool {
        let session = p["sessionId"].as_str();
        session.is_some()
            && (session == self.session.as_deref()
                || self.phase == Phase::Opening
                    && session == self.resume.as_deref()
                    && self.pending.values().any(|p| matches!(p, Pending::Open { kind: "load" | "resume" })))
    }

    fn on_request(&mut self, id: &Value, method: &str, p: &Value, io: &Io) {
        if method.starts_with("fs/") || method.starts_with("terminal/") {
            if !self.owns_callback(p) || self.stopping {
                Self::reply_error(io, id, -32602, "Callback does not belong to the active session.");
                return;
            }
            let (field, operation) = match method {
                "fs/read_text_file" => ("path", "Read"),
                "fs/write_text_file" => ("path", "Write"),
                "terminal/create" => ("cwd", OUTSIDE_COMMAND),
                _ => return self.serve_request(id, method, p, io),
            };
            let Some(root) = self.checkout.as_deref() else {
                Self::reply_error(io, id, -32602, "Session checkout is unavailable.");
                return;
            };
            let raw = p[field].as_str().or_else(|| (field == "cwd" && p[field].is_null()).then_some(self.cwd.as_str()));
            let Some(raw) = raw.filter(|path| !path.is_empty()) else {
                Self::reply_error(io, id, -32602, "Callback path is missing.");
                return;
            };
            let path = root.join(raw);
            if !self.waives_approval() && crate::other_computers::outside(&path, Some(self.cwd.as_ref())) {
                Self::reply_error(
                    io,
                    id,
                    -32002,
                    "Callback path is on another computer, outside the session's folder.",
                );
                return;
            }
            let Ok(path) = callback_path(&path, method == "fs/write_text_file") else {
                Self::reply_error(io, id, -32002, "Callback path could not be resolved.");
                return;
            };
            let Some(path_text) = path.to_str() else {
                Self::reply_error(io, id, -32602, "Callback path is not valid UTF-8.");
                return;
            };
            let mut params = p.clone();
            params[field] = json!(path_text);
            if path.starts_with(root) || self.waives_approval() || self.already_allowed(method, &path, &params) {
                self.serve_request(id, method, &params, io);
                return;
            }
            let key = format!("acp-path-{}-{id}", self.nonce);
            if self.callbacks.contains_key(&key) {
                return;
            }
            io.emit(AgentEvent::Approval {
                request_id: key.clone(),
                tool: operation.into(),
                summary: path_text.to_owned(),
                detail: if field == "cwd" {
                    let args = params["args"].as_array().into_iter().flatten().filter_map(Value::as_str);
                    std::iter::once(params["command"].as_str().unwrap_or("")).chain(args).collect::<Vec<_>>().join(" ")
                } else {
                    String::new()
                },
                diffs: if method == "fs/write_text_file" {
                    written(path_text, params["content"].as_str().unwrap_or(""))
                } else {
                    Vec::new()
                },
                options: vec![
                    ApprovalOption::new("allow", "", OptionKind::AllowOnce),
                    ApprovalOption::new("deny", "", OptionKind::RejectOnce),
                ],
            });
            self.callbacks.insert(key, Callback { id: id.clone(), method: method.into(), params, path });
            return;
        }
        self.serve_request(id, method, p, io);
    }

    fn serve_request(&mut self, id: &Value, method: &str, p: &Value, io: &Io) {
        match method {
            "session/request_permission" => {
                let key = format!("acp-{}-{id}", self.nonce);
                let call = &p["toolCall"];
                let folders = outside(call);
                let changes = diffs(call, &self.cwd);
                let (tool, summary) = if folders.is_empty() {
                    let (tool, summary) = self.call_label(call);
                    // Some agents title a change "Edit notes.txt", which the question says itself.
                    match changes.as_slice() {
                        [one] if matches!(tool.as_str(), "Edit" | "Write") => (tool, one.path.clone()),
                        _ => (tool, summary),
                    }
                } else {
                    ("Folder".to_owned(), folders.iter().map(|f| super::tilde(f)).collect::<Vec<_>>().join(" and "))
                };
                self.on_tool(call, io);
                let options: Vec<ApprovalOption> = p["options"]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .filter_map(|o| {
                        let kind = match o["kind"].as_str()? {
                            "allow_once" => OptionKind::AllowOnce,
                            "allow_always" => OptionKind::AllowAlways,
                            "reject_always" => OptionKind::RejectAlways,
                            _ => OptionKind::RejectOnce,
                        };
                        let mut option =
                            ApprovalOption::new(o["optionId"].as_str()?, o["name"].as_str().unwrap_or(""), kind);
                        if kind == OptionKind::AllowAlways && self.provider == "opencode" {
                            option.rule = Some(opencode_rule(&tool, call));
                        }
                        Some(option)
                    })
                    .collect();
                if self.waives_approval() {
                    // Once, not always: the agent would keep a rule after Full access is turned off.
                    if let Some(opt) = options
                        .iter()
                        .find(|o| o.kind == OptionKind::AllowOnce)
                        .or_else(|| options.iter().find(|o| o.kind == OptionKind::AllowAlways))
                    {
                        Self::reply(io, id, json!({ "outcome": { "outcome": "selected", "optionId": opt.id } }));
                        return;
                    }
                }
                let mut detail = if tool == "Folder" { wanted(call) } else { raw_detail(call) };
                // Agents often send the arguments only with the call itself.
                if tool != "Folder"
                    && detail.is_empty()
                    && changes.is_empty()
                    && let Some(input) = call["toolCallId"].as_str().and_then(|id| self.inputs.get(id))
                {
                    detail = raw_detail(&json!({ "rawInput": input }));
                }
                let writes = seen_writes(call, &self.cwd);
                if !writes.is_empty() {
                    let allows = options.iter().filter(|o| o.kind.allows()).map(|o| o.id.clone()).collect();
                    self.would_write.insert(key.clone(), (allows, writes));
                }
                io.emit(AgentEvent::Approval {
                    request_id: key.clone(),
                    tool,
                    summary,
                    detail,
                    diffs: changes,
                    options,
                });
                self.permissions.insert(key, id.clone());
            }
            "fs/read_text_file" => {
                let path = p["path"].as_str().unwrap_or("");
                match std::fs::read_to_string(path) {
                    Ok(content) => {
                        let line = p["line"].as_u64().map(|l| l.max(1) as usize);
                        let limit = p["limit"].as_u64().map(|l| l as usize);
                        let content = if line.is_some() || limit.is_some() {
                            let start = line.unwrap_or(1) - 1;
                            // Keep each line's own ending so a read-modify-write round trip is exact.
                            content.split_inclusive('\n').skip(start).take(limit.unwrap_or(usize::MAX)).collect()
                        } else {
                            content
                        };
                        Self::reply(io, id, json!({ "content": content }));
                    }
                    Err(e) => Self::reply_error(io, id, -32002, &format!("Couldn't read {path}: {e}")),
                }
            }
            "fs/write_text_file" => {
                let path = p["path"].as_str().unwrap_or("");
                let content = p["content"].as_str().unwrap_or("");
                let written = Path::new(path)
                    .parent()
                    .map_or(Ok(()), std::fs::create_dir_all)
                    .and_then(|_| crate::whole_file::write(Path::new(path), content.as_bytes()));
                match written {
                    Ok(()) => Self::reply(io, id, json!({})),
                    Err(e) => Self::reply_error(io, id, -32603, &format!("Couldn't write {path}: {e}")),
                }
            }
            "terminal/create" => match self.terminals.create(p, &self.cwd, self.path_env.as_deref(), io.inbox()) {
                Ok(tid) => Self::reply(io, id, json!({ "terminalId": tid })),
                Err(e) => Self::reply_error(io, id, -32603, &e),
            },
            "terminal/output" => match self.terminals.output(p["terminalId"].as_str().unwrap_or("")) {
                Some(out) => Self::reply(io, id, out),
                None => Self::reply_error(io, id, -32002, "No such terminal."),
            },
            "terminal/wait_for_exit" => {
                let inbox = io.inbox();
                let rid = id.clone();
                let waiting = self.terminals.wait(p["terminalId"].as_str().unwrap_or(""), move |status| {
                    let line = json!({ "jsonrpc": "2.0", "id": rid, "result": status }).to_string();
                    let _ = inbox.send(Input::Note(Note::Write(line)));
                });
                if !waiting {
                    Self::reply_error(io, id, -32002, "No such terminal.");
                }
            }
            "terminal/kill" => {
                if self.terminals.kill(p["terminalId"].as_str().unwrap_or("")) {
                    Self::reply(io, id, json!({}));
                } else {
                    Self::reply_error(io, id, -32002, "No such terminal.");
                }
            }
            "terminal/release" => {
                let tid = p["terminalId"].as_str().unwrap_or("");
                self.push_terminal(tid, io);
                self.terminal_tools.remove(tid);
                if self.terminals.release(tid) {
                    Self::reply(io, id, json!({}));
                } else {
                    Self::reply_error(io, id, -32002, "No such terminal.");
                }
            }
            "elicitation/create" => {
                let key = format!("acp-{}-{id}", self.nonce);
                let url = (p["mode"] == "url").then(|| p["url"].as_str().map(str::to_owned)).flatten();
                let fields = super::forms::form_fields(&p["requestedSchema"]);
                let asked = (self.provider == "opencode").then(|| questions(&fields)).flatten();
                io.emit(AgentEvent::Form {
                    request_id: key.clone(),
                    source: self.name().to_owned(),
                    // Over its questions OpenCode only says "Questions".
                    message: if asked.is_some() {
                        String::new()
                    } else {
                        p["message"].as_str().unwrap_or("").to_owned()
                    },
                    fields: asked.clone().unwrap_or(fields),
                    url,
                });
                if let Some(asked) = asked {
                    self.asking.insert(key.clone(), asked);
                }
                self.forms.insert(key, (id.clone(), p["elicitationId"].as_str().map(str::to_owned)));
            }
            _ => Self::reply_error(io, id, -32601, &format!("Molly doesn't support {method}.")),
        }
    }

    /// Shows a terminal's latest output on the tool call that embeds it.
    fn push_terminal(&self, terminal_id: &str, io: &Io) {
        let Some(tool) = self.terminal_tools.get(terminal_id) else {
            return;
        };
        if let Some((text, _)) = self.terminals.text(terminal_id) {
            io.emit(AgentEvent::Tool(ToolPatch { output: Some(text), ..ToolPatch::id(tool.clone()) }));
        }
    }

    /// (tool name, summary) for a call or an update of one. Updates and permission requests
    /// often say less than the call did — no kind, `other`, or a one-word title with no file
    /// (OpenCode's outside-the-folder check names the folder, its last update a cut path) — so
    /// what the call already said wins there.
    fn call_label(&self, call: &Value) -> (String, String) {
        let (mut name, mut summary) = describe(call, &self.cwd);
        let known = call["toolCallId"].as_str().and_then(|id| self.calls.get(id));
        if let Some((known_name, known_summary)) = known {
            if matches!(call["kind"].as_str(), None | Some("other")) {
                name = known_name.clone();
            }
            let title = call["title"].as_str().unwrap_or("").trim();
            let located = call["locations"][0]["path"].is_string();
            let one_word = name != "Shell" && !located && !title.contains(char::is_whitespace);
            if !known_summary.is_empty() && (summary.is_empty() || one_word) {
                summary = known_summary.clone();
            }
        }
        // OpenCode's subagents are only `think` by kind.
        if call["rawInput"]["subagent_type"].is_string() {
            name = "Task".into();
        } else if call["kind"] == "think" && call["title"] == "task" {
            (name, summary) = ("Task".into(), String::new());
        }
        if let Some(tool) = scripted(call).filter(|_| matches!(call["kind"].as_str(), None | Some("other"))) {
            name = tool;
        }
        (name, summary)
    }

    fn on_tool(&mut self, call: &Value, io: &Io) {
        let Some(id) = call["toolCallId"].as_str().map(str::to_owned) else {
            return;
        };
        // OpenCode keeps its plan with a tool. The list is the plan, not a step.
        if let Some(entries) = plan_kept(call) {
            io.emit(AgentEvent::Plan(entries));
            return;
        }
        if call["title"] == "todowrite" && call["status"] != "failed" {
            return;
        }
        // Its questions are asked on the chat box, and stay in the conversation with their answers.
        if self.calls.get(&id).is_some_and(|(name, _)| name == "question") {
            return;
        }
        if self.provider == "opencode" && call["title"] == "question" {
            self.calls.insert(id, ("question".into(), String::new()));
            // It can take a while to write them: what it said before is over, and it's at work.
            io.emit(AgentEvent::Text(String::new()));
            return;
        }
        let mut patch = ToolPatch::id(id.clone());
        if call.get("title").is_some() || call.get("kind").is_some() || scripted(call).is_some() {
            let (name, summary) = self.call_label(call);
            self.calls.insert(id.clone(), (name.clone(), summary.clone()));
            patch.name = Some(name);
            patch.summary = Some(summary);
        }
        patch.state = match call["status"].as_str() {
            Some("completed") if script_failed(call) => Some(ToolState::Failed),
            Some("completed") => Some(ToolState::Done),
            Some("failed") => Some(ToolState::Failed),
            _ => None,
        };
        if patch.state.is_some() {
            self.inputs.remove(&id);
        } else if !super::arguments(&call["rawInput"]).is_empty() {
            self.inputs.insert(id.clone(), call["rawInput"].clone());
        }
        if let Some(content) = call["content"].as_array() {
            let mut text = Vec::new();
            for c in content {
                match c["type"].as_str() {
                    Some("content") => {
                        if let Some(t) = block_text(&c["content"]) {
                            text.push(task_result(&t).map(str::to_owned).unwrap_or(t));
                        }
                    }
                    Some("terminal") => {
                        if let Some(tid) = c["terminalId"].as_str() {
                            self.terminal_tools.insert(tid.to_owned(), id.clone());
                            if let Some((out, _)) = self.terminals.text(tid) {
                                text.push(out);
                            }
                        }
                    }
                    _ => {}
                }
            }
            if !text.is_empty() {
                patch.output = Some(text.join("\n"));
            }
            let d = diffs(call, &self.cwd);
            if !d.is_empty() {
                patch.diffs = d;
            }
        }
        if patch.state == Some(ToolState::Done) && patch.diffs.is_empty() {
            patch.diffs.extend(new_file(call, &self.cwd));
        }
        if patch.output.is_none()
            && patch.state.is_some()
            && let Some(raw) = raw_output(&call["rawOutput"])
        {
            patch.output = Some(raw);
        }
        io.emit(AgentEvent::Tool(patch));
    }

    fn compaction_update(update: &Value, io: &Io) {
        match update["status"].as_str() {
            Some("started" | "in_progress") => io.emit(AgentEvent::Status(Some("Compacting conversation".into()))),
            Some("completed") => io.emit(AgentEvent::Compacted),
            Some("failed" | "cancelled") => {
                io.emit(AgentEvent::Status(None));
                let error = &update["error"];
                let cancelled = update["status"] == "cancelled"
                    || matches!(error["type"].as_str(), Some("aborted" | "compaction.interrupted"));
                let text = if cancelled {
                    "Compacting was canceled.".to_owned()
                } else {
                    error.as_str().or_else(|| error["message"].as_str()).filter(|m| !m.trim().is_empty()).map_or_else(
                        || "Couldn’t compact the conversation.".to_owned(),
                        |m| format!("Couldn’t compact the conversation: {m}"),
                    )
                };
                io.emit(AgentEvent::Notice { text, error: !cancelled });
            }
            _ => {}
        }
    }

    fn on_update(&mut self, u: &Value, io: &Io) {
        let kind = u["sessionUpdate"].as_str().unwrap_or("");
        let live = !self.replaying;
        // One message can follow another with nothing between them, such as when the connection
        // dropped and the agent carries on from half an answer.
        if live
            && matches!(kind, "agent_message_chunk" | "agent_thought_chunk")
            && let Some(id) = u["messageId"].as_str().filter(|id| self.message.as_deref() != Some(id))
            && self.message.replace(id.to_owned()).is_some()
        {
            io.emit(AgentEvent::Text(String::new()));
        }
        match kind {
            "agent_message_chunk" if live => {
                if let Some(t) = block_text(&u["content"]) {
                    io.emit(AgentEvent::TextDelta(t));
                }
            }
            "agent_thought_chunk" if live => {
                if let Some(t) = block_text(&u["content"]) {
                    io.emit(AgentEvent::ThoughtDelta(t));
                }
            }
            "tool_call" | "tool_call_update" if live => self.on_tool(u, io),
            "plan" if live => io.emit(AgentEvent::Plan(plan_entries(&u["entries"]))),
            "plan_update" if live => {
                let plan = &u["plan"];
                let entries = if plan["type"] == "markdown" {
                    markdown_plan(plan["content"].as_str().unwrap_or(""))
                } else {
                    plan_entries(&plan["entries"])
                };
                io.emit(AgentEvent::Plan(entries));
            }
            "plan_removed" if live => io.emit(AgentEvent::Plan(Vec::new())),
            "available_commands_update" => io.emit(AgentEvent::Commands(slash_commands(&u["availableCommands"]))),
            "current_mode_update" => {
                if let (Some(c), Some(m)) =
                    (self.controls.iter_mut().find(|c| c.id == MODE_ID), u["currentModeId"].as_str())
                {
                    c.current = m.to_owned();
                    self.emit_controls(io);
                }
            }
            "config_option_update" => {
                let mut next = config_controls(&u["configOptions"]);
                next.extend(self.controls.iter().filter(|c| c.id == MODE_ID || c.id == MODEL_ID).cloned());
                self.controls = next;
                self.emit_controls(io);
            }
            "compaction_update" if live => Self::compaction_update(u, io),
            "session_info_update" => {
                if live && self.provider == "opencode" {
                    Self::compaction_update(&u["_meta"]["opencode/compaction"], io);
                    if had_begun(&u["_meta"]["opencode/retry"]["error"]) {
                        io.emit(AgentEvent::Begun);
                    }
                }
                if let Some(t) = u["title"].as_str().filter(|t| !t.trim().is_empty()) {
                    io.emit(AgentEvent::Title(t.trim().to_owned()));
                }
            }
            "usage_update" => io.emit(AgentEvent::Usage(Usage {
                used: u["used"].as_u64().unwrap_or(0),
                size: u["size"].as_u64().unwrap_or(0),
                cost: u["cost"]["amount"]
                    .as_f64()
                    .map(|a| (a, u["cost"]["currency"].as_str().unwrap_or("USD").to_owned())),
            })),
            "notice" if live => {
                let title = u["title"].as_str().unwrap_or("");
                let text = match u["description"].as_str().filter(|d| !d.is_empty()) {
                    Some(d) => format!("{title}. {d}"),
                    None => title.to_owned(),
                };
                if self.prompting && says_retrying(&text) {
                    // A passing "retrying" notice shows beside the working indicator instead.
                    io.emit(AgentEvent::Status(Some(format!("{}: {}", self.name(), text.trim_end_matches('.')))));
                } else if !text.is_empty() {
                    io.emit(AgentEvent::Notice { text, error: u["severity"] == "error" });
                }
            }
            _ => {}
        }
    }
}

impl Driver for Acp {
    fn start(&mut self, io: &mut Io) {
        self.request(
            io,
            "initialize",
            json!({
                "protocolVersion": PROTOCOL_VERSION,
                "clientCapabilities": {
                    "fs": { "readTextFile": true, "writeTextFile": true },
                    "terminal": true,
                    "auth": { "terminal": true },
                    "plan": {},
                    "session": { "notices": {}, "configOptions": { "boolean": {} } },
                    "elicitation": { "form": {}, "url": {} },
                },
                "clientInfo": { "name": "molly", "title": "Molly", "version": env!("CARGO_PKG_VERSION") },
            }),
            Pending::Initialize,
        );
    }

    fn command(&mut self, cmd: Cmd, io: &mut Io) {
        match cmd {
            Cmd::Prompt { seq, prompt, cfg } => {
                self.seq = seq;
                let mut prompt = prompt;
                prompt.access = Some((cfg.permission, cfg.plan));
                if super::composer_drives_mode(self.provider) && self.phase == Phase::Ready && !self.prompting {
                    self.follow_composer_mode(io, cfg.plan);
                }
                match self.phase {
                    Phase::Ready => {
                        self.queue.push_back(prompt);
                        self.pump_prompt(io);
                    }
                    Phase::Failed if self.caps.is_null() => {
                        // A prompt that reached this process before Molly ended it.
                        let why = self.start_error.clone().unwrap_or_default();
                        io.emit(AgentEvent::StartFailed { why });
                    }
                    Phase::NeedsSignIn | Phase::Failed => {
                        // Try again: the user may have signed in since.
                        self.queue.push_back(prompt);
                        self.open_session(io);
                    }
                    _ => self.queue.push_back(prompt),
                }
            }
            Cmd::Cancel => {
                let queued = !self.queue.is_empty();
                self.queue.clear();
                self.cancel_callbacks(io);
                for (_, rid) in self.permissions.drain() {
                    Self::reply(io, &rid, json!({ "outcome": { "outcome": "cancelled" } }));
                }
                self.asking.clear();
                for (_, (rid, _)) in self.forms.drain() {
                    Self::reply(io, &rid, json!({ "action": "cancel" }));
                }
                if self.prompting {
                    self.stopping = true;
                    if let Some(sid) = self.session.clone() {
                        Self::notify(io, "session/cancel", json!({ "sessionId": sid }));
                    }
                } else if queued {
                    io.emit(AgentEvent::TurnDone { error: None, stopped: true });
                    io.emit(AgentEvent::Idle { through: self.seq });
                }
            }
            Cmd::Answer { request_id, option_id } => {
                if let Some(call) = self.callbacks.remove(&request_id) {
                    if option_id == "allow"
                        && self.owns_callback(&call.params)
                        && callback_path(&call.path, call.method == "fs/write_text_file").is_ok_and(|p| p == call.path)
                    {
                        self.serve_request(&call.id, &call.method, &call.params, io);
                    } else {
                        Self::reply_error(io, &call.id, -32002, "Out-of-checkout access denied or path changed.");
                    }
                } else if let Some(rid) = self.permissions.remove(&request_id) {
                    if let Some((allows, writes)) = self.would_write.remove(&request_id)
                        && allows.contains(&option_id)
                    {
                        self.may_write.extend(writes);
                    }
                    Self::reply(io, &rid, json!({ "outcome": { "outcome": "selected", "optionId": option_id } }));
                }
            }
            Cmd::Form { request_id, reply } => {
                let asked = self.asking.remove(&request_id);
                if let Some((rid, _)) = self.forms.remove(&request_id) {
                    Self::reply(io, &rid, asked.map_or_else(|| reply.clone(), |asked| answered(&asked, &reply)));
                }
            }
            Cmd::SetControl { id, value } => {
                self.next_controls.retain(|(key, _)| *key != id);
                if self.controls.iter().any(|c| c.id == id && c.kind == ControlKind::Effort) {
                    self.first.effort = value.clone();
                    // The model on its way takes this level when it's there.
                    if self.effort_follows {
                        return;
                    }
                }
                if self.phase != Phase::Ready
                    || self.prompting
                        && self
                            .controls
                            .iter()
                            .any(|c| c.id == id && matches!(c.kind, ControlKind::Model | ControlKind::Effort))
                {
                    self.next_controls.push_back((id, value));
                    self.pump_prompt(io);
                } else {
                    self.set_control(io, &id, &value);
                }
            }
            Cmd::Authenticate { method_id } => self.authenticate(io, method_id),
            // ACP agents send their count with each turn and have no way to be asked.
            Cmd::Context => {}
            Cmd::Close => self.close_session(io),
            Cmd::AwaitLogin { method_id, status, confirm } => {
                self.login_waiting = true;
                Self::await_login(io, method_id, status, confirm);
            }
            Cmd::CancelSignIn => self.cancel_sign_in(io),
        }
    }

    fn note(&mut self, note: Note, io: &mut Io) {
        match note {
            Note::Terminal(tid) => self.push_terminal(&tid, io),
            // A login that finishes after all (even one given up on here) is still a sign-in.
            Note::Login { method_id, code: Some(0), confirm } => {
                self.login_waiting = false;
                if confirm {
                    self.authenticate(io, method_id);
                } else {
                    self.signed_in(io);
                }
            }
            Note::Login { code, .. } => {
                if std::mem::take(&mut self.login_waiting) {
                    io.emit(AgentEvent::SignInEnded {
                        error: Some(match code {
                            Some(c) => {
                                format!("Signing in to {} in Terminal didn't finish (exit code {c}).", self.name())
                            }
                            None => format!("Signing in to {} in Terminal didn't finish.", self.name()),
                        }),
                    });
                }
            }
            // The agent kept waiting on a sign-in the user gave up on: only ending it stops that.
            Note::CancelGrace(id) => {
                if self.auth_request == Some(id) {
                    self.auth_request = None;
                    io.emit(AgentEvent::SignInStuck);
                }
            }
            // It would keep trying without a word. A limit won't pass in the time anyone waits, so
            // the turn ends there; anything else shows beside the working indicator.
            Note::Refused(why) if self.prompting && !self.stopping && self.limited.is_none() => {
                if !crate::limits::says_limit(&why) {
                    io.emit(AgentEvent::Status(Some(format!("{} is retrying: {why}", self.name()))));
                } else if let Some(sid) = &self.session {
                    Self::notify(io, "session/cancel", json!({ "sessionId": sid }));
                    self.limited = Some(why);
                }
            }
            Note::Refused(_) | Note::Write(_) => {}
        }
    }

    fn log(&self) -> Option<fn(&str) -> Logged> {
        (self.provider == "opencode").then_some(super::opencode_log::read)
    }

    fn line(&mut self, line: &str, io: &mut Io) {
        let Ok(v) = serde_json::from_str::<Value>(line) else {
            return;
        };
        match (v.get("id"), v["method"].as_str()) {
            (Some(id), Some(m)) => {
                let (id, m) = (id.clone(), m.to_owned());
                self.on_request(&id, &m, &v["params"], io);
            }
            (Some(id), None) => {
                if let Some(n) = id.as_u64() {
                    self.on_response(n, &v, io);
                }
            }
            (None, Some("session/update")) => {
                let u = v["params"]["update"].clone();
                self.on_update(&u, io);
            }
            (None, Some("$/cancel_request")) => {
                // The agent withdrew a request: a permission it no longer needs answered.
                let rid = &v["params"]["requestId"];
                let callback = self.callbacks.iter().find(|(_, c)| &c.id == rid).map(|(key, _)| key.clone());
                if let Some(key) = callback {
                    self.callbacks.remove(&key);
                    Self::reply_error(io, rid, REQUEST_CANCELLED, "Request cancelled");
                    io.emit(AgentEvent::ApprovalGone { request_id: key });
                }
                let gone: Vec<String> =
                    self.permissions.iter().filter(|(_, id)| *id == rid).map(|(k, _)| k.clone()).collect();
                for key in gone {
                    self.permissions.remove(&key);
                    Self::reply_error(io, rid, -32800, "Request cancelled");
                    io.emit(AgentEvent::ApprovalGone { request_id: key });
                }
                let gone: Vec<String> =
                    self.forms.iter().filter(|(_, (id, _))| id == rid).map(|(k, _)| k.clone()).collect();
                for key in gone {
                    self.forms.remove(&key);
                    self.asking.remove(&key);
                    Self::reply_error(io, rid, -32800, "Request cancelled");
                    io.emit(AgentEvent::ApprovalGone { request_id: key });
                }
            }
            (None, Some("elicitation/complete")) => {
                // A page form finished: retire its card if the user never opened it from Molly.
                let done = v["params"]["elicitationId"].as_str().unwrap_or("");
                let gone: Vec<String> = self
                    .forms
                    .iter()
                    .filter(|(_, (_, e))| e.as_deref() == Some(done))
                    .map(|(k, _)| k.clone())
                    .collect();
                for key in gone {
                    if let Some((rid, _)) = self.forms.remove(&key) {
                        Self::reply(io, &rid, json!({ "action": "accept" }));
                    }
                    io.emit(AgentEvent::ApprovalGone { request_id: key });
                }
            }
            _ => {}
        }
    }

    fn stop(&mut self) {
        self.terminals.release_all();
    }

    fn stopped(&mut self) {
        self.terminals.wait_gone();
    }
}

/// A prompt as ACP content blocks: the text, each picture inline when the agent takes images,
/// and every other file as a link the agent can read. Folders are named after the text.
pub(super) fn prompt_blocks(prompt: &Prompt, images: bool) -> Value {
    let mut blocks = Vec::new();
    let mut links = Vec::new();
    let files: Vec<_> = prompt.files.iter().filter(|f| !f.is_folder()).collect();
    for f in &files {
        match super::image_base64(f).filter(|_| images) {
            Some((mime, data)) => {
                blocks.push(json!({ "type": "image", "mimeType": mime, "data": data, "uri": crate::desktop::file_url(&f.path) }));
            }
            None => links.push(f),
        }
    }
    // A link is to something an agent can read whole, so a folder is named in the words.
    let text = super::prompt_text(prompt, &files);
    let text = text.trim();
    if !text.is_empty() || (blocks.is_empty() && links.is_empty()) {
        blocks.insert(0, json!({ "type": "text", "text": text }));
    }
    for f in links {
        let mut link = json!({ "type": "resource_link", "uri": crate::desktop::file_url(&f.path), "name": f.name });
        if let Some(mime) = &f.image {
            link["mimeType"] = json!(mime);
        }
        blocks.push(link);
    }
    Value::Array(blocks)
}

/// Whether an agent's notice says it is retrying a request (ACP has no retry status of its
/// own, so a notice that says so stands in for one).
fn says_retrying(text: &str) -> bool {
    let t = text.to_lowercase();
    ["retrying", "will retry", "retry attempt", "reconnecting"].iter().any(|w| t.contains(w))
}

fn block_text(b: &Value) -> Option<String> {
    match b["type"].as_str()? {
        "text" => b["text"].as_str().map(str::to_owned),
        "resource_link" => {
            let uri = b["uri"].as_str()?;
            let name = b["title"].as_str().or_else(|| b["name"].as_str()).unwrap_or(uri);
            Some(format!("[{name}]({uri})"))
        }
        "resource" => b["resource"]["text"].as_str().map(str::to_owned),
        "image" => Some("[image]".to_owned()),
        "audio" => Some("[audio]".to_owned()),
        _ => None,
    }
}

/// (tool name, one-line summary) for a tool call.
fn describe(call: &Value, cwd: &str) -> (String, String) {
    let name = match call["kind"].as_str() {
        Some("read") => "Read",
        Some("edit") => "Edit",
        Some("delete") => "Delete",
        Some("move") => "Move",
        Some("search") => "Search",
        Some("execute") => "Shell",
        Some("think") => "Think",
        Some("fetch") => "Fetch",
        Some("switch_mode") => "Mode",
        _ => "Tool",
    };
    let title = call["title"].as_str().unwrap_or("").trim();
    let location = call["locations"][0]["path"].as_str().map(|p| super::relative(p, cwd));
    // A one-word title is the tool's name or a bare path (OpenCode's `read`, or the path with its
    // leading slash cut): the file it touches reads better. A shell's one word is its command.
    // While an agent still writes what a tool gets, its title can only be the tool's name: "write".
    let unsaid = name != "Tool"
        && location.is_none()
        && call["rawInput"].as_object().is_some_and(serde_json::Map::is_empty)
        && title.chars().all(|c| c.is_alphanumeric() || matches!(c, '_' | '-'));
    let summary = match location {
        _ if unsaid => String::new(),
        Some(path) if title.is_empty() || (name != "Shell" && !title.contains(char::is_whitespace)) => path,
        _ => super::first_line(title),
    };
    (name.to_owned(), summary)
}

/// The tool a script is about, as `server · tool`. OpenCode 2 runs every outside tool from code the
/// model writes, in one tool of its own (`execute`): the code names the tools, and the finished call
/// lists those it ran.
fn scripted(call: &Value) -> Option<String> {
    let tools: Vec<(&str, &str)> = match call["rawOutput"]["metadata"]["toolCalls"].as_array() {
        // A tool that failed says what the script was about only when the script failed with it.
        Some(ran) => ran
            .iter()
            .filter(|t| t["status"] != "error" || script_failed(call))
            .filter_map(|t| t["tool"].as_str()?.split_once('.'))
            .collect(),
        None => tools_in(call["rawInput"]["code"].as_str()?),
    };
    crate::trail::ours::news(&tools).map(|(server, tool)| format!("{server} · {tool}"))
}

/// OpenCode 2 reports a script that stopped on an error as completed, and says so beside its tools.
fn script_failed(call: &Value) -> bool {
    let ran = &call["rawOutput"]["metadata"];
    ran["toolCalls"].is_array() && ran["error"] == true
}

/// The outside tools some code calls, in order: `tools.docs.search(…)`, `tools["my-docs"].search(…)`.
fn tools_in(code: &str) -> Vec<(&str, &str)> {
    fn in_name(c: char) -> bool {
        c.is_alphanumeric() || matches!(c, '_' | '$')
    }
    // The name after an object, and the code after that.
    fn member(code: &str) -> Option<(&str, &str)> {
        let code = code.trim_start();
        if let Some(rest) = code.strip_prefix('.') {
            let rest = rest.trim_start();
            let end = rest.find(|c| !in_name(c)).unwrap_or(rest.len());
            return (end > 0).then(|| rest.split_at(end));
        }
        let rest = code.strip_prefix('[')?;
        let quote = rest.chars().next().filter(|c| matches!(c, '"' | '\''))?;
        let (name, rest) = rest[1..].split_once(quote)?;
        Some((name, rest.strip_prefix(']')?))
    }
    code.match_indices("tools")
        .filter(|&(at, _)| !code[..at].ends_with(|c| in_name(c) || c == '.'))
        .filter_map(|(at, word)| {
            let (server, rest) = member(&code[at + word.len()..])?;
            let (tool, rest) = member(rest)?;
            rest.trim_start().starts_with('(').then_some((server, tool))
        })
        .collect()
}

/// What a permission card shows besides its summary: the command, or everything else the tool
/// was called with (unless a diff shows it).
/// The folders OpenCode asks to work in, when that's what a request is for: it asks before it
/// goes outside the chat's own folder, whatever it wants to do there.
fn outside(call: &Value) -> Vec<&str> {
    let raw = &call["rawInput"];
    match (raw["parentDir"].as_str(), raw["directories"].as_array()) {
        (Some(folder), _) if raw["filepath"].is_string() => vec![folder],
        (_, Some(folders)) if raw["patterns"].is_array() => folders.iter().filter_map(Value::as_str).collect(),
        _ => Vec::new(),
    }
}

/// What it wants to do in the folders [`outside`]: the command, or the file by its name there.
fn wanted(call: &Value) -> String {
    let raw = &call["rawInput"];
    let file = || raw["filepath"].as_str().map(|f| super::relative(f, raw["parentDir"].as_str().unwrap_or_default()));
    raw["command"].as_str().map(str::to_owned).or_else(file).unwrap_or_default()
}

/// What "always" goes on allowing in OpenCode, which its request leaves out. It keeps the rule for
/// the folder: every use of most tools, and commands by the words they start with.
fn opencode_rule(tool: &str, call: &Value) -> String {
    let what = match tool {
        "Folder" => "anything there, for chats in this folder",
        "Shell"
            if crate::trail::chained(
                call["rawInput"]["command"].as_str().or(call["title"].as_str()).unwrap_or_default(),
            ) =>
        {
            "commands that start like any part of this one, in this folder"
        }
        "Shell" => "commands that start like this one, in this folder",
        "Edit" | "Delete" | "Move" => "every file change, in this folder",
        "Read" => "every file it reads, in this folder",
        "Fetch" => "every web page, in this folder",
        "Search" => "every search, in this folder",
        "Task" => "every subagent, in this folder",
        _ => "every request of this kind, in this folder",
    };
    what.to_owned()
}

fn raw_detail(call: &Value) -> String {
    let raw = &call["rawInput"];
    if let Some(cmd) = raw["command"].as_str() {
        return cmd.to_owned();
    }
    if let Some(parts) = raw["command"].as_array() {
        return parts.iter().filter_map(|p| p.as_str()).collect::<Vec<_>>().join(" ");
    }
    if call["content"].as_array().is_some_and(|c| c.iter().any(|c| c["type"] == "diff")) {
        return String::new();
    }
    let arguments = super::arguments(raw);
    if !arguments.is_empty() {
        return arguments;
    }
    let places: Vec<&str> =
        call["locations"].as_array().into_iter().flatten().filter_map(|l| l["path"].as_str()).collect();
    if places.len() > 1 { places.join("\n") } else { String::new() }
}

fn raw_output(raw: &Value) -> Option<String> {
    match raw {
        Value::String(s) => Some(s.clone()),
        Value::Null => None,
        v => v["output"]
            .as_str()
            .or_else(|| v["stdout"].as_str())
            // Copilot CLI's reads.
            .or_else(|| v["content"].as_str())
            .map(str::to_owned),
    }
}

/// What writing `content` to `path` changes: nothing when it's there already, or when what's there
/// can't be shown and would look new.
fn written(path: &str, content: &str) -> Vec<FileDiff> {
    text_at(Path::new(path))
        .filter(|old| old != content)
        .map(|old| diff::file_diff(path, &old, content))
        .into_iter()
        .collect()
}

fn diffs(call: &Value, cwd: &str) -> Vec<FileDiff> {
    call["content"]
        .as_array()
        .into_iter()
        .flatten()
        .filter(|c| c["type"] == "diff")
        .map(|c| {
            let path = super::relative(c["path"].as_str().unwrap_or(""), cwd);
            diff::file_diff(&path, c["oldText"].as_str().unwrap_or(""), c["newText"].as_str().unwrap_or(""))
        })
        .collect()
}

/// The file OpenCode's `write` made. It reports no diff, but says whether the file was there before;
/// when it was, what changed is unknown.
fn new_file(call: &Value, cwd: &str) -> Option<FileDiff> {
    let (input, about) = (&call["rawInput"], &call["rawOutput"]["metadata"]);
    if about["exists"] != false {
        return None;
    }
    let path = about["filepath"].as_str().or_else(|| input["filePath"].as_str())?;
    Some(diff::file_diff(&super::relative(path, cwd), "", input["content"].as_str()?))
}

/// A Markdown plan as checklist entries: list items (with `[x]`/`[ ]` boxes) become entries;
/// a plan with no list keeps each line of prose instead.
fn markdown_plan(md: &str) -> Vec<PlanEntry> {
    let item = |line: &str| -> Option<PlanEntry> {
        let l = line.trim_start();
        let rest =
            l.strip_prefix("- ").or_else(|| l.strip_prefix("* ")).or_else(|| l.strip_prefix("+ ")).or_else(|| {
                let digits = l.find(|c: char| !c.is_ascii_digit()).filter(|&d| d > 0)?;
                l[digits..].strip_prefix(". ").or_else(|| l[digits..].strip_prefix(") "))
            })?;
        let (status, content) = match rest.get(..4) {
            Some("[x] " | "[X] ") => (PlanStatus::Completed, &rest[4..]),
            Some("[~] " | "[-] ") => (PlanStatus::InProgress, &rest[4..]),
            Some("[ ] ") => (PlanStatus::Pending, &rest[4..]),
            _ => (PlanStatus::Pending, rest),
        };
        let content = content.trim();
        (!content.is_empty()).then(|| PlanEntry { content: content.to_owned(), status })
    };
    let entries: Vec<PlanEntry> = md.lines().filter_map(item).collect();
    if !entries.is_empty() {
        return entries;
    }
    md.lines()
        .map(|l| l.trim().trim_start_matches('#').trim())
        .filter(|l| !l.is_empty())
        .map(|l| PlanEntry { content: l.to_owned(), status: PlanStatus::Pending })
        .collect()
}

/// The questions of OpenCode's `question` tool. Its form has two fields for each: `q0`, the answers
/// offered, and `q0_custom`, a text field for one's own. Here a question is one thing that takes
/// either, as it is for Claude Code and Codex.
fn questions(fields: &[FormField]) -> Option<Vec<FormField>> {
    let own = |f: &FormField| f.key.strip_suffix(OWN).map(str::to_owned);
    let asked: Vec<_> = fields
        .iter()
        .filter(|f| own(f).is_none())
        .map(|f| {
            let empty = match &f.kind {
                FieldKind::Choice { options } | FieldKind::Multi { options, .. } => options.is_empty(),
                _ => return None,
            };
            Some(FormField {
                title: if f.description.trim().is_empty() { f.title.clone() } else { f.description.clone() },
                description: String::new(),
                kind: if empty {
                    FieldKind::Text { format: None, min_len: None, max_len: None }
                } else {
                    f.kind.clone()
                },
                required: true,
                open: true,
                ..f.clone()
            })
        })
        .collect::<Option<_>>()?;
    let paired = asked.iter().map(|f| Some(f.key.clone())).eq(fields.iter().map(own).filter(Option::is_some));
    (paired && !asked.is_empty()).then_some(asked)
}

/// The end of the name of the field for an answer in one's own words.
const OWN: &str = "_custom";

/// The answers to those questions, each in the field OpenCode reads it from. Declining its form ends
/// the turn, so questions that were skipped go back without answers, and it goes on.
fn answered(asked: &[FormField], reply: &Value) -> Value {
    let mut content = serde_json::Map::new();
    for f in asked {
        let options = if let FieldKind::Choice { options } | FieldKind::Multi { options, .. } = &f.kind {
            options.as_slice()
        } else {
            &[]
        };
        let answer = &reply["content"][&f.key];
        let said: Vec<&str> = answer
            .as_array()
            .map_or_else(|| answer.as_str().into_iter().collect(), |l| l.iter().filter_map(Value::as_str).collect());
        let (picked, own): (Vec<_>, Vec<_>) = said.into_iter().partition(|a| options.iter().any(|o| o.value == *a));
        if !own.is_empty() {
            content.insert(format!("{}{OWN}", f.key), own.join(", ").into());
        }
        if !picked.is_empty() {
            content.insert(f.key.clone(), if answer.is_array() { json!(picked) } else { picked[0].into() });
        }
    }
    json!({ "action": "accept", "content": content })
}

/// The plan in a call of OpenCode's `todowrite`, by its shape: its title only counts what is left.
fn plan_kept(call: &Value) -> Option<Vec<PlanEntry>> {
    [&call["rawInput"]["todos"], &call["rawOutput"]["metadata"]["todos"]]
        .into_iter()
        .find(|list| {
            list.as_array().is_some_and(|l| l.iter().all(|e| e["content"].is_string() && e["status"].is_string()))
        })
        .map(plan_entries)
}

/// What an OpenCode subagent reported, out of the tags it comes in.
fn task_result(said: &str) -> Option<&str> {
    let inside = said.strip_prefix("<task ")?.split_once("<task_result>")?.1;
    Some(inside.rsplit_once("</task_result>")?.0.trim())
}

fn plan_entries(list: &Value) -> Vec<PlanEntry> {
    list.as_array()
        .into_iter()
        .flatten()
        .map(|e| PlanEntry {
            content: e["content"].as_str().unwrap_or("").to_owned(),
            status: match e["status"].as_str() {
                Some("completed") => PlanStatus::Completed,
                Some("in_progress") => PlanStatus::InProgress,
                _ => PlanStatus::Pending,
            },
        })
        .collect()
}

/// Grok Build opens a session only once it's told which of the sign-ins it already has to use:
/// the key set for it, else the account `grok login` saved. The parameters of that request.
pub(super) fn saved_sign_in(provider: &str, methods: &Value, key: bool) -> Option<Value> {
    let offers = |id: &&str| methods.as_array().into_iter().flatten().any(|m| m["id"] == **id);
    let id = [key.then_some("xai.api_key"), Some("cached_token")].into_iter().flatten().find(offers)?;
    (provider == "cursor").then(|| json!({ "methodId": id, "_meta": { "headless": true } }))
}

/// Whether Grok Build has an API key, among the agent's own variables or in Molly's.
pub(super) fn has_key(vars: &[(String, String)]) -> bool {
    let set = vars.iter().rev().find(|(name, _)| name == "XAI_API_KEY").map(|(_, value)| !value.is_empty());
    set.unwrap_or_else(|| std::env::var_os("XAI_API_KEY").is_some_and(|value| !value.is_empty()))
}

fn auth_methods(list: &Value) -> Vec<AuthMethod> {
    let strings = |v: &Value| -> Vec<String> {
        v.as_array().into_iter().flatten().filter_map(|a| a.as_str().map(str::to_owned)).collect()
    };
    // Env arrives as a map; tolerate the `[{name, value}]` shape terminals use too.
    let env = |v: &Value| -> Vec<(String, String)> {
        match v {
            Value::Object(map) => map.iter().filter_map(|(k, v)| Some((k.clone(), v.as_str()?.to_owned()))).collect(),
            Value::Array(list) => list
                .iter()
                .filter_map(|e| Some((e["name"].as_str()?.to_owned(), e["value"].as_str()?.to_owned())))
                .collect(),
            _ => Vec::new(),
        }
    };
    list.as_array()
        .into_iter()
        .flatten()
        .filter_map(|m| {
            let legacy = &m["_meta"]["terminal-auth"];
            let terminal = if m["type"] == "terminal" {
                Some(TerminalLogin { command: None, args: strings(&m["args"]), env: env(&m["env"]) })
            } else {
                legacy["command"].as_str().filter(|c| !c.is_empty()).map(|command| TerminalLogin {
                    command: Some(command.to_owned()),
                    args: strings(&legacy["args"]),
                    env: env(&legacy["env"]),
                })
            };
            // Methods of a type Molly doesn't know can't be offered.
            if !(m["type"].is_null() || m["type"] == "agent" || terminal.is_some()) {
                return None;
            }
            Some(AuthMethod {
                id: m["id"].as_str()?.to_owned(),
                name: m["name"].as_str().unwrap_or("Sign in").to_owned(),
                description: m["description"].as_str().unwrap_or("").to_owned(),
                terminal,
            })
        })
        .collect()
}

/// Session settings from a `session/new` (or load/resume) result: config options, then the
/// mode and model selectors agents expose outside them.
pub(super) fn controls(result: &Value) -> Vec<Control> {
    let mut out = config_controls(&result["configOptions"]);
    let has = |out: &[Control], k: ControlKind| out.iter().any(|c| c.kind == k);
    let modes = &result["modes"];
    if modes["availableModes"].is_array() && !has(&out, ControlKind::Mode) {
        out.push(Control {
            id: MODE_ID.into(),
            name: "Mode".into(),
            kind: ControlKind::Mode,
            current: modes["currentModeId"].as_str().unwrap_or("").to_owned(),
            choices: modes["availableModes"]
                .as_array()
                .into_iter()
                .flatten()
                .filter_map(|m| {
                    Some(Choice {
                        value: m["id"].as_str()?.to_owned(),
                        name: m["name"].as_str().unwrap_or("").to_owned(),
                        description: m["description"].as_str().unwrap_or("").to_owned(),
                    })
                })
                .collect(),
            boolean: false,
        });
    }
    let models = &result["models"];
    if models["availableModels"].is_array() && !has(&out, ControlKind::Model) {
        out.push(Control {
            id: MODEL_ID.into(),
            name: "Model".into(),
            kind: ControlKind::Model,
            current: models["currentModelId"].as_str().unwrap_or("").to_owned(),
            choices: models["availableModels"]
                .as_array()
                .into_iter()
                .flatten()
                .filter_map(|m| {
                    Some(Choice {
                        value: m["modelId"].as_str()?.to_owned(),
                        name: m["name"].as_str().unwrap_or("").to_owned(),
                        description: m["description"].as_str().unwrap_or("").to_owned(),
                    })
                })
                .collect(),
            boolean: false,
        });
    }
    out
}

/// OpenCode 1 names a model "OpenCode/Big Pickle", for `opencode/big-pickle`. The menus know who
/// offers a model by the spaced form (`models::display_parts`).
fn model_name(value: &str, name: &str) -> String {
    match name.split_once('/') {
        Some((source, model)) if value.contains('/') && ![source, model].iter().any(|part| part.trim().is_empty()) => {
            format!("{} / {}", source.trim(), model.trim())
        }
        _ => name.to_owned(),
    }
}

pub(super) fn config_controls(list: &Value) -> Vec<Control> {
    list.as_array()
        .into_iter()
        .flatten()
        .filter_map(|o| {
            let id = o["id"].as_str()?.to_owned();
            let kind = match o["category"].as_str() {
                Some("mode") => ControlKind::Mode,
                Some("model") => ControlKind::Model,
                Some("thought_level") => ControlKind::Effort,
                _ => ControlKind::Other,
            };
            let name = o["name"].as_str().unwrap_or(&id).to_owned();
            if o["type"] == "boolean" {
                let on = o["currentValue"].as_bool().unwrap_or(false);
                let choice = |v: &str, n: &str| Choice { value: v.into(), name: n.into(), description: String::new() };
                return Some(Control {
                    id,
                    name,
                    kind,
                    current: on.to_string(),
                    choices: vec![choice("true", "On"), choice("false", "Off")],
                    boolean: true,
                });
            }
            let mut choices = Vec::new();
            for opt in o["options"].as_array().into_iter().flatten() {
                // Grouped options carry their own list.
                let group = opt["options"].as_array();
                for c in group.into_iter().flatten().chain(group.is_none().then_some(opt)) {
                    if let Some(value) = c["value"].as_str() {
                        let name = c["name"].as_str().unwrap_or(value);
                        choices.push(Choice {
                            value: value.to_owned(),
                            name: if kind == ControlKind::Model { model_name(value, name) } else { name.to_owned() },
                            description: c["description"].as_str().unwrap_or("").to_owned(),
                        });
                    }
                }
            }
            Some(Control {
                id,
                name,
                kind,
                current: o["currentValue"].as_str().unwrap_or("").to_owned(),
                choices,
                boolean: false,
            })
        })
        .collect()
}

/// Whether the service had answered a request of OpenCode's that broke off: its error then has the
/// status of that answer, and none when nothing came back.
fn had_begun(error: &Value) -> bool {
    error["status"].as_u64().is_some_and(|status| (200..300).contains(&status))
}

/// OpenCode 1 gives no status. It says this only of a reply it was reading: a request that got no
/// answer "cannot connect", also when that connection was reset.
fn reset_midway(error: &Value) -> bool {
    error["message"].as_str().is_some_and(|said| said.ends_with("Connection reset by server"))
}

/// Whether a failed prompt's error says a usage limit stopped it.
pub fn prompt_limit(err: Option<&Value>) -> bool {
    err.is_some_and(|e| crate::limits::says_limit(&format!("{} {}", e["message"].as_str().unwrap_or(""), e["data"])))
}

#[cfg(test)]
mod describe_tests {
    use super::*;
    use crate::{
        agent::{AgentMsg, Session},
        state::Molly,
        thread::{Item, Thread},
    };

    #[test]
    fn a_new_message_never_runs_into_the_one_before() {
        let cfg = SpawnConfig {
            turn: TurnConfig::default(),
            cwd: String::new(),
            resume: None,
            copy: false,
            mcp: Vec::new(),
            codex: Default::default(),
            saved_controls: Vec::new(),
        };
        let mut driver = Acp::new("opencode", &cfg, None, 0);
        let (io, events) = Io::for_test();
        driver.replaying = false;
        for (kind, id, text) in [
            ("thought", "a", "Hm"),
            ("message", "a", "Half an "),
            ("message", "a", "answer"),
            ("thought", "b", "Again"),
            ("message", "b", "A whole one"),
        ] {
            driver.on_update(&json!({"sessionUpdate":format!("agent_{kind}_chunk"),"messageId":id,"content":{"type":"text","text":text}}), &io);
        }
        let mut s = Molly::default();
        let mut t = Thread::new(1, "Chat".into(), None);
        t.provider = "opencode".into();
        s.threads = vec![t];
        s.agents.sessions.insert(1, Session::new("opencode"));
        for msg in events.try_iter() {
            s.agents.tx.send(AgentMsg { thread_id: 1, generation: 0, event: msg.event }).unwrap();
        }
        s.drain_agent_events();
        s.threads[0].flush_streams();
        let said: Vec<_> = s.threads[0]
            .items
            .iter()
            .map(|i| match i {
                Item::Assistant { text } | Item::Thought { text } => text.as_str(),
                _ => "",
            })
            .collect();
        assert_eq!(said, ["Hm", "Half an answer", "Again", "A whole one"]);
    }

    #[test]
    fn compaction_feedback_is_live_only_and_distinguishes_failure_from_cancellation() {
        let cfg = SpawnConfig {
            turn: TurnConfig::default(),
            cwd: String::new(),
            resume: None,
            copy: false,
            mcp: Vec::new(),
            codex: Default::default(),
            saved_controls: Vec::new(),
        };
        let mut driver = Acp::new("opencode", &cfg, None, 0);
        let (io, events) = Io::for_test();
        driver.replaying = true;
        driver.on_update(&json!({"sessionUpdate":"compaction_update","status":"completed"}), &io);
        driver.replaying = false;
        driver.on_update(&json!({"sessionUpdate":"compaction_update","status":"in_progress"}), &io);
        driver.on_update(&json!({"sessionUpdate":"session_info_update","_meta":{"opencode/compaction":{"status":"failed","error":{"message":"offline"}}}}), &io);
        driver.on_update(&json!({"sessionUpdate":"compaction_update","status":"cancelled"}), &io);
        assert_eq!(
            events.try_iter().map(|m| m.event).collect::<Vec<_>>(),
            vec![
                AgentEvent::Status(Some("Compacting conversation".into())),
                AgentEvent::Status(None),
                AgentEvent::Notice { text: "Couldn’t compact the conversation: offline".into(), error: true },
                AgentEvent::Status(None),
                AgentEvent::Notice { text: "Compacting was canceled.".into(), error: false },
            ]
        );
    }

    #[test]
    fn a_new_session_without_an_id_does_not_use_the_old_session() {
        for resume in [None, Some("old-session".into())] {
            let saved = resume.is_some();
            let cfg = SpawnConfig {
                turn: TurnConfig::default(),
                cwd: String::new(),
                resume,
                copy: false,
                mcp: Vec::new(),
                codex: Default::default(),
                saved_controls: Vec::new(),
            };
            let mut driver = Acp::new("opencode", &cfg, None, 0);
            let (mut io, events) = Io::for_test();
            driver.start(&mut io);
            driver.command(Cmd::Prompt { seq: 1, prompt: Prompt::new("hello", Vec::new()), cfg: cfg.turn }, &mut io);
            driver.line(r#"{"id":1,"result":{"protocolVersion":1}}"#, &mut io);
            driver.line(r#"{"id":2,"result":{}}"#, &mut io);
            let events: Vec<_> = events.try_iter().map(|m| m.event).collect();
            // An agent that can't open a saved session starts again with what was said, not without it.
            if saved {
                assert!(
                    matches!(events.as_slice(), [.., AgentEvent::ResumeLost { prompts }] if prompts.len() == 1),
                    "{events:?}"
                );
                continue;
            }
            assert!(events.iter().any(|e| matches!(e, AgentEvent::TurnDone { error: Some(why), stopped: false } if why.contains("didn’t open a conversation"))), "{events:?}");
            assert!(events.contains(&AgentEvent::Idle { through: 1 }));
            assert!(!events.iter().any(|e| matches!(e, AgentEvent::Session(_))));
        }
    }

    #[test]
    fn a_one_word_title_gives_way_to_the_file_but_not_a_shell_command() {
        let read = json!({"kind": "read", "title": "read", "locations": [{"path": "/repo/src/a.rs"}]});
        assert_eq!(super::describe(&read, "/repo"), ("Read".into(), "src/a.rs".into()));
        let shell = json!({"kind": "execute", "title": "ls", "locations": [{"path": "/repo"}]});
        assert_eq!(super::describe(&shell, "/repo"), ("Shell".into(), "ls".into()));
        let titled = json!({"kind": "edit", "title": "Edit a.rs", "locations": [{"path": "/repo/a.rs"}]});
        assert_eq!(super::describe(&titled, "/repo"), ("Edit".into(), "Edit a.rs".into()));
        // OpenCode names the tool before the agent has written what goes in it, and that can take a
        // while for a whole page: it's "Editing a file", not "Editing write".
        for (kind, tool, name) in
            [("edit", "write", "Edit"), ("edit", "apply_patch", "Edit"), ("execute", "bash", "Shell")]
        {
            let begun = json!({ "title": tool, "kind": kind, "status": "pending", "locations": [], "rawInput": {} });
            assert_eq!(super::describe(&begun, "/repo"), (name.into(), String::new()));
        }
    }

    #[test]
    fn a_script_is_known_by_the_tools_it_calls() {
        let cfg = SpawnConfig {
            turn: TurnConfig::default(),
            cwd: String::new(),
            resume: None,
            copy: false,
            mcp: Vec::new(),
            codex: Default::default(),
            saved_controls: Vec::new(),
        };
        let mut driver = Acp::new("opencode", &cfg, None, 0);
        let (io, events) = Io::for_test();
        // As OpenCode 2.6.7 sends them: the call, its code, and how it went.
        let mut script = |id: &str, code: &str, ran: Value| {
            for update in [
                json!({"sessionUpdate": "tool_call", "toolCallId": id, "name": "execute", "title": "execute", "kind": "other", "status": "pending", "locations": [], "rawInput": {}}),
                json!({"sessionUpdate": "tool_call_update", "toolCallId": id, "status": "in_progress", "kind": "other", "title": "execute", "locations": [], "rawInput": {"code": code}}),
                json!({"sessionUpdate": "tool_call_update", "toolCallId": id, "status": "completed", "locations": [], "content": [], "rawOutput": {"metadata": ran}}),
            ] {
                driver.on_update(&update, &io);
            }
            events
                .try_iter()
                .map(|m| match m.event {
                    AgentEvent::Tool(p) => (p.name.unwrap_or_default(), p.state),
                    other => panic!("{other:?}"),
                })
                .collect::<Vec<_>>()
        };
        let ran = |tools: &[(&str, &str)]| json!({"toolCalls": tools.iter().map(|(tool, status)| json!({"tool": tool, "status": status})).collect::<Vec<_>>(), "truncated": false});
        let said = |names: [&str; 3], state| {
            names.into_iter().zip([None, None, Some(state)]).map(|(n, s)| (n.to_owned(), s)).collect::<Vec<_>>()
        };

        // A change is the news over the looks around it.
        let code = "const b = await tools.molly.board_read({});\nawait tools.molly.board_edit({ edits });\nreturn tools.molly.board_look({});";
        let all = ran(&[
            ("molly.board_read", "completed"),
            ("molly.board_edit", "completed"),
            ("molly.board_look", "completed"),
        ]);
        assert_eq!(script("a", code, all), said(["Tool", "molly · board_edit", "molly · board_edit"], ToolState::Done));
        // What it ran counts, not all its code names. A tool that failed was no more than tried.
        let some = ran(&[("molly.board_read", "completed"), ("molly.board_edit", "error")]);
        assert_eq!(
            script("b", code, some),
            said(["Tool", "molly · board_edit", "molly · board_read"], ToolState::Done)
        );
        // The script stopped on an error, which OpenCode calls completed.
        let mut failed = ran(&[("molly.board_edit", "error")]);
        failed["error"] = json!(true);
        assert_eq!(
            script("c", code, failed),
            said(["Tool", "molly · board_edit", "molly · board_edit"], ToolState::Failed)
        );
        // Finding out which tools there are, and someone else's tool.
        assert_eq!(script("d", "return search({ namespace: \"molly\" })", ran(&[("search", "completed")])), {
            let mut all = said(["Tool", "Tool", ""], ToolState::Done);
            all[2].0.clear();
            all
        });
        let theirs = script("e", "tools[\"my-docs\"]['find page']({})", ran(&[("my-docs.find page", "completed")]));
        assert_eq!(theirs, said(["Tool", "my-docs · find page", "my-docs · find page"], ToolState::Done));
    }

    #[test]
    fn opencodes_todo_list_is_its_plan_and_its_task_an_agent() {
        let cfg = SpawnConfig {
            turn: TurnConfig::default(),
            cwd: String::new(),
            resume: None,
            copy: false,
            mcp: Vec::new(),
            codex: Default::default(),
            saved_controls: Vec::new(),
        };
        let mut driver = Acp::new("opencode", &cfg, None, 0);
        let (io, events) = Io::for_test();
        // As OpenCode 1.19.6 sends them.
        let todos = json!([{"content": "Name the plants", "status": "completed", "priority": "high"}, {"content": "Fill in the months", "status": "in_progress", "priority": "high"}]);
        for update in [
            json!({"sessionUpdate": "tool_call", "toolCallId": "c0", "title": "todowrite", "kind": "other", "status": "pending", "locations": [], "rawInput": {}}),
            json!({"sessionUpdate": "tool_call_update", "toolCallId": "c0", "status": "in_progress", "kind": "other", "title": "todowrite", "locations": [], "rawInput": {"todos": todos}}),
            json!({"sessionUpdate": "tool_call_update", "toolCallId": "c0", "status": "completed", "title": "1 todos", "content": [{"type": "content", "content": {"type": "text", "text": todos.to_string()}}],
                "rawOutput": {"output": todos.to_string(), "metadata": {"todos": todos, "truncated": false}}}),
        ] {
            driver.on_update(&update, &io);
        }
        let plans: Vec<Vec<PlanStatus>> = events
            .try_iter()
            .map(|m| match m.event {
                AgentEvent::Plan(entries) => entries.iter().map(|e| e.status).collect(),
                other => panic!("the list is only a plan: {other:?}"),
            })
            .collect();
        assert_eq!(plans, vec![vec![PlanStatus::Completed, PlanStatus::InProgress]; 2]);

        let input =
            json!({"description": "Check the page on a phone", "prompt": "Check it", "subagent_type": "general"});
        for update in [
            json!({"sessionUpdate": "tool_call", "toolCallId": "t0", "title": "task", "kind": "think", "status": "pending", "locations": [], "rawInput": {}}),
            json!({"sessionUpdate": "tool_call_update", "toolCallId": "t0", "status": "in_progress", "kind": "think", "title": "Check the page on a phone", "locations": [], "rawInput": input}),
            json!({"sessionUpdate": "tool_call_update", "toolCallId": "t0", "status": "completed", "title": "Check the page on a phone",
                "content": [{"type": "content", "content": {"type": "text", "text": "<task id=\"ses_1\" state=\"completed\">\n<task_result>\nIt fits.\n</task_result>\n</task>"}}]}),
        ] {
            driver.on_update(&update, &io);
        }
        let calls: Vec<_> = events
            .try_iter()
            .map(|m| match m.event {
                AgentEvent::Tool(p) => (p.name.unwrap_or_default(), p.summary.unwrap_or_default(), p.output),
                other => panic!("{other:?}"),
            })
            .collect();
        let phone = "Check the page on a phone";
        assert_eq!(
            calls,
            [
                ("Task".into(), String::new(), None),
                ("Task".into(), phone.into(), None),
                ("Task".into(), phone.into(), Some("It fits.".into()))
            ]
        );
    }

    #[test]
    fn a_file_opencode_wrote_without_asking_keeps_its_lines_when_it_is_new() {
        let cfg = SpawnConfig {
            turn: TurnConfig::default(),
            cwd: "/work".into(),
            resume: None,
            copy: false,
            mcp: Vec::new(),
            codex: Default::default(),
            saved_controls: Vec::new(),
        };
        let mut driver = Acp::new("opencode", &cfg, None, 0);
        let (io, events) = Io::for_test();
        let mut wrote = |exists: bool| {
            driver.on_update(&json!({"sessionUpdate": "tool_call_update", "toolCallId": "w", "status": "completed", "kind": "edit", "title": "src/a.js",
                "rawInput": {"filePath": "/work/src/a.js", "content": "one\ntwo\n"},
                "content": [{"type": "content", "content": {"type": "text", "text": "Wrote file successfully."}}],
                "rawOutput": {"output": "Wrote file successfully.", "metadata": {"diagnostics": {}, "filepath": "/work/src/a.js", "exists": exists}}}), &io);
            events
                .try_iter()
                .find_map(|m| match m.event {
                    AgentEvent::Tool(p) => Some(p.diffs),
                    _ => None,
                })
                .expect("the step")
        };
        assert_eq!(wrote(false), [FileDiff { path: "src/a.js".into(), patch: "+one\n+two".into() }]);
        assert!(wrote(true).is_empty(), "what an older file had in it is unknown");
    }

    #[test]
    fn a_change_is_known_by_all_the_file_would_hold() {
        let dir = std::env::temp_dir().join(format!("molly-seen-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("a.md"), "one\ntwo\nthree\n").unwrap();
        let seen = |old: &str, new: &str| {
            let call = json!({"content": [{"type": "diff", "path": "a.md", "oldText": old, "newText": new}]});
            seen_writes(&call, dir.to_str().unwrap()).pop().map(|w| w.text)
        };
        assert_eq!(seen("one\ntwo\nthree", "one\n").as_deref(), Some("one\n"), "the whole file");
        assert_eq!(seen("two", "2").as_deref(), Some("one\n2\nthree\n"), "the lines that change");
        assert_eq!(seen("four", "4"), None, "not what's there");
        assert_eq!(seen("e", "E"), None, "it could be any of them");
        assert_eq!(seen("", "all new"), None, "it doesn't say it replaces a file");
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn opencodes_questions_are_asked_one_at_a_time() {
        let cfg = SpawnConfig {
            turn: TurnConfig::default(),
            cwd: String::new(),
            resume: None,
            copy: false,
            mcp: Vec::new(),
            codex: Default::default(),
            saved_controls: Vec::new(),
        };
        let mut driver = Acp::new("opencode", &cfg, None, 0);
        let (mut io, sent, events) = Io::for_test_wire();
        // As OpenCode 2.6.7 sends them.
        let offered = |names: &[&str]| -> Value {
            names.iter().map(|n| json!({"const": n, "title": n, "description": ""})).collect()
        };
        let schema = json!({"type": "object", "required": [], "properties": {
            "q0": {"type": "string", "title": "Style", "description": "What should the page feel like?", "oneOf": offered(&["Warm", "Minimal"])},
            "q0_custom": {"type": "string", "title": "Style (other)", "description": "Type your own answer"},
            "q1": {"type": "array", "title": "Content", "description": "What should it have?", "items": {"anyOf": offered(&["Menu", "Map"])}},
            "q1_custom": {"type": "string", "title": "Content (other)", "description": "Add your own answer"},
            "q2": {"type": "string", "title": "Name", "description": "What is the shop called?", "oneOf": []},
            "q2_custom": {"type": "string", "title": "Name (other)", "description": "Type your own answer"},
        }});
        for update in [
            json!({"sessionUpdate": "tool_call", "toolCallId": "c0", "name": "question", "title": "question", "kind": "other", "status": "pending", "locations": [], "rawInput": {}}),
            json!({"sessionUpdate": "tool_call_update", "toolCallId": "c0", "status": "completed", "locations": [], "content": [{"type": "content", "content": {"type": "text", "text": "User has answered your questions"}}]}),
        ] {
            driver.on_update(&update, &io);
        }
        let shown: Vec<_> = events.try_iter().map(|m| m.event).collect();
        assert!(matches!(shown.as_slice(), [AgentEvent::Text(end)] if end.is_empty()), "the questions say it all");

        let mut ask = |reply: Value| {
            driver.on_request(
                &json!(7),
                "elicitation/create",
                &json!({"mode": "form", "message": "Questions", "requestedSchema": schema}),
                &io,
            );
            let form = events
                .try_iter()
                .find_map(|m| match m.event {
                    AgentEvent::Form { request_id, source, message, fields, url } => Some(crate::thread::Item::Form {
                        request_id,
                        source,
                        message,
                        fields,
                        url,
                        state: crate::thread::FormState::Pending,
                        answers: Vec::new(),
                    }),
                    _ => None,
                })
                .unwrap();
            let asked: Vec<_> =
                form.questions().expect("each is asked on its own").iter().map(|f| f.title.clone()).collect();
            assert_eq!(asked, ["What should the page feel like?", "What should it have?", "What is the shop called?"]);
            assert!(form.questions().unwrap().iter().all(|f| f.open), "in the person's own words too");
            let crate::thread::Item::Form { request_id, .. } = form else { unreachable!() };
            driver.command(Cmd::Form { request_id, reply }, &mut io);
            serde_json::from_str::<Value>(&sent.try_iter().last().unwrap()).unwrap()["result"].clone()
        };
        assert_eq!(
            ask(json!({"action": "accept", "content": {"q0": "Warm", "q1": ["Map", "A photo"], "q2": "The Leaf"}})),
            json!({"action": "accept", "content": {"q0": "Warm", "q1_custom": "A photo", "q1": ["Map"], "q2_custom": "The Leaf"}})
        );
        assert_eq!(
            ask(json!({"action": "accept", "content": {"q0": "Like a garden", "q1": ["Menu"], "q2": "The Leaf"}}))["content"]
                ["q0_custom"],
            "Like a garden"
        );
        // OpenCode ends the turn over a form that's declined.
        assert_eq!(ask(json!({"action": "decline"})), json!({"action": "accept", "content": {}}));

        // Any other form stays one.
        assert!(
            super::questions(&crate::agent::forms::form_fields(
                &json!({"properties": {"repo": {"type": "string"}, "tier": {"type": "string", "enum": ["a"]}}})
            ))
            .is_none()
        );
    }

    #[test]
    fn only_calls_of_outside_tools_are_found_in_code() {
        assert_eq!(
            tools_in("await tools.docs.search({}); tools . tickets\n  .open ({})"),
            [("docs", "search"), ("tickets", "open")]
        );
        assert_eq!(
            tools_in(
                "mytools.docs.search(); x.tools.docs.search(); tools.docs; tools.docs.search; tools[name].go(); tools["
            ),
            []
        );
    }
}

#[cfg(test)]
mod permission_tests {
    use super::*;

    fn choices(list: &[(&str, &str)]) -> Vec<Choice> {
        list.iter()
            .map(|(value, name)| Choice {
                value: (*value).to_owned(),
                name: (*name).to_owned(),
                description: String::new(),
            })
            .collect()
    }

    #[test]
    fn opencode_launches_with_the_chats_permission() {
        use crate::agent::{CodexOptions, SpawnConfig, TurnConfig};
        let opencode = crate::agent::spec("opencode").unwrap();
        let rules = |permission| {
            let cfg = SpawnConfig {
                copy: false,
                turn: TurnConfig { permission, ..TurnConfig::default() },
                cwd: std::env::temp_dir().to_string_lossy().into_owned(),
                resume: None,
                mcp: Vec::new(),
                codex: CodexOptions::default(),
                saved_controls: Vec::new(),
            };
            let (cmd, _) = crate::agent::harness(opencode, Path::new("opencode"), &cfg, 0, &[]);
            let config = cmd
                .get_envs()
                .find(|(k, _)| *k == "OPENCODE_CONFIG_CONTENT")
                .and_then(|(_, v)| v)
                .map(|v| serde_json::from_str::<Value>(&v.to_string_lossy()).unwrap());
            config.map(|c| {
                (
                    c["permission"]["edit"].as_str().unwrap().to_owned(),
                    c["permission"]["bash"].as_str().unwrap().to_owned(),
                )
            })
        };
        if std::env::var_os("OPENCODE_CONFIG_CONTENT").is_none() {
            assert_eq!(
                rules(Permission::Supervised),
                Some(("ask".into(), "ask".into())),
                "Supervised asks before edits and commands"
            );
            assert_eq!(rules(Permission::AcceptEdits), Some(("allow".into(), "ask".into())));
            assert_eq!(rules(Permission::FullAccess), None, "Full access keeps OpenCode's own rules");
        }
        let kept = super::super::opencode_rules(
            Permission::Supervised,
            Some(r#"{"model":"x/y","permission":{"edit":"allow"}}"#),
        )
        .unwrap();
        let kept: Value = serde_json::from_str(&kept).unwrap();
        assert_eq!(
            (kept["model"].as_str(), kept["permission"]["edit"].as_str()),
            (Some("x/y"), Some("ask")),
            "config already set is kept, the permission is the chat's"
        );
        assert_eq!(kept["agent"]["plan"]["permission"]["edit"]["*"], "deny", "Plan stays unable to edit");
    }

    #[test]
    fn a_permission_maps_to_the_agents_own_mode() {
        // Copilot's own permission option.
        let copilot = choices(&[("manual", "Manual"), ("assisted", "Assisted"), ("allow-all", "Allow All")]);
        assert_eq!(Acp::permission_mode(&copilot, Permission::Supervised, false).as_deref(), Some("manual"));
        assert_eq!(Acp::permission_mode(&copilot, Permission::AcceptEdits, false).as_deref(), Some("assisted"));
        assert_eq!(Acp::permission_mode(&copilot, Permission::FullAccess, false).as_deref(), Some("allow-all"));
        // OpenCode's plan and build modes.
        let opencode = choices(&[("plan", "Plan"), ("build", "Build")]);
        assert_eq!(Acp::plan_or_work(&opencode, true).as_deref(), Some("plan"));
        assert_eq!(Acp::plan_or_work(&opencode, false).as_deref(), Some("build"), "leaving Plan leaves plan mode");
        assert_eq!(Acp::permission_mode(&opencode, Permission::FullAccess, false).as_deref(), Some("build"));
        assert_eq!(
            Acp::permission_mode(&opencode, Permission::Supervised, true).as_deref(),
            Some("plan"),
            "Plan mode wins"
        );
        // Grok Build's Ask only reads.
        let grok = choices(&[("agent", "Agent"), ("plan", "Plan"), ("ask", "Ask")]);
        assert_eq!(Acp::permission_mode(&grok, Permission::Supervised, false).as_deref(), Some("agent"));
        assert_eq!(Acp::permission_mode(&grok, Permission::Supervised, true).as_deref(), Some("plan"));
        // Nothing that says it: the agent keeps its mode.
        let odd = choices(&[("alpha", "Alpha"), ("beta", "Beta")]);
        assert_eq!(Acp::permission_mode(&odd, Permission::FullAccess, false), None);
        assert_eq!(Acp::permission_mode(&[], Permission::Supervised, false), None);
    }

    #[test]
    fn first_turn_sets_model_before_applying_effort() {
        let cfg = SpawnConfig {
            copy: false,
            turn: TurnConfig { model: Some("opus".into()), effort: "xhigh".into(), ..TurnConfig::default() },
            cwd: String::new(),
            resume: None,
            mcp: Vec::new(),
            codex: Default::default(),
            saved_controls: Vec::new(),
        };
        let mut driver = Acp::new("opencode", &cfg, None, 0);
        let (mut io, sent, _events) = Io::for_test_wire();
        let drain = || -> Vec<Value> { sent.try_iter().map(|line| serde_json::from_str(&line).unwrap()).collect() };
        driver.start(&mut io);
        driver.command(Cmd::Prompt { seq: 1, prompt: Prompt::new("hello", Vec::new()), cfg: cfg.turn }, &mut io);
        driver.line(r#"{"id":1,"result":{"protocolVersion":1}}"#, &mut io);
        driver.line(
            r#"{"id":2,"result":{"sessionId":"s1","configOptions":[{"id":"model","name":"Model","category":"model","type":"select","currentValue":"deepseek","options":[{"value":"deepseek","name":"DeepSeek"},{"value":"opus","name":"Opus"}]},{"id":"effort","name":"Effort","category":"thought_level","type":"select","currentValue":"default","options":[{"value":"low","name":"Low"},{"value":"high","name":"High"},{"value":"default","name":"Default"}]}]}}"#,
            &mut io,
        );
        // Only model selection is sent first; effort waits for the new model's options, and prompt waits for both.
        let batch1 = drain();
        let methods1: Vec<_> = batch1.iter().map(|v| v["method"].as_str().unwrap()).collect();
        assert_eq!(methods1, ["initialize", "session/new", "session/set_config_option"]);
        assert_eq!(batch1[2]["params"]["configId"], "model");
        assert_eq!(batch1[2]["params"]["value"], "opus");

        driver.line(
            r#"{"id":3,"result":{"configOptions":[{"id":"model","name":"Model","category":"model","type":"select","currentValue":"opus","options":[{"value":"deepseek","name":"DeepSeek"},{"value":"opus","name":"Opus"}]},{"id":"effort","name":"Effort","category":"thought_level","type":"select","currentValue":"default","options":[{"value":"low","name":"Low"},{"value":"high","name":"High"},{"value":"xhigh","name":"Xhigh"},{"value":"default","name":"Default"}]}]}}"#,
            &mut io,
        );
        let batch2 = drain();
        assert_eq!(batch2.len(), 1);
        assert_eq!(batch2[0]["method"], "session/set_config_option");
        assert_eq!(batch2[0]["params"]["configId"], "effort");
        assert_eq!(batch2[0]["params"]["value"], "xhigh");

        driver.line(
            r#"{"id":4,"result":{"configOptions":[{"id":"model","name":"Model","category":"model","type":"select","currentValue":"opus","options":[{"value":"deepseek","name":"DeepSeek"},{"value":"opus","name":"Opus"}]},{"id":"effort","name":"Effort","category":"thought_level","type":"select","currentValue":"xhigh","options":[{"value":"low","name":"Low"},{"value":"high","name":"High"},{"value":"xhigh","name":"Xhigh"},{"value":"default","name":"Default"}]}]}}"#,
            &mut io,
        );
        let batch3 = drain();
        assert_eq!(batch3.len(), 1);
        assert_eq!(batch3[0]["method"], "session/prompt");
    }

    /// OpenCode's answers: a model comes with levels of its own and starts at the first.
    fn options(id: u64, model: &str, efforts: &[&str], effort: &str) -> String {
        let choices = |values: &[&str]| values.iter().map(|v| json!({ "value": v, "name": v })).collect::<Vec<_>>();
        let mut all = vec![
            json!({ "id": "model", "name": "Model", "category": "model", "type": "select", "currentValue": model, "options": choices(&["muse", "hy4", "plain"]) }),
        ];
        if !efforts.is_empty() {
            all.push(json!({ "id": "effort", "name": "Effort", "category": "thought_level", "type": "select", "currentValue": effort, "options": choices(efforts) }));
        }
        json!({ "id": id, "result": { "configOptions": all } }).to_string()
    }

    #[test]
    fn a_reopened_chat_runs_the_model_and_level_it_shows() {
        // Agents open an earlier session in one of two ways.
        for caps in [json!({ "loadSession": true }), json!({ "sessionCapabilities": { "resume": {} } })] {
            let saved = |id: &str, kind, current: &str| Control {
                id: id.into(),
                name: id.into(),
                kind,
                current: current.into(),
                choices: Vec::new(),
                boolean: false,
            };
            let cfg = SpawnConfig {
                copy: false,
                // Picked while the agent wasn't running.
                turn: TurnConfig { model: Some("hy4".into()), effort: "low".into(), ..TurnConfig::default() },
                cwd: String::new(),
                resume: Some("s1".into()),
                mcp: Vec::new(),
                codex: Default::default(),
                saved_controls: vec![
                    saved("model", ControlKind::Model, "hy4"),
                    saved("effort", ControlKind::Effort, "high"),
                ],
            };
            let mut driver = Acp::new("opencode", &cfg, None, 0);
            let (mut io, sent, events) = Io::for_test_wire();
            let drain = || -> Vec<(String, String)> {
                sent.try_iter()
                    .map(|line| serde_json::from_str::<Value>(&line).unwrap())
                    .map(|v| {
                        (
                            v["method"].as_str().unwrap().to_owned(),
                            v["params"]["value"].as_str().unwrap_or("").to_owned(),
                        )
                    })
                    .collect()
            };
            let set = |value: &str| ("session/set_config_option".to_owned(), value.to_owned());
            driver.start(&mut io);
            driver.command(Cmd::Prompt { seq: 1, prompt: Prompt::new("hello", Vec::new()), cfg: cfg.turn }, &mut io);
            driver.line(
                &json!({ "id": 1, "result": { "protocolVersion": 1, "agentCapabilities": caps } }).to_string(),
                &mut io,
            );
            drain();
            driver.line(&options(2, "muse", &["minimal", "high"], "minimal"), &mut io);
            assert_eq!(drain(), [set("hy4")], "{caps}: the session still had the model from before");
            driver.line(&options(3, "hy4", &["none", "high"], "none"), &mut io);
            assert_eq!(drain(), [set("high")], "{caps}: and the new one starts at its own level");
            driver.line(&options(4, "hy4", &["none", "high"], "high"), &mut io);
            assert_eq!(drain(), [("session/prompt".to_owned(), String::new())], "{caps}");
            let model = events
                .try_iter()
                .filter_map(|m| match m.event {
                    AgentEvent::ModelSelected(id) => Some(id),
                    _ => None,
                })
                .last();
            assert_eq!(model.as_deref(), Some("hy4"));
        }
    }

    #[test]
    fn another_model_keeps_thinking_at_the_chats_level() {
        let cfg = SpawnConfig {
            copy: false,
            turn: TurnConfig { effort: "high".into(), ..TurnConfig::default() },
            cwd: String::new(),
            resume: None,
            mcp: Vec::new(),
            codex: Default::default(),
            saved_controls: Vec::new(),
        };
        let mut driver = Acp::new("opencode", &cfg, None, 0);
        let (mut io, sent, _events) = Io::for_test_wire();
        let sets = || -> Vec<String> {
            sent.try_iter()
                .filter_map(|line| {
                    serde_json::from_str::<Value>(&line).unwrap()["params"]["value"].as_str().map(str::to_owned)
                })
                .collect()
        };
        let pick = |driver: &mut Acp, io: &mut Io, id: &str, value: &str| {
            driver.command(Cmd::SetControl { id: id.into(), value: value.into() }, io)
        };
        driver.start(&mut io);
        driver.line(r#"{"id":1,"result":{"protocolVersion":1}}"#, &mut io);
        let opened =
            options(2, "hy4", &["none", "high"], "high").replace(r#""result":{"#, r#""result":{"sessionId":"s1","#);
        driver.line(&opened, &mut io);
        assert_eq!(sets(), [""; 0]);
        pick(&mut driver, &mut io, "model", "muse");
        driver.line(&options(3, "muse", &["minimal", "low", "medium"], "minimal"), &mut io);
        assert_eq!(sets(), ["muse", "medium"], "its nearest level to High");
        driver.line(&options(4, "muse", &["minimal", "low", "medium"], "medium"), &mut io);
        // Through a model without levels and back.
        pick(&mut driver, &mut io, "model", "plain");
        driver.line(&options(5, "plain", &[], ""), &mut io);
        pick(&mut driver, &mut io, "model", "hy4");
        driver.line(&options(6, "hy4", &["none", "high"], "none"), &mut io);
        assert_eq!(sets(), ["plain", "hy4", "high"]);
        driver.line(&options(7, "hy4", &["none", "high"], "high"), &mut io);
        // A level picked along with the model is the one it gets.
        pick(&mut driver, &mut io, "model", "muse");
        pick(&mut driver, &mut io, "effort", "low");
        driver.line(&options(8, "muse", &["minimal", "low", "medium"], "minimal"), &mut io);
        assert_eq!(sets(), ["muse", "low"]);
    }

    #[test]
    fn full_access_auto_approves_acp_permission_requests() {
        let cfg = SpawnConfig {
            copy: false,
            turn: TurnConfig { permission: Permission::FullAccess, ..TurnConfig::default() },
            cwd: String::new(),
            resume: None,
            mcp: Vec::new(),
            codex: Default::default(),
            saved_controls: Vec::new(),
        };
        let mut driver = Acp::new("opencode", &cfg, None, 0);
        let (mut io, sent, events) = Io::for_test_wire();
        driver.start(&mut io);
        driver.line(r#"{"id":1,"result":{"protocolVersion":1}}"#, &mut io);
        driver.line(r#"{"id":2,"result":{"sessionId":"s1"}}"#, &mut io);
        let _ = sent.try_iter().count();
        let _ = events.try_iter().count();

        driver.line(
            r#"{"jsonrpc":"2.0","id":9,"method":"session/request_permission","params":{"sessionId":"s1","toolCall":{"toolCallId":"tc1","title":"Read outside repo"},"options":[{"optionId":"once","name":"Allow once","kind":"allow_once"},{"optionId":"always","name":"Allow always","kind":"allow_always"},{"optionId":"reject","name":"Reject","kind":"reject_once"}]}}"#,
            &mut io,
        );
        let replies: Vec<Value> = sent.try_iter().map(|line| serde_json::from_str(&line).unwrap()).collect();
        assert_eq!(replies.len(), 1);
        assert_eq!(replies[0]["id"], 9);
        assert_eq!(replies[0]["result"]["outcome"]["outcome"], "selected");
        assert_eq!(replies[0]["result"]["outcome"]["optionId"], "once", "a lasting rule would outlive Full access");
        assert!(
            !events.try_iter().any(|e| matches!(e.event, AgentEvent::Approval { .. })),
            "FullAccess must not emit a pending approval prompt"
        );
    }

    #[test]
    fn a_stricter_agent_mode_ends_full_access() {
        let cfg = SpawnConfig {
            copy: false,
            turn: TurnConfig { permission: Permission::FullAccess, ..TurnConfig::default() },
            cwd: String::new(),
            resume: None,
            mcp: Vec::new(),
            codex: Default::default(),
            saved_controls: Vec::new(),
        };
        let mut driver = Acp::new("copilot", &cfg, None, 0);
        assert!(driver.waives_approval(), "an agent without modes follows Molly's permission");
        driver.controls = vec![Control {
            id: "mode".into(),
            name: "Mode".into(),
            kind: ControlKind::Mode,
            current: "allow-all".into(),
            boolean: false,
            choices: choices(&[("manual", "Manual"), ("allow-all", "Allow All")]),
        }];
        assert!(driver.waives_approval());
        driver.controls[0].current = "manual".into();
        assert!(!driver.waives_approval(), "the mode says it asks, so it asks");
    }

    /// What OpenCode asks, as it reaches the card: the tool, what it's about, its details, and
    /// what "always" says it covers.
    fn opencode_asks(call: Value) -> [String; 4] {
        let cfg = SpawnConfig {
            copy: false,
            turn: TurnConfig::default(),
            cwd: "/w/copy".into(),
            resume: None,
            mcp: Vec::new(),
            codex: Default::default(),
            saved_controls: Vec::new(),
        };
        let mut driver = Acp::new("opencode", &cfg, None, 0);
        let (mut io, _sent, events) = Io::for_test_wire();
        driver.line(&json!({"jsonrpc": "2.0", "id": 9, "method": "session/request_permission", "params": {"sessionId": "s1", "toolCall": call, "options": [
            {"optionId": "once", "name": "Allow once", "kind": "allow_once"}, {"optionId": "always", "name": "Always allow", "kind": "allow_always"}, {"optionId": "reject", "name": "Reject", "kind": "reject_once"}]}}).to_string(), &mut io);
        events
            .try_iter()
            .find_map(|e| match e.event {
                AgentEvent::Approval { tool, summary, detail, options, .. } => {
                    Some([tool, summary, detail, options[1].rule.clone().unwrap_or_default()])
                }
                _ => None,
            })
            .expect("a card")
    }

    #[test]
    fn opencode_leaving_its_folder_asks_for_the_folder_in_words() {
        let file = opencode_asks(
            json!({"toolCallId": "t1", "kind": "other", "title": "/w/app", "locations": [{"path": "/w/app/shopping.md"}, {"path": "/w/app"}],
            "rawInput": {"filepath": "/w/app/shopping.md", "parentDir": "/w/app"}}),
        );
        assert_eq!(file, ["Folder", "/w/app", "shopping.md", "anything there, for chats in this folder"]);
        let command = opencode_asks(json!({"toolCallId": "t2", "kind": "other", "title": "ls /w/app /w/web",
            "rawInput": {"command": "ls /w/app /w/web", "directories": ["/w/app", "/w/web"], "patterns": ["/w/app/*", "/w/web/*"]}}));
        assert_eq!(
            command,
            ["Folder", "/w/app and /w/web", "ls /w/app /w/web", "anything there, for chats in this folder"]
        );
    }

    #[test]
    fn opencodes_always_says_how_much_it_goes_on_allowing() {
        let rule = |kind: &str, input: Value| {
            opencode_asks(json!({"toolCallId": "t", "kind": kind, "title": input["command"].as_str().unwrap_or("notes.md"), "rawInput": input}))[3].clone()
        };
        assert_eq!(
            rule("edit", json!({"filepath": "/w/copy/notes.md", "diff": ""})),
            "every file change, in this folder"
        );
        assert_eq!(
            rule("execute", json!({"command": "cargo test"})),
            "commands that start like this one, in this folder"
        );
        assert_eq!(
            rule("execute", json!({"command": "rm -rf dist && npm run build"})),
            "commands that start like any part of this one, in this folder"
        );
        assert_eq!(rule("fetch", json!({"url": "https://docs.rs"})), "every web page, in this folder");
        assert_eq!(rule("other", json!({"name": "x"})), "every request of this kind, in this folder");
    }

    #[test]
    fn a_permission_card_shows_what_the_tool_was_called_with() {
        let input = json!({ "repo": "molly", "force": true });
        let call = json!({ "title": "push", "rawInput": input });
        assert_eq!(serde_json::from_str::<Value>(&raw_detail(&call)).unwrap(), input);
        assert_eq!(raw_detail(&json!({ "rawInput": { "command": "ls" } })), "ls");
        let edit =
            json!({ "rawInput": input, "content": [{ "type": "diff", "path": "a", "oldText": "a", "newText": "b" }] });
        assert_eq!(raw_detail(&edit), "", "the diff already shows it");
        let places = json!({ "title": "/x", "locations": [{ "path": "/x/a" }, { "path": "/x/b" }] });
        assert_eq!(raw_detail(&places), "/x/a\n/x/b");
    }
}
