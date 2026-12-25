//! Asks an agent, without a chat, which slash commands it accepts, so the `/` menu lists
//! `/goal`, `/loop` and the rest before any message has started a session. Each agent is
//! asked the way it already speaks (ACP's `session/new`, Claude Code's `initialize`, Pi's
//! `get_commands`) in an empty folder, then the process is ended. An agent starts in a project
//! with the first message there: until then Molly reads the project's own commands and skills from
//! their files. The answer is kept per agent and
//! project and saved, so an offline launch still has the last list.

use std::io::{BufRead, BufReader, Write};
use std::path::Path;
use std::process::{Command, Stdio};
use std::sync::mpsc;
use std::time::{Duration, Instant};

use serde_json::{Value, json};

use super::conn::{ProbeChild, ProbeDir};
use super::{Protocol, ProviderSpec};
use crate::state::Molly;
use crate::thread::SlashCommand;

/// How long one probe may take: Claude Code loads its skills and servers first.
pub const TIMEOUT: Duration = Duration::from_secs(25);
/// An agent's list is read again after this, or when the project changes.
const FRESH: Duration = Duration::from_secs(600);

/// A child process spoken to in lines of JSON.
struct Talk {
    _child: ProbeChild,
    stdin: std::process::ChildStdin,
    inbox: mpsc::Receiver<Value>,
    deadline: Instant,
}

impl Talk {
    fn start(mut cmd: Command, timeout: Duration) -> Option<Talk> {
        let mut child =
            ProbeChild::spawn(cmd.stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::null())).ok()?;
        let stdin = child.0.stdin.take()?;
        let stdout = child.0.stdout.take()?;
        let (lines, inbox) = mpsc::channel::<Value>();
        std::thread::spawn(move || {
            for line in BufReader::new(stdout).lines().map_while(Result::ok) {
                if let Ok(v) = serde_json::from_str::<Value>(&line)
                    && lines.send(v).is_err()
                {
                    break;
                }
            }
        });
        Some(Talk { _child: child, stdin, inbox, deadline: Instant::now() + timeout })
    }

    fn send(&mut self, v: Value) -> bool {
        writeln!(self.stdin, "{v}").and_then(|_| self.stdin.flush()).is_ok()
    }

    /// The next message the agent sends, until the deadline.
    fn next(&mut self) -> Option<Value> {
        let left = self.deadline.saturating_duration_since(Instant::now());
        self.inbox.recv_timeout(left).ok()
    }

    /// Refuses what the agent asks of its client: a probe serves no files or terminals.
    fn refuse(&mut self, v: &Value) {
        if v.get("method").is_some()
            && let Some(id) = v.get("id").filter(|i| !i.is_null())
        {
            self.send(json!({"jsonrpc": "2.0", "id": id, "error": {"code": -32601, "message": "not available while listing commands"}}));
        }
    }
}

/// ACP agents announce their commands as soon as `session/new` opens.
fn acp(
    bin: &Path,
    args: &[&str],
    env: &[(String, String)],
    path: std::ffi::OsString,
    cwd: &Path,
    timeout: Duration,
) -> Option<Vec<SlashCommand>> {
    let mut cmd = crate::desktop::command(bin);
    if env.iter().any(|(k, _)| k == "XDG_DATA_HOME") {
        crate::accounts::isolate(&mut cmd, "opencode");
    }
    cmd.args(args).current_dir(cwd).env("PATH", path).envs(env.iter().map(|(k, v)| (k.as_str(), v.as_str())));
    let mut talk = Talk::start(cmd, timeout)?;
    talk.send(json!({
        "jsonrpc": "2.0", "id": 1, "method": "initialize",
        "params": {
            "protocolVersion": super::acp::PROTOCOL_VERSION,
            "clientCapabilities": {},
            "clientInfo": { "name": "molly", "title": "Molly", "version": env!("CARGO_PKG_VERSION") },
        },
    }));
    talk.send(json!({"jsonrpc": "2.0", "id": 2, "method": "session/new", "params": {"cwd": cwd, "mcpServers": []}}));
    let mut cleanup: Option<&'static str> = None;
    let mut saw_init = false;
    let mut sid: Option<String> = None;
    let mut commands: Option<Vec<SlashCommand>> = None;
    while let Some(v) = talk.next() {
        if v["id"].as_u64() == Some(1) {
            saw_init = true;
            let sc = &v["result"]["agentCapabilities"]["sessionCapabilities"];
            cleanup = if sc["delete"].is_object() {
                Some("session/delete")
            } else if sc["close"].is_object() {
                Some("session/close")
            } else {
                None
            };
        } else if v["id"].as_u64() == Some(2) {
            if v.get("error").is_some_and(|e| !e.is_null()) {
                return None;
            }
            sid = v["result"]["sessionId"].as_str().filter(|s| !s.is_empty()).map(str::to_owned);
        } else if v["method"] == "session/update"
            && v["params"]["update"]["sessionUpdate"] == "available_commands_update"
        {
            commands = Some(super::acp::slash_commands(&v["params"]["update"]["availableCommands"]));
        } else {
            talk.refuse(&v);
        }
        if commands.is_some() && saw_init && (cleanup.is_none() || sid.is_some()) {
            break;
        }
        if commands.is_some() {
            let grace = Instant::now() + Duration::from_secs(2);
            if talk.deadline > grace {
                talk.deadline = grace;
            }
        }
    }
    if let (Some(method), Some(sid)) = (cleanup, sid) {
        talk.deadline = Instant::now() + Duration::from_secs(2);
        if talk.send(json!({"jsonrpc": "2.0", "id": 3, "method": method, "params": {"sessionId": sid}})) {
            while let Some(v) = talk.next() {
                if v["id"].as_u64() == Some(3) {
                    break;
                }
                talk.refuse(&v);
            }
        }
    }
    commands
}

/// Sends one of Claude Code's control requests and waits for its answer; `None` if it failed.
fn claude_ask(talk: &mut Talk, id: &str, request: Value) -> Option<Value> {
    talk.send(json!({"type": "control_request", "request_id": id, "request": request}));
    while let Some(v) = talk.next() {
        if v["type"] == "control_response" && v["response"]["request_id"] == id {
            return (v["response"]["subtype"] == "success").then(|| v["response"]["response"].clone());
        }
    }
    None
}

/// The same no-turn handshake supplies project commands and account models.
fn claude_init(
    bin: &Path,
    env: &[(String, String)],
    path: std::ffi::OsString,
    cwd: &Path,
    timeout: Duration,
) -> Option<Value> {
    claude_open(bin, &[], env, path, cwd, timeout).map(|(_, body)| body)
}

fn claude_open(
    bin: &Path,
    extra: &[&str],
    env: &[(String, String)],
    path: std::ffi::OsString,
    cwd: &Path,
    timeout: Duration,
) -> Option<(Talk, Value)> {
    let mut cmd = crate::desktop::command(bin);
    if env.iter().any(|(k, _)| k == "CLAUDE_CONFIG_DIR") {
        crate::accounts::isolate(&mut cmd, "claude");
    }
    cmd.args([
        "-p",
        "--input-format",
        "stream-json",
        "--output-format",
        "stream-json",
        "--verbose",
        "--no-session-persistence",
    ])
    .args(["--permission-prompt-tool", "stdio"])
    .args(extra)
    .current_dir(cwd)
    .env("PATH", path)
    .envs(env.iter().map(|(k, v)| (k.as_str(), v.as_str())));
    let mut talk = Talk::start(cmd, timeout)?;
    let body = claude_ask(&mut talk, "molly-commands", json!({"subtype": "initialize"}))?;
    Some((talk, body))
}

/// How much context each of these Claude models holds. Claude Code's model list doesn't say,
/// but asked for more than a model has it reports the most it will use, without a turn.
/// `None`: this Claude Code takes no limit (`--autocompact`).
pub fn claude_context_sizes(bin: &Path, env: &[(String, String)], ids: &[String]) -> Option<Vec<(String, u64)>> {
    let cwd = ProbeDir::new("context").ok()?;
    let path = crate::pages::welcome::probe_path(bin);
    let (mut talk, _) = claude_open(bin, &["--autocompact", "1000000"], env, path, cwd.path(), TIMEOUT)?;
    Some(
        ids.iter()
            .filter_map(|id| {
                let model = id.strip_prefix("claude:").unwrap_or(id);
                claude_ask(&mut talk, &format!("model-{id}"), json!({"subtype": "set_model", "model": model}))?;
                let usage = claude_ask(
                    &mut talk,
                    &format!("size-{id}"),
                    json!({"subtype": "get_context_usage", "detail": "summary"}),
                )?;
                Some((id.clone(), usage["maxTokens"].as_u64().filter(|n| *n > 0)?))
            })
            .collect(),
    )
}

fn codex_init(
    bin: &Path,
    env: &[(String, String)],
    path: std::ffi::OsString,
    cwd: &Path,
    timeout: Duration,
) -> Option<Talk> {
    let mut cmd = crate::desktop::command(bin);
    if env.iter().any(|(k, _)| k == "CODEX_HOME") {
        crate::accounts::isolate(&mut cmd, "codex");
    }
    cmd.arg("app-server").current_dir(cwd).env("PATH", path).envs(env.iter().map(|(k, v)| (k.as_str(), v.as_str())));
    let mut talk = Talk::start(cmd, timeout)?;
    talk.send(json!({"id": 1, "method": "initialize", "params": {"clientInfo": {"name": "molly", "title": "Molly", "version": env!("CARGO_PKG_VERSION")}, "capabilities": {}}}));
    while let Some(v) = talk.next() {
        if v["id"] != 1 {
            continue;
        }
        if !v["error"].is_null() || !talk.send(json!({"method": "initialized"})) {
            return None;
        }
        return Some(talk);
    }
    None
}

/// Ask for metadata only, without creating a conversation or sending a prompt.
pub fn catalog(id: &str, bin: &Path, env: &[(String, String)]) -> Option<Vec<super::models::ModelOption>> {
    let path = crate::pages::welcome::probe_path(bin);
    let cwd = ProbeDir::new("catalog").ok()?;
    let result = match id {
        "claude" => claude_open(bin, &[], env, path, cwd.path(), TIMEOUT).map(|(mut talk, body)| {
            let mut models = super::claude::models(&body);
            // Its list doesn't mark the model a chat gets when none is picked.
            if !models.iter().any(|m| m.provider_default)
                && let Some(settings) = claude_ask(&mut talk, "molly-default", json!({"subtype": "get_settings"}))
                && let Some(runs) = settings["applied"]["model"].as_str()
            {
                let named = body["models"]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .filter(|m| m["value"] != "default")
                    .find(|m| m["value"] == runs || m["resolvedModel"] == runs)
                    .and_then(|m| m["value"].as_str());
                for m in &mut models {
                    m.provider_default = Some(m.id.as_str()) == named;
                }
            }
            models
        }),
        "codex" => codex_init(bin, env, path, cwd.path(), TIMEOUT).and_then(codex_models),
        "muse" => muse_models(bin, env, path, cwd.path(), TIMEOUT),
        _ => None,
    };
    result.filter(|list| !list.is_empty())
}

/// Muse answers `model/list` after its handshake, signed in or not, without opening a session.
fn muse_models(
    bin: &Path,
    env: &[(String, String)],
    path: std::ffi::OsString,
    cwd: &Path,
    timeout: Duration,
) -> Option<Vec<super::models::ModelOption>> {
    let mut cmd = crate::desktop::command(bin);
    cmd.arg("serve").current_dir(cwd).env("PATH", path).envs(env.iter().map(|(k, v)| (k.as_str(), v.as_str())));
    let mut talk = Talk::start(cmd, timeout)?;
    for (id, method, params) in [
        (
            "molly-start",
            "initialize",
            json!({"clientInfo": {"name": "molly", "title": "Molly", "version": env!("CARGO_PKG_VERSION")}, "capabilities": {"requestedCapabilities": []}}),
        ),
        ("molly-models", "model/list", json!({})),
    ] {
        if !talk.send(json!({"jsonrpc": "2.0", "id": id, "method": method, "params": params})) {
            return None;
        }
        let answer = loop {
            let v = talk.next()?;
            if v["id"] == id && v.get("method").is_none() {
                break v;
            }
            talk.refuse(&v);
        };
        if !answer["error"].is_null() {
            return None;
        }
        if method == "model/list" {
            return Some(super::muse::catalog(&answer["result"]));
        }
        if !talk.send(json!({"jsonrpc": "2.0", "method": "initialized"})) {
            return None;
        }
    }
    None
}

fn codex_models(mut talk: Talk) -> Option<Vec<super::models::ModelOption>> {
    let mut out = Vec::new();
    let mut params = json!({});
    for id in 2.. {
        if !talk.send(json!({"id": id, "method": "model/list", "params": params})) {
            return None;
        }
        let page = loop {
            let v = talk.next()?;
            if v["id"] == id {
                break v;
            }
            talk.refuse(&v);
        };
        let result = &page["result"];
        out.extend(
            result["data"].as_array()?.iter().filter(|m| m["hidden"] != true).filter_map(super::codex::model_option),
        );
        let Some(cursor) = result["nextCursor"].as_str().filter(|s| !s.is_empty()) else { break };
        if params["cursor"] == cursor {
            return None;
        }
        params = json!({"cursor": cursor});
    }
    Some(out)
}

/// Codex lists its skills (`skills/list`) beside the commands Molly runs for it.
fn codex(
    bin: &Path,
    env: &[(String, String)],
    path: std::ffi::OsString,
    cwd: &Path,
    timeout: Duration,
) -> Option<Vec<SlashCommand>> {
    let mut list = super::codex::builtin_commands();
    let Some(mut talk) = codex_init(bin, env, path, cwd, timeout) else { return Some(list) };
    talk.send(json!({"id": 2, "method": "skills/list", "params": {"cwds": [cwd]}}));
    while let Some(v) = talk.next() {
        if v["id"] == 2 {
            list.extend(super::codex::skill_list(&v["result"]).into_iter().map(|(c, _)| c));
            return Some(list);
        }
    }
    // Codex didn't answer in time: what Molly runs for it is still worth listing.
    Some(list)
}

/// Pi's RPC answers `get_commands` with its skills and prompt templates.
fn pi(
    bin: &Path,
    env: &[(String, String)],
    path: std::ffi::OsString,
    cwd: &Path,
    timeout: Duration,
) -> Option<Vec<SlashCommand>> {
    let mut cmd = crate::desktop::command(bin);
    cmd.args(["--mode", "rpc", "--no-session", "--no-extensions", "--no-mcp"])
        .current_dir(cwd)
        .env("PATH", path)
        .envs(env.iter().map(|(k, v)| (k.as_str(), v.as_str())));
    let mut talk = Talk::start(cmd, timeout)?;
    talk.send(json!({"type": "get_commands"}));
    while let Some(v) = talk.next() {
        if v["command"] == "get_commands" {
            if v["success"] != true {
                return None;
            }
            return Some(
                v["data"]["commands"]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .filter_map(|c| {
                        Some(SlashCommand {
                            name: c["name"].as_str()?.to_owned(),
                            description: c["description"].as_str().unwrap_or("").to_owned(),
                            hint: String::new(),
                        })
                    })
                    .collect(),
            );
        }
    }
    None
}

/// What `provider` accepts, or `None` when it didn't say (not installed, signed out, silent).
pub fn run(
    provider: &'static ProviderSpec,
    bin: &Path,
    env: &[(String, String)],
    path: std::ffi::OsString,
    cwd: &Path,
    timeout: Duration,
) -> Option<Vec<SlashCommand>> {
    match provider.protocol {
        Protocol::Acp => acp(bin, provider.args_for(bin), env, path, cwd, timeout),
        Protocol::ClaudeStream => {
            claude_init(bin, env, path, cwd, timeout).map(|v| super::claude::commands(&v["commands"]))
        }
        Protocol::PiRpc => pi(bin, env, path, cwd, timeout),
        Protocol::CodexAppServer => codex(bin, env, path, cwd, timeout),
        _ => None,
    }
}

/// What the project keeps for this agent, read from its files.
fn of_project(id: &str, project: &Path) -> Vec<SlashCommand> {
    use crate::skills::ProjectFolders;
    let at = match id {
        "claude" => ProjectFolders {
            commands: &[".claude/commands"],
            skills: &[".claude/skills"],
            between: ":",
            named_inside: false,
            skill: "",
        },
        "codex" => ProjectFolders {
            commands: &[],
            skills: &[".agents/skills", ".codex/skills"],
            between: "",
            named_inside: false,
            skill: "",
        },
        "opencode" => ProjectFolders {
            commands: &[".opencode/command", ".opencode/commands"],
            skills: &[".opencode/skill", ".opencode/skills", ".claude/skills", ".agents/skills"],
            between: "/",
            named_inside: true,
            skill: "",
        },
        "pi" => ProjectFolders {
            commands: &[".pi/prompts"],
            skills: &[".pi/skills"],
            between: "/",
            named_inside: false,
            skill: "skill:",
        },
        _ => return Vec::new(),
    };
    crate::skills::of_project(project, &at)
}

/// Adds what `list` doesn't have by name.
fn add_missing(list: &mut Vec<SlashCommand>, more: Vec<SlashCommand>) {
    for command in more {
        if !list.iter().any(|c| c.name == command.name) {
            list.push(command);
        }
    }
}

impl Molly {
    fn command_project(&self, t: Option<&crate::thread::Thread>) -> Option<&str> {
        match t {
            Some(t) => self.projects.iter().find(|p| Some(p.id) == t.project),
            None => self.current_project(),
        }
        .map(|p| p.path.as_str())
    }

    /// Reads the commands of the agent the composer is using, off the UI thread, when this
    /// launch hasn't yet or the project changed. The agent isn't started in the project's folder
    /// for this.
    pub fn sync_command_probes(&mut self) -> bool {
        let Some(id) = self.composer_agent() else { return false };
        let Some(provider) = super::spec(id) else { return false };
        let Some(bin) = self.provider_bin(id) else { return false };
        if !self.providers.iter().any(|p| p.id == id && p.enabled) || self.agent_signed_out(id) {
            return false;
        }
        let project = self
            .command_project(self.current_thread())
            .filter(|_| self.chat_away(self.active_thread).is_none())
            .map(str::to_owned);
        let here = project.clone().unwrap_or_default();
        let fresh = self.command_probed.get(id).filter(|(at, _)| at.elapsed() <= FRESH);
        if fresh.is_some_and(|(_, dir)| *dir == here) || self.command_probes.contains(id) {
            return std::mem::take(&mut self.commands_arrived);
        }
        // Another project changes nothing in the agent's own list.
        let asked = fresh.map(|(at, _)| *at).filter(|_| self.agent_commands.contains_key(id));
        self.command_probes.insert(id);
        self.command_probed.insert(id, (asked.unwrap_or_else(Instant::now), here));
        let env = self.provider_vars(id);
        let path = crate::pages::welcome::probe_path(&bin);
        self.spawn_job(move || {
            let kept = project.map(|project| {
                let kept = of_project(id, Path::new(&project));
                (project, kept)
            });
            let list = match asked {
                Some(_) => None,
                None => ProbeDir::new("command-probe")
                    .ok()
                    .and_then(|scratch| run(provider, &bin, &env, path, scratch.path(), TIMEOUT)),
            };
            Box::new(move |s: &mut Molly| {
                s.command_probes.remove(id);
                if s.provider_vars(id) != env {
                    return;
                }
                if let Some(list) = list {
                    s.agent_commands.insert(id, list);
                    s.commands_arrived = true;
                }
                let Some((project, kept)) = kept else { return };
                let own = s.agent_commands.get(id).cloned().unwrap_or_default();
                let of_project = |p: Option<usize>| s.projects.iter().any(|q| Some(q.id) == p && q.path == project);
                // A chat there told the whole list, with what no file says: that stays.
                let told =
                    s.threads.iter().any(|t| t.provider == id && t.session_id.is_some() && of_project(t.project));
                let lists = s.project_commands.entry(id).or_default();
                // What a project had goes with it.
                lists.retain(|path, _| s.projects.iter().any(|p| p.path == *path));
                let mut list = lists.remove(&project).filter(|_| told).unwrap_or_default();
                if !kept.is_empty() || !list.is_empty() {
                    add_missing(&mut list, own);
                    add_missing(&mut list, kept);
                    lists.insert(project, list);
                }
                s.commands_arrived = true;
            })
        });
        false
    }

    /// The commands the agent of chat `t` (or the composer's, with no chat) accepts: its live
    /// session's own, else the last list for its project, else the neutral list.
    pub fn commands_for<'a>(&'a self, t: Option<&'a crate::thread::Thread>) -> &'a [SlashCommand] {
        if let Some(t) = t.filter(|t| !t.commands.is_empty()) {
            return &t.commands;
        }
        let agent = t.and_then(|t| super::spec(&t.provider)).map(|p| p.id).or_else(|| self.composer_agent());
        agent
            .and_then(|id| {
                self.command_project(t)
                    .and_then(|p| self.project_commands.get(id)?.get(p))
                    .or_else(|| self.agent_commands.get(id))
            })
            .map_or(&[], Vec::as_slice)
    }
}

// The agents here are shell-script stand-ins.
#[cfg(all(test, unix))]
mod tests {
    use super::*;
    use std::os::unix::fs::PermissionsExt;
    use std::path::PathBuf;

    fn fake(name: &str, body: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("molly-cmd-probe-{name}-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("agent");
        std::fs::write(&path, body).unwrap();
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755)).unwrap();
        path
    }

    fn ask(id: &str, bin: &Path) -> Option<Vec<SlashCommand>> {
        let spec = super::super::spec(id).unwrap();
        run(spec, bin, &[], std::env::var_os("PATH").unwrap_or_default(), &std::env::temp_dir(), Duration::from_secs(8))
    }

    fn names(list: Option<Vec<SlashCommand>>) -> Vec<String> {
        list.unwrap_or_default().into_iter().map(|c| c.name).collect()
    }

    #[test]
    fn a_neutral_command_probe_removes_its_scratch_files() {
        let bin = fake(
            "command-files",
            r#"#!/bin/bash
read -r request
printf '%s\n' "$PWD" > "$0.cwd"
mkdir cache
touch cache/marker
echo '{"type":"control_response","response":{"subtype":"success","request_id":"molly-commands","response":{"commands":[{"name":"goal","description":"Keep working"}]}}}'
"#,
        );
        let mut s = crate::tests::hermetic();
        let claude = s.providers.iter_mut().find(|p| p.id == "claude").unwrap();
        crate::tests::turn_on(claude);
        claude.path = Some(bin.clone());
        s.selected_model = s.models.iter().find(|m| m.provider == "claude").map(|m| m.id.clone());
        s.sync_command_probes();
        assert_eq!(s.commands_for(None)[0].name, "goal");
        let cwd = std::fs::read_to_string(bin.with_extension("cwd")).unwrap();
        assert!(!Path::new(cwd.trim_end()).exists(), "{cwd}");
    }

    #[test]
    fn catalog_removes_its_scratch_directory_even_if_the_provider_writes_to_it() {
        let bin = fake(
            "catalog-files",
            r#"#!/bin/bash
read -r request
printf '%s\n' "$PWD" > "$0.cwd"
mkdir cache
touch cache/marker
echo '{"type":"control_response","response":{"subtype":"success","request_id":"molly-commands","response":{"models":[{"value":"audit","displayName":"Audit"}]}}}'
"#,
        );
        let models = catalog("claude", &bin, &[]).unwrap();
        let cwd = std::fs::read_to_string(bin.with_extension("cwd")).unwrap();
        std::fs::remove_dir_all(bin.parent().unwrap()).unwrap();
        assert_eq!(models[0].id, "audit");
        assert!(!Path::new(cwd.trim_end()).exists(), "catalog scratch directory survived: {cwd}");
    }

    #[test]
    fn an_acp_agent_lists_its_commands_without_a_chat() {
        let bin = fake(
            "acp",
            r#"#!/bin/bash
while read -r line; do
  id=$(sed -n 's/.*"id":\([0-9]*\),"method".*/\1/p' <<< "$line")
  case "$line" in
    *'"method":"initialize"'*) echo '{"jsonrpc":"2.0","id":'$id',"result":{"protocolVersion":1,"agentCapabilities":{},"authMethods":[]}}';;
    *'"method":"session/new"'*)
      echo '{"jsonrpc":"2.0","id":'$id',"result":{"sessionId":"s1"}}'
      echo '{"jsonrpc":"2.0","method":"session/update","params":{"sessionId":"s1","update":{"sessionUpdate":"available_commands_update","availableCommands":[{"name":"goal","description":"Work until done","input":{"hint":"the condition"}},{"name":"review","description":"Review changes"}]}}}';;
  esac
done
"#,
        );
        let list = ask("opencode", &bin).unwrap();
        assert_eq!(
            list.iter().map(|c| (c.name.as_str(), c.hint.as_str())).collect::<Vec<_>>(),
            [("goal", "the condition"), ("review", "")]
        );
    }

    #[test]
    fn metadata_only_probes_ignore_guessed_features_and_read_each_tier() {
        let bin = fake(
            "catalog-claude",
            r#"#!/bin/sh
            read -r request
            echo '{"type":"control_response","response":{"request_id":"molly-commands","subtype":"success","response":{"fast_mode_disabled_reason":"sdk_opt_in_required","models":[{"value":"opus","supportsEffort":true},{"value":"other","supportsFastMode":true,"supportedEffortLevels":["low","turbo"]},{"value":"deep","supportsEffort":true,"supportedEffortLevels":["high","xhigh"]}]}}}'
        "#,
        );
        let claude = catalog("claude", &bin, &[]).unwrap();
        assert!(!claude[0].ultracode && claude[0].context_max.is_none() && claude[0].fast_tier.is_none());
        assert_eq!(claude[1].efforts, ["low", "turbo"]);
        assert!(claude[1].fast_tier.is_some() && !claude[1].ultracode, "waiting for an opt-in isn't unavailable");
        assert!(claude[2].ultracode && claude[2].fast_tier.is_none(), "Ultracode comes with xhigh");
        let bin = fake(
            "catalog-claude-default",
            r#"#!/bin/sh
            read -r request
            echo '{"type":"control_response","response":{"request_id":"molly-commands","subtype":"success","response":{"models":[{"value":"default","resolvedModel":"big-2"},{"value":"big","resolvedModel":"big-2"},{"value":"small","resolvedModel":"small-1"}]}}}'
            read -r request
            echo '{"type":"control_response","response":{"request_id":"molly-default","subtype":"success","response":{"applied":{"model":"small-1"}}}}'
        "#,
        );
        let claude = catalog("claude", &bin, &[]).unwrap();
        assert_eq!(
            claude.iter().map(|m| m.provider_default).collect::<Vec<_>>(),
            [false, true],
            "the model it runs, not its default row"
        );
        let bin = fake(
            "catalog-codex",
            r#"#!/bin/sh
            read -r request
            echo '{"id":1,"result":{}}'
            read -r initialized
            read -r list
            echo '{"id":2,"result":{"data":[{"id":"hidden","hidden":true},{"id":"first"}],"nextCursor":"more"}}'
            read -r page
            echo '{"id":3,"result":{"data":[{"id":"second","isDefault":true,"serviceTiers":[{"id":"eco","name":"Economy"},{"id":"priority","name":"Fast"}],"defaultServiceTier":"eco"}]}}'
        "#,
        );
        let options = catalog("codex", &bin, &[]).unwrap();
        let mut s = crate::tests::hermetic();
        s.set_agent_models("codex", options);
        s.selected_model = Some("codex:default".into());
        assert!(s.find_model("hidden").is_none());
        let caps = s.composer_caps().unwrap();
        assert_eq!(caps.id, "second");
        assert_eq!(s.service_tier(caps).as_deref(), Some("eco"));
        s.settings.codex_tiers.insert("second".into(), "unknown".into());
        assert_eq!(s.service_tier(s.composer_caps().unwrap()).as_deref(), Some("eco"));
    }

    #[test]
    fn muse_lists_its_models_with_the_levels_each_takes() {
        let bin = fake(
            "muse",
            r#"#!/bin/bash
test "$1" = serve || exit 3
while read -r line; do
  case "$line" in
    *'"initialize"'*) echo '{"jsonrpc":"2.0","id":"molly-start","result":{"schema":{"version":1}}}';;
    *'"model/list"'*) echo '{"jsonrpc":"2.0","id":"molly-models","result":{"models":[{"modelId":"spark","displayLabel":"Muse Spark","providerId":"meta","isDefault":true,"variants":["low","high"],"defaultReasoningEffort":"high"},{"modelId":"old","displayLabel":"","providerId":"other","isDefault":false}]}}';;
  esac
done
"#,
        );
        let models = catalog("muse", &bin, &[]).unwrap();
        assert_eq!(
            models.iter().map(|m| (m.id.as_str(), m.name.as_str())).collect::<Vec<_>>(),
            [("muse:meta/spark", "Muse Spark"), ("muse:other/old", "old")]
        );
        assert!(models[0].provider_default);
        assert_eq!(models[0].efforts, ["low", "high"]);
        assert_eq!(models[0].default_effort.as_deref(), Some("high"));
        assert_eq!(models[1].efforts, super::super::models::provider_efforts("muse"), "it didn't say");
    }

    #[test]
    fn claude_code_says_how_much_context_each_model_holds() {
        let bin = fake(
            "context",
            r#"#!/bin/bash
case "$*" in *"--autocompact 1000000"*) ;; *) exit 1;; esac
size=1000000
while read -r line; do
  id=$(sed -n 's/.*"request_id":"\([^"]*\)".*/\1/p' <<< "$line")
  case "$line" in *'"model":"small"'*) size=200000;; *'"model":"default"'*) size=1000000;; esac
  case "$line" in
    *'"model":"gone"'*) echo '{"type":"control_response","response":{"subtype":"error","request_id":"'$id'"}}';;
    *) echo '{"type":"control_response","response":{"subtype":"success","request_id":"'$id'","response":{"maxTokens":'$size'}}}';;
  esac
done
"#,
        );
        let ids = ["small", "gone", "claude:default"].map(String::from);
        let sizes = claude_context_sizes(&bin, &[], &ids).unwrap();
        assert_eq!(sizes, [("small".to_owned(), 200_000), ("claude:default".to_owned(), 1_000_000)]);
        // An older Claude Code refuses the flag and exits.
        let old = fake("context-old", "#!/bin/bash\nexit 1\n");
        assert!(claude_context_sizes(&old, &[], &ids).is_none());
    }

    #[test]
    fn claude_code_lists_its_commands_from_initialize() {
        let bin = fake(
            "claude",
            r#"#!/bin/bash
while read -r line; do
  echo '{"type":"control_response","response":{"subtype":"success","request_id":"molly-commands","response":{"commands":[{"name":"loop","description":"Run on an interval","argumentHint":"[interval] [prompt]"},{"name":"goal","description":"Keep working"}]}}}'
done
"#,
        );
        let list = ask("claude", &bin).unwrap();
        assert_eq!(list[0].name, "loop");
        assert_eq!(list[0].hint, "[interval] [prompt]");
        assert_eq!(names(Some(list)), ["loop", "goal"]);
    }

    #[test]
    fn pi_lists_its_skills_and_templates() {
        let bin = fake(
            "pi",
            r#"#!/bin/bash
while read -r line; do
  echo '{"type":"response","command":"get_commands","success":true,"data":{"commands":[{"name":"skill:trim","description":"Shorten","source":"skill"}]}}'
done
"#,
        );
        assert_eq!(names(ask("pi", &bin)), ["skill:trim"]);
    }

    #[test]
    fn a_silent_agent_gives_no_list_instead_of_hanging() {
        let bin = fake("silent", "#!/bin/bash\nsleep 30\n");
        let spec = super::super::spec("opencode").unwrap();
        let started = Instant::now();
        let out = run(
            spec,
            &bin,
            &[],
            std::env::var_os("PATH").unwrap_or_default(),
            &std::env::temp_dir(),
            Duration::from_millis(500),
        );
        assert!(out.is_none());
        assert!(started.elapsed() < Duration::from_secs(5));
    }

    #[test]
    fn an_acp_command_probe_deletes_its_scratch_session_when_supported() {
        let dir = std::env::temp_dir().join(format!("molly-cmd-probe-delete-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let log = dir.join("rpc.log");
        let bin = fake(
            "acp-delete",
            &format!(
                r#"#!/bin/bash
while read -r line; do
  echo "$line" >> "{}"
  id=$(sed -n 's/.*"id":\([0-9]*\),"method".*/\1/p' <<< "$line")
  case "$line" in
    *'"method":"initialize"'*)
      echo '{{"jsonrpc":"2.0","id":'$id',"result":{{"protocolVersion":1,"agentCapabilities":{{"sessionCapabilities":{{"delete":{{}}}}}},"authMethods":[]}}}}';;
    *'"method":"session/new"'*)
      echo '{{"jsonrpc":"2.0","id":'$id',"result":{{"sessionId":"cmd-s1"}}}}'
      echo '{{"jsonrpc":"2.0","method":"session/update","params":{{"sessionId":"cmd-s1","update":{{"sessionUpdate":"available_commands_update","availableCommands":[{{"name":"review","description":"Review changes"}}]}}}}}}';;
    *'"method":"session/delete"'*)
      echo '{{"jsonrpc":"2.0","id":'$id',"result":{{}}}}';;
  esac
done
"#,
                log.display()
            ),
        );
        let list = ask("opencode", &bin).unwrap();
        let recorded = std::fs::read_to_string(&log).unwrap_or_default();
        let _ = std::fs::remove_dir_all(&dir);
        assert_eq!(names(Some(list)), ["review"]);
        assert!(
            recorded.contains(r#""method":"session/delete""#),
            "command probe must delete its scratch session: {recorded}"
        );
        assert!(recorded.contains(r#""sessionId":"cmd-s1""#), "delete must target cmd-s1: {recorded}");
    }

    #[test]
    fn codex_lists_what_molly_runs_for_it_and_its_own_skills() {
        let bin = fake(
            "codex",
            r#"#!/bin/bash
while read -r line; do
  id=$(sed -n 's/.*"id":\([0-9]*\),.*/\1/p' <<< "$line")
  case "$line" in
    *'"method":"initialize"'*) echo '{"id":'$id',"result":{"userAgent":"fake"}}';;
    *'"method":"skills/list"'*) echo '{"id":'$id',"result":{"data":[{"cwd":"/x","errors":[],"skills":[{"name":"trim","description":"Shorten","path":"/h/.agents/skills/trim/SKILL.md","enabled":true},{"name":"off","description":"","path":"/h/off/SKILL.md","enabled":false},{"name":"trim","description":"dup","path":"/h/other/SKILL.md","enabled":true}]}]}}';;
  esac
done
"#,
        );
        assert_eq!(
            names(ask("codex", &bin)),
            ["goal", "review", "compact", "trim"],
            "disabled and repeated skills stay out"
        );
    }
}
