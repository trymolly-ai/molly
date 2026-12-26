//! The agent runtime: one session per thread, each driving a coding agent through the
//! integration its maker documents — Claude Code's headless stream-json mode, Codex's
//! `app-server`, and the Agent Client Protocol for Antigravity, OpenCode and Copilot CLI.
//! Molly always runs the user's own installed agent under the user's own sign-in. Driver
//! events stream back over a channel and fold into the thread's timeline on the UI thread
//! (`Molly::drain_agent_events`, called from the app's `poll`).

pub mod acp;
pub mod acp_probe;
pub mod claude;
pub mod codex;
pub mod command_probe;
pub mod conn;
pub(crate) mod diff;
#[cfg(all(test, windows))]
mod ending_tests;
pub mod forms;
#[cfg(all(test, windows))]
mod git_bash_tests;
#[cfg(unix)]
mod guard;
#[cfg(windows)]
#[path = "guard_windows.rs"]
pub(crate) mod guard;
mod login;
pub mod models;
mod muse;
#[cfg(any(windows, test))]
mod open_apps;
mod opencode_log;
mod own_login;
pub mod pi;
pub mod remote;
mod terminal;
// Its agents are shell-script stand-ins, so the module runs where a shell runs them.
#[cfg(all(test, unix))]
mod tests;

use std::collections::{BTreeMap, HashMap, VecDeque};
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::mpsc::{self, Receiver, SyncSender};

use std::time::{Duration, Instant};

use rune::Waker;
use serde_json::Value;

use crate::state::{EnvMode, InteractionMode, Leaving, Molly, Permission};
use crate::thread::{
    ApprovalOption, ApprovalState, Attachment, AuthMethod, ContextKind, ContextRef, Control, FileDiff, FormState, Item,
    NOT_SAVED, NoticeAction, PlanEntry, Prompt, PromptDelivery, SlashCommand, Thread, ThreadStatus, ToolState,
    ToolStep, Usage, title_from_prompt,
};
use conn::{Cmd, Conn, Driver, Process, Wiring};
#[cfg(all(test, unix))]
use login::read_login_path_from;
pub use login::warm_login_path;
pub(crate) use login::{login_path_stale, login_path_unknown, reread_login_path};

const FRAME_EVENTS: usize = 512;
pub(crate) const EVENT_QUEUE: usize = FRAME_EVENTS * 4;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Protocol {
    /// `claude -p` with stream-json in and out.
    ClaudeStream,
    /// `codex app-server` JSON-RPC.
    CodexAppServer,
    /// Agent Client Protocol v1 over stdio.
    Acp,
    PiRpc,
    Muse,
}

/// A coding agent Molly can drive, and the integration its maker supports.
pub struct ProviderSpec {
    pub id: &'static str,
    pub name: &'static str,
    pub binary: &'static str,
    pub protocol: Protocol,
    pub args: &'static [&'static str],
}

pub const PROVIDERS: &[ProviderSpec] = &[
    ProviderSpec { id: "claude", name: "Claude Code", binary: "claude", protocol: Protocol::ClaudeStream, args: &[] },
    ProviderSpec {
        id: "codex",
        name: "Codex",
        binary: "codex",
        protocol: Protocol::CodexAppServer,
        args: &["app-server"],
    },
    ProviderSpec { id: "antigravity", name: "Antigravity", binary: "agy", protocol: Protocol::Acp, args: &["acp"] },
    ProviderSpec { id: "opencode", name: "OpenCode", binary: "opencode", protocol: Protocol::Acp, args: &["acp"] },
    ProviderSpec { id: "copilot", name: "Copilot CLI", binary: "copilot", protocol: Protocol::Acp, args: &["--acp"] },
    // Cursor until December 2026. Saved chats and settings know it by that id, so the id stays.
    ProviderSpec {
        id: "cursor",
        name: "Grok Build",
        binary: "grok",
        protocol: Protocol::Acp,
        args: &["agent", "stdio"],
    },
    ProviderSpec { id: "kiro", name: "Kiro", binary: "kiro-cli", protocol: Protocol::Acp, args: &["acp"] },
    ProviderSpec { id: "fx", name: "fx", binary: "fx", protocol: Protocol::Acp, args: &["acp"] },
    ProviderSpec { id: "pi", name: "Pi", binary: "pi", protocol: Protocol::PiRpc, args: &["--mode", "rpc"] },
    ProviderSpec { id: "muse", name: "Muse Code", binary: "muse", protocol: Protocol::Muse, args: &["serve"] },
    ProviderSpec { id: "acp", name: "Custom ACP", binary: "molly-acp", protocol: Protocol::Acp, args: &[] },
];

impl ProviderSpec {
    /// What starts it from `bin`: the names Grok Build had as Cursor still take Cursor's word for it.
    pub(crate) fn args_for(&self, bin: &Path) -> &'static [&'static str] {
        let old = self.id == "cursor" && bin.file_stem().is_some_and(|name| name == "cursor-agent" || name == "agent");
        if old { &["acp"] } else { self.args }
    }
}

/// The name a command had before, still looked for once the new one isn't found anywhere.
fn older_name(bin: &str) -> Option<&'static str> {
    (bin == "grok").then_some("cursor-agent")
}

/// `vars` are the agent's own variables, set on it once it's ready to start.
pub(crate) fn harness(
    provider: &'static ProviderSpec,
    bin: &Path,
    cfg: &SpawnConfig,
    hub: u64,
    vars: &[(String, String)],
) -> (Command, Box<dyn Driver>) {
    let (mut cmd, driver): (Command, Box<dyn Driver>) = match provider.protocol {
        Protocol::ClaudeStream => (claude::command(bin, cfg), Box::new(claude::Claude::new(cfg))),
        Protocol::CodexAppServer => (codex::command(bin, cfg), Box::new(codex::Codex::new(cfg))),
        Protocol::Muse => (muse::command(bin, cfg), Box::new(muse::Muse::new(cfg))),
        Protocol::PiRpc => (pi::command(bin, cfg), Box::new(pi::Pi::new(cfg))),
        Protocol::Acp => (
            acp::command(bin, provider.args_for(bin), cfg),
            Box::new(acp::Acp::new(provider.id, cfg, agent_path(), hub).with_key(acp::has_key(vars))),
        ),
    };
    if provider.id == "opencode" {
        cmd.args(opencode_log::ARGS);
        if let Some(rules) =
            opencode_rules(cfg.turn.permission, std::env::var("OPENCODE_CONFIG_CONTENT").ok().as_deref())
        {
            cmd.env("OPENCODE_CONFIG_CONTENT", rules);
        }
    }
    if let Some(path) = agent_path() {
        cmd.env("PATH", path);
    }
    (cmd, driver)
}

/// The model a chat runs, by id: its own pick, else the live session's model control.
pub(crate) fn running_model(t: &Thread) -> Option<String> {
    t.model
        .clone()
        .or_else(|| t.control(crate::thread::ControlKind::Model).map(|c| c.current.clone()))
        .filter(|m| !m.is_empty())
}

/// Agents whose own modes are only Plan and Build while Molly enforces the permission at launch
/// (`opencode_rules`): their chats keep Molly's Chat/Plan toggle and permission picker, and the
/// toggle sets the agent's mode, instead of the composer showing the agent's modes.
pub fn composer_drives_mode(provider: &str) -> bool {
    provider == "opencode"
}

/// OpenCode runs every edit and command without asking unless its config says otherwise, and
/// its modes are only Plan and Build, so the chat's permission goes in as launch config: edits
/// and commands ask (Supervised), or only commands do (Accept edits). Full access leaves
/// OpenCode's own rules alone. These rules come after Plan's own and the last match wins, so
/// Plan is told again that it may write only its plan file. `inherited` is config already in
/// Molly's environment, kept.
fn opencode_rules(permission: crate::state::Permission, inherited: Option<&str>) -> Option<String> {
    use crate::state::Permission;
    let edit = match permission {
        Permission::Supervised | Permission::Auto => "ask",
        Permission::AcceptEdits => "allow",
        Permission::FullAccess => return None,
    };
    // The `permission` object both OpenCode 1 and 2 read (2 also has `permissions` rules).
    let rules = serde_json::json!({ "edit": edit, "bash": "ask" });
    let mut config = inherited
        .and_then(|c| serde_json::from_str::<serde_json::Value>(c).ok())
        .filter(serde_json::Value::is_object)
        .unwrap_or_else(|| serde_json::json!({}));
    config["permission"] = rules;
    let mut plan = &mut config;
    for key in ["agent", "plan", "permission"] {
        if !plan[key].is_object() {
            plan[key] = serde_json::json!({});
        }
        plan = &mut plan[key];
    }
    plan["edit"] = serde_json::json!({ "*": "deny", "~/.opencode/plan/*": "allow" });
    Some(config.to_string())
}

pub fn spec(id: &str) -> Option<&'static ProviderSpec> {
    PROVIDERS.iter().find(|p| p.id == id)
}

pub fn provider_name(id: &str) -> &'static str {
    // Gemini CLI's chats moved to Antigravity; its finished sign-ins still name it.
    spec(id).map_or(if id == "gemini" { "Gemini CLI" } else { "Agent" }, |p| p.name)
}

/// How the composer is set for a turn. Drivers apply changes to a live session where the
/// agent allows it.
#[derive(Clone, Debug, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct TurnConfig {
    pub model: Option<String>,
    /// A reasoning level as the agent names it (`low`, `high`, `xhigh`, …).
    pub effort: String,
    pub permission: Permission,
    pub plan: bool,
    /// The speed tier to run on: the model's fast tier while fast mode is on.
    pub fast_tier: Option<String>,
    /// `false` turns thinking off (only sent for models that allow it).
    pub thinking: bool,
    /// Claude Code's context limit in tokens (`--autocompact`); `None` leaves it to the agent.
    pub auto_compact: Option<u64>,
    /// Ultracode on or off (Claude Code's multi-agent workflows, alongside the reasoning level);
    /// `None` for a model that doesn't offer it.
    pub ultracode: Option<bool>,
}

impl Default for TurnConfig {
    fn default() -> Self {
        TurnConfig {
            model: None,
            effort: "high".to_owned(),
            permission: Permission::Supervised,
            plan: false,
            fast_tier: None,
            thinking: true,
            auto_compact: None,
            ultracode: None,
        }
    }
}

/// Codex settings from Settings > Providers, applied when its thread starts.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct CodexOptions {
    pub summary: String,
    pub verbosity: String,
    pub web_search: String,
    /// The context limit picked for the chat's model.
    pub context_limit: Option<u64>,
}

/// The share of context after which Molly warns that the chat will be compacted.
pub(crate) const CONTEXT_WARN: f32 = 0.8;

/// What a chat is doing while its agent summarizes it, however that started.
pub(crate) const COMPACTING: &str = "Compacting conversation";

fn context_share(u: &Usage) -> f32 {
    if u.size == 0 { 0.0 } else { u.used as f32 / u.size as f32 }
}

/// What to say when a chat's context use crosses the warning line, once per crossing.
fn context_warning(was: Option<&Usage>, now: &Usage, provider: &str) -> Option<String> {
    let (before, after) = (was.map_or(0.0, context_share), context_share(now));
    (before < CONTEXT_WARN && after >= CONTEXT_WARN).then(|| {
        format!(
            "This chat has used {:.0}% of its context. {} will compact it soon; /compact does it now.",
            after * 100.0,
            provider_name(provider)
        )
    })
}

/// How a harness process starts.
#[derive(Clone, Debug, PartialEq)]
pub struct SpawnConfig {
    pub turn: TurnConfig,
    pub cwd: String,
    pub resume: Option<String>,
    /// `resume` is a chat of the person's own, from outside Molly: carry on in a copy of it.
    pub copy: bool,
    /// MCP servers for agents that take them per session (ACP).
    pub mcp: Vec<crate::mcp::McpServer>,
    pub codex: CodexOptions,
    /// The agent controls saved with the chat, applied when a session starts (ACP).
    pub saved_controls: Vec<Control>,
}

/// A change to one tool row: unknown ids start a new row.
#[derive(Clone, Debug, Default, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct ToolPatch {
    pub id: String,
    pub name: Option<String>,
    pub summary: Option<String>,
    pub state: Option<ToolState>,
    /// Replaces the output shown so far.
    pub output: Option<String>,
    /// Extends the output shown so far.
    pub append: Option<String>,
    pub diffs: Vec<FileDiff>,
    /// The tool whose sub-agent made this call: it shows as a step inside that tool's row.
    pub parent: Option<String>,
}

impl ToolPatch {
    pub fn id(id: String) -> ToolPatch {
        ToolPatch { id, ..ToolPatch::default() }
    }

    pub fn start(id: String, name: String, summary: String) -> ToolPatch {
        ToolPatch { id, name: Some(name), summary: Some(summary), ..ToolPatch::default() }
    }
}

#[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
pub enum AgentEvent {
    #[serde(skip)]
    Following,
    #[serde(skip)]
    Offline(String),
    /// The service has begun its reply, before there's anything of it to show.
    #[serde(skip)]
    Begun,
    Session(String),
    TextDelta(String),
    /// A finished reply block (replaces what streamed). Empty when what streamed is the block.
    Text(String),
    ThoughtDelta(String),
    /// A finished reasoning block (replaces what streamed).
    Thought(String),
    Tool(ToolPatch),
    Plan(Vec<PlanEntry>),
    Approval {
        request_id: String,
        tool: String,
        summary: String,
        detail: String,
        diffs: Vec<FileDiff>,
        options: Vec<ApprovalOption>,
    },
    /// A form to fill in (an MCP elicitation), or a page to open when `url` is set.
    Form {
        request_id: String,
        source: String,
        message: String,
        fields: Vec<crate::thread::FormField>,
        url: Option<String>,
    },
    /// The saved conversation couldn't be reopened; these prompts never ran.
    ResumeLost {
        prompts: Vec<Prompt>,
    },
    /// A paired viewer answered. Form values never enter the replay journal.
    ApprovalAnswered {
        request_id: String,
        option_id: String,
    },
    FormAnswered {
        request_id: String,
        accepted: bool,
    },
    /// The agent withdrew an approval request (it no longer needs an answer).
    ApprovalGone {
        request_id: String,
    },
    Commands(Vec<SlashCommand>),
    Controls(Vec<Control>),
    #[serde(skip)]
    ModelSelected(String),
    #[serde(skip)]
    Models {
        models: Vec<models::ModelOption>,
    },
    Usage(Usage),
    /// What fills the context, from an agent that says. It answers a question or comes with a
    /// count, so it's no sign that a turn is under way.
    #[serde(skip)]
    Context(crate::context_card::Breakdown),
    Compacted,
    Title(String),
    SignIn(Vec<AuthMethod>),
    SignedIn,
    /// The sign-in under way ended without signing in: given up on (`None`) or failed.
    SignInEnded {
        error: Option<String>,
    },
    /// The agent ignored a cancelled sign-in; Molly ends its process so a retry starts clean.
    SignInStuck,
    /// The driver started work on its own (a prompt retried after sign-in).
    Working,
    /// A passing line about the turn shown beside the working indicator (the agent is
    /// retrying an overloaded or rate-limited request); `None` clears it. Never saved.
    Status(Option<String>),
    /// Whether the agent has background work running (a shell or sub-agent a turn left going);
    /// such a process is never ended as idle.
    Background(bool),
    /// The agent's process couldn't finish starting (its handshake failed). Molly ends that
    /// process, so the next message starts a fresh one on the saved conversation.
    StartFailed {
        why: String,
    },
    Notice {
        text: String,
        error: bool,
    },
    /// A usage limit stopped the turn; `resets_at` (Unix seconds) when the agent said.
    Limit {
        resets_at: Option<u64>,
    },
    TurnDone {
        error: Option<String>,
        stopped: bool,
    },
    /// The agent refused or failed the request to stop its turn.
    StopFailed {
        why: String,
    },
    /// Nothing is running or queued for prompts up to `through`.
    Idle {
        through: u64,
    },
    Exited {
        code: Option<i32>,
        stderr: String,
    },
}

impl AgentEvent {
    /// A paired process runs exactly one prompt. TurnDone can precede its final updates.
    pub(crate) fn ends_remote_run(&self) -> bool {
        matches!(self, Self::Idle { through: 1.. } | Self::Exited { .. } | Self::StartFailed { .. })
    }
}

pub struct AgentMsg {
    pub thread_id: usize,
    pub generation: u64,
    pub event: AgentEvent,
}

const OUTPUT_LIMIT: usize = 12_000;

/// What a turn ends on when the agent stops at an answer of "Don't allow" without a word.
pub(crate) const NOT_ALLOWED: &str = "You didn’t allow this, so the agent stopped. Say what you’d like instead.";

/// How late `watch_agents` can run on a busy computer that never slept.
const OVERSLEPT: Duration = Duration::from_secs(30);

/// How long Molly waits on an agent before ending its process (`Molly::watch_agents`).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Watchdog {
    /// After Stop, how long the agent has to end its turn.
    pub stop_grace: Duration,
    /// A turn the agent hasn't said anything about yet (its start-up handshake included).
    pub first_event: Duration,
    /// Quiet time once the agent has started answering.
    pub silent: Duration,
    /// Quiet time while one of its tools runs (a build can run a while without output).
    pub tool: Duration,
}

impl Default for Watchdog {
    fn default() -> Self {
        Watchdog {
            stop_grace: Duration::from_secs(8),
            first_event: Duration::from_secs(90),
            silent: Duration::from_secs(10 * 60),
            tool: Duration::from_secs(30 * 60),
        }
    }
}

/// An agent with nothing to do for this long has its process ended; the next message starts
/// it again on the saved conversation.
const IDLE_AFTER: Duration = Duration::from_secs(20 * 60);

/// How long a sign-in the user started keeps its agent from being ended as idle (a terminal
/// sign-in is waited on this long too).
const SIGN_IN_WAIT: Duration = Duration::from_secs(30 * 60);

/// Why Molly ended an agent's process mid-turn.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Halt {
    /// The user stopped the turn and the agent didn't end it.
    Stopped,
    /// The chat it worked for is gone, and nobody waits for its answer.
    PutAway,
    /// The agent went quiet.
    Silent,
}

struct Session {
    provider: String,
    generation: u64,
    conn: Option<Conn>,
    remote: Option<remote::Link>,
    /// Settings fixed at launch; a change (while idle) restarts the harness.
    launch_key: String,
    /// The context limit it was launched with.
    context_limit: Option<u64>,
    account_id: Option<String>,
    /// Tool IDs are only unique within the current turn. Steering keeps this boundary.
    tool_start: usize,
    /// Sequence number of the last prompt sent.
    sent: u64,
    /// Model and reasoning at the start of the reply, before any composer changes.
    turn_settings: Option<(Option<String>, String)>,
    busy: bool,
    stopping: bool,
    /// When the user pressed Stop on the running turn.
    stop_requested_at: Option<Instant>,
    /// The last time the agent said anything (or the turn began, or the user answered it).
    last_activity: Instant,
    /// The agent has said something since the turn began.
    heard: bool,
    /// The last time the user or the agent did anything in this session (for the reaper).
    last_used: Instant,
    /// A sign-in the user started (in Terminal or the browser) and hasn't finished.
    signing_in: Option<Instant>,
    /// The process has background work running (`AgentEvent::Background`).
    background: bool,
}

impl Session {
    fn new(provider: &str) -> Session {
        Session {
            provider: provider.to_owned(),
            generation: 0,
            conn: None,
            remote: None,
            launch_key: String::new(),
            context_limit: None,
            account_id: None,
            tool_start: 0,
            sent: 0,
            turn_settings: None,
            busy: false,
            stopping: false,
            stop_requested_at: None,
            last_activity: Instant::now(),
            heard: false,
            last_used: Instant::now(),
            signing_in: None,
            background: false,
        }
    }

    /// Nothing runs any more.
    fn rest(&mut self) {
        self.remote = None;
        self.busy = false;
        self.stopping = false;
        self.stop_requested_at = None;
        self.turn_settings = None;
    }
}

struct PendingTurn {
    prompt: Prompt,
    provider: &'static ProviderSpec,
    bin: PathBuf,
    cfg: SpawnConfig,
    saved: Option<Receiver<bool>>,
}

pub struct Hub {
    /// Tells this hub's agent terminals from another's (tests run several at once).
    id: u64,
    tx: SyncSender<AgentMsg>,
    rx: Receiver<AgentMsg>,
    waker: Option<Waker>,
    sessions: HashMap<usize, Session>,
    processes: Vec<std::sync::Arc<Process>>,
    /// Agents Molly ended, by chat, until they are gone.
    endings: Vec<(usize, conn::Ending)>,
    /// The agent, account and model a chat goes on with once its turn ends.
    next_agents: HashMap<usize, (&'static str, Option<String>, Option<String>)>,
    next_controls: HashMap<usize, Vec<(String, String)>>,
    next_generation: u64,
    pending_turns: HashMap<usize, VecDeque<PendingTurn>>,
    /// Chats with a message the disk wouldn't take. It goes once Molly can save again.
    pub(crate) unsaved: std::collections::BTreeSet<usize>,
    /// Time limits for stopping and for silent agents (shortened in tests).
    pub watchdog: Watchdog,
    /// When `watch_agents` is to look again. Much later than that, the computer slept.
    watch_due: Option<Instant>,
    /// How long an agent may sit idle before Molly ends its process (`Molly::reap_idle_agents`).
    pub idle_after: Duration,
    /// Every command sent to a thread's agent, as `(thread, Debug text)` (tests).
    #[cfg(test)]
    pub sent: std::cell::RefCell<Vec<(usize, String)>>,
}

impl Default for Hub {
    fn default() -> Self {
        static NEXT: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(1);
        let (tx, rx) = mpsc::sync_channel(EVENT_QUEUE);
        Hub {
            id: NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed),
            tx,
            rx,
            waker: None,
            sessions: HashMap::new(),
            processes: Vec::new(),
            endings: Vec::new(),
            next_agents: HashMap::new(),
            next_controls: HashMap::new(),
            next_generation: 1,
            pending_turns: HashMap::new(),
            unsaved: Default::default(),
            watchdog: Watchdog::default(),
            watch_due: None,
            idle_after: IDLE_AFTER,
            #[cfg(test)]
            sent: Default::default(),
        }
    }
}

impl Drop for Hub {
    fn drop(&mut self) {
        self.shutdown();
    }
}

impl Hub {
    pub fn set_waker(&mut self, waker: Waker) {
        self.waker = Some(waker);
    }

    pub fn is_running(&self, thread_id: usize) -> bool {
        self.sessions.get(&thread_id).is_some_and(|s| s.busy)
    }

    fn fresh_generation(&mut self) -> u64 {
        let generation = self.next_generation;
        self.next_generation += 1;
        generation
    }

    fn wiring(&mut self, thread_id: usize) -> Wiring {
        let generation = self.fresh_generation();
        Wiring { thread_id, generation, events: self.tx.clone(), waker: self.waker.clone() }
    }

    /// Stops every harness process (the app is quitting).
    pub fn shutdown(&mut self) {
        for s in self.sessions.values_mut() {
            s.conn = None;
        }
        // Driver threads don't get to clean up once the app exits: stop agent terminals here.
        terminal::kill_all(self.id);
        Process::shutdown_all(std::mem::take(&mut self.processes));
    }

    fn spawn_conn(
        &mut self,
        thread_id: usize,
        cmd: Command,
        driver: Box<dyn Driver>,
        cleared: &crate::trust::Cleared,
    ) -> std::io::Result<(u64, Conn)> {
        let wiring = self.wiring(thread_id);
        let generation = wiring.generation;
        let conn = Conn::spawn(cmd, driver, wiring, cleared)?;
        self.processes.retain(|p| !p.finished());
        self.processes.push(conn.process.clone());
        Ok((generation, conn))
    }

    /// Ends a thread's session (thread deleted or archived). The agent is asked to free it
    /// first (`Cmd::Close`), and the process ends whether or not it answers.
    pub fn close(&mut self, thread_id: usize) {
        self.next_agents.remove(&thread_id);
        self.next_controls.remove(&thread_id);
        if self.sessions.get(&thread_id).is_some_and(|s| s.remote.is_some()) {
            self.send(thread_id, Cmd::Close);
        }
        let Some(s) = self.sessions.remove(&thread_id) else { return };
        let Some(c) = &s.conn else { return };
        // The others have no word for it.
        let hears =
            spec(&s.provider).is_none_or(|p| !matches!(p.protocol, Protocol::ClaudeStream | Protocol::CodexAppServer));
        let ending = c.end(c.send(Cmd::Close) && hears);
        self.is_ending(thread_id, ending);
    }

    fn is_ending(&mut self, thread_id: usize, ending: conn::Ending) {
        self.endings.retain(|(_, ending)| !ending.over());
        self.endings.push((thread_id, ending));
    }

    /// The agents of this chat that were ended and may still be at work in its folder.
    pub(crate) fn take_endings(&mut self, thread_id: usize) -> Vec<conn::Ending> {
        let mine = |(id, _): &mut (usize, conn::Ending)| *id == thread_id;
        self.endings.extract_if(.., mine).map(|(_, ending)| ending).collect()
    }

    pub(crate) fn pending_threads(&self) -> Vec<usize> {
        self.pending_turns.keys().copied().collect()
    }

    pub(crate) fn pending_delivery(&self) -> BTreeMap<usize, Vec<&Prompt>> {
        self.pending_turns.iter().map(|(&id, turns)| (id, turns.iter().map(|turn| &turn.prompt).collect())).collect()
    }

    /// The session was just used (a message, an answer, a setting): the reaper's clock restarts.
    fn touch(&mut self, thread_id: usize) {
        if let Some(s) = self.sessions.get_mut(&thread_id) {
            s.last_used = Instant::now();
        }
    }

    /// The user started one of the agent's sign-ins: the process stays while it runs.
    fn signing_in(&mut self, thread_id: usize) {
        if let Some(s) = self.sessions.get_mut(&thread_id) {
            s.signing_in = Some(Instant::now());
            s.last_used = Instant::now();
        }
    }

    /// Whether the thread's agent process is running (tests).
    #[cfg(all(test, unix))]
    pub fn has_conn(&self, thread_id: usize) -> bool {
        self.sessions.get(&thread_id).is_some_and(|s| s.conn.is_some())
    }

    /// The process ids of every agent Molly is running, for telling their servers apart.
    pub fn pids(&self) -> Vec<u32> {
        self.sessions.values().filter_map(|s| s.conn.as_ref()).map(Conn::pid).collect()
    }

    /// The thread's agent process id (tests).
    #[cfg(all(test, unix))]
    pub fn pid(&self, thread_id: usize) -> Option<u32> {
        self.sessions.get(&thread_id).and_then(|s| s.conn.as_ref()).map(Conn::pid)
    }

    /// A turn in progress that takes messages and answers none, for scenes and tests.
    pub(crate) fn scene_turn(&mut self, thread_id: usize, provider: &str) {
        let mut session = Session::new(provider);
        session.busy = true;
        session.heard = true;
        session.conn = Conn::silent().ok();
        self.sessions.insert(thread_id, session);
    }

    /// A turn the thread's agent is running, with no process behind it (tests): what Molly
    /// asks of it lands in `sent`.
    #[cfg(test)]
    pub fn fake_busy(&mut self, thread_id: usize, provider: &str) {
        let mut session = Session::new(provider);
        session.busy = true;
        self.sessions.insert(thread_id, session);
    }

    fn send(&self, thread_id: usize, cmd: Cmd) -> bool {
        #[cfg(test)]
        self.sent.borrow_mut().push((thread_id, format!("{cmd:?}")));
        if let Some(s) = self.sessions.get(&thread_id)
            && let Some(link) = &s.remote
        {
            return link.command(
                cmd,
                Wiring { thread_id, generation: s.generation, events: self.tx.clone(), waker: self.waker.clone() },
            );
        }
        self.sessions.get(&thread_id).and_then(|s| s.conn.as_ref()).is_some_and(|c| c.send(cmd))
    }
}

/// A short id unique to this driver instance (time-based, so it differs across app runs too):
/// drivers prefix their request ids with it so cards from different sessions never collide.
pub fn nonce() -> String {
    static NEXT: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
    let n = NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    let t = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_millis() as u64);
    format!("{:x}{n:x}", t & 0xff_ffff_ffff)
}

/// The `PATH` agents, git and gh run with: the login shell's (once read), then Homebrew's
/// folders (so its git wins over Apple's), then Molly's own, then the usual install folders,
/// so a tool started before the login shell answers still finds `node`, `bun` and friends.
pub(crate) fn agent_path() -> Option<String> {
    std::env::join_paths(tool_dirs()).ok().map(|p| p.to_string_lossy().into_owned())
}

/// The folders of [`agent_path`], in order: where Molly looks for agents and gh too.
pub(crate) fn tool_dirs() -> Vec<PathBuf> {
    #[cfg(test)]
    if let Some((login, own, home)) = TEST_PATHS.with(|t| t.borrow().clone()) {
        let home = home.map(PathBuf::from).or_else(rune::dirs::home);
        return compose_dirs(login.as_deref(), Some(std::ffi::OsStr::new(&own)), home.as_deref());
    }
    compose_dirs(login::login_path().as_deref(), std::env::var_os("PATH").as_deref(), rune::dirs::home().as_deref())
}

/// The first `bin` file in [`tool_dirs`].
pub(crate) fn find_tool(bin: &str) -> Option<PathBuf> {
    tool_finder()(bin)
}

/// Share one PATH and nvm scan within a pass, never across refreshes.
pub(crate) fn tool_finder() -> impl Fn(&str) -> Option<PathBuf> {
    let dirs = tool_dirs();
    move |bin| find_in(&dirs, bin)
}

/// The first `bin` in these folders that the system can start.
pub(crate) fn find_in(dirs: &[PathBuf], bin: &str) -> Option<PathBuf> {
    let find = |name: &str| dirs.iter().find_map(|d| runnable(d, name, cfg!(windows)));
    find(bin).or_else(|| find(older_name(bin)?))
}

/// Something in `dir` goes by the name of `bin`, whether or not it can be started.
pub(crate) fn has_entry(dir: &Path, bin: &str) -> bool {
    let kinds: &[&str] = if cfg!(windows) { &["", ".exe", ".cmd", ".bat", ".com"] } else { &[""] };
    let there =
        |name: &str| kinds.iter().any(|kind| std::fs::symlink_metadata(dir.join(format!("{name}{kind}"))).is_ok());
    there(bin) || older_name(bin).is_some_and(there)
}

/// `bin` in `dir` in a form the system can start. On `windows` that's its `.exe`, `.cmd`,
/// `.bat` or `.com`, never the extensionless shell script npm puts beside them, which Windows
/// can't run ("not a valid Win32 application").
fn runnable(dir: &Path, bin: &str, windows: bool) -> Option<PathBuf> {
    if !windows {
        return Some(dir.join(bin)).filter(|p| executable_file(p));
    }
    let has_own = Path::new(bin)
        .extension()
        .is_some_and(|e| ["exe", "cmd", "bat", "com"].iter().any(|x| e.eq_ignore_ascii_case(x)));
    if has_own {
        return Some(dir.join(bin)).filter(|p| p.is_file());
    }
    [".exe", ".cmd", ".bat", ".com"].iter().map(|ext| dir.join(format!("{bin}{ext}"))).find(|p| p.is_file())
}

pub(crate) fn executable_file(path: &Path) -> bool {
    if !path.is_file() {
        return false;
    }
    #[cfg(unix)]
    {
        use std::os::unix::ffi::OsStrExt;
        let Ok(path) = std::ffi::CString::new(path.as_os_str().as_bytes()) else { return false };
        // SAFETY: the NUL-terminated path lives through the call.
        unsafe { libc::access(path.as_ptr(), libc::X_OK) == 0 }
    }
    #[cfg(not(unix))]
    true
}

fn compose_dirs(login: Option<&str>, own: Option<&std::ffi::OsStr>, home: Option<&Path>) -> Vec<PathBuf> {
    let mut dirs: Vec<PathBuf> = Vec::new();
    if let Some(login) = login {
        dirs.extend(std::env::split_paths(login));
    }
    dirs.extend([PathBuf::from("/opt/homebrew/bin"), PathBuf::from("/usr/local/bin")]);
    if let Some(own) = own {
        dirs.extend(std::env::split_paths(own));
    }
    if let Some(home) = home {
        dirs.extend(
            [
                ".local/bin",
                ".claude/local",
                ".bun/bin",
                ".npm-global/bin",
                ".volta/bin",
                "Library/pnpm",
                ".opencode/bin",
                ".cargo/bin",
                ".local/share/mise/shims",
                ".asdf/shims",
            ]
            .map(|d| home.join(d)),
        );
        // Version managers keep each node, and what npm put beside it, apart; newest first.
        let mut versions = |root: &str, inner: &str| {
            if let Ok(rd) = std::fs::read_dir(home.join(root)) {
                let version = |p: &PathBuf| -> Vec<u32> {
                    let name = p.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
                    name.split(|c: char| !c.is_ascii_digit()).filter_map(|n| n.parse().ok()).collect()
                };
                let mut versions: Vec<PathBuf> = rd.flatten().map(|e| e.path()).collect();
                versions.sort_by_key(|p| std::cmp::Reverse(version(p)));
                dirs.extend(versions.into_iter().map(|v| v.join(inner)));
            }
        };
        versions(".nvm/versions/node", "bin");
        for root in [".local/share/fnm", "Library/Application Support/fnm", ".fnm"] {
            versions(&format!("{root}/node-versions"), "installation/bin");
        }
        versions(".local/share/mise/installs/node", "bin");
    }
    dirs.extend([PathBuf::from("/usr/bin"), PathBuf::from("/bin"), PathBuf::from("/usr/sbin"), PathBuf::from("/sbin")]);
    // Where else agents' own installers and package managers put a command. Last, so they decide
    // nothing about the tools above.
    if let Some(home) = home {
        dirs.extend(
            [
                ".grok/bin",
                // Pi's installer picks the first of these it can write to.
                ".pi/agent/bin",
                "bin",
                ".bin",
                "local/bin",
                // pnpm 11 moved commands into a folder of their own.
                "Library/pnpm/bin",
                ".local/share/pnpm/bin",
                ".local/share/pnpm",
                ".yarn/bin",
                ".config/yarn/global/node_modules/.bin",
                // Vite+ up to 0.2, which later ones leave where it is, and then from 0.3.
                ".vite-plus/bin",
                ".local/share/vite-plus/bin",
                ".nodenv/shims",
                ".npm-packages/bin",
                ".nix-profile/bin",
            ]
            .map(|d| home.join(d)),
        );
    }
    if cfg!(target_os = "macos") {
        // Kiro's disk image is an app that holds its command, linked nowhere until it's opened.
        dirs.extend(
            ["/Applications/Kiro CLI.app/Contents/MacOS", "/opt/local/bin", "/nix/var/nix/profiles/default/bin"]
                .map(PathBuf::from),
        );
    }
    if cfg!(target_os = "linux") {
        dirs.extend(
            [
                "/home/linuxbrew/.linuxbrew/bin",
                "/snap/bin",
                "/run/current-system/sw/bin",
                "/nix/var/nix/profiles/default/bin",
            ]
            .map(PathBuf::from),
        );
    }
    if cfg!(windows) {
        // Where npm, pnpm, WinGet, Scoop and Node's installer put commands on Windows, and the
        // folders Codex, Antigravity, Muse Code and Grok Build (as Cursor) make for themselves.
        let var = |k: &str| std::env::var_os(k).map(PathBuf::from);
        dirs.extend(var("APPDATA").map(|d| d.join("npm")));
        dirs.extend(var("LOCALAPPDATA").into_iter().flat_map(|d| {
            [
                d.join("pnpm").join("bin"),
                d.join("pnpm"),
                d.join("Microsoft").join("WinGet").join("Links"),
                d.join("Programs").join("OpenAI").join("Codex").join("bin"),
                d.join("agy").join("bin"),
                d.join("Programs").join("muse"),
                d.join("cursor-agent"),
                d.join("Volta").join("bin"),
                d.join("Yarn").join("bin"),
                d.join("vite-plus").join("bin"),
            ]
        }));
        dirs.extend(home.map(|h| h.join("scoop").join("shims")));
        dirs.extend(var("ProgramData").map(|d| d.join("chocolatey").join("bin")));
        dirs.extend(var("NVM_SYMLINK"));
        dirs.extend(var("ProgramFiles").into_iter().flat_map(|d| [d.join("nodejs"), d.join("WinGet").join("Links")]));
    }
    let mut seen = std::collections::HashSet::new();
    dirs.retain(|d| !d.as_os_str().is_empty() && seen.insert(d.clone()));
    dirs
}

/// Gives a git or gh child the login shell's `PATH`, so hooks (husky's `npx`, git-lfs) and
/// Homebrew credential helpers work when Molly was opened from Finder with a minimal one.
pub fn tool_env(cmd: &mut Command) -> &mut Command {
    if let Some(path) = agent_path() {
        cmd.env("PATH", path);
    }
    cmd
}

/// What Molly sets for every Git it starts, whatever a project sets. A bare repository is one only
/// when it's named, by a `.git` file or `--git-dir`.
const GIT_SETTINGS: [(&str, &str); 2] = [("core.fsmonitor", "false"), ("safe.bareRepository", "explicit")];

/// Gives `cmd` those after any that Molly itself was started with (`before` of them).
fn git_settings(cmd: &mut Command, before: usize) {
    for (n, (key, value)) in (before..).zip(GIT_SETTINGS) {
        cmd.env(format!("GIT_CONFIG_KEY_{n}"), key).env(format!("GIT_CONFIG_VALUE_{n}"), value);
    }
    cmd.env("GIT_CONFIG_COUNT", (before + GIT_SETTINGS.len()).to_string());
}

/// A `git` command with the tools' `PATH`: the first git on that `PATH`, except that a
/// Homebrew git is taken over Apple's `/usr/bin/git`.
pub fn git_command() -> Command {
    let path = agent_path();
    let bin = path.as_deref().and_then(pick_git).unwrap_or_else(|| PathBuf::from("git"));
    let mut cmd = crate::desktop::command(bin);
    git_settings(&mut cmd, std::env::var("GIT_CONFIG_COUNT").ok().and_then(|n| n.parse().ok()).unwrap_or(0));
    if let Some(path) = path {
        cmd.env("PATH", path);
    }
    cmd
}

pub(crate) fn git_path_line(output: &str) -> &str {
    if cfg!(windows) {
        output.strip_suffix("\r\n").or_else(|| output.strip_suffix('\n')).unwrap_or(output)
    } else {
        output.strip_suffix('\n').unwrap_or(output)
    }
}

/// The git to run from `path`: its first, unless that's Apple's and Homebrew has one.
fn pick_git(path: &str) -> Option<PathBuf> {
    let first = std::env::split_paths(path).find_map(|d| runnable(&d, "git", cfg!(windows)))?;
    if first.starts_with("/usr/bin") {
        let brew =
            ["/opt/homebrew/bin/git", "/usr/local/bin/git"].map(PathBuf::from).into_iter().find(|g| executable_file(g));
        let apples = || if cfg!(target_os = "macos") { apples_git(first, developer_tools()) } else { first };
        return Some(brew.unwrap_or_else(apples));
    }
    Some(first)
}

/// Apple's `/usr/bin/git` only passes on to the one in its developer tools. Without them each run
/// opens a window that offers to install them, so then it's the tools' own, which can't start
/// before they're there.
fn apples_git(git: PathBuf, tools: Option<PathBuf>) -> PathBuf {
    if tools.is_some_and(|dir| has_git(&dir)) {
        git
    } else {
        PathBuf::from("/Library/Developer/CommandLineTools/usr/bin/git")
    }
}

fn has_git(tools: &Path) -> bool {
    executable_file(&tools.join("usr/bin/git"))
}

/// Where Apple's developer tools are. Asking opens no window. It's asked again until there's a
/// git in them, for tools installed or moved while Molly is open.
fn developer_tools() -> Option<PathBuf> {
    static FOUND: std::sync::Mutex<Option<PathBuf>> = std::sync::Mutex::new(None);
    let mut found = FOUND.lock().unwrap_or_else(|e| e.into_inner());
    if found.as_ref().is_some_and(|dir| has_git(dir)) {
        return found.clone();
    }
    let out = crate::desktop::command("/usr/bin/xcode-select").arg("-p").output().ok()?;
    *found = out.status.success().then(|| PathBuf::from(String::from_utf8_lossy(&out.stdout).trim()));
    found.clone()
}

#[cfg(test)]
mod runnable_tests {
    #[test]
    fn gits_settings_go_after_the_ones_molly_was_started_with() {
        let mut cmd = std::process::Command::new("git");
        super::git_settings(&mut cmd, 1);
        let set: Vec<_> = cmd.get_envs().map(|(k, v)| format!("{}={}", k.display(), v.unwrap().display())).collect();
        assert_eq!(
            set,
            [
                "GIT_CONFIG_COUNT=3",
                "GIT_CONFIG_KEY_1=core.fsmonitor",
                "GIT_CONFIG_KEY_2=safe.bareRepository",
                "GIT_CONFIG_VALUE_1=false",
                "GIT_CONFIG_VALUE_2=explicit"
            ]
        );
    }

    #[test]
    fn a_sign_in_in_molly_s_terminal_reports_how_it_ended() {
        let status = std::path::Path::new("/tmp/molly-sign-in.status");
        let var = |name: &str, value: &str| (name.to_owned(), value.to_owned());
        let env = vec![var("HOME", "/home/me"), var("PATH", "/own/bin"), var("bad name", "x")];
        let args = vec!["login".to_owned()];
        let (program, argv) = super::terminal_login_command("agy", &args, &env, status, false);
        assert_eq!((program.as_str(), argv[0].as_str()), ("/bin/sh", "-c"));
        assert_eq!(
            argv[1],
            "export HOME='/home/me'\nexport PATH='/own/bin'\n'agy' 'login'\ncode=$?\nprintf '%s' \"$code\" > '/tmp/molly-sign-in.status.tmp' && mv -f '/tmp/molly-sign-in.status.tmp' '/tmp/molly-sign-in.status'\nexit $code\n"
        );
        let (program, argv) = super::terminal_login_command(
            "C:\\bin\\agy.exe",
            &args,
            &env[..1],
            std::path::Path::new("C:\\t\\s.status"),
            true,
        );
        assert_eq!(program, "cmd.exe");
        assert_eq!(
            argv[4],
            r#""set "HOME=/home/me" & "C:\bin\agy.exe" "login" & echo !errorlevel!> "C:\t\s.status.tmp" & move /y "C:\t\s.status.tmp" "C:\t\s.status" >nul""#
        );
    }

    #[test]
    fn windows_runs_an_agents_exe_or_cmd_never_npms_shell_script() {
        let dir = std::env::temp_dir().join(format!("molly-runnable-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        for name in ["opencode", "opencode.cmd", "opencode.ps1", "claude", "claude.exe", "codex"] {
            std::fs::write(dir.join(name), "").unwrap();
        }
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(dir.join("opencode"), std::fs::Permissions::from_mode(0o755)).unwrap();
        }
        let found = |bin, windows| {
            super::runnable(&dir, bin, windows).map(|p| p.file_name().unwrap().to_string_lossy().into_owned())
        };
        assert_eq!(found("opencode", true).as_deref(), Some("opencode.cmd"), "npm's .cmd shim, not its sh script");
        assert_eq!(found("claude", true).as_deref(), Some("claude.exe"), "a real program before a shim");
        assert_eq!(found("codex", true), None, "a lone script without an extension won't start on Windows");
        assert_eq!(found("opencode.cmd", true).as_deref(), Some("opencode.cmd"));
        assert_eq!(found("opencode", false).as_deref(), Some("opencode"), "elsewhere the script is the program");
        let _ = std::fs::remove_dir_all(&dir);
    }
}

#[cfg(test)]
thread_local! {
    /// Stands in for the login shell's `PATH` and Molly's own on this test thread.
    static TEST_PATHS: std::cell::RefCell<Option<(Option<String>, String, Option<String>)>> = const { std::cell::RefCell::new(None) };
}

/// Runs `f` as if the login shell's `PATH` were `login` and Molly's own were `own`.
#[cfg(all(test, unix))]
pub fn with_test_paths<R>(login: Option<&str>, own: &str, f: impl FnOnce() -> R) -> R {
    with_test_env(login, own, None, f)
}

/// [`with_test_paths`], with the home folder at `home` too.
#[cfg(test)]
pub fn with_test_env<R>(login: Option<&str>, own: &str, home: Option<&Path>, f: impl FnOnce() -> R) -> R {
    let home = home.map(|h| h.to_string_lossy().into_owned());
    TEST_PATHS.with(|t| *t.borrow_mut() = Some((login.map(str::to_owned), own.to_owned(), home)));
    let out = f();
    TEST_PATHS.with(|t| *t.borrow_mut() = None);
    out
}

/// Where Molly keeps pasted and resized images (a fresh folder per test run in tests).
pub fn pasted_dir() -> Option<PathBuf> {
    if cfg!(test) {
        return Some(std::env::temp_dir().join(format!("molly-test-pasted-{}", std::process::id())));
    }
    rune::dirs::AppDirs::new(crate::store::APP_ID).map(|d| d.data().join("pasted"))
}

/// Whether Molly owns this attachment file.
pub fn is_pasted(path: &str) -> bool {
    pasted_dir().is_some_and(|dir| Path::new(path).parent() == Some(dir.as_path()))
}

/// Largest picture sent inline (its base64 stays under the 5 MB providers accept).
const INLINE_IMAGE_BYTES: u64 = 3_700_000;
pub(crate) const MAX_ATTACHMENTS: usize = 20;
/// A paste past either of these is kept as a tile.
const LONG_PASTE_LINES: usize = 60;
const LONG_PASTE_CHARS: usize = 4000;

/// An attached picture as (type, base64), when it is small enough to send inline. Its type is what's
/// in the file now: its name can say another, and it may have been written anew since.
pub fn image_base64(a: &Attachment) -> Option<(String, String)> {
    use base64::Engine;
    use std::io::Read;
    a.image.as_ref()?;
    let meta = std::fs::metadata(&a.path).ok()?;
    if !meta.is_file() || meta.len() > INLINE_IMAGE_BYTES {
        return None;
    }
    let mut options = std::fs::OpenOptions::new();
    options.read(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.custom_flags(libc::O_NONBLOCK);
    }
    let file = options.open(&a.path).ok()?;
    if !file.metadata().ok()?.is_file() {
        return None;
    }
    let mut bytes = Vec::new();
    file.take(INLINE_IMAGE_BYTES + 1).read_to_end(&mut bytes).ok()?;
    if bytes.len() as u64 > INLINE_IMAGE_BYTES {
        return None;
    }
    let format = crate::attachment_image::kind(&bytes)?;
    Some((format.to_mime_type().to_owned(), base64::engine::general_purpose::STANDARD.encode(bytes)))
}

/// The prompt's words with the attached files and folders the agent should open listed by path
/// (`skip` names the ones sent another way, like inline pictures).
pub fn prompt_text(p: &Prompt, skip: &[&Attachment]) -> String {
    let (folders, files): (Vec<_>, Vec<_>) =
        p.files.iter().filter(|f| !skip.iter().any(|s| s.path == f.path)).partition(|f| f.is_folder());
    let mut out = p.text.clone();
    for (listed, one, many) in
        [(files, "Attached file:", "Attached files:"), (folders, "Attached folder:", "Attached folders:")]
    {
        if listed.is_empty() {
            continue;
        }
        if !out.is_empty() {
            out.push_str("\n\n");
        }
        out.push_str(if listed.len() == 1 { one } else { many });
        for f in listed {
            out.push_str("\n- ");
            // Quoted when a line break in the name would make one file look like two.
            if f.path.contains(char::is_control) {
                out.push_str(&serde_json::Value::from(f.path.as_str()).to_string());
            } else {
                out.push_str(&f.path);
            }
        }
    }
    out
}

/// One line describing a tool call, and the longer detail an approval card shows.
pub fn summarize_tool(name: &str, input: &Value, cwd: &str) -> (String, String) {
    let s = |k: &str| input.get(k).and_then(|v| v.as_str()).unwrap_or("");
    if let Some(page) = published(name, input) {
        return (relative(page, cwd), arguments(input));
    }
    match name {
        "Bash" => (first_line(s("command")), s("command").to_owned()),
        "Read" | "Edit" | "Write" | "MultiEdit" | "NotebookEdit" => {
            let path = relative(if s("file_path").is_empty() { s("notebook_path") } else { s("file_path") }, cwd);
            let detail = match (name, s("edit_mode")) {
                ("NotebookEdit", "delete") => "Deletes a cell",
                ("NotebookEdit", _) => s("new_source"),
                _ => "",
            };
            (path, detail.to_owned())
        }
        "Grep" | "Glob" => {
            let detail =
                if s("path").is_empty() { String::new() } else { format!("{}\nin {}", s("pattern"), s("path")) };
            (s("pattern").to_owned(), detail)
        }
        "WebFetch" => (s("url").to_owned(), format!("{}\n\n{}", s("url"), s("prompt")).trim_end().to_owned()),
        "WebSearch" => (s("query").to_owned(), String::new()),
        "Task" | "Agent" => (s("description").to_owned(), s("prompt").to_owned()),
        "ExitPlanMode" => ("Ready to start".to_owned(), s("plan").to_owned()),
        "TodoWrite" => ("Updated the task list".to_owned(), String::new()),
        _ => {
            let first = input.as_object().and_then(|o| o.values().find_map(|v| v.as_str())).unwrap_or("");
            (first_line(first), arguments(input))
        }
    }
}

fn is_html(path: &str) -> bool {
    Path::new(path).extension().is_some_and(|e| e.eq_ignore_ascii_case("html") || e.eq_ignore_ascii_case("htm"))
}

/// The page on this computer that Claude puts on claude.ai with a tool of its own. Such a tool
/// is off in the chats Molly starts, unless the person turned it on in Claude Code.
fn published<'a>(name: &str, input: &'a Value) -> Option<&'a str> {
    let file = match name {
        "Artifact" if input["action"].as_str().is_none_or(|a| a == "publish") => input["file_path"].as_str(),
        "mcp__claude-artifacts__publish_files" => {
            input["files"].as_array()?.iter().find(|f| f["as"] == "index.html")?["path"].as_str()
        }
        _ => None,
    };
    file.filter(|f| is_html(f))
}

/// The page a finished tool call left on this computer, as its row names it: one Claude
/// published, or one written whole. A few changed lines of a page aren't a new one.
pub fn page_made<'a>(name: &str, summary: &'a str, diffs: &'a [FileDiff]) -> Option<&'a str> {
    if matches!(name, "Artifact" | "mcp__claude-artifacts__publish_files") {
        return Some(summary).filter(|s| is_html(s));
    }
    let whole = |d: &&FileDiff| is_html(&d.path) && d.is_new();
    diffs.iter().rev().find(whole).map(|d| d.path.as_str())
}

/// Everything a tool Molly has no words for was called with, for its approval card.
pub fn arguments(input: &Value) -> String {
    let empty = match input {
        Value::Object(o) => o.is_empty(),
        Value::Array(a) => a.is_empty(),
        Value::Null => true,
        _ => false,
    };
    if empty { String::new() } else { serde_json::to_string_pretty(input).unwrap_or_else(|_| input.to_string()) }
}

/// `p` relative to the workspace when it's inside it.
pub fn relative(p: &str, cwd: &str) -> String {
    // A folder on Windows: `C:\shop`, or one on the network. What's in it is written as Git does.
    if matches!(cwd.as_bytes(), [b'A'..=b'Z' | b'a'..=b'z', b':', b'\\' | b'/', ..] | [b'\\', b'\\', ..]) {
        let (path, folder) = (p.replace('\\', "/"), cwd.replace('\\', "/"));
        let folder = folder.trim_end_matches('/');
        return match path.split_at_checked(folder.len()) {
            Some((head, rest)) if head.eq_ignore_ascii_case(folder) && rest.len() > 1 && rest.starts_with('/') => {
                rest.trim_start_matches('/').to_owned()
            }
            _ => p.to_owned(),
        };
    }
    p.strip_prefix(cwd)
        .filter(|r| r.starts_with('/'))
        .map(|r| r.trim_start_matches('/'))
        .filter(|r| !r.is_empty())
        .unwrap_or(p)
        .to_owned()
}

pub fn first_line(s: &str) -> String {
    let line = s.lines().find(|l| !l.trim().is_empty()).unwrap_or("").trim();
    if line.chars().count() > 120 {
        let mut t: String = line.chars().take(119).collect();
        t.push('…');
        t
    } else {
        line.to_owned()
    }
}

/// The start of `s`, cut to the output limit.
fn clip(mut s: String) -> String {
    if s.len() > OUTPUT_LIMIT {
        let mut cut = OUTPUT_LIMIT;
        while !s.is_char_boundary(cut) {
            cut -= 1;
        }
        s.truncate(cut);
        s.push_str("\n…");
    }
    s
}

/// The end of `s`, cut to the output limit (the latest output matters most).
fn clip_tail(s: String) -> String {
    if s.len() <= OUTPUT_LIMIT {
        return s;
    }
    let mut cut = s.len() - OUTPUT_LIMIT;
    while !s.is_char_boundary(cut) {
        cut += 1;
    }
    format!("…\n{}", &s[cut..])
}

pub(crate) fn slug(title: &str) -> String {
    let mut out = String::new();
    for ch in title.chars().flat_map(char::to_lowercase) {
        if ch.is_ascii_alphanumeric() {
            out.push(ch);
        } else if !out.ends_with('-') && !out.is_empty() {
            out.push('-');
        }
        if out.len() >= 32 {
            break;
        }
    }
    let out = out.trim_end_matches('-').to_owned();
    if out.is_empty() { "chat".to_owned() } else { out }
}

/// Creates `~/.molly/worktrees/<repo>/<slug>-<id>` on a new `molly/<slug>-<id>` branch.
pub(crate) fn create_worktree(
    repo: &str,
    thread_id: usize,
    title: &str,
    cancel: &crate::git_process::Cancel,
) -> Result<(String, String, bool), String> {
    let home = rune::dirs::home().ok_or("No home folder.")?;
    create_worktree_in(repo, thread_id, title, &home.join(".molly").join("worktrees"), Some(cancel))
}

fn create_worktree_in(
    repo: &str,
    thread_id: usize,
    title: &str,
    worktrees: &Path,
    cancel: Option<&crate::git_process::Cancel>,
) -> Result<(String, String, bool), String> {
    let deadline = Instant::now() + crate::git_process::COPY_LIMIT;
    let top = crate::git_process::run_until(
        git_command().args(["rev-parse", "--show-toplevel"]).current_dir(repo),
        None,
        cancel,
        deadline,
    )?;
    if !top.status.success() {
        return Err("This project isn't a Git repository.".to_owned());
    }
    let top = String::from_utf8_lossy(&top.stdout);
    let top = git_path_line(&top);
    let repo_name =
        Path::new(top).file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_else(|| "repo".to_owned());
    let leaf = format!("{}-{thread_id}", slug(title));
    let path = worktrees.join(repo_name).join(&leaf);
    let branch = format!("molly/{leaf}");
    let reused = crate::worktrees::checkout(top, &path, &branch, true, cancel, deadline)?;
    Ok((path.to_string_lossy().into_owned(), branch, reused))
}

/// `path` with the home folder written as `~`, for a notice.
pub(crate) fn tilde(path: &str) -> String {
    match rune::dirs::home().map(|h| h.to_string_lossy().into_owned()) {
        Some(home) if !home.is_empty() && path.starts_with(&home) && path[home.len()..].starts_with('/') => {
            format!("~{}", &path[home.len()..])
        }
        _ => path.to_owned(),
    }
}

/// Shell-quotes one word for a script.
fn quote(s: &str) -> String {
    format!("'{}'", s.replace('\'', r"'\''"))
}

/// Runs an agent's own sign-in in Terminal: a throwaway `.command` script `open` hands to it.
/// The script writes the sign-in's exit code to `status` (atomically) and removes itself.
#[cfg(target_os = "macos")]
fn open_terminal_login(program: &str, args: &[String], env: &[(String, String)], status: &Path) -> std::io::Result<()> {
    use std::os::unix::fs::PermissionsExt;
    let mut script = String::from("#!/bin/zsh -l\n");
    // A login shell doesn't read `~/.zshrc`, where nvm puts the `node` an agent runs on.
    let path = agent_path().filter(|_| !env.iter().any(|(k, _)| k == "PATH")).map(|path| ("PATH".to_owned(), path));
    for (k, v) in path.iter().chain(env) {
        if !k.is_empty() && k.chars().all(|c| c.is_ascii_alphanumeric() || c == '_') {
            script.push_str(&format!("export {k}={}\n", quote(v)));
        }
    }
    script.push_str(&quote(program));
    for a in args {
        script.push(' ');
        script.push_str(&quote(a));
    }
    let status_str = status.to_string_lossy();
    let tmp = format!("{status_str}.tmp");
    script.push_str(&format!(
        "\ncode=$?\nprint -r -- $code > {tmp} && mv -f {tmp} {done}\nrm -f -- \"$0\"\n\
         echo\necho 'You can close this window and go back to Molly.'\nexit $code\n",
        tmp = quote(&tmp),
        done = quote(&status_str),
    ));
    let path = status.with_extension("command");
    std::fs::write(&path, script)?;
    std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o700))?;
    // `open` returns at once; reap it on the side so the UI never waits on it.
    use std::process::Stdio;
    let mut opener = crate::desktop::command("/usr/bin/open")
        .arg(&path)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()?;
    std::thread::spawn(move || {
        if !opener.wait().is_ok_and(|s| s.success()) {
            let _ = std::fs::remove_file(&path);
        }
    });
    Ok(())
}

/// What Molly's own terminal runs for an agent's sign-in where there's no Terminal app to hand
/// a script to (Linux, `windows`): the sign-in with its environment, then its exit code
/// written to `status` as the macOS script writes it.
#[cfg_attr(target_os = "macos", allow(dead_code))]
fn terminal_login_command(
    program: &str,
    args: &[String],
    env: &[(String, String)],
    status: &Path,
    windows: bool,
) -> (String, Vec<String>) {
    let named = |k: &String| !k.is_empty() && k.chars().all(|c| c.is_ascii_alphanumeric() || c == '_');
    let tmp = format!("{}.tmp", status.display());
    if windows {
        // `/v:on` reads `!errorlevel!` when the sign-in has run, not when the line was parsed.
        let mut line: String =
            env.iter().filter(|(k, _)| named(k)).map(|(k, v)| format!("set \"{k}={v}\" & ")).collect();
        line.push_str(&format!("\"{program}\""));
        line.extend(args.iter().map(|a| format!(" \"{a}\"")));
        line.push_str(&format!(" & echo !errorlevel!> \"{tmp}\" & move /y \"{tmp}\" \"{}\" >nul", status.display()));
        return (
            "cmd.exe".to_owned(),
            vec!["/d".into(), "/v:on".into(), "/s".into(), "/c".into(), format!("\"{line}\"")],
        );
    }
    let path = agent_path().filter(|_| !env.iter().any(|(k, _)| k == "PATH")).map(|path| ("PATH".to_owned(), path));
    let mut script: String =
        path.iter().chain(env).filter(|(k, _)| named(k)).map(|(k, v)| format!("export {k}={}\n", quote(v))).collect();
    script.push_str(&quote(program));
    for a in args {
        script.push(' ');
        script.push_str(&quote(a));
    }
    script.push_str(&format!(
        "\ncode=$?\nprintf '%s' \"$code\" > {} && mv -f {} {}\nexit $code\n",
        quote(&tmp),
        quote(&tmp),
        quote(&status.to_string_lossy())
    ));
    ("/bin/sh".to_owned(), vec!["-c".into(), script])
}

impl Molly {
    /// The installed, enabled agent new chats use: the selected model's, else the first ready.
    pub fn default_provider(&self) -> Option<&'static str> {
        if let Some(m) = self.default_model()
            && self.provider_ready(m.provider)
        {
            return Some(m.provider);
        }
        PROVIDERS.iter().map(|p| p.id).find(|id| self.provider_ready(id))
    }

    fn provider_ready(&self, id: &str) -> bool {
        self.providers.iter().any(|p| p.id == id && p.enabled && p.path.is_some())
    }

    /// An agent's own model list replaces Molly's fallback for it. Models chats still use
    /// stay listed, so a choice never silently turns into "Default model".
    pub fn set_agent_models(&mut self, provider: &'static str, mut models: Vec<models::ModelOption>) {
        // A live session's list doesn't say how much context each model holds: keep what the
        // agent answered when it was asked (`probe_context_sizes`).
        for m in models.iter_mut().filter(|m| m.context_max.is_none()) {
            m.context_max = self.find_model_for(Some(provider), &m.id).and_then(|known| known.context_max);
        }
        // Nor, sometimes, what each is for.
        for m in models.iter_mut().filter(|m| m.about.is_empty()) {
            m.about = self.find_model_for(Some(provider), &m.id).map(|known| known.about.clone()).unwrap_or_default();
        }
        // Nor which model Claude Code runs when none is picked.
        if provider == "claude" && !models.iter().any(|m| m.provider_default) {
            for m in &mut models {
                m.provider_default =
                    self.find_model_for(Some(provider), &m.id).is_some_and(|known| known.provider_default);
            }
        }
        let in_use: Vec<models::ModelOption> = self
            .models
            .iter()
            .filter(|m| m.provider == provider && !m.auto && !models.iter().any(|n| n.id == m.id))
            .filter(|m| {
                self.default_model().is_some_and(|o| o.provider == provider && o.id == m.id)
                    || self.naming_model().is_some_and(|o| o.provider == provider && o.id == m.id)
                    || self.threads.iter().any(|t| t.provider == provider && t.model.as_deref() == Some(m.id.as_str()))
            })
            .map(|m| models::ModelOption {
                id: m.id.clone(),
                name: m.name.clone(),
                provider: m.provider,
                ..Default::default()
            })
            .collect();
        self.models.retain(|m| m.provider != provider || m.auto);
        let at = self.models.iter().position(|m| m.provider == provider).unwrap_or(self.models.len());
        for (i, m) in models.into_iter().chain(in_use).enumerate() {
            self.models.insert(at + i, m);
        }
        self.model_probes.remove(provider);
        self.model_probe_failures.remove(provider);
        self.models_reported.insert(provider);
    }

    pub fn find_model(&self, id: &str) -> Option<&models::ModelOption> {
        self.find_model_for(None, id)
    }

    pub(crate) fn find_model_for(&self, provider: Option<&str>, id: &str) -> Option<&models::ModelOption> {
        self.models.iter().find(|m| m.id == id && provider.is_none_or(|p| m.provider == p))
    }

    pub(crate) fn default_model(&self) -> Option<&models::ModelOption> {
        self.find_model_for(self.selected_model_provider.as_deref(), self.selected_model.as_deref()?)
    }

    pub(crate) fn naming_model(&self) -> Option<&models::ModelOption> {
        self.find_model_for(self.title_model_provider.as_deref(), self.title_model.as_deref()?)
    }

    pub(crate) fn set_default_model(&mut self, provider: &str, id: &str) {
        self.selected_model_provider = Some(provider.to_owned());
        self.selected_model = Some(id.to_owned());
    }

    pub(crate) fn set_naming_model(&mut self, model: Option<(&str, &str)>) {
        self.title_model_provider = model.map(|(provider, _)| provider.to_owned());
        self.title_model = model.map(|(_, id)| id.to_owned());
    }

    pub(crate) fn model_row_id(&self, model: &models::ModelOption) -> String {
        if self.models.iter().any(|m| m.provider != model.provider && m.id == model.id) {
            format!("{}:{}", model.provider, model.id)
        } else {
            model.id.clone()
        }
    }

    /// The model the composer shows: the active thread's, else the default for new chats.
    pub fn composer_model(&self) -> Option<&models::ModelOption> {
        if let Some((provider, _, model)) = self.active_thread.and_then(|id| self.agents.next_agents.get(&id)) {
            return self
                .models
                .iter()
                .find(|m| m.provider == *provider && (model.as_ref() == Some(&m.id) || model.is_none() && m.auto));
        }
        match self.current_thread() {
            Some(t) if !t.provider.is_empty() => self.thread_model(t),
            _ => self.default_model(),
        }
    }

    /// The agent chat `id` goes on with from its next message, where that is another one.
    pub(crate) fn next_agent(&self, id: usize) -> Option<&'static str> {
        self.agents.next_agents.get(&id).map(|next| next.0)
    }

    /// The account the composer sends as with an agent: the chat's while it's with that agent,
    /// else the one new chats use.
    pub fn composer_account(&self, provider: &str) -> Option<&crate::state::Account> {
        if let Some((_, account, _)) =
            self.active_thread.and_then(|id| self.agents.next_agents.get(&id)).filter(|next| next.0 == provider)
        {
            return self.accounts_of(provider).iter().find(|a| Some(&a.id) == account.as_ref());
        }
        match self.current_thread() {
            Some(t) if t.provider == provider => self.thread_account(t),
            _ => self.active_account(provider),
        }
    }

    /// The number on that account's mark, for an agent with several.
    pub fn composer_number(&self, provider: &str) -> Option<usize> {
        self.account_number(provider, self.composer_account(provider))
    }

    pub(crate) fn thread_model(&self, t: &Thread) -> Option<&models::ModelOption> {
        // A running session's own model control says what it runs now.
        let live = t.control(crate::thread::ControlKind::Model).map(|c| &c.current);
        self.models
            .iter()
            .find(|m| m.provider == t.provider && Some(&m.id) == t.model.as_ref())
            .or_else(|| self.models.iter().find(|m| m.provider == t.provider && !m.auto && live == Some(&m.id)))
            .or_else(|| self.models.iter().find(|m| m.auto && m.provider == t.provider))
    }

    /// The path typed in Settings for an agent, whatever is there.
    pub(crate) fn custom_path(&self, provider: &str) -> Option<PathBuf> {
        let path = self.settings.provider_paths.get(provider)?.trim();
        let path = match path.strip_prefix("~/") {
            Some(rest) => rune::dirs::home()?.join(rest),
            None => PathBuf::from(path),
        };
        Some(path)
    }

    /// The executable picked in Settings for an agent.
    pub fn custom_bin(&self, provider: &str) -> Option<PathBuf> {
        self.custom_path(provider).filter(|path| executable_file(path))
    }

    /// Whether the chat's agent can compact its conversation on request (it has one going).
    pub fn can_compact(&self, t: &Thread) -> bool {
        t.session_id.is_some()
            && (matches!(t.provider.as_str(), "claude" | "codex" | "opencode")
                || t.commands.iter().any(|c| c.name == "compact"))
    }

    /// Asks the chat's agent to summarize the conversation now, as `/compact` does.
    pub fn compact_thread(&mut self, thread_id: usize) {
        if let Some(t) = self.threads.iter_mut().find(|t| t.id == thread_id) {
            t.only_its_task = false;
        }
        self.dispatch_turn(thread_id, Prompt::new("/compact".to_owned(), Vec::new()));
        if self.turn_running(thread_id)
            && let Some(t) = self.threads.iter_mut().find(|t| t.id == thread_id)
        {
            t.agent_status = Some(COMPACTING.into());
        }
    }

    /// Asks what fills the chat's context, if its agent is running and between turns: a turn never
    /// waits for this. The answer comes as `AgentEvent::Context`, or as `Usage`, or not at all.
    pub(crate) fn ask_context(&self, thread_id: usize) {
        if !self.turn_running(thread_id) {
            self.agents.send(thread_id, Cmd::Context);
        }
    }

    /// What the composer's model can do (fast tier, thinking off, context limits). For
    /// "Default" only a model the provider explicitly marks as default stands in.
    pub fn composer_caps(&self) -> Option<&models::ModelOption> {
        self.model_caps(self.composer_model()?)
    }

    /// Whether the composer runs `m`: picked by name, or as what its agent runs when none is.
    pub fn is_composer_model(&self, m: &models::ModelOption) -> bool {
        self.composer_model()
            .is_some_and(|now| now.provider == m.provider && (now.id == m.id || now.auto && m.provider_default))
    }

    pub(crate) fn model_caps<'a>(&'a self, m: &'a models::ModelOption) -> Option<&'a models::ModelOption> {
        if !m.auto {
            return Some(m);
        }
        self.models.iter().find(|o| o.provider == m.provider && o.provider_default)
    }

    /// How settings name a model: ids repeat across agents.
    pub(crate) fn context_key(m: &models::ModelOption) -> String {
        format!("{}:{}", m.provider, m.id)
    }

    /// The context limit picked for a model, as one it offers now; `None` is Auto.
    pub fn context_limit(&self, m: &models::ModelOption) -> Option<u64> {
        let m = self.model_caps(m).unwrap_or(m);
        let picked = *self.settings.context_limits.get(&Self::context_key(m))?;
        let sizes = models::context_limits(m.context_max);
        sizes.iter().find(|n| **n >= picked).or(sizes.last()).copied()
    }

    /// Picks the composer's model's context limit, for its open chats and new ones.
    pub fn set_context_limit(&mut self, limit: Option<u64>) {
        let Some(m) = self.composer_model().map(|m| self.model_caps(m).unwrap_or(m).clone()) else { return };
        self.set_model_context_limit(&m, limit);
    }

    pub fn set_model_context_limit(&mut self, m: &models::ModelOption, limit: Option<u64>) {
        let key = Self::context_key(m);
        match limit {
            Some(n) => self.settings.context_limits.insert(key, n),
            None => self.settings.context_limits.remove(&key),
        };
    }

    /// The reasoning levels the composer's model takes, lowest first.
    pub fn effort_levels(&self) -> Vec<String> {
        let Some(m) = self.composer_model() else { return Vec::new() };
        self.model_efforts(m)
    }

    pub(crate) fn model_efforts(&self, m: &models::ModelOption) -> Vec<String> {
        self.model_caps(m).map(|m| m.efforts.clone()).unwrap_or_else(|| models::provider_efforts(m.provider))
    }

    pub fn service_tier(&self, m: &models::ModelOption) -> Option<String> {
        if m.provider != "codex" || m.tiers.is_empty() {
            return m.fast_tier.clone().filter(|_| self.fast);
        }
        if self.settings.codex_tiers.get(&m.id).is_some_and(|id| id == models::STANDARD_TIER) {
            return None;
        }
        self.settings
            .codex_tiers
            .get(&m.id)
            .filter(|id| m.tiers.iter().any(|t| &t.id == *id))
            .or(m.default_tier.as_ref())
            .cloned()
    }

    /// Turns the composer's model's fast mode on or off. Codex's is saved per model, since some
    /// of its models are fast unless told otherwise.
    pub fn toggle_fast(&mut self) {
        let Some(m) = self.composer_caps().cloned() else { return };
        self.toggle_model_fast(&m);
    }

    pub fn toggle_model_fast(&mut self, m: &models::ModelOption) {
        if m.tiers.is_empty() {
            self.fast = !self.fast;
        } else if let Some(fast) = m.fast_tier.clone() {
            let on = self.service_tier(m).as_ref() == Some(&fast);
            self.settings.codex_tiers.insert(m.id.clone(), if on { models::STANDARD_TIER.to_owned() } else { fast });
        }
    }

    /// Keeps a model at the top of the picker, or stops.
    pub fn toggle_pinned_model(&mut self, m: &models::ModelOption) {
        let key = Self::context_key(m);
        match self.settings.pinned_models.iter().position(|k| *k == key) {
            Some(i) => {
                self.settings.pinned_models.remove(i);
            }
            None => self.settings.pinned_models.push(key),
        }
    }

    /// The level a turn asks for: the one picked, or the nearest the model takes.
    pub fn turn_effort(&self) -> String {
        self.effort_among(&self.effort_levels())
    }

    /// The one of `levels` a turn would ask for.
    pub(crate) fn effort_among(&self, levels: &[String]) -> String {
        let want = self.wanted_effort();
        models::nearest_effort(levels, want).unwrap_or_else(|| want.to_owned())
    }

    /// The level the open chat asks for: one an agent picked for it, else the slider's.
    fn wanted_effort(&self) -> &str {
        let picked = self
            .active_thread
            .and_then(|id| self.threads.iter().find(|t| t.id == id))
            .and_then(|t| t.effort.as_deref());
        picked.unwrap_or(&self.effort)
    }

    /// The slider moved: the person's level takes over from one an agent picked for this chat.
    pub fn set_effort(&mut self, level: String) {
        if let Some(t) = self.active_thread.and_then(|id| self.threads.iter_mut().find(|t| t.id == id)) {
            t.effort = None;
        }
        self.effort = level;
    }

    /// "Claude Code · Opus 5.5": an agent and the model it runs, for the divider where a chat
    /// changes either. A model left to the agent's choice is just the agent.
    fn running_label(&self, provider: &str, account: Option<&crate::state::Account>, model: Option<&str>) -> String {
        let agent = match self.account_number(provider, account) {
            Some(n) => format!("{} ({})", provider_name(provider), self.account_name(provider, n)),
            None => provider_name(provider).to_owned(),
        };
        match model.and_then(|id| self.find_model_for(Some(provider), id)).filter(|m| !m.auto) {
            Some(m) => format!("{agent} · {}", models::short_name(provider, &m.name)),
            None => agent,
        }
    }

    /// What a chat runs now, as `running_label` says it: its own model, else the live
    /// session's model control, else the agent's.
    pub(crate) fn thread_running(&self, t: &Thread) -> String {
        let live = t.control(crate::thread::ControlKind::Model).map(|c| c.current.as_str());
        self.running_label(&t.provider, self.thread_account(t), t.model.as_deref().or(live))
    }

    /// Picks a model for the active thread and for new chats. On a chat running another
    /// agent this continues the chat there (`switch_agent`): picking the model is the switch.
    pub fn choose_model(&mut self, id: &str) {
        if let Some(provider) = self.find_model(id).map(|m| m.provider) {
            self.choose_provider_model(provider, id);
        }
    }

    pub(crate) fn choose_provider_model(&mut self, provider: &'static str, id: &str) {
        let account = self.composer_account(provider).map(|a| a.id.clone());
        self.choose_account_model(provider, account, id);
    }

    /// Picks a model and the account it runs as (`None`: the agent's own sign-in). A chat goes on
    /// with another account the way it does with another agent.
    pub(crate) fn choose_account_model(&mut self, provider: &'static str, account: Option<String>, id: &str) {
        let Some(auto) = self.find_model_for(Some(provider), id).map(|m| m.auto) else {
            return;
        };
        self.use_provider_account(provider, account.as_deref());
        self.set_default_model(provider, id);
        let model = (!auto).then(|| id.to_owned());
        let Some(tid) = self.active_thread else { return };
        let Some(current) =
            self.threads.iter().find(|t| t.id == tid && !t.archived).map(|t| (t.provider.clone(), self.thread_key(t)))
        else {
            return;
        };
        if !current.0.is_empty() && current.1 != crate::accounts::session_key(provider, account.as_deref()) {
            self.switch_account(tid, provider, account, model);
            return;
        }
        self.agents.next_agents.remove(&tid);
        if self.queue_live_model(tid, id) {
            return;
        }
        let running = self.agents.sessions.get(&tid).is_some_and(|s| s.conn.is_some());
        let name = self.find_model_for(Some(provider), id).map(|m| m.name.clone()).unwrap_or_default();
        if let Some(t) = self.threads.iter_mut().find(|t| t.id == tid) {
            if t.provider.is_empty() {
                t.provider = provider.to_owned();
            }
            t.model = model;
            // The chat's list is as old as its last session. A model offered since joins it, or
            // the old choice would be the one shown, and the one the next session goes back to.
            if !running
                && !auto
                && let Some(list) = t.controls.iter_mut().find(|c| c.kind == crate::thread::ControlKind::Model)
                && !list.choices.iter().any(|ch| ch.value == id)
            {
                list.choices.push(crate::thread::Choice { value: id.to_owned(), name, description: String::new() });
            }
        }
        let control = self.model_control_for(tid, id);
        if let Some(control) = control {
            self.set_agent_control(tid, &control, id);
        }
    }

    fn model_control_for(&self, tid: usize, id: &str) -> Option<String> {
        self.threads
            .iter()
            .find(|t| t.id == tid)
            .and_then(|t| t.control(crate::thread::ControlKind::Model))
            .filter(|c| c.choices.iter().any(|ch| ch.value == id))
            .map(|c| c.id.clone())
    }

    pub(crate) fn queue_live_model(&mut self, tid: usize, id: &str) -> bool {
        if !self.agents.sessions.get(&tid).is_some_and(|s| s.conn.is_some()) {
            return false;
        }
        let Some(control) = self.model_control_for(tid, id) else { return false };
        self.set_agent_control(tid, &control, id);
        true
    }

    /// Continues a chat with another agent, as the account new chats use.
    #[cfg(test)]
    pub fn switch_agent(&mut self, thread_id: usize, provider: &'static str, model: Option<String>) {
        let account = self.active_account(provider).map(|a| a.id.clone());
        self.switch_account(thread_id, provider, account, model);
    }

    /// Continues a chat with another agent, or another account of the same one. What it leaves
    /// keeps its own session for a switch back, and the next message carries the conversation so
    /// far (`handoff.rs`).
    fn switch_account(
        &mut self,
        thread_id: usize,
        provider: &'static str,
        account: Option<String>,
        model: Option<String>,
    ) {
        if self.threads.iter().any(|t| t.id == thread_id && t.host.is_some()) {
            self.notify_activity("This chat uses the agent selected on the host.");
            return;
        }
        if self.turn_running(thread_id) {
            self.agents.next_agents.insert(thread_id, (provider, account, model));
            return;
        }
        self.agents.next_agents.remove(&thread_id);
        // It may have been unlinked while the turn ran.
        let account = account.filter(|id| self.accounts_of(provider).iter().any(|a| a.id == *id));
        let key = crate::accounts::session_key(provider, account.as_deref());
        let Some(from) = self.threads.iter().find(|t| t.id == thread_id).map(|t| self.thread_key(t)) else { return };
        let switched = {
            let Some(t) = self.threads.iter_mut().find(|t| t.id == thread_id && !t.archived) else {
                return;
            };
            if from == key {
                t.model = model;
                false
            } else {
                if !t.provider.is_empty()
                    && let Some(sid) = t.session_id.take()
                {
                    t.sessions.insert(from.clone(), sid);
                }
                t.provider = provider.to_owned();
                t.account = Some(account.unwrap_or_default());
                t.session_id = t.sessions.remove(&key);
                // Browsing models does not transfer the conversation to an intermediate agent.
                let origin = t.handoff_from.take().unwrap_or(from);
                t.handoff_from = (origin != key || t.session_id.is_none()).then_some(origin);
                t.model = model;
                // The old agent's controls, commands and sign-in belong to its session.
                t.controls.clear();
                t.commands.clear();
                t.signing_in = None;
                t.touch();
                true
            }
        };
        if switched {
            // The old agent's process has nothing left to say in this chat; switching back
            // resumes its session.
            self.agents.close(thread_id);
        }
    }

    fn apply_next_agent(&mut self, thread_id: usize) {
        if !self.turn_running(thread_id)
            && let Some((provider, account, model)) = self.agents.next_agents.remove(&thread_id)
        {
            self.switch_account(thread_id, provider, account, model);
        }
    }

    pub fn send_composer(&mut self) {
        if !self.composer_ready() {
            return;
        }
        let body = self.composer.text.trim().to_owned();
        if body.is_empty() && self.composer_files.is_empty() && self.composer_context.is_empty() {
            return;
        }
        // Worktree isolation must never silently become a turn in the home directory.
        if self.needs_worktree_project() {
            self.choose_chat_project();
            return;
        }
        crate::board::input::add_about(self);
        let files = std::mem::take(&mut self.composer_files);
        let context = std::mem::take(&mut self.composer_context);
        self.composer.clear();
        self.route = crate::state::Route::Chat;
        self.overlay = None;

        let existing = self.active_thread.filter(|id| self.threads.iter().any(|t| t.id == *id && !t.archived));
        let title_source = if !body.is_empty() {
            body.clone()
        } else if let Some(f) = files.first() {
            f.name.clone()
        } else {
            context.first().map(|c| c.title.clone()).unwrap_or_default()
        };
        let thread_id = match existing {
            Some(id) => id,
            None => {
                let id = self.create_thread(&title_source);
                self.hand_over_new_board(id);
                self.hand_over_new_drafts(id);
                // A Local or Worktree pick in the composer was for this chat only.
                self.env_mode = self.settings.default_env;
                id
            }
        };
        self.send_to_chat(thread_id, body, files, context);
    }

    pub fn send_followup(&mut self, thread_id: usize, index: usize) {
        if let Some(reason) = self.draft_protection(Some(thread_id)) {
            return self.notify(reason);
        }
        if let Some(ask) = self.waits_for_drive(Some(thread_id)) {
            if let Some(t) = self.threads.iter_mut().find(|t| t.id == thread_id) {
                t.queue_access = None;
            }
            return self.notify(ask);
        }
        let busy = self.turn_running(thread_id);
        if self.threads.iter().any(|t| t.id == thread_id && t.remote.is_some()) {
            self.notify_activity("Wait for the host to finish or reconnect to check this turn.");
            return;
        }
        let files = self
            .threads
            .iter()
            .find(|t| t.id == thread_id && !t.archived)
            .and_then(|t| t.followups.get(index))
            .map(|d| d.attachments.clone())
            .unwrap_or_default();
        if let Some(name) = self.note_missing(&files) {
            if busy {
                // Only this message was asked for; the others keep their turn.
                return self.notify(format!("{name} can’t be found. Put it back, or edit the message."));
            }
            let text =
                format!("{name} can’t be found, so queued messages are paused. Put it back, or edit the message.");
            let Some(t) = self.threads.iter_mut().find(|t| t.id == thread_id) else { return };
            t.queue_access = None;
            if matches!(t.items.last(), Some(Item::Notice { text: last, .. }) if *last == text) {
                self.notify(text);
            } else {
                self.push_notice(thread_id, text, None);
            }
            return;
        }
        let access = self.access(thread_id);
        let wait_for_settings = busy
            && self.threads.iter().find(|t| t.id == thread_id).is_some_and(|t| self.followup_waits_for_settings(t));
        let Some(t) = self.threads.iter_mut().find(|t| t.id == thread_id && !t.archived && index < t.followups.len())
        else {
            return;
        };
        let draft = t.followups.remove(index);
        if wait_for_settings {
            t.followups.insert(0, draft);
            t.queue_access = Some(access);
            t.touch();
            return;
        }
        if !busy {
            t.queue_access = (!t.followups.is_empty()).then_some(access);
        }
        self.send_to_chat(thread_id, draft.text, draft.attachments, draft.context);
        if let Some(t) = self.threads.iter_mut().find(|t| t.id == thread_id) {
            t.waited = t.items.iter().rposition(|item| matches!(item, Item::User { .. }));
        }
    }

    fn followup_waits_for_settings(&self, t: &Thread) -> bool {
        let thread_id = t.id;
        self.agents.next_agents.contains_key(&thread_id)
            || self.agents.next_controls.get(&thread_id).is_some_and(|c| !c.is_empty())
            || self.agents.sessions.get(&thread_id).and_then(|s| s.turn_settings.as_ref()).is_some_and(
                |(model, effort)| {
                    let cfg = self.turn_config(t);
                    &cfg.model != model || &cfg.effort != effort
                },
            )
    }

    pub(crate) fn followup_behavior_for(
        &self,
        id: usize,
        requested: crate::state::FollowupBehavior,
    ) -> crate::state::FollowupBehavior {
        use crate::state::FollowupBehavior::{Queue, Steer};
        if requested == Steer
            && self.agents.sessions.get(&id).is_some_and(|session| {
                session.busy
                    && !session.stopping
                    && session.conn.is_some()
                    && spec(&session.provider).is_some_and(|provider| provider.protocol == Protocol::CodexAppServer)
            })
            && self.threads.iter().find(|t| t.id == id).is_some_and(|t| {
                t.host.is_none()
                    && t.preparing.is_none()
                    && t.turn_access
                        == Some((
                            self.permission_for(self.asks_in(t), self.thread_model(t)),
                            self.mode == InteractionMode::Plan,
                        ))
                    && !self.followup_waits_for_settings(t)
            })
        {
            Steer
        } else {
            Queue
        }
    }

    pub(crate) fn send_to_chat(
        &mut self,
        thread_id: usize,
        body: String,
        files: Vec<Attachment>,
        context: Vec<crate::thread::ContextRef>,
    ) {
        self.send_with_access(thread_id, body, files, context, None);
    }

    /// `access` is what the message may do at most, when it was decided on earlier than now.
    pub(crate) fn send_with_access(
        &mut self,
        thread_id: usize,
        body: String,
        files: Vec<Attachment>,
        context: Vec<crate::thread::ContextRef>,
        access: Option<(Permission, bool)>,
    ) {
        self.apply_next_agent(thread_id);
        self.unsettle(thread_id);
        if body.trim() == "/compact"
            && files.is_empty()
            && context.is_empty()
            && self.threads.iter().any(|t| t.id == thread_id && self.can_compact(t))
        {
            return self.compact_thread(thread_id);
        }
        // A message sent with another model than the last one starts under a divider saying so.
        // Models are compared by id: a model's name can read differently before the agent's own
        // list arrives (`flint-v1.1-free`, then "Flint 1.1 Free"), and an unknown one is no switch.
        let divider = self.threads.iter().find(|t| t.id == thread_id).and_then(|t| {
            let (was_agent, was) = t.ran.as_ref()?;
            let handoff = *was_agent != self.thread_key(t);
            let switched = handoff || matches!((&t.ran_model, running_model(t)), (Some(a), Some(b)) if *a != b);
            (!t.provider.is_empty() && switched).then(|| Item::Switch {
                from: was.clone(),
                to: self.thread_running(t),
                handoff,
            })
        });
        let waiting_for_provider = self
            .threads
            .iter()
            .find(|t| t.id == thread_id && t.host.is_none())
            .is_some_and(|t| self.turn_provider(t).and_then(|p| self.provider_bin(p)).is_none());
        let message = if let Some(t) = self.threads.iter_mut().find(|t| t.id == thread_id) {
            let message = t.items.iter().filter(|item| matches!(item, Item::User { .. })).count();
            if let Some(d) = divider {
                t.push(d);
            }
            t.push(Item::User {
                text: body.clone(),
                attachments: files.clone(),
                context: context.clone(),
                checkpoint: None,
            });
            t.only_its_task = false;
            Some(message)
        } else {
            None
        };
        self.link_sent_prs(thread_id, &context);
        self.user_continued(thread_id);
        // A queued message, or one written on the board: the chat is where its answer is looked for.
        self.meet_design(Some(thread_id), &body);
        let of_board = context.iter().any(|c| c.kind == crate::thread::ContextKind::Board);
        if of_board || self.asks_for_design(&body) {
            self.browser_agent.asked_of_board.insert(thread_id);
        }
        if let Some(why) = self.design_refusal(Some(thread_id), &body) {
            return self.push_notice(thread_id, why, Some(NoticeAction::SendAgain));
        }
        let sent = self.link_skill(thread_id, &body);
        let mut prompt = Prompt::of(&sent, &files, &context);
        prompt.provider_message = message.filter(|_| waiting_for_provider);
        prompt.checkpoint_message = message;
        prompt.access = access;
        self.dispatch_turn(thread_id, prompt);
        let ran = self
            .threads
            .iter()
            .find(|t| t.id == thread_id && !t.provider.is_empty())
            .map(|t| (self.thread_key(t), self.thread_running(t)));
        if let Some(t) = self.threads.iter_mut().find(|t| t.id == thread_id) {
            let model = running_model(t);
            if ran.as_ref().is_some_and(|(agent, _)| t.ran.as_ref().is_none_or(|(was, _)| was != agent)) {
                t.ran_model = None;
            }
            t.ran = ran.or(t.ran.take());
            // A model not known yet never replaces the one that last ran.
            t.ran_model = model.or(t.ran_model.take());
        }
        if self.threads.iter().any(|t| t.id == thread_id && !t.held.is_empty())
            && !self.store.as_ref().is_some_and(|store| store.failed)
        {
            self.persist_turn_intent();
        }
    }

    /// A message that starts with one of Molly's skills, as this chat's agent should get it.
    /// The chat keeps showing what was typed. An agent that lists the skill itself takes
    /// `/name` as it is (Pi spells it `/skill:name`, and Codex's driver turns a skill it lists
    /// into its own `skill` input); any other agent is told to read the file. The
    /// instructions are never pasted in. `/design` is always Molly's once it's added.
    fn link_skill(&self, thread_id: usize, body: &str) -> String {
        let Some((skill, rest)) = crate::skills::leading(body, self.skills.offered(self.settings.design)) else {
            return body.to_owned();
        };
        if *skill == *crate::skills::DESIGN {
            return crate::skills::pointer(skill, rest);
        }
        let thread = self.threads.iter().find(|t| t.id == thread_id);
        let known = self.commands_for(thread);
        if known.iter().any(|c| c.name == skill.name) {
            return body.to_owned();
        }
        if known.iter().any(|c| c.name.strip_prefix("skill:") == Some(skill.name.as_str())) {
            return format!("/skill:{} {rest}", skill.name).trim_end().to_owned();
        }
        crate::skills::pointer(skill, rest)
    }

    /// Why no design can be made from this chat, or from a new one. An agent makes one with
    /// Molly's tools, which Pi and Muse don't take and a chat on another machine doesn't have.
    pub(crate) fn no_designs(&self, t: Option<&Thread>) -> Option<String> {
        if t.is_some_and(|t| t.host.is_some()) {
            return Some("Designs need a chat on this computer.".into());
        }
        let next = t.and_then(|t| self.agents.next_agents.get(&t.id)).map(|(provider, ..)| *provider);
        let agent = spec(next.or_else(|| t.map_or_else(|| self.composer_agent(), |t| self.turn_provider(t)))?)?;
        matches!(agent.protocol, Protocol::PiRpc | Protocol::Muse)
            .then(|| format!("{} can’t make designs. Choose another agent.", agent.name))
    }

    /// Why this message can't go to the chat: it asks for a design where none can be made.
    pub(crate) fn design_refusal(&self, thread: Option<usize>, body: &str) -> Option<String> {
        if !self.asks_for_design(body) {
            return None;
        }
        self.no_designs(self.threads.iter().find(|t| Some(t.id) == thread))
    }

    fn asks_for_design(&self, body: &str) -> bool {
        crate::skills::leading(body, self.settings.design.then(|| &*crate::skills::DESIGN)).is_some()
    }

    /// Whether `/design` can only mean Molly's in this chat: nobody else has one by that name.
    pub(crate) fn design_is_free(&self, t: Option<&Thread>) -> bool {
        let name = crate::skills::DESIGN.name.as_str();
        let theirs = self.commands_for(t).iter().any(|c| c.name.strip_prefix("skill:").unwrap_or(&c.name) == name);
        !theirs
            && !self.skills.skills.iter().any(|k| k.name == name)
            && !self.skills.commands.iter().any(|c| c.name == name)
    }

    /// Someone who writes `/design` before Design is added asks for it, as picking it does.
    fn meet_design(&mut self, thread: Option<usize>, body: &str) {
        if self.settings.design || crate::skills::leading(body, [&*crate::skills::DESIGN]).is_none() {
            return;
        }
        if self.design_is_free(self.threads.iter().find(|t| Some(t.id) == thread)) {
            self.use_design();
        }
    }

    /// Adds the Design skill. Choosing Design anywhere is asking for it.
    pub(crate) fn use_design(&mut self) {
        self.settings.design = true;
    }

    /// Makes what's in the box a message that asks for a design.
    pub(crate) fn ask_for_design(&mut self) {
        self.use_design();
        if crate::skills::leading(&self.composer.text, [&*crate::skills::DESIGN]).is_none() {
            self.composer.set_selection(0, 0);
            self.composer.insert(&format!("/{} ", crate::skills::DESIGN.name));
            let end = self.composer.text.len();
            self.composer.set_selection(end, end);
        }
        self.focus_composer_soon();
    }

    /// Sends a detached window's own draft to the chat that window shows, without touching
    /// the main window's composer or draft.
    pub fn send_window_message(&mut self, key: &str) {
        let Some(thread_id) = self.detached.get(key).copied() else { return };
        self.send_draft_from(key, thread_id);
    }

    /// Sends `text` to chat `key`, or starts a chat with it when the page is still a new one. What's
    /// in the chat box stays there. The chat it went to.
    pub(crate) fn tell_chat(
        &mut self,
        key: Option<usize>,
        text: String,
        context: Vec<crate::thread::ContextRef>,
    ) -> Option<usize> {
        let Some(id) = key else {
            if self.active_thread.is_some() {
                return None;
            }
            let kept = (
                std::mem::replace(&mut self.composer, rune::TextEdit::new(text)),
                std::mem::take(&mut self.composer_files),
                std::mem::replace(&mut self.composer_context, context),
            );
            self.send_composer();
            (self.composer, self.composer_files, self.composer_context) = kept;
            return self.active_thread;
        };
        if !self.threads.iter().any(|t| t.id == id && !t.archived) {
            return None;
        }
        let refused = self
            .draft_protection(Some(id))
            .map(|why| why.to_string())
            .or_else(|| self.waits_for_drive(Some(id)).map(|why| why.to_string()))
            .or_else(|| self.design_refusal(Some(id), &text));
        if let Some(why) = refused {
            self.notify(why);
            return None;
        }
        if self.remote_blocked(id) {
            self.reconnect(id);
            return None;
        }
        self.browser_agent.asked_of_board.insert(id);
        if self.turn_running(id) {
            let draft = crate::drafts::Draft { thread: Some(id), text, context, ..Default::default() };
            self.submit_followup_draft(id, draft, self.settings.followup_behavior);
        } else {
            self.send_to_chat(id, text, Vec::new(), context);
        }
        Some(id)
    }

    /// Sends the text a window's or pane's own field (`window_text[key]`) holds into a chat, or
    /// queues it while a turn runs.
    pub(crate) fn send_draft_from(&mut self, key: &str, thread_id: usize) {
        self.send_draft_with(key, thread_id, self.settings.followup_behavior);
    }

    pub(crate) fn send_draft_with(&mut self, key: &str, thread_id: usize, behavior: crate::state::FollowupBehavior) {
        if !self.threads.iter().any(|t| t.id == thread_id && !t.archived) {
            return;
        }
        if let Some(reason) = self.draft_protection(Some(thread_id)) {
            return self.notify(reason);
        }
        if self.remote_blocked(thread_id) {
            self.reconnect(thread_id);
            return;
        }
        if let Some(ask) = self.waits_for_drive(Some(thread_id)) {
            return self.notify(ask);
        }
        let text = self.window_text.get(key).map(|edit| edit.text.trim().to_owned()).unwrap_or_default();
        if self.answer_typed(thread_id, &text) {
            self.window_text.insert(key.to_owned(), rune::TextEdit::default());
            return;
        }
        self.meet_design(Some(thread_id), &text);
        if let Some(why) = self.design_refusal(Some(thread_id), &text) {
            return self.notify(why);
        }
        // A docked pane edits only the text of its chat's draft; the files and context go too.
        let pane = key == crate::panes::text_key(thread_id);
        let (mut attachments, mut context) = (Vec::new(), Vec::new());
        if pane {
            if self.pictures_due(Some(thread_id)) > 0 {
                return self.notify("Wait for Molly to prepare the image attachments.");
            }
            if let Some(draft) = self.drafts.get(&Some(thread_id)) {
                (attachments, context) = (draft.attachments.clone(), draft.context.clone());
            }
            if let Some(name) = self.note_missing(&attachments) {
                return self.notify(format!("{name} can’t be found. Open the chat to remove it, or put it back."));
            }
        }
        if text.is_empty() && attachments.is_empty() && context.is_empty() {
            return;
        }
        if self.find_agent(Some(thread_id), false) {
            return;
        }
        if let Some(edit) = self.window_text.get_mut(key) {
            *edit = rune::TextEdit::default();
        }
        if pane && let Some(draft) = self.drafts.get_mut(&Some(thread_id)) {
            draft.attachments.clear();
            draft.context.clear();
            if draft.is_empty() {
                self.drafts.remove(&Some(thread_id));
            }
        }
        if self.turn_running(thread_id) {
            self.submit_followup_draft(
                thread_id,
                crate::drafts::Draft { thread: Some(thread_id), text, attachments, context, ..Default::default() },
                behavior,
            );
        } else {
            self.send_to_chat(thread_id, text, attachments, context);
        }
    }

    pub(crate) fn composer_ready(&mut self) -> bool {
        if let Some(reason) = self.draft_protection(self.active_thread) {
            self.notify(reason);
            return false;
        }
        if self.host_send_blocked() {
            return false;
        }
        if let Some(ask) = self.waits_for_drive(self.active_thread) {
            self.notify(ask);
            return false;
        }
        let written = self.composer.text.trim().to_owned();
        self.meet_design(self.active_thread, &written);
        if let Some(why) = self.design_refusal(self.active_thread, &written) {
            self.notify(why);
            return false;
        }
        if !self.preparing_attachments.is_empty() {
            self.notify("Wait for Molly to prepare the image attachments.");
            return false;
        }
        let files = self.composer_files.clone();
        self.note_missing(&files).is_none()
    }

    /// Adds files to the next message (from the file picker or a drop on the composer).
    pub fn attach_files(&mut self, paths: &[PathBuf]) {
        self.composer_drop_hover = false;
        let mut skipped = 0;
        for p in paths {
            match Attachment::from_path(p).or_else(|| Attachment::from_folder(p)) {
                Some(a) if a.image.is_some() => {
                    if self.composer_files.iter().any(|f| f.path == a.path)
                        && !self.missing_attachments.contains(&a.path)
                    {
                        continue;
                    }
                    let resize = self.settings.resize_image_attachments;
                    self.prepare_attachment(Some(a.path.clone()), move |dir| {
                        crate::attachment_image::prepare_file(a, resize, dir)
                    });
                }
                Some(a) if !a.is_folder() && crate::attachment_image::is_lent(p) => {
                    self.prepare_attachment(Some(a.path.clone()), move |dir| {
                        crate::attachment_image::keep_lent(a, dir)
                    });
                }
                Some(a) => {
                    let was_missing = self.missing_attachments.remove(&a.path);
                    if let Some(existing) = self.composer_files.iter_mut().find(|f| f.path == a.path) {
                        if was_missing {
                            *existing = a;
                        }
                    } else if self.composer_files.len() + self.preparing_attachments.len() < MAX_ATTACHMENTS {
                        self.composer_files.push(a);
                    } else {
                        skipped += 1;
                    }
                }
                None => skipped += 1,
            }
        }
        if skipped > 0 {
            let message = if self.composer_files.len() + self.preparing_attachments.len() >= MAX_ATTACHMENTS {
                format!("A message takes up to {MAX_ATTACHMENTS} files.")
            } else {
                "That file can’t be found. It may have been moved or deleted.".to_owned()
            };
            self.toast = Some(crate::state::Toast { message, undo: false, open_chat: None, offer: None });
        }
    }

    fn prepare_attachment(
        &mut self,
        source: Option<String>,
        work: impl FnOnce(&Path) -> Result<Attachment, &'static str> + Send + 'static,
    ) {
        if self.composer_files.len() + self.preparing_attachments.len() >= MAX_ATTACHMENTS {
            self.notify(format!("A message takes up to {MAX_ATTACHMENTS} files."));
            return;
        }
        let picture = uuid::Uuid::now_v7();
        self.preparing_attachments.push(picture);
        if !self.try_spawn_job(move || {
            let result = pasted_dir().ok_or("Molly couldn't locate the attachment folder.").and_then(|dir| work(&dir));
            Box::new(move |s: &mut Molly| {
                match result {
                    Ok(mut a) => {
                        if let Some(source) = &source {
                            s.missing_attachments.remove(source);
                        }
                        let Some(into) = s.picture_done(picture) else {
                            return s.discard_unused_image(&a.path);
                        };
                        if let Some(existing) =
                            into.iter_mut().find(|f| f.path == a.path || source.as_ref() == Some(&f.path))
                        {
                            *existing = a;
                            return;
                        }
                        if source.is_none() {
                            let name =
                                |n: usize| if n == 1 { "Pasted image".to_owned() } else { format!("Pasted image {n}") };
                            a.name = (1..).map(name).find(|n| !into.iter().any(|f| f.name == *n)).unwrap_or_default();
                        }
                        into.push(a);
                    }
                    // A draft deleted or cleared meanwhile has no use for the news.
                    Err(error) => {
                        if s.picture_done(picture).is_some() {
                            s.drop_empty_drafts();
                            s.notify(error);
                        }
                    }
                }
            })
        }) {
            self.picture_done(picture);
            self.notify("Molly couldn't start preparing this attachment.");
        }
    }

    pub fn remove_attachment(&mut self, path: &str) {
        self.composer_files.retain(|f| f.path != path);
        self.missing_attachments.remove(path);
        self.discard_unused_image(path);
    }

    /// A paste into the composer: copied files become chips, and a picture (a screenshot, an
    /// image copied from a page) is saved as a PNG and attached. Returns false for text, which
    /// the field then pastes as usual, unless it's a long one. A picture that comes with words (a
    /// copy from a rich document) pastes the words.
    pub fn paste_into_composer(&mut self, content: &rune::ClipboardContent) -> bool {
        if !content.files().is_empty() {
            let files = content.files().to_vec();
            self.attach_files(&files);
            return true;
        }
        let Some(image) = content.image().filter(|_| content.text().trim().is_empty()).cloned() else {
            return self.paste_long_text(content.text());
        };
        let resize = self.settings.resize_image_attachments;
        self.prepare_attachment(None, move |dir| crate::attachment_image::prepare_paste(image.png(), resize, dir));
        true
    }

    /// A log or a whole file would push the message out of its own box, so it goes along as a tile.
    fn paste_long_text(&mut self, words: &str) -> bool {
        let lines = words.trim_end().lines().count();
        if lines <= LONG_PASTE_LINES && words.chars().nth(LONG_PASTE_CHARS).is_none() {
            return false;
        }
        // A command reads the words after its name.
        if self.composer.text.is_empty() && words.starts_with('/') || self.composer.text.starts_with('/') {
            return false;
        }
        let title = words
            .lines()
            .find(|line| !line.trim().is_empty())
            .map(|line| crate::browser_pick::snippet(line, 60))
            .unwrap_or_default();
        let size = if lines > 1 { format!("{lines} lines") } else { format!("{} characters", words.chars().count()) };
        self.keep_context(ContextRef::new(ContextKind::Pasted, title, size, words), "");
        true
    }

    /// Puts a long paste in the message after all, where the caret is.
    pub(crate) fn unwrap_paste(&mut self, index: usize) {
        if self.composer_context.get(index).is_none_or(|c| c.kind != ContextKind::Pasted) {
            return;
        }
        let paste = self.composer_context.remove(index);
        self.composer.insert(&paste.body);
    }

    fn create_thread(&mut self, body: &str) -> usize {
        let id = self.allocate_chat_id();
        let mut t = Thread::new(id, title_from_prompt(body), self.active_project);
        if let Some(provider) = self.default_provider() {
            t.provider = provider.to_owned();
            t.model = self.default_model().filter(|m| m.provider == provider && !m.auto).map(|m| m.id.clone());
        }
        t.worktree_pending = self.env_mode == EnvMode::Worktree;
        if !t.worktree_pending {
            t.cwd = self
                .current_project()
                .map(|p| p.path.clone())
                .or_else(|| rune::dirs::home().map(|h| h.to_string_lossy().into_owned()));
        }
        t.asks = Some(self.new_chat_asks.take().unwrap_or(self.permission));
        self.threads.insert(0, t);
        self.active_thread = Some(id);
        (self.begun, self.forked) = (Some((id, None)), false);
        self.leaving = Some(Leaving::Sent);
        id
    }

    /// Whether chat `id` is still on its way in, begun by a message a moment ago.
    pub(crate) fn just_begun(&self, id: usize) -> bool {
        !self.forked && self.just_listed(id)
    }

    /// Whether chat `id` joined the sidebar a moment ago, begun by a message or split off another.
    pub(crate) fn just_listed(&self, id: usize) -> bool {
        self.begun.is_some_and(|(chat, _)| chat == id)
    }

    /// Called from `poll`: by a second on, the chat is in like any other. Says when the words sent
    /// have left the box, which is empty until then. They set off when the first page with them on
    /// it shows, not when it's asked for.
    pub(crate) fn settle_begun(&mut self, t: f64) -> bool {
        let was = self.leaving;
        self.begun = self
            .begun
            .map(|(chat, from)| (chat, from.unwrap_or(t)))
            .filter(|(_, from)| t - from < 1.0)
            .map(|(chat, from)| (chat, Some(from)));
        self.leaving = self.leaving.filter(|_| self.begun.is_some()).and_then(|leaving| match leaving {
            Leaving::Sent => Some(Leaving::Drawing(t)),
            Leaving::Drawing(from) if t > from => Some(Leaving::Moving(t)),
            Leaving::Moving(from) if t - from >= 0.1 => None,
            same => Some(same),
        });
        was.is_some() && self.leaving.is_none()
    }

    /// A new chat with the project and agent of chat `like`, which stays the one that's open.
    pub(crate) fn create_beside(&mut self, like: Option<usize>, body: &str) -> usize {
        // What's picked on New chat is for the chat started there.
        let (open, picked) = (self.active_thread, self.new_chat_asks.take());
        let id = self.create_thread(body);
        (self.active_thread, self.new_chat_asks) = (open, picked);
        let like = self.threads.iter().find(|t| Some(t.id) == like && t.host.is_none() && !t.provider.is_empty());
        let Some((project, provider, model, account, effort)) =
            like.map(|t| (t.project, t.provider.clone(), t.model.clone(), t.account.clone(), t.effort.clone()))
        else {
            return id;
        };
        let folder = self.projects.iter().find(|p| Some(p.id) == project).map(|p| p.path.clone());
        if let Some(t) = self.threads.iter_mut().find(|t| t.id == id) {
            (t.project, t.provider, t.model, t.account, t.effort) = (project, provider, model, account, effort);
            if !t.worktree_pending {
                t.cwd = folder.or_else(|| rune::dirs::home().map(|h| h.to_string_lossy().into_owned()));
            }
            if project.is_none() {
                t.worktree_pending = false;
            }
        }
        id
    }

    /// A chat's worktree is ready (or couldn't be made): start the messages that waited.
    pub(crate) fn worktree_ready(&mut self, thread_id: usize, generation: u64, made: Result<(String, String), String>) {
        let Some(t) = self.threads.iter_mut().find(|t| t.id == thread_id) else {
            if let Ok((path, _)) = made {
                self.park_deleted_chat_worktree(path);
            }
            return;
        };
        if t.prep_gen != generation {
            self.late_worktree(thread_id, made);
            return;
        }
        t.preparing = None;
        match made {
            Ok((path, branch)) => {
                t.worktree_pending = false;
                t.worktree_title = None;
                t.cwd = Some(path);
                t.worktree_branch = Some(branch);
                t.touch();
                if t.archived {
                    self.park_worktree(thread_id);
                }
            }
            Err(e) if t.delegated_from.is_some() => {
                let why = format!("Couldn’t make its own copy. {}", crate::git_actions::no_sign_in(&e));
                t.held.clear();
                t.notice(why.clone(), true);
                self.cancel_delegate(thread_id, &why);
                self.refresh_thread_status(thread_id);
                return;
            }
            Err(e) => {
                let mut text = format!("Couldn’t make its own copy. {}", crate::git_actions::first_error(&e));
                if !t.held.is_empty() {
                    text.push_str(" Your message is still waiting.");
                }
                t.push(Item::Notice { text, error: true, action: Some(NoticeAction::WorktreeFailed) });
                self.refresh_thread_status(thread_id);
                return;
            }
        }
        self.send_held(thread_id);
        self.refresh_thread_status(thread_id);
    }

    /// A worktree finished after Stop cancelled its chat's first turn. The chat takes it while
    /// nothing has run since; once it works in the project folder, the new worktree (with
    /// nothing in it yet) and its branch go.
    fn late_worktree(&mut self, thread_id: usize, made: Result<(String, String), String>) {
        let Ok((path, branch)) = made else {
            return;
        };
        let started = self.agents.sessions.contains_key(&thread_id);
        if let Some(t) = self
            .threads
            .iter_mut()
            .find(|t| t.id == thread_id && !started && t.preparing.is_none() && t.held.is_empty())
        {
            t.worktree_pending = false;
            t.worktree_title = None;
            t.cwd = Some(path);
            t.worktree_branch = Some(branch);
            t.touch();
            if t.archived {
                self.park_worktree(thread_id);
            }
            return;
        }
        let repo = self
            .threads
            .iter()
            .find(|t| t.id == thread_id)
            .and_then(|t| t.project)
            .and_then(|id| self.projects.iter().find(|p| p.id == id))
            .map(|p| p.path.clone());
        self.spawn_job(move || {
            if crate::worktrees::park(&path) == crate::worktrees::Parked::Removed
                && let Some(repo) = repo
            {
                let _ = crate::git_process::run(git_command().args(["branch", "-d", &branch]).current_dir(repo));
            }
            Box::new(|_: &mut Molly| {})
        });
    }

    fn turn_config(&self, t: &Thread) -> TurnConfig {
        let model = self.thread_model(t);
        let caps = model.and_then(|m| self.model_caps(m));
        let levels = model.map(|m| self.model_efforts(m)).unwrap_or_else(|| models::provider_efforts(&t.provider));
        let want = t.effort.as_deref().unwrap_or(&self.effort);
        TurnConfig {
            model: t.model.clone().filter(|m| !model.is_some_and(|o| o.auto && &o.id == m)),
            effort: models::nearest_effort(&levels, want).unwrap_or_else(|| {
                // Codex resolves the level against its live catalog just before turn/start.
                if t.provider == "codex" { want.to_owned() } else { String::new() }
            }),
            permission: self.permission_for(self.asks_in(t), model),
            plan: self.mode == InteractionMode::Plan,
            fast_tier: caps.and_then(|m| self.service_tier(m)),
            thinking: self.thinking || !caps.is_some_and(|m| m.thinking_off),
            auto_compact: model.filter(|m| m.provider == "claude").and_then(|m| self.context_limit(m)),
            ultracode: caps.filter(|m| m.ultracode).map(|_| self.ultracode),
        }
    }

    fn spawn_config(&self, t: &Thread) -> SpawnConfig {
        SpawnConfig {
            turn: self.turn_config(t),
            cwd: t.cwd.clone().unwrap_or_else(|| ".".to_owned()),
            resume: t.session_id.clone(),
            copy: t.is_theirs(),
            mcp: {
                let mut servers = self.enabled_mcp_servers();
                // Agents get Molly's browser as an MCP server for their chat, so a call can be
                // shown in that chat and allowed there (browser_agent.rs).
                if !cfg!(test)
                    && !rune::is_headless()
                    && let (Some(socket), Ok(exe)) = (crate::browser_agent::socket_path(), std::env::current_exe())
                {
                    servers.push(crate::mcp::McpServer {
                        name: crate::browser_agent::SERVER.to_owned(),
                        enabled: true,
                        transport: crate::mcp::McpTransport::Stdio {
                            command: exe.to_string_lossy().into_owned(),
                            args: vec!["--mcp-browser".to_owned()],
                            env: vec![
                                (crate::browser_agent::SOCKET_ENV.to_owned(), socket.to_string_lossy().into_owned()),
                                (crate::browser_agent::THREAD_ENV.to_owned(), t.id.to_string()),
                            ],
                        },
                    });
                }
                servers
            },
            codex: CodexOptions {
                summary: self.settings.codex_summary.clone(),
                verbosity: self.settings.codex_verbosity.clone(),
                web_search: self.settings.codex_web_search.clone(),
                context_limit: self
                    .thread_model(t)
                    .filter(|m| m.provider == "codex")
                    .and_then(|m| self.context_limit(m)),
            },
            saved_controls: t.controls.clone(),
        }
    }

    pub(crate) fn provider_bin(&self, provider: &str) -> Option<PathBuf> {
        if let Some(custom) = self.custom_bin(provider) {
            return self.providers.iter().any(|p| p.id == provider && p.enabled).then_some(custom);
        }
        self.providers.iter().find(|p| p.id == provider && p.enabled).and_then(|p| p.path.clone())
    }

    fn push_notice(&mut self, thread_id: usize, text: String, action: Option<NoticeAction>) {
        self.cancel_delegate(thread_id, &text);
        if let Some(t) = self.threads.iter_mut().find(|t| t.id == thread_id) {
            t.interrupt_workflow();
            t.queue_access = None;
            t.push(Item::Notice { text, error: true, action });
        }
    }

    /// Makes sure the thread's agent is running with its launch settings, starting (or
    /// restarting, when idle and those changed) it as needed.
    fn ensure_conn(
        &mut self,
        thread_id: usize,
        provider: &'static ProviderSpec,
        bin: &Path,
        cfg: &SpawnConfig,
    ) -> std::io::Result<()> {
        let launch_key = match provider.protocol {
            // Effort, speed, thinking and the context limit are launch flags for Claude Code, and
            // so is being allowed to bypass permissions: entering or leaving Full access restarts
            // it (other permission modes switch in place).
            Protocol::ClaudeStream => {
                let t = &cfg.turn;
                let bypass = t.permission == crate::state::Permission::FullAccess;
                format!("{}|{}|{:?}|{}|{:?}|{bypass}", cfg.cwd, t.effort, t.fast_tier, t.thinking, t.auto_compact)
            }
            // Codex takes its Settings options when its thread starts.
            Protocol::PiRpc | Protocol::Muse => format!("{}|{:?}", cfg.cwd, cfg.turn),
            Protocol::CodexAppServer => format!("{}|{:?}", cfg.cwd, cfg.codex),
            // OpenCode's permission rules are launch config (`opencode_rules`).
            Protocol::Acp if provider.id == "opencode" => format!("{}|{:?}", cfg.cwd, cfg.turn.permission),
            _ => cfg.cwd.clone(),
        };
        // A different account (or none) is a different agent process.
        let with = |ultracode: Option<bool>| format!("{launch_key}|{bin:?}|{ultracode:?}");
        let (mut launch_key, ultracode_off) = (with(cfg.turn.ultracode), with(Some(false)));
        let account = match self.threads.iter().find(|t| t.id == thread_id && !t.provider.is_empty()) {
            Some(t) => self.thread_account(t),
            None => self.active_account(provider.id),
        }
        .cloned();
        let account_id = account.as_ref().map(|a| &a.id);
        let session = self.agents.sessions.entry(thread_id).or_insert_with(|| Session::new(provider.id));
        // A model without Ultracode runs as well in a session that was started with it off. The other
        // way round it restarts, since the person's own Claude settings may have it on.
        if cfg.turn.ultracode.is_none() && session.launch_key == ultracode_off {
            launch_key = ultracode_off;
        }
        let restart = session.conn.is_none()
            || session.provider != provider.id
            || (!session.busy && (session.launch_key != launch_key || session.account_id.as_ref() != account_id));
        if !restart {
            return Ok(());
        }
        if let Some(c) = session.conn.take() {
            let ending = c.terminate();
            self.agents.is_ending(thread_id, ending);
        }
        let Some(cleared) = self.cleared(thread_id, &cfg.cwd) else {
            return Err(std::io::Error::other("its folder isn’t trusted"));
        };
        let session = self.agents.sessions.get_mut(&thread_id).expect("session");
        // A chat continued with another agent runs that agent now.
        session.provider = provider.id.to_owned();
        let vars = self.account_vars(provider.id, account.as_ref());
        let (mut cmd, driver) = harness(provider, bin, cfg, self.agents.id, &vars);
        // A chosen account runs the agent against its own config folder.
        if account.is_some() {
            crate::accounts::isolate(&mut cmd, provider.id);
        }
        cmd.envs(vars);
        let (generation, conn) = self.agents.spawn_conn(thread_id, cmd, driver, &cleared)?;
        let session = self.agents.sessions.get_mut(&thread_id).expect("session");
        session.generation = generation;
        session.conn = Some(conn);
        session.launch_key = launch_key;
        session.context_limit = cfg.turn.auto_compact.or(cfg.codex.context_limit);
        session.account_id = account_id.cloned();
        session.last_used = Instant::now();
        session.background = false;
        session.rest();
        if let Some(t) = self.threads.iter_mut().find(|t| t.id == thread_id) {
            t.controls.clear();
            // Its session is in this account's folder, so the chat stays with it.
            t.account = Some(account.map(|a| a.id).unwrap_or_default());
        }
        Ok(())
    }

    pub(crate) fn turn_provider(&self, t: &Thread) -> Option<&'static str> {
        if t.provider.is_empty() { self.default_provider() } else { spec(&t.provider).map(|p| p.id) }
    }

    fn provider_unavailable(t: &Thread) -> String {
        if t.provider.is_empty() {
            "No agent is ready.".to_owned()
        } else {
            format!("{} isn’t available.", provider_name(&t.provider))
        }
    }

    pub(crate) fn dispatch_turn(&mut self, thread_id: usize, mut prompt: Prompt) {
        if prompt.delivery == PromptDelivery::Uncertain {
            return;
        }
        self.apply_next_agent(thread_id);
        // Whatever starts a turn, the chat has gone on: a planned resume would send twice.
        self.user_continued(thread_id);
        if !prompt.workflow {
            if let Some(t) = self.threads.iter_mut().find(|t| {
                t.id == thread_id && t.workflow.as_ref().is_some_and(|w| w.phase == crate::workflow::Phase::Joining)
            }) {
                t.interrupt_workflow();
            }
            self.restore_plan_mode(thread_id);
        }
        prompt.access.get_or_insert(self.access(thread_id));
        // Never replay a child into the process directory if checkout creation was interrupted.
        if self
            .threads
            .iter()
            .any(|t| t.id == thread_id && t.delegated_from.is_some() && t.cwd.is_none() && t.preparing.is_none())
        {
            self.push_notice(
                thread_id,
                "This subagent never got its own copy to work in. Ask for it again in the chat that started it.".into(),
                None,
            );
            return;
        }
        if self.threads.iter().any(|t| t.id == thread_id && t.host.is_some()) {
            return self.connect_host(thread_id, Some(prompt));
        }
        if let Some(t) = self
            .threads
            .iter_mut()
            .find(|t| t.id == thread_id && (t.waiting_for_folder() || t.waiting_for_checkpoint()))
        {
            t.held.push(prompt);
            self.refresh_thread_status(thread_id);
            return;
        }
        let Some(prompt) = self.hold_for_drive(thread_id, prompt) else { return };
        let Some(prompt) = self.hold_for_trust(thread_id, prompt) else { return };
        if let Some(t) = self.threads.iter_mut().find(|t| t.id == thread_id && t.worktree_pending) {
            t.held.push(prompt);
            self.begin_worktree(thread_id);
            return;
        }
        if self.worktrees.removing.contains(&thread_id) {
            if let Some(t) = self.threads.iter_mut().find(|t| t.id == thread_id) {
                t.preparing = Some("Waiting for Git to finish".into());
                t.held.push(prompt);
                self.refresh_thread_status(thread_id);
            }
            return;
        }
        // A worktree Molly removed (or whose folder went missing) comes back from its branch first;
        // if it couldn't, the message waits for the user's choice (`worktrees.rs`).
        self.restore_worktree(thread_id);
        let waits = self.worktree_needs_restore(thread_id);
        if let Some(t) = self.threads.iter_mut().find(|t| t.id == thread_id && (t.preparing.is_some() || waits)) {
            t.held.push(prompt);
            self.refresh_thread_status(thread_id);
            return;
        }
        // The chat's folder (a moved project, a folder deleted outside Molly) is gone: the
        // message waits until the user picks where the chat works now.
        if self.chat_folder_missing(thread_id) {
            self.cancel_delegate(thread_id, "The subagent’s folder isn’t available.");
            if let Some(t) = self.threads.iter_mut().find(|t| t.id == thread_id) {
                t.held.push(prompt);
            }
            self.refresh_thread_status(thread_id);
            return;
        }
        let Some(t) = self.threads.iter().find(|t| t.id == thread_id) else {
            return;
        };
        let provider = self.turn_provider(t);
        let bin = provider.and_then(|p| self.provider_bin(p));
        if let Some(message) = prompt.provider_message {
            let messages = t.items.iter().filter(|item| matches!(item, Item::User { .. })).count();
            if let Some(newer_messages) = messages.checked_sub(1).and_then(|last| last.checked_sub(message)) {
                let notice = if bin.is_some() {
                    "Your message hasn’t been sent. Send it when you’re ready.".into()
                } else {
                    format!(
                        "{} Your message hasn’t been sent. Connect an agent, then send it from here.",
                        Self::provider_unavailable(t)
                    )
                };
                self.push_notice(thread_id, notice, Some(NoticeAction::ProviderUnavailable { newer_messages }));
            }
            return;
        }
        let (Some(provider), Some(bin)) = (provider.and_then(spec), bin) else {
            let available = Self::provider_unavailable(t);
            if prompt.recovering
                && let Some(t) = self.threads.iter_mut().find(|t| t.id == thread_id)
            {
                t.held.push(prompt);
            }
            self.push_notice(
                thread_id,
                format!("{available} Install an agent or turn one on in Settings › Agents."),
                Some(NoticeAction::OpenProviders),
            );
            return;
        };
        // Its files may have gone while it waited. The agent would be told of a file it can't read.
        if let Some(name) = self.note_missing(&prompt.files) {
            let messages = self
                .threads
                .iter()
                .find(|t| t.id == thread_id)
                .map_or(0, |t| t.items.iter().filter(|item| matches!(item, Item::User { .. })).count());
            let newer_messages = prompt.checkpoint_message.map_or(0, |n| messages.saturating_sub(n + 1));
            self.cancel_delegate(thread_id, "An attached file can’t be found.");
            self.push_notice(
                thread_id,
                format!(
                    "{name} can’t be found, so your message hasn’t been sent. Put it back, then send it from here."
                ),
                Some(NoticeAction::ProviderUnavailable { newer_messages }),
            );
            self.refresh_thread_status(thread_id);
            return;
        }
        // Only a turn that can be sent should checkpoint the folder.
        let Some(mut prompt) = self.checkpoint_first(thread_id, prompt) else {
            return;
        };
        let Some(t) = self.threads.iter().find(|t| t.id == thread_id) else {
            return;
        };
        let mut cfg = self.spawn_config(t);
        if let Some((permission, plan)) = prompt.access {
            // A delayed turn or child can become more restricted, never more permissive.
            if permission != cfg.turn.permission {
                cfg.turn.permission = Permission::Supervised;
            }
            cfg.turn.plan = plan || cfg.turn.plan && !self.works_for_workflow(thread_id, &prompt);
        }
        if let Some(t) = self.threads.iter_mut().find(|t| t.id == thread_id) {
            t.provider = provider.id.to_owned();
        }
        prompt.delivery = PromptDelivery::Uncertain;
        self.agents.pending_turns.entry(thread_id).or_default().push_back(PendingTurn {
            prompt,
            provider,
            bin,
            cfg,
            saved: None,
        });
        let protected = self.store.as_ref().is_some_and(|store| store.timeline_write_protected(thread_id));
        let saved = if protected {
            let (done, saved) = mpsc::channel();
            let _ = done.send(false);
            saved
        } else {
            self.persist_turn_intent()
        };
        self.agents.pending_turns.get_mut(&thread_id).unwrap().back_mut().unwrap().saved = Some(saved);
        if protected || self.store.is_none() {
            self.poll_turn_intents();
        }
        self.refresh_thread_status(thread_id);
    }

    pub(crate) fn hold_pending_turns(&mut self, thread_id: usize) {
        let Some(pending) = self.agents.pending_turns.remove(&thread_id) else { return };
        if let Some(t) = self.threads.iter_mut().find(|t| t.id == thread_id) {
            for PendingTurn { mut prompt, .. } in pending.into_iter().rev() {
                prompt.delivery = PromptDelivery::Unsent;
                // In the order they were written, with whatever waited already.
                let at = t
                    .held
                    .iter()
                    .position(|p| p.checkpoint_message.is_none_or(|n| Some(n) > prompt.checkpoint_message))
                    .unwrap_or(t.held.len());
                t.held.insert(at, prompt);
            }
        }
    }

    fn poll_turn_intents(&mut self) -> bool {
        use mpsc::TryRecvError;
        let mut changed = false;
        for id in self.agents.pending_threads() {
            if !self.threads.iter().any(|t| t.id == id && !t.archived) {
                self.hold_pending_turns(id);
                continue;
            }
            while let Some(saved) = self.agents.pending_turns.get(&id).and_then(|q| q.front()?.saved.as_ref()) {
                match saved.try_recv() {
                    Err(TryRecvError::Empty) => break,
                    Ok(false) | Err(TryRecvError::Disconnected) => {
                        if let Some(store) = &mut self.store
                            && !store.timeline_write_protected(id)
                        {
                            store.failed = true;
                        }
                        self.hold_pending_turns(id);
                        self.agents.unsaved.insert(id);
                        // A disk that is full on and off says it once.
                        let said = self.threads.iter().any(|t| {
                            t.id == id && matches!(t.items.last(), Some(Item::Notice { text, .. }) if text == NOT_SAVED)
                        });
                        if !said {
                            self.push_notice(id, NOT_SAVED.into(), None);
                        }
                    }
                    Ok(true) => {
                        let pending = self.agents.pending_turns.get_mut(&id).unwrap();
                        let turn = pending.pop_front().unwrap();
                        if pending.is_empty() {
                            self.agents.pending_turns.remove(&id);
                        }
                        if let Err(mut prompt) = self.send_saved_turn(id, turn) {
                            self.hold_pending_turns(id);
                            prompt.delivery = PromptDelivery::Unsent;
                            // A workflow's step waits for Retry instead.
                            if let Some(t) = self.threads.iter_mut().find(|t| t.id == id && !prompt.workflow) {
                                t.held.insert(0, prompt);
                            }
                        }
                    }
                }
                self.refresh_thread_status(id);
                changed = true;
            }
        }
        changed
    }

    fn send_saved_turn(&mut self, thread_id: usize, turn: PendingTurn) -> Result<(), Prompt> {
        let PendingTurn { mut prompt, provider, bin, mut cfg, .. } = turn;
        let Some(t) = self.threads.iter().find(|t| t.id == thread_id) else { return Err(prompt) };
        let tool_start = t.items.len();
        if cfg.turn.permission != self.asks_in(t) {
            cfg.turn.permission = Permission::Supervised;
        }
        cfg.turn.plan |= self.mode == InteractionMode::Plan && !self.works_for_workflow(thread_id, &prompt);
        cfg.resume = t.session_id.clone();
        cfg.copy = t.is_theirs();
        // The first message after a switch carries the conversation so far (handoff.rs).
        // After a reply that broke off, it carries that. A command has to come first, so it goes alone.
        let handoff = match t.handoff_from.as_deref() {
            Some(from) => {
                let mut seed = crate::handoff::seed(t, from, t.session_id.is_some());
                if let Some(tasks) = self.left_tasks(t) {
                    seed.push_str(&format!("\n\n{tasks}"));
                }
                Some(seed)
            }
            None if prompt.text.starts_with('/') => None,
            None => {
                let told: Vec<String> = crate::handoff::unfinished(t).into_iter().chain(self.left_tasks(t)).collect();
                (!told.is_empty()).then(|| told.join("\n\n"))
            }
        };
        if let Some(t) = self.threads.iter_mut().find(|t| t.id == thread_id) {
            t.provider = provider.id.to_owned();
            t.turn_access = Some((cfg.turn.permission, cfg.turn.plan));
        }
        if let Err(e) = self.ensure_conn(thread_id, provider, &bin, &cfg) {
            self.push_notice(
                thread_id,
                format!("Couldn't start {}: {e}. Your message hasn’t been sent.", provider.name),
                Some(NoticeAction::OpenProviders),
            );
            return Err(prompt);
        }
        if !self.agents.is_running(thread_id) {
            for (id, value) in self.agents.next_controls.remove(&thread_id).unwrap_or_default() {
                self.send_agent_control(thread_id, &id, &value);
            }
        }
        if let Some(t) = self.threads.iter_mut().find(|t| t.id == thread_id) {
            t.settle_unsent_notices(&prompt);
            t.queued.push(prompt.clone());
        }
        prompt.delivery = PromptDelivery::Unsent;
        if let Some(seed) = handoff {
            prompt.text = if prompt.text.is_empty() { seed } else { format!("{seed}\n\n{}", prompt.text) };
        }
        let session = self.agents.sessions.get_mut(&thread_id).expect("session");
        if !session.busy {
            session.turn_settings = Some((cfg.turn.model.clone(), cfg.turn.effort.clone()));
        }
        session.sent += 1;
        let cmd = Cmd::Prompt { seq: session.sent, prompt, cfg: cfg.turn };
        if session.conn.as_ref().is_some_and(|c| c.send(cmd)) {
            if !session.busy {
                session.tool_start = tool_start;
                // A new turn: the watchdog's clock starts now.
                session.last_activity = Instant::now();
                session.heard = false;
            }
            session.busy = true;
            session.stopping = false;
            session.stop_requested_at = None;
            session.last_used = Instant::now();
        } else {
            let unsent = self
                .threads
                .iter_mut()
                .find(|t| t.id == thread_id)
                .and_then(|t| t.queued.pop())
                .expect("queued delivery intent");
            self.start_failed(thread_id, "The agent disconnected before receiving the message.".into());
            return Err(unsent);
        }
        // The conversation is in the new agent's hands now; later messages are plain.
        if let Some(t) = self.threads.iter_mut().find(|t| t.id == thread_id) {
            t.handoff_from = None;
        }
        self.refresh_thread_status(thread_id);
        Ok(())
    }

    /// Whether the thread's agent is working on a turn, or the turn is still being set up.
    pub fn turn_running(&self, thread_id: usize) -> bool {
        self.agents.is_running(thread_id)
            || self.agents.pending_turns.contains_key(&thread_id)
            || self.threads.iter().any(|t| {
                t.id == thread_id && (t.preparing.is_some() || t.reconnect.as_ref().is_some_and(|w| w.waits()))
            })
    }

    /// Whether the chat on screen has a turn Stop would end.
    pub fn active_turn_running(&self) -> bool {
        self.current_thread().is_some_and(|t| self.turn_running(t.id))
    }

    /// Stops the active thread's running turn.
    pub fn stop_active_turn(&mut self) {
        if let Some(tid) = self.active_thread {
            self.stop_chat(tid);
        }
    }

    /// Stop, as a person presses it on a chat: the agents it started in chats of their own stop too.
    pub fn stop_chat(&mut self, thread_id: usize) {
        // The chat first, so its agent doesn't go on from the news that they stopped.
        self.stop_turn(thread_id);
        let started: Vec<usize> = self
            .threads
            .iter()
            .filter(|t| t.delegated_from == Some(thread_id) && self.turn_running(t.id))
            .map(|t| t.id)
            .collect();
        for id in started {
            self.stop_turn(id);
        }
    }

    /// Asks the thread's agent to stop its turn. Pressed again before the agent stops, or
    /// when the agent can't be reached, Molly ends the agent's process instead.
    pub fn stop_turn(&mut self, thread_id: usize) {
        // The turn is over already; only the wait to go on with it ends.
        if self.stop_reconnecting(thread_id) && !self.agents.is_running(thread_id) {
            if let Some(t) = self.threads.iter_mut().find(|t| t.id == thread_id) {
                t.queue_access = None;
            }
            return self.refresh_thread_status(thread_id);
        }
        let waiting = self.agents.pending_turns.remove(&thread_id).is_some();
        if let Some(t) = self.threads.iter_mut().find(|t| t.id == thread_id) {
            t.interrupt_workflow();
            t.queue_access = None;
            t.queue_later = None;
            if waiting && !self.agents.is_running(thread_id) && t.preparing.is_none() && t.held.is_empty() {
                t.notice("Stopped", false);
            }
        }
        let Some(session) = self.agents.sessions.get_mut(&thread_id).filter(|s| s.busy) else {
            self.cancel_preparing(thread_id);
            self.refresh_thread_status(thread_id);
            return;
        };
        if session.stopping && session.remote.is_some() {
            return;
        }
        if session.stopping {
            self.force_stop(thread_id, Halt::Stopped);
            return;
        }
        session.stopping = true;
        session.stop_requested_at = Some(Instant::now());
        if !self.agents.send(thread_id, Cmd::Cancel) {
            self.force_stop(thread_id, Halt::Stopped);
        } else if let Some(t) = self.threads.iter_mut().find(|t| t.id == thread_id) {
            t.stopping = true;
        }
    }

    /// Ends the chat's turn, however far it is, without waiting for its agent: nothing that is
    /// written there next meets a turn that is still stopping.
    pub(crate) fn end_turn(&mut self, thread_id: usize) {
        if self.agents.is_running(thread_id) {
            self.force_stop(thread_id, Halt::PutAway);
        } else if self.turn_running(thread_id) {
            self.stop_turn(thread_id);
        }
    }

    /// Stops a turn still being set up (a checkpoint, a worktree, files being restored): what
    /// waited is dropped, and whatever finishes late sends nothing.
    fn cancel_preparing(&mut self, thread_id: usize) {
        self.cancel_worktree(thread_id);
        self.stop_saving(thread_id);
        let Some(t) = self.threads.iter_mut().find(|t| t.id == thread_id) else {
            return;
        };
        if t.preparing.is_none() && t.held.is_empty() {
            return;
        }
        t.preparing = None;
        t.held.clear();
        t.clear_checkpoint_failure();
        t.prep_gen += 1;
        t.notice("Stopped", false);
        self.checkpoints.waiting.retain(|id| *id != thread_id);
        self.cancel_delegate(thread_id, "The subagent was stopped.");
        self.refresh_thread_status(thread_id);
    }

    /// Ends the thread's agent process and its turn. The next message starts the agent again
    /// on the saved conversation (`--resume`, `thread/resume`, `session/load`).
    fn force_stop(&mut self, thread_id: usize, why: Halt) {
        self.agents.pending_turns.remove(&thread_id);
        if let Some(t) = self.threads.iter_mut().find(|t| t.id == thread_id) {
            t.interrupt_workflow();
            t.queue_access = None;
        }
        // Whatever the old process still sends is stale from here on.
        let generation = self.agents.fresh_generation();
        let Some(session) = self.agents.sessions.get_mut(&thread_id) else {
            return;
        };
        let ending = session.conn.take().map(|c| if why == Halt::PutAway { c.end(false) } else { c.kill() });
        session.generation = generation;
        session.rest();
        let name = provider_name(&session.provider);
        if let Some(ending) = ending {
            self.agents.is_ending(thread_id, ending);
        }
        let active = self.chat_on_screen(thread_id);
        if let Some(t) = self.threads.iter_mut().find(|t| t.id == thread_id) {
            forms::release(t, &mut self.form_drafts, false);
            t.settle_turn();
            // Stopping drops what was queued behind the turn, as the agent's queue goes.
            t.queued.clear();
            t.controls.clear();
            t.agent_status = None;
            match why {
                Halt::Silent => t.push(Item::Notice {
                    text: format!("{name} stopped responding."),
                    error: true,
                    action: Some(NoticeAction::SendAgain),
                }),
                // The agent may already have reported the stop without going idle.
                _ if matches!(t.items.last(), Some(Item::Notice { text, .. }) if text == "Stopped") => {}
                _ => t.notice("Stopped", false),
            }
            if !active {
                t.unread = true;
            }
        }
        self.refresh_thread_status(thread_id);
        if why == Halt::Silent {
            self.notify_chat(thread_id, "stopped with an error");
        }
        if active && self.rail.is_open() {
            self.refresh_rail_diff();
        }
        let told = match why {
            Halt::Stopped | Halt::PutAway => crate::delegation::STOPPED,
            Halt::Silent => "The subagent stopped responding.",
        };
        self.cancel_delegate(thread_id, told);
    }

    /// The agent's process couldn't finish starting: Molly ends it and says why, and Send
    /// message again (or any next message) starts a fresh one on the saved conversation.
    fn start_failed(&mut self, thread_id: usize, why: String) {
        let (mut step, mut queue) = (false, None);
        if let Some(t) = self.threads.iter_mut().find(|t| t.id == thread_id) {
            step = t.workflow.as_ref().is_some_and(|w| w.phase == crate::workflow::Phase::Running);
            t.interrupt_workflow();
            queue = t.queue_access.take();
        }
        let asked_for = self.delegated.contains_key(&thread_id);
        self.cancel_delegate(thread_id, &why);
        // Whatever the old process still sends is stale from here on.
        let generation = self.agents.fresh_generation();
        let Some(session) = self.agents.sessions.get_mut(&thread_id) else {
            return;
        };
        let ending = session.conn.take().map(|c| c.terminate());
        session.generation = generation;
        let was_busy = session.busy;
        session.rest();
        let name = provider_name(&session.provider);
        if let Some(ending) = ending {
            self.agents.is_ending(thread_id, ending);
        }
        let mut signed_out = false;
        let active = self.chat_on_screen(thread_id);
        let mut waits = false;
        if let Some(t) = self.threads.iter_mut().find(|t| t.id == thread_id) {
            t.settle_turn();
            t.controls.clear();
            let sign_in = own_login::offer(t, &why);
            signed_out = sign_in.is_some();
            let why = why.trim().trim_end_matches('.');
            let text = if why.is_empty() {
                format!("Couldn't start {name}.")
            } else {
                format!("Couldn't start {name}: {why}.")
            };
            waits = was_busy && !asked_for && t.connection_lost(&text, step, crate::clock::now());
            if waits {
                t.queue_access = queue;
            } else {
                t.reconnect = None;
            }
            t.push(sign_in.unwrap_or(Item::Notice {
                text,
                error: true,
                action: was_busy.then_some(NoticeAction::SendAgain),
            }));
            if !active && !waits {
                t.unread = true;
            }
        }
        self.refresh_thread_status(thread_id);
        if was_busy && !waits {
            self.notify_chat(thread_id, if signed_out { "needs you to sign in" } else { "stopped with an error" });
        }
    }

    /// Ends agent processes that have sat idle past `Hub::idle_after` (called from `poll`):
    /// nothing running, nothing waiting on the user, no sign-in under way. The chat keeps its
    /// session id, so its next message starts the agent again on the saved conversation.
    /// Returns whether any ended, and how soon the next one falls due.
    pub fn reap_idle_agents(&mut self, now: Instant) -> (bool, Option<Duration>) {
        let idle_after = self.agents.idle_after;
        let mut due = Vec::new();
        let mut next: Option<Duration> = None;
        for (&tid, s) in &self.agents.sessions {
            if s.conn.is_none() || s.busy || s.background {
                continue;
            }
            let thread = self.threads.iter().find(|t| t.id == tid);
            if thread.is_some_and(|t| t.has_pending_approval() || t.preparing.is_some() || !t.held.is_empty()) {
                continue;
            }
            let deadline =
                s.signing_in.map_or(s.last_used + idle_after, |at| (at + SIGN_IN_WAIT).max(s.last_used + idle_after));
            let left = deadline.saturating_duration_since(now);
            if left.is_zero() {
                due.push(tid);
            } else {
                next = Some(next.map_or(left, |n| n.min(left)));
            }
        }
        let reaped = !due.is_empty();
        for tid in due {
            let generation = self.agents.fresh_generation();
            if let Some(s) = self.agents.sessions.get_mut(&tid) {
                let ending = s.conn.take().map(|c| c.terminate());
                // Its exit is expected: the process's last events are stale.
                s.generation = generation;
                s.signing_in = None;
                s.rest();
                if let Some(ending) = ending {
                    self.agents.is_ending(tid, ending);
                }
            }
            if let Some(t) = self.threads.iter_mut().find(|t| t.id == tid) {
                t.controls.clear();
                t.agent_status = None;
                t.signing_in = None;
            }
        }
        (reaped, next)
    }

    /// Ends turns whose agent ignored Stop or went quiet (called from `poll`). Time spent
    /// waiting on the user (an approval or a form) doesn't count. Idle agents are ended too
    /// (`reap_idle_agents`). Returns whether anything ended, and how soon to look again while
    /// any agent runs.
    pub fn watch_agents(&mut self, now: Instant) -> (bool, Option<Duration>) {
        let limits = self.agents.watchdog;
        // Windows counts time asleep, when no agent could say a thing. They get their time again.
        if self.agents.watch_due.take().is_some_and(|due| now.saturating_duration_since(due) > OVERSLEPT) {
            for s in self.agents.sessions.values_mut() {
                s.last_activity = now;
            }
        }
        let mut busy: Vec<usize> =
            self.agents.sessions.iter().filter(|(_, s)| s.busy && s.remote.is_none()).map(|(id, _)| *id).collect();
        busy.sort_unstable();
        let mut due = Vec::new();
        let mut next: Option<Duration> = None;
        let mut soonest = |d: Duration| next = Some(next.map_or(d, |n: Duration| n.min(d)));
        for tid in busy {
            let t = self.threads.iter().find(|t| t.id == tid);
            // One that waits for the answer of a chat it started is quiet for as long as that takes.
            let waiting = t.is_some_and(Thread::has_pending_approval)
                || self.delegated.values().flatten().any(|call| call.thread == tid);
            let tool_running =
                t.is_some_and(|t| t.items.iter().any(|i| matches!(i, Item::Tool { state: ToolState::Running, .. })));
            let Some(s) = self.agents.sessions.get_mut(&tid) else {
                continue;
            };
            if let Some(at) = s.stop_requested_at.filter(|_| s.stopping) {
                let left = (at + limits.stop_grace).saturating_duration_since(now);
                if left.is_zero() {
                    due.push((tid, Halt::Stopped));
                    continue;
                }
                soonest(left);
            }
            if waiting {
                // The clock restarts once the answer comes.
                s.last_activity = now;
                soonest(limits.first_event.min(limits.silent));
                continue;
            }
            let limit = if !s.heard {
                limits.first_event
            } else if tool_running {
                limits.tool
            } else {
                limits.silent
            };
            let left = (s.last_activity + limit).saturating_duration_since(now);
            if left.is_zero() {
                due.push((tid, Halt::Silent));
            } else {
                soonest(left);
            }
        }
        let ended = !due.is_empty();
        for (tid, why) in due {
            self.force_stop(tid, why);
        }
        let (reaped, idle_next) = self.reap_idle_agents(now);
        let next = match (next, idle_next) {
            (Some(a), Some(b)) => Some(a.min(b)),
            (a, b) => a.or(b),
        };
        self.agents.watch_due = next.map(|next| now + next);
        (ended || reaped, next)
    }

    /// Answers an approval with one of the options the agent offered.
    pub fn answer_approval(&mut self, thread_id: usize, request_id: &str, option_id: &str) {
        // Browser consent is answered by Molly itself: the agent's tool call waits on it.
        if let Some(tid) = request_id.strip_prefix("browser-").and_then(|s| s.parse::<usize>().ok()) {
            self.answer_browser_consent(tid, option_id);
            return;
        }
        if request_id.starts_with("send-") {
            self.answer_send(thread_id, request_id, option_id);
            return;
        }
        // A card answers once: a second press before the next frame must not send again.
        let pending = self.threads.iter().find(|t| t.id == thread_id).is_some_and(|t| {
            t.items.iter().any(|i| {
                matches!(i, Item::Approval { request_id: rid, state: ApprovalState::Pending, .. } if rid == request_id)
            })
        });
        if !pending {
            return;
        }
        self.agents.touch(thread_id);
        let delivered = self
            .agents
            .send(thread_id, Cmd::Answer { request_id: request_id.to_owned(), option_id: option_id.to_owned() });
        let mut approved_plan = false;
        if let Some(t) = self.threads.iter_mut().find(|t| t.id == thread_id) {
            for item in t.items.iter_mut().rev() {
                if let Item::Approval { request_id: rid, state, options, choice, tool, .. } = item {
                    if rid != request_id {
                        continue;
                    }
                    let picked = options.iter().find(|o| o.id == option_id);
                    let allows = picked.is_some_and(|o| o.kind.allows());
                    *state = match (delivered, allows) {
                        (false, _) => ApprovalState::Expired,
                        (true, _) if t.remote.is_some() => ApprovalState::Sending,
                        (true, true) => ApprovalState::Allowed,
                        (true, false) => ApprovalState::Denied,
                    };
                    *choice = picked.map(|o| o.label.clone()).filter(|l| !l.is_empty());
                    approved_plan = t.remote.is_none() && delivered && allows && tool == "ExitPlanMode";
                    break;
                }
            }
            t.touch();
        }
        if approved_plan {
            self.mode = InteractionMode::Chat;
        }
        self.refresh_thread_status(thread_id);
    }

    /// Changes a session setting the agent exposes (mode, model, effort, other options).
    pub fn set_agent_control(&mut self, thread_id: usize, id: &str, value: &str) {
        let turn_setting = self
            .threads
            .iter()
            .find(|t| t.id == thread_id)
            .and_then(|t| t.controls.iter().find(|c| c.id == id))
            .is_some_and(|c| matches!(c.kind, crate::thread::ControlKind::Model | crate::thread::ControlKind::Effort));
        if turn_setting {
            if self.turn_running(thread_id) {
                let pending = self.agents.next_controls.entry(thread_id).or_default();
                pending.retain(|(key, _)| key != id);
                pending.push((id.to_owned(), value.to_owned()));
                return;
            }
            if let Some(pending) = self.agents.next_controls.get_mut(&thread_id) {
                pending.retain(|(key, _)| key != id);
            }
        }
        self.send_agent_control(thread_id, id, value);
    }

    pub(crate) fn next_control(&self, thread_id: usize, id: &str) -> Option<&str> {
        self.agents.next_controls.get(&thread_id)?.iter().find(|(key, _)| key == id).map(|(_, value)| value.as_str())
    }

    fn send_agent_control(&mut self, thread_id: usize, id: &str, value: &str) {
        let live = self.agents.sessions.get(&thread_id).is_some_and(|s| s.conn.is_some());
        if let Some(c) = self
            .threads
            .iter_mut()
            .find(|t| t.id == thread_id)
            .and_then(|t| t.controls.iter_mut().find(|c| c.id == id))
            .filter(|c| !live || c.kind != crate::thread::ControlKind::Model)
        {
            c.current = value.to_owned();
        }
        self.agents.touch(thread_id);
        self.agents.send(thread_id, Cmd::SetControl { id: id.to_owned(), value: value.to_owned() });
    }

    /// Starts one of the agent's own sign-in methods offered on a thread.
    pub fn sign_in(&mut self, thread_id: usize, method_id: &str) {
        if !self.sign_in_is_trusted(thread_id, method_id) {
            return;
        }
        let Some(t) = self.threads.iter().find(|t| t.id == thread_id) else {
            return;
        };
        let method = t.items.iter().rev().find_map(|i| match i {
            Item::SignIn { methods, .. } => methods.iter().find(|m| m.id == method_id).cloned(),
            _ => None,
        });
        let (Some(method), Some(provider)) = (method, spec(&t.provider)) else {
            return;
        };
        let Some(bin) = self.provider_bin(provider.id) else {
            self.push_notice(
                thread_id,
                format!("{} isn't available. Install it or turn it on in Settings › Agents.", provider.name),
                Some(NoticeAction::OpenProviders),
            );
            return;
        };
        if let Some(login) = method.terminal.clone() {
            // `terminal-auth` metadata names its own program; a `terminal` method appends its
            // args to the agent's configured invocation.
            let (program, args) = match login.command {
                Some(command) => (command, login.args),
                None => {
                    let mut args: Vec<String> = provider.args_for(&bin).iter().map(|a| (*a).to_owned()).collect();
                    args.extend(login.args);
                    (bin.to_string_lossy().into_owned(), args)
                }
            };
            static LOGINS: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);
            let n = LOGINS.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
            let status = std::env::temp_dir().join(format!("molly-sign-in-{}-{n}.status", std::process::id()));
            let cfg = self.spawn_config(t);
            // The agent's own login signs in the account this chat runs as.
            let own = method.id == own_login::METHOD;
            let env = if own { self.account_vars(provider.id, self.thread_account(t)) } else { login.env };
            #[cfg(target_os = "macos")]
            if let Err(e) = open_terminal_login(&program, &args, &env, &status) {
                self.push_notice(thread_id, format!("Couldn't open Terminal to sign in: {e}"), None);
                return;
            }
            // Elsewhere the sign-in runs in Molly's own terminal tab, beside the chat.
            #[cfg(not(target_os = "macos"))]
            {
                let command = terminal_login_command(&program, &args, &env, &status, cfg!(windows));
                if self.open_terminal_tab(Some(command)).is_none() {
                    self.push_notice(
                        thread_id,
                        "Couldn't open a terminal to sign in. Open a project folder first.".into(),
                        None,
                    );
                    return;
                }
                if !self.rail.is_open() {
                    self.rail.toggle();
                }
                self.rail_tab = crate::state::RailTab::Terminal;
                self.pending_focus = Some("terminal-screen");
            }
            if own {
                self.await_own_login(thread_id, status);
            } else {
                if let Err(e) = self.ensure_conn(thread_id, provider, &bin, &cfg) {
                    self.push_notice(thread_id, format!("Couldn't start {}: {e}", provider.name), None);
                    return;
                }
                let confirm = method.terminal.as_ref().is_some_and(|l| l.command.is_some());
                self.agents.send(thread_id, Cmd::AwaitLogin { method_id: method.id.clone(), status, confirm });
            }
        } else {
            let cfg = self.spawn_config(t);
            if let Err(e) = self.ensure_conn(thread_id, provider, &bin, &cfg) {
                self.push_notice(thread_id, format!("Couldn't start {}: {e}", provider.name), None);
                return;
            }
            self.agents.send(thread_id, Cmd::Authenticate { method_id: method.id.clone() });
        }
        self.agents.signing_in(thread_id);
        // The card shows the wait (and Cancel) until the agent answers.
        if let Some(t) = self.threads.iter_mut().find(|t| t.id == thread_id) {
            t.signing_in = Some(method.name);
        }
    }

    /// Gives up on the sign-in under way, so the card offers the agent's sign-ins again.
    pub fn cancel_sign_in(&mut self, thread_id: usize) {
        self.agents.send(thread_id, Cmd::CancelSignIn);
        if let Some(s) = self.agents.sessions.get_mut(&thread_id) {
            s.signing_in = None;
        }
        if let Some(t) = self.threads.iter_mut().find(|t| t.id == thread_id) {
            t.signing_in = None;
        }
    }

    pub(crate) fn refresh_thread_status(&mut self, thread_id: usize) {
        let running = self.turn_running(thread_id);
        let asks = self.waits_for_trust(thread_id);
        let now = crate::clock::now();
        if let Some(t) = self.threads.iter_mut().find(|t| t.id == thread_id) {
            t.status = if t.has_pending_approval() || asks {
                ThreadStatus::Waiting
            } else if running {
                ThreadStatus::Working
            } else {
                ThreadStatus::Idle
            };
            // The sidebar shows elapsed time only while this turn runs.
            if running {
                t.turn_since.get_or_insert(now);
            } else {
                t.turn_since = None;
            }
        }
        self.restore_plan_mode(thread_id);
    }

    /// Fold one batch without letting a streaming agent monopolize the UI thread.
    pub fn drain_agent_events(&mut self) -> bool {
        let mut msgs: Vec<AgentMsg> = Vec::new();
        let mut received = 0;
        for msg in self.agents.rx.try_iter().take(FRAME_EVENTS) {
            received += 1;
            if let Some(prev) =
                msgs.last_mut().filter(|p| p.thread_id == msg.thread_id && p.generation == msg.generation)
            {
                match (&mut prev.event, &msg.event) {
                    (AgentEvent::TextDelta(a), AgentEvent::TextDelta(b))
                    | (AgentEvent::ThoughtDelta(a), AgentEvent::ThoughtDelta(b)) => {
                        a.push_str(b);
                        continue;
                    }
                    _ => {}
                }
            }
            msgs.push(msg);
        }
        if received == FRAME_EVENTS
            && let Some(wake) = &self.agents.waker
        {
            wake();
        }
        if msgs.is_empty() {
            return self.poll_turn_intents() | self.mark_active_read();
        }
        let active_was_running = self.active_thread.is_some_and(|id| self.agents.is_running(id));
        let mut changed = false;
        let mut touched = Vec::new();
        let mut files_changed = false;
        for msg in msgs {
            let tid = msg.thread_id;
            let edits = matches!(&msg.event, AgentEvent::Tool(p) if !p.diffs.is_empty());
            // A tool's diff can come with its request, before the file changes (or is approved):
            // look again once the agent's tools have been quiet a moment.
            let finished_tool = matches!(&msg.event, AgentEvent::Tool(p) if matches!(p.state, Some(ToolState::Done | ToolState::Failed)));
            if self.apply_agent_event(msg) {
                changed = true;
                files_changed |= edits && self.active_thread == Some(tid);
                self.auto_refresh.shell_output |= finished_tool && self.active_thread == Some(tid);
                if !touched.contains(&tid) {
                    touched.push(tid);
                }
            }
        }
        for &tid in &touched {
            self.refresh_thread_status(tid);
        }
        // Keep the open Changes rail current: after the active chat edits files or finishes.
        let finished = active_was_running && self.active_thread.is_some_and(|id| !self.agents.is_running(id));
        if self.rail.is_open() && (files_changed || finished) {
            self.refresh_rail_diff();
        } else if finished {
            self.git.asked = None;
        }
        changed | self.poll_turn_intents() | self.mark_active_read()
    }

    /// The chat on screen has no unread replies.
    fn mark_active_read(&mut self) -> bool {
        if self.route != crate::state::Route::Chat || self.onboarding.is_open() {
            return false;
        }
        let Some(t) = self.active_thread.and_then(|id| self.threads.iter_mut().find(|t| t.id == id)) else {
            return false;
        };
        std::mem::replace(&mut t.unread, false)
    }

    pub(crate) fn apply_agent_event(&mut self, msg: AgentMsg) -> bool {
        let active = self.chat_on_screen(msg.thread_id);
        let access = self.access(msg.thread_id);
        let Some(session) = self.agents.sessions.get_mut(&msg.thread_id) else {
            return false;
        };
        if session.generation != msg.generation {
            return false;
        }
        // A delayed idle must not clear a later request's status or drafts.
        if matches!(msg.event, AgentEvent::Idle { through } if !session.busy || through != session.sent) {
            return false;
        }
        session.last_activity = Instant::now();
        session.last_used = session.last_activity;
        // Start-up details don't show the turn is under way; anything else does.
        if !matches!(
            msg.event,
            AgentEvent::Models { .. }
                | AgentEvent::Commands(_)
                | AgentEvent::Controls(_)
                | AgentEvent::ModelSelected(_)
                | AgentEvent::Context(_)
        ) {
            session.heard = true;
        }
        let current_profile = session.account_id.as_ref() == self.settings.active_account.get(&session.provider);
        if let AgentEvent::Models { models } = msg.event {
            if !current_profile {
                return false;
            }
            let Some(provider) = spec(&session.provider) else { return false };
            self.set_agent_models(provider.id, models);
            return true;
        }
        let Some(t) = self.threads.iter_mut().find(|t| t.id == msg.thread_id) else {
            return false;
        };
        // What to tell the user about this chat if it's off screen (finished, needs them).
        let mut chat_toast: Option<&'static str> = None;
        let mut restart = None;
        let mut force = false;
        let mut stuck = false;
        let mut start_failed = None;
        // The agent's sign-in state changed; applied after the thread borrow ends.
        let mut auth_news: Option<(&'static str, bool)> = None;
        // A subagent's turn ended; its answer goes back to the call that started it.
        let mut delegated_done = false;
        let mut advance_queue = false;
        let mut advance_workflow = false;
        let mut joining = false;
        let mut delegate_error = None;
        // Models an ACP session reported; also kept for the provider, so new chats list them.
        let mut models_news: Option<(&'static str, Vec<models::ModelOption>)> = None;
        let mut commands_news = None;
        // The agent ended by itself, and the commands Molly ran for it may not have yet.
        let mut ending = None;
        // A retry line lasts until the agent gets going again or the turn ends.
        if matches!(
            msg.event,
            AgentEvent::TextDelta(_)
                | AgentEvent::Text(_)
                | AgentEvent::ThoughtDelta(_)
                | AgentEvent::Thought(_)
                | AgentEvent::Tool(_)
                | AgentEvent::Approval { .. }
                | AgentEvent::Form { .. }
                | AgentEvent::TurnDone { .. }
                | AgentEvent::Idle { .. }
                | AgentEvent::Exited { .. }
                | AgentEvent::StartFailed { .. }
        ) {
            t.agent_status = None;
        }
        if matches!(
            msg.event,
            AgentEvent::TurnDone { .. }
                | AgentEvent::Exited { .. }
                | AgentEvent::StartFailed { .. }
                | AgentEvent::Idle { .. }
        ) {
            forms::release(t, &mut self.form_drafts, false);
        }
        if t.remote.is_some() && msg.event.ends_remote_run() {
            t.remote = None;
            t.agent_status = None;
        }
        if matches!(
            msg.event,
            AgentEvent::Begun
                | AgentEvent::TextDelta(_)
                | AgentEvent::Text(_)
                | AgentEvent::ThoughtDelta(_)
                | AgentEvent::Thought(_)
                | AgentEvent::Tool(_)
                | AgentEvent::Approval { .. }
                | AgentEvent::Form { .. }
        ) {
            t.connection_back();
        }
        // Another chat waits for this one's answer, and is told of its trouble instead.
        let asked_for = self.delegated.contains_key(&t.id);
        match msg.event {
            AgentEvent::Offline(why) => {
                if t.remote.is_none() || session.remote.is_none() {
                    return false;
                }
                session.rest();
                session.generation = 0;
                t.queue_access = None;
                t.agent_status = None;
                forms::release(t, &mut self.form_drafts, true);
                t.settle_turn();
                t.items.retain(|i| !matches!(i, Item::Notice { action: Some(NoticeAction::Reconnect), .. }));
                t.push(Item::Notice { text: why, error: true, action: Some(NoticeAction::Reconnect) });
                t.unread = !active;
            }
            AgentEvent::Following => {
                if let Some(run) = &t.remote {
                    t.items.truncate(run.boundary);
                    t.streaming.clear();
                    t.thinking.clear();
                    t.agent_status = None;
                    t.touch();
                }
            }
            AgentEvent::Session(id) => {
                // An agent or account Molly has since switched away from can't rename the chat's
                // session.
                if session.provider == t.provider
                    && session.account_id.as_deref().unwrap_or("") == t.account.as_deref().unwrap_or("")
                {
                    t.session_id = Some(id);
                }
            }
            AgentEvent::ResumeLost { prompts } => {
                t.session_id = None;
                let name = provider_name(&session.provider);
                // What Molly has of the conversation goes over instead.
                t.handoff_from = Some(crate::accounts::session_key(&session.provider, t.account.as_deref()));
                let lost = if t.brought_from.is_some() { "the original any more" } else { "its earlier conversation" };
                t.notice(format!("{name} can’t open {lost}, so it carries on from the messages here."), false);
                // As they were written: sent, one may have had a part of the conversation put before it.
                let mut written = std::mem::take(&mut t.queued);
                for prompt in &mut written {
                    prompt.delivery = PromptDelivery::Unsent;
                }
                restart = Some(if written.len() == prompts.len() { written } else { prompts });
            }
            AgentEvent::TextDelta(text) => {
                // Reasoning ends where the reply starts.
                if !t.thinking.is_empty() && t.streaming.is_empty() && t.flush_streams() {
                    t.touch();
                }
                t.streaming.push_str(&text);
            }
            AgentEvent::Text(text) if text.is_empty() => {
                t.flush_streams();
            }
            AgentEvent::Text(text) => {
                if !t.thinking.trim().is_empty() {
                    let thought = std::mem::take(&mut t.thinking);
                    t.items.push(Item::Thought { text: thought.trim().to_owned() });
                }
                t.thinking.clear();
                t.streaming.clear();
                t.push(Item::Assistant { text });
            }
            AgentEvent::ThoughtDelta(text) => t.thinking.push_str(&text),
            AgentEvent::Thought(text) => {
                let text = if text.trim().is_empty() { std::mem::take(&mut t.thinking) } else { text };
                t.thinking.clear();
                if !text.trim().is_empty() {
                    t.push(Item::Thought { text: text.trim().to_owned() });
                }
            }
            AgentEvent::Tool(patch) => apply_tool(t, session.tool_start, patch),
            AgentEvent::Plan(entries) => apply_plan(t, entries),
            AgentEvent::Approval { request_id, tool, summary, detail, diffs, options } => {
                t.flush_streams();
                chat_toast = Some(if tool == "AskUserQuestion" { "has a question" } else { "needs your approval" });
                t.push(Item::Approval {
                    request_id,
                    tool,
                    summary,
                    detail: clip(detail),
                    state: ApprovalState::Pending,
                    options,
                    diffs,
                    choice: None,
                });
                if !active {
                    t.unread = true;
                }
            }
            AgentEvent::Commands(list) => {
                if current_profile
                    && session.remote.is_none()
                    && let (Some(spec), Some(project)) =
                        (spec(&t.provider), self.projects.iter().find(|p| Some(p.id) == t.project))
                {
                    commands_news = Some((spec.id, project.path.clone(), list.clone()));
                }
                t.commands = list;
            }
            AgentEvent::Controls(list) => {
                models_news =
                    crate::agent::spec(&t.provider).and_then(|s| controls_models(s.id, &list).map(|m| (s.id, m)));
                t.controls = list;
            }
            AgentEvent::ModelSelected(id) => t.model = Some(id),
            AgentEvent::Models { .. } => {}
            AgentEvent::Compacted => {
                t.flush_streams();
                t.agent_status = None;
                // The old token count describes the uncompressed context. Wait for a fresh usage update.
                t.usage = None;
                t.context = Default::default();
                t.notice(
                    format!("{} compacted the conversation to free up context.", provider_name(&t.provider)),
                    false,
                );
            }
            AgentEvent::Usage(mut u) => {
                // The chat is compacted at its limit, so that is what "full" means for it.
                if let Some(limit) = session.context_limit {
                    u.size = if u.size == 0 { limit } else { u.size.min(limit) };
                }
                if let Some(warning) = context_warning(t.usage.as_ref(), &u, &t.provider) {
                    t.notice(warning, false);
                }
                t.context.moved(u.used);
                t.usage = Some(u);
            }
            AgentEvent::Context(breakdown) => {
                // After compacting there may be no count to go with it until now.
                let used = t.usage.get_or_insert(Usage { used: breakdown.used, size: breakdown.size, cost: None }).used;
                t.context.landed(breakdown, used);
            }
            AgentEvent::Title(title) => {
                if title != t.title {
                    t.title = title;
                    t.touch();
                }
            }
            AgentEvent::SignIn(methods) => {
                let provider = t.provider.clone();
                auth_news = crate::agent::spec(&provider).map(|s| (s.id, false));
                if methods.is_empty() {
                    t.notice(
                        format!(
                            "{} needs you to sign in. Run it in Terminal to sign in, then send your message again.",
                            provider_name(&provider)
                        ),
                        true,
                    );
                } else if let Some(Item::SignIn { methods: shown, .. }) = t
                    .items
                    .iter_mut()
                    .rev()
                    .find(|i| !matches!(i, Item::Notice { .. }))
                    .filter(|i| matches!(i, Item::SignIn { done: false, .. }))
                {
                    // Still waiting on the same sign-in: refresh the card instead of stacking.
                    *shown = methods;
                } else {
                    t.push(Item::SignIn { provider, methods, done: false });
                }
            }
            AgentEvent::SignInEnded { error } => {
                session.signing_in = None;
                t.signing_in = None;
                if let Some(text) = error {
                    t.notice(text, true);
                }
            }
            AgentEvent::SignInStuck => {
                session.signing_in = None;
                t.signing_in = None;
                stuck = true;
            }
            AgentEvent::SignedIn => {
                session.signing_in = None;
                t.signing_in = None;
                auth_news = crate::agent::spec(&t.provider).map(|s| (s.id, true));
                for item in t.items.iter_mut().rev() {
                    if let Item::SignIn { done, .. } = item {
                        *done = true;
                        break;
                    }
                }
            }
            AgentEvent::Begun => {}
            AgentEvent::Status(line) => {
                crate::trouble::status(t, provider_name(&session.provider), line);
            }
            AgentEvent::Background(running) => session.background = running,
            AgentEvent::StartFailed { why } => {
                if t.host.is_some() && why == crate::host::SESSION_LOST && t.session_id.take().is_some() {
                    t.handoff_from = Some(crate::accounts::session_key(&t.provider, t.account.as_deref()));
                }
                start_failed = Some(why);
            }
            AgentEvent::Working => {
                if !session.busy {
                    session.heard = false;
                }
                session.busy = true;
            }
            AgentEvent::StopFailed { why } => {
                // The agent can't stop the turn itself: Molly ends its process. Once the turn
                // is over anyway (the stop raced its end), there's nothing to report.
                force = session.busy && session.stopping;
                if session.busy && !force {
                    t.notice(format!("{} couldn't stop: {why}", provider_name(&session.provider)), true);
                }
            }
            AgentEvent::ApprovalAnswered { request_id, option_id } => {
                for item in t.items.iter_mut().rev() {
                    if let Item::Approval { request_id: rid, options, choice, state, tool, .. } = item {
                        if *rid != request_id {
                            continue;
                        }
                        if matches!(state, ApprovalState::Pending | ApprovalState::Sending) {
                            let confirming = *state == ApprovalState::Sending;
                            let picked = options.iter().find(|o| o.id == option_id);
                            *choice = picked.map(|o| o.label.clone()).filter(|l| !l.is_empty());
                            *state = match picked {
                                Some(o) if o.kind.allows() => ApprovalState::Allowed,
                                Some(_) => ApprovalState::Denied,
                                None => ApprovalState::Expired,
                            };
                            if confirming && active && *state == ApprovalState::Allowed && tool == "ExitPlanMode" {
                                self.mode = InteractionMode::Chat;
                            }
                            t.touch();
                        }
                        break;
                    }
                }
            }
            AgentEvent::FormAnswered { request_id, accepted } => {
                self.form_drafts.remove(&forms::draft_key(t.id, &request_id));
                if let Some(run) = &mut t.remote {
                    run.forms.remove(&request_id);
                }
                for item in t.items.iter_mut().rev() {
                    if let Item::Form { request_id: rid, state, .. } = item {
                        if *rid != request_id {
                            continue;
                        }
                        if matches!(state, FormState::Pending | FormState::Sending) {
                            *state = if accepted { FormState::Sent } else { FormState::Declined };
                            t.touch();
                        }
                        break;
                    }
                }
            }
            AgentEvent::ApprovalGone { request_id } => {
                self.form_drafts.remove(&forms::draft_key(t.id, &request_id));
                if let Some(run) = &mut t.remote {
                    run.forms.remove(&request_id);
                }
                for item in t.items.iter_mut().rev() {
                    match item {
                        Item::Approval { request_id: rid, state, .. }
                            if *rid == request_id
                                && matches!(state, ApprovalState::Pending | ApprovalState::Sending) =>
                        {
                            *state = ApprovalState::Expired;
                            t.touch();
                            break;
                        }
                        Item::Form { request_id: rid, state, .. }
                            if *rid == request_id && matches!(state, FormState::Pending | FormState::Sending) =>
                        {
                            *state = FormState::Expired;
                            t.touch();
                            break;
                        }
                        _ => {}
                    }
                }
            }
            AgentEvent::Form { request_id, source, message, fields, url } => {
                let key = forms::draft_key(t.id, &request_id);
                self.form_drafts.remove(&key);
                if let Some(draft) = t
                    .remote
                    .as_mut()
                    .and_then(|run| run.forms.remove(&request_id))
                    .and_then(|edits| edits.resume(&source, &fields))
                {
                    self.form_drafts.insert(key, draft);
                }
                t.flush_streams();
                let form = Item::Form {
                    request_id,
                    source,
                    message: clip(message),
                    fields,
                    url,
                    state: FormState::Pending,
                    answers: Vec::new(),
                };
                chat_toast = Some(match form.questions() {
                    Some([_]) => "has a question",
                    Some(_) => "has questions",
                    None if matches!(form, Item::Form { url: Some(_), .. }) => "needs you to open a page",
                    None => "needs your input",
                });
                t.push(form);
                if !active {
                    t.unread = true;
                }
            }
            AgentEvent::Notice { text, error } => {
                t.flush_streams();
                t.notice(text, error);
            }
            AgentEvent::Limit { resets_at } => {
                // A task another chat waits for has failed by the time its limit resets.
                let auto = self.settings.resume_after_limit && !self.delegated.contains_key(&t.id);
                crate::limits::on_limit(
                    t,
                    resets_at,
                    None,
                    auto,
                    crate::clock::now(),
                    self.settings.use_24h_time,
                    &crate::clock::Local,
                );
                t.interrupt_workflow();
                t.queue_access = None;
            }
            AgentEvent::TurnDone { error, stopped } => {
                if let Some(u) = &t.usage {
                    t.context.turn_ended(u.used);
                }
                // Not every agent reports a limit as one: the rest only say so in words.
                let limit = error.clone().filter(|e| !stopped && crate::limits::says_limit(e));
                if let Some(said) = &limit {
                    let auto = self.settings.resume_after_limit && !self.delegated.contains_key(&t.id);
                    t.settle_turn();
                    crate::limits::on_limit(
                        t,
                        None,
                        Some(said),
                        auto,
                        crate::clock::now(),
                        self.settings.use_24h_time,
                        &crate::clock::Local,
                    );
                }
                let (step, queue) =
                    (t.workflow.as_ref().is_some_and(|w| w.phase == crate::workflow::Phase::Running), t.queue_access);
                if stopped || error.is_some() {
                    t.interrupt_workflow();
                    t.queue_access = None;
                }
                t.settle_turn();
                let lost = error.as_ref().is_some_and(|e| {
                    !stopped && limit.is_none() && !asked_for && t.connection_lost(e, step, crate::clock::now())
                });
                if lost {
                    t.queue_access = queue;
                } else {
                    t.reconnect = None;
                }
                if stopped {
                    delegate_error = Some("The subagent was stopped.".to_owned());
                    t.notice("Stopped", false);
                } else if error.is_none() && crate::trail::ends_refused(&t.items) {
                    t.notice(NOT_ALLOWED, false);
                } else if let Some(e) = error {
                    delegate_error = Some(e.clone());
                    if limit.is_none() {
                        let sign_in = own_login::offer(t, &e);
                        if sign_in.is_some() {
                            auth_news = spec(&t.provider).map(|s| (s.id, false));
                        }
                        t.push(sign_in.unwrap_or(Item::Notice {
                            text: e,
                            error: true,
                            action: Some(NoticeAction::SendAgain),
                        }));
                    }
                }
            }
            AgentEvent::Idle { .. } => {
                session.rest();
                delegated_done = true;
                if let Some(Item::Notice { text, error: true, action }) = t.items.last()
                    && (action.is_some() || !crate::trouble::is_offline(text))
                {
                    delegate_error = Some(text.clone());
                }
                t.queued.clear();
                t.settle_turn();
                // Another try the limit refused leaves nothing new to read.
                let refused = t.resume_at.is_some() && t.limit_wait.tries > 0;
                if !active && !refused && !t.reconnect.as_ref().is_some_and(|w| w.waits()) {
                    t.unread = true;
                }
                let needs_sign_in = t.items.iter().rev().take(3).any(|i| matches!(i, Item::SignIn { done: false, .. }));
                // A dropped connection is waited out: the turn goes on, with nothing to tell yet.
                let waits = t.reconnect.as_ref().is_some_and(|w| w.waits());
                // One whose button is spent was dealt with, however little the agent said to it.
                let failed = !waits
                    && matches!(t.items.last(), Some(Item::Notice { text, error: true, action })
                    if action.is_some() || !crate::trouble::is_offline(text));
                if needs_sign_in || failed || t.archived || t.has_pending_approval() {
                    t.interrupt_workflow();
                    t.queue_access = None;
                }
                if t.queue_access != Some(access) {
                    t.queue_access = None;
                }
                advance_queue = !waits && t.queue_access.is_some() && !t.followups.is_empty();
                t.workflow_answered(crate::clock::now());
                // Queued messages go first; the step follows the last of them.
                advance_workflow = !waits && t.followups.is_empty() && t.workflow.as_ref().is_some_and(|w| w.waiting);
                joining = t.workflow.as_ref().is_some_and(|w| w.phase == crate::workflow::Phase::Joining);
                chat_toast =
                    (!waits && !advance_queue && !advance_workflow && !joining && !(refused && t.limit_wait.tries > 1))
                        .then_some(if needs_sign_in {
                            "needs you to sign in"
                        } else if failed {
                            "stopped with an error"
                        } else if t.resume_at.is_some() || t.queue_later.is_some() {
                            crate::limits::WILL_RESUME
                        } else if t
                            .workflow
                            .as_ref()
                            .is_some_and(|w| w.phase == crate::workflow::Phase::Review && !w.waiting)
                        {
                            "needs review before the next step"
                        } else {
                            "is ready"
                        });
            }
            AgentEvent::Exited { code, stderr } => {
                let queue = t.queue_access.take();
                ending = session.conn.take().map(|c| c.exited());
                session.signing_in = None;
                t.signing_in = None;
                t.controls.clear();
                if session.busy {
                    let step = t.workflow.as_ref().is_some_and(|w| w.phase == crate::workflow::Phase::Running);
                    t.interrupt_workflow();
                    let stopping = session.stopping;
                    delegate_error = Some(
                        if stopping { "The subagent was stopped." } else { "The subagent stopped unexpectedly." }
                            .to_owned(),
                    );
                    session.rest();
                    t.settle_turn();
                    if stopping {
                        t.reconnect = None;
                        t.notice("Stopped", false);
                    } else {
                        let name = provider_name(&session.provider);
                        let why = stderr.lines().rev().find(|l| !l.trim().is_empty()).unwrap_or("");
                        let code = code.map(|c| format!(" (exit {c})")).unwrap_or_default();
                        let text = format!("{name} stopped unexpectedly. {why}{code}")
                            .replace(".  (", ". (")
                            .trim()
                            .to_owned();
                        if !asked_for && t.connection_lost(&text, step, crate::clock::now()) {
                            t.queue_access = queue;
                        } else {
                            chat_toast = Some("stopped with an error");
                        }
                        t.push(Item::Notice { text, error: true, action: Some(NoticeAction::SendAgain) });
                    }
                }
                // They went with it, and the chat says so. Kept, one could be told of twice.
                t.queued.clear();
            }
        }
        if let Some(ending) = ending {
            self.agents.is_ending(msg.thread_id, ending);
        }
        // Skipped for the chat on screen; never replaces an Archive toast's Undo. A child chat
        // whose parent is still at work says nothing: the parent brings it back. Once the parent's turn
        // is over, nobody listens to a call it left open.
        let awaited = self.parent_at_work(msg.thread_id);
        // Its chat has nothing to read twice either.
        if awaited && chat_toast == Some("is ready") {
            if let Some(t) = self.threads.iter_mut().find(|t| t.id == msg.thread_id) {
                t.unread = false;
            }
        } else if let Some(what) = chat_toast {
            self.notify_chat(msg.thread_id, what);
        }
        // Sign-in state is known now, in Settings and for the model picker too.
        if let Some((id, signed_in)) = auth_news.filter(|_| current_profile) {
            self.agent_auth
                .insert(id, crate::pages::welcome::AgentAuth { signed_in: Some(signed_in), checking: false });
            // Point at the model menu once, in the chat where the sign-in happened: the
            // agent's models show up there after this.
            if signed_in && active && self.route == crate::state::Route::Chat {
                self.model_hint = true;
            }
        }
        // An ACP agent's models belong to the provider everywhere, not just this chat, so new
        // chats list them too.
        if let Some((provider, mut models)) = models_news.filter(|_| current_profile) {
            let current_id = models.iter().find(|m| m.provider_default).map(|m| m.id.clone());
            for m in &mut models {
                if let Some(prev) = self.models.iter().find(|o| o.provider == provider && !o.auto && o.id == m.id) {
                    if Some(m.id.as_str()) != current_id.as_deref() && !prev.efforts.is_empty() {
                        m.efforts = prev.efforts.clone();
                    }
                    m.provider_default = prev.provider_default;
                }
            }
            self.set_agent_models(provider, models);
        }
        if let Some((provider, project, list)) = commands_news {
            self.project_commands.entry(provider).or_default().insert(project, list);
        }
        // Before the next message goes, which this turn's checkpoint isn't for.
        if delegated_done {
            self.tell_written(msg.thread_id);
            self.tell_touched(msg.thread_id);
        }
        if let Some(why) = delegate_error {
            self.cancel_delegate(msg.thread_id, &why);
        } else if delegated_done {
            self.finish_delegate(msg.thread_id);
            if joining {
                self.settle_workflow_children(msg.thread_id);
            }
            if advance_queue {
                self.send_followup(msg.thread_id, 0);
            } else if advance_workflow {
                self.continue_workflow(msg.thread_id);
            }
        }
        if force {
            self.force_stop(msg.thread_id, Halt::Stopped);
        }
        if let Some(why) = start_failed {
            self.start_failed(msg.thread_id, why);
        }
        if stuck {
            // The next sign-in starts a fresh agent; this one's last events are stale.
            self.agents.close(msg.thread_id);
        }
        if let Some(prompts) = restart {
            // Start over without the lost conversation; later events from this one are stale.
            self.agents.close(msg.thread_id);
            for prompt in prompts {
                self.dispatch_turn(msg.thread_id, prompt);
            }
        }
        true
    }

    pub(crate) fn can_send_again(&self, t: &Thread, action: NoticeAction) -> bool {
        let available = match action {
            NoticeAction::SendAgain => true,
            NoticeAction::ProviderUnavailable { .. } => {
                self.turn_provider(t).and_then(|p| self.provider_bin(p)).is_some()
            }
            _ => false,
        };
        available
            && !t.archived
            && !self.turn_running(t.id)
            && !self.remote_blocked(t.id)
            && self.draft_protection(Some(t.id)).is_none()
            && self.chat_away(Some(t.id)).is_none()
    }

    /// A failed step of the chat's latest turn, once the agent has stopped.
    pub(crate) fn can_retry_step(&self, t: &Thread, at: usize) -> bool {
        matches!(t.items.get(at), Some(Item::Tool { state: ToolState::Failed, .. }))
            && !t.items[at..].iter().any(|i| matches!(i, Item::User { .. }))
            && self.can_send_again(t, NoticeAction::SendAgain)
    }

    /// What the notice at `i` says wasn't allowed, while the agent can still be told to ask again.
    pub(crate) fn not_allowed_step(&self, t: &Thread, i: usize) -> Option<usize> {
        if !matches!(t.items.get(i), Some(Item::Notice { text, .. }) if text == NOT_ALLOWED) {
            return None;
        }
        t.items[..i]
            .iter()
            .rposition(|item| matches!(item, Item::Tool { state: ToolState::Failed, .. }))
            .filter(|at| self.can_retry_step(t, *at))
    }

    /// Asks the agent to try a failed step again. The tools are the agent's, so Molly can't run
    /// one itself.
    pub(crate) fn retry_step(&mut self, thread_id: usize, at: usize) {
        let Some(t) = self.threads.iter().find(|t| t.id == thread_id).filter(|t| self.can_retry_step(t, at)) else {
            return;
        };
        let Some(Item::Tool { name, summary, .. }) = t.items.get(at) else { return };
        let refused = crate::trail::steps(&t.items, 0, t.items.len()).iter()
            .any(|step| matches!(step, crate::trail::Step::Calls { calls, .. } if calls.iter().any(|c| c.at == at && c.refused)));
        let ask =
            if refused { "Ask me for this again, I pressed the wrong answer" } else { "Try the failed step again" };
        let text = format!("{ask}: {name} {summary}");
        self.send_to_chat(thread_id, text.trim_end().to_owned(), Vec::new(), Vec::new());
    }

    pub fn send_again(&mut self, thread_id: usize, notice_index: usize) {
        self.send_again_as(thread_id, notice_index, None);
    }

    pub(crate) fn send_again_as(&mut self, thread_id: usize, notice_index: usize, access: Option<(Permission, bool)>) {
        let Some(t) = self.threads.iter().find(|t| t.id == thread_id) else { return };
        let Some(Item::Notice { action: Some(action), .. }) = t.items.get(notice_index) else { return };
        if !self.can_send_again(t, *action) {
            return;
        }
        let (provider_retry, newer_messages) = if let NoticeAction::ProviderUnavailable { newer_messages } = action {
            (true, *newer_messages)
        } else {
            (false, 0)
        };
        let last = t.items[..notice_index]
            .iter()
            .enumerate()
            .rev()
            .filter_map(|(i, item)| match item {
                Item::User { text, attachments, context, .. } => Some((i, text, attachments, context)),
                _ => None,
            })
            .nth(newer_messages);
        let Some((item, text, ..)) = last else { return };
        // Still waiting to go: send that one, not a second copy.
        if Self::still_held(t, item) {
            return self.send_held(thread_id);
        }
        if let Some(why) = self.design_refusal(Some(thread_id), text) {
            return self.notify(why);
        }
        let Some(mut prompt) = self.prompt_again(t, item) else { return };
        prompt.access = access;
        let t = self.threads.iter_mut().find(|t| t.id == thread_id).unwrap();
        if provider_retry {
            t.items.remove(notice_index);
            if let Some(w) = &mut t.workflow {
                w.start -= usize::from(w.start > notice_index);
            }
            if let Some(Ok(answer)) = &mut t.delegate_result {
                *answer -= usize::from(*answer > notice_index);
            }
            for hit in self.search.hits.iter_mut().filter(|hit| hit.chat == thread_id && hit.item > notice_index) {
                hit.item -= 1;
            }
            self.checkpoints.notice_removed(thread_id, notice_index);
        } else if let Item::Notice { action, .. } = &mut t.items[notice_index] {
            *action = None;
        }
        t.touch();
        self.dispatch_turn(thread_id, prompt);
    }

    /// Asks the agent to go on after the notice at `notice` cut its turn short. `access` is what
    /// it may do at most, when nobody is there to say.
    pub(crate) fn carry_on(&mut self, thread_id: usize, notice: usize, access: Option<(Permission, bool)>) {
        let Some(t) = self.threads.iter().find(|t| t.id == thread_id) else { return };
        if !crate::trouble::cut_short(t, notice) || !self.can_send_again(t, NoticeAction::SendAgain) {
            return;
        }
        let t = self.threads.iter_mut().find(|t| t.id == thread_id).unwrap();
        if let Item::Notice { action, .. } = &mut t.items[notice] {
            *action = None;
        }
        t.touch();
        self.go_on_after(thread_id, notice, access);
    }

    /// Has the agent go on with the turn that ended at `at`, with `access` as in `carry_on`.
    fn go_on_after(&mut self, thread_id: usize, at: usize, access: Option<(Permission, bool)>) {
        let Some(t) = self.threads.iter().find(|t| t.id == thread_id) else { return };
        let mut prompt = Prompt::new("Continue where you left off.", Vec::new());
        prompt.access = access;
        // It goes on with the message before it, whose checkpoint stands.
        prompt.checkpoint_message =
            t.items[..at].iter().filter(|i| matches!(i, Item::User { .. })).count().checked_sub(1);
        self.dispatch_turn(thread_id, prompt);
    }

    /// Whether the message at `item` hasn't gone to an agent yet.
    fn still_held(t: &Thread, item: usize) -> bool {
        let Some(Item::User { text, .. }) = t.items.get(item) else { return false };
        let message = t.items[..item].iter().filter(|i| matches!(i, Item::User { .. })).count();
        t.held.iter().any(|p| p.checkpoint_message.map_or(p.text == *text, |n| n == message))
    }

    /// The message at `item`, to send once more.
    fn prompt_again(&self, t: &Thread, item: usize) -> Option<Prompt> {
        let Some(Item::User { text, attachments, context, .. }) = t.items.get(item) else { return None };
        let mut prompt = Prompt::of(&self.link_skill(t.id, text), attachments, context);
        prompt.checkpoint_message = Some(t.items[..item].iter().filter(|i| matches!(i, Item::User { .. })).count());
        Some(prompt)
    }

    /// Sends the message at `item`, which got no answer, once more as it stands in the chat.
    pub(crate) fn resend(&mut self, thread_id: usize, item: usize, access: Option<(Permission, bool)>) {
        let Some(t) = self.threads.iter().find(|t| t.id == thread_id) else { return };
        if Self::still_held(t, item) {
            return self.send_held(thread_id);
        }
        let Some(mut prompt) = self.prompt_again(t, item) else { return };
        if let Some(why) = self.design_refusal(Some(thread_id), &prompt.text) {
            return self.push_notice(thread_id, why, Some(NoticeAction::SendAgain));
        }
        prompt.access = access;
        self.unsettle(thread_id);
        self.dispatch_turn(thread_id, prompt);
    }

    /// Whether the chat's folder is gone (and it isn't a worktree Molly brings back). The
    /// first time, the chat asks where to work now; Molly never picks a folder by itself.
    fn chat_folder_missing(&mut self, thread_id: usize) -> bool {
        let Some(t) = self.threads.iter_mut().find(|t| t.id == thread_id) else {
            return false;
        };
        let Some(gone) = t.cwd.clone().filter(|c| !Path::new(c).is_dir()) else {
            return false;
        };
        let asked = t.items.iter().any(|i| matches!(i, Item::Notice { action: Some(NoticeAction::FolderMissing), .. }));
        if !asked {
            t.push(Item::Notice {
                text: format!("{} is gone.", tilde(&gone)),
                error: true,
                action: Some(NoticeAction::FolderMissing),
            });
        }
        true
    }

    /// The project the chat belongs to, when its folder is still there: the missing-folder
    /// notice offers to work there (`None` hides that choice).
    pub fn chat_project_folder(&self, thread_id: usize) -> Option<(String, String)> {
        let t = self.threads.iter().find(|t| t.id == thread_id)?;
        let p = self.projects.iter().find(|p| Some(p.id) == t.project)?;
        (self.project_away(p.id).is_none() && Path::new(&p.path).is_dir() && t.cwd.as_deref() != Some(p.path.as_str()))
            .then(|| (p.name.clone(), p.path.clone()))
    }

    /// Clears the missing-folder notice's buttons once one is used.
    fn settle_folder_notice(&mut self, thread_id: usize, notice: usize) -> bool {
        let Some(t) = self.threads.iter_mut().find(|t| t.id == thread_id) else { return false };
        let Some(Item::Notice { action: action @ Some(NoticeAction::FolderMissing), .. }) = t.items.get_mut(notice)
        else {
            return false;
        };
        *action = None;
        t.touch();
        true
    }

    /// The missing-folder notice's Choose a folder… and Use <project>: the chat works in
    /// `path` from now on, and the messages that waited go there.
    pub fn move_chat_to_folder(&mut self, thread_id: usize, notice: usize, path: &Path) {
        if !path.is_dir() {
            self.notify(crate::project_folders::cannot_open(path));
            return;
        }
        if !self.settle_folder_notice(thread_id, notice) {
            return;
        }
        let path = path.to_string_lossy().into_owned();
        let Some(key) = self.threads.iter().find(|t| t.id == thread_id).map(|t| self.thread_key(t)) else { return };
        let Some(t) = self.threads.iter_mut().find(|t| t.id == thread_id) else {
            return;
        };
        t.move_to(path.clone(), key);
        // Older saved chats may have a notice without a persisted prompt.
        if t.held.is_empty()
            && let Some(last) = t.items[..notice.min(t.items.len())].iter().rev().find_map(|i| match i {
                Item::User { text, attachments, context, .. } => Some(Prompt::of(text, attachments, context)),
                _ => None,
            })
        {
            t.held.push(last);
        }
        t.notice(format!("This chat works in {} now.", tilde(&path)), false);
        self.send_held(thread_id);
        self.refresh_thread_status(thread_id);
    }

    /// The missing-folder notice's Use <project>.
    pub fn use_project_folder(&mut self, thread_id: usize, notice: usize) {
        let Some((_, path)) = self.chat_project_folder(thread_id) else {
            self.notify("The chat's project folder isn't there either. Choose a folder instead.");
            return;
        };
        self.move_chat_to_folder(thread_id, notice, Path::new(&path));
    }

    /// The missing-folder notice's Choose a folder…: the system folder picker, then the
    /// chat moves there.
    pub fn choose_chat_folder(&mut self, thread_id: usize, notice: usize, tx: &mut rune::Tx) {
        let options = rune::FileDialogOptions { title: "Choose where this chat works".into(), ..Default::default() };
        tx.open_folder(options, move |s: &mut Molly, picked, _| match picked {
            Ok(Some(path)) => s.move_chat_to_folder(thread_id, notice, &path),
            Ok(None) => {}
            Err(e) => s.pick_folder_without_portal("Choose where this chat works", e.to_string(), move |s, path| {
                s.move_chat_to_folder(thread_id, notice, &path)
            }),
        });
    }

    /// The missing-folder notice's Cancel: what waited is dropped, unsent.
    pub fn cancel_held_message(&mut self, thread_id: usize, notice: usize) {
        if !self.settle_folder_notice(thread_id, notice) && !self.settle_worktree_notice(thread_id, notice) {
            return;
        }
        if let Some(t) = self.threads.iter_mut().find(|t| t.id == thread_id) {
            t.held.clear();
            t.notice("Not sent.", false);
        }
        self.refresh_thread_status(thread_id);
    }
}

/// Most sub-agent steps a tool row keeps (the latest ones).
const MAX_STEPS: usize = 300;

fn apply_tool(t: &mut Thread, start: usize, p: ToolPatch) {
    if let Some(parent) = p.parent.clone()
        && let Some(Item::Tool { steps, .. }) = t.tool_mut(start, &parent)
    {
        match steps.iter_mut().rev().find(|s| s.id == p.id) {
            Some(step) => {
                if let Some(n) = p.name {
                    step.name = n;
                }
                if let Some(s) = p.summary.filter(|s| !s.is_empty()) {
                    step.summary = s;
                }
                if let Some(s) = p.state {
                    step.state = s;
                }
            }
            None => {
                steps.push(ToolStep {
                    id: p.id,
                    name: p.name.unwrap_or_else(|| "Tool".to_owned()),
                    summary: p.summary.unwrap_or_default(),
                    state: p.state.unwrap_or(ToolState::Running),
                });
                if steps.len() > MAX_STEPS {
                    steps.drain(..steps.len() - MAX_STEPS);
                }
            }
        }
        t.touch();
        return;
    }
    match t.tool_mut(start, &p.id) {
        Some(Item::Tool { name, summary, state, output, diffs, .. }) => {
            if let Some(n) = p.name {
                *name = n;
            }
            if let Some(s) = p.summary.filter(|s| !s.is_empty()) {
                *summary = s;
            }
            if let Some(s) = p.state {
                *state = s;
            }
            if let Some(o) = p.output {
                *output = clip_tail(o);
            }
            if let Some(more) = p.append {
                let joined = std::mem::take(output) + &more;
                *output = clip_tail(joined);
            }
            if !p.diffs.is_empty() {
                *diffs = p.diffs;
            }
            t.touch();
        }
        _ => {
            t.flush_streams();
            t.push(Item::Tool {
                id: p.id,
                name: p.name.unwrap_or_else(|| "Tool".to_owned()),
                summary: p.summary.unwrap_or_default(),
                state: p.state.unwrap_or(ToolState::Running),
                output: clip_tail(p.output.or(p.append).unwrap_or_default()),
                diffs: p.diffs,
                steps: Vec::new(),
            });
        }
    }
}

/// One plan per turn: updates replace it, an empty plan removes it.
fn apply_plan(t: &mut Thread, entries: Vec<PlanEntry>) {
    let since_user = t.items.iter().rposition(|i| matches!(i, Item::User { .. })).map_or(0, |p| p + 1);
    let existing = t.items[since_user..].iter().rposition(|i| matches!(i, Item::Plan { .. })).map(|p| p + since_user);
    match (existing, entries.is_empty()) {
        (Some(at), true) => {
            t.items.remove(at);
        }
        (Some(at), false) => t.items[at] = Item::Plan { entries },
        (None, true) => return,
        (None, false) => {
            t.flush_streams();
            t.items.push(Item::Plan { entries });
        }
    }
    t.touch();
}

/// The models an ACP session lists in its controls, as Molly's model list. The session's
/// reasoning levels are those of the model it runs; the others' aren't known from here.
fn controls_models(provider: &'static str, controls: &[Control]) -> Option<Vec<models::ModelOption>> {
    let model = controls.iter().find(|c| c.kind == crate::thread::ControlKind::Model)?;
    if model.choices.is_empty() {
        return None;
    }
    let efforts: Vec<String> = controls
        .iter()
        .find(|c| c.kind == crate::thread::ControlKind::Effort)
        .map(|c| c.choices.iter().map(|ch| ch.value.clone()).collect())
        .unwrap_or_default();
    Some(
        model
            .choices
            .iter()
            .map(|ch| models::ModelOption {
                id: ch.value.clone(),
                name: ch.name.clone(),
                provider,
                provider_default: ch.value == model.current,
                efforts: if ch.value == model.current { efforts.clone() } else { Vec::new() },
                ..Default::default()
            })
            .collect(),
    )
}
