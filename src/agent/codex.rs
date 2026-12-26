//! Codex through `codex app-server`, the JSON-RPC interface OpenAI documents for embedding
//! Codex in an app (the one its IDE extension uses). Molly runs the user's own `codex` under
//! their own login and identifies itself in `initialize` as `molly`. One long-lived server per
//! chat: `thread/start` or `thread/resume`, then `turn/start` per prompt (with the composer's
//! model, effort, approval and sandbox settings), `turn/steer` for follow-ups while a turn
//! runs, `turn/interrupt` to stop, and command, file and permission approvals answered with
//! the decisions Codex offers.

use std::collections::{HashMap, VecDeque};
use std::path::Path;
use std::process::Command;

use serde_json::{Value, json};

use super::conn::{Cmd, Driver, Io};
use super::models::ModelOption;
use super::{AgentEvent, SpawnConfig, ToolPatch, TurnConfig, diff};
use crate::state::Permission;
use crate::thread::{
    ApprovalOption, FieldKind, FieldOption, FileDiff, FormField, OptionKind, PlanEntry, PlanStatus, Prompt, ToolState,
    Usage,
};

pub fn command(bin: &Path, cfg: &SpawnConfig) -> Command {
    let mut cmd = crate::desktop::command(bin);
    cmd.arg("app-server").current_dir(&cfg.cwd);
    // Molly's own tool server (browser and delegation) reaches Codex as config overrides.
    let ours: Vec<crate::mcp::McpServer> =
        cfg.mcp.iter().filter(|s| s.name == crate::browser_agent::SERVER).cloned().collect();
    for (key, value) in crate::mcp::codex_overrides(&ours) {
        let setting = format!("{key}={value}");
        cmd.args(["-c", &setting]);
    }
    // Codex drops a call after five minutes, and a child chat can work for hours.
    for server in &ours {
        cmd.args(["-c", &format!("mcp_servers.{}.tool_timeout_sec=86400", server.name)]);
    }
    cmd
}

const PLAN_PREFIX: &str = "Plan mode: investigate and propose a step-by-step plan. Don't change any files or run commands that modify anything until I approve.\n\n";

/// Whether a turn error is Codex's `usageLimitExceeded`.
fn usage_limit(error: &Value) -> bool {
    let info = &error["codexErrorInfo"];
    info == "usageLimitExceeded" || info.get("usageLimitExceeded").is_some()
}

fn approval_policy(t: &TurnConfig) -> &'static str {
    if t.plan {
        return "on-request";
    }
    match t.permission {
        Permission::Supervised | Permission::AcceptEdits | Permission::Auto => "on-request",
        Permission::FullAccess => "never",
    }
}

/// Parse startup discovery and live `model/list` responses identically.
pub(super) fn model_option(m: &Value) -> Option<ModelOption> {
    let id = m["id"].as_str()?;
    let tiers = super::models::tiers(&m["serviceTiers"]);
    Some(ModelOption {
        id: id.to_owned(),
        about: super::models::about(m, m["displayName"].as_str().unwrap_or(id)),
        name: m["displayName"].as_str().unwrap_or(id).to_owned(),
        provider: "codex",
        provider_default: m["isDefault"] == true,
        efforts: m["supportedReasoningEfforts"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(|e| e["reasoningEffort"].as_str().or_else(|| e.as_str()).map(str::to_owned))
            .collect(),
        default_effort: m["defaultReasoningEffort"].as_str().map(str::to_owned),
        fast_tier: tiers.iter().find(|t| t.name.eq_ignore_ascii_case("fast")).map(|t| t.id.clone()),
        default_tier: m["defaultServiceTier"].as_str().map(str::to_owned),
        tiers,
        ..Default::default()
    })
}

/// Codex's app-server names no slash commands; these are the ones Molly runs through its
/// own requests (`thread/compact/start`).
pub fn builtin_commands() -> Vec<crate::thread::SlashCommand> {
    let cmd = |name: &str, description: &str, hint: &str| crate::thread::SlashCommand {
        name: name.into(),
        description: description.into(),
        hint: hint.into(),
    };
    vec![
        cmd("goal", "Keep Codex going until what you ask for is done", "[what you want done] · pause · resume · clear"),
        cmd("review", "Review the uncommitted changes, or what you describe", "[what to review]"),
        cmd("compact", "Summarize the conversation to free up context", ""),
    ]
}

/// The skills in a `skills/list` answer, each as a command and the file it lives in.
pub(crate) fn skill_list(result: &Value) -> Vec<(crate::thread::SlashCommand, String)> {
    let mut out: Vec<(crate::thread::SlashCommand, String)> = Vec::new();
    for skill in
        result["data"].as_array().into_iter().flatten().flat_map(|e| e["skills"].as_array().into_iter().flatten())
    {
        let (Some(name), Some(path)) = (skill["name"].as_str(), skill["path"].as_str()) else { continue };
        if skill["enabled"] == false || out.iter().any(|(c, _)| c.name == name) {
            continue;
        }
        let description = skill["description"].as_str().unwrap_or("").to_owned();
        out.push((
            crate::thread::SlashCommand { name: name.to_owned(), description, hint: String::new() },
            path.to_owned(),
        ));
    }
    out
}

/// What `/goal` asked for.
#[derive(Debug, PartialEq)]
enum Goal {
    /// Set the objective and let Codex work toward it.
    Set(String),
    /// Pause or resume the goal that is set.
    Status(&'static str),
    Clear,
    Show,
}

/// `/goal …` on its own: Molly asks Codex's goal requests instead of sending the text.
fn goal_command(prompt: &Prompt) -> Option<Goal> {
    if !prompt.files.is_empty() {
        return None;
    }
    let rest = prompt.text.trim().strip_prefix("/goal")?;
    if !rest.is_empty() && !rest.starts_with(char::is_whitespace) {
        return None;
    }
    Some(match rest.trim() {
        "" => Goal::Show,
        "clear" => Goal::Clear,
        "pause" => Goal::Status("paused"),
        "resume" => Goal::Status("active"),
        objective => Goal::Set(objective.to_owned()),
    })
}

/// `/review` or `/review what to look at`: what Codex's `review/start` is asked to review.
fn review_target(prompt: &Prompt) -> Option<Value> {
    if !prompt.files.is_empty() {
        return None;
    }
    let rest = prompt.text.trim().strip_prefix("/review")?;
    if !rest.is_empty() && !rest.starts_with(char::is_whitespace) {
        return None;
    }
    Some(match rest.trim() {
        "" => json!({ "type": "uncommittedChanges" }),
        what => json!({ "type": "custom", "instructions": what }),
    })
}

/// How a goal reads in the chat: its state, then what it has used.
fn goal_line(goal: &Value) -> String {
    let status = match goal["status"].as_str().unwrap_or("active") {
        "active" => "working",
        "paused" => "paused",
        "blocked" => "blocked",
        "usageLimited" => "stopped by a usage limit",
        "budgetLimited" => "stopped at its token budget",
        "complete" => "complete",
        other => other,
    };
    let mut line = format!("Goal {status}: {}", goal["objective"].as_str().unwrap_or("").trim());
    let tokens = goal["tokensUsed"].as_u64().unwrap_or(0);
    let secs = goal["timeUsedSeconds"].as_u64().unwrap_or(0);
    if tokens > 0 || secs > 0 {
        let used =
            if tokens >= 1000 { format!("{:.1}k tokens", tokens as f64 / 1000.0) } else { format!("{tokens} tokens") };
        let time = if secs >= 60 { format!("{}m {}s", secs / 60, secs % 60) } else { format!("{secs}s") };
        line.push_str(&format!(" ({used}, {time})"));
    }
    line
}

/// `/compact` on its own: Molly asks Codex to compact instead of sending the text.
fn is_compact(prompt: &Prompt) -> bool {
    prompt.files.is_empty() && prompt.text.trim() == "/compact"
}

/// The `config` overrides a thread starts with, from Settings > Providers.
fn thread_config(o: &super::CodexOptions) -> serde_json::Map<String, Value> {
    let mut c = serde_json::Map::new();
    if !o.verbosity.is_empty() {
        c.insert("model_verbosity".into(), json!(o.verbosity));
    }
    if !o.web_search.is_empty() {
        c.insert("web_search".into(), json!(o.web_search));
    }
    // Codex compacts at 90% of its window whatever larger number it's given, so the window has
    // to change with the limit.
    if let Some(limit) = o.context_limit {
        c.insert("model_context_window".into(), json!(limit));
        c.insert("model_auto_compact_token_limit".into(), json!(limit / 10 * 9));
    }
    c
}

fn sandbox_mode(t: &TurnConfig) -> &'static str {
    if t.plan {
        return "read-only";
    }
    match t.permission {
        Permission::Supervised | Permission::Auto => "read-only",
        Permission::AcceptEdits => "workspace-write",
        Permission::FullAccess => "danger-full-access",
    }
}

/// What a thread runs with: approvals, sandbox, model, speed and effort.
#[derive(Debug, Clone, PartialEq)]
struct Applied {
    approvals: &'static str,
    sandbox: &'static str,
    model: Option<String>,
    tier: Option<String>,
    effort: Option<String>,
}

fn sandbox_policy(t: &TurnConfig) -> Value {
    match sandbox_mode(t) {
        "read-only" => json!({ "type": "readOnly" }),
        "workspace-write" => json!({ "type": "workspaceWrite" }),
        _ => json!({ "type": "dangerFullAccess" }),
    }
}

/// Codex runs commands as `/bin/zsh -lc '<cmd>'`; show just the command.
pub fn clean_command(cmd: &str) -> String {
    let trimmed = cmd.trim();
    for shell in ["/bin/zsh -lc ", "/bin/bash -lc ", "bash -lc ", "zsh -lc ", "/bin/sh -c "] {
        if let Some(rest) = trimmed.strip_prefix(shell) {
            let rest = rest.trim();
            let unquoted = rest
                .strip_prefix('\'')
                .and_then(|r| r.strip_suffix('\''))
                .or_else(|| rest.strip_prefix('"').and_then(|r| r.strip_suffix('"')))
                .unwrap_or(rest);
            return unquoted.to_owned();
        }
    }
    trimmed.to_owned()
}

#[derive(Debug)]
enum Pending {
    Initialize,
    OpenThread {
        resumed: bool,
    },
    /// The thread was let go so it can open again with other settings.
    Reopen,
    TurnStart,
    /// A follow-up sent into the running turn; it runs as its own turn if steering fails.
    Steer {
        seq: u64,
        prompt: Prompt,
        cfg: TurnConfig,
    },
    Models,
    /// `turn/interrupt`: an error means the turn may still be running.
    Interrupt,
    /// `skills/list`: the skills Codex itself knows, offered as its commands.
    Skills,
    /// A `/goal` request. `runs` when the goal, once set, sends Codex off to work.
    Goal {
        runs: bool,
        show: bool,
    },
    Other,
}

/// `what` a request asks for, then the agent's reason when it gives one.
fn with_reason(what: String, p: &Value) -> String {
    let reason = p["reason"].as_str().unwrap_or("").trim();
    [what.trim(), reason].into_iter().filter(|s| !s.is_empty()).collect::<Vec<_>>().join("\n\n")
}

/// Everything a permissions request would grant. What Molly has no words for shows as sent,
/// since allowing the request grants it too.
fn permission_wants(asked: &Value) -> Vec<String> {
    let mut wants = Vec::new();
    if asked["network"]["enabled"].as_bool() == Some(true) {
        wants.push("network access".to_owned());
    }
    for e in asked["fileSystem"]["entries"].as_array().into_iter().flatten() {
        let place = &e["path"];
        let special = &place["value"];
        let named = match (place["type"].as_str(), special["kind"].as_str()) {
            (Some("special"), Some("root")) => Some("the whole disk".to_owned()),
            (Some("special"), Some("minimal")) => Some("basic system files".to_owned()),
            (Some("special"), Some("project_roots")) => Some("the project folder".to_owned()),
            (Some("special"), Some("tmpdir")) => Some("the temporary folder".to_owned()),
            (Some("special"), Some("slash_tmp")) => Some("/tmp".to_owned()),
            (Some("special"), _) => special["path"].as_str().map(str::to_owned),
            _ => place["path"].as_str().or_else(|| place["pattern"].as_str()).map(str::to_owned),
        };
        let place = match (named, special["subpath"].as_str()) {
            (Some(name), Some(sub)) => format!("{name} ({sub})"),
            (Some(name), None) => name,
            (None, _) => place.to_string(),
        };
        wants.push(format!("{} {place}", e["access"].as_str().unwrap_or("access")));
    }
    for k in ["read", "write"] {
        for path in asked["fileSystem"][k].as_array().into_iter().flatten().filter_map(|x| x.as_str()) {
            wants.push(format!("{k} {path}"));
        }
    }
    wants
}

enum Waiting {
    /// A command or file approval: answered with the option id as the decision.
    Decision(Value),
    /// A permissions request: answered by granting (or not) what it asked for.
    Permissions(Value, Value),
    /// An MCP server's form (elicitation): answered with `{action, content}`.
    Form(Value),
    /// Codex's own questions: answered with a list of answers for each question's id.
    Questions(Value),
}

/// Codex's `requestUserInput` questions as a form's.
fn questions(p: &Value) -> Vec<FormField> {
    p["questions"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|q| {
            let options: Vec<_> = q["options"]
                .as_array()
                .into_iter()
                .flatten()
                .filter_map(|o| {
                    let label = o["label"].as_str()?.to_owned();
                    Some(FieldOption {
                        value: label.clone(),
                        label,
                        description: o["description"].as_str().unwrap_or("").to_owned(),
                        ..FieldOption::default()
                    })
                })
                .collect();
            let free = options.is_empty();
            Some(FormField {
                key: q["id"].as_str()?.to_owned(),
                title: q["question"].as_str()?.to_owned(),
                description: String::new(),
                kind: if free {
                    FieldKind::Text { format: None, min_len: None, max_len: None }
                } else {
                    FieldKind::Choice { options }
                },
                required: true,
                default: None,
                secret: q["isSecret"] == true,
                open: free || q["isOther"] == true,
            })
        })
        .collect()
}

pub struct Codex {
    cwd: String,
    resume: Option<String>,
    /// `resume` is the person's own chat, to be carried on in a copy.
    copy: bool,
    /// The settings the thread opens with.
    first: TurnConfig,
    /// The settings the open thread runs with, which goals and reviews can't bring themselves.
    applied: Option<Applied>,
    /// The open thread has had a turn, so Codex saved it and can open it again.
    used: bool,
    next_id: u64,
    pending: HashMap<u64, Pending>,
    thread: Option<String>,
    turn: Option<String>,
    turn_open: bool,
    /// The skills Codex lists (name, file), which `/name` in a message hands over natively.
    skills: Vec<(String, String)>,
    /// The state of the thread's goal last said, so a change is said once.
    goal_status: Option<String>,
    queue: VecDeque<(u64, Prompt, TurnConfig)>,
    seq: u64,
    stopping: bool,
    interrupt_when_started: bool,
    approvals: HashMap<String, Waiting>,
    /// Summary and diffs of file-change items, for their approval cards.
    changes: HashMap<String, (String, Vec<FileDiff>)>,
    /// Why Codex couldn't start, once it couldn't: Molly ends the process, and a prompt that
    /// still reaches it fails at once.
    failed: Option<String>,
    opening: bool,
    /// Models listed so far (`model/list` pages) and the efforts each supports.
    listed: Vec<ModelOption>,
    efforts: HashMap<String, Vec<String>>,
    default_model: Option<String>,
    /// Makes approval ids unique across sessions (they key cards in the timeline).
    nonce: String,
    compacted: bool,
    /// `model/list` finished, so turns can ask for efforts the model supports.
    models_ready: bool,
    /// Rate-limit windows Codex reported (`limitId/primary` → used %, reset), merged as its
    /// sparse updates arrive.
    windows: HashMap<String, (f64, Option<u64>)>,
    /// The `limitId` of the last of those updates.
    last_limit: String,
    /// This turn stopped on a usage limit (reported once).
    limited: bool,
    /// Settings > Providers options, applied when the thread opens.
    options: super::CodexOptions,
}

impl Codex {
    pub fn new(cfg: &SpawnConfig) -> Codex {
        Codex {
            cwd: cfg.cwd.clone(),
            resume: cfg.resume.clone(),
            copy: cfg.copy,
            first: cfg.turn.clone(),
            applied: None,
            used: false,
            next_id: 1,
            pending: HashMap::new(),
            thread: None,
            turn: None,
            turn_open: false,
            skills: Vec::new(),
            goal_status: None,
            queue: VecDeque::new(),
            seq: 0,
            stopping: false,
            interrupt_when_started: false,
            approvals: HashMap::new(),
            changes: HashMap::new(),
            failed: None,
            opening: false,
            listed: Vec::new(),
            efforts: HashMap::new(),
            default_model: None,
            nonce: super::nonce(),
            compacted: false,
            models_ready: false,
            windows: HashMap::new(),
            last_limit: String::new(),
            limited: false,
            options: cfg.codex.clone(),
        }
    }

    fn note_rate_limits(&mut self, limits: &Value) {
        let id = limits["limitId"].as_str().unwrap_or("codex");
        self.last_limit = id.to_owned();
        for key in ["primary", "secondary"] {
            let w = &limits[key];
            if let Some(used) = w["usedPercent"].as_f64() {
                let reset = w["resetsAt"].as_u64().map(crate::limits::epoch_secs);
                self.windows.insert(format!("{id}/{key}"), (used, reset));
            }
        }
    }

    /// The turn hit a usage limit: it resets when the last full window of that limit does. Codex
    /// counts some models apart, and sends the state of the limit it met before it says so.
    fn report_limit(&mut self, io: &Io) {
        if std::mem::replace(&mut self.limited, true) {
            return;
        }
        let resets_at = ["primary", "secondary"]
            .iter()
            .filter_map(|key| self.windows.get(&format!("{}/{key}", self.last_limit)))
            .filter(|(used, _)| *used >= 100.0)
            .filter_map(|(_, at)| *at)
            .max();
        io.emit(AgentEvent::Limit { resets_at });
    }

    /// The effort to ask for: the composer's, or the nearest one the model supports.
    fn effort_for(&self, want: &str, model: Option<&str>) -> Option<String> {
        let model = model.map(str::to_owned).or_else(|| self.default_model.clone());
        let supported = model.and_then(|m| self.efforts.get(&m))?;
        super::models::nearest_effort(supported, want)
    }

    fn settings_of(&self, t: &TurnConfig) -> Applied {
        Applied {
            approvals: approval_policy(t),
            sandbox: sandbox_mode(t),
            model: t.model.clone(),
            tier: t.fast_tier.clone(),
            effort: self.effort_for(&t.effort, t.model.as_deref()),
        }
    }

    /// Ends every queued prompt with `error` (Codex can't run them).
    fn fail_queue(&mut self, io: &Io, error: &str) {
        for _ in self.queue.drain(..) {
            io.emit(AgentEvent::TurnDone { error: Some(error.to_owned()), stopped: false });
        }
        io.emit(AgentEvent::Idle { through: self.seq });
    }

    fn request(&mut self, io: &Io, method: &str, params: Value, what: Pending) {
        let id = self.next_id;
        self.next_id += 1;
        self.pending.insert(id, what);
        io.send(&json!({ "id": id, "method": method, "params": params }));
    }

    fn open_thread(&mut self, io: &Io, resume: Option<String>) {
        self.opening = true;
        let t = self.first.clone();
        let mut params = json!({
            "cwd": self.cwd,
            "approvalPolicy": approval_policy(&t),
            // Some accounts let Codex answer its own approvals; Molly promises the person does.
            "approvalsReviewer": "user",
            "sandbox": sandbox_mode(&t),
        });
        if let Some(m) = &t.model {
            params["model"] = json!(m);
        }
        params["serviceTier"] = json!(t.fast_tier.as_deref().unwrap_or("default"));
        let applied = self.settings_of(&t);
        let mut config = thread_config(&self.options);
        if let Some(level) = &applied.effort {
            config.insert("model_reasoning_effort".into(), json!(level));
        }
        self.applied = Some(applied);
        if !config.is_empty() {
            params["config"] = Value::Object(config);
        }
        match resume {
            Some(id) => {
                params["threadId"] = json!(id);
                // Molly already shows the conversation; don't send its history back.
                params["excludeTurns"] = json!(true);
                let method = if self.copy { "thread/fork" } else { "thread/resume" };
                self.request(io, method, params, Pending::OpenThread { resumed: true });
            }
            None => self.request(io, "thread/start", params, Pending::OpenThread { resumed: false }),
        }
    }

    fn start_turn(&mut self, io: &Io, prompt: Prompt, t: TurnConfig) {
        let Some(thread) = self.thread.clone() else {
            return;
        };
        if is_compact(&prompt) {
            // Codex compacts as a turn of its own (`turn/started` … `turn/completed`).
            self.turn_open = true;
            self.turn = None;
            self.compacted = false;
            self.used = true;
            self.request(io, "thread/compact/start", json!({ "threadId": thread }), Pending::TurnStart);
            return;
        }
        let goal = goal_command(&prompt);
        let review = review_target(&prompt);
        // Goals and reviews run with whatever the thread has: they take no settings of their own.
        // Codex changes a thread's settings outside a turn only when it opens, so open it again.
        if (review.is_some() || matches!(goal, Some(Goal::Set(_) | Goal::Status("active"))))
            && self.applied.as_ref() != Some(&self.settings_of(&t))
        {
            self.first = t.clone();
            self.queue.push_front((self.seq, prompt, t));
            self.thread = None;
            self.opening = true;
            // One that never had a turn isn't saved: a new one takes its place.
            self.resume = self.used.then(|| thread.clone());
            self.request(io, "thread/unsubscribe", json!({ "threadId": thread }), Pending::Reopen);
            return;
        }
        if let Some(goal) = goal {
            self.turn_open = true;
            self.turn = None;
            self.compacted = false;
            let (method, params, runs, show) = match goal {
                Goal::Set(objective) => (
                    "thread/goal/set",
                    json!({ "threadId": thread, "objective": objective, "status": "active", "origin": "user" }),
                    true,
                    false,
                ),
                Goal::Status(status) => (
                    "thread/goal/set",
                    json!({ "threadId": thread, "status": status, "origin": "user" }),
                    status == "active",
                    false,
                ),
                Goal::Clear => ("thread/goal/clear", json!({ "threadId": thread, "origin": "user" }), false, false),
                Goal::Show => ("thread/goal/get", json!({ "threadId": thread }), false, true),
            };
            self.used |= runs;
            self.request(io, method, params, Pending::Goal { runs, show });
            return;
        }
        if let Some(target) = review {
            // The review runs inline on this thread, as a turn of its own.
            self.turn_open = true;
            self.turn = None;
            self.compacted = false;
            self.used = true;
            self.request(
                io,
                "review/start",
                json!({ "threadId": thread, "target": target, "delivery": "inline" }),
                Pending::TurnStart,
            );
            return;
        }
        let mut params = json!({
            "threadId": thread,
            "input": input(&prompt, t.plan, &self.skills),
            "approvalPolicy": approval_policy(&t),
            "approvalsReviewer": "user",
            "sandboxPolicy": sandbox_policy(&t),
            "summary": if self.options.summary.is_empty() { "auto" } else { self.options.summary.as_str() },
            // "default" is the standard speed, so turning fast mode off takes effect.
            "serviceTier": t.fast_tier.as_deref().unwrap_or("default"),
        });
        if let Some(level) = self.effort_for(&t.effort, t.model.as_deref()) {
            params["effort"] = json!(level);
        }
        if let Some(m) = &t.model {
            params["model"] = json!(m);
        }
        self.applied = Some(self.settings_of(&t));
        self.used = true;
        self.turn_open = true;
        self.turn = None;
        self.compacted = false;
        self.request(io, "turn/start", params, Pending::TurnStart);
    }

    /// Starts the first queued prompt once the thread is open and the models are known.
    fn start_queued(&mut self, io: &Io) {
        if self.thread.is_none() || self.turn_open || !self.models_ready {
            return;
        }
        if let Some((_, prompt, t)) = self.queue.pop_front() {
            self.start_turn(io, prompt, t);
        }
    }

    fn next_or_idle(&mut self, io: &Io) {
        if let Some((_, prompt, t)) = self.queue.pop_front() {
            self.start_turn(io, prompt, t);
        } else {
            self.stopping = false;
            io.emit(AgentEvent::Idle { through: self.seq });
        }
    }

    fn end_turn(&mut self, io: &Io, error: Option<String>, interrupted: bool) {
        self.limited = false;
        if !self.turn_open {
            return;
        }
        self.turn_open = false;
        self.turn = None;
        self.changes.clear();
        let stopped = interrupted || self.stopping;
        io.emit(AgentEvent::TurnDone { error: if stopped { None } else { error }, stopped });
        self.next_or_idle(io);
    }

    fn reply(io: &Io, id: &Value, result: Value) {
        io.send(&json!({ "id": id, "result": result }));
    }

    fn reply_error(io: &Io, id: &Value, message: &str) {
        io.send(&json!({ "id": id, "error": { "code": -32601, "message": message } }));
    }

    fn on_response(&mut self, id: u64, v: &Value, io: &Io) {
        let what = self.pending.remove(&id).unwrap_or(Pending::Other);
        let error =
            v.get("error").map(|e| e["message"].as_str().unwrap_or("Codex didn’t say what went wrong.").to_owned());
        let result = &v["result"];
        match what {
            Pending::Initialize => {
                if let Some(e) = error {
                    // Molly ends this process; the next message starts a fresh one.
                    self.failed = Some(e.clone());
                    self.queue.clear();
                    io.emit(AgentEvent::StartFailed { why: e });
                    return;
                }
                io.send(&json!({ "method": "initialized" }));
                self.request(io, "model/list", json!({}), Pending::Models);
                let resume = self.resume.clone();
                self.open_thread(io, resume);
            }
            Pending::Reopen => {
                let resume = self.resume.clone();
                self.open_thread(io, resume);
            }
            Pending::OpenThread { resumed } => {
                let thread_id = result["thread"]["id"].as_str().filter(|id| !id.is_empty());
                let error = error.or_else(|| thread_id.is_none().then(|| "Codex didn’t say why.".to_owned()));
                if let Some(e) = error {
                    if resumed {
                        // Too old for this Codex, gone, or from another machine: Molly starts again
                        // with what it has of it.
                        self.opening = false;
                        io.emit(AgentEvent::ResumeLost {
                            prompts: self.queue.drain(..).map(|(_, prompt, _)| prompt).collect(),
                        });
                        return;
                    }
                    // The next prompt tries again.
                    self.opening = false;
                    self.fail_queue(io, &format!("Codex couldn’t start a conversation: {e}"));
                    return;
                }
                self.opening = false;
                self.used = resumed;
                self.copy = false;
                if let Some(tid) = thread_id {
                    self.thread = Some(tid.to_owned());
                    io.emit(AgentEvent::Session(tid.to_owned()));
                }
                io.emit(AgentEvent::Commands(builtin_commands()));
                self.request(io, "skills/list", json!({ "cwds": [self.cwd] }), Pending::Skills);
                self.start_queued(io);
            }
            Pending::TurnStart => {
                if let Some(e) = error {
                    self.interrupt_when_started = false;
                    self.end_turn(io, Some(e), false);
                    return;
                }
                if let Some(tid) = result["turn"]["id"].as_str() {
                    self.turn = Some(tid.to_owned());
                    if std::mem::take(&mut self.interrupt_when_started) {
                        self.interrupt(io);
                    }
                }
            }
            Pending::Skills => {
                let found = skill_list(result);
                if !found.is_empty() {
                    let mut commands = builtin_commands();
                    commands.extend(found.iter().map(|(c, _)| c.clone()));
                    io.emit(AgentEvent::Commands(commands));
                    self.skills = found.into_iter().map(|(c, path)| (c.name, path)).collect();
                }
            }
            Pending::Goal { runs, show } => {
                if let Some(e) = error {
                    self.end_turn(io, Some(e), false);
                    return;
                }
                let goal = &result["goal"];
                let status = goal["status"].as_str().map(str::to_owned);
                // The notification may have said it first; asking to see the goal always shows.
                if show || status != self.goal_status {
                    io.emit(AgentEvent::Notice {
                        text: if goal.is_null() {
                            "No goal is set. Start one with /goal and what you want done.".into()
                        } else {
                            goal_line(goal)
                        },
                        error: false,
                    });
                }
                self.goal_status = status;
                // A goal that is working starts its own turn (`turn/started` follows); any
                // other answer ends this request.
                if !(runs && self.goal_status.as_deref() == Some("active")) {
                    self.end_turn(io, None, false);
                }
            }
            Pending::Steer { seq, prompt, cfg } => {
                if error.is_some() {
                    // The turn ended before the follow-up landed: run it as its own turn.
                    if self.turn_open {
                        self.queue.push_front((seq, prompt, cfg));
                    } else {
                        self.start_turn(io, prompt, cfg);
                    }
                }
            }
            Pending::Models => {
                for m in result["data"].as_array().into_iter().flatten() {
                    let Some(option) = model_option(m) else { continue };
                    self.efforts.insert(option.id.clone(), option.efforts.clone());
                    if option.provider_default {
                        self.default_model = Some(option.id.clone());
                    }
                    if !m["hidden"].as_bool().unwrap_or(false) {
                        self.listed.push(option);
                    }
                }
                if let Some(cursor) = result["nextCursor"].as_str().filter(|c| !c.is_empty() && error.is_none()) {
                    self.request(io, "model/list", json!({ "cursor": cursor }), Pending::Models);
                    return;
                }
                if !self.listed.is_empty() {
                    io.emit(AgentEvent::Models { models: std::mem::take(&mut self.listed) });
                }
                self.models_ready = true;
                self.start_queued(io);
            }
            Pending::Interrupt => {
                if let Some(why) = error {
                    io.emit(AgentEvent::StopFailed { why });
                }
            }
            Pending::Other => {
                if let Some(e) = error {
                    io.emit(AgentEvent::Notice { text: e, error: true });
                }
            }
        }
    }

    fn interrupt(&mut self, io: &Io) {
        if let (Some(thread), Some(turn)) = (self.thread.clone(), self.turn.clone()) {
            self.request(io, "turn/interrupt", json!({ "threadId": thread, "turnId": turn }), Pending::Interrupt);
        } else {
            self.interrupt_when_started = true;
        }
    }

    fn on_server_request(&mut self, id: &Value, method: &str, p: &Value, io: &Io) {
        let key = format!("codex-{}-{}", self.nonce, id);
        match method {
            "item/commandExecution/requestApproval" => {
                let command = p["command"].as_str().map(clean_command).unwrap_or_default();
                let mut detail = command.clone();
                // Codex remembers the command as it stands, or the site when that's what it asks for.
                let mut always = "this exact command, in this chat".to_owned();
                if let Some(host) = p["networkApprovalContext"]["host"].as_str() {
                    let protocol = p["networkApprovalContext"]["protocol"].as_str().unwrap_or("network");
                    detail.push_str(&format!("\n\nConnects to {host} ({protocol})"));
                    always = format!("connecting to {host}, in this chat");
                }
                let (mut tool, mut summary) = ("Shell", super::first_line(&command));
                let mut once = ApprovalOption::new("accept", "", OptionKind::AllowOnce);
                if let Some(folder) = p["cwd"].as_str().filter(|f| Path::new(f) != Path::new(&self.cwd)) {
                    match Path::new(folder).strip_prefix(&self.cwd) {
                        Ok(inside) if !self.cwd.is_empty() => once.rule = Some(format!("in {}", inside.display())),
                        _ => (tool, summary) = (super::acp::OUTSIDE_COMMAND, folder.to_owned()),
                    }
                }
                let detail = with_reason(detail, p);
                io.emit(AgentEvent::Approval {
                    request_id: key.clone(),
                    tool: tool.into(),
                    summary,
                    detail,
                    diffs: Vec::new(),
                    options: vec![
                        once,
                        ApprovalOption::always("acceptForSession", &always),
                        ApprovalOption::new("decline", "", OptionKind::RejectOnce),
                        ApprovalOption::new("cancel", "Stop the agent", OptionKind::RejectOnce),
                    ],
                });
                self.approvals.insert(key, Waiting::Decision(id.clone()));
            }
            "item/fileChange/requestApproval" => {
                let item = p["itemId"].as_str().unwrap_or("");
                let (summary, diffs) = self.changes.get(item).cloned().unwrap_or_default();
                io.emit(AgentEvent::Approval {
                    request_id: key.clone(),
                    tool: "Edit".into(),
                    summary,
                    detail: with_reason(
                        p["grantRoot"].as_str().map(|r| format!("Also allows writing in {r}")).unwrap_or_default(),
                        p,
                    ),
                    diffs,
                    options: vec![
                        ApprovalOption::new("accept", "", OptionKind::AllowOnce),
                        ApprovalOption::always("acceptForSession", "changes to the same files, in this chat"),
                        ApprovalOption::new("decline", "", OptionKind::RejectOnce),
                        ApprovalOption::new("cancel", "Stop the agent", OptionKind::RejectOnce),
                    ],
                });
                self.approvals.insert(key, Waiting::Decision(id.clone()));
            }
            "item/permissions/requestApproval" => {
                let asked = p["permissions"].clone();
                let wants = permission_wants(&asked);
                io.emit(AgentEvent::Approval {
                    request_id: key.clone(),
                    tool: "Permissions".into(),
                    summary: if wants.is_empty() { "More access".into() } else { wants.join(", ") },
                    detail: with_reason(wants.join(", "), p),
                    diffs: Vec::new(),
                    options: vec![
                        ApprovalOption::new("turn", "Allow for this turn", OptionKind::AllowOnce),
                        ApprovalOption::always("session", "this access, in this chat"),
                        ApprovalOption::new("deny", "", OptionKind::RejectOnce),
                    ],
                });
                self.approvals.insert(key, Waiting::Permissions(id.clone(), asked));
            }
            "mcpServer/elicitation/request" => {
                let url = (p["mode"] == "url").then(|| p["url"].as_str().map(str::to_owned)).flatten();
                io.emit(AgentEvent::Form {
                    request_id: key.clone(),
                    source: p["serverName"].as_str().unwrap_or("An MCP server").to_owned(),
                    message: p["message"].as_str().unwrap_or("").to_owned(),
                    fields: super::forms::form_fields(&p["requestedSchema"]),
                    url,
                });
                self.approvals.insert(key, Waiting::Form(id.clone()));
            }
            "item/tool/requestUserInput" => {
                let fields = questions(p);
                if fields.is_empty() {
                    return Self::reply(io, id, json!({ "answers": {} }));
                }
                io.emit(AgentEvent::Form {
                    request_id: key.clone(),
                    source: "Codex".into(),
                    message: String::new(),
                    fields,
                    url: None,
                });
                self.approvals.insert(key, Waiting::Questions(id.clone()));
            }
            _ => Self::reply_error(io, id, "Molly does not handle this request."),
        }
    }

    fn on_notification(&mut self, method: &str, p: &Value, io: &Io) {
        // Sub-agent threads report on their own ids; only this chat's thread drives the UI.
        if let (Some(ours), Some(theirs)) = (&self.thread, p["threadId"].as_str())
            && ours != theirs
        {
            return;
        }
        match method {
            "thread/name/updated" => {
                if let Some(name) = p["threadName"].as_str().filter(|n| !n.trim().is_empty()) {
                    io.emit(AgentEvent::Title(name.to_owned()));
                }
            }
            "warning" => {
                if let Some(m) = p["message"].as_str() {
                    io.emit(AgentEvent::Notice { text: m.to_owned(), error: false });
                }
            }
            "model/rerouted" => io.emit(AgentEvent::Notice {
                text: format!(
                    "Codex switched this turn from {} to {}.",
                    p["fromModel"].as_str().unwrap_or("the chosen model"),
                    p["toModel"].as_str().unwrap_or("another model")
                ),
                error: false,
            }),
            "serverRequest/resolved" => {
                // Codex settled a request itself (the turn moved on): retire its card.
                let key = format!("codex-{}-{}", self.nonce, p["requestId"]);
                if self.approvals.remove(&key).is_some() {
                    io.emit(AgentEvent::ApprovalGone { request_id: key });
                }
            }
            // A goal keeps Codex going, turn after turn, without a message from Molly.
            "thread/goal/updated" => {
                let goal = &p["goal"];
                let status = goal["status"].as_str().map(str::to_owned);
                if status != self.goal_status {
                    // A finished or paused goal Codex restores with the thread isn't news.
                    let restored = self.goal_status.is_none() && status.as_deref() != Some("active");
                    self.goal_status = status;
                    if !restored {
                        io.emit(AgentEvent::Notice { text: goal_line(goal), error: false });
                    }
                }
            }
            "thread/goal/cleared" => self.goal_status = None,
            "turn/started" => {
                if !self.turn_open && !self.stopping {
                    self.turn_open = true;
                    io.emit(AgentEvent::Working);
                }
                if let Some(id) = p["turn"]["id"].as_str() {
                    self.turn = Some(id.to_owned());
                    if std::mem::take(&mut self.interrupt_when_started) {
                        self.interrupt(io);
                    }
                }
            }
            "item/agentMessage/delta" => {
                if let Some(d) = p["delta"].as_str() {
                    io.emit(AgentEvent::TextDelta(d.to_owned()));
                }
            }
            "item/reasoning/summaryTextDelta" => {
                if let Some(d) = p["delta"].as_str() {
                    io.emit(AgentEvent::ThoughtDelta(d.to_owned()));
                }
            }
            "item/reasoning/summaryPartAdded" => io.emit(AgentEvent::ThoughtDelta("\n\n".into())),
            "item/started" => self.on_item(&p["item"], false, io),
            "item/completed" => self.on_item(&p["item"], true, io),
            "item/commandExecution/outputDelta" | "item/fileChange/outputDelta" => {
                if let (Some(id), Some(d)) = (p["itemId"].as_str(), p["delta"].as_str()) {
                    io.emit(AgentEvent::Tool(ToolPatch { append: Some(d.to_owned()), ..ToolPatch::id(id.to_owned()) }));
                }
            }
            "turn/plan/updated" => {
                let entries = p["plan"]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .map(|s| PlanEntry {
                        content: s["step"].as_str().unwrap_or("").to_owned(),
                        status: match s["status"].as_str() {
                            Some("completed") => PlanStatus::Completed,
                            Some("inProgress") => PlanStatus::InProgress,
                            _ => PlanStatus::Pending,
                        },
                    })
                    .collect();
                io.emit(AgentEvent::Plan(entries));
            }
            "thread/tokenUsage/updated" => {
                let u = &p["tokenUsage"];
                io.emit(AgentEvent::Usage(Usage {
                    used: u["last"]["totalTokens"].as_u64().unwrap_or(0),
                    size: u["modelContextWindow"].as_u64().unwrap_or(0),
                    cost: None,
                }));
                if let Some(split) = crate::context_card::codex(u) {
                    io.emit(AgentEvent::Context(split));
                }
            }
            "thread/compacted" => self.note_compaction(io),
            "account/rateLimits/updated" => self.note_rate_limits(&p["rateLimits"]),
            // Codex retries on its own (a dropped stream, an overloaded or limited service):
            // say so beside the working indicator so the turn doesn't look stuck.
            "error" if p["willRetry"].as_bool().unwrap_or(false) => {
                let msg = p["error"]["message"].as_str().map(str::trim).filter(|m| !m.is_empty());
                let line = match msg {
                    Some(m) => format!("Codex is retrying: {}", m.trim_end_matches('.')),
                    None => "Codex is retrying".to_owned(),
                };
                io.emit(AgentEvent::Status(Some(line)));
            }
            "error" if usage_limit(&p["error"]) => self.report_limit(io),
            "error" => {
                let msg = p["error"]["message"].as_str().unwrap_or("Codex didn’t say what went wrong.");
                io.emit(AgentEvent::Notice { text: msg.to_owned(), error: true });
            }
            "turn/completed" => {
                let turn = &p["turn"];
                let status = turn["status"].as_str().unwrap_or("completed");
                if status == "failed" && usage_limit(&turn["error"]) {
                    self.report_limit(io);
                }
                let error = (status == "failed" && !self.limited).then(|| {
                    turn["error"]["message"]
                        .as_str()
                        .unwrap_or("Codex stopped with an error and didn’t say why.")
                        .to_owned()
                });
                self.end_turn(io, error, status == "interrupted");
            }
            _ => {}
        }
    }

    /// Codex reports compaction twice (a notification and an item): say it once per turn.
    fn note_compaction(&mut self, io: &Io) {
        if !std::mem::replace(&mut self.compacted, true) {
            io.emit(AgentEvent::Notice {
                text: "Codex compacted the conversation to free up context.".into(),
                error: false,
            });
        }
    }

    fn on_item(&mut self, item: &Value, done: bool, io: &Io) {
        let id = item["id"].as_str().unwrap_or("").to_owned();
        let finished = |ok: bool| Some(if ok { ToolState::Done } else { ToolState::Failed });
        match item["type"].as_str().unwrap_or("") {
            "agentMessage" if done => {
                let text = item["text"].as_str().unwrap_or("");
                if !text.trim().is_empty() {
                    io.emit(AgentEvent::Text(text.to_owned()));
                }
            }
            "plan" if done => {
                if let Some(text) = item["text"].as_str().filter(|t| !t.trim().is_empty()) {
                    io.emit(AgentEvent::Text(text.to_owned()));
                }
            }
            "reasoning" if done => {
                let parts: Vec<String> = item["summary"]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .filter_map(|s| s.as_str().or_else(|| s["text"].as_str()).map(str::to_owned))
                    .collect();
                io.emit(AgentEvent::Thought(parts.join("\n\n")));
            }
            "commandExecution" => {
                let command = clean_command(item["command"].as_str().unwrap_or(""));
                let mut patch = ToolPatch::start(id, "Shell".into(), super::first_line(&command));
                if done {
                    let ok = item["status"] == "completed" && item["exitCode"].as_i64().unwrap_or(0) == 0;
                    patch.state = finished(ok);
                    patch.output = item["aggregatedOutput"].as_str().map(str::to_owned);
                }
                io.emit(AgentEvent::Tool(patch));
            }
            "fileChange" => {
                let diffs: Vec<FileDiff> = item["changes"]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .map(|c| {
                        let path = super::relative(c["path"].as_str().unwrap_or(""), &self.cwd);
                        let body = c["diff"].as_str().unwrap_or("");
                        let is_patch = body.lines().any(|l| l.starts_with("@@"));
                        if c["kind"]["type"] == "add" && !is_patch {
                            diff::file_diff(&path, "", body)
                        } else {
                            diff::from_unified(&path, body)
                        }
                    })
                    .collect();
                let summary = diffs.iter().map(|d| d.path.clone()).collect::<Vec<_>>().join(", ");
                self.changes.insert(id.clone(), (summary.clone(), diffs.clone()));
                let mut patch = ToolPatch::start(id, "Edit".into(), summary);
                patch.diffs = diffs;
                if done {
                    patch.state = finished(item["status"] == "completed");
                }
                io.emit(AgentEvent::Tool(patch));
            }
            "mcpToolCall" => {
                let name = format!(
                    "{} · {}",
                    item["server"].as_str().unwrap_or("MCP"),
                    item["tool"].as_str().unwrap_or("tool")
                );
                let args = &item["arguments"];
                let summary = args
                    .as_object()
                    .and_then(|o| o.values().find_map(|v| v.as_str()))
                    .map(super::first_line)
                    .unwrap_or_default();
                let mut patch = ToolPatch::start(id, name, summary);
                if done {
                    let failed = !item["error"].is_null();
                    patch.state = finished(!failed && item["status"] != "failed");
                    patch.output = Some(if failed {
                        item["error"]["message"].as_str().unwrap_or("").to_owned()
                    } else {
                        mcp_text(&item["result"])
                    });
                }
                io.emit(AgentEvent::Tool(patch));
            }
            "webSearch" => {
                let mut patch =
                    ToolPatch::start(id, "Web search".into(), item["query"].as_str().unwrap_or("").to_owned());
                if done {
                    patch.state = finished(true);
                }
                io.emit(AgentEvent::Tool(patch));
            }
            "imageView" => {
                let path = super::relative(item["path"].as_str().unwrap_or(""), &self.cwd);
                let mut patch = ToolPatch::start(id, "View image".into(), path);
                patch.state = finished(true);
                io.emit(AgentEvent::Tool(patch));
            }
            "contextCompaction" if done => self.note_compaction(io),
            "dynamicToolCall" => {
                let name = item["tool"].as_str().unwrap_or("Tool").to_owned();
                let summary = item["arguments"]
                    .as_object()
                    .and_then(|o| o.values().find_map(|v| v.as_str()))
                    .map(super::first_line)
                    .unwrap_or_default();
                let mut patch = ToolPatch::start(id, name, summary);
                if done {
                    patch.state = finished(item["success"].as_bool().unwrap_or(item["status"] == "completed"));
                    patch.output = Some(
                        item["contentItems"]
                            .as_array()
                            .into_iter()
                            .flatten()
                            .filter_map(|c| c["text"].as_str())
                            .collect::<Vec<_>>()
                            .join("\n"),
                    );
                }
                io.emit(AgentEvent::Tool(patch));
            }
            "collabAgentToolCall" => {
                let summary = item["prompt"].as_str().map(super::first_line).unwrap_or_default();
                let mut patch = ToolPatch::start(id, "Sub-agent".into(), summary);
                if done {
                    patch.state = finished(item["status"] != "failed");
                }
                io.emit(AgentEvent::Tool(patch));
            }
            "imageGeneration" => {
                let summary = item["revisedPrompt"].as_str().map(super::first_line).unwrap_or_default();
                let mut patch = ToolPatch::start(id, "Generate image".into(), summary);
                if done {
                    let ok = item["status"] != "failed" && item["failure"].is_null();
                    patch.state = finished(ok);
                    if let Some(path) = item["savedPath"].as_str() {
                        patch.output = Some(format!("Saved to {}", super::relative(path, &self.cwd)));
                    }
                }
                io.emit(AgentEvent::Tool(patch));
            }
            "enteredReviewMode" if done => {
                io.emit(AgentEvent::Notice { text: "Codex started a review.".into(), error: false })
            }
            "exitedReviewMode" if done => {
                if let Some(review) = item["review"].as_str().filter(|r| !r.trim().is_empty()) {
                    io.emit(AgentEvent::Text(review.to_owned()));
                }
            }
            _ => {}
        }
    }
}

/// A prompt as Codex user input: the text (and any non-picture files by path), then each picture
/// as a local image Codex reads itself.
fn input(prompt: &Prompt, plan: bool, skills: &[(String, String)]) -> Value {
    let images: Vec<&crate::thread::Attachment> = prompt.files.iter().filter(|f| f.image.is_some()).collect();
    let mut text = super::prompt_text(prompt, &images);
    // `/name …` for a skill Codex lists goes as its own `skill` input, which makes Codex load
    // the skill; the words after the name stay the message.
    let skill = text.strip_prefix('/').and_then(|rest| {
        let (name, rest) = rest.split_once(char::is_whitespace).unwrap_or((rest, ""));
        let (name, path) = skills.iter().find(|(n, _)| n == name)?;
        Some((name.clone(), path.clone(), rest.trim().to_owned()))
    });
    if let Some((name, _, rest)) = &skill {
        text = if rest.is_empty() { format!("Use the “{name}” skill.") } else { rest.clone() };
    }
    let text = if plan { format!("{PLAN_PREFIX}{text}") } else { text };
    let mut items = vec![json!({ "type": "text", "text": text })];
    items.extend(images.iter().map(|f| json!({ "type": "localImage", "path": f.path })));
    if let Some((name, path, _)) = skill {
        items.push(json!({ "type": "skill", "name": name, "path": path }));
    }
    Value::Array(items)
}

fn mcp_text(result: &Value) -> String {
    result["content"].as_array().into_iter().flatten().filter_map(|c| c["text"].as_str()).collect::<Vec<_>>().join("\n")
}

impl Driver for Codex {
    fn start(&mut self, io: &mut Io) {
        self.request(
            io,
            "initialize",
            json!({
                "clientInfo": { "name": "molly", "title": "Molly", "version": env!("CARGO_PKG_VERSION") },
                "capabilities": {
                    "experimentalApi": false,
                    "optOutNotificationMethods": ["turn/moderationMetadata"],
                },
            }),
            Pending::Initialize,
        );
    }

    fn command(&mut self, cmd: Cmd, io: &mut Io) {
        match cmd {
            Cmd::Prompt { seq, prompt, cfg } => {
                self.seq = seq;
                if let Some(why) = self.failed.clone() {
                    // A prompt that reached this process before Molly ended it.
                    io.emit(AgentEvent::StartFailed { why });
                    return;
                }
                // Codex takes follow-ups into the running turn.
                let steer = match (&self.thread, &self.turn) {
                    (Some(thread), Some(turn)) if self.turn_open && !self.stopping && !is_compact(&prompt) => {
                        Some((thread.clone(), turn.clone()))
                    }
                    _ => None,
                };
                if let Some((thread, turn)) = steer {
                    let params = json!({
                        "threadId": thread,
                        "expectedTurnId": turn,
                        "input": input(&prompt, false, &self.skills),
                    });
                    self.request(io, "turn/steer", params, Pending::Steer { seq, prompt, cfg });
                } else if self.thread.is_some() && !self.turn_open && self.models_ready {
                    self.start_turn(io, prompt, cfg);
                } else {
                    self.queue.push_back((seq, prompt, cfg));
                    if self.thread.is_none()
                        && !self.opening
                        && !self.pending.values().any(|p| matches!(p, Pending::Initialize))
                    {
                        // An earlier thread/start failed: try again for this prompt.
                        let resume = self.resume.clone();
                        self.open_thread(io, resume);
                    }
                }
            }
            Cmd::Cancel => {
                let queued = !self.queue.is_empty();
                self.queue.clear();
                if self.turn_open {
                    self.stopping = true;
                    self.interrupt(io);
                } else if queued {
                    // Nothing started yet (the thread is still opening).
                    io.emit(AgentEvent::TurnDone { error: None, stopped: true });
                    io.emit(AgentEvent::Idle { through: self.seq });
                }
                // Open approvals die with the turn.
                for (_, w) in self.approvals.drain() {
                    match w {
                        Waiting::Decision(id) => Self::reply(io, &id, json!({ "decision": "cancel" })),
                        Waiting::Permissions(id, _) => Self::reply(io, &id, json!({ "permissions": {} })),
                        Waiting::Form(id) => Self::reply(io, &id, json!({ "action": "cancel", "content": null })),
                        Waiting::Questions(id) => Self::reply(io, &id, json!({ "answers": {} })),
                    }
                }
            }
            Cmd::Form { request_id, reply } => match self.approvals.remove(&request_id) {
                Some(Waiting::Form(id)) => Self::reply(io, &id, reply),
                Some(Waiting::Questions(id)) => {
                    // Skipped questions go back without an answer.
                    let answers: serde_json::Map<_, _> = reply["content"]
                        .as_object()
                        .into_iter()
                        .flatten()
                        .map(|(question, answer)| (question.clone(), json!({ "answers": [answer] })))
                        .collect();
                    Self::reply(io, &id, json!({ "answers": answers }));
                }
                Some(other) => {
                    self.approvals.insert(request_id, other);
                }
                None => {}
            },
            Cmd::Answer { request_id, option_id } => match self.approvals.remove(&request_id) {
                Some(Waiting::Decision(id)) => Self::reply(io, &id, json!({ "decision": option_id })),
                Some(Waiting::Permissions(id, asked)) => {
                    let result = if option_id == "deny" {
                        json!({ "permissions": {} })
                    } else {
                        json!({ "permissions": asked, "scope": option_id })
                    };
                    Self::reply(io, &id, result);
                }
                Some(form @ (Waiting::Form(_) | Waiting::Questions(_))) => {
                    self.approvals.insert(request_id, form);
                }
                None => {}
            },
            Cmd::Context
            | Cmd::SetControl { .. }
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
        let method = v["method"].as_str();
        match (v.get("id"), method) {
            (Some(id), Some(m)) => {
                let (id, m) = (id.clone(), m.to_owned());
                self.on_server_request(&id, &m, &v["params"], io);
            }
            (Some(id), None) => {
                if let Some(n) = id.as_u64() {
                    self.on_response(n, &v, io);
                }
            }
            (None, Some(m)) => {
                let m = m.to_owned();
                self.on_notification(&m, &v["params"], io);
            }
            (None, None) => {}
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_thread_without_an_id_fails_the_queued_prompt() {
        let cfg = SpawnConfig {
            turn: TurnConfig::default(),
            cwd: String::new(),
            resume: None,
            copy: false,
            mcp: Vec::new(),
            codex: Default::default(),
            saved_controls: Vec::new(),
        };
        let mut driver = Codex::new(&cfg);
        let (mut io, events) = Io::for_test();
        driver.start(&mut io);
        driver.command(Cmd::Prompt { seq: 1, prompt: Prompt::new("hello", Vec::new()), cfg: cfg.turn }, &mut io);
        driver.line(r#"{"id":1,"result":{}}"#, &mut io);
        driver.line(r#"{"id":2,"result":{"data":[]}}"#, &mut io);
        driver.line(r#"{"id":3,"result":{"thread":{}}}"#, &mut io);
        let events: Vec<_> = events.try_iter().map(|m| m.event).collect();
        assert!(events.iter().any(|e| matches!(e, AgentEvent::TurnDone { error: Some(why), stopped: false } if why.contains("didn’t say why"))), "{events:?}");
        assert!(events.contains(&AgentEvent::Idle { through: 1 }));
    }

    fn card(method: &str, params: Value) -> (String, String) {
        let cfg = SpawnConfig {
            turn: TurnConfig::default(),
            cwd: String::new(),
            resume: None,
            copy: false,
            mcp: Vec::new(),
            codex: Default::default(),
            saved_controls: Vec::new(),
        };
        let mut driver = Codex::new(&cfg);
        let (mut io, events) = Io::for_test();
        driver.line(&json!({ "id": 7, "method": method, "params": params }).to_string(), &mut io);
        events
            .try_iter()
            .find_map(|m| match m.event {
                AgentEvent::Approval { summary, detail, .. } => Some((summary, detail)),
                _ => None,
            })
            .expect("a card")
    }

    #[test]
    fn always_says_what_codex_remembers() {
        let rule = |params: Value| {
            let cfg = SpawnConfig {
                turn: TurnConfig::default(),
                cwd: String::new(),
                resume: None,
                copy: false,
                mcp: Vec::new(),
                codex: Default::default(),
                saved_controls: Vec::new(),
            };
            let mut driver = Codex::new(&cfg);
            let (mut io, events) = Io::for_test();
            driver.line(
                &json!({ "id": 7, "method": "item/commandExecution/requestApproval", "params": params }).to_string(),
                &mut io,
            );
            events
                .try_iter()
                .find_map(|m| match m.event {
                    AgentEvent::Approval { options, .. } => options[1].rule.clone(),
                    _ => None,
                })
                .expect("a card")
        };
        assert_eq!(rule(json!({ "command": "rm -rf dist && npm test" })), "this exact command, in this chat");
        assert_eq!(
            rule(
                json!({ "command": "curl x", "networkApprovalContext": { "host": "example.test", "protocol": "https" } })
            ),
            "connecting to example.test, in this chat"
        );
    }

    #[test]
    fn a_permissions_card_names_everything_it_would_grant() {
        let (summary, detail) = card(
            "item/permissions/requestApproval",
            json!({
                "reason": "To install a package",
                "permissions": { "network": { "enabled": true }, "fileSystem": { "entries": [
                    { "access": "read", "path": { "type": "path", "path": "/etc" } },
                    { "access": "write", "path": { "type": "special", "value": { "kind": "root" } } },
                    { "access": "write", "path": { "type": "special", "value": { "kind": "project_roots", "subpath": ".git" } } },
                    { "access": "write", "path": { "type": "special", "value": { "kind": "unknown", "path": "$NEW" } } },
                    { "access": "write", "path": { "type": "future", "where": "/somewhere" } },
                ] } },
            }),
        );
        for want in [
            "network access",
            "read /etc",
            "write the whole disk",
            "write the project folder (.git)",
            "write $NEW",
            "/somewhere",
        ] {
            assert!(detail.contains(want), "{want}: {detail}");
        }
        assert!(detail.contains("To install a package"), "{detail}");
        assert!(summary.contains("whole disk"), "{summary}");
    }

    #[test]
    fn command_and_edit_cards_name_the_host_and_folder_they_open() {
        let (_, detail) = card(
            "item/commandExecution/requestApproval",
            json!({
                "command": "curl x", "networkApprovalContext": { "host": "example.test", "protocol": "https" },
            }),
        );
        assert!(detail.contains("curl x") && detail.contains("example.test"), "{detail}");
        let (_, detail) = card("item/fileChange/requestApproval", json!({ "itemId": "i", "grantRoot": "/shared" }));
        assert!(detail.contains("/shared"), "{detail}");
    }

    #[test]
    fn a_command_card_names_the_folder_when_it_isnt_the_chats() {
        let cfg = SpawnConfig {
            turn: TurnConfig::default(),
            cwd: "/w/app".into(),
            resume: None,
            copy: false,
            mcp: Vec::new(),
            codex: Default::default(),
            saved_controls: Vec::new(),
        };
        for (folder, card) in [
            (json!(null), ("Shell", "make clean", "make clean")),
            (json!("/w/app/"), ("Shell", "make clean", "make clean")),
            (json!("/w/app/web"), ("Shell", "make clean", "make clean in web")),
            (json!("/w/application"), (super::super::acp::OUTSIDE_COMMAND, "/w/application", "make clean")),
        ] {
            let mut driver = Codex::new(&cfg);
            let (mut io, events) = Io::for_test();
            let params = json!({ "command": "make clean", "cwd": folder });
            let asked = json!({ "id": 7, "method": "item/commandExecution/requestApproval", "params": params });
            driver.line(&asked.to_string(), &mut io);
            let Some(AgentEvent::Approval { tool, summary, mut detail, options, .. }) =
                events.try_iter().next().map(|m| m.event)
            else {
                panic!("a card")
            };
            options[0].rule.iter().for_each(|place| detail.push_str(&format!(" {place}")));
            assert_eq!((tool.as_str(), summary.as_str(), detail.as_str()), card);
        }
    }

    #[test]
    fn codex_hears_the_answers_to_its_questions() {
        let cfg = SpawnConfig {
            turn: TurnConfig::default(),
            cwd: String::new(),
            resume: None,
            copy: false,
            mcp: Vec::new(),
            codex: Default::default(),
            saved_controls: Vec::new(),
        };
        for (reply, answers) in [
            (
                json!({ "action": "accept", "content": { "db": "Postgres", "why": "It's there" } }),
                json!({ "db": { "answers": ["Postgres"] }, "why": { "answers": ["It's there"] } }),
            ),
            (json!({ "action": "decline" }), json!({})),
        ] {
            let mut driver = Codex::new(&cfg);
            let (mut io, sent, events) = Io::for_test_wire();
            driver.line(&json!({ "id": 7, "method": "item/tool/requestUserInput", "params": { "threadId": "t", "turnId": "u", "itemId": "i", "isBlocking": true, "questions": [
                { "id": "db", "header": "Data", "question": "Which database?", "isOther": true, "isSecret": false, "options": [{ "label": "Postgres", "description": "Already here" }] },
                { "id": "why", "header": "Why", "question": "Why?", "isOther": false, "isSecret": false, "options": null },
            ] } }).to_string(), &mut io);
            let Some(AgentEvent::Form { request_id, fields, .. }) = events.try_iter().next().map(|m| m.event) else {
                panic!("no questions")
            };
            assert!(
                fields.iter().all(|f| f.open)
                    && matches!(&fields[0].kind, FieldKind::Choice { options } if options[0].description == "Already here")
            );
            driver.command(Cmd::Form { request_id, reply }, &mut io);
            let wire: Value = serde_json::from_str(&sent.try_iter().last().unwrap()).unwrap();
            assert_eq!((&wire["id"], &wire["result"]["answers"]), (&json!(7), &answers));
        }
    }

    /// Codex counts some models apart. A full limit of theirs says nothing about this turn's.
    #[test]
    fn the_reset_is_the_one_of_the_limit_that_was_met() {
        let cfg = SpawnConfig {
            turn: TurnConfig::default(),
            cwd: String::new(),
            resume: None,
            copy: false,
            mcp: Vec::new(),
            codex: Default::default(),
            saved_controls: Vec::new(),
        };
        let mut driver = Codex::new(&cfg);
        let (mut io, events) = Io::for_test();
        for (id, reset) in [("codex_other", 1_797_000_000u64), ("codex", 1_796_830_800)] {
            let limits = json!({"limitId":id,"primary":{"usedPercent":100,"windowDurationMins":300,"resetsAt":reset}});
            driver.line(
                &json!({"method":"account/rateLimits/updated","params":{"rateLimits":limits}}).to_string(),
                &mut io,
            );
        }
        driver.line(&json!({"method":"error","params":{"error":{"message":"You've hit your usage limit.","codexErrorInfo":"usageLimitExceeded"},"willRetry":false}}).to_string(), &mut io);
        let events: Vec<_> = events.try_iter().map(|m| m.event).collect();
        assert!(events.contains(&AgentEvent::Limit { resets_at: Some(1_796_830_800) }), "{events:?}");
    }
}
