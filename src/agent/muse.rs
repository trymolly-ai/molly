//! Muse Session Protocol over the CLI's JSON-RPC stdio transport.

use super::{
    AgentEvent as Event, SpawnConfig, ToolPatch,
    conn::{Cmd, Driver, Io},
    models::ModelOption,
};
use crate::state::Permission;
use crate::thread::{ApprovalOption, FieldKind, FieldOption, FormField, OptionKind, Prompt, ToolState};
use serde_json::{Value, json};
use std::{
    collections::{HashMap, VecDeque},
    path::Path,
    process::Command,
};
use uuid::Uuid;

/// Who runs a model when Muse doesn't say.
const PROVIDER: &str = "meta";

/// Required by the Muse session protocol's `turn/start`.
pub(super) const EFFORTS: &[&str] = &["none", "minimal", "low", "medium", "high", "xhigh", "max", "ultra"];

pub fn command(bin: &Path, cfg: &SpawnConfig) -> Command {
    let mut cmd = crate::desktop::command(bin);
    cmd.current_dir(&cfg.cwd).arg("serve");
    if cfg.turn.plan {
        cmd.args(["--disable-shell", "--disable-write"]);
    }
    cmd
}

/// The models in a `model/list` answer. Muse routes a model by its provider too, so an id
/// carries both.
pub fn catalog(result: &Value) -> Vec<ModelOption> {
    result["models"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|m| {
            let id = m["modelId"].as_str().filter(|id| !id.is_empty())?;
            let provider = m["providerId"].as_str().filter(|p| !p.is_empty() && !p.contains('/')).unwrap_or(PROVIDER);
            // An older Muse doesn't say which levels a model takes: offer the protocol's.
            let efforts = match m["variants"].as_array() {
                Some(levels) => levels.iter().filter_map(Value::as_str).filter(|l| EFFORTS.contains(l)).map(str::to_owned).collect(),
                None => super::models::provider_efforts("muse"),
            };
            Some(ModelOption {
                id: format!("muse:{provider}/{id}"),
                name: m["displayLabel"].as_str().filter(|n| !n.is_empty()).unwrap_or(id).to_owned(),
                provider: "muse",
                provider_default: m["isDefault"] == true,
                efforts,
                default_effort: m["defaultReasoningEffort"].as_str().map(str::to_owned),
                ..Default::default()
            })
        })
        .collect()
}

/// A model id's provider and its name there; an id without a provider is Meta's.
fn split_id(id: &str) -> (&str, &str) {
    id.strip_prefix("muse:").and_then(|id| id.split_once('/')).unwrap_or((PROVIDER, id))
}

pub struct Muse {
    cfg: SpawnConfig,
    session: String,
    turn: Option<String>,
    ready: bool,
    stopping: bool,
    seq: u64,
    queue: VecDeque<Prompt>,
    pending: HashMap<String, &'static str>,
    approvals: HashMap<String, Value>,
    questions: HashMap<String, Value>,
    items: HashMap<String, (String, u64)>,
}

impl Muse {
    pub fn new(cfg: &SpawnConfig) -> Self {
        Self {
            cfg: cfg.clone(),
            session: cfg.resume.clone().unwrap_or_else(|| Uuid::now_v7().to_string()),
            turn: None,
            ready: false,
            stopping: false,
            seq: 0,
            queue: VecDeque::new(),
            pending: HashMap::new(),
            approvals: HashMap::new(),
            questions: HashMap::new(),
            items: HashMap::new(),
        }
    }

    fn request(&mut self, io: &Io, method: &'static str, mut params: Value) {
        let id = Uuid::now_v7().to_string();
        if method != "initialize" {
            params["commandId"] = json!(id);
            params["sessionId"] = json!(self.session);
        }
        if method == "turn/start" {
            self.turn = Some(id.clone());
        }
        self.pending.insert(id.clone(), method);
        io.send(&json!({"jsonrpc":"2.0","id":id,"method":method,"params":params}));
    }

    fn pump(&mut self, io: &Io) {
        if !self.ready || self.turn.is_some() {
            return;
        }
        let Some(prompt) = self.queue.pop_front() else { return };
        let mut text = super::prompt_text(&prompt, &[]);
        if self.cfg.turn.plan {
            text = format!("Propose a plan without modifying files.\n\n{text}");
        }
        let mut params = json!({"input":[{"type":"text","text":text}],"ifBusy":"queue"});
        let effort = self.cfg.turn.effort.as_str();
        if EFFORTS.contains(&effort) {
            params["reasoningEffort"] = json!(effort);
        }
        self.request(io, "turn/start", params);
    }

    fn end(&mut self, io: &Io, error: Option<String>, cancelled: bool) {
        self.turn = None;
        self.items.clear();
        self.approvals.clear();
        self.questions.clear();
        let stopped = cancelled || self.stopping;
        self.stopping = false;
        if stopped || error.is_some() {
            self.queue.clear();
        }
        io.emit(Event::TurnDone { error, stopped });
        if self.queue.is_empty() {
            io.emit(Event::Idle { through: self.seq });
        } else {
            self.pump(io);
        }
    }

    fn response(&mut self, v: &Value, io: &Io) {
        let Some(id) = v["id"].as_str() else { return };
        let Some(method) = self.pending.remove(id) else { return };
        if !v["error"].is_null() {
            let why = v["error"]["message"]
                .as_str()
                .unwrap_or("Muse didn’t say what went wrong.")
                .to_owned();
            match method {
                "turn/start" if self.turn.as_deref() == Some(id) => self.end(io, Some(why), false),
                "turn/interrupt" => io.emit(Event::StopFailed { why }),
                "turn/start" => {}
                "session/resume" => io.emit(Event::ResumeLost { prompts: self.queue.drain(..).collect() }),
                _ => io.emit(Event::StartFailed { why }),
            }
            return;
        }
        let result = &v["result"];
        match method {
            "initialize" => {
                if result["schema"]["version"] != 1 {
                    return io.emit(Event::StartFailed {
                        why: "this version of Muse Code doesn’t work with Molly. Update Muse Code or Molly".into(),
                    });
                }
                io.send(&json!({"jsonrpc":"2.0","method":"initialized"}));
                let access = if self.cfg.turn.plan {
                    Permission::Supervised
                } else {
                    self.cfg.turn.permission
                };
                let profile = match access {
                    Permission::Supervised | Permission::Auto => ":ask-me",
                    Permission::AcceptEdits => ":auto-review",
                    Permission::FullAccess => ":unrestricted",
                };
                if self.cfg.resume.is_some() {
                    self.request(io, "session/resume", json!({"excludeItems":true,"permissionProfile":profile}));
                } else {
                    let mut params = json!({"workspaceRoot":self.cfg.cwd,"providerId":PROVIDER,"permissionProfile":profile,
                        "approvalMode":if access == Permission::FullAccess { "allowAll" } else { "promptUnmatched" }});
                    if let Some((provider, model)) = self.cfg.turn.model.as_deref().map(split_id) {
                        params["providerId"] = json!(provider);
                        params["modelId"] = json!(model);
                    }
                    self.request(io, "session/start", params);
                }
            }
            "session/start" | "session/resume" => {
                if result["session"]["sessionId"] != self.session || !result["session"]["activeTurnId"].is_null() {
                    return io.emit(Event::StartFailed {
                        why: "it didn’t open this chat’s conversation".into(),
                    });
                }
                io.emit(Event::Session(self.session.clone()));
                if method == "session/resume"
                    && let Some((provider, model)) = self.cfg.turn.model.as_deref().map(split_id)
                    && (result["session"]["modelId"] != model || result["session"]["providerId"] != provider)
                {
                    let params = json!({"model":{"modelId":model,"providerId":provider}});
                    self.request(io, "session/setModel", params);
                    return;
                }
                self.ready = true;
                self.pump(io);
            }
            "session/setModel" => {
                self.ready = true;
                self.pump(io);
            }
            "turn/start" if self.turn.as_deref() == Some(id) && result["turnId"] != id => {
                io.emit(Event::StartFailed {
                    why: "it answered a different message".into(),
                });
            }
            _ => {}
        }
    }

    fn item(&mut self, item: &Value, done: bool, io: &Io) {
        let Some(id) = item["itemId"].as_str() else { return };
        let kind = item["kind"].as_str().unwrap_or_default();
        let revision = item["revision"].as_u64().unwrap_or_default();
        if self.items.get(id).is_some_and(|(_, old)| *old >= revision) {
            return;
        }
        self.items.insert(id.into(), (kind.into(), revision));
        let text = item["text"].as_str().unwrap_or_default().to_owned();
        match kind {
            "agentMessage" if done => io.emit(Event::Text(text)),
            "reasoning" if done => io.emit(Event::Thought(text)),
            "toolCall" => {
                let mut patch = ToolPatch::start(
                    id.into(),
                    item["tool"].as_str().unwrap_or("Tool").into(),
                    item["commandText"]
                        .as_str()
                        .or_else(|| item["args"].as_str())
                        .unwrap_or_default()
                        .into(),
                );
                patch.output = item["visibleOutput"]
                    .as_str()
                    .or_else(|| item["failureReason"].as_str())
                    .map(str::to_owned);
                patch.state = Some(match item["status"].as_str() {
                    Some("failed") => ToolState::Failed,
                    Some("cancelled") => ToolState::Stopped,
                    _ if done => ToolState::Done,
                    _ => ToolState::Running,
                });
                io.emit(Event::Tool(patch));
            }
            _ => {}
        }
        if done && item["truncated"] == true {
            io.emit(Event::Notice {
                text: "Muse cut this result short.".into(),
                error: false,
            });
        }
    }

    fn approval(&mut self, p: &Value, io: &Io) {
        let Some(id) = p["approvalId"].as_str() else { return };
        let options: Vec<_> = p["availableChoices"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(|c| {
                let kind = match c["decision"].as_str()? {
                    "approved" => OptionKind::AllowOnce,
                    "approvedForSession" => OptionKind::AllowAlways,
                    "denied" | "abort" => OptionKind::RejectOnce,
                    _ => return None,
                };
                Some(ApprovalOption::new(c["choiceId"].as_str()?, c["label"].as_str()?, kind))
            })
            .collect();
        if options.is_empty() {
            return self.cancel(io);
        }
        if self.approvals.insert(id.into(), p.clone()).is_some() {
            io.emit(Event::ApprovalGone { request_id: id.into() });
        }
        let subject = &p["subject"];
        io.emit(Event::Approval {
            request_id: id.into(),
            tool: p["toolName"].as_str().unwrap_or("Muse").into(),
            summary: ["command", "path", "host", "target"]
                .iter()
                .find_map(|k| subject[*k].as_str())
                .unwrap_or("Review the requested action")
                .into(),
            detail: p["rawArgs"].as_str().unwrap_or_default().into(),
            diffs: vec![],
            options,
        });
    }

    fn questions(&mut self, p: &Value, io: &Io) {
        let Some(id) = p["userInputId"].as_str() else { return };
        let fields: Vec<_> = p["questions"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(|q| {
                let options: Vec<_> = q["options"]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .filter_map(|o| {
                        let label = o["label"].as_str()?;
                        Some(FieldOption {
                            value: label.into(),
                            label: label.into(),
                            description: o["description"].as_str().unwrap_or("").into(),
                            ..FieldOption::default()
                        })
                    })
                    .collect();
                let sel = &q["selection"];
                let open = options.is_empty();
                let kind = if open {
                    FieldKind::Text {
                        format: None,
                        min_len: None,
                        max_len: Some(500),
                    }
                } else if sel["mode"] == "multiple" {
                    FieldKind::Multi {
                        options,
                        min: sel["minSelections"].as_u64().map(|v| v as u32),
                        max: sel["maxSelections"].as_u64().map(|v| v as u32),
                    }
                } else {
                    FieldKind::Choice { options }
                };
                Some(FormField {
                    key: q["id"].as_str()?.into(),
                    title: q["question"].as_str()?.into(),
                    description: String::new(),
                    kind,
                    required: true,
                    default: None,
                    secret: false,
                    open,
                })
            })
            .collect();
        if fields.is_empty() {
            return self.cancel(io);
        }
        self.questions.insert(id.into(), p.clone());
        io.emit(Event::Form {
            request_id: id.into(),
            source: "Muse Code".into(),
            message: String::new(),
            fields,
            url: None,
        });
    }

    fn cancel(&mut self, io: &Io) {
        self.stopping = true;
        self.queue.clear();
        if let Some(id) = self.turn.clone() {
            self.request(io, "turn/interrupt", json!({"turnId":id}));
        } else {
            self.end(io, None, true);
        }
    }
}

impl Driver for Muse {
    fn start(&mut self, io: &mut Io) {
        self.request(io,"initialize",json!({"clientInfo":{"name":"molly","title":"Molly","version":env!("CARGO_PKG_VERSION")},"capabilities":{"requestedCapabilities":[]}}));
    }
    fn line(&mut self, line: &str, io: &mut Io) {
        let Ok(v) = serde_json::from_str::<Value>(line) else { return };
        if v.get("id").is_some() && v.get("method").is_none() {
            return self.response(&v, io);
        }
        let p = &v["params"];
        // It can also arrive between turns.
        if v["method"] == "session/contextUsage" && p["sessionId"] == self.session {
            if let Some(usage) = crate::context_card::muse(p) {
                io.emit(Event::Usage(usage));
            }
            return;
        }
        let Some(turn) = self.turn.as_deref() else { return };
        if p["sessionId"].as_str().is_some_and(|s| s != self.session)
            || p["turnId"]
                .as_str()
                .or_else(|| p["item"]["turnId"].as_str())
                .is_some_and(|t| t != turn)
        {
            return;
        }
        let method = v["method"].as_str().unwrap_or_default();
        match method {
            "item/started" | "item/updated" | "item/completed" => self.item(&p["item"], method == "item/completed", io),
            "item/delta" => {
                let Some(id) = p["itemId"].as_str() else { return };
                let Some((kind, _)) = self.items.get(id) else { return };
                let delta = p["delta"].as_str().unwrap_or_default().to_owned();
                match kind.as_str() {
                    "agentMessage" => io.emit(Event::TextDelta(delta)),
                    "reasoning" => io.emit(Event::ThoughtDelta(delta)),
                    "toolCall" => io.emit(Event::Tool(ToolPatch {
                        append: Some(delta),
                        ..ToolPatch::id(id.into())
                    })),
                    _ => {}
                }
            }
            "approval/requested" | "approval/updated" => self.approval(p, io),
            "userInput/requested" => self.questions(p, io),
            "approval/resolved" | "userInput/settled" => {
                if let Some(id) = p["approvalId"].as_str().or_else(|| p["userInputId"].as_str()) {
                    self.approvals.remove(id);
                    self.questions.remove(id);
                    io.emit(Event::ApprovalGone { request_id: id.into() });
                }
            }
            "turn/retryScheduled" | "turn/modelRetryScheduled" => {
                io.emit(Event::Status(Some("Muse is retrying the request".into())))
            }
            "turn/completed" if p["turnId"] == turn => {
                let stopped = p["terminal"] == "cancelled";
                let error = (!stopped && p["terminal"] != "completed").then(|| {
                    p["error"]["message"]
                        .as_str()
                        .or_else(|| p["reason"].as_str())
                        .unwrap_or("Muse couldn’t finish this turn.")
                        .to_owned()
                });
                self.end(io, error, stopped);
            }
            "view/gap" => io.emit(Event::Notice {
                text: "Part of what Muse did isn’t shown here. Look over your files before you go on.".into(),
                error: true,
            }),
            _ => {}
        }
    }
    fn command(&mut self, cmd: Cmd, io: &mut Io) {
        match cmd {
            Cmd::Prompt { seq, prompt, .. } => {
                self.seq = seq;
                self.queue.push_back(prompt);
                self.pump(io);
            }
            Cmd::Cancel | Cmd::Close => self.cancel(io),
            Cmd::Answer { request_id, option_id } => {
                if let Some(p) = self.approvals.remove(&request_id) {
                    self.request(
                        io,
                        "approval/decide",
                        json!({"approvalId":request_id,"requirementId":p["currentRequirementId"],"choiceId":option_id}),
                    );
                }
            }
            Cmd::Form { request_id, reply } => {
                if let Some(p) = self.questions.remove(&request_id) {
                    if reply["action"] == "decline" {
                        self.request(io, "userInput/cancel", json!({"userInputId":request_id,"reason":"The user declined to answer."}));
                        return;
                    }
                    let answers: Vec<_> = p["questions"]
                        .as_array()
                        .into_iter()
                        .flatten()
                        .filter_map(|q| {
                            let id = q["id"].as_str()?;
                            let answer = reply["content"].get(id)?;
                            Some(if answer.is_array() {
                                json!({"questionId":id,"selectedLabels":answer})
                            } else if q["options"].as_array().is_none_or(Vec::is_empty) {
                                json!({"questionId":id,"freeText":answer})
                            } else {
                                json!({"questionId":id,"selectedLabel":answer})
                            })
                        })
                        .collect();
                    self.request(io, "userInput/answer", json!({"userInputId":request_id,"answers":answers}));
                }
            }
            _ => {}
        }
    }
}
