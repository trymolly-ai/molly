//! Asks an ACP agent, without a chat, who it is signed in as and which models it offers: the
//! same `initialize` and `session/new` a chat starts with, in a scratch folder, then the
//! process is ended. The model menu lists only agents this proves ready, with the models
//! they reported, so nothing in it waits on a first message.

use std::io::{BufRead, BufReader, Write};
use std::path::Path;
use std::process::Stdio;
use std::sync::mpsc;
use std::time::{Duration, Instant};

use serde_json::{Value, json};

use super::acp::{PROTOCOL_VERSION, controls};
use super::conn::{ProbeChild, ProbeDir};
use super::models::ModelOption;

/// What the agent said.
#[derive(Debug, PartialEq)]
pub enum Probe {
    /// Signed in. The list is empty when the agent has no model setting to read.
    Ready(Vec<ModelOption>),
    /// The agent wants a sign-in before it opens a session.
    SignedOut,
    /// It didn't answer in time, wouldn't start or spoke something else.
    Failed(String),
}

/// How long a whole probe may take: agents start slowly the first time.
pub const TIMEOUT: Duration = Duration::from_secs(25);

/// How much of that may go to asking what each model takes.
const MODEL_TIME: Duration = Duration::from_secs(10);

#[cfg(all(test, unix))]
pub fn run(
    provider: &'static str,
    bin: &Path,
    args: &[&str],
    env: &[(String, String)],
    path: std::ffi::OsString,
    timeout: Duration,
) -> Probe {
    run_for_model(provider, bin, args, env, path, timeout, None)
}

pub fn run_for_model(
    provider: &'static str,
    bin: &Path,
    args: &[&str],
    env: &[(String, String)],
    path: std::ffi::OsString,
    timeout: Duration,
    focus_model: Option<&str>,
) -> Probe {
    let Ok(scratch) = ProbeDir::new("acp-probe") else {
        return Probe::Failed("no scratch folder".into());
    };
    let mut cmd = crate::desktop::command(bin);
    if provider == "opencode" && env.iter().any(|(k, _)| k == "XDG_DATA_HOME") {
        crate::accounts::isolate(&mut cmd, "opencode");
    }
    cmd.args(args)
        .current_dir(scratch.path())
        .env("PATH", path)
        .envs(env.iter().map(|(k, v)| (k.as_str(), v.as_str())))
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null());
    let mut child = match ProbeChild::spawn(&mut cmd) {
        Ok(c) => c,
        Err(e) => return Probe::Failed(e.to_string()),
    };
    let (Some(mut stdin), Some(stdout)) = (child.0.stdin.take(), child.0.stdout.take()) else {
        return Probe::Failed("no pipes".into());
    };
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
    exchange(provider, scratch.path(), &mut stdin, &inbox, timeout, focus_model, super::acp::has_key(env))
}

fn send(stdin: &mut impl Write, v: Value) -> bool {
    writeln!(stdin, "{v}").and_then(|_| stdin.flush()).is_ok()
}

/// The answer to request `id`, skipping notifications and refusing what the agent asks of the
/// client (a probe serves no files or terminals).
fn answer(stdin: &mut impl Write, inbox: &mpsc::Receiver<Value>, id: u64, deadline: Instant) -> Result<Value, String> {
    loop {
        let left = deadline.saturating_duration_since(Instant::now());
        let v = inbox.recv_timeout(left).map_err(|_| "no answer in time".to_owned())?;
        if v.get("method").is_some() {
            if let Some(req) = v.get("id").filter(|i| !i.is_null()) {
                send(
                    stdin,
                    json!({"jsonrpc": "2.0", "id": req, "error": {"code": -32601, "message": "not available while checking models"}}),
                );
            }
            continue;
        }
        if v["id"].as_u64() == Some(id) {
            return Ok(v);
        }
    }
}

fn exchange(
    provider: &'static str,
    cwd: &Path,
    stdin: &mut impl Write,
    inbox: &mpsc::Receiver<Value>,
    timeout: Duration,
    focus_model: Option<&str>,
    key: bool,
) -> Probe {
    let deadline = Instant::now() + timeout;
    let init = json!({
        "jsonrpc": "2.0", "id": 1, "method": "initialize",
        "params": {
            "protocolVersion": PROTOCOL_VERSION,
            "clientCapabilities": { "session": { "notices": {}, "configOptions": { "boolean": {} } } },
            "clientInfo": { "name": "molly", "title": "Molly", "version": env!("CARGO_PKG_VERSION") },
        },
    });
    if !send(stdin, init) {
        return Probe::Failed("the agent closed at once".into());
    }
    let reply = match answer(stdin, inbox, 1, deadline) {
        Ok(v) => v,
        Err(e) => return Probe::Failed(e),
    };
    if let Some(e) = reply.get("error").filter(|e| !e.is_null()) {
        return Probe::Failed(e["message"].as_str().unwrap_or("initialize failed").to_owned());
    }
    let version = reply["result"]["protocolVersion"].as_u64().unwrap_or(0);
    if version != PROTOCOL_VERSION {
        return Probe::Failed(format!("speaks ACP version {version}"));
    }
    if let Some(params) = super::acp::saved_sign_in(provider, &reply["result"]["authMethods"], key) {
        if !send(stdin, json!({"jsonrpc": "2.0", "id": 3, "method": "authenticate", "params": params})) {
            return Probe::Failed("the agent closed".into());
        }
        match answer(stdin, inbox, 3, deadline) {
            Ok(v) if v.get("error").is_some_and(|e| !e.is_null()) => return Probe::SignedOut,
            Ok(_) => {}
            Err(e) => return Probe::Failed(e),
        }
    }
    let sc = &reply["result"]["agentCapabilities"]["sessionCapabilities"];
    let cleanup = if sc["delete"].is_object() {
        Some("session/delete")
    } else if sc["close"].is_object() {
        Some("session/close")
    } else {
        None
    };
    let new = json!({"jsonrpc": "2.0", "id": 2, "method": "session/new", "params": {"cwd": cwd, "mcpServers": []}});
    if !send(stdin, new) {
        return Probe::Failed("the agent closed".into());
    }
    let reply = match answer(stdin, inbox, 2, deadline) {
        Ok(v) => v,
        Err(e) => return Probe::Failed(e),
    };
    if let Some(e) = reply.get("error").filter(|e| !e.is_null()) {
        return if signed_out(e) {
            Probe::SignedOut
        } else {
            Probe::Failed(e["message"].as_str().unwrap_or("session/new failed").to_owned())
        };
    }
    let result = &reply["result"];
    let Some(sid) = result["sessionId"].as_str().filter(|s| !s.is_empty()) else {
        return Probe::Failed("missing session id".into());
    };
    let initial = controls(result);
    let mut models = super::controls_models(provider, &initial).unwrap_or_default();
    // A session says only what the model it runs takes, so ask for each one. OpenCode answers
    // at once and lists many; it also remembers the last model set, so put the first one back.
    if let Some(model_ctl) = initial.iter().find(|c| c.kind == crate::thread::ControlKind::Model)
        && model_ctl.id != super::acp::MODEL_ID
    {
        let others = || model_ctl.choices.iter().map(|ch| ch.value.as_str()).filter(|v| *v != model_ctl.current);
        let mut asked: Vec<&str> = others().filter(|v| Some(*v) == focus_model).collect();
        if provider == "opencode" {
            asked.extend(others().filter(|v| Some(*v) != focus_model));
        }
        let until = deadline.min(Instant::now() + MODEL_TIME);
        let mut id = 10;
        let mut set = |value: &str, until: Instant| {
            id += 1;
            let req = json!({
                "jsonrpc": "2.0", "id": id, "method": "session/set_config_option",
                "params": {"sessionId": sid, "configId": model_ctl.id, "value": value},
            });
            if !send(stdin, req) {
                return None;
            }
            answer(stdin, inbox, id, until).ok()
        };
        let changed = !asked.is_empty();
        for want in asked {
            let Some(v) = set(want, until) else { break };
            if v.get("error").is_some_and(|e| !e.is_null()) || !v["result"]["configOptions"].is_array() {
                continue;
            }
            let efforts: Vec<String> = super::acp::config_controls(&v["result"]["configOptions"])
                .iter()
                .find(|c| c.kind == crate::thread::ControlKind::Effort)
                .map(|c| c.choices.iter().map(|ch| ch.value.clone()).collect())
                .unwrap_or_default();
            if let Some(m) = models.iter_mut().find(|m| m.id == want) {
                m.efforts = efforts;
            }
        }
        if changed {
            let _ = set(&model_ctl.current, Instant::now() + Duration::from_secs(2));
        }
    }
    if let Some(method) = cleanup {
        let req = json!({ "jsonrpc": "2.0", "id": 4, "method": method, "params": { "sessionId": sid } });
        if send(stdin, req) {
            let _ = answer(stdin, inbox, 4, Instant::now() + Duration::from_secs(2));
        }
    }
    Probe::Ready(models)
}

/// ACP's `auth_required` is -32000; agents that word it themselves still say so.
fn signed_out(error: &Value) -> bool {
    if error["code"].as_i64() == Some(-32000) {
        return true;
    }
    let m = error["message"].as_str().unwrap_or("").to_ascii_lowercase();
    ["auth", "log in", "login", "sign in", "signed in", "credential"].iter().any(|w| m.contains(w))
}

// The agents here are shell-script stand-ins.
#[cfg(all(test, unix))]
mod tests {
    use super::*;
    use std::os::unix::fs::PermissionsExt;

    /// A fake ACP agent: `session` is what it answers to `session/new` (after the `id`).
    fn fake(name: &str, session: &str) -> std::path::PathBuf {
        let dir = std::env::temp_dir().join(format!("molly-probe-test-{name}-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("agent");
        let body = format!(
            r#"#!/bin/bash
while read -r line; do
  id=$(sed -n 's/.*"id":\([0-9]*\),"method".*/\1/p' <<< "$line")
  case "$line" in
    *'"method":"initialize"'*) echo '{{"jsonrpc":"2.0","id":'$id',"result":{{"protocolVersion":1,"agentCapabilities":{{}},"authMethods":[]}}}}';;
    *'"method":"session/new"'*)
      printf '%s\n' "$PWD" > "$0.cwd"
      mkdir -p cache
      touch cache/marker
      echo '{{"jsonrpc":"2.0","id":'$id',{session}}}';;
  esac
done
"#
        );
        std::fs::write(&path, body).unwrap();
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755)).unwrap();
        path
    }

    fn probe(bin: &Path) -> Probe {
        run("cursor", bin, &[], &[], std::env::var_os("PATH").unwrap_or_default(), Duration::from_secs(10))
    }

    #[test]
    fn a_failed_acp_probe_removes_its_scratch_files() {
        let bin = fake("probe-files", r#""error":{"code":-32000,"message":"Sign in"}"#);
        assert_eq!(probe(&bin), Probe::SignedOut);
        let cwd = std::fs::read_to_string(bin.with_extension("cwd")).unwrap();
        assert!(!Path::new(cwd.trim_end()).exists(), "{cwd}");
    }

    #[test]
    fn a_signed_in_agent_reports_its_models_without_a_chat() {
        let bin = fake(
            "ready",
            r#""result":{"sessionId":"s1","models":{"currentModelId":"fast","availableModels":[{"modelId":"fast","name":"Fast one"},{"modelId":"deep","name":"Deep one"}]}}"#,
        );
        let Probe::Ready(models) = probe(&bin) else { panic!("signed in") };
        assert_eq!(
            models.iter().map(|m| (m.id.as_str(), m.name.as_str(), m.provider)).collect::<Vec<_>>(),
            [("fast", "Fast one", "cursor"), ("deep", "Deep one", "cursor")]
        );
    }

    #[test]
    fn an_agent_that_wants_sign_in_reads_as_signed_out() {
        let bin = fake("out", r#""error":{"code":-32000,"message":"Authentication required"}"#);
        assert_eq!(probe(&bin), Probe::SignedOut);
    }

    #[test]
    fn an_agent_with_no_model_setting_is_ready_with_no_list() {
        let bin = fake("bare", r#""result":{"sessionId":"s1"}"#);
        assert_eq!(probe(&bin), Probe::Ready(Vec::new()));
    }

    #[test]
    fn a_reply_without_a_session_id_does_not_mark_the_agent_ready() {
        for (name, reply) in [
            ("missing-id", r#""result":{}"#),
            ("empty-id", r#""result":{"sessionId":""}"#),
            ("wrong-id-type", r#""result":{"sessionId":1}"#),
        ] {
            let out = probe(&fake(name, reply));
            assert!(matches!(out, Probe::Failed(_)), "{name}: {out:?}");
        }
    }

    #[test]
    fn a_silent_or_broken_agent_fails_instead_of_hanging() {
        let dir = std::env::temp_dir().join(format!("molly-probe-test-silent-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let bin = dir.join("agent");
        std::fs::write(&bin, "#!/bin/bash\nsleep 30\n").unwrap();
        std::fs::set_permissions(&bin, std::fs::Permissions::from_mode(0o755)).unwrap();
        let started = Instant::now();
        let out =
            run("cursor", &bin, &[], &[], std::env::var_os("PATH").unwrap_or_default(), Duration::from_millis(600));
        assert!(matches!(out, Probe::Failed(_)), "{out:?}");
        assert!(started.elapsed() < Duration::from_secs(5));
        assert!(matches!(probe(Path::new("/nonexistent/agent")), Probe::Failed(_)));
    }

    #[test]
    fn auth_errors_read_as_signed_out() {
        assert!(signed_out(&json!({"code": -32000, "message": "x"})));
        assert!(signed_out(&json!({"code": -32603, "message": "Please log in first"})));
        assert!(!signed_out(&json!({"code": -32603, "message": "disk full"})));
    }

    #[test]
    fn a_timed_out_probe_stops_its_helpers() {
        let dir = std::env::temp_dir().join(format!("molly-probe-helpers-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let bin = dir.join("agent");
        let ready = dir.join("ready");
        let survived = dir.join("survived");
        std::fs::write(&bin, "#!/bin/sh\n(sleep 2; touch \"$2\") &\ntouch \"$1\"\nwait\n").unwrap();
        std::fs::set_permissions(&bin, std::fs::Permissions::from_mode(0o755)).unwrap();
        let outcome = run(
            "cursor",
            &bin,
            &[ready.to_str().unwrap(), survived.to_str().unwrap()],
            &[],
            std::env::var_os("PATH").unwrap_or_default(),
            Duration::from_millis(600),
        );
        assert!(matches!(outcome, Probe::Failed(_)));
        assert!(ready.is_file(), "the harness must start its helper before the deadline");
        std::thread::sleep(Duration::from_secs(2));
        let helper_survived = survived.is_file();
        std::fs::remove_dir_all(&dir).unwrap();
        assert!(!helper_survived, "the helper ran after the probe ended");
    }

    #[test]
    fn a_probe_reads_efforts_for_the_selected_model_when_it_differs_from_default() {
        let dir = std::env::temp_dir().join(format!("molly-probe-test-focus-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let bin = dir.join("agent");
        let body = r#"#!/bin/bash
while read -r line; do
  id=$(sed -n 's/.*"id":\([0-9]*\),"method".*/\1/p' <<< "$line")
  case "$line" in
    *'"method":"initialize"'*)
      echo '{"jsonrpc":"2.0","id":'$id',"result":{"protocolVersion":1,"agentCapabilities":{},"authMethods":[]}}';;
    *'"method":"session/new"'*)
      echo '{"jsonrpc":"2.0","id":'$id',"result":{"sessionId":"s1","configOptions":[{"id":"model","name":"Model","category":"model","type":"select","currentValue":"gemma","options":[{"value":"gemma","name":"Gemma"},{"value":"deepseek","name":"DeepSeek"}]}]}}';;
    *'"method":"session/set_config_option"'*)
      echo "$line" >> "$0.asked"
      echo '{"jsonrpc":"2.0","id":'$id',"result":{"configOptions":[{"id":"model","name":"Model","category":"model","type":"select","currentValue":"deepseek","options":[{"value":"gemma","name":"Gemma"},{"value":"deepseek","name":"DeepSeek"}]},{"id":"effort","name":"Effort","category":"thought_level","type":"select","currentValue":"default","options":[{"value":"low","name":"Low"},{"value":"medium","name":"Medium"},{"value":"high","name":"High"},{"value":"default","name":"Default"}]}]}}';;
  esac
done
"#;
        std::fs::write(&bin, body).unwrap();
        std::fs::set_permissions(&bin, std::fs::Permissions::from_mode(0o755)).unwrap();
        let Probe::Ready(models) = run_for_model(
            "opencode",
            &bin,
            &[],
            &[],
            std::env::var_os("PATH").unwrap_or_default(),
            Duration::from_secs(10),
            Some("deepseek"),
        ) else {
            panic!("expected ready probe");
        };
        let asked = std::fs::read_to_string(bin.with_extension("asked")).unwrap_or_default();
        let _ = std::fs::remove_dir_all(&dir);
        assert!(models[0].provider_default && models[0].efforts.is_empty());
        assert_eq!(models[1].id, "deepseek");
        assert_eq!(models[1].efforts, ["low", "medium", "high", "default"]);
        let last = asked.lines().last().unwrap_or_default();
        assert!(last.contains(r#""value":"gemma""#), "the agent's own model is put back: {asked}");
    }

    #[test]
    fn a_probe_deletes_its_scratch_session_when_supported() {
        let dir = std::env::temp_dir().join(format!("molly-probe-test-delete-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let bin = dir.join("agent");
        let log = dir.join("rpc.log");
        let body = format!(
            r#"#!/bin/bash
while read -r line; do
  echo "$line" >> "{}"
  id=$(sed -n 's/.*"id":\([0-9]*\),"method".*/\1/p' <<< "$line")
  case "$line" in
    *'"method":"initialize"'*)
      echo '{{"jsonrpc":"2.0","id":'$id',"result":{{"protocolVersion":1,"agentCapabilities":{{"sessionCapabilities":{{"delete":{{}}}}}},"authMethods":[]}}}}';;
    *'"method":"session/new"'*)
      echo '{{"jsonrpc":"2.0","id":'$id',"result":{{"sessionId":"scratch-1","configOptions":[]}}}}';;
    *'"method":"session/delete"'*)
      echo '{{"jsonrpc":"2.0","id":'$id',"result":{{}}}}';;
  esac
done
"#,
            log.display()
        );
        std::fs::write(&bin, body).unwrap();
        std::fs::set_permissions(&bin, std::fs::Permissions::from_mode(0o755)).unwrap();
        let outcome =
            run("opencode", &bin, &[], &[], std::env::var_os("PATH").unwrap_or_default(), Duration::from_secs(10));
        let recorded = std::fs::read_to_string(&log).unwrap_or_default();
        let _ = std::fs::remove_dir_all(&dir);
        assert!(matches!(outcome, Probe::Ready(_)));
        assert!(recorded.contains(r#""method":"session/delete""#), "probe must delete its scratch session: {recorded}");
        assert!(
            recorded.contains(r#""sessionId":"scratch-1""#),
            "delete must target the scratch session id: {recorded}"
        );
    }
}
