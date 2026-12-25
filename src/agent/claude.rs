//! Claude Code through its documented headless mode (`claude -p` with stream-json in and out).
//! Molly runs the user's own unmodified `claude` binary under the selected
//! profile and uses the control channel the CLI exposes on stdio:
//! `initialize` (slash commands and models), `can_use_tool` approvals (with the CLI's own
//! "always allow" suggestions), `set_permission_mode`, `set_model` and `interrupt`.

use std::collections::{HashMap, HashSet};
use std::path::Path;
use std::process::Command;

use serde_json::{Value, json};

use super::conn::{Cmd, Driver, Io};
use super::models::ModelOption;
use super::{AgentEvent, SpawnConfig, ToolPatch, TurnConfig, diff, summarize_tool};
use crate::state::Permission;
use crate::thread::{
    ApprovalOption, FieldKind, FieldOption, FormField, OptionKind, PlanEntry, PlanStatus, Prompt, SlashCommand,
    ToolState, Usage,
};

pub fn command(bin: &Path, cfg: &SpawnConfig) -> Command {
    let mut cmd = crate::desktop::command(bin);
    cmd.args([
        "-p",
        "--input-format",
        "stream-json",
        "--output-format",
        "stream-json",
        "--verbose",
        "--include-partial-messages",
        "--permission-prompt-tool",
        "stdio",
        "--permission-mode",
        permission_mode(cfg.turn.permission, cfg.turn.plan),
    ]);
    if !cfg.turn.effort.is_empty() {
        cmd.args(["--effort", &cfg.turn.effort]);
    }
    // A question's answers can come with a sketch of each, which the chat box shows side by side.
    cmd.env("CLAUDE_CODE_QUESTION_PREVIEW_FORMAT", "markdown");
    // Full access needs the CLI's opt-in at launch: without it, switching to it later is refused.
    if cfg.turn.permission == Permission::FullAccess {
        cmd.arg("--allow-dangerously-skip-permissions");
    }
    if let Some(m) = &cfg.turn.model {
        cmd.args(["--model", m]);
    }
    // Session-only settings: fast mode (which needs the session's opt-in as well) and
    // Ultracode, neither written to the person's own settings.
    let mut session = serde_json::Map::new();
    if cfg.turn.fast_tier.is_some() {
        session.insert("fastMode".into(), json!(true));
        session.insert("fastModePerSessionOptIn".into(), json!(true));
    }
    // Off is sent too: the person's own Claude settings may turn it on.
    if let Some(on) = cfg.turn.ultracode {
        session.insert("ultracode".into(), json!(on));
    }
    if !session.is_empty() {
        cmd.args(["--settings", &Value::Object(session).to_string()]);
    }
    if !cfg.turn.thinking {
        cmd.args(["--thinking", "disabled"]);
    }
    if let Some(window) = cfg.turn.auto_compact {
        cmd.args(["--autocompact", &window.to_string()]);
    }
    if let Some(sid) = &cfg.resume {
        cmd.args(["--resume", sid]);
        if cfg.copy {
            cmd.arg("--fork-session");
        }
    }
    cmd.current_dir(&cfg.cwd);
    // Molly's own tool server (browser and delegation) reaches Claude Code here; its other MCP
    // servers stay in Claude's own settings.
    let ours: Vec<crate::mcp::McpServer> =
        cfg.mcp.iter().filter(|s| s.name == crate::browser_agent::SERVER).cloned().collect();
    if let Some(config) = crate::mcp::claude_config(&ours) {
        cmd.args(["--mcp-config", &config.to_string()]);
        // The tools run without a further prompt; the server itself gates what they may do.
        cmd.args(["--allowedTools", "mcp__molly"]);
    }
    // A Molly started from inside a Claude Code session must not look nested to its children.
    cmd.env_remove("CLAUDECODE");
    cmd
}

/// What always allowing it would go on allowing, and where, in words. A rule Claude Code saves in
/// a project is for the folder it works in, `cwd`. Anything unfamiliar is shown whole, as it came.
fn permission_rule(suggestions: &Value, cwd: &str) -> String {
    let folder = std::path::Path::new(cwd).file_name().map_or(cwd.into(), |n| n.to_string_lossy());
    let part = |change: &Value| {
        if change["type"] == "setMode" && change["mode"] == "acceptEdits" && change["destination"] == "session" {
            return Some("file edits, until this turn ends".to_owned());
        }
        let place = match change["destination"].as_str()? {
            "session" => "in this chat".to_owned(),
            "localSettings" => format!("in the {folder} folder, for you"),
            "projectSettings" => format!("in the {folder} folder, for everyone who shares it"),
            "userSettings" => "in every project".to_owned(),
            _ => return None,
        };
        let what: Vec<String> = match change["type"].as_str()? {
            "addRules" if change["behavior"] == "allow" => {
                let rules: Vec<_> = change["rules"]
                    .as_array()?
                    .iter()
                    .map(|rule| Some((rule["toolName"].as_str()?, rule["ruleContent"].as_str().unwrap_or(""))))
                    .collect::<Option<_>>()?;
                let starts: Vec<_> = rules
                    .iter()
                    .filter_map(|&(tool, pattern)| command_start(tool, pattern))
                    .map(|s| format!("“{s}”"))
                    .collect();
                let others = rules
                    .iter()
                    .filter(|(tool, pattern)| command_start(tool, pattern).is_none())
                    .map(|&(tool, pattern)| rule_words(tool, pattern));
                starts_with(&starts).into_iter().chain(others).collect()
            }
            "addDirectories" => change["directories"]
                .as_array()?
                .iter()
                .map(|dir| Some(format!("working in {}", dir.as_str()?)))
                .collect::<Option<_>>()?,
            _ => return None,
        };
        (!what.is_empty()).then(|| format!("{}, {place}", what.join(" and ")))
    };
    let parts: Option<Vec<String>> = suggestions.as_array().and_then(|all| all.iter().map(part).collect());
    parts
        .map(|parts| parts.join("; "))
        .unwrap_or_else(|| serde_json::to_string_pretty(suggestions).unwrap_or_else(|_| suggestions.to_string()))
}

/// What a rule's commands start with, when that's all it says about them.
fn command_start<'a>(tool: &str, pattern: &'a str) -> Option<&'a str> {
    pattern
        .strip_suffix(":*")
        .or_else(|| pattern.strip_suffix(" *"))
        .filter(|start| tool == "Bash" && !start.contains('*'))
}

/// One line for every way a command may start, so a command of several parts names them all.
fn starts_with(starts: &[String]) -> Option<String> {
    let (last, rest) = starts.split_last()?;
    let all = if rest.is_empty() { last.clone() } else { format!("{} or {last}", rest.join(", ")) };
    Some(format!("commands that start with {all}"))
}

/// One of Claude Code's rules, such as `Bash(cargo test:*)`, in words.
fn rule_words(tool: &str, pattern: &str) -> String {
    match (tool, pattern) {
        ("Bash", "" | "*") => "every command".into(),
        ("Bash", _) if !pattern.contains('*') => format!("the command “{pattern}”"),
        ("WebSearch", "") => "web searches".into(),
        ("WebFetch", _) if pattern.starts_with("domain:") => format!("pages on {}", &pattern["domain:".len()..]),
        (_, "") => format!("every use of {tool}"),
        _ => format!("{tool}({pattern})"),
    }
}

/// What the card adds to a command or change.
fn beyond(tool: &str, input: &Value) -> Option<&'static str> {
    let every = |edit: &Value| edit["replace_all"] == true;
    match tool {
        "Bash" if input["dangerouslyDisableSandbox"] == true => Some("outside Claude’s sandbox"),
        "Edit" if every(input) => Some("every match in the file"),
        "MultiEdit" if input["edits"].as_array().is_some_and(|e| e.iter().any(every)) => {
            Some("every match in the file")
        }
        _ => None,
    }
}

fn permission_mode(p: Permission, plan: bool) -> &'static str {
    if plan {
        return "plan";
    }
    match p {
        Permission::Supervised => "manual",
        Permission::AcceptEdits => "acceptEdits",
        Permission::Auto => "auto",
        Permission::FullAccess => "bypassPermissions",
    }
}

/// A prompt as a stream-json user message: plain text, or content blocks with the attached
/// pictures inline and other files listed by path for Claude to read.
pub fn user_line(prompt: &Prompt, uuid: &str) -> String {
    let content = if prompt.files.is_empty() {
        Value::String(prompt.text.clone())
    } else {
        let images: Vec<(&crate::thread::Attachment, (String, String))> =
            prompt.files.iter().filter_map(|f| super::image_base64(f).map(|d| (f, d))).collect();
        let inlined: Vec<&crate::thread::Attachment> = images.iter().map(|(f, _)| *f).collect();
        let mut blocks: Vec<Value> = images
            .iter()
            .map(|(_, (mime, data))| json!({ "type": "image", "source": { "type": "base64", "media_type": mime, "data": data } }))
            .collect();
        let text = super::prompt_text(prompt, &inlined);
        if !text.trim().is_empty() {
            blocks.push(json!({ "type": "text", "text": text }));
        }
        Value::Array(blocks)
    };
    json!({
        "type": "user",
        "uuid": uuid,
        "message": { "role": "user", "content": content },
        "parent_tool_use_id": null,
    })
    .to_string()
}

/// A random (v4) UUID for a prompt, so the CLI's results can say which prompts they answer.
fn new_uuid() -> String {
    use std::hash::{BuildHasher, Hasher};
    let half = || {
        let mut h = std::collections::hash_map::RandomState::new().build_hasher();
        h.write_u128(std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_nanos()));
        h.finish()
    };
    let (a, b) = (half(), half());
    format!(
        "{:08x}-{:04x}-4{:03x}-{:04x}-{:012x}",
        a >> 32,
        (a >> 16) & 0xffff,
        a & 0x0fff,
        0x8000 | ((b >> 48) & 0x3fff),
        b & 0xffff_ffff_ffff
    )
}

/// What `get_context_usage` is sent for. Its failure is no one's problem but the card's.
const CONTEXT: &str = "read the context";

struct Pending {
    tool: String,
    input: Value,
    suggestions: Value,
}

/// An `AskUserQuestion` call's questions as a form's, each under its place in the list.
fn questions(input: &Value) -> Vec<FormField> {
    input["questions"]
        .as_array()
        .into_iter()
        .flatten()
        .enumerate()
        .map(|(at, q)| {
            let options: Vec<_> = q["options"]
                .as_array()
                .into_iter()
                .flatten()
                .filter_map(|o| {
                    let label = o["label"].as_str()?.to_owned();
                    let words = |key: &str| o[key].as_str().unwrap_or("").to_owned();
                    Some(FieldOption {
                        value: label.clone(),
                        label,
                        description: words("description"),
                        preview: words("preview"),
                    })
                })
                .collect();
            FormField {
                key: at.to_string(),
                title: q["question"].as_str().unwrap_or("Claude has a question").to_owned(),
                description: String::new(),
                kind: if options.is_empty() {
                    FieldKind::Text { format: None, min_len: None, max_len: None }
                } else if q["multiSelect"] == true {
                    FieldKind::Multi { options, min: None, max: None }
                } else {
                    FieldKind::Choice { options }
                },
                required: true,
                default: None,
                secret: false,
                open: true,
            }
        })
        .collect()
}

/// What Claude Code hears about them: its own input with the answers added, or that they were skipped.
fn answered(mut input: Value, reply: &Value) -> Value {
    if reply["action"] != "accept" {
        return json!({ "behavior": "deny", "message": "The user skipped the question." });
    }
    let mut answers = serde_json::Map::new();
    for (at, q) in input["questions"].as_array().into_iter().flatten().enumerate() {
        let answer = match &reply["content"][at.to_string()] {
            Value::String(one) => one.clone(),
            Value::Array(several) => several.iter().filter_map(Value::as_str).collect::<Vec<_>>().join(", "),
            _ => continue,
        };
        answers.insert(q["question"].as_str().unwrap_or("").to_owned(), Value::String(answer));
    }
    input["answers"] = Value::Object(answers);
    json!({ "behavior": "allow", "updatedInput": input })
}

pub struct Claude {
    cwd: String,
    /// Prompts written (uuid, prompt) that no `result` has answered yet.
    open: Vec<(String, Prompt)>,
    /// Control requests Molly sent, by id: what each was for (to explain a failure).
    sent_controls: HashMap<String, &'static str>,
    /// Open `AskUserQuestion` calls, by request id: what each asked.
    asking: HashMap<String, Value>,
    /// Open MCP forms (elicitations) the CLI passed on, by request id.
    forms: HashSet<String>,
    seq: u64,
    applied: TurnConfig,
    /// The permission mode the CLI is in: an "always allow" answer can move it off `applied`'s.
    mode: String,
    approvals: HashMap<String, Pending>,
    /// Tool calls shown another way (todo lists become the plan, questions a form).
    hidden: HashSet<String>,
    next_request: u64,
    stopping: bool,
    /// Token counts of the latest model request: what the context holds now.
    last_usage: Value,
    /// How much the model's context holds, from the last turn that said.
    window: u64,
    /// From the latest `rate_limit_event`: rejected (no overage), and when it resets.
    limit_rejected: bool,
    limit_reset: Option<u64>,
    /// This turn's reply was the CLI's limit message.
    limit_said: bool,
    reply_seen: bool,
}

impl Claude {
    pub fn new(cfg: &SpawnConfig) -> Claude {
        Claude {
            cwd: cfg.cwd.clone(),
            open: Vec::new(),
            sent_controls: HashMap::new(),
            asking: HashMap::new(),
            forms: HashSet::new(),
            seq: 0,
            applied: cfg.turn.clone(),
            mode: permission_mode(cfg.turn.permission, cfg.turn.plan).to_owned(),
            approvals: HashMap::new(),
            hidden: HashSet::new(),
            next_request: 1,
            stopping: false,
            last_usage: Value::Null,
            window: 0,
            limit_rejected: false,
            limit_reset: None,
            limit_said: false,
            reply_seen: false,
        }
    }

    fn control(&mut self, io: &Io, request: Value, purpose: &'static str) {
        let id = format!("molly-{}", self.next_request);
        self.next_request += 1;
        self.sent_controls.insert(id.clone(), purpose);
        io.send(&json!({ "type": "control_request", "request_id": id, "request": request }));
    }

    fn respond(io: &Io, request_id: &str, response: Value) {
        io.send(&json!({
            "type": "control_response",
            "response": { "subtype": "success", "request_id": request_id, "response": response },
        }));
    }

    /// Brings the running session in line with the composer before a prompt.
    fn apply(&mut self, cfg: TurnConfig, io: &Io) {
        // The model goes first: Claude Code refuses Auto while a model without it is on.
        if cfg.model != self.applied.model {
            let model = cfg.model.clone().unwrap_or_else(|| "default".to_owned());
            self.control(io, json!({ "subtype": "set_model", "model": model }), "switch model");
        }
        self.set_mode(&cfg, io);
        self.applied = cfg;
    }

    /// Puts the CLI in the permission mode `cfg` asks for, if it is in another.
    fn set_mode(&mut self, cfg: &TurnConfig, io: &Io) {
        let mode = permission_mode(cfg.permission, cfg.plan);
        if mode != self.mode {
            self.control(io, json!({ "subtype": "set_permission_mode", "mode": mode }), "switch permission mode");
            self.mode = mode.to_owned();
        }
    }

    /// A turn ended, answering the prompts `answered` (the oldest one if the CLI didn't say).
    fn finish_turn(&mut self, io: &Io, answered: &[String], error: Option<String>) {
        if answered.is_empty() {
            if !self.open.is_empty() {
                self.open.remove(0);
            }
        } else {
            self.open.retain(|(uuid, _)| !answered.contains(uuid));
        }
        let stopped = self.stopping;
        io.emit(AgentEvent::TurnDone { error: if stopped { None } else { error }, stopped });
        if self.open.is_empty() {
            self.settle(io);
        }
    }

    /// Nothing is left to answer: drop stale requests and report idle.
    fn settle(&mut self, io: &Io) {
        self.stopping = false;
        for (rid, _) in self.approvals.drain() {
            io.emit(AgentEvent::ApprovalGone { request_id: rid });
        }
        for rid in self.forms.drain() {
            io.emit(AgentEvent::ApprovalGone { request_id: rid });
        }
        for (rid, _) in self.asking.drain() {
            io.emit(AgentEvent::ApprovalGone { request_id: rid });
        }
        // A mode allowed from a card ends with the turn: the chat's own access applies again.
        let applied = self.applied.clone();
        self.set_mode(&applied, io);
        io.emit(AgentEvent::Idle { through: self.seq });
    }
}

impl Driver for Claude {
    fn start(&mut self, io: &mut Io) {
        io.send(&json!({
            "type": "control_request",
            "request_id": "molly-init",
            "request": { "subtype": "initialize" },
        }));
    }

    fn command(&mut self, cmd: Cmd, io: &mut Io) {
        match cmd {
            Cmd::Prompt { seq, prompt, cfg } => {
                self.apply(cfg, io);
                let uuid = new_uuid();
                io.write(user_line(&prompt, &uuid));
                self.open.push((uuid, prompt));
                self.seq = seq;
            }
            Cmd::Cancel => {
                if !self.open.is_empty() {
                    self.stopping = true;
                    self.control(io, json!({ "subtype": "interrupt" }), "stop");
                }
            }
            Cmd::Answer { request_id, option_id } => {
                let Some(p) = self.approvals.remove(&request_id) else {
                    return;
                };
                let response = match option_id.as_str() {
                    "allow" => json!({ "behavior": "allow", "updatedInput": p.input }),
                    "allow_always" => json!({
                        "behavior": "allow",
                        "updatedInput": p.input,
                        "updatedPermissions": p.suggestions,
                    }),
                    _ => json!({ "behavior": "deny", "message": "The user denied this in Molly." }),
                };
                Self::respond(io, &request_id, response);
                if option_id == "allow_always" {
                    for change in p.suggestions.as_array().into_iter().flatten().filter(|c| c["type"] == "setMode") {
                        if let Some(mode) = change["mode"].as_str() {
                            self.mode = mode.to_owned();
                        }
                    }
                }
                // An approved plan ends plan mode, as it does in the CLI.
                if p.tool == "ExitPlanMode" && option_id == "allow" {
                    let mut next = self.applied.clone();
                    next.plan = false;
                    self.apply(next, io);
                }
            }
            Cmd::Form { request_id, reply } => {
                if let Some(input) = self.asking.remove(&request_id) {
                    Self::respond(io, &request_id, answered(input, &reply));
                } else if self.forms.remove(&request_id) {
                    Self::respond(io, &request_id, reply);
                }
            }
            // "summary" is worked out on this machine; the full answer would count tokens online.
            Cmd::Context => self.control(io, json!({ "subtype": "get_context_usage", "detail": "summary" }), CONTEXT),
            Cmd::SetControl { .. }
            | Cmd::Authenticate { .. }
            | Cmd::AwaitLogin { .. }
            | Cmd::CancelSignIn
            | Cmd::Close => {}
        }
    }

    fn line(&mut self, line: &str, io: &mut Io) {
        let Ok(v) = serde_json::from_str::<Value>(line) else {
            return;
        };
        let kind = v["type"].as_str().unwrap_or("");
        let parent = v["parent_tool_use_id"].as_str().filter(|p| !p.is_empty()).map(str::to_owned);
        let top_level = parent.is_none();
        match kind {
            "system" => match v["subtype"].as_str() {
                Some("init") => {
                    if let Some(sid) = v["session_id"].as_str() {
                        io.emit(AgentEvent::Session(sid.to_owned()));
                    }
                }
                // The last count was of what it just replaced.
                Some("compact_boundary") => match v["compact_metadata"]["post_tokens"].as_u64().filter(|n| *n > 0) {
                    Some(after) => {
                        self.last_usage = json!({ "input_tokens": after });
                        io.emit(AgentEvent::Notice {
                            text: "Claude compacted the conversation to free up context.".into(),
                            error: false,
                        });
                        if self.window > 0 {
                            io.emit(AgentEvent::Usage(Usage { used: after, size: self.window, cost: None }));
                        }
                    }
                    None => {
                        self.last_usage = json!({});
                        io.emit(AgentEvent::Compacted);
                    }
                },
                Some("api_retry") => io.emit(AgentEvent::Status(Some(retry_status(&v)))),
                // The full set of live background tasks (a shell or sub-agent the turn left
                // running): while any runs, the process isn't idle.
                Some("background_tasks_changed") => {
                    let running = v["tasks"]
                        .as_array()
                        .is_some_and(|tasks| tasks.iter().any(|t| !t["ambient"].as_bool().unwrap_or(false)));
                    io.emit(AgentEvent::Background(running));
                }
                _ => {}
            },
            "control_cancel_request" => {
                // The CLI withdrew a permission request (the turn moved on without it).
                let rid = v["request_id"].as_str().unwrap_or("").to_owned();
                if self.approvals.remove(&rid).is_some()
                    || self.forms.remove(&rid)
                    || self.asking.remove(&rid).is_some()
                {
                    io.emit(AgentEvent::ApprovalGone { request_id: rid });
                }
            }
            "command_lifecycle" => {
                // A queued prompt the CLI dropped (a stop with queued prompts) gets no result.
                if v["state"] == "cancelled" {
                    let uuid = v["command_uuid"].as_str().unwrap_or("");
                    let before = self.open.len();
                    self.open.retain(|(u, _)| u != uuid);
                    if before != self.open.len() && self.open.is_empty() {
                        io.emit(AgentEvent::TurnDone { error: None, stopped: true });
                        self.settle(io);
                    }
                }
            }
            "control_response" => {
                let r = &v["response"];
                let rid = r["request_id"].as_str().unwrap_or("");
                if let Some(purpose) = self.sent_controls.remove(rid) {
                    if r["subtype"] == "error" && purpose == "stop" {
                        let why = r["error"].as_str().unwrap_or("it returned an error").to_owned();
                        io.emit(AgentEvent::StopFailed { why });
                    } else if purpose == CONTEXT {
                        // An older Claude Code can't say; the card has its totals either way.
                        if let Some(breakdown) = crate::context_card::claude(&r["response"]) {
                            io.emit(AgentEvent::Context(breakdown));
                        }
                    } else if r["subtype"] == "error" {
                        if purpose == "switch permission mode" {
                            // It kept the mode it had: ask again before the next message.
                            self.mode.clear();
                        }
                        let why = r["error"].as_str().unwrap_or("it returned an error");
                        io.emit(AgentEvent::Notice {
                            text: format!("Claude Code couldn't {purpose}: {why}"),
                            error: true,
                        });
                    }
                }
                if rid == "molly-ultracode" && r["subtype"] == "success" {
                    let applied = &r["response"]["applied"];
                    if applied["ultracodeAvailable"] == false || applied["ultracode"] == false {
                        io.emit(AgentEvent::Notice {
                            text: "Ultracode is off for this chat: Claude Code needs dynamic workflows turned on (/config) and a model that supports them.".into(),
                            error: false,
                        });
                    }
                }
                if rid == "molly-init" && r["subtype"] == "success" {
                    let body = &r["response"];
                    // Asked for fast mode, but the account can't use it: say why once.
                    if self.applied.fast_tier.is_some() && body["fast_mode_state"].as_str() == Some("off") {
                        io.emit(AgentEvent::Notice {
                            text: fast_mode_off(body["fast_mode_disabled_reason"].as_str()),
                            error: false,
                        });
                    }
                    // Ultracode needs dynamic workflows on in Claude Code: check it took.
                    if self.applied.ultracode == Some(true) {
                        io.send(&json!({ "type": "control_request", "request_id": "molly-ultracode", "request": { "subtype": "get_settings" } }));
                    }
                    io.emit(AgentEvent::Commands(commands(&body["commands"])));
                    let models = models(body);
                    if !models.is_empty() {
                        io.emit(AgentEvent::Models { models });
                    }
                }
            }
            "stream_event" if top_level => {
                let ev = &v["event"];
                if ev["type"] == "message_start" {
                    io.emit(AgentEvent::Begun);
                }
                if ev["type"] == "content_block_delta" {
                    let d = &ev["delta"];
                    match d["type"].as_str() {
                        Some("text_delta") => {
                            if let Some(t) = d["text"].as_str() {
                                self.reply_seen |= !t.is_empty();
                                io.emit(AgentEvent::TextDelta(t.to_owned()));
                            }
                        }
                        Some("thinking_delta") => {
                            if let Some(t) = d["thinking"].as_str() {
                                io.emit(AgentEvent::ThoughtDelta(t.to_owned()));
                            }
                        }
                        _ => {}
                    }
                }
            }
            "assistant" if top_level => {
                if v["error"] == "rate_limit" && (self.limit_rejected || crate::limits::says_limit(&reply_text(&v))) {
                    // The CLI's own limit message: the chat shows Molly's limit notice instead.
                    self.limit_said = true;
                    return;
                }
                // The CLI's words for a failed request, written as a reply. The turn ends with the same
                // ones as its error, and the chat says them there.
                if v["is_api_error_message"] == true || v["message"]["model"] == "<synthetic>" && v["error"].is_string()
                {
                    return;
                }
                if v["message"]["usage"].is_object() {
                    self.last_usage = v["message"]["usage"].clone();
                }
                for block in v["message"]["content"].as_array().into_iter().flatten() {
                    match block["type"].as_str() {
                        Some("text") => {
                            let t = block["text"].as_str().unwrap_or("");
                            if !t.trim().is_empty() {
                                self.reply_seen = true;
                                io.emit(AgentEvent::Text(t.to_owned()));
                            }
                        }
                        Some("thinking") => {
                            let t = block["thinking"].as_str().unwrap_or("");
                            io.emit(AgentEvent::Thought(t.to_owned()));
                        }
                        Some("tool_use") => {
                            let id = block["id"].as_str().unwrap_or("").to_owned();
                            let name = block["name"].as_str().unwrap_or("Tool").to_owned();
                            let input = &block["input"];
                            if name == "TodoWrite" {
                                self.hidden.insert(id);
                                io.emit(AgentEvent::Plan(todos(input)));
                                continue;
                            }
                            // The questions and their answers are in the chat already.
                            if name == "AskUserQuestion" {
                                self.hidden.insert(id);
                                continue;
                            }
                            let (summary, _) = summarize_tool(&name, input, &self.cwd);
                            io.emit(AgentEvent::Tool(ToolPatch {
                                diffs: edit_diffs(&name, input, &self.cwd),
                                ..ToolPatch::start(id, name, summary)
                            }));
                        }
                        _ => {}
                    }
                }
            }
            // A sub-agent's own calls (a Task/Agent tool's work): steps inside that tool's row.
            "assistant" => {
                for block in v["message"]["content"].as_array().into_iter().flatten() {
                    if block["type"] != "tool_use" {
                        continue;
                    }
                    let id = block["id"].as_str().unwrap_or("").to_owned();
                    let name = block["name"].as_str().unwrap_or("Tool").to_owned();
                    let (summary, _) = summarize_tool(&name, &block["input"], &self.cwd);
                    io.emit(AgentEvent::Tool(ToolPatch {
                        parent: parent.clone(),
                        ..ToolPatch::start(id, name, summary)
                    }));
                }
            }
            "user" if !top_level => {
                for block in v["message"]["content"].as_array().into_iter().flatten() {
                    if block["type"] != "tool_result" {
                        continue;
                    }
                    let ok = !block["is_error"].as_bool().unwrap_or(false);
                    io.emit(AgentEvent::Tool(ToolPatch {
                        state: Some(if ok { ToolState::Done } else { ToolState::Failed }),
                        parent: parent.clone(),
                        ..ToolPatch::id(block["tool_use_id"].as_str().unwrap_or("").to_owned())
                    }));
                }
            }
            "user" if top_level => {
                for block in v["message"]["content"].as_array().into_iter().flatten() {
                    if block["type"] != "tool_result" {
                        continue;
                    }
                    let id = block["tool_use_id"].as_str().unwrap_or("").to_owned();
                    if self.hidden.contains(&id) {
                        continue;
                    }
                    let ok = !block["is_error"].as_bool().unwrap_or(false);
                    io.emit(AgentEvent::Tool(ToolPatch {
                        state: Some(if ok { ToolState::Done } else { ToolState::Failed }),
                        output: Some(tool_result_text(&block["content"])),
                        ..ToolPatch::id(id)
                    }));
                }
            }
            "control_request" => {
                let request_id = v["request_id"].as_str().unwrap_or("").to_owned();
                let req = &v["request"];
                if req["subtype"] == "can_use_tool"
                    && req["tool_name"] == "AskUserQuestion"
                    && req["input"]["questions"].as_array().is_some_and(|q| !q.is_empty())
                {
                    let input = req["input"].clone();
                    io.emit(AgentEvent::Form {
                        request_id: request_id.clone(),
                        source: "Claude Code".into(),
                        message: String::new(),
                        fields: questions(&input),
                        url: None,
                    });
                    self.asking.insert(request_id, input);
                } else if req["subtype"] == "can_use_tool" {
                    let tool = req["tool_name"].as_str().unwrap_or("Tool").to_owned();
                    let input = req["input"].clone();
                    let suggestions = req["permission_suggestions"].clone();
                    let (summary, detail) = summarize_tool(&tool, &input, &self.cwd);
                    let mut options = vec![ApprovalOption::new("allow", "", OptionKind::AllowOnce)];
                    options[0].rule = beyond(&tool, &input).map(str::to_owned);
                    if suggestions.as_array().is_some_and(|s| !s.is_empty()) && tool != "ExitPlanMode" {
                        options.push(ApprovalOption::always("allow_always", &permission_rule(&suggestions, &self.cwd)));
                    }
                    options.push(ApprovalOption::new("deny", "", OptionKind::RejectOnce));
                    io.emit(AgentEvent::Approval {
                        request_id: request_id.clone(),
                        tool: tool.clone(),
                        summary,
                        detail,
                        diffs: edit_diffs(&tool, &input, &self.cwd),
                        options,
                    });
                    self.approvals.insert(request_id, Pending { tool, input, suggestions });
                } else if req["subtype"] == "elicitation" {
                    // An MCP server asks for details (or a page visit) through the CLI.
                    let source = req["display_name"]
                        .as_str()
                        .or(req["mcp_server_name"].as_str())
                        .filter(|s| !s.trim().is_empty())
                        .unwrap_or("An MCP server")
                        .to_owned();
                    let message = [req["title"].as_str(), req["message"].as_str(), req["description"].as_str()]
                        .into_iter()
                        .flatten()
                        .filter(|s| !s.trim().is_empty())
                        .collect::<Vec<_>>()
                        .join("\n\n");
                    let url = (req["mode"] == "url").then(|| req["url"].as_str().map(str::to_owned)).flatten();
                    self.forms.insert(request_id.clone());
                    io.emit(AgentEvent::Form {
                        request_id,
                        source,
                        message,
                        fields: super::forms::form_fields(&req["requested_schema"]),
                        url,
                    });
                } else {
                    // Requests Molly doesn't serve still need an answer, or the harness waits.
                    io.send(&json!({
                        "type": "control_response",
                        "response": {
                            "subtype": "error",
                            "request_id": request_id,
                            "error": "Molly does not handle this request.",
                        },
                    }));
                }
            }
            "rate_limit_event" => {
                // Kept for the turn's result: overage can carry a rejected turn on.
                let info = &v["rate_limit_info"];
                if let Some(status) = info["status"].as_str() {
                    self.limit_rejected = status == "rejected" && info["overageStatus"] != "allowed";
                    // A warning is about a limit that is only close, and another may be met first.
                    if status == "rejected"
                        && let Some(at) = info["resetsAt"].as_u64()
                    {
                        self.limit_reset = Some(crate::limits::epoch_secs(at));
                    }
                }
            }
            "result" => {
                if v["startup_failure_reason"] == "resume_target_not_found" {
                    // The saved conversation is gone: Molly restarts it fresh with these prompts.
                    let prompts = self.open.drain(..).map(|(_, prompt)| prompt).collect();
                    io.emit(AgentEvent::ResumeLost { prompts });
                    return;
                }
                let answered: Vec<String> = v["user_message_uuids"]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .filter_map(|u| u.as_str().map(str::to_owned))
                    .collect();
                if self.open.is_empty()
                    || (!answered.is_empty() && !self.open.iter().any(|(u, _)| answered.contains(u)))
                {
                    // Already settled (a dropped prompt): nothing left to finish.
                    return;
                }
                let mut usage = result_usage(&v, &self.last_usage);
                if usage.size == 0 {
                    usage.size = self.window;
                }
                self.window = usage.size;
                if self.last_usage.as_object().is_some_and(|u| u.is_empty()) {
                    // It compacted and nothing has counted what's left.
                    self.command(Cmd::Context, io);
                } else {
                    io.emit(AgentEvent::Usage(usage));
                }
                let ok = v["subtype"] == "success" && !v["is_error"].as_bool().unwrap_or(false);
                let error = (!ok).then(|| {
                    v["errors"]
                        .as_array()
                        .and_then(|e| e.iter().filter_map(Value::as_str).next())
                        .or_else(|| v["result"].as_str())
                        .filter(|s| !s.trim().is_empty())
                        .map(str::to_owned)
                        .or_else(|| v["subtype"].as_str().map(|s| s.replace('_', " ")))
                        .unwrap_or_else(|| "Claude stopped with an error and didn’t say why.".to_owned())
                });
                let said = std::mem::take(&mut self.limit_said);
                let limited = !self.stopping
                    && (said || error.as_deref().is_some_and(|e| self.limit_rejected || crate::limits::says_limit(e)));
                self.limit_rejected = false;
                // Some turns deliver the only answer in the final result envelope.
                let seen = std::mem::take(&mut self.reply_seen);
                if ok
                    && !limited
                    && !self.stopping
                    && !seen
                    && let Some(reply) = v["result"].as_str().filter(|r| !r.trim().is_empty())
                {
                    io.emit(AgentEvent::Text(reply.to_owned()));
                }
                if limited {
                    // Older CLIs append the reset to the message: "…limit reached|1749924000".
                    let appended = error
                        .as_deref()
                        .and_then(|e| e.rsplit_once('|'))
                        .and_then(|(_, n)| n.trim().parse::<u64>().ok());
                    io.emit(AgentEvent::Limit {
                        resets_at: appended.map(crate::limits::epoch_secs).or(self.limit_reset),
                    });
                }
                self.finish_turn(io, &answered, if limited { None } else { error });
            }
            _ => {}
        }
    }
}

/// The text blocks of an assistant message.
fn reply_text(v: &Value) -> String {
    v["message"]["content"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|b| b["text"].as_str())
        .collect::<Vec<_>>()
        .join("\n")
}

pub(crate) fn commands(list: &Value) -> Vec<SlashCommand> {
    list.as_array()
        .into_iter()
        .flatten()
        .filter_map(|c| {
            let name = c["name"].as_str()?.to_owned();
            let mut description = c["description"].as_str().unwrap_or("").to_owned();
            if let Some(end) = c["descriptionEnding"].as_str()
                && let Some(trimmed) = description.strip_suffix(end)
            {
                description = trimmed.to_owned();
            }
            Some(SlashCommand { name, description, hint: c["argumentHint"].as_str().unwrap_or("").to_owned() })
        })
        .collect()
}

/// The line shown while Claude Code retries a request (`system/api_retry`), e.g.
/// "Claude Code is retrying (attempt 3 of 10): the API is overloaded".
fn retry_status(v: &Value) -> String {
    let attempt = match (v["attempt"].as_u64(), v["max_retries"].as_u64()) {
        (Some(a), Some(m)) => format!(" (attempt {a} of {m})"),
        (Some(a), None) => format!(" (attempt {a})"),
        _ => String::new(),
    };
    let why = match v["error"].as_str().unwrap_or("") {
        "overloaded" | "overloaded_error" => "the API is overloaded".to_owned(),
        "rate_limit" | "rate_limit_error" => "it hit a rate limit".to_owned(),
        "" | "unknown" => match v["error_status"].as_u64() {
            Some(code) => format!("the API answered {code}"),
            None => "the connection failed".to_owned(),
        },
        other => other.replace('_', " "),
    };
    format!("Claude Code is retrying{attempt}: {why}")
}

/// Why Claude Code left fast mode off, in words.
fn fast_mode_off(reason: Option<&str>) -> String {
    let why = match reason {
        Some("extra_usage_disabled") => "it needs extra usage turned on for your Claude account",
        Some("sdk_opt_in_required") => "this Claude Code didn't accept Molly's opt-in",
        Some(other) => other,
        None => "Claude Code didn't say why",
    };
    format!("Fast mode is off for this chat: {why}. It runs at standard speed.")
}

/// The models the CLI offers this account, in its order (overflow models last).
pub(super) fn models(body: &Value) -> Vec<ModelOption> {
    // "Opt in" only means the session wasn't started with fast mode; Molly opts in when it's on.
    let fast_offered = matches!(body["fast_mode_disabled_reason"].as_str(), None | Some("sdk_opt_in_required"));
    let mut out: Vec<(bool, ModelOption)> = body["models"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|m| {
            let id = m["value"].as_str()?.to_owned();
            if id == "default" {
                return None;
            }
            let efforts: Vec<String> = m["supportedEffortLevels"]
                .as_array()
                .filter(|_| m["supportsEffort"] != false)
                .into_iter()
                .flatten()
                .filter_map(|e| e.as_str().map(str::to_owned))
                .collect();
            // Claude Code runs Ultracode on the models that reach `xhigh`; it has no flag for it.
            let ultracode = efforts.iter().any(|e| e == "xhigh");
            Some((
                m["overflow"].as_bool().unwrap_or(false),
                ModelOption {
                    about: super::models::about(m, m["displayName"].as_str().unwrap_or(&id)),
                    name: m["displayName"].as_str().unwrap_or(&id).to_owned(),
                    id,
                    provider: "claude",
                    provider_default: m["isDefault"] == true,
                    efforts,
                    default_effort: m["defaultEffortLevel"].as_str().map(str::to_owned),
                    fast_tier: (m["supportsFastMode"] == true && fast_offered).then(|| "fast".to_owned()),
                    thinking_off: m["supportsThinkingOff"].as_bool().unwrap_or(false),
                    ultracode,
                    auto_mode: m["supportsAutoMode"] == true,
                    ..Default::default()
                },
            ))
        })
        .collect();
    out.sort_by_key(|(overflow, _)| *overflow);
    out.into_iter().map(|(_, m)| m).collect()
}

pub(crate) fn todos(input: &Value) -> Vec<PlanEntry> {
    input["todos"]
        .as_array()
        .into_iter()
        .flatten()
        .map(|t| PlanEntry {
            content: t["content"].as_str().unwrap_or("").to_owned(),
            status: match t["status"].as_str() {
                Some("completed") => PlanStatus::Completed,
                Some("in_progress") => PlanStatus::InProgress,
                _ => PlanStatus::Pending,
            },
        })
        .collect()
}

/// Diffs for Claude's file tools, from their inputs.
pub(crate) fn edit_diffs(name: &str, input: &Value, cwd: &str) -> Vec<crate::thread::FileDiff> {
    let s = |k: &str| input[k].as_str().unwrap_or("");
    let path = super::relative(s("file_path"), cwd);
    match name {
        "Edit" => vec![diff::file_diff(&path, s("old_string"), s("new_string"))],
        "MultiEdit" => input["edits"]
            .as_array()
            .into_iter()
            .flatten()
            .map(|e| {
                diff::file_diff(&path, e["old_string"].as_str().unwrap_or(""), e["new_string"].as_str().unwrap_or(""))
            })
            .collect(),
        "Write" => vec![diff::file_diff(&path, "", s("content"))],
        _ => Vec::new(),
    }
}

pub(crate) fn tool_result_text(content: &Value) -> String {
    match content {
        Value::String(s) => s.clone(),
        Value::Array(parts) => {
            parts.iter().filter_map(|p| p.get("text").and_then(|t| t.as_str())).collect::<Vec<_>>().join("\n")
        }
        _ => String::new(),
    }
}

/// Context in use after the turn: everything the last request read and wrote, against the
/// model's window. (No cost: on a subscription the CLI's figure is an estimate, not a charge.)
fn result_usage(v: &Value, last: &Value) -> Usage {
    let u = if last.is_object() { last } else { &v["usage"] };
    let n = |k: &str| u[k].as_u64().unwrap_or(0);
    let size = v["modelUsage"]
        .as_object()
        .and_then(|m| m.values().filter_map(|x| x["contextWindow"].as_u64()).max())
        .unwrap_or(0);
    Usage {
        used: n("input_tokens") + n("cache_read_input_tokens") + n("cache_creation_input_tokens") + n("output_tokens"),
        size,
        cost: None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn approval_scope_shows_the_proposed_pattern_and_falls_back_to_the_full_rule() {
        let change = json!([{"type":"addRules","destination":"session","behavior":"allow",
            "rules":[{"toolName":"Bash","ruleContent":"cargo test:*"}]}]);
        assert_eq!(permission_rule(&change, "/w/app"), "commands that start with “cargo test”, in this chat");
        let mut saved = change.clone();
        saved[0]["destination"] = json!("localSettings");
        assert_eq!(
            permission_rule(&saved, "/w/app"),
            "commands that start with “cargo test”, in the app folder, for you"
        );
        saved[0]["destination"] = json!("userSettings");
        assert_eq!(permission_rule(&saved, "/w/app"), "commands that start with “cargo test”, in every project");
        saved[0]["rules"] = json!([{"toolName":"Bash","ruleContent":"git status"},{"toolName":"WebFetch","ruleContent":"domain:docs.rs"},
            {"toolName":"mcp__docs__search"},{"toolName":"Bash","ruleContent":"npm * --force"}]);
        assert_eq!(
            permission_rule(&saved, "/w/app"),
            "the command “git status” and pages on docs.rs and every use of mcp__docs__search and Bash(npm * --force), in every project"
        );
        let both = json!([change[0], {"type":"addDirectories","directories":["/tmp/out"],"destination":"session"}]);
        assert_eq!(
            permission_rule(&both, "/w/app"),
            "commands that start with “cargo test”, in this chat; working in /tmp/out, in this chat"
        );
        // A command of several parts names every start it allows.
        let parts = json!([{"type":"addRules","destination":"localSettings","behavior":"allow","rules":[
            {"toolName":"Bash","ruleContent":"rm -rf dist"},{"toolName":"Bash","ruleContent":"npm run build:*"},{"toolName":"Bash","ruleContent":"rsync:*"},{"toolName":"Bash","ruleContent":"scp:*"}]}]);
        assert_eq!(
            permission_rule(&parts, "/w/app"),
            "commands that start with “npm run build”, “rsync” or “scp” and the command “rm -rf dist”, in the app folder, for you"
        );
        let unknown = json!([{"type":"custom","setting":"new"}]);
        assert_eq!(serde_json::from_str::<Value>(&permission_rule(&unknown, "/w/app")).unwrap(), unknown);
        let mixed = json!([change[0], unknown[0]]);
        assert_eq!(
            serde_json::from_str::<Value>(&permission_rule(&mixed, "/w/app")).unwrap(),
            mixed,
            "one unfamiliar part shows them all"
        );
    }

    #[test]
    fn a_card_adds_its_details() {
        let edit = json!({ "old_string": "a", "new_string": "b" });
        let mut all = edit.clone();
        all["replace_all"] = json!(true);
        assert_eq!(beyond("Edit", &edit), None);
        assert_eq!(beyond("Edit", &all), Some("every match in the file"));
        assert_eq!(beyond("MultiEdit", &json!({ "edits": [edit, all] })), Some("every match in the file"));
        let mut run = json!({ "command": "npm test" });
        assert_eq!(beyond("Bash", &run), None);
        run["dangerouslyDisableSandbox"] = json!(true);
        assert_eq!(beyond("Bash", &run), Some("outside Claude’s sandbox"));
        let cell = json!({ "notebook_path": "/w/n.ipynb", "new_source": "print(1)" });
        assert_eq!(summarize_tool("NotebookEdit", &cell, "/w").1, "print(1)");
        assert_eq!(summarize_tool("NotebookEdit", &json!({ "edit_mode": "delete" }), "/w").1, "Deletes a cell");
    }

    #[test]
    fn allowing_edits_from_a_card_ends_with_the_turn() {
        let cfg = SpawnConfig {
            turn: TurnConfig::default(),
            cwd: String::new(),
            resume: None,
            copy: false,
            mcp: Vec::new(),
            codex: Default::default(),
            saved_controls: Vec::new(),
        };
        let mut driver = Claude::new(&cfg);
        let (mut io, sent, events) = Io::for_test_wire();
        let modes = || -> Vec<String> {
            sent.try_iter()
                .filter_map(|line| {
                    let v: Value = serde_json::from_str(&line).unwrap();
                    (v["request"]["subtype"] == "set_permission_mode")
                        .then(|| v["request"]["mode"].as_str().unwrap().to_owned())
                })
                .collect()
        };
        driver.command(Cmd::Prompt { seq: 1, prompt: Prompt::new("edit", Vec::new()), cfg: cfg.turn }, &mut io);
        driver.line(&json!({ "type": "control_request", "request_id": "r1", "request": {
            "subtype": "can_use_tool", "tool_name": "Edit", "input": { "file_path": "/a.txt", "old_string": "a", "new_string": "b" },
            "permission_suggestions": [{ "type": "setMode", "mode": "acceptEdits", "destination": "session" }],
        }}).to_string(), &mut io);
        let rule = events.try_iter().find_map(|m| match m.event {
            AgentEvent::Approval { options, .. } => options.iter().find_map(|o| o.rule.clone()),
            _ => None,
        });
        assert_eq!(rule.as_deref(), Some("file edits, until this turn ends"));
        driver.command(Cmd::Answer { request_id: "r1".into(), option_id: "allow_always".into() }, &mut io);
        assert!(modes().is_empty(), "the choice holds while the turn runs");
        driver.line(r#"{"type":"result","subtype":"success","is_error":false,"result":"done"}"#, &mut io);
        assert_eq!(modes(), ["manual"], "the chat still says Supervised, so Claude asks again");
    }

    /// Claude Code 2.1.357, its connection cut in the middle of a reply: the half, its own words for
    /// the failure as another reply, and then the same as how the turn ended.
    #[test]
    fn a_failed_request_is_an_error_and_never_a_reply() {
        let cfg = SpawnConfig {
            turn: TurnConfig::default(),
            cwd: String::new(),
            resume: None,
            copy: false,
            mcp: Vec::new(),
            codex: Default::default(),
            saved_controls: Vec::new(),
        };
        let mut driver = Claude::new(&cfg);
        let (mut io, _sent, events) = Io::for_test_wire();
        let why = "API Error: Connection refused (ECONNREFUSED)";
        driver.command(Cmd::Prompt { seq: 1, prompt: Prompt::new("tides", Vec::new()), cfg: cfg.turn }, &mut io);
        driver.line(&json!({ "type": "assistant", "message": { "model": "m", "content": [{ "type": "text", "text": "The tide turns" }] } }).to_string(), &mut io);
        driver.line(&json!({ "type": "assistant", "message": { "model": "<synthetic>", "content": [{ "type": "text", "text": why }] }, "error": "server_error", "is_api_error_message": true }).to_string(), &mut io);
        driver.line(
            &json!({ "type": "result", "subtype": "success", "is_error": true, "result": why }).to_string(),
            &mut io,
        );
        let events: Vec<_> = events.try_iter().map(|m| m.event).collect();
        let said: Vec<&str> =
            events.iter().filter_map(|e| if let AgentEvent::Text(t) = e { Some(t.as_str()) } else { None }).collect();
        assert_eq!(said, ["The tide turns"]);
        assert!(
            events.iter().any(|e| matches!(e, AgentEvent::TurnDone { error: Some(e), stopped: false } if e == why)),
            "{events:?}"
        );
    }

    #[test]
    fn the_context_is_read_quietly_and_counted_again_after_compacting() {
        let cfg = SpawnConfig {
            turn: TurnConfig::default(),
            cwd: String::new(),
            resume: None,
            copy: false,
            mcp: Vec::new(),
            codex: Default::default(),
            saved_controls: Vec::new(),
        };
        let mut driver = Claude::new(&cfg);
        let (mut io, sent, events) = Io::for_test_wire();
        let asked = || {
            sent.try_iter()
                .filter_map(|line| {
                    let v: Value = serde_json::from_str(&line).unwrap();
                    (v["request"]["subtype"] == "get_context_usage")
                        .then(|| v["request_id"].as_str().unwrap().to_owned())
                })
                .last()
        };
        let answer = |id: &str, response: Value| {
            json!({ "type": "control_response", "response": { "subtype": "success", "request_id": id, "response": response } }).to_string()
        };
        let seen = || events.try_iter().map(|m| m.event).collect::<Vec<_>>();

        driver.command(Cmd::Context, &mut io);
        let id = asked().expect("asks");
        driver.line(&json!({ "type": "control_response", "response": { "subtype": "error", "request_id": id, "error": "unknown request" } }).to_string(), &mut io);
        assert!(seen().is_empty(), "an older Claude Code's refusal is nobody's error");
        driver.command(Cmd::Context, &mut io);
        driver.line(&answer(&asked().unwrap(), json!({ "categories": [{ "id": "messages", "name": "Messages", "tokens": 900, "kind": "used" }], "totalTokens": 900, "rawMaxTokens": 200000 })), &mut io);
        assert!(matches!(&seen()[..], [AgentEvent::Context(b)] if b.used == 900 && b.size == 200_000));

        let turn = |driver: &mut Claude, io: &mut Io, seq, lines: &[Value]| {
            driver.command(Cmd::Prompt { seq, prompt: Prompt::new("go", Vec::new()), cfg: cfg.turn.clone() }, io);
            for line in lines {
                driver.line(&line.to_string(), io);
            }
            driver.line(r#"{"type":"result","subtype":"success","is_error":false,"result":"","modelUsage":{"m":{"contextWindow":200000}}}"#, io);
        };
        let used = |events: &[AgentEvent]| {
            events
                .iter()
                .filter_map(|e| if let AgentEvent::Usage(u) = e { Some(u.used) } else { None })
                .collect::<Vec<_>>()
        };
        turn(
            &mut driver,
            &mut io,
            1,
            &[
                json!({ "type": "assistant", "message": { "id": "a", "content": [], "usage": { "input_tokens": 150_000 } } }),
            ],
        );
        assert_eq!(used(&seen()), [150_000]);
        turn(
            &mut driver,
            &mut io,
            2,
            &[
                json!({ "type": "system", "subtype": "compact_boundary", "compact_metadata": { "trigger": "manual", "pre_tokens": 150_000, "post_tokens": 21_000 } }),
            ],
        );
        assert_eq!(used(&seen()), [21_000, 21_000]);
        assert_eq!(asked(), None);
        turn(
            &mut driver,
            &mut io,
            3,
            &[
                json!({ "type": "system", "subtype": "compact_boundary", "compact_metadata": { "trigger": "manual", "pre_tokens": 21_000 } }),
            ],
        );
        let events = seen();
        assert!(
            events.contains(&AgentEvent::Compacted) && used(&events).is_empty(),
            "the old count is of what's gone: {events:?}"
        );
        assert!(asked().is_some(), "so it asks what's left");
    }

    #[test]
    fn withdrawing_questions_retires_them_before_the_turn_ends() {
        let (mut io, events) = Io::for_test();
        let cfg = SpawnConfig {
            turn: TurnConfig::default(),
            cwd: String::new(),
            resume: None,
            copy: false,
            mcp: Vec::new(),
            codex: Default::default(),
            saved_controls: Vec::new(),
        };
        let mut driver = Claude::new(&cfg);
        driver.line(
            &json!({
                "type": "control_request", "request_id": "question",
                "request": {"subtype":"can_use_tool", "tool_name":"AskUserQuestion", "input":{"questions":[
                    {"question":"First?", "options":[{"label":"A"}]},
                    {"question":"Second?", "options":[{"label":"B"}]}
                ]}}
            })
            .to_string(),
            &mut io,
        );
        assert!(
            matches!(events.try_recv().unwrap().event, AgentEvent::Form { request_id, fields, .. } if request_id == "question" && fields.len() == 2)
        );
        driver.line(r#"{"type":"control_cancel_request","request_id":"question"}"#, &mut io);
        let AgentEvent::ApprovalGone { request_id } = events.try_recv().unwrap().event else {
            panic!("expected withdrawn question");
        };
        assert_eq!(request_id, "question");
    }

    #[test]
    fn several_picks_go_back_as_one_answer_and_a_skip_says_so() {
        let input = json!({ "questions": [
            { "question": "Where?", "multiSelect": true, "options": [{ "label": "Here", "preview": "[x]" }, { "label": "There", "description": "Far" }] },
            { "question": "Name?" },
        ]});
        let fields = questions(&input);
        assert!(
            matches!(&fields[0].kind, FieldKind::Multi { options, .. } if options[0].preview == "[x]" && options[1].description == "Far")
        );
        assert!(matches!(fields[1].kind, FieldKind::Text { .. }) && fields.iter().all(|f| f.open && f.required));
        let reply =
            answered(input.clone(), &json!({ "action": "accept", "content": { "0": ["Here", "There"], "1": "Ada" } }));
        assert_eq!(reply["updatedInput"]["answers"], json!({ "Where?": "Here, There", "Name?": "Ada" }));
        assert_eq!(reply["updatedInput"]["questions"], input["questions"]);
        assert_eq!(answered(input, &json!({ "action": "decline" }))["behavior"], "deny");
    }

    /// Stop pressed as the limit's words arrive must not count against the next turn.
    #[test]
    fn a_limit_met_while_stopping_says_nothing_about_the_next_turn() {
        let cfg = SpawnConfig {
            turn: TurnConfig::default(),
            cwd: String::new(),
            resume: None,
            copy: false,
            mcp: Vec::new(),
            codex: Default::default(),
            saved_controls: Vec::new(),
        };
        let mut driver = Claude::new(&cfg);
        let (mut io, events) = Io::for_test();
        driver.command(Cmd::Prompt { seq: 1, prompt: Prompt::new("one", Vec::new()), cfg: cfg.turn.clone() }, &mut io);
        driver.line(r#"{"type":"assistant","error":"rate_limit","message":{"content":[{"type":"text","text":"You've hit your limit"}]},"parent_tool_use_id":null}"#, &mut io);
        driver.command(Cmd::Cancel, &mut io);
        driver.line(r#"{"type":"result","subtype":"error_during_execution","is_error":true}"#, &mut io);
        events.try_iter().for_each(drop);
        driver.command(Cmd::Prompt { seq: 2, prompt: Prompt::new("two", Vec::new()), cfg: cfg.turn }, &mut io);
        driver.line(r#"{"type":"result","subtype":"success","is_error":false,"result":"The answer."}"#, &mut io);
        let events: Vec<_> = events.try_iter().map(|m| m.event).collect();
        assert!(events.contains(&AgentEvent::Text("The answer.".into())), "{events:?}");
        assert!(!events.iter().any(|e| matches!(e, AgentEvent::Limit { .. })), "{events:?}");
    }

    /// The reset of a limit that was only close isn't the reset of the one that was met.
    #[test]
    fn a_warning_about_one_limit_does_not_date_another() {
        let cfg = SpawnConfig {
            turn: TurnConfig::default(),
            cwd: String::new(),
            resume: None,
            copy: false,
            mcp: Vec::new(),
            codex: Default::default(),
            saved_controls: Vec::new(),
        };
        let mut driver = Claude::new(&cfg);
        let (mut io, events) = Io::for_test();
        driver.command(Cmd::Prompt { seq: 1, prompt: Prompt::new("one", Vec::new()), cfg: cfg.turn }, &mut io);
        driver.line(r#"{"type":"rate_limit_event","rate_limit_info":{"status":"allowed_warning","resetsAt":1797000000,"rateLimitType":"seven_day"}}"#, &mut io);
        driver.line(
            r#"{"type":"result","subtype":"success","is_error":true,"result":"You've hit your session limit"}"#,
            &mut io,
        );
        let events: Vec<_> = events.try_iter().map(|m| m.event).collect();
        assert!(events.contains(&AgentEvent::Limit { resets_at: None }), "{events:?}");
    }
}
