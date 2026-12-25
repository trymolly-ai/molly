//! Pi owns API provider configuration, model resolution, sessions and authentication.
//! RPC prompt acceptance is not completion. Retries can start even after agent_end.

use super::{
    AgentEvent as Event, SpawnConfig, ToolPatch,
    conn::{Cmd, Driver, Io},
    models::ModelOption,
};
use crate::{state::Permission, thread::ToolState};
use serde_json::{Value, json};
use std::{path::Path, process::Command};

pub fn command(bin: &Path, cfg: &SpawnConfig) -> Command {
    let mut cmd = crate::desktop::command(bin);
    cmd.current_dir(&cfg.cwd).args(["--mode", "rpc"]);
    // Pi has no per-tool approval callback. Do not grant write tools implicitly.
    if cfg.turn.permission != Permission::FullAccess || cfg.turn.plan {
        cmd.args(["--no-extensions", "--no-mcp", "--tools", "read,grep,find,ls"]);
    }
    if let Some(session) = &cfg.resume {
        cmd.args(["--session", session]);
    }
    if let Some((provider, model)) = cfg.turn.model.as_deref().and_then(split_id) {
        cmd.args(["--provider", provider, "--model", model]);
    }
    if !cfg.turn.thinking || !cfg.turn.effort.is_empty() {
        cmd.args(["--thinking", if cfg.turn.thinking { &cfg.turn.effort } else { "off" }]);
    }
    cmd
}

fn split_id(id: &str) -> Option<(&str, &str)> {
    id.strip_prefix("pi:")?.split_once('/')
}

/// The thinking levels a model takes, by Pi's own rule (`getSupportedThinkingLevels`): null in
/// its map hides a level, and the top two show only when the map names them.
fn thinking_levels(m: &Value) -> Vec<&'static str> {
    if m["reasoning"] != true {
        return vec!["off"];
    }
    ["off", "minimal", "low", "medium", "high", "xhigh", "max"]
        .into_iter()
        .filter(|level| match m["thinkingLevelMap"].get(*level) {
            Some(mapped) => !mapped.is_null(),
            None => !matches!(*level, "xhigh" | "max"),
        })
        .collect()
}

pub fn catalog(response: &Value) -> Vec<ModelOption> {
    response["data"]["models"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|m| {
            let provider = m["provider"].as_str()?;
            let id = m["id"].as_str()?;
            if id.is_empty() || provider.is_empty() || provider.contains('/') {
                return None;
            }
            let name = m["name"].as_str().unwrap_or(id);
            let levels = thinking_levels(m);
            Some(ModelOption {
                id: format!("pi:{provider}/{id}"),
                name: format!("{name} · {provider}"),
                provider: "pi",
                efforts: levels.iter().filter(|l| **l != "off").map(|l| (*l).to_owned()).collect(),
                thinking_off: m["reasoning"] == true && levels.contains(&"off"),
                ..Default::default()
            })
        })
        .collect()
}

pub struct Pi {
    cwd: String,
    resume: Option<String>,
    model: Option<String>,
    waiting: Vec<Value>,
    ready: bool,
    seq: u64,
    error: Option<String>,
    stopping: bool,
    active: bool,
}

impl Pi {
    pub fn new(cfg: &SpawnConfig) -> Self {
        Self {
            cwd: cfg.cwd.clone(),
            resume: cfg.resume.clone(),
            model: cfg.turn.model.clone(),
            waiting: Vec::new(),
            ready: false,
            seq: 0,
            error: None,
            stopping: false,
            active: false,
        }
    }

    fn finish(&mut self, io: &Io, aborted: bool) {
        if !self.active {
            return;
        }
        self.active = false;
        io.emit(Event::TurnDone { error: self.error.take(), stopped: aborted || self.stopping });
        self.stopping = false;
        io.emit(Event::Idle { through: self.seq });
    }

    fn response(&mut self, v: &Value, io: &Io) {
        let cmd = v["command"].as_str().unwrap_or("");
        if v["success"] != true {
            let why = v["error"].as_str().unwrap_or("Pi didn’t say what went wrong.").to_owned();
            match cmd {
                "get_state" => io.emit(Event::StartFailed { why }),
                "abort" => io.emit(Event::StopFailed { why }),
                "prompt" => {
                    self.error = Some(why);
                    self.finish(io, false);
                }
                _ => {}
            }
            return;
        }
        let data = &v["data"];
        match cmd {
            "get_available_models" => io.emit(Event::Models { models: catalog(v) }),
            "get_state" => {
                let Some(id) = data["sessionId"].as_str() else {
                    return io.emit(Event::StartFailed { why: "it didn’t open a conversation".into() });
                };
                if self.resume.as_deref().is_some_and(|expected| expected != id) {
                    return io.emit(Event::StartFailed { why: "it didn’t reopen this chat’s conversation".into() });
                }
                let model = &data["model"];
                if model["id"].as_str().is_none() {
                    return io.emit(Event::StartFailed {
                        why: "it has no model to use. Open Pi and use /login, or add a provider in models.json".into(),
                    });
                }
                if let Some(wanted) = &self.model
                    && split_id(wanted) != model["provider"].as_str().zip(model["id"].as_str())
                {
                    return io.emit(Event::StartFailed {
                        why: "Pi selected a different model. Refresh the model list before sending.".into(),
                    });
                }
                self.ready = true;
                io.emit(Event::Session(id.into()));
                for req in self.waiting.drain(..) {
                    io.send(&req);
                }
            }
            "prompt" if data["disposition"] == "handled" => self.finish(io, false),
            "get_session_stats" => {
                if let Some(usage) = crate::context_card::pi(data) {
                    io.emit(Event::Usage(usage));
                }
            }
            _ => {}
        }
    }
}

fn content(v: &Value, kind: &str) -> String {
    v["content"]
        .as_array()
        .into_iter()
        .flatten()
        .filter(|b| b["type"] == kind)
        .filter_map(|b| b[kind].as_str())
        .collect::<Vec<_>>()
        .join("\n")
}

impl Driver for Pi {
    fn start(&mut self, io: &mut Io) {
        io.send(&json!({"type":"get_available_models"}));
        io.send(&json!({"type":"get_state"}));
    }

    fn line(&mut self, line: &str, io: &mut Io) {
        let Ok(v) = serde_json::from_str::<Value>(line) else { return };
        let kind = v["type"].as_str().unwrap_or_default();
        let tool = v["toolCallId"].as_str().unwrap_or_default();
        match kind {
            "response" => self.response(&v, io),
            "message_update" => {
                let delta = &v["assistantMessageEvent"];
                let Some(text) = delta["delta"].as_str() else { return };
                match delta["type"].as_str() {
                    Some("text_delta") => io.emit(Event::TextDelta(text.into())),
                    Some("thinking_delta") => io.emit(Event::ThoughtDelta(text.into())),
                    _ => {}
                }
            }
            // One that never got through begins as well, with its error already in it.
            "message_start" if v["message"]["role"] == "assistant" && v["message"]["stopReason"] != "error" => {
                io.emit(Event::Begun);
            }
            "message_end" if v["message"]["role"] == "assistant" => {
                let message = &v["message"];
                self.error = message["errorMessage"].as_str().map(str::to_owned);
                let thought = content(message, "thinking");
                let text = content(message, "text");
                if !thought.is_empty() {
                    io.emit(Event::Thought(thought));
                }
                if !text.is_empty() {
                    io.emit(Event::Text(text));
                }
            }
            "tool_execution_start" => {
                let name = v["toolName"].as_str().unwrap_or("Tool");
                let (summary, _) = super::summarize_tool(name, &v["args"], &self.cwd);
                io.emit(Event::Tool(ToolPatch::start(tool.into(), name.into(), summary)));
            }
            "tool_execution_end" => {
                let mut patch = ToolPatch::id(tool.into());
                patch.state = Some(if v["isError"] == true { ToolState::Failed } else { ToolState::Done });
                patch.output = Some(content(&v["result"], "text"));
                io.emit(Event::Tool(patch));
            }
            "auto_retry_start" => io.emit(Event::Status(Some(format!("Pi is retrying · attempt {}", v["attempt"])))),
            "auto_retry_end" => {
                self.error = v["finalError"].as_str().map(str::to_owned);
                io.emit(Event::Status(None));
            }
            "extension_ui_request" => {
                if matches!(v["method"].as_str(), Some("confirm" | "select" | "input" | "editor")) {
                    io.send(&json!({"type":"extension_ui_response","id":v["id"],"cancelled":true}));
                    io.emit(Event::Notice {
                        text: "A Pi extension asked something Molly can’t show. Run that command in Pi itself, in a terminal.".into(),
                        error: true,
                    });
                }
            }
            "agent_settled" => {
                self.finish(io, v["aborted"] == true);
                io.send(&json!({"type":"get_session_stats"}));
            }
            _ => {}
        }
    }

    fn command(&mut self, cmd: Cmd, io: &mut Io) {
        match cmd {
            Cmd::Prompt { seq, prompt, .. } => {
                let mut skip = Vec::new();
                let mut images = Vec::new();
                for f in &prompt.files {
                    if let Some((mime, data)) = super::image_base64(f) {
                        images.push(json!({"type":"image","mimeType":mime,"data":data}));
                        skip.push(f);
                    }
                }
                let mut req = json!({"id":seq.to_string(),"type":"prompt","message":super::prompt_text(&prompt,&skip)});
                if self.active {
                    req["streamingBehavior"] = json!("followUp");
                }
                if !images.is_empty() {
                    req["images"] = json!(images);
                }
                self.seq = seq;
                self.active = true;
                if self.ready {
                    io.send(&req);
                } else {
                    self.waiting.push(req);
                }
            }
            Cmd::Cancel if !self.ready => {
                self.waiting.clear();
                self.finish(io, true);
            }
            Cmd::Context if self.ready => io.send(&json!({"type":"get_session_stats"})),
            Cmd::Cancel | Cmd::Close => {
                self.stopping = true;
                io.send(&json!({"type":"abort"}));
            }
            _ => {}
        }
    }
}
