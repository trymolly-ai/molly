//! The agent pipeline end to end against fake agents that speak each real protocol: Claude
//! Code's stream-json control channel, Codex's app-server JSON-RPC, and ACP (with Molly
//! serving files, terminals and sign-in back to the agent).

use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use super::*;
use crate::tests::hermetic;
use crate::thread::{ApprovalState, Choice, ControlKind, Item, PlanStatus, TerminalLogin, ThreadStatus, ToolState};

#[test]
fn a_saved_image_attachment_replaced_by_a_special_file_is_not_inlined() {
    let dir = scratch("image-special");
    let path = dir.join("a.png");
    std::fs::write(&path, crate::file_kinds::tests::PNG_1X1).unwrap();
    let attachment = Attachment::from_path(&path).unwrap();
    std::fs::remove_file(&path).unwrap();
    std::os::unix::fs::symlink("/dev/null", &path).unwrap();
    assert!(super::image_base64(&attachment).is_none());
}

/// A temporary folder removed when the test ends.
struct Scratch(PathBuf);

impl std::ops::Deref for Scratch {
    type Target = Path;
    fn deref(&self) -> &Path {
        &self.0
    }
}

impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn scratch(name: &str) -> Scratch {
    let dir = std::env::temp_dir().join(format!("molly-test-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    // Resolve /var → /private/var so paths the agent reports match the workspace.
    Scratch(dir.canonicalize().unwrap())
}

fn script(dir: &Path, name: &str, body: &str) -> PathBuf {
    use std::os::unix::fs::PermissionsExt;
    let path = dir.join(name);
    std::fs::write(&path, format!("#!/bin/bash\n{body}")).unwrap();
    std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755)).unwrap();
    path
}

fn with_harness(provider: &str, bin: PathBuf, cwd: &Path) -> Molly {
    let mut s = hermetic();
    let p = s.providers.iter_mut().find(|p| p.id == provider).unwrap();
    p.path = Some(bin);
    p.installed = true;
    p.enabled = true;
    s.projects.push(crate::state::Project { id: 1, name: "fixture".into(), path: cwd.to_string_lossy().into_owned() });
    s.active_project = Some(1);
    s
}

/// The id of the thread's newest pending approval.
fn pending_id(s: &Molly) -> String {
    s.threads[0]
        .items
        .iter()
        .rev()
        .find_map(|i| match i {
            Item::Approval { request_id, state: ApprovalState::Pending, .. } => Some(request_id.clone()),
            _ => None,
        })
        .expect("a pending approval")
}

#[test]
fn account_login_is_isolated_and_switches_only_after_success() {
    let dir = scratch("account-login");
    let bin = script(
        &dir,
        "codex",
        r#"
        test "$#" = 2 && test "$1" = login && test "$2" = --with-api-key || exit 1
        test -d "$CODEX_HOME" && test "$(cat)" = fixture-key || exit 1
    "#,
    );
    let mut s = with_harness("codex", bin, &dir);
    s.store = Some(crate::store::Store::open_at(dir.join("data")).0);
    s.settings.provider_env.insert("codex".into(), vec![("OPENAI_API_KEY".into(), "default-only".into())]);
    s.open_settings(crate::state::SettingsSection::Providers);
    s.open_account_form("codex");
    s.account_form.name = rune::TextEdit::new("Work");
    s.account_form.using_key = true;
    s.account_form.key = rune::TextEdit::new("fixture-key");
    s.start_account_login("codex", false);
    assert!(s.account_form.key.text.is_empty());
    let work = s.active_account("codex").unwrap().clone();
    assert_eq!(work.label, "Work");
    assert!(!serde_json::to_string(&s.settings).unwrap().contains("fixture-key"));
    assert_eq!(s.provider_vars("codex"), [("CODEX_HOME".into(), work.dir.clone())]);
    // A key that couldn't be saved asks for it again where it was typed, and keeps the name.
    s.open_account_form("codex");
    s.account_form.name = rune::TextEdit::new("Home");
    s.account_form.using_key = true;
    s.account_form.key = rune::TextEdit::new("wrong-key");
    s.start_account_login("codex", false);
    assert_eq!(s.accounts_of("codex").len(), 1);
    assert_eq!(s.overlay, Some(crate::state::Overlay::AddAccount("codex")));
    assert_eq!(
        (s.account_form.name.text.as_str(), s.account_form.key.text.as_str(), s.account_form.using_key),
        ("Home", "", true)
    );
    assert!(s.account_form.error.is_some() && s.toast.is_none());
    s.open_account_form("codex");
    s.start_account_login("codex", false);
    let id = s.visible_shell().unwrap().id;
    assert_eq!(s.active_account("codex"), Some(&work));
    s.close_terminal(id);
    s.finish_account_login(id, true);
    assert_eq!(s.accounts_of("codex"), std::slice::from_ref(&work));
    s.open_account_form("codex");
    s.start_account_login("codex", false);
    let id = s.visible_shell().unwrap().id;
    s.finish_account_login(id, true);
    assert_eq!(s.accounts_of("codex").len(), 2);
    let second = s.active_account("codex").unwrap();
    assert_ne!(second.id, work.id);
    assert_ne!(second.dir, work.dir);
    s.use_provider_account("codex", None);
    assert_eq!(s.provider_vars("codex"), [("OPENAI_API_KEY".into(), "default-only".into())]);
}

fn wait_until(s: &mut Molly, what: &str, done: impl Fn(&Molly) -> bool) {
    let deadline = Instant::now() + Duration::from_secs(10);
    loop {
        s.drain_jobs();
        s.drain_agent_events();
        if done(s) {
            return;
        }
        assert!(Instant::now() < deadline, "timed out waiting for {what}: {:?}", s.threads.first().map(|t| &t.items));
        std::thread::sleep(Duration::from_millis(10));
    }
}

fn send(s: &mut Molly, text: &str) {
    s.composer.text = text.into();
    s.send_composer();
}

fn read(dir: &Path, file: &str) -> String {
    std::fs::read_to_string(dir.join(file)).unwrap_or_default()
}

const FAKE_CLAUDE: &str = r#"
here="$(dirname "$0")"
echo "$@" >> "$here/args.log"
case "$*" in *"--resume gone"*) gone=1;; esac
while read -r line; do
  case "$line" in
    *'"subtype":"initialize"'*)
      echo '{"type":"control_response","response":{"subtype":"success","request_id":"molly-init","response":{"commands":[{"name":"review","description":"Review a PR (user)","descriptionEnding":" (user)","argumentHint":"<pr>"}],"models":[{"value":"default","displayName":"Default"},{"value":"opus","displayName":"Opus 5.5","isDefault":true,"supportedEffortLevels":["low","high"]},{"value":"old","displayName":"Old","overflow":true}]}}}'
      continue;;
    *'"subtype":"interrupt"'*)
      echo '{"type":"result","subtype":"error_during_execution","is_error":true}'
      continue;;
    *'"type":"control_request"'*)
      echo "$line" >> "$here/controls.log"
      continue;;
  esac
  if [ -n "$gone" ]; then
    echo 'No conversation found with session ID: gone' >&2
    echo '{"type":"result","subtype":"error_during_execution","is_error":true,"num_turns":0,"errors":["No conversation found with session ID: gone"],"startup_failure_reason":"resume_target_not_found"}'
    exit 0
  fi
  echo "$line" >> "$here/asked.log"
  case "$line" in
    *'slow'*)
      echo '{"type":"system","subtype":"init","session_id":"sess-1"}'
      echo '{"type":"assistant","message":{"content":[{"type":"tool_use","id":"tu9","name":"Bash","input":{"command":"sleep 30"}}]},"parent_tool_use_id":null}'
      continue;;
    *'half a reply'*)
      echo '{"type":"system","subtype":"init","session_id":"sess-1"}'
      echo '{"type":"stream_event","event":{"type":"content_block_delta","index":0,"delta":{"type":"text_delta","text":"The first half"}},"parent_tool_use_id":null}'
      continue;;
    *'ask me'*)
      echo '{"type":"system","subtype":"init","session_id":"sess-1"}'
      echo '{"type":"control_request","request_id":"req-q","request":{"subtype":"can_use_tool","tool_name":"AskUserQuestion","input":{"questions":[{"question":"Color?","header":"Color","multiSelect":false,"options":[{"label":"Red","description":"Warm"},{"label":"Blue","description":"Cool"}]},{"question":"Size?","header":"Size","multiSelect":false,"options":[{"label":"Small","description":"S"},{"label":"Large","description":"L"}]}]}}}'
      read -r answer
      echo "$answer" >> "$here/answers.log"
      echo '{"type":"result","subtype":"success","is_error":false,"result":"noted"}'
      continue;;
    *'form me'*)
      echo '{"type":"system","subtype":"init","session_id":"sess-1"}'
      echo '{"type":"control_request","request_id":"req-f","request":{"subtype":"elicitation","mcp_server_name":"github","message":"Which repository?","mode":"form","requested_schema":{"type":"object","properties":{"repo":{"type":"string","title":"Repository"},"private":{"type":"boolean","default":false}},"required":["repo"]}}}'
      read -r answer
      echo "$answer" >> "$here/answers.log"
      echo '{"type":"result","subtype":"success","is_error":false,"result":"made it"}'
      continue;;
    *'delegate'*)
      echo '{"type":"system","subtype":"init","session_id":"sess-1"}'
      echo '{"type":"assistant","message":{"content":[{"type":"tool_use","id":"task1","name":"Task","input":{"description":"Find callers","prompt":"Find every caller"}}]},"parent_tool_use_id":null}'
      echo '{"type":"assistant","message":{"content":[{"type":"text","text":"Looking around"},{"type":"tool_use","id":"sub1","name":"Grep","input":{"pattern":"fetch_json"}}]},"parent_tool_use_id":"task1"}'
      echo '{"type":"user","message":{"content":[{"type":"tool_result","tool_use_id":"sub1","content":"3 matches"}]},"parent_tool_use_id":"task1"}'
      echo '{"type":"assistant","message":{"content":[{"type":"tool_use","id":"sub2","name":"Read","input":{"file_path":"'"$PWD"'/a.txt"}}]},"parent_tool_use_id":"task1"}'
      echo '{"type":"user","message":{"content":[{"type":"tool_result","tool_use_id":"sub2","content":"nope","is_error":true}]},"parent_tool_use_id":"task1"}'
      echo '{"type":"user","message":{"content":[{"type":"tool_result","tool_use_id":"task1","content":[{"type":"text","text":"Two callers"}]}]},"parent_tool_use_id":null}'
      echo '{"type":"result","subtype":"success","is_error":false,"result":"done"}'
      continue;;
    *'look at this'*|*'Try the failed step again'*)
      echo "$line" >> "$here/prompts.log"
      echo '{"type":"system","subtype":"init","session_id":"sess-1"}'
      echo '{"type":"result","subtype":"success","is_error":false,"result":"seen"}'
      continue;;
    *'retry me'*)
      echo '{"type":"system","subtype":"init","session_id":"sess-1"}'
      echo '{"type":"system","subtype":"api_retry","attempt":2,"max_retries":10,"retry_delay_ms":4200,"error_status":529,"error":"overloaded"}'
      while [ ! -f "$here/go" ]; do sleep 0.05; done
      echo '{"type":"assistant","message":{"content":[{"type":"text","text":"Made it"}]},"parent_tool_use_id":null}'
      echo '{"type":"result","subtype":"success","is_error":false,"result":"Made it"}'
      continue;;
    *'withdraw'*)
      echo '{"type":"system","subtype":"init","session_id":"sess-1"}'
      echo '{"type":"control_request","request_id":"req-w","request":{"subtype":"can_use_tool","tool_name":"Bash","input":{"command":"ls"}}}'
      echo '{"type":"control_cancel_request","request_id":"req-w"}'
      echo '{"type":"result","subtype":"success","is_error":false,"result":"moved on"}'
      continue;;
  esac
  echo '{"type":"system","subtype":"init","session_id":"sess-1"}'
  echo '{"type":"stream_event","event":{"type":"content_block_delta","index":0,"delta":{"type":"thinking_delta","thinking":"Think"}},"parent_tool_use_id":null}'
  echo '{"type":"assistant","message":{"content":[{"type":"thinking","thinking":"Thinking it over"}]},"parent_tool_use_id":null}'
  echo '{"type":"stream_event","event":{"type":"content_block_delta","index":0,"delta":{"type":"text_delta","text":"Hel"}},"parent_tool_use_id":null}'
  echo '{"type":"assistant","message":{"content":[{"type":"text","text":"Hello **there**"}],"usage":{"input_tokens":10,"cache_read_input_tokens":90,"output_tokens":100}},"parent_tool_use_id":null}'
  echo '{"type":"assistant","message":{"content":[{"type":"tool_use","id":"td1","name":"TodoWrite","input":{"todos":[{"content":"Say hi","status":"in_progress"},{"content":"Wrap up","status":"pending"}]}}]},"parent_tool_use_id":null}'
  echo '{"type":"user","message":{"content":[{"type":"tool_result","tool_use_id":"td1","content":"ok"}]},"parent_tool_use_id":null}'
  echo '{"type":"assistant","message":{"content":[{"type":"tool_use","id":"tu1","name":"Edit","input":{"file_path":"'"$PWD"'/a.txt","old_string":"one","new_string":"two"}}]},"parent_tool_use_id":null}'
  echo '{"type":"control_request","request_id":"req-1","request":{"subtype":"can_use_tool","tool_name":"Edit","input":{"file_path":"'"$PWD"'/a.txt","old_string":"one","new_string":"two"},"permission_suggestions":[{"type":"setMode","mode":"acceptEdits","destination":"session"}]}}'
  read -r answer
  echo "$answer" >> "$here/answers.log"
  echo '{"type":"user","message":{"content":[{"type":"tool_result","tool_use_id":"tu1","content":"edited","is_error":false}]},"parent_tool_use_id":null}'
  echo '{"type":"result","subtype":"success","is_error":false,"result":"done","modelUsage":{"opus":{"contextWindow":1000}}}'
done
"#;

#[test]
fn claude_streams_reasoning_plans_diffs_and_answers_with_the_clis_own_options() {
    let dir = scratch("claude");
    let bin = script(&dir, "claude", FAKE_CLAUDE);
    let mut s = with_harness("claude", bin, &dir);
    s.selected_model = Some("claude-haiku-5-5".into());
    send(&mut s, "Say hello");

    let tid = s.active_thread.expect("thread created");
    assert_eq!(s.threads[0].provider, "claude");
    wait_until(&mut s, "the approval request", |s| s.threads[0].has_pending_approval());
    let t = &s.threads[0];
    assert_eq!(t.status, ThreadStatus::Waiting);
    assert!(t.items.contains(&Item::Thought { text: "Thinking it over".into() }), "{:?}", t.items);
    assert!(t.items.contains(&Item::Assistant { text: "Hello **there**".into() }));
    assert!(t.items.iter().any(
        |i| matches!(i, Item::Plan { entries } if entries.len() == 2 && entries[0].status == PlanStatus::InProgress)
    ));
    assert!(t.tool("td1").is_none(), "the todo list shows as the plan, not a tool row");
    assert!(
        matches!(t.tool("tu1"), Some(Item::Tool { diffs, .. }) if diffs[0].patch == "-one\n+two" && diffs[0].path == "a.txt")
    );
    let Some(Item::Approval { options, diffs, .. }) = t.items.iter().find(|i| matches!(i, Item::Approval { .. }))
    else {
        panic!("approval card");
    };
    let ids: Vec<&str> = options.iter().map(|o| o.id.as_str()).collect();
    assert_eq!(ids, ["allow", "allow_always", "deny"], "the CLI's suggestions add Always allow");
    assert_eq!(diffs.len(), 1);
    assert_eq!(t.commands[0].name, "review");
    assert_eq!(t.commands[0].description, "Review a PR");
    let claude_models: Vec<&str> =
        s.models.iter().filter(|m| m.provider == "claude" && !m.auto).map(|m| m.id.as_str()).collect();
    assert_eq!(
        claude_models,
        ["opus", "old", "claude-haiku-5-5"],
        "the CLI's own list, overflow last, then the model this chat still uses"
    );

    s.answer_approval(tid, "req-1", "allow_always");
    wait_until(&mut s, "the turn to finish", |s| !s.agents.is_running(tid));
    let t = &s.threads[0];
    assert_eq!(t.status, ThreadStatus::Idle);
    assert_eq!(t.session_id.as_deref(), Some("sess-1"));
    assert!(matches!(t.tool("tu1"), Some(Item::Tool { state: ToolState::Done, output, .. }) if output == "edited"));
    assert!(t.items.iter().any(|i| matches!(i, Item::Approval { state: ApprovalState::Allowed, .. })));
    let usage = t.usage.clone().expect("usage");
    assert_eq!((usage.used, usage.size), (200, 1000));

    let answers = read(&dir, "answers.log");
    assert!(answers.contains(r#""behavior":"allow""#), "{answers}");
    assert!(answers.contains(r#""updatedPermissions":[{"#), "{answers}");
    assert!(answers.contains(r#""request_id":"req-1""#), "{answers}");
    let args = read(&dir, "args.log");
    assert!(args.contains("--permission-mode manual"), "{args}");
    assert!(args.contains("--permission-prompt-tool stdio"), "{args}");
    assert!(args.contains("--model claude-haiku-5-5"), "{args}");
}

#[test]
fn claude_switches_mode_in_place_and_restarts_only_for_effort() {
    let dir = scratch("claude-modes");
    let bin = script(&dir, "claude", FAKE_CLAUDE);
    let mut s = with_harness("claude", bin, &dir);
    send(&mut s, "slow task");
    let tid = s.active_thread.unwrap();
    wait_until(&mut s, "the tool to start", |s| s.threads[0].tool("tu9").is_some());
    assert_eq!(s.threads[0].status, ThreadStatus::Working);

    s.stop_active_turn();
    wait_until(&mut s, "the stop", |s| !s.agents.is_running(tid));
    let t = &s.threads[0];
    assert!(matches!(t.tool("tu9"), Some(Item::Tool { state: ToolState::Stopped, .. })));
    assert!(t.items.iter().any(|i| matches!(i, Item::Notice { text, error: false, .. } if text == "Stopped")));

    // Plan mode and a model change apply to the running session (models from the CLI's list).
    s.mode = InteractionMode::Plan;
    s.choose_model("opus");
    send(&mut s, "Say hello");
    wait_until(&mut s, "the approval", |s| s.threads[0].has_pending_approval());
    let controls = read(&dir, "controls.log");
    assert!(controls.contains(r#""mode":"plan""#), "{controls}");
    assert!(controls.contains(r#""model":"opus""#), "{controls}");
    assert_eq!(read(&dir, "args.log").lines().count(), 1, "no restart for mode or model");
    s.answer_approval(tid, "req-1", "deny");
    wait_until(&mut s, "the second turn", |s| !s.agents.is_running(tid));
    assert!(read(&dir, "answers.log").contains(r#""behavior":"deny""#));

    // Effort is a launch flag: the next turn restarts the CLI on the same session.
    s.effort = "low".to_owned();
    send(&mut s, "Say hello");
    wait_until(&mut s, "the third approval", |s| s.threads[0].has_pending_approval());
    let args = read(&dir, "args.log");
    let second = args.lines().nth(1).expect("harness restarted");
    assert!(second.contains("--resume sess-1"), "{second}");
    assert!(second.contains("--effort low"), "{second}");
    assert!(second.contains("--permission-mode plan"), "{second}");
}

/// Full access is a launch opt-in for Claude Code: entering or leaving it restarts the CLI on
/// the same conversation; the other modes switch in place.
#[test]
fn claude_restarts_to_enter_or_leave_full_access() {
    let dir = scratch("claude-bypass");
    let bin = script(&dir, "claude", FAKE_CLAUDE);
    let mut s = with_harness("claude", bin, &dir);
    send(&mut s, "look at this");
    let tid = s.active_thread.unwrap();
    wait_until(&mut s, "the first turn", |s| !s.agents.is_running(tid) && s.threads[0].session_id.is_some());
    let first = read(&dir, "args.log");
    assert!(
        first.contains("--permission-mode manual") && !first.contains("--allow-dangerously-skip-permissions"),
        "{first}"
    );

    s.set_asks(Some(tid), Permission::FullAccess);
    send(&mut s, "look at this");
    wait_until(&mut s, "the full access turn", |s| {
        !s.agents.is_running(tid) && read(&dir, "prompts.log").lines().count() == 2
    });
    let args = read(&dir, "args.log");
    let second = args.lines().nth(1).expect("harness restarted for Full access");
    assert!(second.contains("--permission-mode bypassPermissions"), "{second}");
    assert!(second.contains("--allow-dangerously-skip-permissions"), "{second}");
    assert!(second.contains("--resume sess-1"), "{second}");

    s.set_asks(Some(tid), Permission::AcceptEdits);
    send(&mut s, "look at this");
    wait_until(&mut s, "the accept edits turn", |s| {
        !s.agents.is_running(tid) && read(&dir, "prompts.log").lines().count() == 3
    });
    let args = read(&dir, "args.log");
    let third = args.lines().nth(2).expect("harness restarted leaving Full access");
    assert!(third.contains("--permission-mode acceptEdits") && third.contains("--resume sess-1"), "{third}");
    assert!(!third.contains("--allow-dangerously-skip-permissions"), "{third}");

    s.set_asks(Some(tid), Permission::Supervised);
    send(&mut s, "look at this");
    wait_until(&mut s, "the supervised turn", |s| {
        !s.agents.is_running(tid) && read(&dir, "prompts.log").lines().count() == 4
    });
    assert_eq!(read(&dir, "args.log").lines().count(), 3, "no restart between the other modes");
    assert!(read(&dir, "controls.log").contains(r#""mode":"manual""#), "switched in place");
    s.agents.close(tid);
}

#[test]
fn a_failed_step_of_the_latest_turn_can_be_tried_again() {
    let dir = scratch("retry-step");
    let bin = script(&dir, "claude", FAKE_CLAUDE);
    let mut s = with_harness("claude", bin, &dir);
    send(&mut s, "look at this");
    let tid = s.active_thread.unwrap();
    wait_until(&mut s, "the first turn", |s| !s.agents.is_running(tid) && s.threads[0].session_id.is_some());
    s.threads[0].push(Item::Tool {
        id: "t-failed".into(),
        name: "Bash".into(),
        summary: "cargo test".into(),
        state: ToolState::Failed,
        output: "exit 1".into(),
        diffs: Vec::new(),
        steps: Vec::new(),
    });
    let at = s.threads[0].items.len() - 1;
    assert!(s.can_retry_step(&s.threads[0], at));
    s.retry_step(tid, at);
    assert!(
        matches!(&s.threads[0].items[at + 1], Item::User { text, .. } if text == "Try the failed step again: Bash cargo test")
    );
    assert!(!s.can_retry_step(&s.threads[0], at), "it was asked for once");
    wait_until(&mut s, "the retry", |s| !s.agents.is_running(tid) && read(&dir, "prompts.log").lines().count() == 2);
    assert!(!s.can_retry_step(&s.threads[0], at), "a newer message came after it");
    s.agents.close(tid);
}

/// Two chats at work side by side: the one that never asks changes nothing for the other, and what
/// either started goes by it.
#[test]
fn each_chat_runs_with_its_own_answer_side_by_side() {
    let dir = scratch("asks-apart");
    let bin = script(&dir, "claude", &FAKE_CLAUDE.replacen("echo \"$@\" >>", "echo \"$MOLLY_THREAD_ID $@\" >>", 1));
    let mut s = with_harness("claude", bin, &dir);
    send(&mut s, "half a reply");
    let careful = s.active_thread.unwrap();
    s.active_thread = None;
    s.set_asks(None, Permission::FullAccess);
    send(&mut s, "half a reply");
    let free = s.active_thread.unwrap();
    wait_until(&mut s, "both at work", |s| s.threads.iter().all(|t| t.streaming.contains("first half")));
    let ran = |s: &Molly, id: usize| s.threads.iter().find(|t| t.id == id).unwrap().turn_access;
    assert_eq!(
        (ran(&s, careful), ran(&s, free)),
        (Some((Permission::Supervised, false)), Some((Permission::FullAccess, false)))
    );
    let modes: Vec<String> = read(&dir, "args.log")
        .lines()
        .filter_map(|l| Some(l.split_once("--permission-mode ")?.1.split(' ').next()?.to_owned()))
        .collect();
    assert!(
        modes.contains(&"manual".to_owned()) && modes.contains(&"bypassPermissions".to_owned()) && modes.len() == 2,
        "{modes:?}"
    );
    // The pick was for that chat. The next one starts as Settings says.
    assert_eq!((s.asks(None), s.permission), (Permission::Supervised, Permission::Supervised));
    s.permission = Permission::FullAccess;
    assert_eq!(s.asks(Some(careful)), Permission::Supervised, "Settings is about chats yet to start");
    s.agents.close(careful);
    s.agents.close(free);
}

/// Auto is Claude Code's own mode and only some models have it: the rest ask, as Supervised.
#[test]
fn auto_reaches_only_models_that_have_it() {
    let mut s = crate::tests::hermetic();
    let model = |id: &str, provider, auto_mode| models::ModelOption {
        id: id.into(),
        name: id.into(),
        provider,
        auto_mode,
        ..Default::default()
    };
    s.models = vec![model("checks", "claude", true), model("asks", "claude", false), model("gpt", "codex", false)];
    s.permission = Permission::Auto;
    assert_eq!(s.permission_for(s.asks(None), Some(&s.models[0])), Permission::Auto);
    assert_eq!(s.permission_for(s.asks(None), Some(&s.models[1])), Permission::Supervised);
    assert_eq!(s.permission_for(s.asks(None), Some(&s.models[2])), Permission::Supervised);
    assert_eq!(s.permission_for(s.asks(None), None), Permission::Supervised);
    s.permission = Permission::FullAccess;
    assert_eq!(
        s.permission_for(s.asks(None), Some(&s.models[2])),
        Permission::FullAccess,
        "the others mean the same everywhere"
    );

    s.permission = Permission::Auto;
    let mut t = crate::thread::Thread::new(1, "Chat".into(), None);
    t.provider = "claude".into();
    t.model = Some("asks".into());
    assert_eq!(s.turn_config(&t).permission, Permission::Supervised);
    t.model = Some("checks".into());
    assert_eq!(s.turn_config(&t).permission, Permission::Auto);
}

#[test]
fn worktree_can_be_retried_after_a_blocked_parent_folder() {
    let dir = scratch("blocked-worktree-parent");
    let repo = dir.join("repo");
    std::fs::create_dir(&repo).unwrap();
    let git = |args: &[&str]| {
        let out = git_command().args(args).current_dir(&repo).output().unwrap();
        assert!(out.status.success(), "git {args:?}: {}", String::from_utf8_lossy(&out.stderr));
        String::from_utf8_lossy(&out.stdout).into_owned()
    };
    git(&["init", "-q"]);
    git(&[
        "-c",
        "user.name=Molly",
        "-c",
        "user.email=molly@example.invalid",
        "-c",
        "commit.gpgsign=false",
        "commit",
        "--allow-empty",
        "-qm",
        "start",
    ]);

    let worktrees = dir.join("worktrees");
    std::fs::create_dir(&worktrees).unwrap();
    let parent = worktrees.join("repo");
    std::fs::write(&parent, "blocked").unwrap();
    let create = || create_worktree_in(repo.to_str().unwrap(), 42, "Retry", &worktrees, None);
    assert!(create().is_err());
    assert!(git(&["branch", "--list", "molly/*"]).is_empty());
    assert_eq!(std::fs::read_to_string(&parent).unwrap(), "blocked");
    std::fs::remove_file(&parent).unwrap();
    #[cfg(target_os = "linux")]
    {
        std::fs::create_dir(&parent).unwrap();
        let destination = parent.join("retry-42");
        std::fs::create_dir(&destination).unwrap();
        let blocker = destination.join("keep");
        std::fs::write(&blocker, "blocked").unwrap();
        assert!(create().is_err());
        assert!(git(&["branch", "--list", "molly/*"]).is_empty());
        assert_eq!(std::fs::read_to_string(&blocker).unwrap(), "blocked");
        std::fs::remove_file(blocker).unwrap();
    }
    let (path, branch, reused) = create().unwrap();
    assert!(!reused);
    assert_eq!(branch, "molly/retry-42");
    assert!(Path::new(&path).join(".git").is_file());
    assert_eq!(create().unwrap(), (path.clone(), branch.clone(), true));
    std::fs::remove_dir_all(&path).unwrap();
    assert_eq!(create().unwrap(), (path.clone(), branch.clone(), true));
    git(&["worktree", "remove", &path]);
    std::fs::create_dir(&path).unwrap();
    let unrelated = Path::new(&path).join("keep");
    std::fs::write(&unrelated, "unrelated").unwrap();
    assert!(create().unwrap_err().contains("Something else is in its folder"));
    assert_eq!(std::fs::read_to_string(unrelated).unwrap(), "unrelated");
    std::fs::remove_dir_all(&path).unwrap();
    assert_eq!(create().unwrap(), (path, branch, true));
}

/// A worktree that lands after Stop: the chat takes it while nothing has run since; once a new
/// turn is under way in the project folder, the worktree and its branch go.
#[test]
fn a_worktree_landing_after_stop_is_taken_or_removed() {
    let dir = scratch("late-worktree");
    let git = |args: &[&str]| {
        let out = Command::new("git").args(args).current_dir(&*dir).output().unwrap();
        assert!(out.status.success(), "git {args:?}: {}", String::from_utf8_lossy(&out.stderr));
        String::from_utf8_lossy(&out.stdout).into_owned()
    };
    git(&["init", "-q", "-b", "main"]);
    git(&["config", "user.email", "molly@example.invalid"]);
    git(&["config", "user.name", "Molly"]);
    git(&["config", "commit.gpgsign", "false"]);
    std::fs::write(dir.join("a.txt"), "one\n").unwrap();
    git(&["add", "."]);
    git(&["commit", "-q", "-m", "start"]);
    let wt = |name: &str| {
        let path = dir.join(format!(".wt-{name}"));
        git(&["worktree", "add", "-q", "-b", &format!("molly/{name}"), path.to_str().unwrap()]);
        (path.to_string_lossy().into_owned(), format!("molly/{name}"))
    };
    let mut s = with_harness("claude", dir.join("claude"), &dir);
    let repo = dir.to_string_lossy().into_owned();
    for (id, waiting) in [(5, false), (6, true)] {
        let mut t = Thread::new(id, "Late".into(), Some(1));
        t.cwd = Some(repo.clone());
        t.prep_gen = 1;
        if waiting {
            t.preparing = Some("Working".into());
            t.held.push(Prompt::new("again", Vec::new()));
        }
        s.threads.push(t);
    }

    let (path, branch) = wt("five");
    s.worktree_ready(5, 0, Ok((path.clone(), branch.clone())));
    let t = s.threads.iter().find(|t| t.id == 5).unwrap();
    assert_eq!((t.cwd.as_deref(), t.worktree_branch.as_deref()), (Some(path.as_str()), Some(branch.as_str())));
    assert!(!s.agents.is_running(5), "nothing is sent");

    let (path, branch) = wt("six");
    s.worktree_ready(6, 0, Ok((path.clone(), branch.clone())));
    let t = s.threads.iter().find(|t| t.id == 6).unwrap();
    assert_eq!(t.cwd.as_deref(), Some(repo.as_str()), "the chat stays in the project folder");
    assert!(t.worktree_branch.is_none() && t.held.len() == 1 && t.preparing.is_some());
    assert!(!Path::new(&path).exists(), "the unused worktree is removed");
    assert!(git(&["branch", "--list", &branch]).trim().is_empty(), "with its branch");
}

#[test]
fn quitting_mid_turn_keeps_the_partial_reply_and_offers_to_send_again() {
    let dir = scratch("claude-quit");
    let bin = script(&dir, "claude", FAKE_CLAUDE);
    let root = dir.join("store");
    let mut s = with_harness("claude", bin, &dir);
    let (store, _) = crate::store::Store::open_at(root.clone());
    s.store = Some(store);
    send(&mut s, "write half a reply");
    let tid = s.active_thread.unwrap();
    wait_until(&mut s, "the partial reply", |s| s.threads[0].streaming == "The first half");
    assert!(s.agents.is_running(tid));
    // A second chat holds a message that never went.
    let mut held = crate::thread::Thread::new(tid + 1, "Held".into(), None);
    held.push(Item::User { text: "later".into(), attachments: Vec::new(), context: Vec::new(), checkpoint: None });
    held.preparing = Some("Working".into());
    held.held.push(Prompt::new("later", Vec::new()));
    s.threads.push(held);

    s.shutdown();
    s.store.take().unwrap().flush();

    let (_, loaded) = crate::store::Store::open_at(root);
    let items = &loaded.timelines[&tid];
    let n = items.len();
    assert!(matches!(&items[n - 2], Item::Assistant { text } if text == "The first half"), "{items:?}");
    assert!(
        matches!(&items[n - 1], Item::Notice { text, action: Some(NoticeAction::SendAgain), .. } if text == "Molly closed before Claude Code finished."),
        "{items:?}"
    );
    let items = &loaded.timelines[&(tid + 1)];
    assert!(
        matches!(items.last(), Some(Item::Notice { text, action: Some(NoticeAction::SendAgain), .. }) if text == "Not sent yet. Molly will try again on startup if the agent is ready."),
        "{items:?}"
    );
    // The message itself waits on the chat, to go when Molly opens again.
    let waiting = loaded.workspace.threads.iter().find(|t| t.id == tid + 1).expect("the held chat");
    assert_eq!(waiting.held.len(), 1);
    assert_eq!(waiting.held[0].text, "later");
}

#[test]
fn closing_while_an_agent_asks_says_so_and_claims_nothing_was_done() {
    let dir = scratch("quit-asking");
    let bin = script(&dir, "claude", FAKE_CLAUDE);
    let mut s = with_harness("claude", bin, &dir);
    send(&mut s, "ask me");
    let tid = s.active_thread.unwrap();
    wait_until(&mut s, "the question", |s| s.threads[0].has_pending_approval());
    let (store, loaded) = crate::store::Store::open_at(dir.join("data"));
    drop(loaded);
    s.store = Some(store);
    s.shutdown();
    let items = &s.threads.iter().find(|t| t.id == tid).unwrap().items;
    assert!(
        matches!(items.last(), Some(Item::Notice { text, error: false, .. }) if text == "Molly closed before you answered."),
        "{items:?}"
    );
    assert!(
        items.iter().any(|i| matches!(
            i,
            Item::Approval { state: ApprovalState::Expired, .. } | Item::Form { state: FormState::Expired, .. }
        )),
        "{items:?}"
    );
}

#[test]
fn an_agent_that_dies_mid_turn_takes_nothing_with_it() {
    let dir = scratch("dies");
    let mut s = with_harness(
        "claude",
        script(&dir, "claude", &format!("echo $$ >> \"$(dirname \"$0\")/pid.log\"\n{FAKE_CLAUDE}")),
        &dir,
    );
    send(&mut s, "half a reply");
    let id = s.active_thread.unwrap();
    wait_until(&mut s, "half a reply", |s| s.threads[0].streaming.contains("first half"));
    for text in ["look at this next", "look at this after"] {
        s.composer.text = text.into();
        s.submit_composer();
    }
    s.composer.text = "Half a thought".into();
    let pid: i32 = read(&dir, "pid.log").trim().parse().unwrap();
    assert_eq!(unsafe { libc::kill(pid, libc::SIGKILL) }, 0);
    wait_until(&mut s, "the end", |s| !s.turn_running(id));
    let t = &s.threads[0];
    assert!(
        matches!(&t.items[..], [_, Item::Assistant { text }, Item::Notice { action: Some(NoticeAction::SendAgain), .. }] if text == "The first half"),
        "{:?}",
        t.items
    );
    assert!(t.followups.len() == 2 && t.queue_access.is_none(), "what was waiting still waits: {:?}", t.followups);
    let at = t.items.len() - 1;
    // It had begun, so it's asked to go on rather than told the same thing twice.
    s.carry_on(id, at, None);
    assert!(matches!(&s.threads[0].items[at], Item::Notice { action: None, .. }));
    assert_eq!(s.threads[0].items.len(), at + 1, "it goes on in the same place");
    wait_until(&mut s, "again", |s| read(&dir, "asked.log").lines().count() == 2 && s.turn_running(id));
    let t = &s.threads[0];
    assert!(read(&dir, "args.log").lines().last().unwrap().contains("--resume sess-1"));
    let asked = read(&dir, "asked.log");
    let asked: Vec<&str> = asked.lines().collect();
    assert!(
        !asked[0].contains("The first half") && asked[1].contains("The first half"),
        "it hears what it had said: {asked:?}"
    );
    assert_eq!((t.followups.len(), t.queued.len(), s.composer.text.as_str()), (2, 1, "Half a thought"));
    s.agents.close(id);
}

const FAKE_CODEX: &str = r#"
here="$(dirname "$0")"
echo "$@" >> "$here/args.log"
idof() { sed -n 's/^{"id":\([0-9]*\),.*/\1/p' <<< "$1"; }
while read -r line; do
  id=$(idof "$line")
  case "$line" in
    *'"method":"initialize"'*)
      echo "$line" >> "$here/init.log"
      if [ -f "$here/init-fails" ]; then
        echo '{"id":'$id',"error":{"code":-32600,"message":"The config file is broken"}}'
        continue
      fi
      echo '{"id":'$id',"result":{"userAgent":"fake"}}';;
    *'"method":"model/list"'*'"cursor":"p2"'*)
      echo '{"id":'$id',"result":{"data":[{"id":"gpt-two","displayName":"GPT Two","hidden":false,"isDefault":false,"supportedReasoningEfforts":[{"reasoningEffort":"low"},{"reasoningEffort":"high"}]}],"nextCursor":null}}';;
    *'"method":"model/list"'*)
      echo '{"id":'$id',"result":{"data":[{"id":"gpt-fake","displayName":"GPT Fake","hidden":false,"isDefault":true,"serviceTiers":[{"id":"priority","name":"Fast","description":"2x speed"}],"supportedReasoningEfforts":[{"reasoningEffort":"medium"},{"reasoningEffort":"high"}]},{"id":"secret","displayName":"Hidden","hidden":true}],"nextCursor":"p2"}}';;
    *'"method":"thread/start"'*|*'"method":"thread/resume"'*)
      echo "$line" >> "$here/threads.log"
      echo '{"id":'$id',"result":{"thread":{"id":"th-1"}}}';;
    *'"method":"thread/fork"'*)
      echo "$line" >> "$here/threads.log"
      if [ -f "$here/original-gone" ]; then
        echo '{"id":'$id',"error":{"code":-32600,"message":"no rollout found for thread id theirs"}}'
        continue
      fi
      echo '{"id":'$id',"result":{"thread":{"id":"th-1"}}}';;
    *'"method":"thread/unsubscribe"'*)
      echo '{"id":'$id',"result":{"status":"unsubscribed"}}';;
    *'"method":"thread/compact/start"'*)
      echo "$line" >> "$here/compact.log"
      echo '{"id":'$id',"result":{}}'
      echo '{"method":"turn/started","params":{"threadId":"th-1","turn":{"id":"tu-c"}}}'
      echo '{"method":"thread/compacted","params":{"threadId":"th-1","turnId":"tu-c"}}'
      echo '{"method":"turn/completed","params":{"threadId":"th-1","turn":{"id":"tu-c","status":"completed","items":[]}}}';;
    *'"method":"skills/list"'*)
      echo '{"id":'$id',"result":{"data":[{"cwd":"/x","errors":[],"skills":[{"name":"trim","description":"Shorten","path":"/h/.agents/skills/trim/SKILL.md","enabled":true}]}]}}';;
    *'"method":"thread/goal/set"'*)
      echo "$line" >> "$here/goals.log"
      case "$line" in
      *'"status":"paused"'*)
        echo '{"id":'$id',"result":{"goal":{"threadId":"th-1","objective":"ship the thing","status":"paused","tokensUsed":0,"timeUsedSeconds":0,"createdAt":1,"updatedAt":1}}}';;
      *)
        echo '{"id":'$id',"result":{"goal":{"threadId":"th-1","objective":"ship the thing","status":"active","tokensUsed":0,"timeUsedSeconds":0,"createdAt":1,"updatedAt":1}}}'
        echo '{"method":"thread/goal/updated","params":{"threadId":"th-1","turnId":null,"goal":{"threadId":"th-1","objective":"ship the thing","status":"active","tokensUsed":0,"timeUsedSeconds":0,"createdAt":1,"updatedAt":1}}}'
        echo '{"method":"turn/started","params":{"threadId":"th-1","turn":{"id":"tu-g"}}}'
        echo '{"method":"item/completed","params":{"item":{"type":"agentMessage","id":"mg","text":"Shipped"}}}'
        echo '{"method":"thread/goal/updated","params":{"threadId":"th-1","turnId":"tu-g","goal":{"threadId":"th-1","objective":"ship the thing","status":"complete","tokensUsed":1200,"timeUsedSeconds":75,"createdAt":1,"updatedAt":2}}}'
        echo '{"method":"turn/completed","params":{"threadId":"th-1","turn":{"id":"tu-g","status":"completed","items":[]}}}';;
      esac;;
    *'"method":"thread/goal/get"'*)
      echo '{"id":'$id',"result":{"goal":null}}';;
    *'"method":"thread/goal/clear"'*)
      echo "$line" >> "$here/goals.log"
      echo '{"id":'$id',"result":{}}';;
    *'"method":"review/start"'*)
      echo "$line" >> "$here/review.log"
      echo '{"id":'$id',"result":{"reviewThreadId":"th-1","turn":{"id":"tu-r","status":"inProgress","items":[]}}}'
      echo '{"method":"turn/started","params":{"threadId":"th-1","turn":{"id":"tu-r"}}}'
      echo '{"method":"item/completed","params":{"item":{"type":"agentMessage","id":"mr","text":"No issues"}}}'
      echo '{"method":"turn/completed","params":{"threadId":"th-1","turn":{"id":"tu-r","status":"completed","items":[]}}}';;
    *'"method":"turn/steer"'*)
      echo "$line" >> "$here/steer.log"
      echo '{"id":'$id',"result":{"turnId":"tu-1"}}';;
    *'"method":"turn/interrupt"'*)
      echo '{"id":'$id',"result":{}}'
      echo '{"method":"turn/completed","params":{"threadId":"th-1","turn":{"id":"tu-1","status":"interrupted","items":[]}}}';;
    *'"method":"turn/start"'*)
      echo "$line" >> "$here/turns.log"
      echo '{"id":'$id',"result":{"turn":{"id":"tu-1","status":"inProgress","items":[]}}}'
      echo '{"method":"turn/started","params":{"threadId":"th-1","turn":{"id":"tu-1"}}}'
      case "$line" in *'slow'*)
        echo '{"method":"item/started","params":{"item":{"type":"commandExecution","id":"c9","command":"sleep 30","status":"inProgress"}}}'
        continue;;
      *'look at this'*)
        echo '{"method":"turn/completed","params":{"threadId":"th-1","turn":{"id":"tu-1","status":"completed","items":[]}}}'
        continue;;
      *'retry me'*)
        echo '{"method":"error","params":{"threadId":"th-1","turnId":"tu-1","willRetry":true,"error":{"message":"Reconnecting... 2/5 (stream disconnected before completion)","codexErrorInfo":"other"}}}'
        while [ ! -f "$here/go" ]; do sleep 0.05; done
        echo '{"method":"item/completed","params":{"item":{"type":"agentMessage","id":"m2","text":"Back again"}}}'
        echo '{"method":"turn/completed","params":{"threadId":"th-1","turn":{"id":"tu-1","status":"completed","items":[]}}}'
        continue;;
      *'authorize'*)
        echo '{"id":101,"method":"mcpServer/elicitation/request","params":{"threadId":"th-1","turnId":"tu-1","serverName":"linear","mode":"url","message":"Sign in to Linear","url":"https://example.com/auth","elicitationId":"e1"}}'
        read -r answer
        echo "$answer" >> "$here/forms.log"
        echo '{"method":"turn/completed","params":{"threadId":"th-1","turn":{"id":"tu-1","status":"completed","items":[]}}}'
        continue;;
      esac
      echo '{"method":"item/started","params":{"item":{"type":"commandExecution","id":"c1","command":"/bin/zsh -lc '"'"'cargo test'"'"'","status":"inProgress"}}}'
      echo '{"id":100,"method":"item/commandExecution/requestApproval","params":{"threadId":"th-1","turnId":"tu-1","itemId":"c1","command":"/bin/zsh -lc '"'"'cargo test'"'"'","reason":"needs network"}}'
      read -r answer
      echo "$answer" >> "$here/answers.log"
      echo '{"method":"item/commandExecution/outputDelta","params":{"itemId":"c1","delta":"running 1 test\n"}}'
      echo '{"method":"item/completed","params":{"item":{"type":"commandExecution","id":"c1","command":"cargo test","status":"completed","exitCode":0,"aggregatedOutput":"test ok\n"}}}'
      echo '{"method":"item/completed","params":{"item":{"type":"fileChange","id":"f1","status":"completed","changes":[{"path":"'"$PWD"'/src/lib.rs","kind":{"type":"update"},"diff":"@@ -1 +1 @@\n-old\n+new"}]}}}'
      echo '{"method":"turn/plan/updated","params":{"threadId":"th-1","turnId":"tu-1","plan":[{"step":"Run tests","status":"completed"},{"step":"Report","status":"inProgress"}]}}'
      echo '{"method":"item/reasoning/summaryTextDelta","params":{"itemId":"r1","delta":"Checking"}}'
      echo '{"method":"item/completed","params":{"item":{"type":"reasoning","id":"r1","summary":["Checking the tests"],"content":[]}}}'
      echo '{"method":"item/agentMessage/delta","params":{"itemId":"m1","delta":"po"}}'
      echo '{"method":"item/completed","params":{"item":{"type":"agentMessage","id":"m1","text":"pong"}}}'
      echo '{"method":"thread/tokenUsage/updated","params":{"threadId":"th-1","turnId":"tu-1","tokenUsage":{"last":{"totalTokens":500},"modelContextWindow":2000}}}'
      echo '{"method":"turn/completed","params":{"threadId":"th-1","turn":{"id":"tu-1","status":"completed","items":[]}}}';;
  esac
done
"#;

#[test]
fn codex_app_server_runs_turns_with_approvals_plans_and_steering() {
    let dir = scratch("codex");
    let bin = script(&dir, "codex", FAKE_CODEX);
    let mut s = with_harness("codex", bin, &dir);
    s.permission = Permission::AcceptEdits;
    s.effort = "max".to_owned();
    send(&mut s, "first");
    let tid = s.active_thread.unwrap();
    wait_until(&mut s, "the approval", |s| s.threads[0].has_pending_approval());
    let Some(Item::Approval { options, summary, .. }) =
        s.threads[0].items.iter().find(|i| matches!(i, Item::Approval { .. }))
    else {
        panic!("approval card");
    };
    assert_eq!(summary, "cargo test");
    let ids: Vec<&str> = options.iter().map(|o| o.id.as_str()).collect();
    assert_eq!(ids, ["accept", "acceptForSession", "decline", "cancel"]);
    assert_eq!(options[3].kind, crate::thread::OptionKind::RejectOnce, "stopping this turn sets no rule");

    let rid = pending_id(&s);
    assert!(rid.starts_with("codex-") && rid.ends_with("-100"), "{rid}");
    s.answer_approval(tid, &rid, "acceptForSession");
    wait_until(&mut s, "the turn", |s| !s.agents.is_running(tid));
    let t = &s.threads[0];
    assert_eq!(t.session_id.as_deref(), Some("th-1"));
    assert!(matches!(t.tool("c1"), Some(Item::Tool { name, summary, state: ToolState::Done, output, .. })
        if name == "Shell" && summary == "cargo test" && output == "test ok\n"));
    assert!(
        matches!(t.tool("f1"), Some(Item::Tool { diffs, .. }) if diffs[0].path == "src/lib.rs" && diffs[0].patch == "-old\n+new")
    );
    assert!(t.items.iter().any(|i| matches!(i, Item::Plan { entries } if entries[1].status == PlanStatus::InProgress)));
    assert!(t.items.contains(&Item::Thought { text: "Checking the tests".into() }));
    assert!(t.items.contains(&Item::Assistant { text: "pong".into() }));
    assert_eq!(t.usage.as_ref().map(|u| (u.used, u.size)), Some((500, 2000)));
    assert!(s.models.iter().any(|m| m.id == "gpt-fake"));
    assert!(s.models.iter().any(|m| m.id == "gpt-two"), "every page of model/list");
    assert!(!s.models.iter().any(|m| m.id == "secret"), "hidden models stay hidden");

    let answers = read(&dir, "answers.log");
    assert!(answers.contains(r#""decision":"acceptForSession""#), "{answers}");
    assert!(answers.contains(r#""id":100"#), "{answers}");
    let init = read(&dir, "init.log");
    assert!(init.contains(r#""name":"molly""#), "Molly identifies itself: {init}");
    assert_eq!(read(&dir, "args.log").trim(), "app-server");
    let threads = read(&dir, "threads.log");
    assert!(threads.contains(r#""method":"thread/start""#), "{threads}");
    assert!(threads.contains(r#""sandbox":"workspace-write""#), "{threads}");
    let turns = read(&dir, "turns.log");
    assert!(turns.contains(r#""sandboxPolicy":{"type":"workspaceWrite"}"#), "{turns}");
    assert!(turns.contains(r#""approvalPolicy":"on-request""#), "{turns}");
    assert!(turns.contains(r#""effort":"high""#), "Max falls back to the default model's top effort: {turns}");

    // A follow-up while a turn runs steers it; stopping interrupts it.
    send(&mut s, "slow one");
    wait_until(&mut s, "the slow turn", |s| s.threads[0].tool("c9").is_some());
    s.composer.text = "queue this by default".into();
    s.submit_composer();
    assert_eq!(s.threads[0].followups[0].text, "queue this by default");
    let steering = s.settings.followup_behavior.opposite();
    s.composer.text = "steer via the one-message override".into();
    s.submit_composer_with(steering);
    wait_until(&mut s, "the temporary steer", |_| {
        read(&dir, "steer.log").contains("steer via the one-message override")
    });
    assert_eq!(s.settings.followup_behavior, crate::state::FollowupBehavior::Queue);
    s.settings.followup_behavior = crate::state::FollowupBehavior::Steer;
    s.composer.text = "steer by default".into();
    s.submit_composer();
    wait_until(&mut s, "the default steer", |_| read(&dir, "steer.log").contains("steer by default"));
    send(&mut s, "also check docs");
    wait_until(&mut s, "the steer", |_| read(&dir, "steer.log").contains("also check docs"));
    s.stop_active_turn();
    wait_until(&mut s, "the interrupt", |s| !s.agents.is_running(tid));
    assert!(s.threads[0].items.iter().any(|i| matches!(i, Item::Notice { text, .. } if text == "Stopped")));
    assert_eq!(read(&dir, "args.log").lines().count(), 1, "one app-server for the whole chat");
}

const FAKE_ACP: &str = r#"
here="$(dirname "$0")"
echo "$@" >> "$here/args.log"
idof() { sed -n 's/^{"id":\([0-9]*\),.*/\1/p' <<< "$1"; }
out() { printf '%s\n' "$1"; }
update() { out '{"jsonrpc":"2.0","method":"session/update","params":{"sessionId":"s-1","update":'"$1"'}}'; }
while read -r line; do
  id=$(idof "$line")
  echo "$line" >> "$here/in.log"
  case "$line" in
    *'"method":"initialize"'*)
      if [ -f "$here/init-fails-once" ]; then
        rm -f "$here/init-fails-once"
        out '{"jsonrpc":"2.0","id":'$id',"error":{"code":-32603,"message":"Config file is unreadable"}}'
        continue
      fi
      out '{"jsonrpc":"2.0","id":'$id',"result":{"protocolVersion":1,"agentCapabilities":{"loadSession":true,"sessionCapabilities":{"close":{}}},"authMethods":[{"id":"oauth","name":"Log in with Example","description":"Opens your browser."},{"id":"cli-login","name":"Log in with Example CLI","_meta":{"terminal-auth":{"command":"/opt/example/bin/example","args":["login"],"label":"Example Login"}}},{"id":"tui","name":"Sign in in a terminal","type":"terminal","args":["--login"],"env":{"EXAMPLE_AUTH":"1"}}]}}';;
    *'"method":"authenticate"'*)
      # As if waiting on the browser: `slow-auth` answers only a cancel, `deaf-auth` nothing.
      if [ -f "$here/slow-auth" ] || [ -f "$here/deaf-auth" ]; then continue; fi
      rm -f "$here/needs-auth" "$here/expire-during-prompt"
      out '{"jsonrpc":"2.0","id":'$id',"result":{}}';;
    *'"method":"$/cancel_request"'*)
      if [ -f "$here/slow-auth" ]; then
        rid=$(sed -n 's/.*"requestId":\([0-9]*\).*/\1/p' <<< "$line")
        out '{"jsonrpc":"2.0","id":'$rid',"error":{"code":-32800,"message":"Sign-in was cancelled."}}'
      fi;;
    *'"method":"session/close"'*)
      out '{"jsonrpc":"2.0","id":'$id',"result":{}}';;
    *'"method":"session/new"'*|*'"method":"session/load"'*)
      if [ -f "$here/needs-auth" ]; then
        out '{"jsonrpc":"2.0","id":'$id',"error":{"code":-32000,"message":"Authentication required"}}'
        continue
      fi
      out '{"jsonrpc":"2.0","id":'$id',"result":{"sessionId":"s-1","modes":{"currentModeId":"default","availableModes":[{"id":"default","name":"Ask"},{"id":"plan","name":"Plan","description":"Read only"}]},"configOptions":[{"id":"model","name":"Model","category":"model","type":"select","currentValue":"m1","options":[{"value":"m1","name":"Model One"},{"value":"m2","name":"Model Two"}]},{"id":"fast","name":"Fast mode","type":"boolean","currentValue":false}]}}'
      update '{"sessionUpdate":"available_commands_update","availableCommands":[{"name":"review","description":"Review changes","input":{"hint":"what to review"}}]}';;
    *'"method":"session/set_config_option"'*|*'"method":"session/set_mode"'*)
      if [ -f "$here/reject-model" ] && [[ "$line" == *'"configId":"model"'* ]]; then
        out '{"jsonrpc":"2.0","id":'$id',"error":{"code":-32000,"message":"Model switch rejected"}}'
        continue
      fi
      out '{"jsonrpc":"2.0","id":'$id',"result":{}}';;
    *'"method":"session/prompt"'*)
      pid=$id
      case "$line" in
        *'"text":"/compact"'*)
          update '{"sessionUpdate":"session_info_update","_meta":{"opencode/compaction":{"status":"started"}}}'
          update '{"sessionUpdate":"session_info_update","_meta":{"opencode/compaction":{"status":"completed"}}}'
          out '{"jsonrpc":"2.0","id":'$pid',"result":{"stopReason":"end_turn"}}'
          continue;;
        *'change the draft'*)
          if [ -f "$here/expire-during-prompt" ]; then
            update '{"sessionUpdate":"agent_message_chunk","content":{"type":"text","text":"I started editing."}}'
            out '{"jsonrpc":"2.0","id":'$pid',"error":{"code":-32000,"message":"Authentication required"}}'
          else
            update '{"sessionUpdate":"agent_message_chunk","content":{"type":"text","text":"The edit finished."}}'
            out '{"jsonrpc":"2.0","id":'$pid',"result":{"stopReason":"end_turn"}}'
          fi
          continue;;
        *'look at this'*)
          out '{"jsonrpc":"2.0","id":'$pid',"result":{"stopReason":"end_turn"}}'
          continue;;
        *'check callback scope'*)
          out '{"jsonrpc":"2.0","id":70,"method":"fs/read_text_file","params":{"sessionId":"wrong","path":"'"$PWD"'/notes.txt"}}'
          read -r resp; echo "$resp" >> "$here/scope.log"
          out '{"jsonrpc":"2.0","id":71,"method":"fs/write_text_file","params":{"sessionId":"s-1","path":"'"$PWD"'/outside/../written.txt","content":"approved"}}'
          read -r resp; echo "$resp" >> "$here/scope.log"
          out '{"jsonrpc":"2.0","id":72,"method":"terminal/create","params":{"sessionId":"s-1","cwd":"'"$PWD"'/outside","command":"pwd"}}'
          read -r resp; echo "$resp" >> "$here/scope.log"
          out '{"jsonrpc":"2.0","id":'$pid',"result":{"stopReason":"end_turn"}}'
          continue;;
        *'write elsewhere'*)
          # As OpenCode writes a file: it asks with the change, then has Molly write it. After the
          # one that was allowed: the same again, more text, another file.
          out '{"jsonrpc":"2.0","id":80,"method":"session/request_permission","params":{"sessionId":"s-1","toolCall":{"toolCallId":"w1","title":"seeds.md","kind":"edit","status":"pending","content":[{"type":"diff","path":"'"$PWD"'/outside/seeds.md","oldText":"","newText":"- Basil\n"}]},"options":[{"optionId":"once","name":"Allow once","kind":"allow_once"},{"optionId":"reject","name":"Reject","kind":"reject_once"}]}}'
          read -r resp
          n=81
          for w in 'seeds.md","content":"- Basil\n- Mint\n' 'other.md","content":"- Basil\n' 'seeds.md","content":"- Basil\n' 'seeds.md","content":"- Basil\n'; do
            out '{"jsonrpc":"2.0","id":'$n',"method":"fs/write_text_file","params":{"sessionId":"s-1","path":"'"$PWD"'/outside/'"$w"'"}}'
            read -r resp; echo "$resp" >> "$here/writes.log"
            n=$((n+1))
          done
          out '{"jsonrpc":"2.0","id":'$pid',"result":{"stopReason":"end_turn"}}'
          continue;;
        *'pick one'*)
          out '{"jsonrpc":"2.0","id":60,"method":"elicitation/create","params":{"sessionId":"s-1","mode":"form","message":"Pick a target","requestedSchema":{"type":"object","properties":{"target":{"type":"string","oneOf":[{"const":"dev","title":"Development"},{"const":"prod","title":"Production"}]},"tags":{"type":"array","items":{"anyOf":[{"const":"a","title":"Alpha"},{"const":"b","title":"Beta"}]}}},"required":["target"]}}}'
          read -r resp; echo "$resp" >> "$here/form.log"
          out '{"jsonrpc":"2.0","id":'$pid',"result":{"stopReason":"end_turn"}}'
          continue;;
        *'read outside'*)
          # As OpenCode 1.19 reads a file outside the chat's folder: a bare title, a permission
          # of kind `other` naming the folder, and a last update with the path's slash cut.
          update '{"sessionUpdate":"tool_call","toolCallId":"r1","title":"read","kind":"read","status":"pending","locations":[],"rawInput":{}}'
          update '{"sessionUpdate":"tool_call_update","toolCallId":"r1","status":"in_progress","kind":"read","title":"read","locations":[{"path":"/elsewhere/secret.txt"}]}'
          out '{"jsonrpc":"2.0","id":0,"method":"session/request_permission","params":{"sessionId":"s-1","toolCall":{"toolCallId":"r1","title":"/elsewhere","kind":"other","status":"pending","locations":[{"path":"/elsewhere/secret.txt"},{"path":"/elsewhere"}]},"options":[{"optionId":"once","name":"Allow once","kind":"allow_once"},{"optionId":"always","name":"Always allow","kind":"allow_always"},{"optionId":"reject","name":"Reject","kind":"reject_once"}]}}'
          read -r resp; echo "$resp" >> "$here/perm.log"
          update '{"sessionUpdate":"tool_call_update","toolCallId":"r1","status":"completed","title":"elsewhere/secret.txt","content":[{"type":"content","content":{"type":"text","text":"The word is plum."}}]}'
          update '{"sessionUpdate":"agent_message_chunk","content":{"type":"text","text":"plum"}}'
          out '{"jsonrpc":"2.0","id":'$pid',"result":{"stopReason":"end_turn"}}'
          continue;;
        *'over the daily limit'*)
          # OpenCode 2 ends the turn itself and says how long to wait.
          out '{"jsonrpc":"2.0","id":'$pid',"error":{"code":-32603,"message":"Free usage limit reached. Free models work in OpenCode","data":{"service":"session","errorName":"provider.free-limit","status":429,"retryAfterMs":3600000}}}'
          continue;;
        *'over the free limit'*|*'while it is busy'*|*'while offline'*)
          # As OpenCode 1.19 waits out a refusal: only its log says so, and only a cancel ends it,
          # which it then reports as an ordinary end.
          why="Free usage limit reached"
          case "$line" in
            *'while it is busy'*) why="The model is overloaded";;
            *'while offline'*) why="Cannot connect to API: ECONNREFUSED: Unable to connect. Is the computer able to access the url?";;
          esac
          echo 'timestamp=2026-12-24T00:23:28.370Z level=ERROR run=8db580f4 message="stream error" providerID=opencode modelID=m1 session.id=s-1 small=false agent=build mode=primary error.error="AI_APICallError: '"$why"'. Free models work in OpenCode (https://opencode.ai)"' >&2
          read -r next
          echo "$next" >> "$here/in.log"
          out '{"jsonrpc":"2.0","id":'$pid',"result":{"stopReason":"end_turn"}}'
          continue;;
        *'slow'*)
          update '{"sessionUpdate":"tool_call","toolCallId":"t9","title":"Waiting","kind":"execute","status":"in_progress"}'
          read -r next
          echo "$next" >> "$here/in.log"
          out '{"jsonrpc":"2.0","id":'$pid',"result":{"stopReason":"cancelled"}}'
          continue;;
      esac
      update '{"sessionUpdate":"agent_thought_chunk","content":{"type":"text","text":"Let me look"}}'
      update '{"sessionUpdate":"agent_message_chunk","content":{"type":"text","text":"Hel"}}'
      update '{"sessionUpdate":"agent_message_chunk","content":{"type":"text","text":"lo"}}'
      update '{"sessionUpdate":"plan","entries":[{"content":"Read notes","priority":"high","status":"completed"},{"content":"Write summary","priority":"medium","status":"pending"}]}'
      out '{"jsonrpc":"2.0","id":50,"method":"fs/read_text_file","params":{"sessionId":"s-1","path":"'"$PWD"'/notes.txt","line":2,"limit":1}}'
      read -r resp; echo "$resp" >> "$here/fs.log"
      out '{"jsonrpc":"2.0","id":51,"method":"fs/write_text_file","params":{"sessionId":"s-1","path":"'"$PWD"'/out/summary.txt","content":"done\n"}}'
      read -r resp; echo "$resp" >> "$here/fs.log"
      out '{"jsonrpc":"2.0","id":52,"method":"terminal/create","params":{"sessionId":"s-1","command":"printf","args":["hi from terminal"]}}'
      read -r resp
      tid=$(sed -n 's/.*"terminalId":"\([^"]*\)".*/\1/p' <<< "$resp")
      update '{"sessionUpdate":"tool_call","toolCallId":"t1","title":"printf hi","kind":"execute","status":"in_progress","content":[{"type":"terminal","terminalId":"'$tid'"}]}'
      out '{"jsonrpc":"2.0","id":53,"method":"terminal/wait_for_exit","params":{"sessionId":"s-1","terminalId":"'$tid'"}}'
      read -r resp; echo "$resp" >> "$here/term.log"
      out '{"jsonrpc":"2.0","id":54,"method":"terminal/output","params":{"sessionId":"s-1","terminalId":"'$tid'"}}'
      read -r resp; echo "$resp" >> "$here/term.log"
      out '{"jsonrpc":"2.0","id":55,"method":"terminal/release","params":{"sessionId":"s-1","terminalId":"'$tid'"}}'
      read -r resp
      update '{"sessionUpdate":"tool_call_update","toolCallId":"t1","status":"completed"}'
      update '{"sessionUpdate":"tool_call","toolCallId":"t2","title":"Edit notes.txt","kind":"edit","status":"pending","locations":[{"path":"'"$PWD"'/notes.txt"}]}'
      out '{"jsonrpc":"2.0","id":56,"method":"session/request_permission","params":{"sessionId":"s-1","toolCall":{"toolCallId":"t2","content":[{"type":"diff","path":"'"$PWD"'/notes.txt","oldText":"a\nb","newText":"a\nB"}]},"options":[{"optionId":"yes","name":"Allow edit","kind":"allow_once"},{"optionId":"always","name":"Allow all edits","kind":"allow_always"},{"optionId":"no","name":"Reject","kind":"reject_once"}]}}'
      read -r resp; echo "$resp" >> "$here/perm.log"
      update '{"sessionUpdate":"tool_call_update","toolCallId":"t2","status":"completed"}'
      update '{"sessionUpdate":"usage_update","used":300,"size":1000,"cost":{"amount":0.25,"currency":"USD"}}'
      update '{"sessionUpdate":"session_info_update","title":"Notes summary"}'
      out '{"jsonrpc":"2.0","id":'$pid',"result":{"stopReason":"end_turn"}}';;
  esac
done
"#;

#[test]
fn acp_callbacks_require_the_owned_session_and_approval_outside_the_checkout() {
    for permission in [Permission::Supervised, Permission::FullAccess] {
        let dir = scratch("acp-callback-scope");
        let checkout = dir.join("checkout");
        std::fs::create_dir(&checkout).unwrap();
        std::fs::create_dir(dir.join("external")).unwrap();
        std::os::unix::fs::symlink(dir.join("external"), checkout.join("outside")).unwrap();
        std::fs::write(checkout.join("notes.txt"), "inside only").unwrap();
        let bin = script(&dir, "agy", FAKE_ACP);
        let mut s = with_harness("antigravity", bin, &checkout);
        s.permission = permission;
        send(&mut s, "check callback scope");
        let tid = s.active_thread.unwrap();
        wait_until(&mut s, "the write approval or completion", |s| {
            s.threads[0].has_pending_approval() || !s.agents.is_running(tid)
        });
        let log = read(&dir, "scope.log");
        assert!(log.contains("session") && !log.contains("inside only"), "{log}");
        if permission == Permission::Supervised {
            assert!(s.threads[0].has_pending_approval());
            assert!(!dir.join("written.txt").exists());
            s.answer_approval(tid, &pending_id(&s), "allow");
            wait_until(&mut s, "terminal approval", |s| s.threads[0].has_pending_approval());
            s.answer_approval(tid, &pending_id(&s), "deny");
        }
        wait_until(&mut s, "the turn", |s| !s.agents.is_running(tid));
        assert_eq!(std::fs::read_to_string(dir.join("written.txt")).unwrap(), "approved");
        assert!(!checkout.join("written.txt").exists());
        let log = read(&dir, "scope.log");
        assert_eq!(log.contains("terminalId"), permission == Permission::FullAccess, "{log}");
    }
}

/// Allowing a change is a yes to that write alone: more words, another file or a second go is
/// asked about, and so is everything once the change was refused.
#[test]
fn a_change_that_was_just_allowed_is_not_asked_about_twice() {
    for allowed in [true, false] {
        let dir = scratch("acp-write-elsewhere");
        let checkout = dir.join("checkout");
        std::fs::create_dir(&checkout).unwrap();
        std::fs::create_dir(dir.join("external")).unwrap();
        std::os::unix::fs::symlink(dir.join("external"), checkout.join("outside")).unwrap();
        let bin = script(&dir, "agy", FAKE_ACP);
        let mut s = with_harness("antigravity", bin, &checkout);
        send(&mut s, "write elsewhere");
        let tid = s.active_thread.unwrap();
        wait_until(&mut s, "the agent's question", |s| s.threads[0].has_pending_approval());
        s.answer_approval(tid, &pending_id(&s), if allowed { "once" } else { "reject" });
        let mut asked = Vec::new();
        loop {
            wait_until(&mut s, "Molly's question or the end", |s| {
                s.threads[0].has_pending_approval() || !s.agents.is_running(tid)
            });
            if !s.threads[0].has_pending_approval() {
                break;
            }
            let id = pending_id(&s);
            let Some(Item::Approval { tool, summary, diffs, .. }) =
                s.threads[0].items.iter().find(|i| matches!(i, Item::Approval { request_id, .. } if *request_id == id))
            else {
                unreachable!()
            };
            assert_eq!(tool, "Write");
            asked.push((
                Path::new(summary).file_name().unwrap().to_str().unwrap().to_owned(),
                diffs.iter().map(|d| d.patch.as_str()).collect::<String>(),
            ));
            s.answer_approval(tid, &id, "deny");
        }
        let ask = |file: &str, patch: &str| (file.to_owned(), patch.to_owned());
        let mut expected = vec![ask("seeds.md", "+- Basil\n+- Mint"), ask("other.md", "+- Basil")];
        // Allowed, the third is written without a question and the fourth changes nothing.
        if allowed {
            expected.push(ask("seeds.md", ""))
        } else {
            expected.extend([ask("seeds.md", "+- Basil"), ask("seeds.md", "+- Basil")])
        }
        assert_eq!(asked, expected);
        assert_eq!(
            std::fs::read_to_string(dir.join("external/seeds.md")).ok().as_deref(),
            allowed.then_some("- Basil\n")
        );
        assert!(!dir.join("external/other.md").exists());
    }
}

#[test]
fn acp_agents_get_files_terminals_permissions_and_their_own_settings() {
    let dir = scratch("acp");
    std::fs::write(dir.join("notes.txt"), "line one\nline two\nline three\n").unwrap();
    let bin = script(&dir, "agy", FAKE_ACP);
    let mut s = with_harness("antigravity", bin, &dir);
    s.mcp_servers = crate::mcp::from_claude_config(&serde_json::json!({
        "memory": { "command": "npx", "args": ["-y", "server-memory"], "env": { "DEBUG": "1" } },
        "docs": { "type": "http", "url": "https://mcp.example.com/mcp" },
    }));
    s.mcp_servers.push(crate::mcp::McpServer {
        name: "off".into(),
        enabled: false,
        transport: crate::mcp::McpTransport::Stdio { command: "nope".into(), args: Vec::new(), env: Vec::new() },
    });
    send(&mut s, "Summarize my notes");
    let tid = s.active_thread.unwrap();
    assert_eq!(s.threads[0].provider, "antigravity");
    wait_until(&mut s, "the permission request", |s| s.threads[0].has_pending_approval());

    let t = &s.threads[0];
    assert!(t.items.contains(&Item::Thought { text: "Let me look".into() }), "{:?}", t.items);
    assert!(t.items.contains(&Item::Assistant { text: "Hello".into() }), "{:?}", t.items);
    assert!(t.items.iter().any(|i| matches!(i, Item::Plan { entries } if entries[0].status == PlanStatus::Completed)));
    assert!(
        matches!(t.tool("t1"), Some(Item::Tool { name, state: ToolState::Done, output, .. }) if name == "Shell" && output == "hi from terminal"),
        "{:?}\nIN.LOG:\n{}\nFS.LOG:\n{}\nTERM.LOG:\n{}",
        t.tool("t1"),
        read(&dir, "in.log"),
        read(&dir, "fs.log"),
        read(&dir, "term.log")
    );
    let Some(Item::Approval { options, diffs, tool, summary, .. }) =
        t.items.iter().find(|i| matches!(i, Item::Approval { .. }))
    else {
        panic!("approval card");
    };
    assert_eq!((tool.as_str(), summary.as_str()), ("Edit", "notes.txt"));
    assert_eq!(
        options.iter().map(|o| o.label.as_str()).collect::<Vec<_>>(),
        ["Allow edit", "Allow all edits", "Reject"]
    );
    assert_eq!(diffs[0].patch, " a\n-b\n+B");
    assert_eq!(t.commands[0].name, "review");
    assert_eq!(t.commands[0].hint, "what to review");
    assert_eq!(t.control(ControlKind::Mode).map(|c| c.current_name()), Some("Ask"));
    assert_eq!(t.control(ControlKind::Model).map(|c| c.current_name()), Some("Model One"));

    let rid = pending_id(&s);
    assert!(rid.starts_with("acp-") && rid.ends_with("-56"), "{rid}");
    s.answer_approval(tid, &rid, "always");
    wait_until(&mut s, "the turn", |s| !s.agents.is_running(tid));
    let t = &s.threads[0];
    assert_eq!(t.session_id.as_deref(), Some("s-1"));
    assert_eq!(t.title, "Notes summary");
    assert!(matches!(t.tool("t2"), Some(Item::Tool { state: ToolState::Done, diffs, .. }) if !diffs.is_empty()));
    assert!(t.items.iter().any(
        |i| matches!(i, Item::Approval { state: ApprovalState::Allowed, choice: Some(c), .. } if c == "Allow all edits")
    ));
    let usage = t.usage.clone().expect("usage");
    assert_eq!((usage.used, usage.size, usage.cost), (300, 1000, Some((0.25, "USD".into()))));

    // Molly served the agent's file and terminal requests.
    let fs_log = read(&dir, "fs.log");
    assert!(fs_log.contains(r#""content":"line two\n""#), "line reads keep their endings: {fs_log}");
    assert_eq!(std::fs::read_to_string(dir.join("out/summary.txt")).unwrap(), "done\n");
    let term = read(&dir, "term.log");
    assert!(term.contains(r#""exitCode":0"#), "{term}");
    assert!(term.contains(r#""output":"hi from terminal""#), "{term}");
    let perm = read(&dir, "perm.log");
    assert!(perm.contains(r#""outcome":{"outcome":"selected","optionId":"always"}"#), "{perm}");
    let sent = read(&dir, "in.log");
    assert!(
        sent.contains(r#""clientCapabilities":{"fs":{"readTextFile":true,"writeTextFile":true},"terminal":true,"auth":{"terminal":true},"plan":{},"session":{"notices":{},"configOptions":{"boolean":{}}},"elicitation":{"form":{},"url":{}}}"#),
        "{sent}"
    );
    assert!(sent.contains(r#""clientInfo":{"name":"molly""#), "{sent}");
    assert!(
        sent.contains(r#""mcpServers":[{"name":"memory","command":"npx","args":["-y","server-memory"],"env":[{"name":"DEBUG","value":"1"}]}]"#),
        "enabled servers the agent can reach: {sent}"
    );
    assert!(t_items_have(&s, "Antigravity can't reach docs over the web, so this chat runs without it."));
    assert_eq!(read(&dir, "args.log").trim(), "acp", "Antigravity's ACP server is `agy acp`");

    // The agent's own settings go back through ACP.
    s.set_agent_control(tid, "model", "m2");
    s.set_agent_control(tid, "fast", "true");
    s.set_agent_control(tid, "__mode", "plan");
    wait_until(&mut s, "the settings", |_| read(&dir, "in.log").contains("session/set_mode"));
    let sent = read(&dir, "in.log");
    assert!(sent.contains(r#""sessionId":"s-1","configId":"model","value":"m2""#), "{sent}");
    assert!(sent.contains(r#""sessionId":"s-1","configId":"fast","value":true,"type":"boolean""#), "{sent}");
    assert!(sent.contains(r#""modeId":"plan""#), "{sent}");
    assert_eq!(s.threads[0].control(ControlKind::Model).map(|c| c.current_name()), Some("Model Two"));

    // Stopping cancels the prompt.
    send(&mut s, "slow one");
    wait_until(&mut s, "the slow tool", |s| s.threads[0].tool("t9").is_some());
    s.stop_active_turn();
    wait_until(&mut s, "the cancel", |s| !s.agents.is_running(tid));
    assert!(read(&dir, "in.log").contains(r#""method":"session/cancel""#));
    assert!(s.threads[0].items.iter().any(|i| matches!(i, Item::Notice { text, .. } if text == "Stopped")));
}

#[test]
fn a_rejected_acp_model_pick_does_not_claim_a_switch() {
    let dir = scratch("acp-reject-model");
    let bin = script(&dir, "agy", FAKE_ACP);
    std::fs::write(dir.join("reject-model"), "").unwrap();
    let mut s = with_harness("antigravity", bin, &dir);
    send(&mut s, "look at this");
    let tid = s.active_thread.unwrap();
    wait_until(&mut s, "the model and the completed turn", |s| {
        s.find_model_for(Some("antigravity"), "m2").is_some() && !s.agents.is_running(tid)
    });
    send(&mut s, "look at this again");
    wait_until(&mut s, "the next completed turn", |s| !s.agents.is_running(tid));
    assert_eq!(s.threads[0].ran_model.as_deref(), Some("m1"));

    s.choose_provider_model("antigravity", "m2");
    wait_until(&mut s, "the model rejection", |s| t_items_have(s, "Model switch rejected"));
    send(&mut s, "look at this after the rejection");
    wait_until(&mut s, "the turn after rejection", |s| !s.agents.is_running(tid));
    assert!(!s.threads[0].items.iter().any(|i| matches!(i, Item::Switch { .. })), "{:?}", s.threads[0].items);
    assert_eq!(s.composer_model().map(|m| m.id.as_str()), Some("m1"));

    std::fs::remove_file(dir.join("reject-model")).unwrap();
    s.choose_provider_model("antigravity", "m2");
    assert_eq!(s.composer_model().map(|m| m.id.as_str()), Some("m1"));
    wait_until(&mut s, "model acknowledgment", |s| s.composer_model().is_some_and(|m| m.id == "m2"));
    send(&mut s, "look at this after acknowledgment");
    wait_until(&mut s, "the turn after acknowledgment", |s| !s.agents.is_running(tid));
    assert!(s.threads[0].items.iter().any(|i| matches!(i, Item::Switch { to, .. } if to.ends_with("Model Two"))));
}

#[test]
fn acp_reapplies_the_saved_chat_model_before_prompting_a_loaded_session() {
    let dir = scratch("acp-loaded-model");
    let mut s = with_harness("antigravity", script(&dir, "agy", FAKE_ACP), &dir);
    send(&mut s, "look at this first reply");
    let tid = s.active_thread.unwrap();
    wait_until(&mut s, "first ACP reply", |s| {
        !s.turn_running(tid) && s.find_model_for(Some("antigravity"), "m2").is_some()
    });
    s.choose_provider_model("antigravity", "m2");
    wait_until(&mut s, "accepted model", |s| s.threads[0].model.as_deref() == Some("m2"));
    s.agents.close(tid);
    send(&mut s, "look at this loaded reply");
    wait_until(&mut s, "loaded ACP reply", |s| !s.turn_running(tid));
    let wire = read(&dir, "in.log");
    let (_, after_load) = wire.split_once(r#""method":"session/load""#).unwrap();
    let (before_prompt, _) = after_load.split_once("look at this loaded reply").unwrap();
    assert!(before_prompt.contains(r#""configId":"model","value":"m2""#), "{after_load}");
    assert_eq!(s.threads[0].control(crate::thread::ControlKind::Model).unwrap().current, "m2");
}

#[test]
fn an_acp_model_pick_does_not_reach_a_running_prompt() {
    let dir = scratch("acp-model-next");
    let bin = script(&dir, "agy", FAKE_ACP);
    let mut s = with_harness("antigravity", bin, &dir);
    send(&mut s, "slow one");
    let tid = s.active_thread.unwrap();
    wait_until(&mut s, "slow ACP prompt and model list", |s| {
        s.threads[0].tool("t9").is_some() && s.find_model_for(Some("antigravity"), "m2").is_some()
    });
    s.choose_provider_model("antigravity", "m2");
    s.stop_turn(tid);
    wait_until(&mut s, "stopped ACP turn", |s| !s.turn_running(tid));
    let wire = read(&dir, "in.log");
    let model = r#""configId":"model","value":"m2""#;
    assert!(!wire.contains(model), "{wire}");
    assert!(wire.contains(r#""method":"session/cancel""#), "{wire}");
    send(&mut s, "look at this next reply");
    wait_until(&mut s, "next ACP prompt", |s| !s.turn_running(tid));
    let wire = read(&dir, "in.log");
    assert!(wire.find(model).unwrap() < wire.find("next reply").unwrap());
}

#[test]
fn an_acp_reasoning_pick_applies_before_the_next_prompt() {
    let dir = scratch("acp-effort-next");
    let fixture = FAKE_ACP.replace(
        r#"{"id":"fast","name":"Fast mode","type":"boolean","currentValue":false}"#,
        r#"{"id":"effort","name":"Reasoning","category":"thought_level","type":"select","currentValue":"low","options":[{"value":"low","name":"Low"},{"value":"high","name":"High"}]}"#,
    );
    let mut s = with_harness("antigravity", script(&dir, "agy", &fixture), &dir);
    s.effort = "low".into();
    send(&mut s, "slow one");
    let tid = s.active_thread.unwrap();
    wait_until(&mut s, "slow ACP prompt and effort choices", |s| {
        s.threads[0].tool("t9").is_some() && s.reasoning().is_some()
    });
    let agent = s.reasoning().unwrap().agent;
    s.pick_reasoning(agent.as_ref(), "high");
    assert_eq!(s.reasoning().unwrap().current, "high");
    assert_eq!(s.threads[0].control(crate::thread::ControlKind::Effort).unwrap().current, "low");
    s.stop_turn(tid);
    wait_until(&mut s, "stopped ACP turn", |s| !s.turn_running(tid));
    let setting = r#""configId":"effort","value":"high""#;
    assert!(!read(&dir, "in.log").contains(setting));
    send(&mut s, "look at this next reply");
    wait_until(&mut s, "next ACP prompt", |s| !s.turn_running(tid));
    let wire = read(&dir, "in.log");
    assert!(wire.find(setting).unwrap() < wire.find("next reply").unwrap(), "{wire}");
}

#[test]
fn picking_another_provider_while_replying_switches_only_the_next_prompt() {
    let dir = scratch("provider-next");
    let bin = script(&dir, "agy", FAKE_ACP);
    let mut s = with_harness("antigravity", bin, &dir);
    send(&mut s, "slow one");
    let tid = s.active_thread.unwrap();
    wait_until(&mut s, "running ACP prompt", |s| s.threads[0].tool("t9").is_some());
    let claude = s.providers.iter_mut().find(|p| p.id == "claude").unwrap();
    claude.path = Some(script(&dir, "claude", FAKE_CLAUDE));
    claude.installed = true;
    claude.enabled = true;
    let model = s.models.iter().find(|m| m.provider == "claude" && !m.auto).unwrap().id.clone();
    s.choose_provider_model("claude", &model);
    assert_eq!(s.threads[0].provider, "antigravity");
    assert_eq!(s.composer_model().map(|m| m.id.as_str()), Some(model.as_str()));
    s.stop_turn(tid);
    wait_until(&mut s, "stopped ACP turn", |s| !s.turn_running(tid));
    send(&mut s, "next reply");
    assert_eq!(s.threads[0].provider, "claude");
    assert_eq!(s.threads[0].model.as_deref(), Some(model.as_str()));
    assert!(s.turn_running(tid));
}

#[test]
fn opencode_compact_is_a_command_and_invalidates_old_usage_on_confirmation() {
    let dir = scratch("acp-compact");
    let mut s = with_harness("opencode", script(&dir, "opencode", FAKE_ACP), &dir);
    send(&mut s, "look at this");
    let tid = s.active_thread.unwrap();
    wait_until(&mut s, "the first turn", |s| !s.agents.is_running(tid));
    assert!(s.can_compact(&s.threads[0]));
    s.threads[0].usage = Some(Usage { used: 13000, size: 100000, cost: None });
    send(&mut s, "/compact");
    assert_eq!(s.threads[0].agent_status.as_deref(), Some("Compacting conversation"));
    assert!(s.threads[0].usage.is_some());
    wait_until(&mut s, "compaction", |s| !s.agents.is_running(tid));
    assert!(t_items_have(&s, "OpenCode compacted the conversation to free up context."));
    let t = &s.threads[0];
    assert!(t.usage.is_none() && t.agent_status.is_none());
    assert_eq!(t.items.iter().filter(|i| matches!(i, Item::User { .. })).count(), 1);
}

/// A chat keeps the list of models its last session had. One offered since then was picked in the
/// menu, but the chat went on showing and using the old one.
#[test]
fn a_model_offered_since_a_chats_last_session_can_be_picked_in_it() {
    let dir = scratch("opencode-new-model");
    let bin = script(&dir, "opencode", FAKE_ACP);
    let mut s = with_harness("opencode", bin, &dir);
    let model = |id: &str, name: &str| models::ModelOption {
        id: id.into(),
        name: name.into(),
        provider: "opencode",
        ..Default::default()
    };
    s.set_agent_models("opencode", vec![model("m1", "Model One"), model("m2", "Model Two")]);
    let choice = Choice { value: "m1".into(), name: "Model One".into(), description: String::new() };
    let control = Control {
        id: "model".into(),
        name: "Model".into(),
        kind: ControlKind::Model,
        current: "m1".into(),
        choices: vec![choice],
        boolean: false,
    };
    let mut chat = Thread::new(1, "Kites".into(), Some(1));
    chat.provider = "opencode".into();
    chat.session_id = Some("s-1".into());
    chat.controls = vec![control];
    s.threads.push(chat);
    s.active_thread = Some(1);

    s.choose_provider_model("opencode", "m2");
    let shown = |s: &Molly| s.threads[0].control(ControlKind::Model).unwrap().current_name().to_owned();
    assert_eq!(shown(&s), "Model Two");

    send(&mut s, "look at this");
    wait_until(&mut s, "the turn to end", |s| !s.agents.is_running(1));
    let asked: Vec<String> =
        read(&dir, "in.log").lines().filter(|l| l.contains(r#""configId":"model""#)).map(str::to_owned).collect();
    assert!(!asked.is_empty() && asked.iter().all(|l| l.contains(r#""value":"m2""#)), "{asked:?}");
    assert_eq!(shown(&s), "Model Two");
}

/// OpenCode keeps trying for hours with nothing in the protocol, so its chats read "Working".
#[test]
fn a_free_limit_ends_an_opencode_turn_at_once_and_offers_another_model() {
    let dir = scratch("opencode-limit");
    let bin = script(&dir, "opencode", FAKE_ACP);
    let mut s = with_harness("opencode", bin, &dir);
    send(&mut s, "a page over the free limit");
    let tid = s.active_thread.unwrap();
    wait_until(&mut s, "the turn to end", |s| !s.agents.is_running(tid));
    let last = s.threads[0].items.len() - 1;
    assert!(
        matches!(&s.threads[0].items[last], Item::Notice { text, error: true, action: Some(NoticeAction::SendAgain) }
        if text == "Free usage limit reached."),
        "{:?}",
        s.threads[0].items
    );
    assert!(
        !s.threads[0].items.iter().any(|i| matches!(i, Item::Notice { text, .. } if text == "Stopped")),
        "nobody stopped it"
    );
    assert!(read(&dir, "in.log").contains(r#""method":"session/cancel""#), "OpenCode stops trying");
    assert_eq!(read(&dir, "args.log").trim(), "acp --print-logs");

    let mut rt = rune::Runtime::new(s, crate::shell::view, (1240.0, 780.0), rune::Env::new(false, 1.0));
    rt.frame(0.0);
    let press = |rt: &mut rune::Runtime<Molly>, key: &str| {
        let (x, y) = rt.find(key).unwrap_or_else(|| panic!("{key} should be on screen"));
        rt.pointer_down(x, y);
        rt.pointer_up(x, y);
        rt.frame(0.0);
    };
    press(&mut rt, &format!("limit-model-{tid}"));
    assert_eq!(rt.state.overlay, Some(crate::state::Overlay::ComposerMenu(crate::state::ComposerMenuKind::Model)));
    rt.state.overlay = None;
    rt.invalidate();
    rt.frame(0.0);
    press(&mut rt, &format!("limit-again-{tid}"));
    assert!(rt.state.agents.is_running(tid), "the message goes again");
    rt.invalidate();
    rt.frame(0.0);
    assert!(rt.find(&format!("limit-model-{tid}")).is_none(), "a limit already dealt with offers nothing");
    wait_until(&mut rt.state, "the second try to end", |s| !s.agents.is_running(tid));
}

#[test]
fn a_limit_that_says_when_it_ends_can_be_waited_out() {
    let dir = scratch("opencode-daily");
    let bin = script(&dir, "opencode", FAKE_ACP);
    let mut s = with_harness("opencode", bin, &dir);
    let before = crate::clock::now();
    send(&mut s, "a page over the daily limit");
    let tid = s.active_thread.unwrap();
    wait_until(&mut s, "the turn to end", |s| !s.agents.is_running(tid));
    let Some(Item::Notice { text, action: Some(NoticeAction::ResumeAtReset { at }), .. }) = s.threads[0].items.last()
    else {
        panic!("{:?}", s.threads[0].items);
    };
    assert!(text.starts_with("Usage limit reached. Resets"), "{text}");
    assert!((before + 3600..=crate::clock::now() + 3600).contains(at));
}

/// With the setting on, each kind of agent's limit is waited out: one that names its reset, and one
/// that only says so in its log.
#[test]
fn a_limit_is_waited_out_by_itself_with_the_access_its_turn_had() {
    for (asked, resets_in) in [("a page over the daily limit", 3600), ("a page over the free limit", 3600)] {
        let dir = scratch("opencode-auto");
        let bin = script(&dir, "opencode", FAKE_ACP);
        let mut s = with_harness("opencode", bin, &dir);
        s.settings.resume_after_limit = true;
        let before = crate::clock::now();
        send(&mut s, asked);
        let tid = s.active_thread.unwrap();
        wait_until(&mut s, "the turn to end", |s| !s.agents.is_running(tid));
        let at = s.threads[0].resume_at.expect("the chat waits");
        assert!((before + resets_in..=crate::clock::now() + resets_in).contains(&at));
        let ran_as = s.threads[0].turn_access.expect("the turn's access");
        assert_eq!(s.threads[0].limit_wait.access, Some(ran_as));

        // Meanwhile another chat was given more: the resume, with nobody watching, isn't.
        s.permission = crate::state::Permission::FullAccess;
        let sent = |s: &Molly| s.threads[0].items.iter().filter(|i| matches!(i, Item::User { .. })).count();
        assert!(s.resume_due(at + 30, &crate::clock::Local));
        assert!(s.agents.is_running(tid) || s.agents.pending_turns.contains_key(&tid));
        assert!(!s.resume_due(at + 31, &crate::clock::Local), "once");
        wait_until(&mut s, "the resumed turn to end", |s| !s.turn_running(tid));
        assert_eq!(s.threads[0].turn_access.map(|(p, _)| p), Some(crate::state::Permission::Supervised));
        assert_eq!(sent(&s), 1, "no second copy");
        assert_eq!(
            read(&dir, "in.log").lines().filter(|l| l.contains("session/prompt") && l.contains(asked)).count(),
            2
        );
        assert!(s.threads[0].resume_at.is_some_and(|next| next > at - 5), "still limited, so it waits again");
        assert_eq!(
            s.threads[0].items.iter().filter(|i| matches!(i, Item::Notice { .. })).count(),
            1,
            "{:?}",
            s.threads[0].items
        );

        // Refused again and again, it stays quiet elsewhere: nothing changed.
        s.active_thread = None;
        (s.toast, s.threads[0].unread) = (None, false);
        let next = s.threads[0].resume_at.unwrap();
        assert!(s.resume_due(next + 30, &crate::clock::Local));
        wait_until(&mut s, "the second try to end", |s| !s.turn_running(tid));
        assert_eq!((s.threads[0].limit_wait.tries, s.toast.is_none(), s.threads[0].unread), (2, true, false));
        s.agents.close(tid);
    }
}

#[test]
fn a_task_another_chat_waits_for_is_never_resumed_behind_its_back() {
    let dir = scratch("opencode-child");
    let bin = script(&dir, "opencode", FAKE_ACP);
    let mut s = with_harness("opencode", bin, &dir);
    s.settings.resume_after_limit = true;
    send(&mut s, "a page over the daily limit");
    let tid = s.active_thread.unwrap();
    s.delegated.insert(tid, Vec::new());
    wait_until(&mut s, "the turn to end", |s| !s.agents.is_running(tid));
    assert_eq!(s.threads[0].resume_at, None);
    assert!(matches!(&s.threads[0].delegate_result, Some(Err(_))), "its parent hears it failed");
}

#[test]
fn a_refusal_that_can_pass_shows_beside_the_working_line() {
    let dir = scratch("opencode-busy");
    let bin = script(&dir, "opencode", FAKE_ACP);
    let mut s = with_harness("opencode", bin, &dir);
    send(&mut s, "a page while it is busy");
    let tid = s.active_thread.unwrap();
    wait_until(&mut s, "the reason", |s| s.threads[0].agent_status.is_some());
    assert_eq!(s.threads[0].agent_status.as_deref(), Some("OpenCode is busy. Trying again"));
    assert!(s.agents.is_running(tid));
    s.stop_active_turn();
    wait_until(&mut s, "the stop", |s| !s.agents.is_running(tid));
    assert!(matches!(s.threads[0].items.last(), Some(Item::Notice { text, .. }) if text == "Stopped"));

    send(&mut s, "a page while offline");
    wait_until(&mut s, "the reason", |s| s.threads[0].agent_status.is_some());
    assert_eq!(
        s.threads[0].agent_status.as_deref(),
        Some("Waiting for a connection"),
        "in words, not in the code of the call"
    );
    s.agents.close(tid);
}

/// An agent whose every request fails while the file `offline` is there, and that gets half a
/// reply out first when `half` is.
fn cut_off_agent(dir: &Path) -> Molly {
    let agent = FAKE_ACP.replace("      pid=$id\n", r#"      pid=$id
      if [ -f "$here/offline" ]; then
        if [ -f "$here/half" ]; then rm "$here/half"; update '{"sessionUpdate":"agent_message_chunk","content":{"type":"text","text":"The first half"}}'; fi
        out '{"jsonrpc":"2.0","id":'$pid',"error":{"code":-32603,"message":"Cannot connect to API: read ECONNRESET"}}'
        continue
      fi
      case "$line" in *'Continue where'*) update '{"sessionUpdate":"agent_message_chunk","content":{"type":"text","text":"The second half"}}'; out '{"jsonrpc":"2.0","id":'$pid',"result":{"stopReason":"end_turn"}}'; continue;; esac
"#);
    assert_ne!(agent, FAKE_ACP);
    std::fs::write(dir.join("offline"), "").unwrap();
    with_harness("opencode", script(dir, "opencode", &agent), dir)
}

fn asked(dir: &Path, what: &str) -> usize {
    read(dir, "in.log").lines().filter(|l| l.contains("session/prompt") && l.contains(what)).count()
}
fn notices(s: &Molly) -> usize {
    s.threads[0].items.iter().filter(|i| matches!(i, Item::Notice { .. })).count()
}
fn next_try(s: &Molly) -> i64 {
    s.next_reconnect().expect("another try")
}

#[test]
fn a_dropped_connection_is_waited_out_and_the_work_goes_on_by_itself() {
    for half in [true, false] {
        let dir = scratch("offline-back");
        let mut s = cut_off_agent(&dir);
        if half {
            std::fs::write(dir.join("half"), "").unwrap();
        }
        send(&mut s, "look at this first");
        let tid = s.active_thread.unwrap();
        let ran_as = s.threads[0].turn_access;
        s.active_thread = None;
        wait_until(&mut s, "the wait", |s| s.threads[0].reconnect.is_some() && !s.agents.is_running(tid));
        // Nobody is needed, so nobody is called.
        assert!(s.turn_running(tid) && s.toast.is_none() && !s.threads[0].unread);
        assert_eq!(s.threads[0].activity_detail(false), "Waiting for a connection");
        s.submit_followup_draft(
            tid,
            crate::drafts::Draft { thread: Some(tid), text: "look at this next".into(), ..Default::default() },
            crate::state::FollowupBehavior::Queue,
        );
        assert!(!s.reconnect_due(next_try(&s) - 1, false), "not yet");

        for _ in 0..3 {
            let at = next_try(&s);
            assert!(s.reconnect_due(at, false));
            assert_eq!(s.threads[0].activity_detail(false), "Waiting for a connection", "still nothing heard");
            wait_until(&mut s, "that try to fail", |s| {
                !s.agents.is_running(tid) && s.threads[0].reconnect.as_ref().is_some_and(|w| w.waits())
            });
        }
        assert_eq!(
            (notices(&s), s.threads[0].followups.len(), s.toast.is_none(), s.threads[0].unread),
            (1, 1, true, false),
            "{:?}",
            s.threads[0].items
        );

        std::fs::remove_file(dir.join("offline")).unwrap();
        // Given more meanwhile, a try with nobody watching still gets what the turn had.
        let usual = std::mem::replace(&mut s.permission, crate::state::Permission::FullAccess);
        let at = next_try(&s);
        assert!(s.reconnect_due(at, false));
        assert_eq!(s.threads[0].turn_access.map(|a| a.0), ran_as.map(|a| a.0));
        s.permission = usual;
        wait_until(&mut s, "the queue to move on", |s| s.threads[0].followups.is_empty() && !s.turn_running(tid));
        let users = s.threads[0].items.iter().filter(|i| matches!(i, Item::User { .. })).count();
        assert_eq!((users, asked(&dir, "look at this next"), s.threads[0].reconnect.is_none()), (2, 1, true));
        if half {
            assert_eq!(
                (asked(&dir, "Continue where you left off."), asked(&dir, "The first half")),
                (4, 4),
                "it goes on, and hears what it had said"
            );
            assert!(
                s.threads[0].items.iter().any(|i| matches!(i, Item::Assistant { text } if text == "The first half"))
            );
        } else {
            assert_eq!(asked(&dir, "look at this first"), 5, "it never got there, so it goes again");
        }
        s.agents.close(tid);
    }
}

#[test]
fn stop_ends_the_chats_a_chat_started_too() {
    let mut s = crate::tests::hermetic();
    for id in 1..=4 {
        let mut t = Thread::new(id, format!("Chat {id}"), None);
        t.preparing = Some("Getting ready".into());
        s.threads.push(t);
    }
    for (child, parent) in [(2, 1), (3, 1), (4, 3)] {
        s.threads[child - 1].delegated_from = Some(parent);
    }
    s.threads[2].preparing = None;
    s.active_thread = Some(1);
    s.stop_active_turn();
    let stopped = |s: &Molly| {
        s.threads
            .iter()
            .map(|t| matches!(t.items.last(), Some(Item::Notice { text, .. }) if text == "Stopped"))
            .collect::<Vec<_>>()
    };
    assert_eq!(stopped(&s), [true, true, false, false], "its own, and not one that rests or another chat's");
}

#[test]
fn a_wait_for_a_connection_ends_with_stop_a_quit_or_too_many_tries() {
    let dir = scratch("offline-end");
    let mut s = cut_off_agent(&dir);
    let again = |s: &Molly| {
        matches!(s.threads[0].items.last(), Some(Item::Notice { action: Some(NoticeAction::SendAgain), .. }))
    };
    send(&mut s, "look at this first");
    let tid = s.active_thread.unwrap();
    let waiting = |s: &Molly| !s.agents.is_running(tid) && s.threads[0].reconnect.as_ref().is_some_and(|w| w.waits());
    wait_until(&mut s, "the wait", waiting);
    s.stop_active_turn();
    assert!(!s.turn_running(tid) && again(&s) && s.next_reconnect().is_none() && !s.threads[0].reconnecting());
    assert!(s.can_send_again(&s.threads[0], NoticeAction::SendAgain), "its button takes over");

    // Awake again after a night: soon, and without counting the tries before it.
    let at = s.threads[0].items.len() - 1;
    s.send_again(tid, at);
    wait_until(&mut s, "the wait", waiting);
    let morning = next_try(&s) + 9 * 3600;
    assert!(!s.reconnect_due(morning, true));
    assert_eq!(next_try(&s), morning + 5);

    // Saved as it is, a quit leaves the notice and its button.
    let saved = serde_json::to_string(&s.threads[0]).unwrap();
    assert!(!saved.contains("reconnect") && again(&s));

    // One notice from before the button was pressed, one since.
    let mut tries = 0;
    s.threads[0].updated_at = 7;
    while let Some(at) = s.next_reconnect() {
        assert_eq!(s.threads[0].updated_at, 7, "a chat that only tries again keeps its place in the sidebar");
        assert!(s.reconnect_due(at.max(morning + 5), false));
        wait_until(&mut s, "that try to fail", |s| !s.agents.is_running(tid) && s.agents.pending_threads().is_empty());
        tries += 1;
        assert!(tries <= 120);
    }
    assert!(s.threads[0].updated_at > 7, "that it gave up is news");
    assert!(tries == 120 && again(&s) && notices(&s) == 2 && !s.turn_running(tid), "{tries} {:?}", s.threads[0].items);
    s.agents.close(tid);
}

/// Every try that gets through costs something, so one that always breaks off again isn't tried for hours.
#[test]
fn a_connection_that_keeps_breaking_is_left_to_its_person() {
    let dir = scratch("offline-flaky");
    let mut s = cut_off_agent(&dir);
    std::fs::write(dir.join("half"), "").unwrap();
    send(&mut s, "look at this first");
    let tid = s.active_thread.unwrap();
    wait_until(&mut s, "the wait", |s| s.threads[0].reconnect.is_some() && !s.agents.is_running(tid));
    let mut tries = 0;
    while let Some(at) = s.next_reconnect() {
        std::fs::write(dir.join("half"), "").unwrap();
        assert!(s.reconnect_due(at, false));
        wait_until(&mut s, "that try to break off", |s| {
            !s.agents.is_running(tid) && s.agents.pending_threads().is_empty()
        });
        tries += 1;
    }
    assert_eq!(tries, 3);
    assert_eq!(
        s.threads[0].items.iter().filter(|i| matches!(i, Item::Assistant { .. })).count(),
        4,
        "every half is kept"
    );
    s.agents.close(tid);
}

/// A Claude Code that answers every message with the lines in `says`.
fn claude_that_says(dir: &Path) -> Molly {
    let bin = script(
        dir,
        "claude",
        r#"here="$(dirname "$0")"
while read -r line; do
  case "$line" in
    *'"subtype":"initialize"'*)
      echo '{"type":"control_response","response":{"subtype":"success","request_id":"molly-init","response":{"commands":[],"models":[]}}}';;
    *'"type":"control_request"'*) ;;
    *) echo "$line" >> "$here/asked.log"; cat "$here/says";;
  esac
done
"#,
    );
    with_harness("claude", bin, dir)
}
const BEGUN: &str =
    r#"{"type":"stream_event","event":{"type":"message_start","message":{"content":[]}},"parent_tool_use_id":null}"#;
fn claude_fails(why: &str) -> String {
    serde_json::json!({"type":"result","subtype":"success","is_error":true,"result":why}).to_string()
}

/// Molly sees nothing of a reply that has only just begun, or of a file while it's written. Each try
/// that got that far can cost its person something all the same, however often the computer sleeps.
#[test]
fn a_reply_that_keeps_breaking_off_is_asked_for_three_more_times() {
    let file = r#"{"type":"stream_event","event":{"type":"content_block_start","index":0,"content_block":{"type":"tool_use","id":"t1","name":"Write","input":{}}},"parent_tool_use_id":null}
{"type":"stream_event","event":{"type":"content_block_delta","index":0,"delta":{"type":"input_json_delta","partial_json":"{\"content\":\"<html>"}},"parent_tool_use_id":null}"#;
    let words = r#"{"type":"stream_event","event":{"type":"content_block_delta","index":0,"delta":{"type":"text_delta","text":"Here is"}},"parent_tool_use_id":null}"#;
    let end = claude_fails(
        "API Error: Connection to the API was lost (ECONNRESET). This is usually temporary \u{2014} try again.",
    );
    for (what, reply) in [("a file", file), ("just begun", ""), ("some words", words)] {
        for sleeps in [false, true] {
            let dir = scratch("offline-breaks-off");
            std::fs::write(dir.join("says"), format!("{BEGUN}\n{reply}\n{end}\n")).unwrap();
            let mut s = claude_that_says(&dir);
            send(&mut s, "make a long page");
            let tid = s.active_thread.unwrap();
            let asked = || read(&dir, "asked.log").lines().count();
            // The person asks again once Molly has stopped, and that counts from the start.
            for asks in [4, 8] {
                wait_until(&mut s, "the wait", |s| s.threads[0].reconnect.is_some() && !s.agents.is_running(tid));
                while let Some(mut at) = s.next_reconnect() {
                    assert!(asked() < asks, "{what}, sleeps: {sleeps}");
                    if sleeps {
                        at += 9 * 3600;
                        s.reconnect_due(at, true);
                        at = s.next_reconnect().unwrap();
                    }
                    assert!(s.reconnect_due(at, false));
                    if sleeps {
                        s.reconnect_due(at + 9 * 3600, true);
                    }
                    wait_until(&mut s, "that try to break off", |s| {
                        !s.agents.is_running(tid) && s.agents.pending_threads().is_empty()
                    });
                }
                assert_eq!(asked(), asks, "{what}, sleeps: {sleeps}");
                let last = s.threads[0].items.len() - 1;
                assert!(
                    matches!(s.threads[0].items[last], Item::Notice { action: Some(NoticeAction::SendAgain), .. }),
                    "its button is there"
                );
                assert!(!s.turn_running(tid) && s.threads[0].reconnect.is_none());
                if asks == 4 {
                    s.send_again(tid, last);
                }
            }
            s.agents.close(tid);
        }
    }
}

/// "Try again now" pressed twice is one try, and the count goes on.
#[test]
fn try_again_now_pressed_twice_does_not_start_the_count_again() {
    let dir = scratch("offline-twice");
    let end = claude_fails("API Error: Connection to the API was lost (ECONNRESET).");
    std::fs::write(dir.join("says"), format!("{BEGUN}\n{end}\n")).unwrap();
    let mut s = claude_that_says(&dir);
    send(&mut s, "make a long page");
    let tid = s.active_thread.unwrap();
    let asked = || read(&dir, "asked.log").lines().count();
    wait_until(&mut s, "the wait", |s| s.threads[0].reconnect.is_some() && !s.agents.is_running(tid));
    while let Some(at) = s.next_reconnect() {
        assert!(asked() < 4);
        s.reconnect_now(tid, at);
        s.reconnect_now(tid, at);
        assert!(s.threads[0].reconnect.is_some(), "it still knows how often it tried");
        wait_until(&mut s, "that try to break off", |s| {
            !s.agents.is_running(tid) && s.agents.pending_threads().is_empty()
        });
    }
    assert_eq!(asked(), 4);
    s.agents.close(tid);
}

/// Words that say a request broke off or slept, with nothing of a reply seen. Waking starts the count of
/// the other tries again, so without a count of their own these would have no end.
#[test]
fn a_try_that_says_it_broke_off_unseen_has_an_end() {
    for why in [
        "API Error: Connection lost while your computer was asleep",
        "API Error: Connection closed before the response finished",
        "API Error: Connection lost mid-response. The response above may be incomplete.",
        "API Error: The socket connection was closed unexpectedly.",
    ] {
        for sleeps in [false, true] {
            let dir = scratch("offline-unseen");
            std::fs::write(dir.join("says"), claude_fails(why) + "\n").unwrap();
            let mut s = claude_that_says(&dir);
            send(&mut s, "make a long page");
            let tid = s.active_thread.unwrap();
            let asked = || read(&dir, "asked.log").lines().count();
            wait_until(&mut s, "the wait", |s| s.threads[0].reconnect.is_some() && !s.agents.is_running(tid));
            while let Some(mut at) = s.next_reconnect() {
                assert!(asked() < 4, "{why}");
                if sleeps {
                    s.reconnect_due(at + 9 * 3600, true);
                    at = s.next_reconnect().unwrap();
                }
                assert!(s.reconnect_due(at, false));
                wait_until(&mut s, "that try to break off", |s| {
                    !s.agents.is_running(tid) && s.agents.pending_threads().is_empty()
                });
            }
            assert_eq!(asked(), 4, "{why}");
            s.agents.close(tid);
        }
    }
}

/// A try that never got through costs nothing, so those go on, and the work with them.
#[test]
fn claude_code_with_no_connection_is_waited_for_and_goes_on() {
    let dir = scratch("offline-claude");
    let end = claude_fails("API Error: Unable to connect to API (ECONNREFUSED)");
    std::fs::write(dir.join("says"), format!("{end}\n")).unwrap();
    let mut s = claude_that_says(&dir);
    send(&mut s, "make a long page");
    let tid = s.active_thread.unwrap();
    wait_until(&mut s, "the wait", |s| s.threads[0].reconnect.is_some() && !s.agents.is_running(tid));
    for tries in 1..=20 {
        if tries == 20 {
            let said = r#"{"type":"assistant","message":{"content":[{"type":"text","text":"Here it is"}]},"parent_tool_use_id":null}
{"type":"result","subtype":"success","is_error":false,"result":"Here it is"}"#;
            std::fs::write(dir.join("says"), format!("{BEGUN}\n{said}\n")).unwrap();
        }
        let at = s.next_reconnect().expect("another try");
        assert!(s.reconnect_due(at, false));
        wait_until(&mut s, "that try to end", |s| !s.agents.is_running(tid) && s.agents.pending_threads().is_empty());
    }
    assert!(!s.turn_running(tid) && s.threads[0].reconnect.is_none());
    assert!(matches!(s.threads[0].items.last(), Some(Item::Assistant { text }) if text == "Here it is"));
    s.agents.close(tid);
}

/// A Pi that answers every message with the lines in `says`.
fn pi_that_says(dir: &Path) -> Molly {
    let bin = script(
        dir,
        "pi",
        r#"here="$(dirname "$0")"
while read -r line; do
  case "$line" in
    *get_state*) echo '{"type":"response","command":"get_state","success":true,"data":{"model":{"provider":"local","id":"m"},"sessionId":"s"}}';;
    *'"type":"prompt"'*)
      echo "$line" >> "$here/asked.log"
      echo '{"type":"response","command":"prompt","success":true,"data":{"disposition":"started"}}'
      cat "$here/says"
      echo '{"type":"agent_settled","aborted":false}';;
  esac
done
"#,
    );
    with_harness("pi", bin, dir)
}

/// Pi 1.11's own lines for a reply that broke off just after it began, and while a file was written.
#[test]
fn a_pi_reply_that_keeps_breaking_off_is_asked_for_three_more_times() {
    let begun = r#"{"type":"message_start","message":{"role":"assistant","content":[],"stopReason":"pending"}}"#;
    // Older ones, as 0.73, begin with another word there.
    let older = r#"{"type":"message_start","message":{"role":"assistant","content":[],"stopReason":"stop"}}"#;
    let file = r#"{"type":"message_update","assistantMessageEvent":{"type":"toolcall_start","contentIndex":0,"id":"t1","toolName":"write"}}
{"type":"message_update","assistantMessageEvent":{"type":"toolcall_delta","contentIndex":0,"delta":"{\"content\":\"<html>"}}"#;
    let end = r#"{"type":"message_end","message":{"role":"assistant","content":[],"stopReason":"error","errorMessage":"terminated: read ECONNRESET"}}
{"type":"auto_retry_end","success":false,"attempt":3,"finalError":"terminated: read ECONNRESET"}"#;
    for (what, reply) in
        [("just begun", begun.to_owned()), ("older", older.into()), ("a file", format!("{begun}\n{file}"))]
    {
        for sleeps in [false, true] {
            let dir = scratch("offline-pi");
            std::fs::write(dir.join("says"), format!("{reply}\n{end}\n")).unwrap();
            let mut s = pi_that_says(&dir);
            send(&mut s, "make a long page");
            let tid = s.active_thread.unwrap();
            let asked = || read(&dir, "asked.log").lines().count();
            wait_until(&mut s, "the wait", |s| s.threads[0].reconnect.is_some() && !s.agents.is_running(tid));
            while let Some(mut at) = s.next_reconnect() {
                assert!(asked() < 4, "{what}, sleeps: {sleeps}");
                if sleeps {
                    s.reconnect_due(at + 9 * 3600, true);
                    at = s.next_reconnect().unwrap();
                }
                assert!(s.reconnect_due(at, false));
                wait_until(&mut s, "that try to break off", |s| {
                    !s.agents.is_running(tid) && s.agents.pending_threads().is_empty()
                });
            }
            assert_eq!(asked(), 4, "{what}, sleeps: {sleeps}");
            assert!(matches!(
                s.threads[0].items.last(),
                Some(Item::Notice { action: Some(NoticeAction::SendAgain), .. })
            ));
            s.agents.close(tid);
        }
    }
}

/// Pi begins a message for a request that never got through, too, with the error already in it.
#[test]
fn pi_with_no_connection_is_waited_for_and_goes_on() {
    let dir = scratch("offline-pi-gone");
    let gone = r#""message":{"role":"assistant","content":[],"stopReason":"error","errorMessage":"Connection error.: getaddrinfo ENOTFOUND api.example.com"}"#;
    std::fs::write(
        dir.join("says"),
        format!("{{\"type\":\"message_start\",{gone}}}\n{{\"type\":\"message_end\",{gone}}}\n"),
    )
    .unwrap();
    let mut s = pi_that_says(&dir);
    send(&mut s, "make a long page");
    let tid = s.active_thread.unwrap();
    wait_until(&mut s, "the wait", |s| s.threads[0].reconnect.is_some() && !s.agents.is_running(tid));
    for tries in 1..=20 {
        if tries == 20 {
            let said = r#"{"type":"message_start","message":{"role":"assistant","content":[],"stopReason":"pending"}}
{"type":"message_end","message":{"role":"assistant","content":[{"type":"text","text":"Here it is"}],"stopReason":"stop"}}"#;
            std::fs::write(dir.join("says"), format!("{said}\n")).unwrap();
        }
        let at = s.next_reconnect().expect("another try");
        assert!(s.reconnect_due(at, false));
        wait_until(&mut s, "that try to end", |s| !s.agents.is_running(tid) && s.agents.pending_threads().is_empty());
    }
    assert!(!s.turn_running(tid) && s.threads[0].reconnect.is_none());
    assert!(matches!(s.threads[0].items.last(), Some(Item::Assistant { text }) if text == "Here it is"));
    s.agents.close(tid);
}

/// An OpenCode that answers every message with the lines in `says`, where ID is the message's own.
fn opencode_that_says(dir: &Path) -> Molly {
    let agent =
        FAKE_ACP.replace("      pid=$id\n", "      pid=$id\n      sed \"s/ID/$id/\" \"$here/says\"; continue\n");
    assert_ne!(agent, FAKE_ACP);
    with_harness("opencode", script(dir, "opencode", &agent), dir)
}
fn opencode_retries(error: &serde_json::Value) -> String {
    serde_json::json!({"jsonrpc":"2.0","method":"session/update","params":{"sessionId":"s-1","update":{"sessionUpdate":"session_info_update","_meta":{"opencode/retry":{"attempt":2,"nextRetryAt":"2026-12-25T07:12:06.348Z","error":error}}}}}).to_string()
}
fn opencode_fails(error: &serde_json::Value) -> String {
    let mut data = serde_json::json!({"service":"session","errorName":error["type"]});
    if !error["status"].is_null() {
        data["status"] = error["status"].clone();
    }
    let why = format!("Internal error: {}", error["message"].as_str().unwrap());
    serde_json::json!({"jsonrpc":"2.0","id":"ID","error":{"code":-32603,"message":why,"data":data}})
        .to_string()
        .replace("\"ID\"", "ID")
}

/// OpenCode's own lines for a reply that broke off before its first words. The error of 2.6.7 has the
/// status of the service's answer; 1.19 has other words for it than for no answer at all.
#[test]
fn an_opencode_reply_that_keeps_breaking_off_is_asked_for_three_more_times() {
    let broke = serde_json::json!({"type":"provider.transport","message":"Connection lost while reading the response: ECONNRESET: The socket connection was closed unexpectedly.","status":200});
    let never = serde_json::json!({"type":"provider.transport","message":"ECONNRESET: The socket connection was closed unexpectedly."});
    let older = serde_json::json!({"type":"APIError","message":"Connection reset by server"});
    for (what, says) in [
        ("every try of its own", [opencode_retries(&broke), opencode_fails(&broke)]),
        ("only the last", [opencode_retries(&never), opencode_fails(&broke)]),
        ("only an earlier one", [opencode_retries(&broke), opencode_fails(&never)]),
        ("OpenCode 1", [String::new(), opencode_fails(&older)]),
    ] {
        for sleeps in [false, true] {
            let dir = scratch("offline-opencode");
            std::fs::write(dir.join("says"), says.join("\n") + "\n").unwrap();
            let mut s = opencode_that_says(&dir);
            send(&mut s, "make a long page");
            let tid = s.active_thread.unwrap();
            wait_until(&mut s, "the wait", |s| s.threads[0].reconnect.is_some() && !s.agents.is_running(tid));
            while let Some(mut at) = s.next_reconnect() {
                assert!(asked(&dir, "") < 4, "{what}, sleeps: {sleeps}");
                if sleeps {
                    s.reconnect_due(at + 9 * 3600, true);
                    at = s.next_reconnect().unwrap();
                }
                assert!(s.reconnect_due(at, false));
                wait_until(&mut s, "that try to break off", |s| {
                    !s.agents.is_running(tid) && s.agents.pending_threads().is_empty()
                });
            }
            assert_eq!(asked(&dir, ""), 4, "{what}, sleeps: {sleeps}");
            assert!(matches!(
                s.threads[0].items.last(),
                Some(Item::Notice { action: Some(NoticeAction::SendAgain), .. })
            ));
            s.agents.close(tid);
        }
    }
}

#[test]
fn opencode_with_no_connection_is_waited_for_and_goes_on() {
    let dir = scratch("offline-opencode-gone");
    let gone = serde_json::json!({"type":"provider.transport","message":"Can't reach api.example.com. Check the network connection. (getaddrinfo ENOTFOUND api.example.com)"});
    std::fs::write(dir.join("says"), format!("{}\n{}\n", opencode_retries(&gone), opencode_fails(&gone))).unwrap();
    let mut s = opencode_that_says(&dir);
    send(&mut s, "make a long page");
    let tid = s.active_thread.unwrap();
    wait_until(&mut s, "the wait", |s| s.threads[0].reconnect.is_some() && !s.agents.is_running(tid));
    for tries in 1..=20 {
        if tries == 20 {
            let said = r#"{"jsonrpc":"2.0","method":"session/update","params":{"sessionId":"s-1","update":{"sessionUpdate":"agent_message_chunk","content":{"type":"text","text":"Here it is"}}}}
{"jsonrpc":"2.0","id":ID,"result":{"stopReason":"end_turn"}}"#;
            std::fs::write(dir.join("says"), format!("{said}\n")).unwrap();
        }
        let at = s.next_reconnect().expect("another try");
        assert!(s.reconnect_due(at, false));
        wait_until(&mut s, "that try to end", |s| !s.agents.is_running(tid) && s.agents.pending_threads().is_empty());
    }
    assert!(!s.turn_running(tid) && s.threads[0].reconnect.is_none());
    assert!(matches!(s.threads[0].items.last(), Some(Item::Assistant { text }) if text == "Here it is"));
    s.agents.close(tid);
}

#[test]
fn acp_tool_calls_keep_what_they_are_when_updates_say_less() {
    let dir = scratch("acp-labels");
    let bin = script(&dir, "opencode", FAKE_ACP);
    let mut s = with_harness("opencode", bin, &dir);
    send(&mut s, "read outside the folder");
    let tid = s.active_thread.unwrap();
    wait_until(&mut s, "the permission request", |s| s.threads[0].has_pending_approval());
    let Some(Item::Approval { tool, summary, .. }) =
        s.threads[0].items.iter().find(|i| matches!(i, Item::Approval { .. }))
    else {
        panic!("approval card");
    };
    assert_eq!((tool.as_str(), summary.as_str()), ("Read", "/elsewhere/secret.txt"));
    let rid = pending_id(&s);
    s.answer_approval(tid, &rid, "once");
    wait_until(&mut s, "the turn", |s| !s.agents.is_running(tid));
    let t = &s.threads[0];
    assert!(
        matches!(t.tool("r1"), Some(Item::Tool { name, summary, state: ToolState::Done, output, .. })
            if name == "Read" && summary == "/elsewhere/secret.txt" && output == "The word is plum."),
        "{:?}",
        t.tool("r1")
    );
    assert!(read(&dir, "perm.log").contains(r#""id":0,"result":{"outcome":{"outcome":"selected","optionId":"once"}}"#));
    assert!(t.items.contains(&Item::Assistant { text: "plum".into() }), "{:?}", t.items);
}

#[test]
fn acp_sign_in_uses_the_agents_own_method_and_retries_the_prompt() {
    let dir = scratch("acp-auth");
    std::fs::write(dir.join("notes.txt"), "x\ny\n").unwrap();
    std::fs::write(dir.join("needs-auth"), "").unwrap();
    let bin = script(&dir, "agy", FAKE_ACP);
    let mut s = with_harness("antigravity", bin, &dir);
    send(&mut s, "Summarize my notes");
    let tid = s.active_thread.unwrap();
    wait_until(&mut s, "the sign-in card", |s| {
        s.threads[0].items.iter().any(|i| matches!(i, Item::SignIn { .. })) && !s.agents.is_running(s.threads[0].id)
    });
    assert!(!read(&dir, "in.log").contains(r#""method":"session/prompt""#));

    s.sign_in(tid, "oauth");
    wait_until(&mut s, "the retried prompt", |s| s.threads[0].has_pending_approval());
    assert!(read(&dir, "in.log").contains(r#""methodId":"oauth""#));
    assert_eq!(read(&dir, "in.log").matches(r#""method":"session/prompt""#).count(), 1);
    assert!(s.threads[0].items.iter().any(|i| matches!(i, Item::SignIn { done: true, .. })));
    let rid = pending_id(&s);
    s.answer_approval(tid, &rid, "no");
    wait_until(&mut s, "the turn", |s| !s.agents.is_running(tid));
    assert!(s.threads[0].items.iter().any(|i| matches!(i, Item::Approval { state: ApprovalState::Denied, .. })));
}

/// OpenCode as it goes on: it asks before an edit, and ends its turn without a word at a no.
const ASKING_ACP: &str = r#"
idof() { sed -n 's/^{"id":\([0-9]*\),.*/\1/p' <<< "$1"; }
out() { printf '%s\n' "$1"; }
update() { out '{"jsonrpc":"2.0","method":"session/update","params":{"sessionId":"s-1","update":'"$1"'}}'; }
while read -r line; do
  id=$(idof "$line")
  case "$line" in
    *'"method":"initialize"'*) out '{"jsonrpc":"2.0","id":'$id',"result":{"protocolVersion":1,"agentCapabilities":{"loadSession":true}}}';;
    *'"method":"session/new"'*) out '{"jsonrpc":"2.0","id":'$id',"result":{"sessionId":"s-1"}}';;
    *'"method":"session/prompt"'*)
      call='"toolCallId":"e'$id'","title":"edit","kind":"edit","locations":[{"path":"'"$PWD"'/tea.html"}]'
      diff='"content":[{"type":"diff","path":"'"$PWD"'/tea.html","oldText":"Simply","newText":"Slowly"}]'
      update '{"sessionUpdate":"tool_call",'"$call"',"status":"in_progress"}'
      out '{"jsonrpc":"2.0","id":7,"method":"session/request_permission","params":{"sessionId":"s-1","toolCall":{'"$call,$diff"'},"options":[{"optionId":"once","name":"Allow once","kind":"allow_once"},{"optionId":"reject","name":"Reject","kind":"reject_once"}]}}'
      read -r answer
      case "$answer" in
        *reject*) update '{"sessionUpdate":"tool_call_update",'"$call"',"status":"failed"}';;
        *) update '{"sessionUpdate":"tool_call_update",'"$call,$diff"',"status":"completed"}';;
      esac
      out '{"jsonrpc":"2.0","id":'$id',"result":{"stopReason":"end_turn"}}';;
    *) out '{"jsonrpc":"2.0","id":'$id',"result":{}}';;
  esac
done
"#;

#[test]
fn an_edit_that_was_not_allowed_says_so_and_can_be_asked_for_again() {
    let dir = scratch("acp-refused");
    let mut s = with_harness("opencode", script(&dir, "opencode", ASKING_ACP), &dir);
    send(&mut s, "Say it slowly");
    let tid = s.active_thread.unwrap();
    let ends = |s: &Molly| {
        s.threads[0]
            .items
            .iter()
            .filter(|i| matches!(i, Item::Notice { text, error: false, .. } if text == NOT_ALLOWED))
            .count()
    };
    for (answer, refused) in [("reject", 1), ("once", 1)] {
        wait_until(&mut s, "the request", |s| s.threads[0].has_pending_approval());
        let rid = pending_id(&s);
        s.answer_approval(tid, &rid, answer);
        wait_until(&mut s, "the turn", |s| !s.agents.is_running(tid));
        assert_eq!(ends(&s), refused, "only a no ends the turn on it: {:?}", s.threads[0].items);
        let steps = crate::trail::steps(&s.threads[0].items, 0, s.threads[0].items.len());
        let sum = crate::trail::outcome(&steps, None);
        assert_eq!((sum.failed, sum.refused.as_slice()), (0, &["tea.html".to_owned()][..]), "{steps:?}");
        assert_eq!(
            (sum.added, sum.removed),
            if answer == "once" { (1, 1) } else { (0, 0) },
            "what wasn't allowed changed nothing"
        );
        if answer == "once" {
            break;
        }
        let at = s.threads[0].items.iter().position(|i| matches!(i, Item::Tool { .. })).unwrap();
        let notice = s.threads[0].items.len() - 1;
        assert_eq!(s.not_allowed_step(&s.threads[0], notice), Some(at), "the line under the answer asks again");
        s.retry_step(tid, at);
        assert_eq!(s.not_allowed_step(&s.threads[0], notice), None, "once");
        assert!(
            s.threads[0]
                .items
                .iter()
                .any(|i| matches!(i, Item::User { text, .. } if text.starts_with("Ask me for this again")))
        );
    }
    s.agents.close(tid);
}

#[test]
fn acp_sign_in_after_dispatch_preserves_partial_work_without_replaying() {
    let dir = scratch("acp-auth-mid-turn");
    std::fs::write(dir.join("expire-during-prompt"), "").unwrap();
    let bin = script(&dir, "agy", FAKE_ACP);
    let mut s = with_harness("antigravity", bin, &dir);
    send(&mut s, "change the draft");
    let tid = s.active_thread.unwrap();
    wait_until(&mut s, "the interrupted turn", |s| {
        !s.agents.is_running(tid)
            && s.threads[0].items.iter().any(|i| {
                matches!(i,
            Item::Notice { error: true, text, .. } if text.contains("won’t send your message again by itself"))
            })
    });
    assert!(s.threads[0].items.contains(&Item::Assistant { text: "I started editing.".into() }));
    s.sign_in(tid, "oauth");
    wait_until(&mut s, "sign-in completes", |s| {
        s.threads[0].items.iter().any(|i| matches!(i, Item::SignIn { done: true, .. }))
    });

    // A subsequent turn must finish without the interrupted prompt appearing before it.
    send(&mut s, "look at this");
    wait_until(&mut s, "the next turn finishes", |s| !s.agents.is_running(tid));
    assert_eq!(read(&dir, "in.log").matches("change the draft").count(), 1);
    send(&mut s, "change the draft");
    wait_until(&mut s, "the explicit resend finishes", |s| {
        s.threads[0].items.contains(&Item::Assistant { text: "The edit finished.".into() })
    });
    assert_eq!(read(&dir, "in.log").matches("change the draft").count(), 2);
}

#[test]
fn acp_terminal_sign_in_continues_once_the_login_exits_cleanly() {
    let dir = scratch("acp-terminal-auth");
    std::fs::write(dir.join("notes.txt"), "x\ny\n").unwrap();
    std::fs::write(dir.join("needs-auth"), "").unwrap();
    let bin = script(&dir, "copilot", FAKE_ACP);
    let mut s = with_harness("copilot", bin, &dir);
    send(&mut s, "Summarize my notes");
    let tid = s.active_thread.unwrap();
    wait_until(&mut s, "the sign-in card", |s| {
        s.threads[0].items.iter().any(|i| matches!(i, Item::SignIn { .. })) && !s.agents.is_running(s.threads[0].id)
    });
    let methods = s.threads[0]
        .items
        .iter()
        .find_map(|i| match i {
            Item::SignIn { methods, .. } => Some(methods.clone()),
            _ => None,
        })
        .unwrap();
    let logins: Vec<_> = methods.iter().map(|m| m.terminal.clone()).collect();
    assert_eq!(logins[0], None);
    assert_eq!(
        logins[1],
        Some(TerminalLogin {
            command: Some("/opt/example/bin/example".into()),
            args: vec!["login".into()],
            env: Vec::new()
        })
    );
    assert_eq!(
        logins[2],
        Some(TerminalLogin {
            command: None,
            args: vec!["--login".into()],
            env: vec![("EXAMPLE_AUTH".into(), "1".into())]
        })
    );

    // The terminal login (run by the user) exits 0: Molly confirms with the agent and retries.
    let status = dir.join("login.status");
    std::fs::write(&status, "0\n").unwrap();
    s.agents.send(tid, Cmd::AwaitLogin { method_id: "cli-login".into(), status: status.clone(), confirm: true });
    wait_until(&mut s, "the retried prompt", |s| s.threads[0].has_pending_approval());
    assert!(read(&dir, "in.log").contains(r#""methodId":"cli-login""#));
    assert!(!status.exists(), "the status file is cleaned up");
    let cards = s.threads[0].items.iter().filter(|i| matches!(i, Item::SignIn { .. })).count();
    assert_eq!(cards, 1);
    assert!(s.threads[0].items.iter().any(|i| matches!(i, Item::SignIn { done: true, .. })));
    let rid = pending_id(&s);
    s.answer_approval(tid, &rid, "no");
    wait_until(&mut s, "the turn", |s| !s.agents.is_running(tid));
}

fn sign_in_card_up(s: &mut Molly) {
    wait_until(s, "the sign-in card", |s| {
        s.threads[0].items.iter().any(|i| matches!(i, Item::SignIn { .. })) && !s.agents.is_running(s.threads[0].id)
    });
}

/// A browser sign-in that never comes back (a page that won't load) can be given up on and
/// tried again: a second click replaces the first, Cancel asks the agent to drop it, and the
/// retry still sends the message that needed it.
#[test]
fn acp_sign_in_can_be_cancelled_and_tried_again() {
    let dir = scratch("acp-auth-cancel");
    std::fs::write(dir.join("notes.txt"), "x\ny\n").unwrap();
    std::fs::write(dir.join("needs-auth"), "").unwrap();
    std::fs::write(dir.join("slow-auth"), "").unwrap();
    let mut s = with_harness("antigravity", script(&dir, "agy", FAKE_ACP), &dir);
    send(&mut s, "Summarize my notes");
    let tid = s.active_thread.unwrap();
    sign_in_card_up(&mut s);

    s.sign_in(tid, "oauth");
    assert_eq!(s.threads[0].signing_in.as_deref(), Some("Log in with Example"), "the card shows the wait");
    s.sign_in(tid, "oauth");
    s.cancel_sign_in(tid);
    assert_eq!(s.threads[0].signing_in, None, "Cancel offers the sign-ins again at once");
    let cancels = |dir: &Path| read(dir, "in.log").matches("$/cancel_request").count();
    wait_until(&mut s, "both sign-ins dropped", |_| cancels(&dir) == 2);
    assert!(s.agents.has_conn(tid), "an agent that drops the sign-in keeps running");

    std::fs::remove_file(dir.join("slow-auth")).unwrap();
    s.sign_in(tid, "oauth");
    wait_until(&mut s, "the retried prompt", |s| s.threads[0].has_pending_approval());
    let t = &s.threads[0];
    assert_eq!(t.signing_in, None);
    assert!(t.items.iter().any(|i| matches!(i, Item::SignIn { done: true, .. })));
    assert!(
        !t.items.iter().any(|i| matches!(i, Item::Notice { error: true, .. })),
        "giving up isn't an error: {:?}",
        t.items
    );
    let rid = pending_id(&s);
    s.answer_approval(tid, &rid, "no");
    wait_until(&mut s, "the turn", |s| !s.agents.is_running(tid));
}

/// An agent that keeps waiting on a cancelled sign-in is ended, so the next try starts clean.
#[test]
fn an_agent_that_ignores_a_cancelled_sign_in_is_ended() {
    let dir = scratch("acp-auth-deaf");
    std::fs::write(dir.join("needs-auth"), "").unwrap();
    std::fs::write(dir.join("deaf-auth"), "").unwrap();
    let mut s = with_harness("antigravity", script(&dir, "agy", FAKE_ACP), &dir);
    send(&mut s, "hello");
    let tid = s.active_thread.unwrap();
    sign_in_card_up(&mut s);

    s.sign_in(tid, "oauth");
    let first = s.agents.pid(tid).expect("the agent runs");
    s.cancel_sign_in(tid);
    wait_until(&mut s, "the agent ended", |s| !s.agents.has_conn(tid));
    assert!(
        !s.threads[0].items.iter().any(|i| matches!(i, Item::Notice { error: true, .. })),
        "{:?}",
        s.threads[0].items
    );

    std::fs::remove_file(dir.join("deaf-auth")).unwrap();
    s.sign_in(tid, "oauth");
    assert_ne!(s.agents.pid(tid), Some(first), "a fresh agent signs in");
    wait_until(&mut s, "the sign-in", |s| {
        s.threads[0].items.iter().any(|i| matches!(i, Item::SignIn { done: true, .. }))
    });
    assert_eq!(s.threads[0].signing_in, None);
}

#[test]
fn claude_gets_every_answer_at_once_and_drops_withdrawn_requests() {
    let dir = scratch("claude-ask");
    let bin = script(&dir, "claude", FAKE_CLAUDE);
    let mut s = with_harness("claude", bin, &dir);
    send(&mut s, "ask me");
    let tid = s.active_thread.unwrap();
    wait_until(&mut s, "the questions", |s| s.threads[0].has_pending_approval());
    let asked = s.threads[0].items.iter().find_map(Item::questions).unwrap();
    assert_eq!(asked.iter().map(|q| q.title.as_str()).collect::<Vec<_>>(), ["Color?", "Size?"]);
    let crate::thread::FieldKind::Choice { options } = &asked[0].kind else { panic!("{asked:?}") };
    assert_eq!((options[0].label.as_str(), options[0].description.as_str()), ("Red", "Warm"));
    assert!(s.answer_typed(tid, "2"), "a number is one of the answers");
    assert_eq!(read(&dir, "answers.log"), "", "the rest is still being asked");
    assert!(s.answer_typed(tid, "Somewhere in between"), "and so are words of their own");
    wait_until(&mut s, "the turn", |s| !s.agents.is_running(tid));
    let answers = read(&dir, "answers.log");
    assert!(answers.contains(r#""behavior":"allow""#), "{answers}");
    assert!(answers.contains(r#""answers":{"Color?":"Blue","Size?":"Somewhere in between"}"#), "{answers}");
    assert!(!s.answer_typed(tid, "Blue"), "with nothing asked it's a message");

    send(&mut s, "withdraw");
    wait_until(&mut s, "the withdrawn request", |s| {
        !s.agents.is_running(tid)
            && s.threads[0]
                .items
                .iter()
                .any(|i| matches!(i, Item::Approval { tool, state: ApprovalState::Expired, .. } if tool == "Bash"))
    });
    assert_eq!(s.threads[0].status, ThreadStatus::Idle);
}

#[test]
fn claude_starts_over_when_its_saved_conversation_is_gone() {
    let dir = scratch("claude-gone");
    std::fs::write(dir.join("a.txt"), "one").unwrap();
    let bin = script(&dir, "claude", FAKE_CLAUDE);
    let mut s = with_harness("claude", bin, &dir);
    send(&mut s, "ask me");
    let tid = s.active_thread.unwrap();
    wait_until(&mut s, "the question", |s| s.threads[0].has_pending_approval());
    s.stop_active_turn();
    wait_until(&mut s, "the stop", |s| !s.agents.is_running(tid));
    // As after a restart: the saved session id no longer exists on disk.
    s.agents.close(tid);
    s.threads[0].session_id = Some("gone".into());
    send(&mut s, "Say hello");
    wait_until(&mut s, "the fresh session", |s| {
        s.threads[0].has_pending_approval() && s.threads[0].session_id.as_deref() == Some("sess-1")
    });
    let t = &s.threads[0];
    assert!(
        t.items
            .iter()
            .any(|i| matches!(i, Item::Notice { text, .. } if text.contains("carries on from the messages here"))),
        "{:?}",
        t.items
    );
    assert!(!t.items.iter().any(|i| matches!(i, Item::Notice { error: true, .. })), "{:?}", t.items);
    let args = read(&dir, "args.log");
    let runs: Vec<&str> = args.lines().collect();
    assert!(runs[runs.len() - 2].contains("--resume gone") && !runs[runs.len() - 1].contains("--resume"), "{args}");
    assert!(t.queued.len() <= 1, "the message isn't kept twice: {:?}", t.queued);
}

#[test]
fn an_agent_that_lost_its_session_is_told_what_was_said() {
    for (agent, cli, fixture, log) in
        [("codex", "codex", FAKE_CODEX, "turns.log"), ("antigravity", "agy", FAKE_ACP, "in.log")]
    {
        // Every way of opening a saved session fails, and starting one works.
        let gone = r#"case "$line" in *'"method":"thread/resume"'*|*'"method":"session/load"'*)
          printf '%s\n' '{"jsonrpc":"2.0","id":'$id',"error":{"code":-32602,"message":"no such session"}}'; continue;; esac
  case "$line" in"#;
        let fixture = fixture.replacen(r#"case "$line" in"#, gone, 1);
        let dir = scratch(&format!("lost-{agent}"));
        let mut s = with_harness(agent, script(&dir, cli, &fixture), &dir);
        send(&mut s, "look at this first");
        let tid = s.active_thread.unwrap();
        wait_until(&mut s, "the first turn", |s| !s.agents.is_running(tid) && s.threads[0].session_id.is_some());
        s.agents.close(tid);
        let before = read(&dir, log).len();
        send(&mut s, "look at this second");
        wait_until(&mut s, "the next turn", |s| {
            !s.agents.is_running(tid) && read(&dir, log)[before..].contains("look at this second")
        });
        let sent = read(&dir, log)[before..].to_owned();
        assert!(
            sent.contains("an earlier session of yours") && sent.contains("User: look at this first"),
            "{agent}: {sent}"
        );
        let t = &s.threads[0];
        assert!(t.handoff_from.is_none() && t.session_id.is_some(), "it goes over once");
        assert_eq!(
            t.items
                .iter()
                .filter(
                    |i| matches!(i, Item::Notice { text, .. } if text.contains("carries on from the messages here"))
                )
                .count(),
            1,
            "{:?}",
            t.items
        );
        // A chat started from a message knows what came before it too.
        let before = read(&dir, log).len();
        let fork = s.fork_thread(tid, 0).unwrap();
        send(&mut s, "look at this third");
        wait_until(&mut s, "the fork's turn", |s| {
            !s.agents.is_running(fork) && read(&dir, log)[before..].contains("look at this third")
        });
        assert!(read(&dir, log)[before..].contains("User: look at this first"), "{agent}");
        s.agents.close(tid);
        s.agents.close(fork);
    }
}

#[test]
fn a_moved_chat_keeps_only_sessions_that_open_in_another_folder() {
    let mut t = Thread::new(1, "Fix it".into(), None);
    t.provider = "opencode".into();
    t.cwd = Some("/old".into());
    t.session_id = Some("one".into());
    t.sessions = [("claude".to_owned(), "two".to_owned()), ("codex".to_owned(), "three".to_owned())].into();
    t.move_to("/old".into(), "opencode".into());
    assert!(t.session_id.is_some() && t.sessions.len() == 2, "it didn't move");
    t.move_to("/new".into(), "opencode".into());
    assert_eq!((t.session_id.as_deref(), t.handoff_from.as_deref()), (None, Some("opencode")));
    assert_eq!(t.sessions.keys().collect::<Vec<_>>(), ["codex"]);
    let mut t = Thread::new(1, "Fix it".into(), None);
    t.provider = "codex".into();
    t.session_id = Some("three".into());
    t.move_to("/new".into(), "codex".into());
    assert!(t.session_id.is_some() && t.handoff_from.is_none(), "Codex opens it in the new folder");
}

#[test]
fn codex_that_cannot_start_ends_the_turn_with_its_reason() {
    let dir = scratch("codex-fails");
    std::fs::write(dir.join("init-fails"), "").unwrap();
    let bin = script(&dir, "codex", FAKE_CODEX);
    let mut s = with_harness("codex", bin, &dir);
    send(&mut s, "hello");
    let tid = s.active_thread.unwrap();
    wait_until(&mut s, "the failed start", |s| !s.agents.is_running(tid));
    assert!(!s.agents.has_conn(tid), "Molly ends the process that couldn't start");
    assert!(
        matches!(s.threads[0].items.last(), Some(Item::Notice { text, error: true, action: Some(NoticeAction::SendAgain) }) if text == "Couldn't start Codex: The config file is broken."),
        "{:?}",
        s.threads[0].items
    );
    send(&mut s, "hello again");
    wait_until(&mut s, "the second failure", |s| {
        !s.agents.is_running(tid)
            && s.threads[0]
                .items
                .iter()
                .filter(
                    |i| matches!(i, Item::Notice { text, error: true, .. } if text.contains("config file is broken")),
                )
                .count()
                == 2
    });
    assert_eq!(s.threads[0].status, ThreadStatus::Idle);
    assert_eq!(read(&dir, "init.log").lines().count(), 2, "each message starts a fresh Codex");
}

/// Claude Code as it answers with nobody signed in. `begun` makes it lose the sign-in halfway.
const SIGNED_OUT_CLAUDE: &str = r#"
here="$(dirname "$0")"
if [ "$1" = auth ]; then echo "$CLAUDE_CONFIG_DIR" > "$here/login.env"; touch "$here/signed-in"; exit "$(cat "$here/login.exit" 2>/dev/null || echo 0)"; fi
[ -e "$here/signed-in" ] && in=1
while read -r line; do
  case "$line" in
    *'"type":"control_request"'*) continue;;
  esac
  echo "$line" >> "$here/asked.log"
  echo '{"type":"system","subtype":"init","session_id":"sess-1"}'
  if [ -n "$in" ]; then echo '{"type":"result","subtype":"success","is_error":false,"result":"Hello"}'; continue; fi
  case "$line" in *begun*) echo '{"type":"assistant","message":{"content":[{"type":"text","text":"Reading"}]},"parent_tool_use_id":null}';; esac
  echo '{"type":"assistant","message":{"model":"<synthetic>","content":[{"type":"text","text":"Not logged in · Please run /login"}]},"error":"authentication_failed","is_api_error_message":true}'
  echo '{"type":"result","subtype":"success","is_error":true,"result":"Not logged in · Please run /login"}'
done
"#;

#[test]
fn a_signed_out_claude_offers_its_own_login_and_goes_on_after_it() {
    for (message, goes_on) in [("hello", "hello"), ("begun", "Continue where you left off.")] {
        let dir = scratch("claude-signed-out");
        let bin = script(&dir, "claude", SIGNED_OUT_CLAUDE);
        let mut s = with_harness("claude", bin.clone(), &dir);
        send(&mut s, message);
        let tid = s.active_thread.unwrap();
        let offered = |s: &Molly| match s.threads[0].items.last() {
            Some(Item::SignIn { methods, done: false, .. }) => Some(methods[0].clone()),
            _ => None,
        };
        wait_until(&mut s, "the sign-in line", |s| !s.agents.is_running(tid) && offered(s).is_some());
        let method = offered(&s).unwrap();
        assert_eq!((method.name.as_str(), method.description.as_str()), ("Sign in", "Claude Code said: Not logged in"));
        assert_eq!(method.terminal.unwrap().args, ["auth", "login"]);
        assert!(!s.threads[0].items.iter().any(|i| matches!(i, Item::Notice { .. })), "said once");

        // One that fails says so, and the line still offers it.
        let run = |s: &mut Molly, n: u32| {
            let status = dir.join(format!("{n}.status"));
            let (program, args) =
                terminal_login_command(&bin.to_string_lossy(), &["auth".into(), "login".into()], &[], &status, false);
            s.threads[0].signing_in = Some(method.name.clone());
            s.await_own_login(tid, status);
            std::process::Command::new(program).args(args).status().unwrap();
        };
        std::fs::write(dir.join("login.exit"), "1").unwrap();
        run(&mut s, 1);
        wait_until(&mut s, "the failed login", |s| s.threads[0].signing_in.is_none());
        assert_eq!(offered(&s).unwrap().description, "The last sign-in didn’t finish.");
        assert!(
            s.expanded_tools.contains(&crate::pages::sign_in_key(tid, s.threads[0].items.len() - 1)),
            "it says so without being asked"
        );

        std::fs::write(dir.join("login.exit"), "0").unwrap();
        run(&mut s, 2);
        wait_until(&mut s, "the answer", |s| {
            !s.agents.is_running(tid)
                && matches!(s.threads[0].items.last(), Some(Item::Assistant { text }) if text == "Hello")
        });
        let asked = read(&dir, "asked.log");
        assert_eq!(asked.lines().count(), 2, "sent once more, and only once");
        assert!(asked.lines().last().unwrap().contains(goes_on), "{asked}");
        assert!(s.threads[0].items.iter().any(|i| matches!(i, Item::SignIn { done: true, .. })));
        assert_eq!(s.agent_auth.get("claude").and_then(|a| a.signed_in), Some(true));
    }
}

/// Molly opened from the Dock or an app menu: `node` is only on the person's own `PATH`, as nvm
/// leaves it, and an agent from npm starts with `#!/usr/bin/env node`.
#[test]
fn a_sign_in_in_a_terminal_finds_what_the_agent_runs_on() {
    let dir = scratch("sign-in-path");
    let login = dir.join("login-bin");
    std::fs::create_dir_all(&login).unwrap();
    script(&login, "molly-test-node", "exit 0");
    let agent = script(&dir, "codex", "");
    std::fs::write(&agent, "#!/usr/bin/env molly-test-node\n").unwrap();
    let status = dir.join("login.status");
    with_test_paths(Some(login.to_str().unwrap()), "/usr/bin:/bin", || {
        let (program, args) = terminal_login_command(&agent.to_string_lossy(), &["login".into()], &[], &status, false);
        std::process::Command::new(program).args(args).env("PATH", "/usr/bin:/bin").status().unwrap();
    });
    assert_eq!(read(&dir, "login.status").trim(), "0", "127 is `env: molly-test-node: No such file or directory`");
}

#[test]
fn a_codex_that_starts_signed_out_offers_its_own_login() {
    let dir = scratch("codex-signed-out");
    std::fs::write(dir.join("init-fails"), "").unwrap();
    let bin = script(&dir, "codex", &FAKE_CODEX.replace("The config file is broken", "Not logged in"));
    let mut s = with_harness("codex", bin, &dir);
    send(&mut s, "hello");
    let tid = s.active_thread.unwrap();
    wait_until(&mut s, "the failed start", |s| !s.agents.is_running(tid));
    let Some(Item::SignIn { methods, done: false, .. }) = s.threads[0].items.last() else {
        panic!("{:?}", s.threads[0].items)
    };
    assert_eq!(methods[0].terminal.as_ref().unwrap().args, ["login"]);
}

#[test]
fn an_acp_agent_that_failed_to_start_starts_again_in_the_same_chat() {
    let dir = scratch("acp-start-fails");
    std::fs::write(dir.join("init-fails-once"), "").unwrap();
    let bin = script(&dir, "agy", FAKE_ACP);
    let mut s = with_harness("antigravity", bin, &dir);
    send(&mut s, "look at this");
    let tid = s.active_thread.unwrap();
    wait_until(&mut s, "the failed start", |s| !s.agents.is_running(tid));
    assert!(!s.agents.has_conn(tid), "Molly ends the process that couldn't start");
    let notice = s.threads[0].items.len() - 1;
    assert!(
        matches!(&s.threads[0].items[notice], Item::Notice { text, error: true, action: Some(NoticeAction::SendAgain) } if text == "Couldn't start Antigravity: Config file is unreadable."),
        "{:?}",
        s.threads[0].items
    );
    assert!(
        !s.threads[0].items.iter().any(|i| matches!(i, Item::Notice { text, .. } if text.contains("Start a new chat")))
    );

    // Send message again starts a second process, and the turn runs in the same chat.
    s.send_again(tid, notice);
    assert!(s.agents.is_running(tid));
    wait_until(&mut s, "the turn", |s| !s.agents.is_running(tid));
    assert_eq!(s.active_thread, Some(tid));
    assert_eq!(read(&dir, "args.log").lines().count(), 2, "a second process");
    assert_eq!(s.threads[0].session_id.as_deref(), Some("s-1"));
    assert!(matches!(&s.threads[0].items[notice], Item::Notice { action: None, .. }), "the button goes once used");
    assert_eq!(
        s.threads[0].items.iter().filter(|i| matches!(i, Item::Notice { error: true, .. })).count(),
        1,
        "{:?}",
        s.threads[0].items
    );
    assert_eq!(s.threads[0].status, ThreadStatus::Idle);
}

/// Sends `retry me` and checks the agent's retry line shows while it works and goes once the
/// reply arrives (the fake waits for a `go` file before answering).
fn retry_line_shows_until_the_reply(s: &mut Molly, dir: &Path, line: &str, reply: &str) {
    send(s, "retry me");
    let tid = s.active_thread.unwrap();
    wait_until(s, "the retry line", |s| s.threads[0].agent_status.is_some());
    assert_eq!(s.threads[0].agent_status.as_deref(), Some(line));
    assert!(s.agents.is_running(tid));
    assert_eq!(s.threads[0].status, ThreadStatus::Working);
    let saved = serde_json::to_string(&s.threads[0]).unwrap();
    assert!(!saved.contains(line), "never saved: {saved}");
    std::fs::write(dir.join("go"), "").unwrap();
    wait_until(s, "the reply", |s| !s.agents.is_running(tid));
    assert_eq!(s.threads[0].agent_status, None, "gone once the agent answers");
    assert!(s.threads[0].items.contains(&Item::Assistant { text: reply.into() }), "{:?}", s.threads[0].items);
    assert!(!s.threads[0].items.iter().any(|i| matches!(i, Item::Notice { .. })), "{:?}", s.threads[0].items);
}

#[test]
fn claude_retrying_a_request_shows_while_it_works() {
    let dir = scratch("claude-retry");
    let bin = script(&dir, "claude", FAKE_CLAUDE);
    let mut s = with_harness("claude", bin, &dir);
    retry_line_shows_until_the_reply(&mut s, &dir, "Claude Code is busy. Trying again", "Made it");
}

#[test]
fn codex_retrying_a_request_shows_while_it_works() {
    let dir = scratch("codex-retry");
    let bin = script(&dir, "codex", FAKE_CODEX);
    let mut s = with_harness("codex", bin, &dir);
    retry_line_shows_until_the_reply(&mut s, &dir, "Waiting for a connection", "Back again");
}

#[test]
fn claude_says_when_background_work_is_running() {
    use conn::Driver;
    let (mut io, rx) = conn::Io::for_test();
    let cfg = SpawnConfig {
        turn: TurnConfig::default(),
        cwd: "/tmp".into(),
        resume: None,
        copy: false,
        mcp: Vec::new(),
        codex: CodexOptions::default(),
        saved_controls: Vec::new(),
    };
    let mut claude = claude::Claude::new(&cfg);
    let changed = |tasks: &str| format!(r#"{{"type":"system","subtype":"background_tasks_changed","tasks":{tasks}}}"#);
    claude.line(&changed(r#"[{"task_id":"t1","task_type":"local_bash","description":"npm run dev"}]"#), &mut io);
    assert_eq!(rx.try_recv().map(|m| m.event), Ok(AgentEvent::Background(true)));
    // A watcher that isn't activity doesn't count.
    claude.line(&changed(r#"[{"task_id":"t2","task_type":"monitor","description":"watch","ambient":true}]"#), &mut io);
    assert_eq!(rx.try_recv().map(|m| m.event), Ok(AgentEvent::Background(false)));
    claude.line(&changed("[]"), &mut io);
    assert_eq!(rx.try_recv().map(|m| m.event), Ok(AgentEvent::Background(false)));
}

#[test]
fn an_acp_notice_that_it_is_retrying_shows_as_the_retry_line() {
    use conn::Driver;
    let (mut io, rx) = conn::Io::for_test();
    let cfg = SpawnConfig {
        turn: TurnConfig::default(),
        cwd: "/tmp".into(),
        resume: None,
        copy: false,
        mcp: Vec::new(),
        codex: CodexOptions::default(),
        saved_controls: Vec::new(),
    };
    let mut acp = acp::Acp::new("opencode", &cfg, None, 0);
    let notice = |title: &str| {
        format!(
            r#"{{"jsonrpc":"2.0","method":"session/update","params":{{"sessionId":"s","update":{{"sessionUpdate":"notice","title":"{title}","severity":"warning"}}}}}}"#
        )
    };
    // Between turns a notice stays a notice.
    acp.line(&notice("Free usage limit reached, retrying in 30s"), &mut io);
    assert!(matches!(rx.try_recv().map(|m| m.event), Ok(AgentEvent::Notice { .. })));
    acp.prompting_for_test();
    acp.line(&notice("Free usage limit reached, retrying in 30s"), &mut io);
    assert_eq!(
        rx.try_recv().map(|m| m.event),
        Ok(AgentEvent::Status(Some("OpenCode: Free usage limit reached, retrying in 30s".into())))
    );
    acp.line(&notice("Indexing finished"), &mut io);
    assert!(matches!(rx.try_recv().map(|m| m.event), Ok(AgentEvent::Notice { .. })));
}

#[test]
fn a_chat_whose_folder_is_gone_asks_where_to_work_before_starting() {
    let dir = scratch("folder-gone");
    let bin = script(&dir, "claude", &format!("pwd >> \"$(dirname \"$0\")/pwd.log\"\n{FAKE_CLAUDE}"));
    let mut s = with_harness("claude", bin, &dir);
    let gone = scratch("folder-gone-cwd");
    let other = scratch("folder-gone-other");
    send(&mut s, "look at this");
    let tid = s.active_thread.unwrap();
    wait_until(&mut s, "the first turn", |s| !s.agents.is_running(tid) && s.threads[0].session_id.is_some());
    s.agents.close(tid);
    // The chat worked in a folder that has since been deleted, and another project is selected.
    s.threads[0].cwd = Some(gone.to_string_lossy().into_owned());
    std::fs::remove_dir_all(&*gone).unwrap();
    s.projects.push(crate::state::Project { id: 2, name: "other".into(), path: other.to_string_lossy().into_owned() });
    s.active_project = Some(2);
    let runs = read(&dir, "pwd.log").lines().count();

    send(&mut s, "look at this");
    assert!(!s.agents.has_conn(tid), "no agent starts anywhere");
    assert!(!s.agents.is_running(tid));
    let t = &s.threads[0];
    assert_eq!(t.held.len(), 1, "the message waits");
    assert_eq!(t.cwd.as_deref(), Some(gone.to_string_lossy().as_ref()), "never moved without asking");
    assert_eq!(t.status, ThreadStatus::Idle);
    let notice = t
        .items
        .iter()
        .rposition(|i| matches!(i, Item::Notice { action: Some(NoticeAction::FolderMissing), .. }))
        .expect("a notice asks");
    assert_eq!(
        s.chat_project_folder(tid),
        Some(("fixture".into(), dir.to_string_lossy().into_owned())),
        "the chat's own project is offered"
    );

    // A second message waits with the first, under the same notice.
    send(&mut s, "look at this too");
    assert_eq!(s.threads[0].held.len(), 2);
    assert_eq!(
        s.threads[0]
            .items
            .iter()
            .filter(|i| matches!(i, Item::Notice { action: Some(NoticeAction::FolderMissing), .. }))
            .count(),
        1
    );
    std::thread::sleep(Duration::from_millis(100));
    assert_eq!(read(&dir, "pwd.log").lines().count(), runs, "nothing started");

    // Use the chat's project: the messages go there.
    s.use_project_folder(tid, notice);
    assert_eq!(s.threads[0].cwd.as_deref(), Some(dir.to_string_lossy().as_ref()));
    assert!(s.threads[0].held.is_empty());
    wait_until(&mut s, "the turns", |s| !s.agents.is_running(tid) && read(&dir, "prompts.log").lines().count() == 3);
    assert_eq!(read(&dir, "pwd.log").lines().last().map(str::to_owned), Some(dir.to_string_lossy().into_owned()));
    // Claude keeps sessions by folder, so it gets the conversation instead, once.
    assert!(!read(&dir, "args.log").lines().last().unwrap().contains("--resume"));
    let prompts = read(&dir, "prompts.log");
    assert_eq!(prompts.matches("an earlier session of yours").count(), 1, "{prompts}");
    assert!(matches!(&s.threads[0].items[notice], Item::Notice { action: None, .. }), "the buttons go once used");
}

#[test]
fn after_a_relaunch_choosing_a_folder_sends_the_message_the_notice_asked_about() {
    let dir = scratch("folder-gone-relaunch");
    let bin = script(&dir, "claude", FAKE_CLAUDE);
    let mut s = with_harness("claude", bin, &dir);
    let gone = scratch("folder-gone-relaunch-cwd");
    send(&mut s, "look at this");
    let tid = s.active_thread.unwrap();
    wait_until(&mut s, "the first turn", |s| !s.agents.is_running(tid));
    s.agents.close(tid);
    s.threads[0].cwd = Some(gone.to_string_lossy().into_owned());
    std::fs::remove_dir_all(&*gone).unwrap();
    send(&mut s, "look at this again");
    let notice = s.threads[0]
        .items
        .iter()
        .rposition(|i| matches!(i, Item::Notice { action: Some(NoticeAction::FolderMissing), .. }))
        .unwrap();
    // Held messages aren't saved, so a relaunch leaves the notice without them.
    s.threads[0].held.clear();
    let sent = read(&dir, "prompts.log").lines().count();
    s.use_project_folder(tid, notice);
    wait_until(&mut s, "the turn", |s| {
        !s.agents.is_running(tid) && read(&dir, "prompts.log").lines().count() == sent + 1
    });
    assert!(
        read(&dir, "prompts.log").lines().last().is_some_and(|l| l.contains("look at this again")),
        "{}",
        read(&dir, "prompts.log")
    );
}

#[test]
fn a_message_held_for_a_missing_folder_can_be_cancelled() {
    let dir = scratch("folder-gone-cancel");
    let bin = script(&dir, "claude", FAKE_CLAUDE);
    let mut s = with_harness("claude", bin, &dir);
    let gone = scratch("folder-gone-cancel-cwd");
    send(&mut s, "look at this");
    let tid = s.active_thread.unwrap();
    wait_until(&mut s, "the first turn", |s| !s.agents.is_running(tid));
    s.agents.close(tid);
    s.threads[0].cwd = Some(gone.to_string_lossy().into_owned());
    s.threads[0].project = None;
    std::fs::remove_dir_all(&*gone).unwrap();
    send(&mut s, "look at this");
    let notice = s.threads[0]
        .items
        .iter()
        .rposition(|i| matches!(i, Item::Notice { action: Some(NoticeAction::FolderMissing), .. }))
        .unwrap();
    assert_eq!(s.chat_project_folder(tid), None, "no project to offer");
    s.cancel_held_message(tid, notice);
    assert!(s.threads[0].held.is_empty());
    assert!(!s.agents.has_conn(tid));
    assert!(matches!(&s.threads[0].items[notice], Item::Notice { action: None, .. }));
    // The next message asks again.
    send(&mut s, "look at this");
    assert_eq!(s.threads[0].held.len(), 1);
    assert!(matches!(s.threads[0].items.last(), Some(Item::Notice { action: Some(NoticeAction::FolderMissing), .. })));
}

#[test]
fn a_crashed_agent_leaves_a_readable_error() {
    let dir = scratch("crash");
    let bin = script(&dir, "claude", "read -r line\nread -r line\necho 'auth expired: run claude login' >&2\nexit 3\n");
    let mut s = with_harness("claude", bin, &dir);
    send(&mut s, "hello");
    let tid = s.active_thread.unwrap();
    wait_until(&mut s, "the exit", |s| !s.agents.is_running(tid));
    let last = s.threads[0].items.last().cloned();
    assert!(
        matches!(&last, Some(Item::Notice { text, error: true, .. }) if text.contains("exit 3") && text.contains("claude login")),
        "{last:?}"
    );
}

/// Claude Code and Codex name a file on Windows from its drive.
#[test]
fn a_file_on_windows_reads_relative_to_the_workspace_too() {
    let cwd = r"C:\Users\me\shop";
    let input =
        serde_json::json!({ "file_path": r"C:\Users\me\shop\src\cart.rs", "old_string": "a", "new_string": "b" });
    assert_eq!(summarize_tool("Edit", &input, cwd).0, "src/cart.rs");
    assert_eq!(claude::edit_diffs("Edit", &input, cwd)[0].path, "src/cart.rs");
    assert_eq!(relative(r"c:/users/me/shop/a.rs", cwd), "a.rs", "capitals and slashes don't matter there");
    assert_eq!(relative(r"\\nas\code\shop\a.rs", r"\\nas\code\shop"), "a.rs");
    assert_eq!(relative(r"D:\a.rs", r"D:\"), "a.rs");
    for other in [r"C:\Users\me\shopping\x.rs", cwd, r"src\cart.rs", "é"] {
        assert_eq!(relative(other, cwd), other);
    }
    assert_eq!(relative(r"/home/a\b/x.rs", r"/home/a\b"), "x.rs", "a name elsewhere can have one in it");
}

#[test]
fn tool_summaries_read_relative_to_the_workspace() {
    let input = serde_json::json!({ "file_path": "/repo/src/main.rs", "old_string": "a", "new_string": "b" });
    let (summary, _) = summarize_tool("Edit", &input, "/repo");
    assert_eq!(summary, "src/main.rs");
    let (summary, _) = summarize_tool("Bash", &serde_json::json!({ "command": "cargo test\n--quiet" }), "/repo");
    assert_eq!(summary, "cargo test");
    assert_eq!(relative("/repository/x", "/repo"), "/repository/x", "only whole path components");
    assert_eq!(codex::clean_command("/bin/zsh -lc 'ls -la'"), "ls -la");
    // A card for a tool Molly doesn't know shows everything it was called with.
    let input = serde_json::json!({ "repo": "molly", "force": true, "to": { "branch": "main" } });
    let (_, detail) = summarize_tool("mcp__github__push", &input, "/repo");
    assert_eq!(serde_json::from_str::<serde_json::Value>(&detail).unwrap(), input);
    assert_eq!(summarize_tool("mcp__github__list", &serde_json::json!({}), "/repo").1, "");
    let (summary, detail) = summarize_tool("Grep", &serde_json::json!({ "pattern": "key", "path": "/etc" }), "/repo");
    assert_eq!((summary.as_str(), detail.as_str()), ("key", "key\nin /etc"));
}

#[test]
fn codex_models_come_from_the_cli_cache_in_priority_order() {
    let cache = br#"{"models":[
        {"slug":"b","display_name":"B","visibility":"list","priority":2},
        {"slug":"hidden","display_name":"H","visibility":"hide","priority":0},
        {"slug":"a","display_name":"A","visibility":"list","priority":1}]}"#;
    let ids: Vec<String> = models::parse_codex_cache(cache).into_iter().map(|m| m.id).collect();
    assert_eq!(ids, ["a", "b"]);
}

/// Drives the real agent installed on this Mac with one tiny turn. Costs a few tokens, so it
/// only runs when asked: `cargo test real_ -- --ignored --nocapture`.
fn real_turn(provider: &str, model: Option<&str>) {
    let dir = scratch(&format!("real-{provider}"));
    let mut s = Molly::default();
    s.providers = crate::state::detect_providers();
    s.providers.retain(|p| p.id == provider && p.path.is_some());
    assert!(!s.providers.is_empty(), "{provider} isn't installed");
    s.projects.push(crate::state::Project { id: 1, name: "real".into(), path: dir.to_string_lossy().into_owned() });
    s.active_project = Some(1);
    s.selected_model = model.map(str::to_owned);
    s.effort = "low".to_owned();
    send(&mut s, "Reply with exactly the word: pong");
    let tid = s.active_thread.unwrap();
    let deadline = Instant::now() + Duration::from_secs(120);
    while s.agents.is_running(tid) {
        s.drain_agent_events();
        assert!(Instant::now() < deadline, "no reply in time: {:?}", s.threads[0].items);
        std::thread::sleep(Duration::from_millis(50));
    }
    let t = &s.threads[0];
    eprintln!("{provider}: {:?} session={:?} usage={:?} commands={}", t.items, t.session_id, t.usage, t.commands.len());
    assert!(t.session_id.is_some());
    assert!(
        t.items.iter().any(|i| matches!(i, Item::Assistant { text } if text.to_lowercase().contains("pong"))),
        "{:?}",
        t.items
    );
}

#[test]
#[ignore]
fn real_claude_turn() {
    real_turn("claude", Some("claude-haiku-5-5"));
}

#[test]
#[ignore]
fn real_codex_turn() {
    real_turn("codex", None);
}

/// A file in another folder takes two answers with the real OpenCode, the folder and the change,
/// and never a third for the write that was just allowed.
#[test]
#[ignore]
fn real_opencode_writes_elsewhere_after_two_answers() {
    let dir = scratch("real-opencode-elsewhere");
    let (here, there) = (dir.join("here"), dir.join("there"));
    std::fs::create_dir(&here).unwrap();
    std::fs::create_dir(&there).unwrap();
    std::fs::write(there.join("plan.md"), "- Dig\n- Plant\n- Water\n").unwrap();
    let mut s = Molly::default();
    s.providers = crate::state::detect_providers();
    s.providers.retain(|p| p.id == "opencode" && p.path.is_some());
    assert!(!s.providers.is_empty(), "OpenCode isn't installed");
    s.projects.push(crate::state::Project { id: 1, name: "real".into(), path: here.to_string_lossy().into_owned() });
    s.active_project = Some(1);
    s.permission = crate::state::Permission::Supervised;
    let (new, plan) = (there.join("seeds.md"), there.join("plan.md"));
    for (ask, file, holds) in [
        (
            format!(
                "Create the file {} containing two lines: basil, mint. Use only your file write tool. Do nothing else.",
                new.display()
            ),
            &new,
            "mint",
        ),
        (
            format!("Read {} and then change Plant to Sow in it with your edit tool. Do nothing else.", plan.display()),
            &plan,
            "Sow",
        ),
    ] {
        send(&mut s, &ask);
        let tid = s.active_thread.unwrap();
        let deadline = Instant::now() + Duration::from_secs(150);
        let mut changes = Vec::new();
        while s.agents.is_running(tid) {
            s.drain_agent_events();
            let asked = s.threads.iter().find(|t| t.id == tid).unwrap().items.iter().find_map(|i| match i {
                Item::Approval { request_id, tool, summary, options, state: ApprovalState::Pending, .. } => Some((
                    request_id.clone(),
                    options.iter().find(|o| o.kind.allows()).unwrap().id.clone(),
                    tool.clone(),
                    summary.clone(),
                )),
                _ => None,
            });
            if let Some((request, allow, tool, summary)) = asked {
                eprintln!("{tool}: {summary}");
                if tool != "Folder" {
                    changes.push(tool);
                }
                s.answer_approval(tid, &request, &allow);
            }
            assert!(Instant::now() < deadline, "the turn didn't end: {:?}", s.threads[0].items);
            std::thread::sleep(Duration::from_millis(50));
        }
        assert!(std::fs::read_to_string(file).unwrap().contains(holds), "{:?}", s.threads[0].items);
        assert_eq!(changes.len(), 1, "one question for one change: {changes:?}");
    }
}

/// The real OpenCode, Supervised: it asks before it writes a file, and a refusal leaves the
/// folder untouched. `cargo test real_opencode -- --ignored --nocapture`
#[test]
#[ignore]
fn real_opencode_asks_before_editing_when_supervised() {
    let dir = scratch("real-opencode-ask");
    let mut s = Molly::default();
    s.providers = crate::state::detect_providers();
    s.providers.retain(|p| p.id == "opencode" && p.path.is_some());
    assert!(!s.providers.is_empty(), "OpenCode isn't installed");
    s.projects.push(crate::state::Project { id: 1, name: "real".into(), path: dir.to_string_lossy().into_owned() });
    s.active_project = Some(1);
    s.permission = crate::state::Permission::Supervised;
    send(
        &mut s,
        "Create a file named hello.txt in the current folder containing the word hi. Use your file write tool. Do nothing else.",
    );
    let tid = s.active_thread.unwrap();
    let deadline = Instant::now() + Duration::from_secs(150);
    let request = loop {
        s.drain_agent_events();
        let t = s.threads.iter().find(|t| t.id == tid).unwrap();
        if let Some((rid, reject)) = t.items.iter().find_map(|i| match i {
            Item::Approval { request_id, options, state: ApprovalState::Pending, .. } => {
                Some((request_id.clone(), options.iter().find(|o| !o.kind.allows()).map(|o| o.id.clone())))
            }
            _ => None,
        }) {
            break (rid, reject);
        }
        assert!(s.agents.is_running(tid), "the turn ended without asking: {:?}", t.items);
        assert!(Instant::now() < deadline, "no approval in time: {:?}", t.items);
        std::thread::sleep(Duration::from_millis(50));
    };
    assert!(!dir.join("hello.txt").exists(), "nothing is written before the answer");
    s.answer_approval(tid, &request.0, &request.1.expect("a way to refuse"));
    while s.agents.is_running(tid) {
        s.drain_agent_events();
        assert!(Instant::now() < deadline, "the turn didn't end after the refusal");
        std::thread::sleep(Duration::from_millis(50));
    }
    assert!(!dir.join("hello.txt").exists(), "refused, so never written");
    // The same chat moved to Full access: OpenCode restarts with its own rules, resumes the
    // conversation, and writes without asking.
    s.permission = crate::state::Permission::FullAccess;
    send(
        &mut s,
        "Now create hello2.txt in the current folder containing the word hi. Use your file write tool. Do nothing else.",
    );
    let deadline = Instant::now() + Duration::from_secs(150);
    while s.agents.is_running(tid) || !dir.join("hello2.txt").exists() {
        s.drain_agent_events();
        let t = s.threads.iter().find(|t| t.id == tid).unwrap();
        let asking =
            t.items.iter().filter(|i| matches!(i, Item::Approval { state: ApprovalState::Pending, .. })).count();
        assert_eq!(asking, 0, "Full access never asks: {:?}", t.items);
        assert!(Instant::now() < deadline, "no write in time: {:?}", t.items);
        std::thread::sleep(Duration::from_millis(50));
    }
}

/// Starts a chat's agent without sending anything, as Molly does once the first message goes:
/// for a real agent whose model must be picked from the session before any prompt runs.
fn start_idle(s: &mut Molly) -> usize {
    let tid = s.create_thread("real");
    let t = s.threads.iter().find(|t| t.id == tid).unwrap();
    let provider = spec(&t.provider).expect("an agent for the chat");
    let bin = s.provider_bin(provider.id).unwrap();
    let cfg = s.spawn_config(t);
    s.ensure_conn(tid, provider, &bin, &cfg).unwrap();
    tid
}

fn real_wait(s: &mut Molly, provider: &str, what: &str, secs: u64, done: impl Fn(&Molly) -> bool) {
    let deadline = Instant::now() + Duration::from_secs(secs);
    loop {
        s.drain_agent_events();
        if done(s) {
            return;
        }
        assert!(Instant::now() < deadline, "{provider}: timed out waiting for {what}: {:#?}", s.threads[0].items);
        std::thread::sleep(Duration::from_millis(50));
    }
}

/// Sends `text` on the chat and runs the turn to its end, allowing each permission request
/// once. Returns the approvals answered.
fn real_turn_on(s: &mut Molly, provider: &str, tid: usize, text: &str) -> usize {
    send(s, text);
    let deadline = Instant::now() + Duration::from_secs(240);
    let mut approvals = 0;
    while s.agents.is_running(tid) {
        s.drain_agent_events();
        let pending = s.threads[0].items.iter().rev().find_map(|i| match i {
            Item::Approval { request_id, state: ApprovalState::Pending, options, tool, summary, .. } => {
                let allow = options
                    .iter()
                    .find(|o| o.kind == crate::thread::OptionKind::AllowOnce)
                    .or_else(|| options.iter().find(|o| o.kind.allows()))?;
                eprintln!(
                    "{provider}: allowing {tool} {summary:?} with {:?} of {:?}",
                    allow.id,
                    options.iter().map(|o| &o.id).collect::<Vec<_>>()
                );
                Some((request_id.clone(), allow.id.clone()))
            }
            _ => None,
        });
        if let Some((rid, option)) = pending {
            s.answer_approval(tid, &rid, &option);
            approvals += 1;
        }
        assert!(Instant::now() < deadline, "{provider}: no end to {text:?} in time: {:#?}", s.threads[0].items);
        std::thread::sleep(Duration::from_millis(50));
    }
    s.drain_agent_events();
    approvals
}

/// The assistant's text since the last message the user sent.
fn last_reply(s: &Molly) -> String {
    let items = &s.threads[0].items;
    let from = items.iter().rposition(|i| matches!(i, Item::User { .. })).map_or(0, |i| i + 1);
    items[from..]
        .iter()
        .filter_map(|i| match i {
            Item::Assistant { text } => Some(text.as_str()),
            _ => None,
        })
        .collect::<Vec<_>>()
        .join("\n")
}

fn errors(s: &Molly) -> Vec<String> {
    s.threads[0]
        .items
        .iter()
        .filter_map(|i| match i {
            Item::Notice { text, error: true, .. } => Some(text.clone()),
            _ => None,
        })
        .collect()
}

/// The resumed turn of [`real_acp_agents_run_turns_or_offer_sign_in`]: in a new process, the
/// agent recalls `word` and writes it to `note.txt`. Returns the approvals answered.
fn real_resume_step(s: &mut Molly, provider: &str, tid: usize, word: &str, dir: &Path) -> usize {
    let assistants = s.threads[0].items.iter().filter(|i| matches!(i, Item::Assistant { .. })).count();
    let approvals = real_turn_on(
        s,
        provider,
        tid,
        "Create a file named note.txt in the current folder containing only the secret word from the file you read earlier, then reply with just that word.",
    );
    let reply = last_reply(s);
    let t = &s.threads[0];
    eprintln!("{provider}: resumed -> {reply:?}, approvals={approvals}, session={:?}", t.session_id);
    assert!(reply.contains(word), "{provider} remembers the earlier turns: {:#?}", t.items);
    assert!(read(dir, "note.txt").contains(word), "{provider} wrote note.txt: {:#?}", t.items);
    assert!(!reply.contains("molly-ack"), "{provider}: the replayed conversation isn't shown again: {reply:?}");
    assert_eq!(
        t.items.iter().filter(|i| matches!(i, Item::Assistant { .. })).count(),
        assistants + 1,
        "{:#?}",
        t.items
    );
    assert!(
        !t.items
            .iter()
            .any(|i| matches!(i, Item::Notice { text, .. } if text.contains("carries on from the messages here"))),
        "{:#?}",
        t.items
    );
    assert!(errors(s).is_empty(), "{provider}: {:?}", errors(s));
    approvals
}

/// Real turns through the ACP agents named by `MOLLY_REAL_ACP` (`provider=/path/to/bin,…`).
/// Each agent either offers its own sign-in (with no error), or: answers a tiny prompt, reads a
/// file, and resumes its session in a second process with the earlier conversation intact and
/// not shown twice, writing a file there; at least one of those tool calls is approved in
/// Molly. On a free model (an id ending `-free`, picked from the session's Model control
/// before anything is sent) it also stops a turn mid-reply; other agents run three short
/// turns. Costs tokens, so it only runs when asked: `cargo test real_acp -- --ignored
/// --nocapture`.
#[test]
#[ignore]
fn real_acp_agents_run_turns_or_offer_sign_in() {
    let list = std::env::var("MOLLY_REAL_ACP").unwrap_or_default();
    for entry in list.split(',').filter(|e| !e.is_empty()) {
        let (provider, bin) = entry.split_once('=').unwrap();
        let dir = scratch(&format!("real-acp-{provider}"));
        let mut s = with_harness(provider, PathBuf::from(bin), &dir);
        let tid = start_idle(&mut s);
        real_wait(&mut s, provider, "a session or sign-in", 90, |s| {
            let t = &s.threads[0];
            t.items.iter().any(|i| matches!(i, Item::SignIn { .. })) || !t.controls.is_empty() || t.session_id.is_some()
        });
        let t = &s.threads[0];
        eprintln!(
            "{provider}: session={:?} controls={:?} commands={}",
            t.session_id,
            t.controls.iter().map(|c| (&c.id, c.kind, &c.current, c.choices.len())).collect::<Vec<_>>(),
            t.commands.len()
        );

        if t.items.iter().any(|i| matches!(i, Item::SignIn { .. })) {
            // Signed out: a message gets the agent's own sign-in, never an error.
            assert!(t.session_id.is_none());
            send(&mut s, "Reply with exactly: molly-ack");
            real_wait(&mut s, provider, "the sign-in after a message", 90, |s| !s.agents.is_running(tid));
            let t = &s.threads[0];
            let cards: Vec<_> = t
                .items
                .iter()
                .filter_map(|i| match i {
                    Item::SignIn { methods, done, .. } => {
                        Some((methods.iter().map(|m| m.name.clone()).collect::<Vec<_>>(), *done))
                    }
                    _ => None,
                })
                .collect();
            eprintln!("{provider}: signed out, offers {cards:?}");
            // The card sits under the message that needs it.
            assert!(
                matches!(t.items.last(), Some(Item::SignIn { done: false, methods, .. }) if !methods.is_empty()),
                "{:#?}",
                t.items
            );
            assert!(errors(&s).is_empty(), "{provider}: {:?}", errors(&s));
            assert_eq!(s.threads[0].status, ThreadStatus::Idle);
            s.agents.close(tid);
            continue;
        }

        // Pick a free model where the agent has one; else a small one; else the agent's own.
        let model = t.control(ControlKind::Model).map(|c| (c.id.clone(), c.current.clone(), c.choices.clone()));
        let mut free = false;
        if let Some((id, current, choices)) = model {
            let pick = choices
                .iter()
                .find(|c| c.value.ends_with("-free"))
                .or_else(|| {
                    choices.iter().find(|c| {
                        ["mini", "haiku", "flash", "nano", "lite"].iter().any(|w| c.value.to_lowercase().contains(w))
                    })
                })
                .map(|c| c.value.clone());
            if let Some(pick) = pick.filter(|p| *p != current) {
                s.set_agent_control(tid, &id, &pick);
                // Let the agent take it before the first prompt.
                let settle = Instant::now() + Duration::from_secs(3);
                while Instant::now() < settle {
                    s.drain_agent_events();
                    std::thread::sleep(Duration::from_millis(50));
                }
            }
            let now = s.threads[0].control(ControlKind::Model).map(|c| c.current.clone()).unwrap_or_default();
            eprintln!("{provider}: model {now}");
            free = now.ends_with("-free");
        }
        if provider == "opencode" {
            assert!(free, "OpenCode runs only on a free model here");
        }

        // 1. A tiny prompt.
        real_turn_on(&mut s, provider, tid, "Reply with exactly: molly-ack");
        let reply = last_reply(&s);
        eprintln!("{provider}: prompt -> {reply:?}");
        assert!(reply.to_lowercase().contains("molly-ack"), "{provider}: {:#?}", s.threads[0].items);
        assert!(errors(&s).is_empty(), "{provider}: {:?}", errors(&s));
        let session = s.threads[0].session_id.clone().expect("a session id");

        // 2. A tool call: read a file outside the chat's folder (OpenCode asks first; Copilot
        // reads the temp folder freely).
        let outside = scratch(&format!("real-acp-{provider}-outside"));
        let word = format!("marmalade{}", std::process::id() % 1000);
        let file = outside.join("secret.txt");
        std::fs::write(&file, format!("The secret word is {word}.\n")).unwrap();
        let tools_before = s.threads[0].items.iter().filter(|i| matches!(i, Item::Tool { .. })).count();
        let approvals = real_turn_on(
            &mut s,
            provider,
            tid,
            &format!(
                "Read the file {} with your file-reading tool and reply with just the secret word it names.",
                file.display()
            ),
        );
        let reply = last_reply(&s);
        let tools: Vec<_> = s.threads[0]
            .items
            .iter()
            .filter_map(|i| match i {
                Item::Tool { name, summary, state, .. } => Some((name.clone(), summary.clone(), *state)),
                _ => None,
            })
            .collect();
        eprintln!("{provider}: tool call -> {reply:?}, approvals={approvals}, tools={tools:?}");
        assert!(reply.contains(&word), "{provider}: {:#?}", s.threads[0].items);
        assert!(tools.len() > tools_before && tools.iter().any(|t| t.2 == ToolState::Done), "{provider}: {tools:?}");
        assert!(errors(&s).is_empty(), "{provider}: {:?}", errors(&s));

        // 3. Stop mid-reply (free models only): the agent itself ends the turn as cancelled.
        if free {
            send(&mut s, "Write the numbers from one to two thousand in words, one per line, with nothing else.");
            real_wait(&mut s, provider, "the reply to start", 120, |s| {
                let t = &s.threads[0];
                t.streaming.len() + t.thinking.len() > 40 || !s.agents.is_running(tid)
            });
            assert!(
                s.agents.is_running(tid),
                "{provider} finished before Stop: {:#?}",
                &s.threads[0].items[s.threads[0].items.len().saturating_sub(4)..]
            );
            s.stop_active_turn();
            // No watchdog here: only the agent answering its cancel ends the turn.
            real_wait(&mut s, provider, "the stop", 60, |s| !s.agents.is_running(tid));
            let last = s.threads[0].items.last().cloned();
            eprintln!(
                "{provider}: stopped after {} chars, last item {last:?}",
                last_reply(&s).len() + s.threads[0].thinking.len()
            );
            assert!(
                matches!(&last, Some(Item::Notice { text, error: false, .. }) if text == "Stopped"),
                "{provider}: {:#?}",
                s.threads[0].items
            );
            assert!(
                s.agents.sessions.get(&tid).is_some_and(|x| x.conn.is_some()),
                "the agent stopped by itself, still running"
            );
            assert!(errors(&s).is_empty(), "{provider}: {:?}", errors(&s));
        }

        // 4. A second process picks the conversation up (session/resume or session/load) and
        // writes a file in the chat's folder with what it remembers.
        s.agents.close(tid);
        let approvals = approvals + real_resume_step(&mut s, provider, tid, &word, &dir);
        assert_eq!(s.threads[0].session_id.as_deref(), Some(session.as_str()));
        assert!(approvals >= 1, "{provider} never asked before a tool call");
        assert!(s.threads[0].items.iter().any(|i| matches!(i, Item::Approval { state: ApprovalState::Allowed, .. })));
        s.agents.close(tid);
    }
}

#[test]
fn claude_sub_agent_calls_show_as_steps_inside_their_task() {
    let dir = scratch("claude-sub");
    let bin = script(&dir, "claude", FAKE_CLAUDE);
    let mut s = with_harness("claude", bin, &dir);
    send(&mut s, "delegate this");
    let tid = s.active_thread.expect("thread");
    wait_until(&mut s, "the turn to finish", |s| !s.agents.is_running(tid));
    let t = &s.threads[0];
    let Some(Item::Tool { name, summary, state, output, steps, .. }) = t.tool("task1") else {
        panic!("task row: {:?}", t.items);
    };
    assert_eq!((name.as_str(), summary.as_str(), *state), ("Task", "Find callers", ToolState::Done));
    assert_eq!(output, "Two callers");
    let got: Vec<(&str, &str, ToolState)> =
        steps.iter().map(|s| (s.name.as_str(), s.summary.as_str(), s.state)).collect();
    assert_eq!(got, [("Grep", "fetch_json", ToolState::Done), ("Read", "a.txt", ToolState::Failed)]);
    assert!(t.tool("sub1").is_none(), "sub-agent calls are not top-level rows");
    assert!(
        !t.items.iter().any(|i| matches!(i, Item::Assistant { text } if text == "Looking around")),
        "a sub-agent's own text stays inside it"
    );
}

/// The pending form's request id and its fields' keys.
fn pending_form(s: &Molly) -> (String, Vec<String>) {
    s.threads[0]
        .items
        .iter()
        .rev()
        .find_map(|i| match i {
            Item::Form { request_id, fields, state: crate::thread::FormState::Pending, .. } => {
                Some((request_id.clone(), fields.iter().map(|f| f.key.clone()).collect()))
            }
            _ => None,
        })
        .expect("a pending form")
}

#[test]
fn forms_from_every_protocol_are_filled_in_and_answered() {
    use crate::thread::{FieldValue, FormState};

    // Claude Code passes on an MCP server's form through its control channel.
    let dir = scratch("form-claude");
    let mut s = with_harness("claude", script(&dir, "claude", FAKE_CLAUDE), &dir);
    send(&mut s, "form me");
    let tid = s.active_thread.unwrap();
    wait_until(&mut s, "the form", |s| s.threads[0].has_pending_approval());
    assert_eq!(s.threads[0].status, ThreadStatus::Waiting);
    let (rid, keys) = pending_form(&s);
    assert_eq!(keys, ["repo", "private"]);
    s.submit_form(tid, &rid);
    assert!(s.threads[0].has_pending_approval(), "a required field left empty keeps the form open");
    assert_eq!(s.form_drafts[&forms::draft_key(tid, &rid)].errors["repo"], "Fill in this field.");
    *s.form_text(tid, &rid, "repo").unwrap() = rune::TextEdit::new("anomalyco/molly".to_owned());
    s.set_form_value(tid, &rid, "private", FieldValue::Bool(true));
    s.submit_form(tid, &rid);
    wait_until(&mut s, "the turn", |s| !s.agents.is_running(tid));
    let answers = read(&dir, "answers.log");
    assert!(answers.contains(r#""request_id":"req-f""#), "{answers}");
    assert!(
        answers.contains(r#""response":{"action":"accept","content":{"repo":"anomalyco/molly","private":true}}"#),
        "{answers}"
    );
    assert!(s.threads[0].items.iter().any(|i| matches!(i, Item::Form { state: FormState::Sent, answers, .. }
        if answers.contains(&("Repository".to_owned(), "anomalyco/molly".to_owned())))));

    // Codex asks for a page visit; declining answers it so the turn goes on.
    let dir = scratch("form-codex");
    let mut s = with_harness("codex", script(&dir, "codex", FAKE_CODEX), &dir);
    send(&mut s, "authorize linear");
    let tid = s.active_thread.unwrap();
    wait_until(&mut s, "the page form", |s| s.threads[0].has_pending_approval());
    assert!(s.threads[0].items.iter().any(|i| matches!(i, Item::Form { url: Some(u), source, .. }
        if u == "https://example.com/auth" && source == "linear")));
    let (rid, _) = pending_form(&s);
    s.decline_form(tid, &rid);
    wait_until(&mut s, "the turn", |s| !s.agents.is_running(tid));
    let forms = read(&dir, "forms.log");
    assert!(forms.contains(r#""id":101"#) && forms.contains(r#""action":"decline""#), "{forms}");

    // An ACP agent asks with `elicitation/create`, which Molly advertises.
    let dir = scratch("form-acp");
    let mut s = with_harness("antigravity", script(&dir, "agy", FAKE_ACP), &dir);
    send(&mut s, "pick one");
    let tid = s.active_thread.unwrap();
    wait_until(&mut s, "the ACP form", |s| s.threads[0].has_pending_approval());
    assert!(read(&dir, "in.log").contains(r#""elicitation":{"form":{},"url":{}}"#));
    let (rid, _) = pending_form(&s);
    s.set_form_value(tid, &rid, "target", FieldValue::Text("prod".into()));
    s.toggle_form_option(tid, &rid, "tags", "b");
    s.submit_form(tid, &rid);
    wait_until(&mut s, "the turn", |s| !s.agents.is_running(tid));
    let form = read(&dir, "form.log");
    assert!(form.contains(r#""id":60"#), "{form}");
    assert!(form.contains(r#""result":{"action":"accept","content":{"target":"prod","tags":["b"]}}"#), "{form}");
}

fn t_items_have(s: &Molly, notice: &str) -> bool {
    s.threads[0].items.iter().any(|i| matches!(i, Item::Notice { text, .. } if text == notice))
}

#[test]
fn attachments_reach_each_agent_in_its_own_format() {
    use base64::Engine;
    let dir = scratch("attach");
    let png = dir.join("shot.png");
    image::RgbImage::new(2, 2).save(&png).unwrap();
    let bytes = std::fs::read(&png).unwrap();
    let notes = dir.join("notes.txt");
    std::fs::write(&notes, "hello").unwrap();
    let b64 = base64::engine::general_purpose::STANDARD.encode(bytes);
    let (png_path, notes_path) = (png.display().to_string(), notes.display().to_string());
    let agent_dir = |name: &str| {
        let d = dir.join(name);
        std::fs::create_dir_all(&d).unwrap();
        d
    };

    // Claude: pictures go inline, other files by path.
    let claude = agent_dir("claude");
    let mut s = with_harness("claude", script(&claude, "claude", FAKE_CLAUDE), &dir);
    let folder = dir.join("site");
    std::fs::create_dir_all(&folder).unwrap();
    s.attach_files(&[png.clone(), notes.clone(), folder.clone(), png.clone(), folder.clone()]);
    assert_eq!(s.composer_files.len(), 3, "repeats aren't attached");
    assert!(s.toast.is_none());
    s.attach_files(&[dir.join("gone.txt")]);
    assert_eq!(s.composer_files.len(), 3);
    assert!(s.toast.take().is_some(), "what can't be found is said");
    let folder_path = &s.composer_files[2].path;
    assert!(s.composer_files[2].is_folder() && s.composer_files[2].is_there() && s.composer_files[2].name == "site");
    let folder_path = serde_json::to_string(folder_path).unwrap().trim_matches('"').to_owned();
    send(&mut s, "look at this");
    assert!(s.composer_files.is_empty());
    assert!(matches!(&s.threads[0].items[0], Item::User { attachments, .. } if attachments.len() == 3));
    wait_until(&mut s, "Claude's prompt", |_| !read(&claude, "prompts.log").is_empty());
    let line = read(&claude, "prompts.log");
    assert!(
        line.contains(&format!(
            r#""content":[{{"type":"image","source":{{"type":"base64","media_type":"image/png","data":"{b64}"}}}},{{"type":"text","text":"look at this\n\nAttached file:\n- {notes_path}\n\nAttached folder:\n- {folder_path}"}}]"#
        )),
        "{line}"
    );
    drop(s);

    // Codex: the picture as a local image it opens itself.
    let codex = agent_dir("codex");
    let mut s = with_harness("codex", script(&codex, "codex", FAKE_CODEX), &dir);
    s.attach_files(&[png.clone(), notes.clone()]);
    send(&mut s, "look at this");
    wait_until(&mut s, "Codex's turn", |_| read(&codex, "turns.log").contains("look at this"));
    let turn = read(&codex, "turns.log");
    assert!(
        turn.contains(&format!(
            r#""input":[{{"type":"text","text":"look at this\n\nAttached file:\n- {notes_path}"}},{{"type":"localImage","path":"{png_path}"}}]"#
        )),
        "{turn}"
    );
    drop(s);

    // ACP: links to both files when the agent doesn't take pictures.
    let acp = agent_dir("acp");
    let mut s = with_harness("antigravity", script(&acp, "agy", FAKE_ACP), &dir);
    s.attach_files(&[png.clone(), notes.clone()]);
    send(&mut s, "look at this");
    wait_until(&mut s, "the ACP prompt", |_| read(&acp, "in.log").contains("look at this"));
    let sent = read(&acp, "in.log");
    assert!(
        sent.contains(&format!(
            r#""prompt":[{{"type":"text","text":"look at this"}},{{"type":"resource_link","uri":"file://{png_path}","name":"shot.png","mimeType":"image/png"}},{{"type":"resource_link","uri":"file://{notes_path}","name":"notes.txt"}}]"#
        )),
        "{sent}"
    );
    // A folder isn't something to read whole, so it's named in the words.
    let prompt = Prompt::new(
        "tidy this",
        vec![Attachment::from_path(&notes).unwrap(), Attachment::from_folder(&folder).unwrap()],
    );
    let blocks = super::acp::prompt_blocks(&prompt, true);
    assert_eq!(
        blocks[0]["text"],
        format!("tidy this\n\nAttached folder:\n- {}{}", folder.display(), std::path::MAIN_SEPARATOR)
    );
    assert_eq!(blocks.as_array().unwrap().iter().filter(|b| b["type"] == "resource_link").count(), 1);
    // …and the picture inline when it does.
    let prompt = Prompt::new(String::new(), vec![Attachment::from_path(&png).unwrap()]);
    let blocks = super::acp::prompt_blocks(&prompt, true).to_string();
    assert_eq!(
        blocks,
        format!(r#"[{{"type":"image","mimeType":"image/png","data":"{b64}","uri":"file://{png_path}"}}]"#)
    );
}

#[test]
fn claude_launches_with_fast_mode_thinking_and_context_limit_only_when_asked() {
    let args = |turn: TurnConfig| -> String {
        let cfg = SpawnConfig {
            turn,
            cwd: "/tmp".into(),
            resume: None,
            copy: false,
            mcp: Vec::new(),
            codex: Default::default(),
            saved_controls: Vec::new(),
        };
        let cmd = claude::command(Path::new("claude"), &cfg);
        cmd.get_args().map(|a| a.to_string_lossy().into_owned()).collect::<Vec<_>>().join(" ")
    };
    let plain = args(TurnConfig::default());
    assert!(
        !plain.contains("--settings") && !plain.contains("--thinking") && !plain.contains("--autocompact"),
        "{plain}"
    );
    let tuned = args(TurnConfig {
        fast_tier: Some("fast".into()),
        thinking: false,
        auto_compact: Some(200_000),
        ..Default::default()
    });
    assert!(tuned.contains(r#"--settings {"fastMode":true,"fastModePerSessionOptIn":true}"#), "{tuned}");
    assert!(tuned.contains("--thinking disabled"), "{tuned}");
    assert!(tuned.contains("--autocompact 200000"), "{tuned}");
    let ultra = args(TurnConfig { ultracode: Some(true), effort: "medium".into(), ..Default::default() });
    assert!(
        ultra.contains(r#"--settings {"ultracode":true}"#) && ultra.contains("--effort medium"),
        "Ultracode rides alongside any effort: {ultra}"
    );
    let off = args(TurnConfig { ultracode: Some(false), ..Default::default() });
    assert!(off.contains(r#"--settings {"ultracode":false}"#), "off overrides the person's own Claude settings: {off}");
    let both = args(TurnConfig { ultracode: Some(true), fast_tier: Some("fast".into()), ..Default::default() });
    assert!(both.contains(r#"--settings {"fastMode":true,"fastModePerSessionOptIn":true,"ultracode":true}"#), "{both}");
}

#[test]
fn claude_carries_on_a_chat_brought_in_from_elsewhere_in_a_copy() {
    for copy in [false, true] {
        let cfg = SpawnConfig {
            turn: TurnConfig::default(),
            cwd: "/tmp".into(),
            resume: Some("theirs".into()),
            copy,
            mcp: Vec::new(),
            codex: Default::default(),
            saved_controls: Vec::new(),
        };
        let args: Vec<String> =
            claude::command(Path::new("claude"), &cfg).get_args().map(|a| a.to_string_lossy().into_owned()).collect();
        assert!(args.windows(2).any(|w| w == ["--resume", "theirs"]), "{args:?}");
        assert_eq!(args.iter().any(|a| a == "--fork-session"), copy, "{args:?}");
    }
}

#[test]
fn codex_carries_on_a_chat_brought_in_from_elsewhere_in_a_copy() {
    for gone in [false, true] {
        let dir = scratch(if gone { "codex-copy-gone" } else { "codex-copy" });
        let bin = script(&dir, "codex", FAKE_CODEX);
        if gone {
            std::fs::write(dir.join("original-gone"), "").unwrap();
        }
        let mut s = with_harness("codex", bin, &dir);
        send(&mut s, "look at this");
        let tid = s.active_thread.unwrap();
        wait_until(&mut s, "the first turn", |s| !s.agents.is_running(tid));
        // As it is when it has just come in.
        s.agents.close(tid);
        std::fs::remove_file(dir.join("threads.log")).unwrap();
        let from = crate::bring_in::Origin { agent: "codex".into(), id: "theirs".into() };
        let t = s.threads.iter_mut().find(|t| t.id == tid).unwrap();
        t.session_id = Some("theirs".into());
        t.brought_from = Some(from.clone());
        send(&mut s, "look at this again");
        wait_until(&mut s, "the next turn", |s| !s.agents.is_running(tid));
        let opened = std::fs::read_to_string(dir.join("threads.log")).unwrap();
        assert!(opened.contains(r#""method":"thread/fork""#) && opened.contains(r#""threadId":"theirs""#), "{opened}");
        assert!(!opened.contains("thread/resume"), "the original is never opened to be written: {opened}");
        // Without its original it starts afresh, told what was said before.
        assert_eq!(opened.contains("thread/start"), gone, "{opened}");
        let turns = std::fs::read_to_string(dir.join("turns.log")).unwrap();
        assert_eq!(turns.lines().last().unwrap().matches("look at this").count() > 1, gone, "{turns}");
        let t = s.threads.iter().find(|t| t.id == tid).unwrap();
        assert_eq!(
            (t.session_id.as_deref(), t.is_theirs(), t.brought_from.as_ref()),
            (Some("th-1"), false, Some(&from))
        );
        assert_eq!(
            t.items
                .iter()
                .any(|i| matches!(i, Item::Notice { text, .. } if text.contains("carries on from the messages here"))),
            gone,
            "{:?}",
            t.items
        );
        s.agents.close(tid);
    }
}

#[test]
fn codex_runs_fast_with_its_settings_and_compacts_on_request() {
    let dir = scratch("codex-options");
    let bin = script(&dir, "codex", FAKE_CODEX);
    let mut s = with_harness("codex", bin, &dir);
    s.settings.codex_web_search = "live".into();
    s.set_agent_models(
        "codex",
        vec![models::ModelOption {
            id: "gpt-fake".into(),
            name: "GPT Fake".into(),
            provider: "codex",
            provider_default: true,
            context_max: Some(872_000),
            ..Default::default()
        }],
    );
    s.settings.context_limits.insert("codex:gpt-fake".into(), 400_000);
    s.settings.codex_summary = "concise".into();
    send(&mut s, "look at this");
    let tid = s.active_thread.unwrap();
    wait_until(&mut s, "the first turn", |s| !s.agents.is_running(tid));
    let threads = read(&dir, "threads.log");
    assert!(
        threads.contains(r#""web_search":"live""#) && threads.contains(r#""model_auto_compact_token_limit":360000"#),
        "{threads}"
    );
    assert!(threads.contains(r#""model_context_window":400000"#), "a larger limit needs a larger window: {threads}");
    let turns = read(&dir, "turns.log");
    assert!(turns.contains(r#""serviceTier":"default""#) && turns.contains(r#""summary":"concise""#), "{turns}");
    assert!(s.threads[0].commands.iter().any(|c| c.name == "compact"), "Codex offers /compact");

    // The model lists a Fast tier: fast mode asks for it.
    s.choose_model("gpt-fake");
    assert!(s.composer_caps().is_some_and(|m| m.fast_tier.as_deref() == Some("priority")));
    s.settings.codex_tiers.insert("gpt-fake".into(), "priority".into());
    send(&mut s, "look at this");
    wait_until(&mut s, "the fast turn", |s| !s.agents.is_running(tid));
    assert!(read(&dir, "turns.log").lines().nth(1).is_some_and(|l| l.contains(r#""serviceTier":"priority""#)));

    // One Fast tier is a switch, and off asks for standard speed even where Fast is the default.
    s.models.iter_mut().find(|m| m.id == "gpt-fake").unwrap().default_tier = Some("priority".into());
    let speed = |s: &Molly| s.service_tier(s.composer_caps().unwrap());
    s.toggle_fast();
    assert_eq!(speed(&s), None);
    s.toggle_fast();
    assert_eq!(speed(&s).as_deref(), Some("priority"));
    assert!(
        read(&dir, "turns.log").lines().all(|l| l.contains(r#""approvalsReviewer":"user""#)),
        "the person answers approvals"
    );

    // `/compact` and the chat menu's Compact both compact instead of sending text.
    assert!(s.can_compact(&s.threads[0]));
    s.compact_thread(tid);
    wait_until(&mut s, "the compaction", |s| {
        !s.agents.is_running(tid) && t_items_have(s, "Codex compacted the conversation to free up context.")
    });
    assert!(read(&dir, "compact.log").contains(r#""threadId":"th-1""#));
    assert_eq!(read(&dir, "turns.log").lines().count(), 2, "no turn carried the text /compact");
}

#[test]
fn codex_goals_and_reviews_run_through_its_own_requests_not_as_text() {
    let dir = scratch("codex-goal");
    let bin = script(&dir, "codex", FAKE_CODEX);
    let mut s = with_harness("codex", bin, &dir);
    send(&mut s, "look at this");
    let tid = s.active_thread.unwrap();
    wait_until(&mut s, "the first turn", |s| !s.agents.is_running(tid));
    assert!(
        s.threads[0].commands.iter().any(|c| c.name == "goal")
            && s.threads[0].commands.iter().any(|c| c.name == "review"),
        "Codex offers /goal and /review"
    );

    // A goal: Codex starts its own turn and reports the goal's state as it goes.
    send(&mut s, "/goal ship the thing");
    wait_until(&mut s, "the goal's turn", |s| {
        !s.agents.is_running(tid) && t_items_have(s, "Goal complete: ship the thing (1.2k tokens, 1m 15s)")
    });
    let goals = read(&dir, "goals.log");
    assert!(goals.contains(r#""objective":"ship the thing""#) && goals.contains(r#""origin":"user""#), "{goals}");
    assert!(t_items_have(&s, "Goal working: ship the thing"), "the goal being set is said once");
    assert_eq!(read(&dir, "turns.log").lines().count(), 1, "no turn carried the text /goal");

    // Pausing is a request too, and it ends at once.
    send(&mut s, "/goal pause");
    wait_until(&mut s, "the pause", |s| !s.agents.is_running(tid) && t_items_have(s, "Goal paused: ship the thing"));
    assert!(read(&dir, "goals.log").contains(r#""status":"paused""#));

    // Asking with no goal set says so instead of sending text.
    send(&mut s, "/goal");
    wait_until(&mut s, "the answer", |s| {
        !s.agents.is_running(tid) && t_items_have(s, "No goal is set. Start one with /goal and what you want done.")
    });

    // A skill Codex lists is offered as its command, and `/trim …` goes as Codex's own
    // `skill` input with only the user's words as text.
    assert!(s.threads[0].commands.iter().any(|c| c.name == "trim"), "Codex's skills are its commands");
    send(&mut s, "/trim look at this");
    wait_until(&mut s, "the skill turn", |s| !s.agents.is_running(tid) && read(&dir, "turns.log").lines().count() == 2);
    let turn = read(&dir, "turns.log").lines().nth(1).unwrap().to_owned();
    assert!(
        turn.contains(r#""text":"look at this""#)
            && turn.contains(r#""type":"skill""#)
            && turn.contains(r#""path":"/h/.agents/skills/trim/SKILL.md""#),
        "{turn}"
    );

    // A review runs on the working tree and comes back as a turn.
    send(&mut s, "/review");
    wait_until(&mut s, "the review", |s| {
        !s.agents.is_running(tid)
            && s.threads[0].items.iter().any(|i| matches!(i, Item::Assistant { text } if text == "No issues"))
    });
    assert!(read(&dir, "review.log").contains(r#""type":"uncommittedChanges""#));
    assert_eq!(read(&dir, "turns.log").lines().count(), 2, "only the first message and the skill went out as turns");
}

#[test]
fn a_codex_goal_or_review_runs_with_the_permission_picked_now() {
    let dir = scratch("codex-goal-permission");
    let bin = script(&dir, "codex", FAKE_CODEX);
    let mut s = with_harness("codex", bin, &dir);
    s.permission = crate::state::Permission::FullAccess;
    send(&mut s, "look at this");
    let tid = s.active_thread.unwrap();
    wait_until(&mut s, "the first turn", |s| !s.agents.is_running(tid));
    let opens = |dir: &Path| read(dir, "threads.log").lines().map(str::to_owned).collect::<Vec<_>>();
    assert_eq!(opens(&dir).len(), 1);

    // Neither request carries settings, so the thread opens again with the stricter ones.
    s.set_asks(Some(tid), crate::state::Permission::Supervised);
    send(&mut s, "/review");
    wait_until(&mut s, "the review", |s| {
        !s.agents.is_running(tid)
            && s.threads[0].items.iter().any(|i| matches!(i, Item::Assistant { text } if text == "No issues"))
    });
    let opened = opens(&dir);
    assert_eq!(opened.len(), 2, "{opened:?}");
    let last = &opened[1];
    assert!(
        last.contains(r#""method":"thread/resume""#) && last.contains(r#""threadId":"th-1""#),
        "the same thread: {last}"
    );
    assert!(last.contains(r#""sandbox":"read-only""#) && last.contains(r#""approvalPolicy":"on-request""#), "{last}");

    // Nothing changed since, so a goal starts right away.
    send(&mut s, "/goal ship the thing");
    wait_until(&mut s, "the goal", |s| {
        !s.agents.is_running(tid) && t_items_have(s, "Goal complete: ship the thing (1.2k tokens, 1m 15s)")
    });
    assert_eq!(opens(&dir).len(), 2);
}

#[test]
fn a_skill_reaches_each_agent_by_reference_and_is_never_pasted() {
    let mut s = crate::tests::hermetic();
    s.skills.skills.push(crate::skills::Skill {
        name: "trim".into(),
        description: "Shorten".into(),
        path: "/h/.agents/skills/trim/SKILL.md".into(),
    });
    let cmd =
        |name: &str| crate::thread::SlashCommand { name: name.into(), description: String::new(), hint: String::new() };
    let chat = |s: &mut Molly, id: usize, provider: &str, commands: Vec<crate::thread::SlashCommand>| {
        let mut t = crate::thread::Thread::new(id, "Chat".into(), None);
        t.provider = provider.into();
        t.commands = commands;
        s.threads.push(t);
    };
    chat(&mut s, 1, "claude", vec![cmd("compact"), cmd("trim")]);
    chat(&mut s, 2, "pi", vec![cmd("skill:trim")]);
    chat(&mut s, 3, "codex", vec![cmd("compact"), cmd("trim")]);
    chat(&mut s, 4, "opencode", vec![cmd("init")]);

    // The agent lists it itself: `/trim` goes as typed (Codex's driver makes it a `skill` input).
    assert_eq!(s.link_skill(1, "/trim the AGENTS.md"), "/trim the AGENTS.md");
    assert_eq!(s.link_skill(3, "/trim the AGENTS.md"), "/trim the AGENTS.md");
    // Pi spells a skill `skill:name`.
    assert_eq!(s.link_skill(2, "/trim the AGENTS.md"), "/skill:trim the AGENTS.md");
    // Anyone who doesn't list it is told where the instructions are.
    let text = s.link_skill(4, "/trim the AGENTS.md");
    assert!(
        text.starts_with("Use the “trim” skill: read /h/.agents/skills/trim/SKILL.md")
            && text.ends_with("the AGENTS.md"),
        "{text}"
    );
    // A message that isn't a skill is left alone.
    assert_eq!(s.link_skill(4, "please /trim this"), "please /trim this");
}

#[test]
fn writing_design_adds_it_unless_the_name_is_someone_elses() {
    let mut s = crate::tests::hermetic();
    for id in [1, 2] {
        s.threads.push(Thread::new(id, "Chat".into(), None));
    }
    s.threads[0].commands =
        vec![crate::thread::SlashCommand { name: "design".into(), description: String::new(), hint: String::new() }];
    s.meet_design(Some(1), "/design a checkout");
    s.meet_design(Some(2), "design a checkout");
    assert!(!s.settings.design, "that's the agent's own command, and that's only a sentence");
    s.meet_design(Some(2), "/design a checkout");
    assert!(s.settings.design);
}

#[test]
fn design_is_mollys_once_added_and_refused_where_no_design_can_be_made() {
    let mut s = crate::tests::hermetic();
    let mut chat = |id: usize, provider: &str| {
        let mut t = Thread::new(id, "Chat".into(), None);
        t.provider = provider.into();
        t.commands = vec![crate::thread::SlashCommand {
            name: "design".into(),
            description: String::new(),
            hint: String::new(),
        }];
        s.threads.push(t);
    };
    chat(1, "claude");
    chat(2, "pi");
    // Until it's added, the name is the agent's.
    assert_eq!(s.link_skill(1, "/design a checkout"), "/design a checkout");
    assert_eq!(s.design_refusal(Some(2), "/design a checkout"), None);

    s.use_design();
    let sent = s.link_skill(1, "/design a checkout");
    assert!(sent.contains(r#"{"guide":"design"}"#) && sent.ends_with("a checkout"), "{sent}");
    assert_eq!(s.design_refusal(Some(1), "/design a checkout"), None);
    assert_eq!(s.design_refusal(Some(2), "fix /design"), None);
    assert_eq!(
        s.design_refusal(Some(2), "/design a checkout").as_deref(),
        Some("Pi can’t make designs. Choose another agent.")
    );

    // The box keeps what was written.
    s.active_thread = Some(2);
    s.composer = rune::TextEdit::new("/design a checkout");
    assert!(!s.composer_ready());
    assert!(s.toast.as_ref().is_some_and(|t| t.message.starts_with("Pi can’t")), "it's the design that's refused");
    assert_eq!(s.composer.text, "/design a checkout");
    assert!(s.threads[1].items.is_empty());
    // One that waited in the queue is in the chat already, so the chat says why nothing came.
    s.send_to_chat(2, "/design a checkout".into(), Vec::new(), Vec::new());
    assert!(
        matches!(&s.threads[1].items[..], [Item::User { text, .. }, Item::Notice { text: why, action: Some(NoticeAction::SendAgain), .. }]
        if text == "/design a checkout" && why.starts_with("Pi can’t")),
        "{:?}",
        s.threads[1].items
    );
    assert!(s.agents.sessions.is_empty());
}

#[test]
fn a_page_a_tool_made_is_found_from_its_row() {
    let page = serde_json::json!({ "file_path": "/repo/out/plan.html", "title": "Plan" });
    let files = serde_json::json!({ "files": [{ "as": "app.js", "path": "/repo/app.js" }, { "as": "index.html", "path": "/repo/index.html" }] });
    for (name, input, want) in
        [("Artifact", &page, "out/plan.html"), ("mcp__claude-artifacts__publish_files", &files, "index.html")]
    {
        let (summary, detail) = summarize_tool(name, input, "/repo");
        assert_eq!(summary, want);
        assert_eq!(
            serde_json::from_str::<serde_json::Value>(&detail).unwrap(),
            *input,
            "its approval card still shows everything"
        );
        assert_eq!(page_made(name, &summary, &[]), Some(want));
    }
    // Reading one, or a page that's Markdown, leaves nothing to show.
    let (summary, _) = summarize_tool("Artifact", &serde_json::json!({ "action": "list" }), "/repo");
    assert_eq!(page_made("Artifact", &summary, &[]), None);
    let (summary, _) = summarize_tool("Artifact", &serde_json::json!({ "file_path": "/repo/notes.md" }), "/repo");
    assert_eq!(page_made("Artifact", &summary, &[]), None);

    let diff = |path: &str, patch: &str| FileDiff { path: path.into(), patch: patch.into() };
    assert_eq!(
        page_made("Write", "a.html", &[diff("a.html", "+<!doctype html>\n+<p>Hi\n… 40 more lines")]),
        Some("a.html")
    );
    assert_eq!(
        page_made("Edit", "a.html", &[diff("a.html", " <main>\n-<p>Hi\n+<p>Hello")]),
        None,
        "a change to a page isn't a new one"
    );
    assert_eq!(page_made("Write", "a.css", &[diff("a.css", "+p {}")]), None);
}

#[test]
fn a_context_limit_belongs_to_one_model_and_follows_what_it_can_hold() {
    let model = |id: &str, max| models::ModelOption {
        id: id.into(),
        name: id.into(),
        provider: "claude",
        context_max: max,
        ..Default::default()
    };
    let mut s = crate::tests::hermetic();
    s.set_agent_models("claude", vec![model("big", Some(1_000_000)), model("small", Some(200_000))]);
    s.choose_model("big");
    s.set_context_limit(Some(400_000));
    let limit = |s: &Molly, id: &str| s.context_limit(s.find_model(id).unwrap());
    assert_eq!((limit(&s, "big"), limit(&s, "small")), (Some(400_000), None));
    // A session's own list doesn't give sizes; the known one stays.
    s.set_agent_models("claude", vec![model("big", None), model("small", None)]);
    assert_eq!(limit(&s, "big"), Some(400_000));
    // "All of it" stays all of it when the model's maximum changes either way.
    s.set_context_limit(Some(1_000_000));
    for max in [500_000, 2_000_000] {
        s.set_agent_models("claude", vec![model("big", Some(max))]);
        assert_eq!(limit(&s, "big"), Some(max));
    }
    s.set_context_limit(None);
    assert_eq!(limit(&s, "big"), None);
}

#[test]
fn a_nearly_full_context_warns_once() {
    let usage = |used| Usage { used, size: 1000, cost: None };
    let mut last: Option<Usage> = None;
    let mut warnings = Vec::new();
    for u in [500, 810, 850, 400, 900] {
        let now = usage(u);
        warnings.extend(context_warning(last.as_ref(), &now, "claude"));
        last = Some(now);
    }
    assert_eq!(warnings.len(), 2, "once on the way up, again after compacting brought it down");
    assert_eq!(
        warnings[0],
        "This chat has used 81% of its context. Claude Code will compact it soon; /compact does it now."
    );
}

#[test]
fn login_shell_output_larger_than_the_pipe_still_yields_its_path() {
    let mut cmd = crate::desktop::command("/bin/sh");
    cmd.args(["-c", "head -c 1048576 /dev/zero; printf '__MOLLY_PATH__/login/bin__MOLLY_PATH__'"]);
    assert_eq!(read_login_path_from(cmd, Duration::from_secs(1)).as_deref(), Some("/login/bin"));
}

#[test]
fn tool_discovery_skips_a_non_executable_before_an_executable() {
    use std::os::unix::fs::PermissionsExt;
    let blocked = scratch("tool-not-executable");
    let usable = scratch("tool-executable");
    let bin = "molly-test-discovery-tool";
    let candidate = blocked.join(bin);
    std::fs::write(&candidate, "#!/bin/sh\n").unwrap();
    std::fs::set_permissions(&candidate, std::fs::Permissions::from_mode(0o644)).unwrap();
    let expected = script(&usable, bin, "exit 0");
    let path = std::env::join_paths([&*blocked, &*usable]).unwrap();
    with_test_paths(Some(path.to_str().unwrap()), "", || {
        assert_eq!(find_tool(bin), Some(expected));
    });
}

#[test]
fn git_and_gh_run_with_the_login_path_and_homebrew_ahead_of_finders() {
    let login = "/molly/login/bin:/usr/bin";
    let path = with_test_paths(Some(login), "/usr/bin:/bin", agent_path).unwrap();
    let dirs: Vec<PathBuf> = std::env::split_paths(&path).collect();
    let at = |d: &str| dirs.iter().position(|p| p == Path::new(d)).unwrap_or_else(|| panic!("{d} missing from {path}"));
    assert_eq!(at("/molly/login/bin"), 0);
    assert!(at("/opt/homebrew/bin") < at("/bin"), "Homebrew's git wins over Apple's");
    assert!(at("/usr/local/bin") < at("/bin"));
    assert_eq!(dirs.iter().filter(|d| *d == Path::new("/usr/bin")).count(), 1, "no folder twice");
    let mut cmd = Command::new("true");
    with_test_paths(Some(login), "/usr/bin:/bin", || {
        tool_env(&mut cmd);
    });
    let set = cmd.get_envs().find(|(k, _)| *k == "PATH").and_then(|(_, v)| v).map(|v| v.to_string_lossy().into_owned());
    assert_eq!(set.as_deref(), Some(path.as_str()));
}

#[test]
fn apples_git_only_runs_once_its_developer_tools_are_there() {
    let dir = scratch("apples-git");
    let apples = PathBuf::from("/usr/bin/git");
    let without = apples_git(apples.clone(), None);
    assert_ne!(without, apples, "it would open a window that offers to install them");
    assert_eq!(apples_git(apples.clone(), Some(dir.to_path_buf())), without, "tools that were taken away");
    std::fs::create_dir_all(dir.join("usr/bin")).unwrap();
    script(&dir.join("usr/bin"), "git", "");
    assert_eq!(apples_git(apples.clone(), Some(dir.to_path_buf())), apples);
}

#[test]
fn git_runs_the_first_one_on_the_path_but_never_apples_over_homebrews() {
    use std::os::unix::fs::PermissionsExt;
    let dir = std::env::temp_dir().join(format!("molly-test-pick-git-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let own = dir.join("git");
    std::fs::write(&own, "#!/bin/sh\n").unwrap();
    std::fs::set_permissions(&own, std::fs::Permissions::from_mode(0o755)).unwrap();
    let path = format!("{}:/usr/bin:/opt/homebrew/bin", dir.display());
    assert_eq!(pick_git(&path), Some(own), "a git the user put first wins");
    let brew = ["/opt/homebrew/bin/git", "/usr/local/bin/git"].map(PathBuf::from).into_iter().find(|g| g.is_file());
    if Path::new("/usr/bin/git").is_file() {
        assert_eq!(
            pick_git("/usr/bin:/opt/homebrew/bin:/usr/local/bin"),
            Some(brew.unwrap_or_else(|| PathBuf::from("/usr/bin/git")))
        );
    }
    let _ = std::fs::remove_dir_all(&dir);
}

/// Agents that ignore Stop or go quiet: Molly ends their process (`Molly::force_stop`).
mod unresponsive {
    use super::*;

    /// Short limits: Stop waits `grace`, a quiet agent gets `quiet`.
    fn limits(s: &mut Molly, grace: u64, quiet: u64) {
        s.agents.watchdog = Watchdog {
            stop_grace: Duration::from_millis(grace),
            first_event: Duration::from_millis(quiet),
            silent: Duration::from_millis(quiet),
            tool: Duration::from_millis(quiet),
        };
    }

    /// `wait_until` with the watchdog running, as `poll` does.
    fn watch_until(s: &mut Molly, what: &str, done: impl Fn(&Molly) -> bool) {
        let deadline = Instant::now() + Duration::from_secs(10);
        loop {
            s.drain_agent_events();
            s.watch_agents(Instant::now());
            if done(s) {
                return;
            }
            assert!(
                Instant::now() < deadline,
                "timed out waiting for {what}: {:?}",
                s.threads.first().map(|t| &t.items)
            );
            std::thread::sleep(Duration::from_millis(10));
        }
    }

    /// Each process the fake started, in order (it logs `$$`, its process group).
    fn pids(dir: &Path) -> Vec<i32> {
        read(dir, "pids.log").lines().filter_map(|l| l.trim().parse().ok()).collect()
    }

    /// Whether anything in the process group still runs. What has ended stays in its group until its
    /// parent collects it, and in a container the first process may take seconds to.
    fn group_runs(group: i32) -> bool {
        // SAFETY: signal 0 only checks that the process group exists.
        if unsafe { libc::killpg(group, 0) } != 0 {
            return false;
        }
        if !cfg!(target_os = "linux") {
            return true;
        }
        std::fs::read_dir("/proc").unwrap().flatten().any(|process| {
            let stat = std::fs::read_to_string(process.path().join("stat")).unwrap_or_default();
            // The name before it, in brackets, may have spaces: the state, the parent, the group.
            let mut after = stat.rsplit(") ").next().unwrap_or_default().split(' ');
            let state = after.next();
            after.nth(1).and_then(|n| n.parse().ok()) == Some(group) && !matches!(state, Some("Z" | "X"))
        })
    }

    fn wait_gone(pid: i32) {
        let deadline = Instant::now() + Duration::from_secs(10);
        while group_runs(pid) {
            assert!(Instant::now() < deadline, "process group {pid} is still running");
            std::thread::sleep(Duration::from_millis(20));
        }
    }

    fn stopped_by_user(s: &Molly) -> bool {
        matches!(s.threads[0].items.last(), Some(Item::Notice { text, error: false, action: None }) if text == "Stopped")
    }

    fn stopped_responding(s: &Molly, name: &str) -> bool {
        s.threads[0].items.iter().any(|i| {
            matches!(i, Item::Notice { text, error: true, action: Some(NoticeAction::SendAgain) }
                if *text == format!("{name} stopped responding."))
        })
    }

    /// Claude Code that never answers `interrupt` and hangs on `hang`.
    const DEAF_CLAUDE: &str = r#"
here="$(dirname "$0")"
echo $$ >> "$here/pids.log"
echo "$@" >> "$here/args.log"
while read -r line; do
  case "$line" in
    *'"subtype":"initialize"'*)
      echo '{"type":"control_response","response":{"subtype":"success","request_id":"molly-init","response":{"commands":[],"models":[]}}}'
      continue;;
    *'"type":"control_request"'*) continue;;
    *'hang'*) sleep 100000;;
    *'slow'*)
      echo '{"type":"system","subtype":"init","session_id":"sess-d"}'
      echo '{"type":"assistant","message":{"content":[{"type":"tool_use","id":"tu9","name":"Bash","input":{"command":"sleep 30"}}]},"parent_tool_use_id":null}'
      continue;;
  esac
  echo '{"type":"system","subtype":"init","session_id":"sess-d"}'
  echo '{"type":"assistant","message":{"content":[{"type":"text","text":"back"}]},"parent_tool_use_id":null}'
  echo '{"type":"result","subtype":"success","is_error":false,"result":"back"}'
done
"#;

    #[test]
    fn forced_stop_ends_an_agent_that_ignores_sigterm() {
        let dir = scratch("term-resistant-claude");
        let bin = script(&dir, "claude", &format!("trap '' TERM\n{DEAF_CLAUDE}"));
        let mut s = with_harness("claude", bin, &dir);
        send(&mut s, "slow task");
        let tid = s.active_thread.unwrap();
        wait_until(&mut s, "the tool", |s| s.threads[0].tool("tu9").is_some());
        let pid = s.agents.pid(tid).unwrap();

        s.stop_active_turn();
        s.stop_active_turn();

        assert!(group_ends(pid, 1), "the agent survived a forced stop");
    }

    /// Whether the process group is gone within `secs`. One that isn't is ended here.
    fn group_ends(pid: u32, secs: u64) -> bool {
        let deadline = Instant::now() + Duration::from_secs(secs);
        while group_runs(pid as i32) {
            if Instant::now() >= deadline {
                conn::kill_group(pid, "-KILL");
                return false;
            }
            std::thread::sleep(Duration::from_millis(10));
        }
        true
    }

    #[test]
    fn deleting_a_chat_ends_an_agent_that_ignores_sigterm_and_its_commands() {
        let dir = scratch("term-resistant-delete");
        // `set -m` gives the command a process group of its own, as agents' shell tools do.
        let busy = "trap '' TERM\nset -m\n/bin/sleep 1000 &\necho $! > \"$(dirname \"$0\")/command.pid\"\n";
        let bin = script(&dir, "claude", &format!("{busy}{DEAF_CLAUDE}"));
        let mut s = with_harness("claude", bin, &dir);
        send(&mut s, "slow task");
        let tid = s.active_thread.unwrap();
        wait_until(&mut s, "the tool", |s| s.threads[0].tool("tu9").is_some());
        let pid = s.agents.pid(tid).unwrap();
        let command: u32 = read(&dir, "command.pid").trim().parse().unwrap();

        s.delete_thread(tid);

        let (agent, command) = (group_ends(pid, 8), group_ends(command, 1));
        assert!(agent, "the agent of a deleted chat is still running");
        assert!(command, "the command it ran is still running");
    }

    #[test]
    fn an_idle_agent_that_ignores_sigterm_is_ended_all_the_same() {
        let dir = scratch("term-resistant-idle");
        let bin = script(&dir, "claude", &format!("trap '' TERM\n{DEAF_CLAUDE}"));
        let mut s = with_harness("claude", bin, &dir);
        send(&mut s, "hello");
        let tid = s.active_thread.unwrap();
        wait_until(&mut s, "the reply", |s| !s.turn_running(tid) && s.threads[0].items.len() > 1);
        let pid = s.agents.pid(tid).unwrap();

        assert!(s.reap_idle_agents(Instant::now() + s.agents.idle_after).0);

        assert!(group_ends(pid, 7), "an agent with nothing to do is still running");
    }

    /// Runs one command through Molly that won’t end when asked.
    const ACP_COMMAND: &str = r#"
idof() { sed -n 's/^{"id":\([0-9]*\),.*/\1/p' <<< "$1"; }
out() { printf '%s\n' "$1"; }
while read -r line; do
  id=$(idof "$line")
  case "$line" in
    *'"method":"initialize"'*)
      out '{"jsonrpc":"2.0","id":'$id',"result":{"protocolVersion":1,"agentCapabilities":{},"authMethods":[]}}';;
    *'"method":"session/new"'*)
      out '{"jsonrpc":"2.0","id":'$id',"result":{"sessionId":"s-1"}}';;
    *'"method":"session/prompt"'*)
      out '{"jsonrpc":"2.0","id":90,"method":"terminal/create","params":{"sessionId":"s-1","command":"/bin/sh","args":["-c","trap \"\" TERM; echo $$ > command.pid; while :; do sleep 0.01; done"]}}';;
  esac
done
"#;

    #[test]
    fn an_agent_is_only_gone_once_the_commands_molly_ran_for_it_are() {
        let dir = scratch("acp-close-command");
        let mut s = with_harness("antigravity", script(&dir, "agy", ACP_COMMAND), &dir);
        send(&mut s, "build it");
        let tid = s.active_thread.unwrap();
        wait_until(&mut s, "the command", |_| read(&dir, "command.pid").ends_with('\n'));
        let command: i32 = read(&dir, "command.pid").trim().parse().unwrap();
        conn::KILLED_LATE.lock().unwrap().push((command as u32, Duration::from_millis(800)));

        s.agents.close(tid);
        s.agents.take_endings(tid).into_iter().for_each(conn::Ending::wait);

        assert!(!group_runs(command), "it still writes in the folder");
    }

    #[test]
    fn a_crash_is_told_at_once_and_its_commands_are_still_waited_for() {
        let dir = scratch("acp-crash-command");
        let mut s = with_harness("antigravity", script(&dir, "agy", ACP_COMMAND), &dir);
        send(&mut s, "build it");
        let tid = s.active_thread.unwrap();
        wait_until(&mut s, "the command", |_| read(&dir, "command.pid").ends_with('\n'));
        let command: i32 = read(&dir, "command.pid").trim().parse().unwrap();
        conn::KILLED_LATE.lock().unwrap().push((command as u32, Duration::from_secs(4)));

        conn::kill_group(s.agents.pid(tid).unwrap(), "-KILL");
        wait_until(&mut s, "the crash", |s| !s.turn_running(tid));
        assert!(group_runs(command), "the chat says so only once the command is gone");

        // As when the chat is deleted now: its copy is looked at after this.
        s.agents.close(tid);
        s.agents.take_endings(tid).into_iter().for_each(conn::Ending::wait);
        assert!(!group_runs(command), "it still writes in the folder");
    }

    #[test]
    fn a_forced_host_stop_ends_an_agent_that_ignores_sigterm() {
        let dir = scratch("host-stop");
        let bin = script(&dir, "claude", &format!("trap '' TERM\n{DEAF_CLAUDE}"));
        let path = crate::host::test_listener(&dir, bin, 3);
        let mut s = hermetic();
        let host = crate::hosts::pair(&path, &s.host_id, "pair").unwrap();
        s.hosts.push(host.clone());
        s.new_host_chat(&host);
        let tid = s.active_thread.unwrap();
        send(&mut s, "slow task");
        wait_until(&mut s, "host tool", |s| s.threads[0].tool("tu9").is_some());
        let pid = pids(&dir)[0];

        s.stop_turn(tid);
        wait_until(&mut s, "host stop", |s| !s.turn_running(tid));
        assert!(group_ends(pid as u32, 1), "the hosted agent survived a forced stop");
    }

    #[test]
    fn claude_that_ignores_stop_is_ended_and_resumes_on_the_next_message() {
        let dir = scratch("deaf-claude");
        let bin = script(&dir, "claude", DEAF_CLAUDE);
        let mut s = with_harness("claude", bin, &dir);
        limits(&mut s, 200, 60_000);
        send(&mut s, "slow task");
        let tid = s.active_thread.unwrap();
        watch_until(&mut s, "the tool", |s| s.threads[0].tool("tu9").is_some());

        s.stop_active_turn();
        assert!(s.agents.is_running(tid), "the agent gets its grace period first");
        watch_until(&mut s, "the forced stop", |s| !s.agents.is_running(tid));
        assert!(stopped_by_user(&s), "{:?}", s.threads[0].items);
        assert_eq!(s.threads[0].status, ThreadStatus::Idle);
        assert!(matches!(s.threads[0].tool("tu9"), Some(Item::Tool { state: ToolState::Stopped, .. })));
        wait_gone(pids(&dir)[0]);

        send(&mut s, "Say hi");
        watch_until(&mut s, "the reply", |s| {
            !s.agents.is_running(tid) && s.threads[0].items.contains(&Item::Assistant { text: "back".into() })
        });
        assert_eq!(pids(&dir).len(), 2, "a new process for the next message");
        let args = read(&dir, "args.log");
        assert!(args.lines().nth(1).is_some_and(|a| a.contains("--resume sess-d")), "{args}");
        assert_eq!(
            s.threads[0].items.iter().filter(|i| matches!(i, Item::Notice { text, .. } if text == "Stopped")).count(),
            1
        );
    }

    #[test]
    fn a_second_stop_ends_the_agent_at_once() {
        let dir = scratch("deaf-claude-twice");
        let bin = script(&dir, "claude", DEAF_CLAUDE);
        let mut s = with_harness("claude", bin, &dir);
        limits(&mut s, 60_000, 60_000);
        send(&mut s, "slow task");
        let tid = s.active_thread.unwrap();
        watch_until(&mut s, "the tool", |s| s.threads[0].tool("tu9").is_some());
        s.stop_active_turn();
        s.drain_agent_events();
        assert!(s.agents.is_running(tid));
        s.stop_active_turn();
        assert!(!s.agents.is_running(tid), "the second press doesn't wait");
        assert!(stopped_by_user(&s));
        assert_eq!(s.threads[0].status, ThreadStatus::Idle);
        wait_gone(pids(&dir)[0]);
    }

    /// Codex whose `turn/interrupt` never answers (or fails, with `interrupt-fails`).
    const DEAF_CODEX: &str = r#"
here="$(dirname "$0")"
echo $$ >> "$here/pids.log"
idof() { sed -n 's/^{"id":\([0-9]*\),.*/\1/p' <<< "$1"; }
while read -r line; do
  id=$(idof "$line")
  case "$line" in
    *'"method":"initialize"'*) echo '{"id":'$id',"result":{"userAgent":"fake"}}';;
    *'"method":"model/list"'*) echo '{"id":'$id',"result":{"data":[],"nextCursor":null}}';;
    *'"method":"thread/start"'*|*'"method":"thread/resume"'*)
      echo "$line" >> "$here/threads.log"
      echo '{"id":'$id',"result":{"thread":{"id":"th-d"}}}';;
    *'"method":"turn/interrupt"'*)
      if [ -f "$here/interrupt-late" ]; then
        echo '{"method":"turn/completed","params":{"threadId":"th-d","turn":{"id":"tu-d","status":"completed","items":[]}}}'
      fi
      if [ -f "$here/interrupt-fails" ]; then
        echo '{"id":'$id',"error":{"code":-32600,"message":"no active turn"}}'
      fi;;
    *'"method":"turn/start"'*)
      echo '{"id":'$id',"result":{"turn":{"id":"tu-d","status":"inProgress","items":[]}}}'
      echo '{"method":"turn/started","params":{"threadId":"th-d","turn":{"id":"tu-d"}}}'
      case "$line" in *'slow'*)
        echo '{"method":"item/started","params":{"item":{"type":"commandExecution","id":"c9","command":"sleep 30","status":"inProgress"}}}'
        continue;;
      esac
      echo '{"method":"item/completed","params":{"item":{"type":"agentMessage","id":"m1","text":"back"}}}'
      echo '{"method":"turn/completed","params":{"threadId":"th-d","turn":{"id":"tu-d","status":"completed","items":[]}}}';;
  esac
done
"#;

    #[test]
    fn codex_that_never_answers_its_interrupt_is_ended_and_resumes() {
        let dir = scratch("deaf-codex");
        let bin = script(&dir, "codex", DEAF_CODEX);
        let mut s = with_harness("codex", bin, &dir);
        limits(&mut s, 200, 60_000);
        send(&mut s, "slow task");
        let tid = s.active_thread.unwrap();
        watch_until(&mut s, "the command", |s| s.threads[0].tool("c9").is_some());
        s.stop_active_turn();
        watch_until(&mut s, "the forced stop", |s| !s.agents.is_running(tid));
        assert!(stopped_by_user(&s), "{:?}", s.threads[0].items);
        wait_gone(pids(&dir)[0]);

        send(&mut s, "hello");
        watch_until(&mut s, "the reply", |s| {
            !s.agents.is_running(tid) && s.threads[0].items.contains(&Item::Assistant { text: "back".into() })
        });
        assert_eq!(pids(&dir).len(), 2);
        let threads = read(&dir, "threads.log");
        assert!(
            threads.lines().nth(1).is_some_and(|l| l.contains(r#""method":"thread/resume""#) && l.contains("th-d")),
            "{threads}"
        );
    }

    #[test]
    fn a_failed_interrupt_ends_the_agent_without_waiting() {
        let dir = scratch("codex-interrupt-fails");
        std::fs::write(dir.join("interrupt-fails"), "").unwrap();
        let bin = script(&dir, "codex", DEAF_CODEX);
        let mut s = with_harness("codex", bin, &dir);
        limits(&mut s, 60_000, 60_000);
        send(&mut s, "slow task");
        let tid = s.active_thread.unwrap();
        watch_until(&mut s, "the command", |s| s.threads[0].tool("c9").is_some());
        s.stop_active_turn();
        watch_until(&mut s, "the forced stop", |s| !s.agents.is_running(tid));
        assert!(stopped_by_user(&s), "{:?}", s.threads[0].items);
        wait_gone(pids(&dir)[0]);
    }

    #[test]
    fn an_interrupt_that_fails_after_the_turn_ended_changes_nothing() {
        let dir = scratch("codex-interrupt-late");
        std::fs::write(dir.join("interrupt-fails"), "").unwrap();
        std::fs::write(dir.join("interrupt-late"), "").unwrap();
        let bin = script(&dir, "codex", DEAF_CODEX);
        let mut s = with_harness("codex", bin, &dir);
        limits(&mut s, 60_000, 60_000);
        send(&mut s, "slow task");
        let tid = s.active_thread.unwrap();
        watch_until(&mut s, "the command", |s| s.threads[0].tool("c9").is_some());
        s.stop_active_turn();
        watch_until(&mut s, "the turn's end", |s| !s.agents.is_running(tid));
        // Let the failed interrupt's answer arrive too.
        let until = Instant::now() + Duration::from_millis(300);
        while Instant::now() < until {
            s.drain_agent_events();
            std::thread::sleep(Duration::from_millis(20));
        }
        assert!(
            !s.threads[0]
                .items
                .iter()
                .any(|i| matches!(i, Item::Notice { text, .. } if text.contains("couldn't stop"))),
            "{:?}",
            s.threads[0].items
        );
        assert_eq!(pids(&dir).len(), 1);
        assert!(group_runs(pids(&dir)[0]), "the agent keeps running for the next message");
    }

    /// An ACP agent that ignores `session/cancel`, and never answers a `hang` prompt.
    const DEAF_ACP: &str = r#"
here="$(dirname "$0")"
echo $$ >> "$here/pids.log"
idof() { sed -n 's/^{"id":\([0-9]*\),.*/\1/p' <<< "$1"; }
out() { printf '%s\n' "$1"; }
while read -r line; do
  id=$(idof "$line")
  echo "$line" >> "$here/in.log"
  case "$line" in
    *'"method":"initialize"'*)
      out '{"jsonrpc":"2.0","id":'$id',"result":{"protocolVersion":1,"agentCapabilities":{"loadSession":true},"authMethods":[]}}';;
    *'"method":"session/new"'*|*'"method":"session/load"'*)
      out '{"jsonrpc":"2.0","id":'$id',"result":{"sessionId":"s-d"}}';;
    *'"method":"session/prompt"'*)
      case "$line" in
        *'hang'*) ;;
        *'slow'*)
          out '{"jsonrpc":"2.0","method":"session/update","params":{"sessionId":"s-d","update":{"sessionUpdate":"tool_call","toolCallId":"t9","title":"Waiting","kind":"execute","status":"in_progress"}}}';;
        *)
          out '{"jsonrpc":"2.0","method":"session/update","params":{"sessionId":"s-d","update":{"sessionUpdate":"agent_message_chunk","content":{"type":"text","text":"back"}}}}'
          out '{"jsonrpc":"2.0","id":'$id',"result":{"stopReason":"end_turn"}}';;
      esac;;
  esac
done
"#;

    #[test]
    fn acp_agent_that_ignores_cancel_is_ended_and_loads_its_session_again() {
        let dir = scratch("deaf-acp");
        let bin = script(&dir, "agy", DEAF_ACP);
        let mut s = with_harness("antigravity", bin, &dir);
        limits(&mut s, 200, 60_000);
        send(&mut s, "slow task");
        let tid = s.active_thread.unwrap();
        watch_until(&mut s, "the tool", |s| s.threads[0].tool("t9").is_some());
        s.stop_active_turn();
        watch_until(&mut s, "the forced stop", |s| !s.agents.is_running(tid));
        assert!(stopped_by_user(&s), "{:?}", s.threads[0].items);
        wait_gone(pids(&dir)[0]);
        assert!(read(&dir, "in.log").contains(r#""method":"session/cancel""#));

        send(&mut s, "hello");
        watch_until(&mut s, "the reply", |s| {
            !s.agents.is_running(tid)
                && s.threads[0].items.iter().any(|i| matches!(i, Item::Assistant { text } if text == "back"))
        });
        assert_eq!(pids(&dir).len(), 2);
        assert!(read(&dir, "in.log").contains(r#""method":"session/load""#), "{}", read(&dir, "in.log"));
    }

    #[test]
    fn a_claude_that_goes_quiet_is_stopped_with_send_again() {
        let dir = scratch("quiet-claude");
        let bin = script(&dir, "claude", DEAF_CLAUDE);
        let mut s = with_harness("claude", bin, &dir);
        limits(&mut s, 200, 400);
        send(&mut s, "hang on");
        let tid = s.active_thread.unwrap();
        assert!(s.agents.is_running(tid));
        watch_until(&mut s, "the watchdog", |s| !s.agents.is_running(tid));
        assert!(stopped_responding(&s, "Claude Code"), "{:?}", s.threads[0].items);
        assert_eq!(s.threads[0].status, ThreadStatus::Idle);
        wait_gone(pids(&dir)[0]);

        // Send again starts the agent over.
        let notice = s.threads[0].items.len() - 1;
        s.send_again(tid, notice);
        assert!(s.agents.is_running(tid));
        watch_until(&mut s, "the new process", |_| pids(&dir).len() == 2);
    }

    #[test]
    fn an_acp_agent_that_never_answers_its_prompt_is_stopped() {
        let dir = scratch("quiet-acp");
        let bin = script(&dir, "agy", DEAF_ACP);
        let mut s = with_harness("antigravity", bin, &dir);
        limits(&mut s, 200, 400);
        send(&mut s, "hang on");
        let tid = s.active_thread.unwrap();
        watch_until(&mut s, "the watchdog", |s| !s.agents.is_running(tid));
        assert!(stopped_responding(&s, "Antigravity"), "{:?}", s.threads[0].items);
        assert_eq!(s.threads[0].status, ThreadStatus::Idle);
        wait_gone(pids(&dir)[0]);
    }

    #[test]
    fn an_agent_waiting_on_an_approval_is_left_alone() {
        let dir = scratch("waiting-claude");
        let bin = script(&dir, "claude", FAKE_CLAUDE);
        let mut s = with_harness("claude", bin, &dir);
        limits(&mut s, 200, 60_000);
        send(&mut s, "Say hello");
        let tid = s.active_thread.unwrap();
        watch_until(&mut s, "the approval", |s| s.threads[0].has_pending_approval());
        // Shortened only once the card is up, so a slow start under load can't trip it.
        limits(&mut s, 200, 150);
        let until = Instant::now() + Duration::from_millis(800);
        while Instant::now() < until {
            s.drain_agent_events();
            s.watch_agents(Instant::now());
            std::thread::sleep(Duration::from_millis(20));
        }
        assert!(s.agents.is_running(tid), "{:?}", s.threads[0].items);
        assert_eq!(s.threads[0].status, ThreadStatus::Waiting);
        limits(&mut s, 200, 60_000);
        s.answer_approval(tid, "req-1", "allow");
        watch_until(&mut s, "the turn", |s| !s.agents.is_running(tid));
        assert!(!stopped_responding(&s, "Claude Code"), "{:?}", s.threads[0].items);
        assert!(s.threads[0].items.iter().any(|i| matches!(i, Item::Approval { state: ApprovalState::Allowed, .. })));
    }

    #[test]
    fn a_computer_that_slept_gives_its_agents_their_time_again() {
        let dir = scratch("slept-claude");
        let mut s = with_harness("claude", script(&dir, "claude", DEAF_CLAUDE), &dir);
        send(&mut s, "hang on");
        let tid = s.active_thread.unwrap();
        let now = Instant::now();
        assert!(!s.watch_agents(now).0);
        // Hours later, where the clock ran on while it slept.
        let woke = now + Duration::from_secs(8 * 3600);
        assert!(!s.watch_agents(woke).0 && s.agents.is_running(tid), "{:?}", s.threads[0].items);
        // Still quiet once its time is up again, it's ended as ever.
        assert!(s.watch_agents(woke + s.agents.watchdog.first_event).0);
        assert!(!s.agents.is_running(tid));
    }

    #[test]
    fn an_idle_agent_is_ended_and_resumes_on_the_next_message() {
        let dir = scratch("idle-claude");
        let bin = script(&dir, "claude", DEAF_CLAUDE);
        let mut s = with_harness("claude", bin, &dir);
        send(&mut s, "Say hi");
        let tid = s.active_thread.unwrap();
        watch_until(&mut s, "the reply", |s| {
            !s.agents.is_running(tid) && s.threads[0].session_id.as_deref() == Some("sess-d")
        });
        let pid = s.agents.pid(tid).expect("the agent runs");
        let items = s.threads[0].items.len();

        // Long enough idle: kept.
        assert!(!s.watch_agents(Instant::now()).0);
        assert!(s.agents.has_conn(tid));
        // A short idle limit: the process ends, quietly.
        s.agents.idle_after = Duration::from_millis(150);
        watch_until(&mut s, "the reaper", |s| !s.agents.has_conn(tid));
        wait_gone(pid as i32);
        assert_eq!(s.threads[0].items.len(), items, "no notice: {:?}", s.threads[0].items);
        assert_eq!(s.threads[0].session_id.as_deref(), Some("sess-d"));
        assert_eq!(s.threads[0].status, ThreadStatus::Idle);

        // The next message starts it again on the saved conversation.
        s.agents.idle_after = Duration::from_secs(600);
        send(&mut s, "Say hi again");
        watch_until(&mut s, "the second reply", |s| {
            !s.agents.is_running(tid)
                && s.threads[0].items.iter().filter(|i| matches!(i, Item::Assistant { .. })).count() == 2
        });
        assert_eq!(pids(&dir).len(), 2, "a new process for the next message");
        let args = read(&dir, "args.log");
        assert!(args.lines().nth(1).is_some_and(|a| a.contains("--resume sess-d")), "{args}");
        assert!(!s.threads[0].items.iter().any(|i| matches!(i, Item::Notice { .. })), "{:?}", s.threads[0].items);
    }

    #[test]
    fn an_idle_agent_signing_in_schedules_its_expiration() {
        let dir = scratch("sign-in-expiration");
        let bin = script(&dir, "claude", FAKE_CLAUDE);
        let mut s = with_harness("claude", bin, &dir);
        send(&mut s, "Say hello");
        let tid = s.active_thread.unwrap();
        watch_until(&mut s, "the approval", |s| s.threads[0].has_pending_approval());
        s.answer_approval(tid, "req-1", "allow");
        watch_until(&mut s, "the turn", |s| !s.agents.is_running(tid));
        s.agents.signing_in(tid);
        let started = s.agents.sessions[&tid].signing_in.unwrap();
        assert_eq!(s.watch_agents(started), (false, Some(SIGN_IN_WAIT)));
        assert!(s.watch_agents(started + SIGN_IN_WAIT).0);
        assert!(!s.agents.has_conn(tid));
    }

    #[test]
    fn agents_busy_waiting_on_the_user_or_signing_in_are_not_ended_as_idle() {
        let dir = scratch("idle-busy-claude");
        let bin = script(&dir, "claude", FAKE_CLAUDE);
        let mut s = with_harness("claude", bin, &dir);
        send(&mut s, "Say hello");
        let tid = s.active_thread.unwrap();
        watch_until(&mut s, "the approval", |s| s.threads[0].has_pending_approval());
        s.agents.idle_after = Duration::ZERO;
        // Busy, and waiting on the user's answer.
        assert!(!s.watch_agents(Instant::now()).0);
        assert!(s.agents.has_conn(tid));
        s.agents.idle_after = Duration::from_secs(600);
        s.answer_approval(tid, "req-1", "allow");
        watch_until(&mut s, "the turn", |s| !s.agents.is_running(tid));
        // A sign-in under way keeps it too.
        s.agents.signing_in(tid);
        s.agents.idle_after = Duration::ZERO;
        assert!(!s.reap_idle_agents(Instant::now()).0);
        assert!(s.agents.has_conn(tid));
        // Background work the turn left running (a dev server) keeps it too.
        s.agents.sessions.get_mut(&tid).unwrap().background = true;
        assert!(!s.reap_idle_agents(Instant::now() + SIGN_IN_WAIT).0);
        assert!(s.agents.has_conn(tid));
        s.agents.sessions.get_mut(&tid).unwrap().background = false;
        // Once that's long past, it goes.
        assert!(s.reap_idle_agents(Instant::now() + SIGN_IN_WAIT).0);
        assert!(!s.agents.has_conn(tid));
    }
}

#[test]
fn an_acp_sessions_models_become_the_providers_models() {
    let choice =
        |v: &str, n: &str| crate::thread::Choice { value: v.into(), name: n.into(), description: String::new() };
    let control = |id: &str, kind, choices| crate::thread::Control {
        id: id.into(),
        name: id.into(),
        kind,
        current: String::new(),
        choices,
        boolean: false,
    };
    let mut controls = vec![
        control(
            "model",
            ControlKind::Model,
            vec![choice("gemini-4", "Gemini 4"), choice("gemini-4-pro", "Gemini 4 Pro")],
        ),
        control("thought_level", ControlKind::Effort, vec![choice("low", "Low"), choice("high", "High")]),
    ];
    controls[0].current = "gemini-4".into();
    let models = controls_models("antigravity", &controls).expect("the session lists models");
    assert_eq!(models.iter().map(|m| m.id.as_str()).collect::<Vec<_>>(), ["gemini-4", "gemini-4-pro"]);
    assert!(models.iter().all(|m| m.provider == "antigravity"));
    assert_eq!(models[0].efforts, ["low", "high"], "the slider keeps the agent's own levels");
    assert!(models[1].efforts.is_empty(), "the session's levels are only those of the model it runs");
    assert_eq!(controls_models("antigravity", &[]), None, "nothing to learn without a model control");
}

#[test]
fn a_chat_continues_with_another_agent_and_back() {
    let dir = scratch("handoff");
    let claude_bin = script(&dir, "claude", FAKE_CLAUDE);
    let mut s = with_harness("claude", claude_bin, &dir);
    let codex_dir = dir.join("codex");
    std::fs::create_dir_all(&codex_dir).unwrap();
    let codex_bin = script(&codex_dir, "codex", FAKE_CODEX);
    let p = s.providers.iter_mut().find(|p| p.id == "codex").unwrap();
    p.path = Some(codex_bin);
    p.installed = true;
    p.enabled = true;

    send(&mut s, "look at this");
    wait_until(&mut s, "Claude's turn", |s| s.threads[0].session_id.is_some() && !s.agents.is_running(1));
    let tid = s.active_thread.unwrap();
    assert_eq!(s.threads[0].provider, "claude");

    s.switch_agent(tid, "codex", None);
    assert_eq!(s.threads[0].provider, "codex");
    assert_eq!(s.threads[0].sessions.get("claude").map(String::as_str), Some("sess-1"));
    send(&mut s, "carry on");
    wait_until(&mut s, "Codex's turn", |_| read(&codex_dir, "turns.log").contains("carry on"));
    let turn = read(&codex_dir, "turns.log");
    assert!(turn.contains("Context handoff"), "the new agent is told: {turn}");
    assert!(turn.contains("look at this"), "the earlier request goes over: {turn}");

    // Back to Claude resumes its own session, told what happened since.
    wait_until(&mut s, "Codex's reply", |s| !s.agents.is_running(1));
    s.switch_agent(tid, "claude", None);
    assert_eq!(s.threads[0].session_id.as_deref(), Some("sess-1"));
    send(&mut s, "look at this again");
    wait_until(&mut s, "Claude's second prompt", |_| read(&dir, "prompts.log").contains("look at this again"));
    let second = read(&dir, "prompts.log");
    assert!(second.contains("comes back to you"), "the resumed agent gets the delta: {second}");
    let since = second.split("comes back to you").nth(1).unwrap();
    assert!(since.contains("what happened since") && since.contains("User: carry on"), "{since}");
    assert_eq!(
        since.matches("look at this").count(),
        since.matches("look at this again").count(),
        "and nothing it knows: {since}"
    );
}

#[test]
fn a_chat_that_ends_asks_the_agent_to_close_its_session() {
    let dir = scratch("acp-close");
    let mut s = with_harness("antigravity", script(&dir, "agy", FAKE_ACP), &dir);
    send(&mut s, "look at this");
    wait_until(&mut s, "the turn", |s| !s.agents.is_running(1));
    // Ending the chat frees the session with the agent before the process goes.
    s.agents.close(1);
    let deadline = Instant::now() + Duration::from_secs(10);
    while !read(&dir, "in.log").contains("\"method\":\"session/close\"") {
        assert!(Instant::now() < deadline, "no session/close: {}", read(&dir, "in.log"));
        std::thread::sleep(Duration::from_millis(20));
    }
    assert!(read(&dir, "in.log").contains("\"sessionId\":\"s-1\""), "the session is named");
}

#[test]
fn a_delegate_runs_in_a_child_chat_and_its_answer_comes_back() {
    let dir = scratch("delegate");
    let mut s = with_harness("claude", script(&dir, "claude", FAKE_CLAUDE), &dir);
    s.next_thread_id = 100;
    let mut parent = crate::thread::Thread::new(99, "Parent".into(), Some(1));
    parent.provider = "claude".into();
    parent.cwd = Some(dir.to_string_lossy().into_owned());
    s.threads.push(parent);
    s.active_thread = Some(99);
    let (call, answers) = crate::browser_agent::Call::new(
        99,
        "delegate_task",
        serde_json::json!({ "prompt": "Say hello", "agent": "claude" }),
    );
    s.active_project = None;
    s.active_thread = None;
    s.start_delegate(call);
    assert_eq!(s.threads[0].project, Some(1));
    assert!(matches!(s.threads[0].items.first(), Some(Item::User { text, .. }) if text == "Say hello"));
    let child = s.threads.iter().find(|t| t.delegated_from == Some(99)).expect("a subagent chat").id;
    // The child runs a whole turn of its own, approval and all.
    wait_until(&mut s, "the subagent's approval", |s| {
        s.threads.iter().find(|t| t.id == child).is_some_and(|t| t.has_pending_approval())
    });
    let rid = s
        .threads
        .iter()
        .find(|t| t.id == child)
        .and_then(|t| {
            t.items.iter().rev().find_map(|i| match i {
                Item::Approval { request_id, state: ApprovalState::Pending, .. } => Some(request_id.clone()),
                _ => None,
            })
        })
        .expect("a pending approval");
    s.answer_approval(child, &rid, "allow");
    wait_until(&mut s, "the subagent's turn", |s| !s.agents.is_running(child));
    let reply = answers.recv_timeout(Duration::from_secs(10)).expect("an answer").expect("ok");
    assert!(reply["text"].as_str().unwrap_or_default().contains("Hello **there**"), "{reply}");
}

#[test]
fn a_message_waiting_at_quit_goes_when_molly_opens_again() {
    let dir = scratch("held");
    let mut s = with_harness("claude", script(&dir, "claude", FAKE_CLAUDE), &dir);
    s.next_thread_id = 2;
    let mut t = crate::thread::Thread::new(1, "Waiting".into(), Some(1));
    t.provider = "claude".into();
    t.cwd = Some(dir.to_string_lossy().into_owned());
    t.held.push(crate::thread::Prompt::new("look at this", Vec::new()));
    s.threads.push(t);
    s.active_thread = Some(1);
    s.providers.iter_mut().find(|p| p.id == "claude").unwrap().enabled = false;
    s.resume_held();
    assert_eq!(s.threads[0].held.len(), 1, "not consumed before the provider is ready");
    assert!(!s.agents.sessions.contains_key(&1));
    s.providers.iter_mut().find(|p| p.id == "claude").unwrap().enabled = true;
    s.resume_unsent();
    wait_until(&mut s, "the waiting message", |_| read(&dir, "prompts.log").contains("look at this"));
    assert!(s.threads[0].held.is_empty(), "it went");
}

#[test]
fn mollys_tool_server_reaches_claude_and_codex() {
    let server = crate::mcp::McpServer {
        name: "molly".into(),
        enabled: true,
        transport: crate::mcp::McpTransport::Stdio {
            command: "/Apps/molly".into(),
            args: vec!["--mcp-browser".into()],
            env: vec![("MOLLY_BROWSER_THREAD".into(), "7".into())],
        },
    };
    let cfg = SpawnConfig {
        turn: TurnConfig::default(),
        cwd: "/tmp".into(),
        resume: None,
        copy: false,
        mcp: vec![server],
        codex: CodexOptions::default(),
        saved_controls: Vec::new(),
    };
    let words =
        |cmd: &std::process::Command| cmd.get_args().map(|a| a.to_string_lossy().into_owned()).collect::<Vec<String>>();
    // Claude Code reads it from --mcp-config, with its tools allowed.
    let claude = words(&claude::command(Path::new("claude"), &cfg));
    assert!(claude.contains(&"--mcp-config".to_owned()), "{claude:?}");
    assert!(claude.iter().any(|w| w.contains("/Apps/molly") && w.contains("MOLLY_BROWSER_THREAD")), "{claude:?}");
    assert!(claude.windows(2).any(|w| w[0] == "--allowedTools" && w[1] == "mcp__molly"), "{claude:?}");
    // Codex reads it as -c overrides.
    let codex = words(&codex::command(Path::new("codex"), &cfg));
    assert!(codex.contains(&r#"mcp_servers.molly.command="/Apps/molly""#.to_owned()), "{codex:?}");
    assert!(codex.contains(&r#"mcp_servers.molly.args=["--mcp-browser"]"#.to_owned()), "{codex:?}");
    assert!(codex.iter().any(|w| w.starts_with("mcp_servers.molly.env={ MOLLY_BROWSER_THREAD = \"7\" }")), "{codex:?}");
    assert!(
        codex.contains(&"mcp_servers.molly.tool_timeout_sec=86400".to_owned()),
        "a child chat can work for hours: {codex:?}"
    );
    // No tool server, no flags.
    let plain = SpawnConfig { mcp: Vec::new(), ..cfg };
    assert!(!words(&claude::command(Path::new("claude"), &plain)).contains(&"--mcp-config".to_owned()));
    assert!(!words(&codex::command(Path::new("codex"), &plain)).contains(&"-c".to_owned()));
}

#[test]
fn a_host_runs_a_paired_chats_turn() {
    let dir = scratch("host-turn");
    // Answers one prompt with text, then ends the turn (no approval to wait on).
    let one = r#"
while read -r line; do
  case "$line" in
    *'"subtype":"initialize"'*) echo '{"type":"control_response","response":{"subtype":"success","request_id":"molly-init","response":{"commands":[],"models":[]}}}'; continue;;
  esac
  echo '{"type":"system","subtype":"init","session_id":"sess-1"}'
  echo '{"type":"stream_event","event":{"type":"message_start","message":{"content":[]}},"parent_tool_use_id":null}'
  echo '{"type":"assistant","message":{"content":[{"type":"text","text":"The answer is 42."}]},"parent_tool_use_id":null}'
  echo '{"type":"result","subtype":"success","is_error":false,"result":"The answer is 42."}'
done
"#;
    let mut s = hermetic();
    let path = crate::host::test_listener(&dir, script(&dir, "claude", one), 2);
    let host = crate::hosts::pair(&path, &s.host_id, "pair").unwrap();
    s.hosts.push(host.clone());
    s.new_host_chat(&host);
    send(&mut s, "What is the answer?");
    wait_until(&mut s, "host answer", |s| !s.active_turn_running());
    assert!(s.threads[0].items.iter().any(|i| matches!(i, Item::Assistant { text } if text == "The answer is 42.")));
    assert_eq!(s.threads[0].provider, "claude", "the chat was made with the paired agent");
}

#[test]
fn a_delegated_child_gets_its_own_worktree_when_the_parent_has_one() {
    let dir = scratch("delegate-tree");
    let mut s = with_harness("claude", script(&dir, "claude", FAKE_CLAUDE), &dir);
    s.next_thread_id = 100;
    let mut parent = crate::thread::Thread::new(99, "Parent".into(), Some(1));
    parent.provider = "claude".into();
    parent.cwd = Some(dir.to_string_lossy().into_owned());
    parent.worktree_branch = Some("molly/parent".into());
    s.threads.push(parent);
    s.active_thread = Some(99);
    // The worktree job stays held, so the child is seen waiting for it.
    s.defer_jobs();
    let (call, _answers) = crate::browser_agent::Call::new(
        99,
        "delegate_task",
        serde_json::json!({ "prompt": "look at this", "agent": "claude" }),
    );
    s.start_delegate(call);
    let child = s.threads.iter().find(|t| t.delegated_from == Some(99)).expect("the child");
    assert!(child.preparing.is_some(), "its own worktree is being made");
    assert_eq!(child.held.len(), 1, "its prompt waits for it");
    let id = child.id;
    s.worktree_ready(id, 0, Err("fatal: unable to access 'https://me:TOK/EN123@example.com/a/': no".into()));
    let told = _answers.try_recv().unwrap().unwrap_err();
    let child = s.threads.iter().find(|t| t.id == id).unwrap();
    let Some(Item::Notice { text, .. }) = child.items.last() else { panic!("the chat says why") };
    for said in [&told, text] {
        assert!(said.contains("'https://example.com/a/'") && !said.contains("EN123"), "no password: {said}");
    }
    assert!(!s.turn_running(id));
    assert!(s.threads[0].held.is_empty());
    assert!(!s.agents.sessions.contains_key(&id));
}

#[test]
fn messages_queued_behind_a_busy_agent_need_review_on_restart() {
    let dir = scratch("queued");
    let mut s = with_harness("claude", script(&dir, "claude", FAKE_CLAUDE), &dir);
    s.next_thread_id = 2;
    let mut t = crate::thread::Thread::new(1, "Busy chat".into(), Some(1));
    t.provider = "claude".into();
    t.cwd = Some(dir.to_string_lossy().into_owned());
    t.queued.push(crate::thread::Prompt::new("look at this", Vec::new()));
    t.queued[0].delivery = PromptDelivery::Uncertain;
    let legacy = serde_json::from_value(serde_json::json!({ "text": "legacy message" })).unwrap();
    t.queued.push(legacy);
    s.threads.push(t);
    s.active_thread = Some(1);
    s.resume_held();
    assert!(s.threads[0].queued.is_empty());
    assert!(s.threads[0].held.is_empty());
    assert!(!s.agents.sessions.contains_key(&1));
    assert!(
        matches!(s.threads[0].items.as_slice(), [Item::Notice { error: true, text, .. }] if text.contains("may already have been sent"))
    );
}

/// A message goes to the agent with what was handed along written before it. None of that shows.
#[test]
fn an_interrupted_message_is_named_by_what_was_typed() {
    use crate::thread::{ContextKind, ContextRef, NoticeAction, Prompt, Thread};
    let piece = |title: &str| ContextRef::new(ContextKind::PullRequest, title, "acme/rocket", "The checks fail.");
    let sent = |t: &mut Thread, typed: &str, title: &str| {
        let context = vec![piece(title)];
        let mut p = Prompt::of(typed, &[], &context);
        p.delivery = PromptDelivery::Uncertain;
        t.queued.push(p);
        t.push(Item::User { text: typed.into(), attachments: Vec::new(), context, checkpoint: None });
    };
    let told = |t: &Thread| match t.items.last() {
        Some(Item::Notice { text, .. }) => text.clone(),
        other => panic!("{other:?}"),
    };
    let mut t = Thread::new(1, "Rocket".into(), None);
    sent(&mut t, "Fix the failing checks", "#412 Retry fetch");
    sent(&mut t, "", "#413 Cap the wait");
    sent(&mut t, "Then merge it", "#414 Log less");
    t.review_dispatched();
    // The last one says so where its answer would be, with the way to send it again.
    assert!(
        matches!(t.items.pop(), Some(Item::Notice { text, action: Some(NoticeAction::SendAgain), .. }) if text.starts_with(crate::trouble::CLOSED))
    );
    assert!(
        told(&t).starts_with("“Fix the failing checks”, Your message with #413 Cap the wait may already"),
        "{}",
        told(&t)
    );

    let mut t = Thread::new(2, "Rocket".into(), None);
    sent(&mut t, "Fix the failing checks", "#412 Retry fetch");
    t.push(Item::Notice {
        text: "Molly closed before this finished.".into(),
        error: true,
        action: Some(NoticeAction::SendAgain),
    });
    t.review_dispatched();
    assert_eq!((t.items.len(), told(&t).as_str()), (2, "Molly closed before this finished."), "told once");
}

#[test]
fn a_turn_cut_short_as_molly_closed_is_told_once() {
    let mut t = crate::thread::Thread::new(1, "Tea".into(), None);
    t.push(Item::User { text: "Add white tea".into(), attachments: Vec::new(), context: Vec::new(), checkpoint: None });
    t.push(Item::Notice {
        text: "Molly closed before this finished.".into(),
        error: true,
        action: Some(crate::thread::NoticeAction::SendAgain),
    });
    for text in ["Add white tea", "Add black tea"] {
        let mut p = crate::thread::Prompt::new(text, Vec::new());
        p.delivery = PromptDelivery::Uncertain;
        t.queued.push(p);
    }
    t.review_dispatched();
    assert!(t.queued.is_empty());
    let [_, _, Item::Notice { text, .. }] = t.items.as_slice() else { panic!("{:?}", t.items) };
    assert!(text.starts_with("“Add black tea” may already"), "{text}");
}

#[test]
fn a_message_just_sent_as_molly_closed_can_be_sent_again() {
    let mut t = crate::thread::Thread::new(1, "Tea".into(), None);
    t.push(Item::User { text: "Add white tea".into(), attachments: Vec::new(), context: Vec::new(), checkpoint: None });
    for text in ["Add black tea", "Add white tea"] {
        let mut p = crate::thread::Prompt::new(text, Vec::new());
        p.delivery = PromptDelivery::Uncertain;
        t.queued.push(p);
    }
    t.review_dispatched();
    let [
        _,
        Item::Notice { text: other, action: None, .. },
        cut @ Item::Notice { action: Some(crate::thread::NoticeAction::SendAgain), .. },
    ] = t.items.as_slice()
    else {
        panic!("{:?}", t.items)
    };
    assert!(other.starts_with("“Add black tea” may already"), "{other}");
    assert_eq!(
        crate::trouble::line(cut),
        "Molly closed before this finished",
        "one line, and the rest under its arrow"
    );
    assert!(!crate::trouble::cut_short(&t, 2), "nothing to go on from");
}

#[test]
fn sending_persists_the_user_item_and_delivery_intent_without_polling() {
    let dir = scratch("prompt-save");
    let mut s = with_harness("claude", script(&dir, "claude", FAKE_CLAUDE), &dir);
    let root = dir.join("store");
    let (store, _) = crate::store::Store::open_at(root.clone());
    let release = store.pause_writer();
    s.store = Some(store);
    let mut t = Thread::new(1, "Chat".into(), None);
    t.provider = "claude".into();
    s.threads.push(t);
    let started = Instant::now();
    s.send_to_chat(1, "look at this".into(), vec![], vec![]);
    assert!(started.elapsed() < Duration::from_secs(1), "Send must not wait for the writer");
    s.drain_agent_events();
    assert!(s.turn_running(1));
    assert!(s.agents.sessions.is_empty());
    drop(release);
    assert_eq!(s.store.as_ref().unwrap().barrier().recv_timeout(Duration::from_secs(3)), Ok(true));
    let (_reader, saved) = crate::store::Store::open_at(root);
    let [prompt] = saved.workspace.threads[0].queued.as_slice() else { panic!("missing delivery intent") };
    assert_eq!(prompt.text, "look at this");
    assert_eq!(prompt.delivery, PromptDelivery::Uncertain);
    assert!(matches!(saved.timelines[&1].first(), Some(Item::User { text, .. }) if text == "look at this"));
    wait_until(&mut s, "saved prompt", |_| read(&dir, "prompts.log").contains("look at this"));
}

#[test]
fn a_failed_intent_save_holds_the_prompt_without_sending() {
    let dir = scratch("prompt-save-error");
    let mut s = with_harness("claude", script(&dir, "claude", FAKE_CLAUDE), &dir);
    let root = dir.join("not-a-directory");
    std::fs::write(&root, []).unwrap();
    let (store, _) = crate::store::Store::open_at(root);
    s.store = Some(store);
    s.threads.push(Thread::new(1, "Chat".into(), None));
    s.send_to_chat(1, "look at this".into(), vec![], vec![]);
    wait_until(&mut s, "failed save", |s| !s.turn_running(1));
    assert!(!s.turn_running(1));
    assert!(s.store.as_ref().unwrap().alert().is_some());
    assert!(s.agents.sessions.is_empty());
    assert!(s.threads[0].queued.is_empty());
    let [prompt] = s.threads[0].held.as_slice() else { panic!("missing held prompt") };
    assert_eq!(prompt.text, "look at this");
    assert_eq!(prompt.delivery, PromptDelivery::Unsent);
}

#[test]
fn an_unreadable_timeline_holds_new_sends_without_blocking_healthy_chats() {
    let dir = scratch("protected-timeline");
    let mut s = with_harness("claude", script(&dir, "claude", FAKE_CLAUDE), &dir);
    let root = dir.join("store");
    let (mut store, _) = crate::store::Store::open_at(root.clone());
    s.threads.extend((1..=2).map(|id| {
        let mut t = Thread::new(id, "Chat".into(), None);
        t.provider = "claude".into();
        t.notice("History", false);
        t
    }));
    store.sync(&s);
    assert!(store.saved());
    drop(store);
    let timeline = root.join("threads/1.json");
    std::fs::remove_file(&timeline).unwrap();
    std::fs::create_dir(&timeline).unwrap();
    let (store, loaded) = crate::store::Store::open_at(root);
    s.apply_workspace(loaded);
    s.store = Some(store);
    s.send_to_chat(1, "Do not send this".into(), vec![], vec![]);
    s.resume_unsent();
    assert!(!s.turn_running(1));
    assert!(s.agents.sessions.is_empty());
    assert!(s.threads[0].queued.is_empty());
    assert_eq!(s.threads[0].held[0].delivery, PromptDelivery::Unsent);
    assert!(s.store.as_ref().unwrap().alert().unwrap().contains("couldn’t read some chats"));
    s.send_to_chat(2, "look at this instead".into(), vec![], vec![]);
    wait_until(&mut s, "healthy chat sends", |_| read(&dir, "prompts.log").contains("look at this instead"));
    assert!(timeline.is_dir());
}

#[test]
fn stopping_before_the_writer_ack_discards_all_pending_sends() {
    let dir = scratch("stop-saving-prompt");
    let mut s = with_harness("claude", script(&dir, "claude", FAKE_CLAUDE), &dir);
    let (store, _) = crate::store::Store::open_at(dir.join("store"));
    let release = store.pause_writer();
    s.store = Some(store);
    s.threads.push(Thread::new(1, "Chat".into(), None));
    for message in ["first", "second"] {
        s.dispatch_turn(1, Prompt::new(message, vec![]));
    }
    assert!(s.turn_running(1));
    s.stop_turn(1);
    assert!(!s.turn_running(1));
    drop(release);
    assert_eq!(s.store.as_ref().unwrap().barrier().recv_timeout(Duration::from_secs(3)), Ok(true));
    s.drain_agent_events();
    assert!(s.agents.sessions.is_empty());
    assert!(s.threads[0].held.is_empty());
}

#[test]
fn saved_prompts_reach_the_provider_in_order() {
    let dir = scratch("save-order");
    let mut s = with_harness("claude", script(&dir, "claude", FAKE_CLAUDE), &dir);
    let (store, _) = crate::store::Store::open_at(dir.join("store"));
    let release = store.pause_writer();
    s.store = Some(store);
    s.threads.push(Thread::new(1, "Chat".into(), None));
    for message in ["look at this first", "look at this second"] {
        s.dispatch_turn(1, Prompt::new(message, vec![]));
    }
    assert!(s.agents.sessions.is_empty());
    drop(release);
    wait_until(&mut s, "both prompts", |_| read(&dir, "prompts.log").contains("look at this second"));
    let log = read(&dir, "prompts.log");
    assert!(log.find("look at this first").unwrap() < log.find("look at this second").unwrap());
}

#[test]
fn a_skipped_setup_message_waits_for_explicit_send_after_connecting() {
    let dir = scratch("send-after-setup");
    let provider = script(&dir, "claude", FAKE_CLAUDE);
    let mut s = hermetic();
    s.threads.push(Thread::new(1, "Chat".into(), None));
    s.threads[0].cwd = Some(dir.to_string_lossy().into_owned());
    s.active_thread = Some(1);
    send(&mut s, "look at this");
    let notice = s.threads[0]
        .items
        .iter()
        .position(|item| matches!(item, Item::Notice { action: Some(NoticeAction::ProviderUnavailable { .. }), .. }))
        .unwrap();
    s.send_again(1, notice);
    assert!(s.agents.sessions.is_empty());
    assert!(s.threads[0].held.is_empty());
    assert!(s.threads[0].preparing.is_none());
    send(&mut s, "look at this other message");
    let p = s.providers.iter_mut().find(|p| p.id == "claude").unwrap();
    p.installed = true;
    p.enabled = true;
    p.path = Some(provider);
    s.resume_unsent();
    s.drain_agent_events();
    assert!(s.agents.sessions.is_empty());
    s.send_again(1, notice);
    wait_until(&mut s, "explicit send", |s| !s.turn_running(1));
    let log = read(&dir, "prompts.log");
    assert!(log.contains("look at this"));
    assert!(!log.contains("look at this other message"));
}

#[test]
fn sending_a_provider_blocked_message_removes_only_its_setup_notice() {
    let dir = scratch("clear-provider-notice");
    let provider = script(&dir, "claude", FAKE_CLAUDE);
    let mut s = hermetic();
    let mut t = Thread::new(1, "Chat".into(), None);
    t.cwd = Some(dir.to_string_lossy().into_owned());
    s.threads.push(t);
    s.send_to_chat(1, "look at this first".into(), vec![], vec![]);
    s.send_to_chat(1, "look at this second".into(), vec![], vec![]);
    let notice = s.threads[0]
        .items
        .iter()
        .position(|i| matches!(i, Item::Notice { action: Some(NoticeAction::ProviderUnavailable { .. }), .. }))
        .unwrap();
    let blocked = s.threads[0].items[notice].clone();
    let other = s.threads[0].items.last().unwrap().clone();
    s.send_again(1, notice);
    assert_eq!(s.threads[0].items[notice], blocked, "keep the notice until a provider is ready");
    let p = s.providers.iter_mut().find(|p| p.id == "claude").unwrap();
    p.installed = true;
    p.enabled = true;
    p.path = Some(provider);
    s.send_again(1, notice);
    wait_until(&mut s, "first message finishes", |s| !s.turn_running(1));
    let items = &s.threads[0].items;
    assert!(matches!(&items[notice], Item::User { text, .. } if text == "look at this second"));
    let notices: Vec<_> = items.iter().filter(|i| matches!(i, Item::Notice { .. })).collect();
    assert_eq!(notices, [&other]);
    assert!(items.iter().any(|i| matches!(i, Item::Assistant { .. })));
    let log = read(&dir, "prompts.log");
    assert!(log.contains("look at this first"));
    assert!(!log.contains("look at this second"));
}

#[test]
fn connecting_during_chat_preparation_does_not_send_a_provider_blocked_message() {
    let dir = scratch("connect-during-preparation");
    let provider = script(&dir, "claude", FAKE_CLAUDE);
    let mut s = hermetic();
    let mut thread = Thread::new(1, "Chat".into(), None);
    thread.preparing = Some("Preparing chat".into());
    s.threads.push(thread);
    s.send_to_chat(1, "look at this".into(), vec![], vec![]);
    assert_eq!(s.threads[0].held.len(), 1);
    let (store, _) = crate::store::Store::open_at(dir.join("store"));
    s.store = Some(store);
    s.persist_now();
    assert_eq!(s.store.as_ref().unwrap().barrier().recv_timeout(Duration::from_secs(3)), Ok(true));
    let (_reader, mut saved) = crate::store::Store::open_at(dir.join("store"));
    s.threads = saved.workspace.threads;
    s.threads[0].items = saved.timelines.remove(&1).unwrap();
    let p = s.providers.iter_mut().find(|p| p.id == "claude").unwrap();
    p.installed = true;
    p.enabled = true;
    p.path = Some(provider);
    s.resume_held();
    assert!(s.agents.sessions.is_empty());
    assert!(s.threads[0].held.is_empty());
    assert!(matches!(
        s.threads[0].items.last(),
        Some(Item::Notice { action: Some(NoticeAction::ProviderUnavailable { .. }), .. })
    ));
}

#[test]
fn a_detached_window_sends_its_own_draft() {
    let dir = scratch("window-send");
    let mut s = with_harness("claude", script(&dir, "claude", FAKE_CLAUDE), &dir);
    s.next_thread_id = 2;
    let mut t = crate::thread::Thread::new(1, "Chat".into(), Some(1));
    t.provider = "claude".into();
    t.cwd = Some(dir.to_string_lossy().into_owned());
    s.threads.push(t);
    s.detached.insert("chat-1".into(), 1);
    s.window_text.insert("chat-1".into(), rune::TextEdit::new("look at this"));
    s.send_window_message("chat-1");
    wait_until(&mut s, "the window's message", |_| read(&dir, "prompts.log").contains("look at this"));
    assert!(s.window_text["chat-1"].text.is_empty(), "the window's own draft clears");
    assert!(
        s.threads[0].items.iter().any(|i| matches!(i, Item::User { text, .. } if text == "look at this")),
        "it shows in the chat: {:?}",
        s.threads[0].items
    );
}

#[test]
fn a_parent_chat_shows_a_waiting_banner_for_its_subagent() {
    let dir = scratch("wait-banner");
    let mut s = with_harness("claude", script(&dir, "claude", FAKE_CLAUDE), &dir);
    s.next_thread_id = 100;
    let mut parent = crate::thread::Thread::new(99, "Parent".into(), Some(1));
    parent.provider = "claude".into();
    parent.cwd = Some(dir.to_string_lossy().into_owned());
    s.threads.push(parent);
    s.active_thread = Some(99);
    // "slow" keeps the child working until it's stopped.
    let (call, answers) = crate::browser_agent::Call::new(
        99,
        "delegate_task",
        serde_json::json!({ "prompt": "slow", "agent": "claude" }),
    );
    s.start_delegate(call);
    let child = s.threads.iter().find(|t| t.delegated_from == Some(99)).expect("the child").id;
    let mut rt = rune::Runtime::new(s, crate::shell::view, (1240.0, 780.0), rune::Env::new(false, 1.0));
    rt.frame(0.0);
    // One agent at work and no plan: the line says it all, and pressing it opens the chat.
    rt.try_click("progress-line-99").unwrap();
    rt.frame(0.016);
    assert_eq!(rt.state.active_thread, Some(child));
    // Stopping the child answers the call the parent waits on.
    rt.update(|s, _| s.stop_turn(child));
    let deadline = Instant::now() + Duration::from_secs(10);
    while rt.state.delegated.contains_key(&child) {
        rt.update(|s, _| {
            s.drain_agent_events();
        });
        rt.frame(1.0 / 60.0);
        assert!(Instant::now() < deadline, "the call was never answered");
    }
    assert!(answers.recv_timeout(Duration::from_secs(1)).unwrap().is_err(), "it was stopped");
}

#[test]
fn background_tasks_are_owned_waitable_and_keep_their_original_result() {
    use crate::browser_agent::Call;
    use serde_json::json;
    let dir = scratch("background");
    let mut s = with_harness("claude", script(&dir, "claude", FAKE_CLAUDE), &dir);
    s.next_thread_id = 100;
    s.threads.push(crate::thread::Thread::new(99, "Parent".into(), Some(1)));
    let ask = |s: &mut Molly, parent, tool: &str, args| {
        let (call, rx) = Call::new(parent, tool, args);
        s.start_delegate(call);
        rx
    };
    let listed = ask(&mut s, 99, "list_agents", json!({})).try_recv().unwrap().unwrap();
    let listed = listed["text"].as_str().unwrap();
    assert!(listed.starts_with("claude"), "{listed}");
    assert!(listed.contains("levels"), "{listed}");
    for bad in [
        json!({"agent":"unknown","prompt":"x"}),
        json!({"model":"unknown","prompt":"x"}),
        json!({"isolation":true,"prompt":"x"}),
    ] {
        assert!(ask(&mut s, 99, "delegate_task", bad).try_recv().unwrap().is_err());
    }
    assert_eq!(s.threads.len(), 1);
    let task = ask(&mut s, 99, "delegate_task", json!({"mode":"async","prompt":"look at this"}));
    assert_eq!(task.try_recv().unwrap().unwrap()["taskId"], 100);
    let args = json!({"taskId":100});
    assert!(ask(&mut s, 42, "task_cancel", args.clone()).try_recv().unwrap().is_err());
    let waiter = ask(&mut s, 99, "task_wait", args.clone());
    wait_until(&mut s, "background answer", |s| !s.delegated.contains_key(&100));
    assert_eq!(waiter.try_recv().unwrap().unwrap()["text"], "seen");
    s.threads[0].push(Item::Assistant { text: "later".into() });
    assert_eq!(ask(&mut s, 99, "task_wait", args.clone()).try_recv().unwrap().unwrap()["text"], "seen");
    let status = ask(&mut s, 99, "task_status", args.clone()).try_recv().unwrap().unwrap();
    assert_eq!((&status["answer"], &status["later"]["text"]), (&json!("seen"), &json!("later")));
    // Asked to go on, it can be waited for again, and says what it said then.
    s.deliver_chat_message(99, 100, "look at this once more".into(), Vec::new()).unwrap();
    assert_eq!(ask(&mut s, 99, "task_status", args.clone()).try_recv().unwrap().unwrap()["status"], "running");
    let waiter = ask(&mut s, 99, "task_wait", args.clone());
    wait_until(&mut s, "the later answer", |s| !s.delegated.contains_key(&100));
    assert_eq!(waiter.try_recv().unwrap().unwrap()["text"], "seen");
    assert_eq!(
        s.threads.iter().find(|t| t.id == 100).unwrap().delegate_result,
        Some(Ok(1)),
        "its first answer stays the task's"
    );
    let task = ask(&mut s, 99, "delegate_task", json!({"mode":"async","prompt":"slow"}));
    assert_eq!(task.try_recv().unwrap().unwrap()["taskId"], 101);
    let args = json!({"taskId":101});
    let waiter = ask(&mut s, 99, "task_wait", args.clone());
    ask(&mut s, 99, "task_cancel", args).try_recv().unwrap().unwrap();
    wait_until(&mut s, "stopped", |s| !s.delegated.contains_key(&101));
    assert!(waiter.try_recv().unwrap().is_err());
}

#[test]
fn an_agent_cut_short_hears_which_tasks_it_had_started() {
    use crate::browser_agent::Call;
    use serde_json::json;
    let dir = scratch("left-tasks");
    let mut s = with_harness("claude", script(&dir, "claude", FAKE_CLAUDE), &dir);
    let user = |text: &str| Item::User { text: text.into(), attachments: vec![], context: vec![], checkpoint: None };
    let says = |text: &str| Item::Assistant { text: text.into() };
    let quit = || Item::Notice {
        text: "Claude Code was working when Molly quit.".into(),
        error: true,
        action: Some(NoticeAction::SendAgain),
    };
    let mut parent = crate::thread::Thread::new(99, "Parent".into(), Some(1));
    parent.provider = "claude".into();
    let step = |id: &str| Item::Tool {
        id: id.into(),
        name: "mcp__molly__delegate_task".into(),
        summary: String::new(),
        state: ToolState::Stopped,
        output: String::new(),
        diffs: vec![],
        steps: vec![],
    };
    parent.items = vec![user("Earlier"), step("a"), says("Done"), user("Check both"), step("b"), step("c"), quit()];
    s.threads = vec![parent];
    for (id, title, items) in [
        (100, "From earlier", vec![user("x"), says("Old answer")]),
        (101, "Check the invoices", vec![user("x"), says("All paid")]),
        (102, "Check the letters", vec![user("x"), says("Half"), quit()]),
    ] {
        let mut t = crate::thread::Thread::new(id, title.into(), Some(1));
        (t.delegated_from, t.items, t.cwd) = (Some(99), items, Some(format!("/copies/{id}")));
        s.threads.push(t);
    }
    s.next_thread_id = 200;
    let ask = |s: &mut Molly, id: usize| {
        let (call, rx) = Call::new(99, "task_wait", json!({"taskId": id}));
        s.start_delegate(call);
        rx.try_recv().unwrap().unwrap()
    };
    assert_eq!(ask(&mut s, 101)["text"], "All paid", "it finished without anyone waiting");
    assert_eq!(ask(&mut s, 102)["status"], "interrupted");
    // One with its own copy of the project says where its work is, finished or not.
    for t in s.threads.iter_mut().filter(|t| t.id > 100) {
        t.worktree_branch = Some(format!("molly/{}", t.id));
    }
    for id in [101, 102] {
        let place = ask(&mut s, id)["changes"].to_string();
        assert!(place.contains(&format!("/copies/{id}, on branch molly/{id}")), "{place}");
    }
    s.threads[2].worktree_parked = true;
    assert_eq!(ask(&mut s, 101)["changes"], "Any it made are on branch molly/101 only.");
    s.send_to_chat(99, "look at this".into(), Vec::new(), Vec::new());
    wait_until(&mut s, "the message", |_| read(&dir, "prompts.log").contains("look at this"));
    let sent = read(&dir, "prompts.log");
    assert!(sent.contains("taskId 101, “Check the invoices”: completed. Its changes: Any it made are on branch molly/101") && sent.contains("taskId 102, “Check the letters”: cut short. Its changes: Any it made are in its own copy only: /copies/102"), "{sent}");
    assert!(!sent.contains("From earlier"), "that turn ended well: {sent}");
}

#[test]
fn a_chat_picks_a_childs_model_and_reasoning_and_wrong_picks_come_back_with_the_right_ones() {
    use crate::browser_agent::Call;
    use serde_json::json;
    let dir = scratch("picks");
    let mut s = with_harness("claude", script(&dir, "claude", FAKE_CLAUDE), &dir);
    s.next_thread_id = 100;
    s.threads.push(crate::thread::Thread::new(99, "Parent".into(), Some(1)));
    let ask = |s: &mut Molly, parent, tool: &str, args| {
        let (call, rx) = Call::new(parent, tool, args);
        if crate::workspace_agent::is_workspace(tool) {
            s.run_workspace(call)
        } else {
            s.start_delegate(call)
        }
        rx
    };
    let model = s.models.iter().find(|m| m.provider == "claude" && !m.auto).expect("a listed model").id.clone();
    let levels = s.model_efforts(s.models.iter().find(|m| m.id == model).unwrap());
    let listed = ask(&mut s, 99, "list_agents", json!({})).try_recv().unwrap().unwrap();
    assert!(listed["text"].as_str().unwrap().contains(&model), "the model ids are listed");
    // A made-up level or model is refused with the real ones, and nothing starts.
    let why = ask(&mut s, 99, "delegate_task", json!({"prompt":"x","effort":"ultra"})).try_recv().unwrap().unwrap_err();
    assert!(why.contains("isn't a reasoning level") && why.contains(&levels[0]), "{why}");
    let why =
        ask(&mut s, 99, "delegate_task", json!({"prompt":"x","model":"gpt-9-ultra"})).try_recv().unwrap().unwrap_err();
    assert!(why.contains(&model), "{why}");
    let why = ask(&mut s, 99, "delegate_task", json!({"prompt":"x","agent":"claude","model":"claude-opus-9"}))
        .try_recv()
        .unwrap()
        .unwrap_err();
    assert!(why.contains("Closest:") && why.contains("claude-opus-5-5"), "a near miss points at the real model: {why}");
    let why = ask(&mut s, 99, "chat_set", json!({"effort":"ultra"})).try_recv().unwrap().unwrap_err();
    assert!(why.contains("isn't a reasoning level"), "{why}");
    assert_eq!(s.threads.len(), 1, "no wrong pick started a chat");
    // The person's answer for the parent covers the chats it starts.
    s.browser_agent.allowed.insert(99, true);
    let started = ask(
        &mut s,
        99,
        "delegate_task",
        json!({"mode":"async","prompt":"slow","model":model.to_uppercase(),"effort":levels[0].to_uppercase(),"plan":true}),
    );
    let started = started.try_recv().unwrap().unwrap();
    assert_eq!(started["model"], model);
    assert_eq!(started["effort"], levels[0]);
    let child = s.threads.iter().find(|t| t.id == 100).expect("the child chat");
    assert_eq!(child.effort.as_deref(), Some(levels[0].as_str()));
    assert_eq!(child.model.as_deref(), Some(model.as_str()));
    assert_eq!(s.browser_agent.allowed.get(&100), Some(&true));
    // A child can't start chats of its own, and a chat can't fan out without end.
    let why = ask(&mut s, 100, "delegate_task", json!({"prompt":"x"})).try_recv().unwrap().unwrap_err();
    assert!(why.contains("can't start chats"), "{why}");
    for _ in 0..3 {
        ask(&mut s, 99, "delegate_task", json!({"mode":"async","prompt":"slow"})).try_recv().unwrap().unwrap();
    }
    let why =
        ask(&mut s, 99, "delegate_task", json!({"mode":"async","prompt":"slow"})).try_recv().unwrap().unwrap_err();
    assert!(why.contains("still running"), "{why}");
}

#[test]
fn a_child_the_parent_waits_on_stays_quiet_and_one_nobody_waits_on_says_it_is_ready() {
    use crate::browser_agent::Call;
    use serde_json::json;
    let dir = scratch("child-toast");
    let mut s = with_harness("claude", script(&dir, "claude", FAKE_CLAUDE), &dir);
    s.next_thread_id = 100;
    s.threads.push(crate::thread::Thread::new(99, "Parent".into(), Some(1)));
    s.active_thread = None;
    let start = |s: &mut Molly, args| {
        let (call, rx) = Call::new(99, "delegate_task", args);
        s.start_delegate(call);
        rx
    };
    // The parent's turn is blocked on this one: it brings the answer back, so there's no toast.
    s.threads[0].status = ThreadStatus::Working;
    let waited = start(&mut s, json!({"prompt":"look at this"}));
    wait_until(&mut s, "the awaited child", |s| !s.delegated.contains_key(&100));
    assert_eq!(waited.try_recv().unwrap().unwrap()["text"], "seen");
    assert!(s.toast.is_none(), "{:?}", s.toast.as_ref().map(|t| &t.message));
    let unread = |s: &Molly, id: usize| s.threads.iter().find(|t| t.id == id).unwrap().unread;
    assert!(!unread(&s, 100), "the parent brings its answer, so there's nothing left to read");
    // The parent doesn't wait on this one yet, but its turn goes on.
    start(&mut s, json!({"mode":"async","prompt":"look at this"})).try_recv().unwrap().unwrap();
    wait_until(&mut s, "the child of a chat at work", |s| !s.delegated.contains_key(&101));
    assert!(s.toast.is_none(), "{:?}", s.toast.as_ref().map(|t| &t.message));
    assert!(!unread(&s, 101));
    s.threads.iter_mut().find(|t| t.id == 99).unwrap().status = ThreadStatus::Idle;
    // Nobody waits on this one, so the person is told when it's done.
    start(&mut s, json!({"mode":"async","prompt":"look at this"})).try_recv().unwrap().unwrap();
    wait_until(&mut s, "the background child", |s| !s.delegated.contains_key(&102));
    assert!(s.toast.as_ref().is_some_and(|t| t.message.contains("is ready")));
    assert!(unread(&s, 102));
}

#[test]
fn a_chat_changes_its_own_model_and_reasoning_from_the_next_message() {
    use crate::browser_agent::Call;
    use serde_json::json;
    let dir = scratch("chat-set");
    let mut s = with_harness("claude", script(&dir, "claude", FAKE_CLAUDE), &dir);
    let mut t = crate::thread::Thread::new(7, "Mine".into(), Some(1));
    t.provider = "claude".into();
    s.threads.push(t);
    let ask = |s: &mut Molly, args| {
        let (call, rx) = Call::new(7, "chat_set", args);
        s.run_workspace(call);
        rx.try_recv().unwrap()
    };
    let model = s.models.iter().find(|m| m.provider == "claude" && !m.auto).expect("a listed model").clone();
    let level = s.model_efforts(&model)[0].clone();
    let read = ask(&mut s, json!({})).unwrap();
    assert!(read["text"].as_str().unwrap().contains("reasoning"));
    let done = ask(&mut s, json!({"model": model.id, "effort": level})).unwrap();
    assert!(done["text"].as_str().unwrap().contains("next message"), "{done}");
    let t = s.threads.iter().find(|t| t.id == 7).unwrap();
    assert_eq!(t.model.as_deref(), Some(model.id.as_str()));
    assert_eq!(t.effort.as_deref(), Some(level.as_str()));
    assert!(
        t.items.iter().any(|i| matches!(i, Item::Notice { text, .. } if text.contains("next message"))),
        "the change shows in the chat"
    );
    // An ACP agent's running session keeps both in its own controls: they move too.
    let choice = |v: &str| crate::thread::Choice { value: v.into(), name: v.into(), description: String::new() };
    let control = |id: &str, kind, now: &str, values: &[&str]| crate::thread::Control {
        id: id.into(),
        name: id.into(),
        kind,
        current: now.into(),
        choices: values.iter().map(|v| choice(v)).collect(),
        boolean: false,
    };
    s.threads.iter_mut().find(|t| t.id == 7).unwrap().controls = vec![
        control("effort", crate::thread::ControlKind::Effort, "high", &["low", "high"]),
        control("model", crate::thread::ControlKind::Model, "other", &["other", model.id.as_str()]),
    ];
    ask(&mut s, json!({"model": model.id, "effort": "LOW"})).unwrap();
    let t = s.threads.iter().find(|t| t.id == 7).unwrap();
    assert_eq!(t.controls[0].current, "low");
    assert_eq!(t.controls[1].current, model.id);
    // The person's slider takes over from what the agent picked.
    s.active_thread = Some(7);
    s.set_effort("high".into());
    assert!(s.threads.iter().find(|t| t.id == 7).unwrap().effort.is_none());
}

#[test]
fn followups_wait_for_success_and_stay_in_their_own_chat() {
    let dir = scratch("followups");
    let mut s = with_harness("claude", script(&dir, "claude", FAKE_CLAUDE), &dir);
    send(&mut s, "Say hello");
    let id = s.active_thread.unwrap();
    wait_until(&mut s, "approval", |s| s.threads[0].has_pending_approval());
    for suffix in ["first", "second"] {
        s.composer.text = format!("look at this {suffix}");
        s.submit_composer();
    }
    let saved: Thread = serde_json::from_slice(&serde_json::to_vec(&s.threads[0]).unwrap()).unwrap();
    assert!(saved.queue_access.is_none());
    assert_eq!(saved.followups.len(), 2);
    assert!(read(&dir, "prompts.log").is_empty());
    s.active_thread = None;
    s.composer.text = "unrelated".into();
    s.answer_approval(id, "req-1", "allow");
    wait_until(&mut s, "both queued turns", |s| !s.turn_running(id) && s.threads[0].followups.is_empty());
    let log = read(&dir, "prompts.log");
    assert!(log.find("first").unwrap() < log.find("second").unwrap());
    assert_eq!(s.composer.text, "unrelated");
}

#[test]
fn a_queued_message_waits_while_its_file_cant_be_found() {
    let dir = scratch("queue-missing-file");
    let file = dir.join("notes.md");
    std::fs::write(&file, b"notes").unwrap();
    let mut s = with_harness("claude", script(&dir, "claude", FAKE_CLAUDE), &dir);
    send(&mut s, "Say hello");
    let id = s.active_thread.unwrap();
    wait_until(&mut s, "approval", |s| s.threads[0].has_pending_approval());
    s.composer.text = "look at this".into();
    s.attach_files(std::slice::from_ref(&file));
    s.submit_composer();
    std::fs::remove_file(&file).unwrap();
    s.answer_approval(id, "req-1", "allow");
    wait_until(&mut s, "the turn", |s| !s.turn_running(id));
    assert_eq!(s.threads[0].followups.len(), 1, "it keeps its place, with its file");
    assert_eq!(s.threads[0].followups[0].attachments.len(), 1);
    assert!(s.threads[0].queue_access.is_none(), "the queue is paused");
    assert!(
        matches!(s.threads[0].items.last(), Some(Item::Notice { text, .. }) if text.contains("notes.md")),
        "{:?}",
        s.threads[0].items.last()
    );
    assert!(read(&dir, "prompts.log").is_empty());
    std::fs::write(&file, b"notes").unwrap();
    s.send_followup(id, 0);
    wait_until(&mut s, "the message", |s| !s.turn_running(id) && read(&dir, "prompts.log").contains("notes.md"));
}

#[test]
fn a_held_message_waits_while_its_file_cant_be_found() {
    let dir = scratch("held-missing-file");
    let file = dir.join("notes.md");
    let mut s = with_harness("claude", script(&dir, "claude", FAKE_CLAUDE), &dir);
    let a = Attachment { path: file.to_string_lossy().into_owned(), name: "notes.md".into(), image: None };
    let mut t = Thread::new(1, "Chat".into(), Some(1));
    t.provider = "claude".into();
    t.cwd = Some(dir.to_string_lossy().into_owned());
    for (n, (text, files)) in [("look at this first", vec![a]), ("look at this second", vec![])].into_iter().enumerate()
    {
        t.push(Item::User { text: text.into(), attachments: files.clone(), context: vec![], checkpoint: None });
        let mut p = Prompt::new(text, files);
        p.checkpoint_message = Some(n);
        p.skip_checkpoint = true;
        t.held.push(p);
    }
    s.threads.push(t);
    s.resume_held();
    wait_until(&mut s, "the message without files", |s| {
        !s.turn_running(1) && read(&dir, "prompts.log").contains("second")
    });
    assert!(!read(&dir, "prompts.log").contains("first"), "its file is missing");
    let notice = s.threads[0]
        .items
        .iter()
        .position(|i| matches!(i, Item::Notice { text, action: Some(_), .. } if text.contains("notes.md")))
        .expect("a notice names the file");
    std::fs::write(&file, b"notes").unwrap();
    s.send_again(1, notice);
    wait_until(&mut s, "the first message", |s| !s.turn_running(1) && read(&dir, "prompts.log").contains("first"));
    let log = read(&dir, "prompts.log");
    assert!(log.contains("notes.md") && log.matches("second").count() == 1, "that message goes, with its file: {log}");
}

#[test]
fn a_message_held_over_a_restart_goes_once() {
    for press_first in [false, true] {
        let dir = scratch("held-once");
        let mut s = with_harness("claude", script(&dir, "claude", FAKE_CLAUDE), &dir);
        let mut t = Thread::new(1, "Chat".into(), Some(1));
        t.provider = "claude".into();
        t.cwd = Some(dir.to_string_lossy().into_owned());
        t.push(Item::User { text: "look at this".into(), attachments: vec![], context: vec![], checkpoint: None });
        t.preparing = Some("Working".into());
        let mut p = Prompt::new("look at this", vec![]);
        p.checkpoint_message = Some(0);
        t.held.push(p);
        s.threads.push(t);
        s.shutdown();
        s.agents = Default::default();
        let notice = s.threads[0].items.len() - 1;
        assert!(matches!(s.threads[0].items[notice], Item::Notice { action: Some(NoticeAction::SendAgain), .. }));
        if press_first {
            s.recover_held();
            s.send_again(1, notice);
        } else {
            s.resume_held();
        }
        wait_until(&mut s, "the message", |s| !s.turn_running(1) && read(&dir, "prompts.log").contains("look at this"));
        s.resume_unsent();
        s.send_again(1, notice);
        wait_until(&mut s, "nothing more", |s| !s.turn_running(1));
        assert_eq!(read(&dir, "prompts.log").lines().count(), 1, "pressed first: {press_first}");
        let Item::Notice { text, .. } = &s.threads[0].items[notice] else { panic!() };
        assert!(!text.starts_with("Not sent yet"), "{text}");
    }
}

#[test]
fn an_uncertain_message_names_itself_and_survives_unreadable_history() {
    let uncertain = || {
        let mut p = Prompt::new("Delete the old branch\nand tag it", vec![]);
        p.delivery = PromptDelivery::Uncertain;
        p
    };
    let mut s = hermetic();
    let mut t = Thread::new(1, "Chat".into(), None);
    t.queued.push(uncertain());
    s.threads.push(t);
    s.recover_held();
    assert!(
        matches!(s.threads[0].items.last(), Some(Item::Notice { text, .. }) if text.contains("“Delete the old branch”")),
        "{:?}",
        s.threads[0].items
    );

    // Nothing can be written to this chat's history, so the message itself has to stay.
    for archived in [false, true] {
        let root = scratch("uncertain-protected").join("store");
        let mut s = hermetic();
        let mut t = Thread::new(1, "Chat".into(), None);
        t.archived = archived;
        t.notice("History", false);
        t.queued.push(uncertain());
        s.threads.push(t);
        let (mut store, _) = crate::store::Store::open_at(root.clone());
        store.sync(&s);
        assert!(store.saved());
        drop(store);
        std::fs::remove_file(root.join("threads/1.json")).unwrap();
        std::fs::create_dir(root.join("threads/1.json")).unwrap();
        let (store, loaded) = crate::store::Store::open_at(root);
        s.apply_workspace(loaded);
        s.store = Some(store);
        s.recover_held();
        let kept: Vec<_> = s.threads[0].held.iter().chain(&s.threads[0].queued).map(|p| p.text.as_str()).collect();
        assert_eq!(kept, ["Delete the old branch\nand tag it"], "archived: {archived}");
    }

    // One the damage may have taken goes back into the history, whole and once.
    for saved in [&b"["[..], br#"[{"kind":"user","text":"Delete the old branch\nand tag it"},{"#] {
        let root = scratch("uncertain-damaged").join("store");
        let mut s = hermetic();
        let mut t = Thread::new(1, "Chat".into(), None);
        t.notice("History", false);
        t.queued.push(uncertain());
        s.threads.push(t);
        let (mut store, _) = crate::store::Store::open_at(root.clone());
        store.sync(&s);
        assert!(store.saved());
        drop(store);
        std::fs::write(root.join("threads/1.json"), saved).unwrap();
        let (store, loaded) = crate::store::Store::open_at(root);
        s.apply_workspace(loaded);
        s.store = Some(store);
        s.recover_held();
        let said = s.threads[0]
            .items
            .iter()
            .filter(|i| matches!(i, Item::User { text, .. } if text == "Delete the old branch\nand tag it"))
            .count();
        assert_eq!(said, 1, "{:?}", s.threads[0].items);
    }
}

#[test]
fn deleting_a_chat_keeps_its_pictures_until_that_is_saved() {
    let dir = scratch("delete-pictures");
    let pasted = pasted_dir().unwrap();
    std::fs::create_dir_all(&pasted).unwrap();
    let picture = pasted.join(format!("pasted-{}.png", uuid::Uuid::now_v7()));
    std::fs::write(&picture, b"fixture").unwrap();
    crate::attachment_image::record_copy(&picture);
    let chat = || {
        let mut t = Thread::new(1, "Chat".into(), None);
        let a = Attachment { path: picture.to_string_lossy().into_owned(), name: "Pasted image".into(), image: None };
        t.push(Item::User { text: "Look".into(), attachments: vec![a], context: vec![], checkpoint: None });
        t
    };
    // A read-only workspace brings the chat back at the next launch, so nothing goes.
    let root = dir.join("read-only");
    std::fs::create_dir_all(&root).unwrap();
    std::fs::write(root.join("workspace.json"), br#"{"version":4294967295}"#).unwrap();
    let mut s = hermetic();
    s.store = Some(crate::store::Store::open_at(root).0);
    assert!(s.store.as_ref().unwrap().write_protected());
    s.threads.push(chat());
    s.delete_thread(1);
    s.drain_jobs();
    assert_eq!(s.threads.len(), 1);
    assert!(picture.exists());

    let mut s = hermetic();
    let (store, _) = crate::store::Store::open_at(dir.join("store"));
    let release = store.pause_writer();
    s.store = Some(store);
    s.threads.push(chat());
    s.delete_thread(1);
    s.drain_jobs();
    assert!(s.threads.is_empty());
    assert!(picture.exists(), "the save hasn't landed");
    drop(release);
    let deadline = Instant::now() + Duration::from_secs(5);
    while picture.exists() && Instant::now() < deadline {
        s.poll_discarded_images();
        std::thread::sleep(Duration::from_millis(10));
    }
    assert!(!picture.exists());
}

#[test]
fn stopping_a_turn_pauses_followups_until_resumed() {
    let dir = scratch("paused-queue");
    let mut s = with_harness("claude", script(&dir, "claude", FAKE_CLAUDE), &dir);
    send(&mut s, "slow task");
    let id = s.active_thread.unwrap();
    wait_until(&mut s, "the tool", |s| s.threads[0].tool("tu9").is_some());
    s.composer.text = "look at this".into();
    s.submit_composer();
    s.stop_turn(id);
    wait_until(&mut s, "the stop", |s| !s.turn_running(id));
    assert_eq!(s.threads[0].followups.len(), 1);
    assert!(s.threads[0].queue_access.is_none());
    s.send_followup(id, 0);
    wait_until(&mut s, "manual resume", |s| !s.turn_running(id) && read(&dir, "prompts.log").lines().count() == 1);
}

#[test]
fn changing_access_pauses_the_chats_own_followups_and_no_other() {
    for own in [true, false] {
        let dir = scratch("queue-permission");
        let mut s = with_harness("claude", script(&dir, "claude", FAKE_CLAUDE), &dir);
        send(&mut s, "Say hello");
        let id = s.active_thread.unwrap();
        wait_until(&mut s, "approval", |s| s.threads[0].has_pending_approval());
        s.composer.text = "look at this".into();
        s.submit_composer();
        s.active_thread = None;
        s.permission = Permission::FullAccess;
        if own {
            s.set_asks(Some(id), Permission::FullAccess);
        }
        s.answer_approval(id, "req-1", "allow");
        let waits = usize::from(own);
        wait_until(&mut s, "the end", |s| !s.turn_running(id) && s.threads[0].followups.len() == waits);
        assert_eq!(read(&dir, "prompts.log").lines().count(), 1 - waits);
        if own {
            assert!(s.threads[0].queue_access.is_none());
        }
        assert_eq!(s.threads[0].turn_access, Some((Permission::Supervised, false)));
    }
}

#[test]
fn a_background_chat_uses_its_own_model_capabilities() {
    let mut s = hermetic();
    s.models = models::parse_cli_models("local/visible", "opencode");
    s.selected_model = Some("local/visible".into());
    let mut child = Thread::new(7, "Reviewer".into(), None);
    child.provider = "claude".into();
    child.model = Some("review".into());
    let mut options = models::parse_cli_models("review\tReviewer", "claude");
    options[0].efforts = vec!["low".into()];
    options[0].fast_tier = Some("fast".into());
    s.models.extend(options);
    s.effort = "high".into();
    s.fast = true;
    let turn = s.spawn_config(&child).turn;
    assert_eq!(turn.effort, "low");
    assert_eq!(turn.fast_tier.as_deref(), Some("fast"));
}

#[test]
fn workflow_waits_for_review_repeats_once_and_stops_on_interruption() {
    use crate::workflow::Phase;
    let dir = scratch("workflow");
    let mut s = with_harness("claude", script(&dir, "claude", FAKE_CLAUDE), &dir);
    let id = s.create_thread("Release checks");
    s.edit_workflow(id);
    s.workflow_editor.steps = ["look at this first", "look at this second"].map(rune::TextEdit::new).to_vec();
    s.workflow_editor.cadence = 1;
    s.save_workflow(id);
    s.active_thread = None;
    s.permission = Permission::FullAccess;
    let phase = |s: &Molly| s.threads[0].workflow.as_ref().unwrap().phase;
    s.run_step(id);
    wait_until(&mut s, "review gate", |s| phase(s) == Phase::Review);
    assert!(read(&dir, "args.log").contains("--permission-mode manual"));
    assert_eq!(read(&dir, "prompts.log").lines().count(), 1);
    assert_eq!(s.active_thread, None);
    s.run_step(id);
    wait_until(&mut s, "scheduled repeat", |s| s.next_workflow(0).is_some());
    let at = s.next_workflow(0).unwrap();
    assert!(!s.workflows_due(at - 1));
    s.threads[0].workflow.as_mut().unwrap().review = false;
    assert!(s.workflows_due(at + 7200));
    assert!(!s.workflows_due(at + 7200));
    wait_until(&mut s, "automatic steps", |s| s.next_workflow(0).is_some());
    assert_eq!(s.threads[0].workflow.as_ref().unwrap().completed, 2);
    assert_eq!(read(&dir, "prompts.log").lines().count(), 4);
    s.threads[0].workflow.as_mut().unwrap().steps[0] = "slow task".into();
    s.workflows_due(s.next_workflow(0).unwrap());
    wait_until(&mut s, "a running step", |s| s.threads[0].tool("tu9").is_some());
    s.stop_turn(id);
    wait_until(&mut s, "workflow stop", |s| !s.turn_running(id));
    assert_eq!(phase(&s), Phase::Interrupted);
    assert_eq!(s.next_workflow(0), None);
    assert_eq!(read(&dir, "prompts.log").lines().count(), 4);
}

#[test]
fn workflow_joins_background_children_before_advancing() {
    use crate::workflow::Phase;
    for cancel in [false, true] {
        let dir = scratch(if cancel { "workflow-cancel" } else { "workflow-join" });
        let mut s = with_harness("claude", script(&dir, "claude", FAKE_CLAUDE), &dir);
        let id = s.create_thread("Parent");
        s.edit_workflow(id);
        s.workflow_editor.steps = vec![rune::TextEdit::new("Say hello"), rune::TextEdit::new("look at this next")];
        s.workflow_editor.review = false;
        s.save_workflow(id);
        s.run_step(id);
        wait_until(&mut s, "the parent turn", |s| s.threads[0].has_pending_approval());
        let prompt = if cancel { "slow task" } else { "retry me" };
        let (call, results) =
            crate::browser_agent::Call::new(id, "delegate_task", serde_json::json!({"mode":"async", "prompt":prompt}));
        s.start_delegate(call);
        let child = results.try_recv().unwrap().unwrap()["taskId"].as_u64().unwrap() as usize;
        assert!(s.delegated.contains_key(&child));
        s.answer_approval(id, "req-1", "allow");
        let phase = |s: &Molly| s.threads.iter().find(|t| t.id == id).unwrap().workflow.as_ref().unwrap().phase;
        wait_until(&mut s, "waiting for the child", |s| phase(s) == Phase::Joining);
        assert!(read(&dir, "prompts.log").is_empty());
        if cancel {
            s.stop_workflow(id);
            wait_until(&mut s, "cancelled child", |s| !s.delegated.contains_key(&child));
            assert_eq!(phase(&s), Phase::Interrupted);
            assert!(read(&dir, "prompts.log").is_empty());
        } else {
            std::fs::write(dir.join("go"), "").unwrap();
            wait_until(&mut s, "next step", |s| phase(s) == Phase::Complete);
            assert_eq!(read(&dir, "prompts.log").lines().count(), 1);
        }
    }
}

fn pending_approval_id(t: &Thread) -> String {
    t.items
        .iter()
        .find_map(|item| match item {
            Item::Approval { request_id, state: ApprovalState::Pending, .. } => Some(request_id.clone()),
            _ => None,
        })
        .expect("pending approval")
}

#[test]
fn paired_turns_reattach_after_quit_stream_approvals_and_cancel_independently() {
    let dir = scratch("paired");
    let path = crate::host::test_listener(&dir, script(&dir, "claude", FAKE_CLAUDE), 7);
    let mut s = hermetic();
    let host = crate::hosts::pair(&path, &s.host_id, "pair").unwrap();
    s.hosts.push(host.clone());
    s.store = Some(crate::store::Store::open_at(dir.join("app")).0);
    s.new_host_chat(&host);
    let first = s.active_thread.unwrap();
    send(&mut s, "Say hello");
    wait_until(&mut s, "host approval", |s| s.threads[0].has_pending_approval());
    assert_eq!(s.threads[0].status, ThreadStatus::Waiting);
    assert!(s.threads[0].tool("tu1").is_some());
    s.shutdown();
    drop(s);

    let mut replay = hermetic();
    replay.apply_workspace(crate::store::Store::open_at(dir.join("app")).1);
    let (store, loaded) = crate::store::Store::open_at(dir.join("app"));
    let mut s = hermetic();
    s.apply_workspace(loaded);
    s.store = Some(store);
    s.resume_held();
    wait_until(&mut s, "reattached", |s| s.threads[0].agent_status.is_none() && s.threads[0].has_pending_approval());
    assert_eq!(s.threads[0].items.iter().filter(|i| matches!(i, Item::Assistant { .. })).count(), 1);
    let approval = pending_approval_id(&s.threads[0]);
    assert_eq!(read(&dir, "args.log").lines().count(), 1, "replay did not submit the prompt");
    s.new_host_chat(&host);
    let second = s.active_thread.unwrap();
    send(&mut s, "half a reply");
    wait_until(&mut s, "streaming", |s| s.threads[0].streaming == "The first half");
    s.answer_approval(first, &approval, "allow");
    assert!(
        s.threads
            .iter()
            .find(|t| t.id == first)
            .unwrap()
            .items
            .iter()
            .any(|i| matches!(i, Item::Approval { state: ApprovalState::Sending, .. }))
    );
    wait_until(&mut s, "approval response", |s| !s.turn_running(first));
    assert!(read(&dir, "answers.log").contains("allow"));
    replay.resume_held();
    wait_until(&mut replay, "completed replay", |s| s.threads[0].remote.is_none());
    assert!(replay.threads[0].items.iter().any(|i| matches!(i, Item::Approval { state: ApprovalState::Allowed, .. })));
    assert!(s.turn_running(second));
    s.stop_turn(second);
    wait_until(&mut s, "stop confirmed", |s| !s.turn_running(second));
    assert!(s.threads.iter().all(|t| t.remote.is_none()));
    assert!(s.threads[0].items.iter().any(|i| matches!(i, Item::Notice { text, .. } if text == "Stopped")));
}

#[test]
fn grok_build_starts_from_its_own_command_or_the_one_it_had_as_cursor() {
    let dir = scratch("older-name");
    let (old, new) = (dir.join("a"), dir.join("b"));
    for folder in [&old, &new] {
        std::fs::create_dir_all(folder).unwrap();
    }
    let dirs = [old.clone(), new.clone()];
    let grok = spec("cursor").unwrap();
    assert_eq!(find_in(&dirs, grok.binary), None);
    let before = script(&old, "cursor-agent", "true");
    assert_eq!(find_in(&dirs, grok.binary), Some(before.clone()));
    assert_eq!(grok.args_for(&before), ["acp"]);
    let now = script(&new, "grok", "true");
    assert_eq!(find_in(&dirs, grok.binary), Some(now.clone()), "its own name wins from a later folder");
    assert_eq!(grok.args_for(&now), ["agent", "stdio"]);
}

#[test]
fn added_acp_launchers_use_their_stdio_commands_and_receive_session_updates() {
    for (id, binary, args) in
        [("cursor", "grok", "agent stdio"), ("kiro", "kiro-cli", "acp"), ("fx", "fx", "acp"), ("acp", "molly-acp", "")]
    {
        let dir = scratch(&format!("stdio-{id}"));
        let provider = spec(id).unwrap();
        assert_eq!(provider.binary, binary);
        let body = format!("echo \"$*\" > args.txt\n{FAKE_ACP}");
        let mut s = with_harness(id, script(&dir, binary, &body), &dir);
        send(&mut s, "look at this");
        wait_until(&mut s, "ACP response", |s| !s.active_turn_running());
        assert_eq!(read(&dir, "args.txt").trim(), args);
        assert_eq!(s.threads[0].session_id.as_deref(), Some("s-1"), "{id}");
        assert_eq!(s.threads[0].provider, id);
        assert!(s.threads[0].control(ControlKind::Model).is_some());
    }
}

#[test]
fn pi_selects_the_exact_api_model_streams_through_retry_and_stops_on_settlement() {
    let dir = scratch("pi-rpc");
    let bin = script(
        &dir,
        "pi",
        r#"
echo "$*" >> args.log
while read -r line; do
 case "$line" in
 *get_available_models*) echo '{"type":"response","command":"get_available_models","success":true,"data":{"models":[{"provider":"local","id":"team/model","name":"Team Model"}]}}';;
 *get_state*) echo '{"type":"response","command":"get_state","success":true,"data":{"model":{"provider":"local","id":"team/model"},"sessionId":"pi-session"}}';;
 *prompt*)
 echo "$line" >> prompts.log
 echo '{"type":"response","command":"prompt","success":true,"data":{"disposition":"started"}}'
 echo '{"type":"agent_end"}'
 echo '{"type":"auto_retry_start","attempt":2}'
 echo '{"type":"message_update","assistantMessageEvent":{"type":"text_delta","delta":"part"}}'
 read -r abort
 echo '{"type":"agent_settled","aborted":true}';;
 esac
done
"#,
    );
    let mut s = with_harness("pi", bin, &dir);
    let models = pi::catalog(&serde_json::json!({"data":{"models":[{"provider":"local","id":"team/model"}]}}));
    assert!(models[0].efforts.is_empty() && !models[0].thinking_off, "a model that doesn't reason has no levels");
    let levels = |m: serde_json::Value| {
        let m = pi::catalog(&serde_json::json!({"data":{"models":[m]}})).remove(0);
        (m.efforts.join(" "), m.thinking_off)
    };
    assert_eq!(
        levels(serde_json::json!({"provider":"p","id":"m","reasoning":true})),
        ("minimal low medium high".into(), true)
    );
    // Null hides a level; the top two show only when the model names them.
    assert_eq!(
        levels(serde_json::json!({"provider":"p","id":"m","reasoning":true,
        "thinkingLevelMap":{"off":null,"minimal":null,"xhigh":"xhigh"}})),
        ("low medium high xhigh".into(), false)
    );
    s.set_agent_models("pi", models);
    s.choose_model("pi:local/team/model");
    send(&mut s, "read the project");
    wait_until(&mut s, "Pi stream", |s| s.threads[0].streaming == "part");
    assert!(s.active_turn_running());
    let args = read(&dir, "args.log");
    assert!(args.contains("--provider local --model team/model"));
    assert!(args.contains("--no-extensions --no-mcp --tools read,grep,find,ls"));
    assert_eq!(s.threads[0].session_id.as_deref(), Some("pi-session"));
    s.stop_active_turn();
    wait_until(&mut s, "Pi cancellation", |s| !s.active_turn_running());
    assert_eq!(read(&dir, "prompts.log").lines().count(), 1);
}

#[test]
fn muse_protocol_owns_turns_and_waits_for_the_matching_approval_and_interrupt() {
    let dir = scratch("muse");
    let bin = script(
        &dir,
        "muse",
        r#"
test "$1" = serve || exit 3
exec python3 -u -c '
import sys,json,uuid
def send(**k): print(json.dumps(dict(jsonrpc="2.0",**k)))
def notify(method,**kw): send(method=method,params=dict(sessionId=session,turnId=turn,**kw))
for line in sys.stdin:
 r=json.loads(line); m=r["method"]; p=r.get("params",{})
 if m=="initialized":continue
 def reply(**k):send(id=r["id"],result=k)
 if m=="initialize":reply(schema={"version":1,"fingerprint":"fixture"});continue
 assert uuid.UUID(p["commandId"]).version==7
 if m=="session/start":
  assert p["permissionProfile"]==":ask-me"
  assert p["providerId"]=="meta" and p["modelId"]=="spark"
  session=p["sessionId"];reply(session={"sessionId":session})
 elif m=="turn/start":
  assert p["reasoningEffort"] in ("none","minimal","low","medium","high","xhigh","max","ultra")
  turn=p["commandId"];reply(turnId=turn)
  notify("item/started",item={"kind":"agentMessage","itemId":"item","status":"inProgress","revision":1})
  notify("item/delta",itemId="item",delta="partial")
  notify("item/completed",item={"kind":"agentMessage","itemId":"item","status":"completed","revision":2,"text":"final"})
  notify("approval/requested",approvalId="request",toolName="Edit",currentRequirementId={"approvalId":"request","sourceIndex":0},subject={"path":"a.txt"},availableChoices=[{"choiceId":"no","label":"Deny","decision":"denied"}])
 elif m=="approval/decide":
  assert p["choiceId"]=="no" and p["requirementId"]["sourceIndex"]==0
  reply();notify("turn/completed",terminal="completed")
 elif m=="turn/interrupt":
  assert p["turnId"]==turn
  reply();notify("turn/completed",terminal="cancelled")
'
"#,
    );
    let mut s = with_harness("muse", bin, &dir);
    s.set_agent_models(
        "muse",
        muse::catalog(
            &serde_json::json!({"models":[{"modelId":"spark","displayLabel":"Muse Spark","providerId":"meta"}]}),
        ),
    );
    s.choose_model("muse:meta/spark");
    send(&mut s, "first");
    let id = s.active_thread.unwrap();
    wait_until(&mut s, "Muse permission", |s| s.threads[0].has_pending_approval());
    assert_eq!(
        s.threads[0].items.iter().filter(|i| matches!(i, Item::Assistant { text } if text == "final")).count(),
        1
    );
    s.answer_approval(id, "request", "no");
    wait_until(&mut s, "Muse decision", |s| !s.turn_running(id));
    send(&mut s, "second");
    wait_until(&mut s, "second permission", |s| s.threads[0].has_pending_approval());
    s.stop_turn(id);
    wait_until(&mut s, "interrupt", |s| !s.turn_running(id));
    assert!(matches!(s.threads[0].items.last(), Some(Item::Notice { text, .. }) if text == "Stopped"));
}

#[test]
fn declining_muse_input_cancels_the_question_not_the_turn() {
    let dir = scratch("muse-decline");
    let bin = script(
        &dir,
        "muse",
        r#"
exec python3 -u -c '
import sys,json,uuid
def send(**k): print(json.dumps(dict(jsonrpc="2.0",**k)))
def notify(method,**kw): send(method=method,params=dict(sessionId=session,turnId=turn,**kw))
for line in sys.stdin:
 r=json.loads(line); m=r["method"]; p=r.get("params",{})
 def reply(**k): send(id=r["id"],result=k)
 if m=="initialize":reply(schema={"version":1,"fingerprint":"fixture"})
 elif m=="session/start":
  session=p["sessionId"];reply(session={"sessionId":session})
 elif m=="turn/start":
  turn=p["commandId"];reply(turnId=turn)
  notify("userInput/requested",userInputId="choice",questions=[{"id":"detail","question":"Any details?"}])
 elif m.startswith("userInput/") or m=="turn/interrupt":
  with open("decline.log","w") as f: json.dump(r,f)
  reply()
  if m=="userInput/cancel":
   notify("userInput/settled",userInputId="choice")
   notify("item/completed",item={"kind":"agentMessage","itemId":"continued","status":"completed","revision":1,"text":"Continued without input."})
'
"#,
    );
    let mut s = with_harness("muse", bin, &dir);
    send(&mut s, "ask first");
    let id = s.active_thread.unwrap();
    wait_until(&mut s, "Muse question", |s| s.threads[0].has_pending_approval());
    s.decline_form(id, "choice");
    wait_until(&mut s, "Muse decline on the wire", |_| !read(&dir, "decline.log").is_empty());
    let wire: serde_json::Value = serde_json::from_str(&read(&dir, "decline.log")).unwrap();
    assert_eq!(wire["method"], "userInput/cancel");
    assert_eq!(wire["params"]["userInputId"], "choice");
    assert_eq!(wire["params"]["commandId"], wire["id"]);
    assert_eq!(uuid::Uuid::parse_str(wire["params"]["commandId"].as_str().unwrap()).unwrap().get_version_num(), 7);
    assert_eq!(wire["params"]["sessionId"], *s.threads[0].session_id.as_deref().unwrap());
    assert!(!wire["params"]["reason"].as_str().unwrap().is_empty());
    wait_until(&mut s, "Muse continued", |s| {
        s.threads[0].items.iter().any(|i| matches!(i, Item::Assistant { text } if text == "Continued without input."))
    });
    assert!(s.turn_running(id));
}

#[test]
fn bursts_yield_between_frames_and_never_merge_stale_replies() {
    let mut s = hermetic();
    s.threads.push(crate::thread::Thread::new(1, "Burst".into(), None));
    s.agents.fake_busy(1, "claude");
    let delta = |generation| AgentMsg { thread_id: 1, generation, event: AgentEvent::TextDelta("x".into()) };
    for i in 0..EVENT_QUEUE {
        assert!(s.agents.tx.try_send(delta(if i == 12 { 99 } else { 0 })).is_ok());
    }
    assert!(matches!(s.agents.tx.try_send(delta(0)), Err(mpsc::TrySendError::Full(_))));
    for n in 1..=EVENT_QUEUE / FRAME_EVENTS {
        s.drain_agent_events();
        assert_eq!(s.threads[0].streaming.len(), n * FRAME_EVENTS - 1);
    }
}

#[test]
fn paired_form_reopens_on_the_same_run_without_an_automatic_answer() {
    use crate::thread::FieldValue;
    let dir = scratch("paired-form");
    let path = crate::host::test_listener(&dir, script(&dir, "claude", FAKE_CLAUDE), 4);
    let mut s = hermetic();
    let host = crate::hosts::pair(&path, &s.host_id, "pair").unwrap();
    s.hosts.push(host.clone());
    s.store = Some(crate::store::Store::open_at(dir.join("app")).0);
    s.new_host_chat(&host);
    let tid = s.active_thread.unwrap();
    send(&mut s, "form me");
    wait_until(&mut s, "form", |s| s.threads[0].has_pending_approval());
    let (rid, _) = pending_form(&s);
    s.form_text(tid, &rid, "repo").unwrap().replace_text("team/review");
    s.set_form_value(tid, &rid, "private", FieldValue::Bool(true));
    s.shutdown();
    drop(s);

    let (store, loaded) = crate::store::Store::open_at(dir.join("app"));
    let mut s = hermetic();
    s.apply_workspace(loaded);
    s.store = Some(store);
    s.threads[0].settle_live_items();
    s.resume_held();
    wait_until(&mut s, "replayed form", |s| s.threads[0].has_pending_approval());
    let draft = &s.form_drafts[&forms::draft_key(tid, &rid)];
    assert_eq!(draft.texts["repo"].text, "team/review");
    assert_eq!(draft.values["private"], FieldValue::Bool(true));
    assert!(read(&dir, "answers.log").is_empty());
    s.submit_form(tid, &rid);
    assert!(s.threads[0].items.iter().any(|i| matches!(i, Item::Form { state: FormState::Sending, .. })));
    wait_until(&mut s, "host answer", |s| !s.turn_running(tid));
    assert!(s.threads[0].items.iter().any(|i| matches!(i, Item::Form { state: FormState::Sent, .. })));
    assert_eq!(read(&dir, "answers.log").lines().count(), 1);
    assert_eq!(read(&dir, "args.log").lines().count(), 1);
    assert!(s.form_drafts.is_empty());
}

#[test]
fn only_one_viewer_can_answer_a_host_request() {
    use crate::host::{Control, Request};
    let dir = scratch("paired-race");
    let path = crate::host::test_listener(&dir, script(&dir, "claude", FAKE_CLAUDE), 5);
    let mut s = hermetic();
    let host = crate::hosts::pair(&path, &s.host_id, "pair").unwrap();
    s.hosts.push(host.clone());
    s.new_host_chat(&host);
    send(&mut s, "Say hello");
    wait_until(&mut s, "approval", |s| s.threads[0].has_pending_approval());
    let key = &host.endpoint.as_ref().unwrap().key;
    let run = &s.threads[0].remote.as_ref().unwrap().id;
    let approval = pending_approval_id(&s.threads[0]);
    let answer = |option: &str| {
        let request = Request {
            key: key.clone(),
            run: run.clone(),
            start: None,
            cursor: 0,
            control: Some(Control::Answer { request_id: approval.clone(), option_id: option.into() }),
        };
        let mut c = crate::local_link::connect(&path).unwrap();
        c.set_read_timeout(Duration::from_secs(5)).unwrap();
        c.reply(&serde_json::to_string(&request).unwrap()).unwrap();
        let response: serde_json::Value = serde_json::from_str(&c.read_line().unwrap()).unwrap();
        response["accepted"] == true
    };
    assert!(!answer("unknown"));
    std::thread::scope(|scope| {
        let one = scope.spawn(|| answer("allow"));
        let two = scope.spawn(|| answer("deny"));
        assert_ne!(one.join().unwrap(), two.join().unwrap());
    });
    wait_until(&mut s, "one response", |s| !s.active_turn_running());
    assert_eq!(read(&dir, "answers.log").lines().count(), 1);
}

#[test]
fn reused_tool_ids_never_reopen_the_previous_turn() {
    let dir = scratch("reused-tools");
    let mut s = with_harness("claude", script(&dir, "claude", FAKE_CLAUDE), &dir);
    send(&mut s, "First edit");
    let id = s.active_thread.unwrap();
    wait_until(&mut s, "first edit", |s| s.threads[0].has_pending_approval());
    s.answer_approval(id, "req-1", "allow");
    wait_until(&mut s, "completed edit", |s| !s.turn_running(id));
    let original = s.threads[0].tool("tu1").unwrap().clone();
    send(&mut s, "Second edit");
    wait_until(&mut s, "second edit", |s| s.threads[0].has_pending_approval());
    let tools: Vec<_> =
        s.threads[0].items.iter().filter(|i| matches!(i, Item::Tool { id, .. } if id == "tu1")).collect();
    assert_eq!(tools.len(), 2);
    assert_eq!(tools[0], &original);
    assert!(matches!(tools[1], Item::Tool { state: ToolState::Running, .. }));
    s.answer_approval(id, "req-1", "deny");
    wait_until(&mut s, "done", |s| !s.turn_running(id));
}

#[test]
fn paired_stream_recovers_a_lost_receipt_and_a_cut_after_text() {
    use crate::local_link::{Listener, connect};
    let dir = scratch("cuts");
    let path = crate::host::test_listener(&dir, script(&dir, "claude", FAKE_CLAUDE), 5);
    let mut s = hermetic();
    let mut host = crate::hosts::pair(&path, &s.host_id, "pair").unwrap();
    let address = dir.join("cut.sock");
    let proxy = Listener::bind(&address).unwrap();
    host.address = address.to_string_lossy().into_owned();
    let relay = std::thread::spawn(move || {
        let mut original = String::new();
        for attempt in 0..3 {
            let mut viewer = proxy.accept().unwrap();
            let request = viewer.read_line().unwrap();
            let value: serde_json::Value = serde_json::from_str(&request).unwrap();
            match attempt {
                0 => original = request.clone(),
                1 => assert_eq!(request, original),
                _ => {
                    assert!(value["start"].is_null());
                    assert!(value["cursor"].as_u64().unwrap() > 0);
                }
            }
            let mut host = connect(&path).unwrap();
            host.set_read_timeout(Duration::from_secs(5)).unwrap();
            host.reply(request.trim_end()).unwrap();
            loop {
                let line = host.read_bounded(65536).unwrap();
                if attempt == 0 {
                    break;
                }
                if line.contains("\"end\":true") {
                    break;
                }
                viewer.reply(line.trim_end()).unwrap();
                if attempt == 1 && line.contains("seen") {
                    break;
                }
                if line.contains("\"Idle\"") {
                    break;
                }
            }
        }
        let mut mismatch: serde_json::Value = serde_json::from_str(&original).unwrap();
        mismatch["start"]["prompt"] = "different".into();
        let mut host = connect(&path).unwrap();
        host.reply(&mismatch.to_string()).unwrap();
        assert!(host.read_line().unwrap().contains("belongs to another request"));
    });
    s.hosts.push(host.clone());
    s.new_host_chat(&host);
    send(&mut s, "look at this");
    wait_until(&mut s, "remote finish", |s| s.threads[0].remote.is_none());
    relay.join().unwrap();
    assert_eq!(read(&dir, "prompts.log").lines().count(), 1);
    assert_eq!(
        s.threads[0].items.iter().filter(|i| matches!(i, Item::Assistant { text } if text == "seen")).count(),
        1
    );
}

#[test]
fn live_slash_commands_only_carry_over_to_chats_in_the_same_project() {
    let mut s = hermetic();
    for (id, path) in [(1, "/project-a"), (2, "/project-b")] {
        s.projects.push(crate::state::Project { id, name: path.into(), path: path.into() });
    }
    for (id, project) in [(1, Some(1)), (2, Some(2)), (3, Some(1)), (4, None)] {
        let mut t = Thread::new(id, "Chat".into(), project);
        t.provider = "claude".into();
        s.threads.push(t);
    }
    let cmd = |name: &str| SlashCommand { name: name.into(), description: String::new(), hint: String::new() };
    s.agent_commands.insert("claude", vec![cmd("builtin")]);
    s.agents.fake_busy(1, "claude");
    let generation = s.agents.sessions[&1].generation;
    assert!(s.apply_agent_event(AgentMsg {
        thread_id: 1,
        generation,
        event: AgentEvent::Commands(vec![cmd("builtin"), cmd("project-a-only")]),
    }));

    assert_eq!(s.commands_for(Some(&s.threads[1])), &[cmd("builtin")]);
    assert_eq!(s.commands_for(Some(&s.threads[3])), &[cmd("builtin")]);
    assert_eq!(s.commands_for(Some(&s.threads[2])), &[cmd("builtin"), cmd("project-a-only")]);
}

#[test]
fn context_parts_land_in_their_own_chat_and_go_when_it_compacts() {
    let mut s = hermetic();
    for id in [1, 2] {
        let mut t = Thread::new(id, "Chat".into(), None);
        t.provider = "claude".into();
        s.threads.push(t);
        s.agents.fake_busy(id, "claude");
    }
    let generation = s.agents.sessions[&1].generation;
    let send = |s: &mut Molly, generation, event| s.apply_agent_event(AgentMsg { thread_id: 1, generation, event });
    let parts = || {
        AgentEvent::Context(crate::context_card::claude(&serde_json::json!({
        "categories": [{ "id": "messages", "name": "Messages", "tokens": 900, "kind": "used" }], "totalTokens": 900, "rawMaxTokens": 200000,
    })).unwrap())
    };
    let shown = |s: &Molly, i: usize| {
        s.threads[i].usage.as_ref().map(|u| crate::context_card::Reading::new(u, &s.threads[i].context).parts.len())
    };

    send(&mut s, generation, AgentEvent::Usage(Usage { used: 900, size: 200_000, cost: None }));
    send(&mut s, generation, parts());
    assert_eq!((shown(&s, 0), shown(&s, 1)), (Some(1), None));
    send(&mut s, generation, AgentEvent::Compacted);
    assert_eq!(shown(&s, 0), None);
    // An answer from a session that has been replaced is about a context that's gone.
    send(&mut s, generation + 1, parts());
    assert_eq!(shown(&s, 0), None);
    send(&mut s, generation, parts());
    assert_eq!(shown(&s, 0), Some(1));
}

proptest::proptest! {
    #![proptest_config(proptest::test_runner::Config::with_cases(48))]
    #[test]
    fn session_ownership_survives_switch_loss_and_reload(
        ops in proptest::collection::vec(0..6u8, 1..40)
    ) {
        let mut s = hermetic();
        let agents = ["claude", "codex", "pi"];
        let mut active = 0;
        let mut known = [None, None, None];
        let mut t = Thread::new(1, "Switch".into(), None);
        t.provider = agents[active].into();
        s.threads.push(t);
        for (step, op) in ops.into_iter().enumerate() {
            match op {
                0..=2 => {
                    active = op as usize;
                    s.switch_agent(1, agents[active], None);
                }
                3 | 4 => {
                    s.agents.fake_busy(1, agents[active]);
                    let generation = s.agents.sessions[&1].generation;
                    known[active] = (op == 3).then(|| step.to_string());
                    let event = match &known[active] {
                        Some(id) => AgentEvent::Session(id.clone()),
                        None => AgentEvent::ResumeLost { prompts: vec![] },
                    };
                    assert!(s.apply_agent_event(AgentMsg { thread_id: 1, generation, event }));
                    s.agents.close(1);
                }
                _ => {
                    let data = serde_json::to_vec(&s.threads[0]).unwrap();
                    s.threads[0] = serde_json::from_slice(&data).unwrap();
                }
            }
            let t = &s.threads[0];
            assert_eq!(t.session_id, known[active]);
            for (i, provider) in agents.iter().enumerate() {
                assert_eq!(t.sessions.get(*provider), known[i].as_ref().filter(|_| i != active));
            }
        }
    }

    #[test]
    fn only_current_idle_settles_once(acks in proptest::collection::vec((0..3u64, 0..6u64), 1..50)) {
        let mut s = hermetic();
        let mut t = Thread::new(1, "Turn".into(), None);
        t.agent_status = Some("Retrying".into());
        t.queued.push(Prompt::new("second", vec![]));
        s.threads.push(t);
        s.agents.fake_busy(1, "claude");
        let session = s.agents.sessions.get_mut(&1).unwrap();
        session.generation = 1;
        session.sent = 3;
        let mut live = true;
        for (generation, through) in acks.into_iter().chain([(1, 3), (1, 3)]) {
            let accepted = live && (generation, through) == (1, 3);
            let applied = s.apply_agent_event(AgentMsg { thread_id: 1, generation, event: AgentEvent::Idle { through } });
            assert_eq!(applied, accepted);
            live &= !accepted;
            assert_eq!(s.turn_running(1), live);
            assert_eq!(s.threads[0].queued.len(), usize::from(live));
            assert_eq!(s.threads[0].agent_status.is_some(), live);
        }
    }

    #[test]
    fn archive_revokes_dispatch_and_keeps_each_unsent_message_once(
        prompts in proptest::collection::vec((proptest::bool::ANY, proptest::bool::ANY), 1..50)
    ) {
        let mut t = Thread::new(1, "Queue".into(), None);
        let mut expected = [vec![], vec![]];
        for (i, (queued, workflow)) in prompts.into_iter().enumerate() {
            let mut p = Prompt::new(i.to_string(), vec![]);
            p.workflow = workflow;
            if !workflow { expected[queued as usize].push(p.text.clone()); }
            if queued { t.queued.push(p); } else { t.held.push(p); }
        }
        t.queue_access = Some((Permission::Supervised, false));
        t.followups.push(crate::drafts::Draft { text: "last".into(), ..Default::default() });
        let mut order = expected.concat();
        order.push("last".into());
        for _ in 0..2 {
            t.pause_queue();
            assert!(t.queued.is_empty() && t.held.is_empty() && t.queue_access.is_none());
            assert_eq!(t.followups.iter().map(|d| d.text.clone()).collect::<Vec<_>>(), order);
        }
    }
}

#[test]
fn an_agent_shows_a_picture_and_a_file_in_its_chat() {
    use crate::browser_agent::Call;
    use serde_json::json;
    let dir = scratch("shows");
    let mut s = with_harness("claude", script(&dir, "claude", FAKE_CLAUDE), &dir);
    s.threads.push(crate::thread::Thread::new(99, "Parent".into(), Some(1)));
    s.browser_agent.allowed.insert(99, true);
    let work = dir.join("work");
    std::fs::create_dir_all(&work).unwrap();
    let mut png = vec![0x89, b'P', b'N', b'G', 0x0d, 0x0a, 0x1a, 0x0a, 0, 0, 0, 13, b'I', b'H', b'D', b'R'];
    png.extend(40u32.to_be_bytes());
    png.extend(30u32.to_be_bytes());
    png.extend([8, 6, 0, 0, 0]);
    std::fs::write(work.join("logo.png"), &png).unwrap();
    std::fs::write(work.join("notes.txt"), "hello").unwrap();
    let show = |s: &mut Molly, args| {
        let (call, rx) = Call::new(99, "show", args);
        s.run_workspace(call);
        rx
    };
    let path = work.join("logo.png").to_string_lossy().into_owned();
    let reply = show(&mut s, json!({"path": path, "caption": "The logo"})).try_recv().unwrap().unwrap();
    let text = reply["text"].as_str().unwrap();
    assert!(text.contains("logo.png") && text.contains("Path: "), "{text}");
    let notes = work.join("notes.txt").to_string_lossy().into_owned();
    show(&mut s, json!({"path": notes})).try_recv().unwrap().unwrap();
    let t = s.threads.iter().find(|t| t.id == 99).unwrap();
    let shown: Vec<_> = t
        .items
        .iter()
        .filter_map(|i| match i {
            Item::Shown { what, name, caption, size, .. } => Some((*what, name.clone(), caption.clone(), *size)),
            _ => None,
        })
        .collect();
    assert_eq!(shown[0], (crate::thread::ShownKind::Image, "logo.png".into(), "The logo".into(), Some([40, 30])));
    assert_eq!(shown[1].0, crate::thread::ShownKind::File);
    // Exactly one thing to show, and something that exists.
    assert!(show(&mut s, json!({})).try_recv().unwrap().is_err());
    assert!(show(&mut s, json!({"path": "nope.png"})).try_recv().unwrap().is_err());
    assert!(show(&mut s, json!({"path": path, "url": "https://x.test"})).try_recv().unwrap().is_err());
}

#[test]
fn chats_send_each_other_messages_and_files_and_a_stranger_waits_on_a_card() {
    use crate::browser_agent::Call;
    use serde_json::json;
    let dir = scratch("sends");
    let mut s = with_harness("claude", script(&dir, "claude", FAKE_CLAUDE), &dir);
    s.threads.push(crate::thread::Thread::new(98, "Other".into(), Some(1)));
    s.threads.push(crate::thread::Thread::new(99, "Parent".into(), Some(1)));
    s.browser_agent.allowed.insert(99, true);
    let file = dir.join("pic.png");
    std::fs::write(&file, b"x").unwrap();
    let file = file.to_string_lossy().into_owned();
    let send = |s: &mut Molly, from, args| {
        let (call, rx) = Call::new(from, "chat_send", args);
        s.run_workspace(call);
        rx
    };
    // Bad asks are refused before any card.
    for args in [
        json!({"chat": 99, "text": "hi"}),
        json!({"chat": 5, "text": "hi"}),
        json!({"chat": 98}),
        json!({"chat": 98, "text": "hi", "files": ["nope.png"]}),
    ] {
        assert!(send(&mut s, 99, args).try_recv().unwrap().is_err());
    }
    assert!(s.browser_agent.sends.is_empty());
    // The card shows the whole message and where each file is.
    let long = format!("{}\nthe end", "a".repeat(2_000));
    let _rx = send(&mut s, 99, json!({"chat": 98, "text": long, "files": [file]}));
    let detail = s
        .threads
        .iter()
        .find(|t| t.id == 99)
        .unwrap()
        .items
        .iter()
        .find_map(|i| match i {
            Item::Approval { detail, .. } => Some(detail.clone()),
            _ => None,
        })
        .unwrap();
    assert!(detail.contains(&long) && detail.contains(&file), "{detail}");
    let request = s.browser_agent.sends[0].request_id.clone();
    s.answer_send(99, &request, "deny");
    // Another chat: a card first, and nothing sent while it waits.
    let rx = send(&mut s, 99, json!({"chat": 98, "text": "look at this", "files": [file]}));
    assert!(rx.try_recv().is_err(), "waits for the person");
    let request = s.browser_agent.sends[0].request_id.clone();
    let card = s.threads.iter().find(|t| t.id == 99).unwrap().items.iter().any(|i| matches!(i, Item::Approval { request_id, detail, .. } if *request_id == request && detail.contains("Other") && detail.contains("pic.png")));
    assert!(card, "the card names the chat, the words and the file");
    assert!(!s.threads.iter().find(|t| t.id == 98).unwrap().items.iter().any(|i| matches!(i, Item::User { .. })));
    s.answer_send(99, &request, "deny");
    assert!(rx.try_recv().unwrap().is_err());
    assert!(!s.threads.iter().find(|t| t.id == 98).unwrap().items.iter().any(|i| matches!(i, Item::User { .. })));
    // Allowed: it lands in the other chat as a message that says whose it is, with the file.
    let rx = send(&mut s, 99, json!({"chat": 98, "text": "look at this", "files": [file]}));
    let request = s.browser_agent.sends[0].request_id.clone();
    s.answer_send(99, &request, "allow");
    assert!(rx.try_recv().unwrap().is_ok());
    let got = s.threads.iter().find(|t| t.id == 98).unwrap().items.iter().find_map(|i| match i {
        Item::User { text, attachments, .. } => Some((text.clone(), attachments.len())),
        _ => None,
    });
    let (text, files) = got.expect("the message reached the chat");
    assert!(text.contains("From the chat “Parent”") && text.contains("look at this"), "{text}");
    assert_eq!(files, 1);
    // A chat that was itself started by another chat reports through its answer instead.
    s.threads.iter_mut().find(|t| t.id == 98).unwrap().delegated_from = Some(1);
    assert!(send(&mut s, 98, json!({"chat": 99, "text": "hi"})).try_recv().unwrap().is_err());
    // A chat's own child takes a message without a card.
    s.threads.push(crate::thread::Thread::new(97, "Child".into(), Some(1)));
    s.threads.iter_mut().find(|t| t.id == 97).unwrap().delegated_from = Some(99);
    let rx = send(&mut s, 99, json!({"chat": 97, "text": "one more thing"}));
    assert!(rx.try_recv().unwrap().is_ok());
    assert!(s.browser_agent.sends.is_empty());
}

#[test]
fn a_child_gets_the_files_it_was_handed_and_hands_back_what_it_showed() {
    use crate::browser_agent::Call;
    use serde_json::json;
    let dir = scratch("files");
    let mut s = with_harness("claude", script(&dir, "claude", FAKE_CLAUDE), &dir);
    s.next_thread_id = 100;
    s.threads.push(crate::thread::Thread::new(99, "Parent".into(), Some(1)));
    s.browser_agent.allowed.insert(99, true);
    let file = dir.join("brief.txt");
    std::fs::write(&file, "x").unwrap();
    let (call, rx) = Call::new(99, "delegate_task", json!({"mode":"async","prompt":"read it","files":["nope.txt"]}));
    s.start_delegate(call);
    assert!(rx.try_recv().unwrap().unwrap_err().contains("nope.txt"));
    let (call, rx) =
        Call::new(99, "delegate_task", json!({"mode":"async","prompt":"read it","files":[file.to_string_lossy()]}));
    s.start_delegate(call);
    rx.try_recv().unwrap().unwrap();
    let child = s.threads.iter().find(|t| t.id == 100).unwrap();
    assert!(child.items.iter().any(|i| matches!(i, Item::User { attachments, .. } if attachments.len() == 1)));
    // What the child showed while answering comes back with its answer.
    let items = vec![
        Item::User { text: "old".into(), attachments: vec![], context: vec![], checkpoint: None },
        Item::Shown {
            what: crate::thread::ShownKind::Image,
            target: "/old.png".into(),
            name: "old.png".into(),
            caption: String::new(),
            detail: String::new(),
            size: None,
        },
        Item::User { text: "task".into(), attachments: vec![], context: vec![], checkpoint: None },
        Item::Shown {
            what: crate::thread::ShownKind::Image,
            target: "/a.png".into(),
            name: "a.png".into(),
            caption: String::new(),
            detail: String::new(),
            size: None,
        },
        Item::Shown {
            what: crate::thread::ShownKind::Link,
            target: "https://x.test".into(),
            name: "x.test".into(),
            caption: String::new(),
            detail: String::new(),
            size: None,
        },
        Item::Assistant { text: "done".into() },
    ];
    assert_eq!(crate::delegation::child_files(&items, 5), vec!["/a.png".to_owned()]);
}

/// OpenCode 1 puts who offers a model before a bare slash, and the agent's own name there would
/// be read twice under its mark.
#[test]
fn a_models_name_says_who_offers_it_once() {
    let named = |value: &str, name: &str| {
        let list = serde_json::json!([{ "id": "model", "category": "model", "currentValue": value, "options": [{ "value": value, "name": name }] }]);
        controls_models("opencode", &acp::config_controls(&list)).unwrap().remove(0).name
    };
    let read = |name: &str| models::display_parts(models::short_name("opencode", name)).0.to_owned();
    for (value, name, shown) in [
        ("opencode/big-pickle", "OpenCode/Big Pickle", "Big Pickle"),
        ("hub/org/spark", "Model Hub/org/Spark", "org/Spark"),
        ("opencode/muse-ember", "OpenCode / Muse Ember", "Muse Ember"),
        ("fast", "Text/Images", "Text/Images"),
    ] {
        assert_eq!(read(&named(value, name)), shown, "{name}");
    }
}

/// An agent that answers, takes its time, or dies, as the message says.
#[cfg(unix)]
const MOODY: &str = r#"
here="$(dirname "$0")"
while read -r line; do
  case "$line" in
    *'"subtype":"initialize"'*) echo '{"type":"control_response","response":{"subtype":"success","request_id":"molly-init","response":{"commands":[],"models":[{"value":"default","displayName":"Default"}]}}}';;
    *'"subtype":"interrupt"'*) echo '{"type":"result","subtype":"error_during_execution","is_error":true}';;
    *'"type":"control_request"'*) ;;
    *)
      echo "$line" >> "$here/asked.log"
      echo '{"type":"system","subtype":"init","session_id":"sess-1"}'
      echo '{"type":"stream_event","event":{"type":"content_block_delta","index":0,"delta":{"type":"text_delta","text":"Half"}},"parent_tool_use_id":null}'
      case "$line" in
        *dies*) exit 1;;
        *slow*) ;;
        *) echo '{"type":"result","subtype":"success","is_error":false,"result":"done"}';;
      esac;;
  esac
done"#;

/// Whatever is written stays somewhere a person can find it, and whatever is sent reaches the
/// agent or says that it didn't, however chats, crashes, restarts and queues follow each other.
#[cfg(unix)]
#[test]
fn nothing_written_is_lost_whatever_happens() {
    let seeds = std::env::var("MOLLY_SEEDS")
        .ok()
        .and_then(|s| s.split_once('-').map(|(a, b)| (a.parse().unwrap(), b.parse().unwrap())))
        .unwrap_or((0u64, 6u64));
    for seed in seeds.0..seeds.1 {
        moody_run(seed);
    }
}

/// A message the disk has no room for goes to the agent once there is, and only then.
#[cfg(unix)]
#[test]
fn a_message_held_back_by_a_full_disk_goes_once_there_is_room() {
    let dir = scratch("disk-full");
    let mut s = with_harness("claude", script(&dir, "claude", MOODY), &dir);
    let root = dir.join("store");
    s.store = Some(crate::store::Store::open_at(root.clone()).0);
    let full = [root.join("workspace.json.tmp"), root.join("pending-save/workspace.json.tmp")];
    for f in &full {
        std::fs::create_dir_all(f).unwrap();
    }
    send(&mut s, "quick one");
    let tick = |s: &mut Molly, what: &str, done: &dyn Fn(&Molly) -> bool| {
        let end = Instant::now() + Duration::from_secs(10);
        while !done(s) {
            assert!(Instant::now() < end, "timed out waiting for {what}: {:#?}", s.threads[0].items);
            s.drain_agent_events();
            s.persist();
            s.check_storage();
            std::thread::sleep(Duration::from_millis(5));
        }
    };
    let told = |s: &Molly| {
        s.threads[0]
            .items
            .iter()
            .filter(|i| matches!(i, Item::Notice { text, error: true, .. } if text == NOT_SAVED))
            .count()
    };
    tick(&mut s, "the message to be held", &|s| told(s) == 1);
    send(&mut s, "quick two");
    tick(&mut s, "the second one", &|s| told(s) == 2);
    send(&mut s, "quick three");
    tick(&mut s, "the third one", &|s| told(s) == 3);
    assert!(!dir.join("asked.log").exists());
    for f in &full {
        std::fs::remove_dir(f).unwrap();
    }
    tick(&mut s, "the answers", &|s| {
        told(s) == 0 && !s.agents.is_running(s.threads[0].id) && s.threads[0].held.is_empty()
    });
    let asked = read(&dir, "asked.log");
    let at: Vec<_> =
        ["one", "two", "three"].iter().map(|w| asked.find(&format!("quick {w}")).expect("each one went")).collect();
    assert!(at.is_sorted() && asked.lines().count() == 3, "in the order they were written, once: {asked}");
    s.shutdown();
}

#[cfg(unix)]
fn moody_run(seed: u64) {
    let dir = scratch(&format!("moody-{seed}"));
    let bin = script(&dir, "claude", MOODY);
    let root = dir.join("store");
    let start = |first: bool| {
        let mut s = with_harness("claude", bin.clone(), &dir);
        let (store, loaded) = crate::store::Store::open_at(root.clone());
        if first {
            s.store = Some(store);
            return s;
        }
        s.projects.clear();
        s.restore_for_test(store, loaded);
        s.resume_held();
        s
    };
    let mut s = start(true);
    let mut x = seed.wrapping_mul(0x9E37_79B9_7F4A_7C15) | 1;
    let mut roll = |n: usize| {
        x ^= x << 13;
        x ^= x >> 7;
        x ^= x << 17;
        (x >> 20) as usize % n
    };
    let (mut words, mut did): (Vec<String>, Vec<String>) = (Vec::new(), Vec::new());
    let mut copies: Vec<usize> = Vec::new();
    let settle = |s: &mut Molly| {
        let end = Instant::now() + Duration::from_millis(25);
        while Instant::now() < end {
            s.drain_jobs();
            s.drain_agent_events();
            s.sync_draft();
            s.persist();
            s.check_storage();
            std::thread::sleep(Duration::from_millis(3));
        }
    };
    let full = [root.join("workspace.json.tmp"), root.join("pending-save/workspace.json.tmp")];
    let free_disk = || {
        for f in &full {
            let _ = std::fs::remove_dir(f);
        }
    };
    for step in 0..40 {
        s.sync_draft();
        let op = roll(30);
        let chats: Vec<usize> = s.threads.iter().map(|t| t.id).collect();
        let what = match op {
            0..=7 => {
                let word = format!("w{seed}x{step}q {}", ["quick", "slow", "dies", "quick"][roll(4)]);
                if !s.composer.text.is_empty() {
                    s.composer.text.push(' ');
                }
                s.composer.text.push_str(&word);
                words.push(word.split(' ').next().unwrap().to_owned());
                if op < 6 {
                    s.submit_composer_with(
                        [crate::state::FollowupBehavior::Queue, crate::state::FollowupBehavior::Steer][roll(2)],
                    );
                    format!("send {word}")
                } else {
                    format!("type {word}")
                }
            }
            8 => {
                s.new_draft();
                "new draft".into()
            }
            9 => {
                s.step_draft(roll(2) == 0);
                "step draft".into()
            }
            10 => {
                s.start_new_chat();
                "new chat".into()
            }
            11 | 12 if !chats.is_empty() => {
                let id = chats[roll(chats.len())];
                s.open_chat(id);
                format!("open {id}")
            }
            13 => {
                if let Some(id) = s.active_thread {
                    s.stop_turn(id);
                }
                "stop".into()
            }
            14 if !chats.is_empty() => {
                let id = chats[roll(chats.len())];
                s.archive_chats(&[id]);
                format!("archive {id}")
            }
            15 => {
                let did = s.undo_last();
                format!("undo {did}")
            }
            16 => {
                let id = s.active_thread.unwrap_or(0);
                s.edit_followup(id, 0);
                "edit queued".into()
            }
            17 => {
                if let Some(id) = s.active_thread {
                    s.send_followup(id, 0);
                }
                "send queued".into()
            }
            18 => {
                let notice = s.threads.iter().find_map(|t| {
                    t.items
                        .iter()
                        .rposition(|i| {
                            matches!(
                                i,
                                Item::Notice {
                                    action: Some(NoticeAction::SendAgain | NoticeAction::ProviderUnavailable { .. }),
                                    ..
                                }
                            )
                        })
                        .map(|i| (t.id, i))
                });
                if let Some((id, i)) = notice {
                    s.send_again(id, i);
                }
                format!("again {notice:?}")
            }
            19 => {
                // Quit, or be killed half a second after the last thing written.
                free_disk();
                let killed = roll(2) == 0;
                if killed {
                    for _ in 0..24 {
                        settle(&mut s);
                    }
                    s.agents.shutdown();
                    s.store = None;
                } else {
                    s.shutdown();
                }
                s = start(false);
                format!("restart killed={killed}")
            }
            20 => {
                // The agent goes missing, or comes back.
                let p = s.providers.iter_mut().find(|p| p.id == "claude").unwrap();
                p.installed = !p.installed;
                p.path = p.installed.then(|| bin.clone());
                let there = p.installed;
                if there {
                    s.resume_unsent();
                }
                format!("agent there={there}")
            }
            21 => {
                let new = s.active_thread.and_then(|id| s.fork_thread(id, 0));
                copies.extend(new);
                format!("fork {new:?}")
            }
            22 => {
                let held = s.threads.iter().find(|t| t.archived).map(|t| t.id);
                if let Some(id) = held {
                    s.open_chat(id);
                }
                format!("unarchive {held:?}")
            }
            // Words on the board of the chat on screen, done or still being written.
            24..=26 => {
                use crate::board::{
                    cards,
                    model::{Author, Kind},
                };
                let word = format!("b{seed}x{step}q");
                let key = s.board_key();
                let id = s
                    .edit_board(key, Author::You, "Add note", |b| {
                        b.add(
                            Kind::note(if op == 24 { word.as_str() } else { "" }),
                            [step as f32 * 300.0, 0.0, 240.0, 40.0],
                            Author::You,
                        )
                    })
                    .flatten()
                    .unwrap();
                if op > 24 {
                    cards::start_editing(&mut s, key, id);
                    s.boards.get_mut(&key).unwrap().editing.as_mut().unwrap().1.insert(&word);
                }
                words.push(word.clone());
                format!("note {word} on {key:?} done={}", op == 24)
            }
            27 => {
                let open = !s.board_showing();
                s.show_board(open);
                format!("board {open}")
            }
            // A pasted picture: its file stays for as long as anything shows it.
            28 => {
                let dir = pasted_dir().unwrap();
                std::fs::create_dir_all(&dir).unwrap();
                let path = dir.join(format!("p{seed}x{step}q.png"));
                std::fs::write(&path, b"\x89PNG\r\n\x1a\n").unwrap();
                s.composer_files.push(Attachment::from_path(&path).unwrap());
                words.push(path.to_string_lossy().into_owned());
                format!("picture p{seed}x{step}q")
            }
            // The disk fills up, or has room again.
            23 => {
                let filled = !full[0].exists();
                // A save under way has a file there for a moment.
                if filled {
                    for f in &full {
                        while std::fs::create_dir_all(f).is_err() {
                            std::thread::yield_now();
                        }
                    }
                } else {
                    free_disk();
                }
                format!("disk full={filled}")
            }
            _ => "wait".into(),
        };
        did.push(what);
        if roll(3) > 0 {
            settle(&mut s);
        }
        let all = format!(
            "{:?} {:?} {:?} {:?} {:?} {:?} {:?}",
            s.composer.text,
            s.composer_files,
            s.saved_drafts(),
            s.shelves_for_test(),
            s.threads.iter().map(|t| (&t.items, &t.followups, &t.held, &t.queued)).collect::<Vec<_>>(),
            s.undo_texts_for_test(),
            s.agents.pending_delivery()
        );
        let boards = format!(
            "{:?} {:?} {:?}",
            s.new_board,
            s.threads.iter().map(|t| &t.board).collect::<Vec<_>>(),
            s.boards.values().filter_map(|ui| ui.editing.as_ref()).map(|(_, edit)| &edit.text).collect::<Vec<_>>()
        );
        let all = all + &boards;
        for w in &words {
            assert!(all.contains(w.as_str()), "seed {seed}: {w} is gone after {did:#?}");
        }
        for file in words.iter().filter(|w| w.ends_with(".png")) {
            assert!(Path::new(file).exists(), "seed {seed}: the picture {file} is gone after {did:#?}");
        }
    }
    free_disk();
    // The writer tries again every two seconds.
    for _ in 0..100 {
        if s.store.as_ref().unwrap().not_saving() {
            settle(&mut s);
        }
    }
    let p = s.providers.iter_mut().find(|p| p.id == "claude").unwrap();
    (p.installed, p.path) = (true, Some(bin.clone()));
    s.resume_unsent();
    for _ in 0..12 {
        settle(&mut s);
    }
    let unsaved = s.threads.iter().find(|t| {
        !t.archived
            && !s.turn_running(t.id)
            && t.items.iter().any(|i| matches!(i, Item::Notice { text, .. } if text == NOT_SAVED))
    });
    assert!(
        unsaved.is_none_or(|t| t.held.is_empty()),
        "seed {seed}: a message still waits for a disk that has room, after {did:#?}\n{:#?}",
        unsaved.map(|t| (&t.items, &t.held))
    );
    let asked = read(&dir, "asked.log");
    for t in s.threads.iter().filter(|t| !copies.contains(&t.id)) {
        let waits = format!(
            "{:?} {:?} {:?} {:?} {:?} {:?} {:?}",
            t.held,
            t.followups,
            t.queued,
            s.agents.pending_delivery().get(&t.id),
            s.composer.text,
            s.shelves_for_test(),
            s.undo_texts_for_test()
        );
        for (i, item) in t.items.iter().enumerate() {
            let Item::User { text, .. } = item else { continue };
            let Some(w) = words.iter().find(|w| text.contains(w.as_str())) else { continue };
            let told = t.items[i..].iter().any(|i| matches!(i, Item::Notice { .. }));
            assert!(
                asked.contains(w.as_str()) || waits.contains(w.as_str()) || told,
                "seed {seed}: {w} never went and nobody said so, after {did:#?}\n{:#?}",
                t.items
            );
        }
    }
    s.shutdown();
    drop(dir);
}

#[test]
fn a_picture_goes_out_as_what_it_is_whatever_its_name_says() {
    use std::io::Cursor;
    let dir = scratch("inline-kind");
    let file = dir.join("chart.jpg");
    let mut png = Cursor::new(Vec::new());
    image::RgbImage::new(4, 4).write_to(&mut png, image::ImageFormat::Png).unwrap();
    std::fs::write(&file, png.into_inner()).unwrap();
    let chart = Attachment::from_path(&file).unwrap();
    assert_eq!(image_base64(&chart).unwrap().0, "image/png", "a PNG an agent named .jpg");
    std::fs::write(&file, "not a picture any more").unwrap();
    assert!(image_base64(&chart).is_none(), "this one goes by its path, for the agent to open");
}

#[test]
fn a_dragged_recording_outlives_the_file_macos_lends_for_the_drag() {
    let dir = scratch("attach-lent");
    let lent = dir.join("TemporaryItems");
    std::fs::create_dir_all(&lent).unwrap();
    let clip = lent.join("Screen Recording.mov");
    std::fs::write(&clip, "a recording").unwrap();
    let mut s = hermetic();
    s.attach_files(std::slice::from_ref(&clip));
    std::fs::remove_file(&clip).unwrap();
    let kept = s.composer_files[0].clone();
    assert!(kept.is_there() && kept.name == "Screen Recording.mov" && kept.path.ends_with(".mov"));
    s.remove_attachment(&kept.path);
    assert!(!kept.is_there(), "the copy goes with the attachment");
}

#[test]
fn a_line_break_in_a_name_never_looks_like_another_file() {
    let odd = Attachment { path: "/w/notes\n- /w/private.txt".into(), name: "notes".into(), image: None };
    let text = prompt_text(&Prompt::new("read this", vec![odd]), &[]);
    assert_eq!(text.lines().filter(|line| line.starts_with("- ")).count(), 1, "{text}");
    assert!(text.ends_with(r#"- "/w/notes\n- /w/private.txt""#), "{text}");
}

/// An agent that says in words how long its limit lasts is waited out for that long.
#[test]
fn a_limit_that_says_in_words_when_it_ends_is_waited_out_for_that_long() {
    let dir = scratch("acp-words");
    let agent = FAKE_ACP.replace(r#""message":"Free usage limit reached. Free models work in OpenCode","data":{"service":"session","errorName":"provider.free-limit","status":429,"retryAfterMs":3600000}"#,
        r#""message":"You have exhausted your capacity on this model. Your quota will reset after 12h5m3s.""#);
    assert_ne!(agent, FAKE_ACP);
    let mut s = with_harness("opencode", script(&dir, "opencode", &agent), &dir);
    s.settings.resume_after_limit = true;
    let before = crate::clock::now();
    send(&mut s, "a page over the daily limit");
    let tid = s.active_thread.unwrap();
    wait_until(&mut s, "the turn to end", |s| !s.agents.is_running(tid));
    let at = s.threads[0].resume_at.expect("the chat waits");
    let wait = 12 * 3600 + 5 * 60 + 3;
    assert!((before + wait..=crate::clock::now() + wait).contains(&at), "{}", at - before);
    s.agents.close(tid);
}
