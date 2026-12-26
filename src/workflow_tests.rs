//! Workflows against a stand-in agent: a shell script that speaks Claude Code's stream-json
//! protocol and logs each prompt it gets. Nothing here starts a real agent.

use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use rune::{ClipboardContent, Env, Key, Mods, Runtime};

use crate::state::{InteractionMode, Molly, Overlay, Permission};
use crate::thread::{ControlKind, Item, Prompt, Thread};
use crate::workflow::{Phase, Workflow};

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
    let dir = std::env::temp_dir().join(format!("molly-wf-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    Scratch(dir.canonicalize().unwrap())
}

/// What a prompt's words make the fixture do: `hold here` runs until stopped, `wait for NAME`
/// replies once a file called NAME appears beside the script, `fail here` ends in an error,
/// `say nothing` ends without a reply, `ask first` waits for an approval, `fail once` fails the
/// first time only. Anything else gets a numbered reply at once. `modes.log` has each prompt
/// after the permission mode it ran in.
const AGENT: &str = r#"
here="$(dirname "$0")"
echo "$@" >> "$here/args.log"
n=0
mode=""; prev=""
for a in "$@"; do [ "$prev" = "--permission-mode" ] && mode="$a"; prev="$a"; done
say() { echo '{"type":"assistant","message":{"content":[{"type":"text","text":"'"$1"'"}]},"parent_tool_use_id":null}'; }
ok() { echo '{"type":"result","subtype":"success","is_error":false,"result":"'"$1"'"}'; }
while IFS= read -r line; do
  case "$line" in
    *'"subtype":"initialize"'*)
      echo '{"type":"control_response","response":{"subtype":"success","request_id":"molly-init","response":{"commands":[],"models":[]}}}'
      continue;;
    *'"subtype":"interrupt"'*)
      echo '{"type":"result","subtype":"error_during_execution","is_error":true}'
      continue;;
    *'"subtype":"set_permission_mode"'*)
      mode=$(printf '%s' "$line" | sed -n 's/.*"mode":"\([a-zA-Z]*\)".*/\1/p')
      continue;;
    *'"type":"user"'*) ;;
    *) continue;;
  esac
  n=$((n+1))
  echo "$line" >> "$here/prompts.log"
  echo "$mode $line" >> "$here/modes.log"
  echo '{"type":"system","subtype":"init","session_id":"sess-wf"}'
  case "$line" in
    *'hold here'*)
      echo '{"type":"assistant","message":{"content":[{"type":"tool_use","id":"hold'"$n"'","name":"Bash","input":{"command":"sleep 30"}}]},"parent_tool_use_id":null}'
      continue;;
    *'wait for '*)
      key=$(printf '%s' "$line" | sed -n 's/.*wait for \([a-z0-9]*\).*/\1/p')
      while [ ! -f "$here/$key" ]; do sleep 0.02; done
      say "released $key"; ok "released $key"
      continue;;
    *'fail here'*)
      echo '{"type":"result","subtype":"error_during_execution","is_error":true,"errors":["fixture failure"]}'
      continue;;
    *'fail once'*)
      if [ ! -f "$here/failed" ]; then
        touch "$here/failed"
        echo '{"type":"result","subtype":"error_during_execution","is_error":true,"errors":["fixture failure"]}'
        continue
      fi;;
    *'say nothing'*)
      echo '{"type":"result","subtype":"success","is_error":false,"result":""}'
      continue;;
    *'ask first'*)
      echo '{"type":"control_request","request_id":"req-'"$n"'","request":{"subtype":"can_use_tool","tool_name":"Bash","input":{"command":"ls"}}}'
      IFS= read -r answer
      echo "$answer" >> "$here/answers.log"
      case "$answer" in *'"subtype":"interrupt"'*)
        echo '{"type":"result","subtype":"error_during_execution","is_error":true}'
        continue;;
      esac
      say "approved $n"; ok "approved $n"
      continue;;
  esac
  say "reply $n"
  ok "reply $n"
done
"#;

/// An ACP agent with an Ask and a Plan mode of its own. It replies to everything at once.
const ACP_AGENT: &str = r#"
here="$(dirname "$0")"
mode=default
while IFS= read -r line; do
  id=$(printf '%s' "$line" | sed -n 's/^{"id":\([0-9]*\),.*/\1/p')
  case "$line" in
    *'"method":"initialize"'*)
      echo '{"jsonrpc":"2.0","id":'$id',"result":{"protocolVersion":1,"agentCapabilities":{},"authMethods":[]}}';;
    *'"method":"session/new"'*)
      echo '{"jsonrpc":"2.0","id":'$id',"result":{"sessionId":"s-1","modes":{"currentModeId":"default","availableModes":[{"id":"default","name":"Ask"},{"id":"plan","name":"Plan"}]}}}';;
    *'"method":"session/set_mode"'*)
      mode=$(printf '%s' "$line" | sed -n 's/.*"modeId":"\([a-z]*\)".*/\1/p')
      echo '{"jsonrpc":"2.0","id":'$id',"result":{}}';;
    *'"method":"session/prompt"'*)
      echo "$line" >> "$here/prompts.log"
      echo "$mode $line" >> "$here/modes.log"
      echo '{"jsonrpc":"2.0","method":"session/update","params":{"sessionId":"s-1","update":{"sessionUpdate":"agent_message_chunk","content":{"type":"text","text":"done"}}}}'
      echo '{"jsonrpc":"2.0","id":'$id',"result":{"stopReason":"end_turn"}}';;
    *) [ -n "$id" ] && echo '{"jsonrpc":"2.0","id":'$id',"result":{}}';;
  esac
done
"#;

/// Molly with the stand-in for Claude Code and one chat, 1, that works in `dir`.
fn molly(dir: &Path) -> Molly {
    molly_with(dir, "claude", AGENT)
}

fn molly_with(dir: &Path, provider: &str, agent: &str) -> Molly {
    use std::os::unix::fs::PermissionsExt;
    let bin = dir.join(provider);
    std::fs::write(&bin, format!("#!/bin/bash\n{agent}")).unwrap();
    std::fs::set_permissions(&bin, std::fs::Permissions::from_mode(0o755)).unwrap();
    let mut s = crate::tests::hermetic();
    let p = s.providers.iter_mut().find(|p| p.id == provider).unwrap();
    p.path = Some(bin);
    p.installed = true;
    p.enabled = true;
    let mut t = Thread::new(1, "Release checks".into(), None);
    t.provider = provider.into();
    t.cwd = Some(dir.to_string_lossy().into_owned());
    s.threads.push(t);
    s.next_thread_id = 2;
    s.active_thread = Some(1);
    s
}

/// Saves a workflow through the editor, as the dialog does.
fn save(s: &mut Molly, steps: &[&str], review: bool, cadence: usize) {
    s.edit_workflow(1);
    s.workflow_editor.steps = steps.iter().map(|p| rune::TextEdit::new(*p)).collect();
    s.workflow_editor.review = review;
    s.workflow_editor.cadence = cadence;
    s.save_workflow(1);
    assert_eq!(s.workflow_editor.error, None);
}

/// The chat with the workflow. Its subtasks' chats go before it in the list.
fn chat(s: &Molly) -> &Thread {
    s.threads.iter().find(|t| t.id == 1).expect("the chat")
}

fn workflow(s: &Molly) -> &Workflow {
    chat(s).workflow.as_ref().expect("a workflow")
}

fn at(s: &Molly) -> (Phase, usize, usize) {
    let w = workflow(s);
    (w.phase, w.cursor, w.completed)
}

fn wait(s: &mut Molly, what: &str, done: impl Fn(&Molly) -> bool) {
    let deadline = Instant::now() + Duration::from_secs(20);
    loop {
        s.drain_jobs();
        s.drain_agent_events();
        // `clock::tick` does this in the app.
        s.workflows_due(0);
        if done(s) {
            return;
        }
        assert!(Instant::now() < deadline, "timed out waiting for {what}: {:?}", s.threads[0].items);
        std::thread::sleep(Duration::from_millis(5));
    }
}

/// Lets late events land, for asserting that nothing more happens.
fn settle(s: &mut Molly) {
    for _ in 0..40 {
        s.drain_jobs();
        s.drain_agent_events();
        s.workflows_due(0);
        std::thread::sleep(Duration::from_millis(5));
    }
}

/// Lets a prompt that said `wait for NAME` reply.
fn release(dir: &Path, name: &str) {
    std::fs::write(dir.join(name), "").unwrap();
}

/// How many prompts containing `text` the agent received.
fn launched(dir: &Path, text: &str) -> usize {
    std::fs::read_to_string(dir.join("prompts.log")).unwrap_or_default().lines().filter(|l| l.contains(text)).count()
}

/// The permission mode the agent was in for each prompt containing `text`.
fn modes(dir: &Path, text: &str) -> Vec<String> {
    std::fs::read_to_string(dir.join("modes.log"))
        .unwrap_or_default()
        .lines()
        .filter(|l| l.contains(text))
        .map(|l| l.split(' ').next().unwrap_or_default().to_owned())
        .collect()
}

/// The step's agent starts a subtask; its id, and the end that hears how it went.
fn delegate(
    s: &mut Molly,
    args: serde_json::Value,
) -> (usize, std::sync::mpsc::Receiver<Result<serde_json::Value, String>>) {
    let id = s.next_thread_id;
    let (call, answers) = crate::browser_agent::Call::new(1, "delegate_task", args);
    s.start_delegate(call);
    assert!(s.delegated.contains_key(&id), "the subtask started");
    (id, answers)
}

/// A message of the person's own.
fn say(s: &mut Molly, text: &str) {
    s.composer.text = text.into();
    s.send_composer();
}

/// Queues a message behind the running turn.
fn queue(s: &mut Molly, text: &str) {
    s.composer.text = text.into();
    s.submit_composer();
    assert_eq!(s.threads[0].followups.len(), 1);
}

fn notices(s: &Molly) -> Vec<&str> {
    chat(s)
        .items
        .iter()
        .filter_map(|i| if let Item::Notice { text, .. } = i { Some(text.as_str()) } else { None })
        .collect()
}

fn window(s: Molly) -> Runtime<Molly> {
    let mut rt = Runtime::new(s, crate::shell::view, (840.0, 600.0), Env::new(false, 1.0));
    rt.on_key = Some(crate::shell::on_key);
    rt.frame(0.0);
    rt
}

fn click(rt: &mut Runtime<Molly>, key: &str) {
    rt.invalidate();
    rt.frame(0.0);
    let (x, y) = rt.find(key).unwrap_or_else(|| panic!("{key} should be on screen"));
    rt.pointer_down(x, y);
    rt.pointer_up(x, y);
    rt.frame(0.0);
}

fn paste(rt: &mut Runtime<Molly>, content: ClipboardContent) {
    let clipboard = rune::clipboard::memory();
    rt.use_clipboard(&clipboard);
    clipboard.set_content(content);
    rt.update(|_, tx| tx.request_paste());
    rt.frame(0.0);
}

fn shows(rt: &mut Runtime<Molly>, text: &str) -> bool {
    rt.invalidate();
    rt.frame(0.0);
    rt.accessibility_json().to_string().contains(text)
}

fn steps(s: &Molly) -> Vec<&str> {
    s.workflow_editor.steps.iter().map(|e| e.text.as_str()).collect()
}

#[test]
fn a_schedule_due_in_a_busy_chat_waits_instead_of_stopping() {
    let dir = scratch("busy-schedule");
    let mut s = molly(&dir);
    save(&mut s, &["check the build"], true, 1);
    s.run_step(1);
    wait(&mut s, "the first run", |s| matches!(workflow(s).phase, Phase::Scheduled(_)));
    let due = s.next_workflow(0).unwrap();

    say(&mut s, "wait for go");
    wait(&mut s, "the person's turn", |_| launched(&dir, "wait for go") == 1);
    let before = s.threads[0].items.len();
    for _ in 0..3 {
        s.workflows_due(due + 60);
    }
    assert_eq!(workflow(&s).phase, Phase::Scheduled(due), "still scheduled");
    assert_eq!(s.threads[0].items.len(), before, "and nothing is said about it: {:?}", notices(&s));

    release(&dir, "go");
    wait(&mut s, "the chat to be free", |s| !s.turn_running(1));
    assert!(s.workflows_due(due + 90));
    wait(&mut s, "the late run", |s| workflow(s).completed == 2);
    assert!(s.next_workflow(0).unwrap() >= due);
    assert_eq!(launched(&dir, "check the build"), 2);
}

#[test]
fn a_run_missed_while_the_computer_slept_waits_for_it_to_wake_up() {
    use crate::clock::Local;
    let dir = scratch("slept-schedule");
    let mut s = molly(&dir);
    save(&mut s, &["check the build"], true, 1);
    s.run_step(1);
    wait(&mut s, "the first run", |s| matches!(workflow(s).phase, Phase::Scheduled(_)));
    let due = s.next_workflow(0).unwrap();
    s.resume_clock = (Some(due - 5_000), 0);

    let woke = due + 5_000;
    s.resume_tick(woke, &Local);
    assert!(!s.workflow_tick(woke), "the network isn't there yet");
    let look = s.next_workflow_look(woke);
    assert!(look > woke && look < woke + 30);
    s.resume_tick(look - 1, &Local);
    assert!(!s.workflow_tick(look - 1));
    s.resume_tick(look, &Local);
    assert!(s.workflow_tick(look));
    wait(&mut s, "the late run", |s| workflow(s).completed == 2);
}

#[test]
fn running_a_step_by_hand_in_a_busy_chat_changes_nothing() {
    let dir = scratch("busy-manual");
    let mut s = molly(&dir);
    save(&mut s, &["first", "second"], true, 0);
    s.run_step(1);
    wait(&mut s, "the review", |s| workflow(s).phase == Phase::Review);
    say(&mut s, "wait for go");
    wait(&mut s, "the person's turn", |_| launched(&dir, "wait for go") == 1);
    let before = s.threads[0].items.len();
    s.run_step(1);
    assert_eq!(at(&s), (Phase::Review, 1, 0));
    assert_eq!(s.threads[0].items.len(), before);
    assert!(s.toast.is_some(), "it says why");
    release(&dir, "go");
}

#[test]
fn saving_keeps_the_place_unless_finished_steps_changed() {
    let dir = scratch("save");
    let mut s = molly(&dir);
    save(&mut s, &["one", "two", "three"], true, 0);
    s.run_step(1);
    wait(&mut s, "the review", |s| workflow(s).phase == Phase::Review);
    s.threads[0].workflow.as_mut().unwrap().completed = 4;

    // Nothing changed, then only spaces.
    let rev = s.threads[0].rev;
    save(&mut s, &["one", "two", "three"], true, 0);
    assert_eq!(at(&s), (Phase::Review, 1, 4));
    assert_eq!(s.threads[0].rev, rev);
    save(&mut s, &["one ", "two", " three"], true, 0);
    assert_eq!(at(&s), (Phase::Review, 1, 4));
    // Later steps and settings can change without going back.
    save(&mut s, &["one", "two, better", "three", "four"], true, 1);
    let (_, cursor, completed) = at(&s);
    assert_eq!((cursor, completed), (1, 4));
    assert!(s.threads[0].rev > rev, "a real change is stored");
    assert_eq!(workflow(&s).interval, Some(3600));
    // A finished step that changed runs again.
    save(&mut s, &["one, better", "two, better"], true, 0);
    assert_eq!(at(&s), (Phase::Ready, 0, 4));
}

#[test]
fn the_editor_says_when_saving_starts_again_from_step_one() {
    let dir = scratch("restart-note");
    let mut s = molly(&dir);
    save(&mut s, &["one", "two"], true, 0);
    s.run_step(1);
    wait(&mut s, "the review", |s| workflow(s).phase == Phase::Review);
    s.edit_workflow(1);
    let mut rt = window(s);
    assert!(!shows(&mut rt, "Saving starts again from step 1."));
    click(&mut rt, "workflow-step-1");
    crate::tests::press(&mut rt, Key::Text(" more".into()), Mods::default());
    assert!(!shows(&mut rt, "Saving starts again from step 1."), "a later step can change");
    click(&mut rt, "workflow-step-0");
    crate::tests::press(&mut rt, Key::Text(" more".into()), Mods::default());
    assert!(shows(&mut rt, "Saving starts again from step 1."));
    click(&mut rt, "workflow-save");
    assert_eq!(at(&rt.state), (Phase::Ready, 0, 0));
}

#[test]
fn leaving_the_editor_keeps_what_was_typed() {
    let dir = scratch("draft");
    let mut s = molly(&dir);
    save(&mut s, &["one"], true, 0);
    s.edit_workflow(1);
    let mut rt = window(s);
    click(&mut rt, "workflow-step-0");
    crate::tests::press(&mut rt, Key::Text(" more".into()), Mods::default());
    assert!(steps(&rt.state)[0].contains("more"));
    let typed = steps(&rt.state)[0].to_owned();

    crate::tests::press(&mut rt, Key::Escape, Mods::default());
    assert_eq!(rt.state.overlay, None);
    rt.state.edit_workflow(1);
    assert_eq!(steps(&rt.state), [typed.as_str()], "Escape");
    rt.invalidate();
    rt.frame(0.0);
    rt.pointer_down(4.0, 4.0);
    rt.pointer_up(4.0, 4.0);
    rt.frame(0.0);
    assert_eq!(rt.state.overlay, None);
    // Another chat's workflow in between.
    rt.state.threads.push(Thread::new(2, "Other".into(), None));
    rt.state.edit_workflow(2);
    assert_eq!(steps(&rt.state), [""]);
    rt.state.edit_workflow(1);
    assert_eq!(steps(&rt.state), [typed.as_str()], "a click outside");
    assert_eq!(workflow(&rt.state).steps, ["one"], "nothing is saved until Save");

    // Throwing it away is its own, named choice.
    assert!(shows(&mut rt, "Discard changes"));
    click(&mut rt, "workflow-cancel");
    assert_eq!(rt.state.overlay, Some(Overlay::Workflows));
    rt.state.edit_workflow(1);
    assert_eq!(steps(&rt.state), ["one"]);
    assert!(!shows(&mut rt, "Discard changes"));
}

#[test]
fn a_failed_launch_can_be_retried_and_never_goes_out_later() {
    let dir = scratch("launch");
    let mut s = molly(&dir);
    save(&mut s, &["check the build"], true, 0);
    let bin = s.providers.iter().find(|p| p.id == "claude").unwrap().path.clone().unwrap();
    let away = dir.join("away");
    std::fs::rename(&bin, &away).unwrap();
    s.run_step(1);
    wait(&mut s, "the failure", |s| workflow(s).phase == Phase::Interrupted && !s.turn_running(1));
    std::fs::rename(&away, &bin).unwrap();

    say(&mut s, "my own message");
    wait(&mut s, "the person's turn", |s| launched(&dir, "my own message") == 1 && !s.turn_running(1));
    settle(&mut s);
    assert_eq!(launched(&dir, "check the build"), 0, "the step waits for Retry");
    s.run_step(1);
    wait(&mut s, "the retry", |s| workflow(s).phase == Phase::Complete);
    assert_eq!(launched(&dir, "check the build"), 1);
}

#[test]
fn automatic_steps_go_on_after_a_queued_message() {
    let dir = scratch("queued");
    let mut s = molly(&dir);
    save(&mut s, &["wait for go", "second"], false, 0);
    s.run_step(1);
    wait(&mut s, "the first step", |_| launched(&dir, "wait for go") == 1);
    queue(&mut s, "my own message");
    release(&dir, "go");
    wait(&mut s, "every step", |s| workflow(s).phase == Phase::Complete);
    let log = std::fs::read_to_string(dir.join("prompts.log")).unwrap();
    assert!(log.find("my own message").unwrap() < log.find("second").unwrap(), "the queued message goes first");
}

#[test]
fn stopping_a_queued_message_also_stops_automatic_steps() {
    let dir = scratch("queued-stop");
    let mut s = molly(&dir);
    save(&mut s, &["wait for go", "second"], false, 0);
    s.run_step(1);
    wait(&mut s, "the first step", |_| launched(&dir, "wait for go") == 1);
    queue(&mut s, "hold here");
    release(&dir, "go");
    wait(&mut s, "the queued message", |_| launched(&dir, "hold here") == 1);
    s.stop_turn(1);
    wait(&mut s, "the stop", |s| !s.turn_running(1));
    settle(&mut s);
    assert_eq!(launched(&dir, "second"), 0);
    assert_eq!(at(&s), (Phase::Interrupted, 1, 0));
}

#[test]
fn a_chat_without_an_agent_yet_runs_every_step() {
    let dir = scratch("no-agent");
    let mut s = molly(&dir);
    s.threads[0].provider = String::new();
    save(&mut s, &["first", "second"], false, 0);
    s.run_step(1);
    wait(&mut s, "every step", |s| workflow(s).phase == Phase::Complete);
    assert_eq!((launched(&dir, "first"), launched(&dir, "second")), (1, 1));
}

#[test]
fn a_chat_whose_worktree_isnt_there_yet_makes_it_first() {
    let dir = scratch("worktree");
    for parked in [true, false] {
        let mut s = molly(&dir);
        s.defer_jobs();
        let t = &mut s.threads[0];
        t.cwd = parked.then(|| dir.join("gone").to_string_lossy().into_owned());
        t.worktree_branch = parked.then(|| "molly/x".to_owned());
        t.worktree_parked = parked;
        t.worktree_pending = !parked;
        save(&mut s, &["first"], true, 0);
        s.run_step(1);
        assert_eq!(workflow(&s).phase, Phase::Running, "{:?}", notices(&s));
        assert_eq!(s.threads[0].held.len(), 1);
        assert!(s.threads[0].preparing.is_some());
    }
}

#[test]
fn pasting_a_prompt_with_line_breaks_keeps_them() {
    let dir = scratch("paste");
    let mut s = molly(&dir);
    s.edit_workflow(1);
    let mut rt = window(s);
    click(&mut rt, "workflow-step-0");
    paste(&mut rt, ClipboardContent::new("Check these:\n- tests\n- docs"));
    rt.frame(0.0);
    assert_eq!(steps(&rt.state), ["Check these:\n- tests\n- docs"]);
    // Return adds a line; it doesn't save or close.
    crate::tests::press(&mut rt, Key::Enter, Mods::default());
    crate::tests::press(&mut rt, Key::Text("- types".into()), Mods::default());
    crate::tests::snap_window(&mut rt, "workflow-multiline");
    click(&mut rt, "workflow-save");
    assert_eq!(workflow(&rt.state).steps, ["Check these:\n- tests\n- docs\n- types"]);
    let mut s = rt.state;
    s.run_step(1);
    wait(&mut s, "the step", |s| workflow(s).phase == Phase::Complete);
}

#[test]
fn two_fast_clicks_on_remove_take_out_one_step() {
    let dir = scratch("remove");
    let mut s = molly(&dir);
    save(&mut s, &["one", "two", "three"], true, 0);
    s.edit_workflow(1);
    let mut rt = window(s);
    let (x, y) = rt.find("workflow-remove-2").unwrap();
    for _ in 0..2 {
        rt.pointer_down(x, y);
        rt.pointer_up(x, y);
    }
    rt.frame(0.0);
    assert_eq!(steps(&rt.state), ["one", "two"]);
}

#[test]
fn steps_can_be_reordered_and_each_control_names_its_step() {
    let dir = scratch("reorder");
    let mut s = molly(&dir);
    save(&mut s, &["one", "two", "three"], true, 0);
    s.edit_workflow(1);
    let mut rt = window(s);
    for label in ["Remove step 1", "Remove step 3", "Move step 2 up"] {
        assert!(shows(&mut rt, label), "{label}");
    }
    click(&mut rt, "workflow-up-2");
    assert_eq!(steps(&rt.state), ["one", "three", "two"]);
    rt.frame(0.0);
    rt.update(|_, tx| assert_eq!(tx.focused(), Some("workflow-up-1"), "focus follows the step"));
    click(&mut rt, "workflow-remove-2");
    rt.frame(0.0);
    rt.update(|_, tx| assert!(tx.focus_within("workflow-step-1"), "{:?}", tx.focused()));
}

#[test]
fn a_paused_workflow_says_why_and_what_retry_does() {
    for (step, why) in [("fail here", "fixture failure. Retry"), ("say nothing", "The agent didn’t reply.")] {
        let dir = scratch(&step.replace(' ', "-"));
        let mut s = molly(&dir);
        save(&mut s, &["first", step], false, 0);
        s.run_step(1);
        wait(&mut s, "the pause", |s| workflow(s).phase == Phase::Interrupted);
        s.overlay = Some(Overlay::Workflows);
        let mut rt = window(s);
        assert!(shows(&mut rt, why), "{why}");
        assert!(shows(&mut rt, "Retry sends step 2 again."));
        crate::tests::snap_window(&mut rt, &format!("workflow-paused-{}", step.replace(' ', "-")));
    }
}

#[test]
fn an_overdue_schedule_never_shows_a_past_time() {
    let dir = scratch("overdue");
    let mut s = molly(&dir);
    save(&mut s, &["first"], true, 1);
    s.threads[0].workflow.as_mut().unwrap().phase = Phase::Scheduled(1000);
    s.threads[0].held.push(Prompt::new("waiting", vec![]));
    s.overlay = Some(Overlay::Workflows);
    let mut rt = window(s);
    assert!(shows(&mut rt, "Due now"));
    assert!(!shows(&mut rt, "Next run"));
}

#[test]
fn steps_do_the_work_while_the_composer_is_in_plan_mode() {
    for permission in [Permission::Supervised, Permission::FullAccess] {
        let dir = scratch(if permission == Permission::Supervised { "plan" } else { "plan-full" });
        let mut s = molly(&dir);
        s.mode = InteractionMode::Plan;
        s.permission = permission;
        // The running session is already in plan mode.
        say(&mut s, "my own message");
        wait(&mut s, "the person's turn", |s| launched(&dir, "my own message") == 1 && !s.turn_running(1));
        save(&mut s, &["wait for go", "second"], false, 0);
        s.run_step(1);
        wait(&mut s, "the first step", |_| launched(&dir, "wait for go") == 1);
        delegate(&mut s, serde_json::json!({ "mode": "async", "prompt": "a subtask" }));
        delegate(&mut s, serde_json::json!({ "mode": "async", "prompt": "a planned one", "plan": true }));
        release(&dir, "go");
        wait(&mut s, "every step", |s| workflow(s).phase == Phase::Complete);
        assert_eq!((s.mode, s.permission), (InteractionMode::Plan, permission), "the composer is left alone");
        say(&mut s, "the next message");
        wait(&mut s, "the person's next turn", |s| launched(&dir, "the next message") == 1 && !s.turn_running(1));

        assert_eq!(modes(&dir, "my own message"), ["plan"]);
        assert_eq!(modes(&dir, "wait for go"), ["manual"], "supervised, whatever the composer says");
        assert_eq!(modes(&dir, "second"), ["manual"]);
        assert_eq!(modes(&dir, "a subtask"), ["manual"]);
        assert_eq!(modes(&dir, "a planned one"), ["plan"], "a subtask the agent asked to plan still does");
        assert_eq!(modes(&dir, "the next message"), ["plan"]);
    }
}

#[test]
fn steps_leave_an_agents_own_plan_mode_and_put_it_back() {
    let dir = scratch("plan-acp");
    let mut s = molly_with(&dir, "antigravity", ACP_AGENT);
    s.mode = InteractionMode::Plan;
    let mode = |s: &Molly| chat(s).control(ControlKind::Mode).map(|m| m.current.clone());
    save(&mut s, &["step one", "step two"], false, 0);
    // A new session: the person's Plan holds for the messages after the step.
    s.run_step(1);
    wait(&mut s, "every step", |s| workflow(s).phase == Phase::Complete && !s.turn_running(1));
    assert_eq!(mode(&s).as_deref(), Some("plan"));
    say(&mut s, "my own message");
    wait(&mut s, "the person's turn", |s| launched(&dir, "my own message") == 1 && !s.turn_running(1));
    // A session already in plan mode.
    s.run_step(1);
    wait(&mut s, "every step again", |s| workflow(s).completed == 2 && !s.turn_running(1));
    assert_eq!(mode(&s).as_deref(), Some("plan"));
    // Another mode the person picked stays.
    s.set_agent_control(1, "__mode", "default");
    s.run_step(1);
    wait(&mut s, "the last run", |s| workflow(s).completed == 3 && !s.turn_running(1));
    assert_eq!(mode(&s).as_deref(), Some("default"));

    assert_eq!(modes(&dir, "step one"), ["default", "default", "default"]);
    assert_eq!(modes(&dir, "step two"), ["default", "default", "default"]);
    assert_eq!(modes(&dir, "my own message"), ["plan"]);
}

#[test]
fn a_replaced_subtask_lets_the_workflow_go_on() {
    let dir = scratch("replaced");
    let mut s = molly(&dir);
    save(&mut s, &["wait for go", "second"], false, 0);
    s.run_step(1);
    wait(&mut s, "the first step", |_| launched(&dir, "wait for go") == 1);
    let (failed, answers) = delegate(&mut s, serde_json::json!({ "prompt": "Check the docs, fail once" }));
    wait(&mut s, "the failure", |s| !s.delegated.contains_key(&failed));
    let told = answers.try_recv().unwrap().unwrap_err();
    assert!(told.contains("fixture failure") && told.contains("call delegate_task again"), "{told}");
    delegate(
        &mut s,
        serde_json::json!({ "mode": "async", "prompt": "The last try failed. Check the docs, fail once." }),
    );
    release(&dir, "go");
    wait(&mut s, "every step", |s| workflow(s).phase == Phase::Complete);
    assert_eq!(launched(&dir, "second"), 1);
}

#[test]
fn a_failed_subtask_nothing_replaced_pauses_the_workflow() {
    for (name, later) in [("alone", None), ("other-task", Some("Read the tests"))] {
        let dir = scratch(name);
        let mut s = molly(&dir);
        save(&mut s, &["wait for go", "second"], false, 0);
        s.run_step(1);
        wait(&mut s, "the first step", |_| launched(&dir, "wait for go") == 1);
        let (failed, _answers) = delegate(&mut s, serde_json::json!({ "prompt": "Check the docs, fail once" }));
        wait(&mut s, "the failure", |s| !s.delegated.contains_key(&failed));
        if let Some(prompt) = later {
            let (other, _answers) = delegate(&mut s, serde_json::json!({ "prompt": prompt }));
            wait(&mut s, "the other task", |s| !s.delegated.contains_key(&other));
        }
        release(&dir, "go");
        wait(&mut s, "the pause", |s| workflow(s).phase == Phase::Interrupted);
        settle(&mut s);
        assert_eq!(launched(&dir, "second"), 0, "{name}");
        assert!(notices(&s).iter().any(|n| n.contains("didn’t finish its part")), "{:?}", notices(&s));
    }
}

#[test]
fn a_twin_that_was_already_running_replaces_nothing() {
    let dir = scratch("twin");
    let mut s = molly(&dir);
    save(&mut s, &["wait for go", "second"], false, 0);
    s.run_step(1);
    wait(&mut s, "the first step", |_| launched(&dir, "wait for go") == 1);
    let task = serde_json::json!({ "mode": "async", "prompt": "Check the docs, fail once" });
    let (one, _answers) = delegate(&mut s, task.clone());
    let (two, _answers) = delegate(&mut s, task);
    wait(&mut s, "both subtasks", |s| !s.delegated.contains_key(&one) && !s.delegated.contains_key(&two));
    assert!(workflow(&s).replaced.is_empty());
    release(&dir, "go");
    wait(&mut s, "the pause", |s| workflow(s).phase == Phase::Interrupted);
    settle(&mut s);
    assert_eq!(launched(&dir, "second"), 0);
}

#[test]
fn a_subtask_the_person_stopped_pauses_even_if_the_agent_starts_it_again() {
    let dir = scratch("stopped-subtask");
    let mut s = molly(&dir);
    save(&mut s, &["wait for go", "last"], false, 0);
    s.run_step(1);
    wait(&mut s, "the first step", |_| launched(&dir, "wait for go") == 1);
    let task = serde_json::json!({ "mode": "async", "prompt": "Check the docs, wait for more" });
    let (stopped, _answers) = delegate(&mut s, task.clone());
    wait(&mut s, "the subtask", |_| launched(&dir, "wait for more") == 1);
    // The second press ends the agent, which isn't listening.
    s.stop_turn(stopped);
    s.stop_turn(stopped);
    wait(&mut s, "the stop", |s| !s.delegated.contains_key(&stopped));
    let (again, _answers) = delegate(&mut s, task);
    release(&dir, "more");
    wait(&mut s, "the second try", |s| !s.delegated.contains_key(&again));
    release(&dir, "go");
    wait(&mut s, "the pause", |s| workflow(s).phase == Phase::Interrupted);
    settle(&mut s);
    assert_eq!(launched(&dir, "last"), 0);
}

#[test]
fn long_lists_build_only_the_rows_near_the_screen() {
    let dir = scratch("long-lists");
    let mut s = molly(&dir);
    save(&mut s, &["one"], true, 0);
    for id in 2..=1000 {
        let mut t = Thread::new(id, format!("Chat {id}"), None);
        t.workflow = Some(Workflow { steps: vec!["one".into()], ..Default::default() });
        s.threads.push(t);
    }
    s.overlay = Some(Overlay::Workflows);
    let mut rt = window(s);
    assert!(rt.find("wf-summary-1").is_some());
    assert!(rt.find("wf-summary-900").is_none(), "far rows aren't built");
    click(&mut rt, "wf-summary-1");
    assert!(rt.find("wf-steps-1").is_some(), "a row still opens");

    rt.state.edit_workflow(1);
    rt.state.workflow_editor.steps = (0..200).map(|n| rune::TextEdit::new(format!("step {n}"))).collect();
    rt.invalidate();
    rt.frame(0.0);
    assert!(rt.find("workflow-step-0").is_some());
    assert!(rt.find("workflow-step-150").is_none(), "far steps aren't built");
    click(&mut rt, "workflow-add");
    for _ in 0..20 {
        rt.frame(0.016);
    }
    rt.update(|_, tx| assert!(tx.focus_within("workflow-step-200"), "{:?}", tx.focused()));
}

/// Molly set to resume after limits, with an agent whose first prompt meets one.
fn limited_once(dir: &Path) -> Molly {
    let agent = ACP_AGENT.replace(
        r#"      echo "$line" >> "$here/prompts.log""#,
        r#"      echo "$line" >> "$here/prompts.log"
      if [ ! -e "$here/limited" ]; then touch "$here/limited"; sleep 0.3
        echo '{"jsonrpc":"2.0","id":'$id',"error":{"code":-32603,"message":"Usage limit reached","data":{"retryAfterMs":3600000}}}'; continue; fi"#,
    );
    let mut s = molly_with(dir, "opencode", &agent);
    s.settings.resume_after_limit = true;
    s
}

/// Waits for the limit, then for its reset.
fn sit_out_the_limit(s: &mut Molly) {
    wait(s, "the limit", |s| chat(s).resume_at.is_some() && !s.turn_running(1));
    let reset = chat(s).resume_at.unwrap();
    assert!(!s.resume_due(reset, &crate::clock::Local));
    assert!(s.resume_due(reset + 30, &crate::clock::Local));
}

/// A step cut short by a usage limit runs again at the reset, and the workflow goes on from it.
#[test]
fn a_step_stopped_by_a_usage_limit_runs_again_at_the_reset() {
    let dir = scratch("limit");
    let mut s = limited_once(&dir);
    save(&mut s, &["check", "report"], false, 0);
    s.run_step(1);
    sit_out_the_limit(&mut s);
    wait(&mut s, "both steps", |s| workflow(s).phase == Phase::Complete);
    assert_eq!((launched(&dir, "check"), launched(&dir, "report")), (2, 1));
    s.agents.close(1);
}

/// One that had already done something goes on from there: a command it ran never runs twice.
#[test]
fn a_step_that_had_begun_goes_on_after_a_usage_limit() {
    let dir = scratch("limit-begun");
    let agent = ACP_AGENT.replace(
        r#"      echo "$line" >> "$here/prompts.log""#,
        r#"      echo "$line" >> "$here/prompts.log"
      case "$line" in *check*)
        echo "ran" >> "$here/command.log"
        echo '{"jsonrpc":"2.0","method":"session/update","params":{"sessionId":"s-1","update":{"sessionUpdate":"tool_call","toolCallId":"t1","title":"git push","kind":"execute","status":"completed"}}}'
        echo '{"jsonrpc":"2.0","id":'$id',"error":{"code":-32603,"message":"Usage limit reached","data":{"retryAfterMs":3600000}}}'; continue;; esac"#,
    );
    let mut s = molly_with(&dir, "opencode", &agent);
    s.settings.resume_after_limit = true;
    save(&mut s, &["check", "report"], false, 0);
    s.run_step(1);
    sit_out_the_limit(&mut s);
    wait(&mut s, "both steps", |s| workflow(s).phase == Phase::Complete);
    let ran = std::fs::read_to_string(dir.join("command.log")).unwrap().lines().count();
    assert_eq!((ran, launched(&dir, crate::limits::FOLLOW_UP), launched(&dir, "report")), (1, 1, 1));
    let said: Vec<&str> = chat(&s)
        .items
        .iter()
        .filter_map(|i| match i {
            Item::User { text, .. } => Some(text.as_str()),
            _ => None,
        })
        .collect();
    assert_eq!(said, ["check", "report"], "going on is no message of the person's");
    s.agents.close(1);
}

/// However often it is tried with no connection, a step stands in the chat once, and what it
/// had done happens once.
#[test]
fn a_step_cut_off_by_the_connection_is_waited_out_and_goes_on() {
    for begun in [true, false] {
        let dir = scratch("offline-step");
        std::fs::write(dir.join("offline"), "").unwrap();
        if begun {
            std::fs::write(dir.join("begun"), "").unwrap();
        }
        let agent = ACP_AGENT.replace(
            r#"      echo "$line" >> "$here/prompts.log""#,
            r#"      echo "$line" >> "$here/prompts.log"
      if [ -e "$here/begun" ]; then rm "$here/begun"; echo "ran" >> "$here/command.log"
        echo '{"jsonrpc":"2.0","method":"session/update","params":{"sessionId":"s-1","update":{"sessionUpdate":"tool_call","toolCallId":"t1","title":"git push","kind":"execute","status":"completed"}}}'; fi
      if [ -e "$here/offline" ]; then
        echo '{"jsonrpc":"2.0","id":'$id',"error":{"code":-32603,"message":"Internal error: connection reset by peer"}}'; continue; fi"#,
        );
        let mut s = molly_with(&dir, "opencode", &agent);
        save(&mut s, &["check", "report"], false, 0);
        s.run_step(1);
        let waits = |s: &Molly| !s.agents.is_running(1) && chat(s).reconnect.as_ref().is_some_and(|w| w.waits());
        for _ in 0..3 {
            wait(&mut s, "the wait", waits);
            let at = s.next_reconnect().unwrap();
            assert!(s.reconnect_due(at, false));
        }
        wait(&mut s, "the wait", waits);
        std::fs::remove_file(dir.join("offline")).unwrap();
        let at = s.next_reconnect().unwrap();
        assert!(s.reconnect_due(at, false));
        wait(&mut s, "both steps", |s| workflow(s).phase == Phase::Complete);
        let said: Vec<&str> = chat(&s)
            .items
            .iter()
            .filter_map(|i| match i {
                Item::User { text, .. } => Some(text.as_str()),
                _ => None,
            })
            .collect();
        assert_eq!(said, ["check", "report"]);
        assert_eq!(
            chat(&s).items.iter().filter(|i| matches!(i, Item::Notice { .. })).count(),
            1,
            "one notice, however many tries"
        );
        let follow_ups = launched(&dir, crate::limits::FOLLOW_UP);
        assert_eq!((dir.join("command.log").exists(), follow_ups), if begun { (true, 4) } else { (false, 0) });
        s.agents.close(1);
    }
}

/// What was queued behind the stopped turn follows the resumed one, each message once.
#[test]
fn the_queue_moves_again_after_a_limit_resets() {
    let dir = scratch("limit-queue");
    let mut s = limited_once(&dir);
    say(&mut s, "first ask");
    queue(&mut s, "second ask");
    wait(&mut s, "the limit", |s| chat(s).resume_at.is_some() && !s.turn_running(1));
    settle(&mut s);
    assert_eq!((chat(&s).followups.len(), launched(&dir, "second ask")), (1, 0), "the queue waits too");
    sit_out_the_limit(&mut s);
    wait(&mut s, "both answers", |s| chat(s).followups.is_empty() && !s.turn_running(1));
    settle(&mut s);
    assert_eq!((launched(&dir, "first ask"), launched(&dir, "second ask")), (2, 1));
    s.agents.close(1);
}

fn thread(s: &Molly, id: usize) -> &Thread {
    s.threads.iter().find(|t| t.id == id).expect("the chat")
}

/// Runs the watchdog a minute at a time, as `poll` does, for this many minutes.
fn watch_for(s: &mut Molly, minutes: u64) {
    let start = Instant::now();
    for minute in 0..=minutes {
        s.watch_agents(start + Duration::from_secs(60 * minute));
        s.drain_agent_events();
    }
}

/// A chat that waits for another one says nothing itself, however long that one takes.
#[test]
fn a_chat_that_waits_for_another_one_isnt_ended_for_being_quiet() {
    let dir = scratch("quiet-parent");
    let mut s = molly(&dir);
    say(&mut s, "hold here");
    wait(&mut s, "the call that waits", |s| chat(s).tool("hold1").is_some());
    let (child, answers) = delegate(&mut s, serde_json::json!({ "prompt": "ask first" }));
    wait(&mut s, "the other chat's question", |s| thread(s, child).has_pending_approval());
    watch_for(&mut s, 40);
    assert!(s.turn_running(1), "it was ended while it waited: {:?}", notices(&s));
    s.answer_approval(child, "req-1", "allow");
    wait(&mut s, "the answer", |s| !s.delegated.contains_key(&child));
    assert_eq!(answers.try_recv().unwrap().unwrap()["text"], "approved 1");
    s.agents.close(1);
}

/// An answer to an earlier question never stands in for one that didn't come.
#[test]
fn a_task_asked_again_never_answers_with_what_it_said_before() {
    let dir = scratch("old-answer");
    let mut s = molly(&dir);
    let (child, answers) = delegate(&mut s, serde_json::json!({ "prompt": "Check the docs" }));
    wait(&mut s, "the first answer", |s| !s.turn_running(child));
    assert_eq!(answers.try_recv().unwrap().unwrap()["text"], "reply 1");
    s.deliver_chat_message(1, child, "Now fix them, and say nothing".into(), Vec::new()).unwrap();
    let args = serde_json::json!({ "taskId": child });
    let (call, answers) = crate::browser_agent::Call::new(1, "task_wait", args);
    s.start_delegate(call);
    wait(&mut s, "the second turn", |s| !s.turn_running(child));
    let told = answers.try_recv().unwrap();
    assert!(told.as_ref().map_or(true, |r| r["text"] != "reply 1"), "an old answer came back as the new one: {told:?}");
}

/// Asked again and then cut short, a task never passes its first answer off as the new one.
#[test]
fn a_task_that_failed_when_asked_again_says_so() {
    let dir = scratch("failed-again");
    let mut s = molly(&dir);
    let (child, _answers) = delegate(&mut s, serde_json::json!({ "prompt": "Check the docs" }));
    wait(&mut s, "the first answer", |s| !s.turn_running(child));
    s.deliver_chat_message(1, child, "Now fix them, fail here".into(), Vec::new()).unwrap();
    wait(&mut s, "the failure", |s| !s.turn_running(child) && launched(&dir, "fail here") == 1);
    for tool in ["task_wait", "task_status"] {
        let (call, answers) = crate::browser_agent::Call::new(1, tool, serde_json::json!({ "taskId": child }));
        s.start_delegate(call);
        let told = answers.try_recv().unwrap();
        let said = format!("{told:?}");
        assert!(told.is_err() || said.contains("fixture failure"), "{tool} hides that it failed: {said}");
    }
}

/// Another agent that takes the chat over halfway has never heard of the tasks it started.
#[test]
fn an_agent_that_takes_over_hears_which_tasks_are_running() {
    let dir = scratch("takes-over");
    let mut s = molly(&dir);
    let other = molly_with(&dir, "antigravity", ACP_AGENT);
    let agent = other.providers.into_iter().find(|p| p.id == "antigravity").unwrap();
    *s.providers.iter_mut().find(|p| p.id == "antigravity").unwrap() = agent;
    say(&mut s, "wait for go");
    wait(&mut s, "the turn", |_| launched(&dir, "wait for go") == 1);
    let t = s.threads.iter_mut().find(|t| t.id == 1).unwrap();
    t.push(Item::Tool {
        id: "d1".into(),
        name: "mcp__molly__delegate_task".into(),
        summary: String::new(),
        state: crate::thread::ToolState::Running,
        output: String::new(),
        diffs: vec![],
        steps: vec![],
    });
    let (child, _answers) = delegate(&mut s, serde_json::json!({ "prompt": "wait for child" }));
    wait(&mut s, "the task", |_| launched(&dir, "wait for child") == 1);
    // The agent dies.
    // SAFETY: the process group is the stand-in this test started.
    unsafe { libc::killpg(s.agents.pid(1).unwrap() as i32, libc::SIGKILL) };
    wait(&mut s, "the crash", |s| !s.turn_running(1));
    assert!(s.turn_running(child));
    s.switch_agent(1, "antigravity", None);
    say(&mut s, "carry on please");
    wait(&mut s, "the new agent", |_| launched(&dir, "carry on please") == 1);
    let prompts = std::fs::read_to_string(dir.join("prompts.log")).unwrap();
    let sent = prompts.lines().find(|l| l.contains("carry on please")).unwrap();
    assert!(sent.contains(&format!("taskId {child}")), "{sent}");
}

/// An agent has a moment to end its turn after Stop. What it still asks for never starts.
#[test]
fn nothing_new_starts_from_a_chat_that_is_being_stopped() {
    let dir = scratch("stopping");
    let mut s = molly(&dir);
    say(&mut s, "wait for go");
    wait(&mut s, "the turn", |_| launched(&dir, "wait for go") == 1);
    let (child, _answers) = delegate(&mut s, serde_json::json!({ "prompt": "Check the docs" }));
    wait(&mut s, "its answer", |s| !s.turn_running(child));
    s.stop_chat(1);
    assert!(s.turn_running(1), "it hasn't ended its turn yet");
    let args = serde_json::json!({ "mode": "async", "prompt": "wait for more" });
    let (call, answers) = crate::browser_agent::Call::new(1, "delegate_task", args);
    s.start_delegate(call);
    assert!(answers.try_recv().unwrap().is_err(), "a new chat started");
    let sent = s.deliver_chat_message(1, child, "Now fix them, wait for more".into(), Vec::new());
    assert!(sent.is_err() && !s.turn_running(child), "the other chat went on: {sent:?}");
    release(&dir, "go");
}

/// A task that did its part has done it, also when its chat is deleted afterwards.
#[test]
fn deleting_a_finished_tasks_chat_never_pauses_the_workflow() {
    let dir = scratch("deleted-done");
    let mut s = molly(&dir);
    save(&mut s, &["wait for go", "second"], false, 0);
    s.run_step(1);
    wait(&mut s, "the first step", |_| launched(&dir, "wait for go") == 1);
    let (child, _answers) = delegate(&mut s, serde_json::json!({ "prompt": "Check the docs" }));
    wait(&mut s, "its answer", |s| !s.turn_running(child));
    s.delete_thread(child);
    release(&dir, "go");
    wait(&mut s, "the end", |s| matches!(workflow(s).phase, Phase::Complete | Phase::Interrupted));
    assert_eq!(workflow(&s).phase, Phase::Complete, "{:?}", notices(&s));
}

/// One deleted before it was done hasn't, and the chat that waits for it hears so at once.
#[test]
fn deleting_a_task_at_work_tells_the_chat_that_waits() {
    let dir = scratch("deleted-working");
    let mut s = molly(&dir);
    let (child, answers) = delegate(&mut s, serde_json::json!({ "prompt": "hold here" }));
    let (other, _answers) = delegate(&mut s, serde_json::json!({ "prompt": "wait for other" }));
    wait(&mut s, "both", |s| thread(s, child).tool("hold1").is_some() && launched(&dir, "wait for other") == 1);
    s.delete_thread(child);
    assert!(answers.try_recv().unwrap().unwrap_err().contains("deleted"));
    release(&dir, "other");
    wait(&mut s, "the other one", |s| !s.turn_running(other));
    assert!(matches!(thread(&s, other).delegate_result, Some(Ok(_))));
}

/// The chat's turn is over, so it won't bring the answer back. The person has to hear of it.
#[test]
fn a_task_that_outlives_the_turn_that_waited_for_it_says_when_its_done() {
    let dir = scratch("outlives");
    let mut s = molly(&dir);
    say(&mut s, "wait for go");
    wait(&mut s, "the turn", |_| launched(&dir, "wait for go") == 1);
    let (child, _answers) = delegate(&mut s, serde_json::json!({ "prompt": "wait for child" }));
    wait(&mut s, "the task", |_| launched(&dir, "wait for child") == 1);
    s.active_thread = None;
    // Its agent gave up waiting: it crashed, or was told to ask again and ended its turn.
    release(&dir, "go");
    wait(&mut s, "the end of the turn", |s| !s.turn_running(1));
    s.toast = None;
    release(&dir, "child");
    wait(&mut s, "the task's answer", |s| !s.turn_running(child));
    let told = s.toast.as_ref().map(|t| t.message.clone());
    assert!(thread(&s, child).unread, "it's marked as read, and nobody has seen it");
    assert!(told.is_some_and(|m| m.contains("is ready")), "nobody was told");
}

/// An agent that went quiet wasn't stopped by anyone, so its task can be given out again.
#[test]
fn a_task_whose_agent_goes_quiet_can_be_replaced() {
    let dir = scratch("quiet-task");
    let mut s = molly(&dir);
    save(&mut s, &["ask first", "last"], false, 0);
    s.run_step(1);
    wait(&mut s, "the step", |s| chat(s).has_pending_approval());
    let (child, answers) = delegate(&mut s, serde_json::json!({ "prompt": "hold here" }));
    wait(&mut s, "the task", |s| thread(s, child).tool("hold1").is_some());
    watch_for(&mut s, 40);
    assert!(!s.turn_running(child));
    let told = answers.try_recv().unwrap().unwrap_err();
    assert!(told.contains("stopped responding"), "{told}");
    assert!(told.contains("call delegate_task again"), "{told}");
    assert_eq!(s.replaced_subtask(1, "hold here"), Some(child));
}

/// Archives or deletes the first chat.
fn put_away(s: &mut Molly, how: &str) {
    if how == "archive" { s.archive_chats(&[1]) } else { s.delete_thread(1) }
}

fn own(child: usize, text: &str) -> crate::drafts::Draft {
    crate::drafts::Draft { thread: Some(child), text: text.into(), ..Default::default() }
}

fn stops(s: &Molly, id: usize) -> usize {
    thread(s, id).items.iter().filter(|i| matches!(i, Item::Notice { text, .. } if text == "Stopped")).count()
}

/// Nobody reads the answer any more. What's written there next goes at once, and not into a turn
/// that is still stopping.
#[test]
fn putting_a_chat_away_ends_the_agents_nobody_has_spoken_to() {
    for how in ["archive", "delete"] {
        for at in ["work", "setup"] {
            let dir = scratch(&format!("ends-{how}-{at}"));
            let mut s = molly(&dir);
            say(&mut s, "wait for parent");
            wait(&mut s, "the turn", |_| launched(&dir, "wait for parent") == 1);
            let (done, _answers) = delegate(&mut s, serde_json::json!({ "prompt": "Check the docs" }));
            wait(&mut s, "its answer", |s| !s.turn_running(done));
            let (child, answers) = delegate(&mut s, serde_json::json!({ "prompt": "wait for child" }));
            if at == "work" {
                wait(&mut s, "the task", |_| launched(&dir, "wait for child") == 1);
            } else {
                // As it is while Molly makes its copy or saves its files.
                s.agents.close(child);
                let t = s.threads.iter_mut().find(|t| t.id == child).unwrap();
                t.preparing = Some("Making its own copy".into());
                t.held.push(crate::thread::Prompt::new("wait for child", Vec::new()));
            }
            put_away(&mut s, how);
            assert!(!s.turn_running(child), "{how} at {at}: it still works");
            assert_eq!((stops(&s, child), stops(&s, done)), (1, 0), "{how} at {at}");
            assert!(answers.try_recv().unwrap().is_err() && !s.delegated.contains_key(&child));
            s.send_to_chat(child, "my own words".into(), Vec::new(), Vec::new());
            wait(&mut s, "the person's answer", |s| !s.turn_running(child));
            assert_eq!((launched(&dir, "my own words"), stops(&s, child)), (1, 1), "{how} at {at}");
        }
    }
}

/// Whatever the person or the first chat has said there since, the turn goes on and every word of
/// it gets through.
#[test]
fn putting_a_chat_away_leaves_the_agents_somebody_has_spoken_to() {
    for how in ["archive", "delete"] {
        for said in ["into", "behind", "compact", "after", "compact after", "follow-up", "follow-up, then behind"] {
            let dir = scratch(&format!("leaves-{how}-{}", said.replace([' ', ','], "-")));
            let agent = AGENT.replace(
                "    *'fail here'*)",
                "    *'/compact'*) while [ ! -f \"$here/child\" ]; do sleep 0.02; done; ok done; continue;;\n    *'fail here'*)",
            );
            assert_ne!(agent, AGENT);
            let mut s = molly_with(&dir, "claude", &agent);
            let first = matches!(said, "into" | "behind" | "compact");
            let prompt = if first { "wait for child" } else { "Check the docs" };
            let (child, _answers) = delegate(&mut s, serde_json::json!({ "prompt": prompt }));
            wait(&mut s, "the task", |s| launched(&dir, prompt) == 1 && (first || !s.turn_running(child)));
            match said {
                "into" => {
                    s.enqueue_draft(child, own(child, "my own words"));
                    s.send_followup(child, 0);
                }
                "behind" => s.enqueue_draft(child, own(child, "my own words")),
                "after" => s.send_to_chat(child, "my own words, wait for child".into(), Vec::new(), Vec::new()),
                "compact" | "compact after" => s.compact_thread(child),
                _ => {
                    s.deliver_chat_message(1, child, "Go on, wait for child".into(), Vec::new()).unwrap();
                    wait(&mut s, "the follow-up", |_| launched(&dir, "Go on") == 1);
                    if said.ends_with("behind") {
                        s.enqueue_draft(child, own(child, "my own words"));
                    }
                }
            }
            put_away(&mut s, how);
            assert!(s.turn_running(child) && !thread(&s, child).stopping, "{how}, {said}: stopped");
            // Written just after, it isn't held back either.
            let late = !first && !said.contains("after") && !said.ends_with("behind");
            if late {
                s.enqueue_draft(child, own(child, "my own words"));
            }
            release(&dir, "child");
            let words = !said.starts_with("compact");
            wait(&mut s, "everything", |s| {
                !s.turn_running(child) && launched(&dir, if words { "my own words" } else { "/compact" }) == 1
            });
            settle(&mut s);
            assert_eq!((stops(&s, child), thread(&s, child).followups.len()), (0, 0), "{how}, {said}");
        }
    }
}

/// Molly quit while the task and the person's own words waited to go. Nobody can tell afterwards
/// whose turn that makes it, so it goes on.
#[test]
fn putting_a_chat_away_after_a_relaunch_stops_nothing_that_waited() {
    for how in ["archive", "delete"] {
        let dir = scratch(&format!("relaunch-{how}"));
        let data = dir.join("data");
        let mut s = molly(&dir);
        s.store = Some(crate::store::Store::open_at(data.clone()).0);
        let mut t = Thread::new(2, "Check".into(), None);
        (t.provider, t.delegated_from) = ("claude".into(), Some(1));
        t.cwd = Some(dir.to_string_lossy().into_owned());
        t.preparing = Some("Saving your files as they are".into());
        t.only_its_task = true;
        t.push(Item::User { text: "wait for child".into(), attachments: vec![], context: vec![], checkpoint: None });
        let mut first = crate::thread::Prompt::new("wait for child", vec![]);
        first.checkpoint_message = Some(0);
        t.held.push(first);
        s.threads.insert(0, t);
        s.next_thread_id = 3;
        s.enqueue_draft(2, own(2, "my own words"));
        s.send_followup(2, 0);
        assert_eq!(thread(&s, 2).held.len(), 2, "both wait");
        s.persist_now();
        assert!(s.store.as_mut().unwrap().saved());
        let providers = std::mem::take(&mut s.providers);
        drop(s);
        let mut s = crate::tests::hermetic();
        let (store, loaded) = crate::store::Store::open_at(data);
        s.apply_workspace(loaded);
        (s.store, s.providers) = (Some(store), providers);
        s.resume_unsent();
        wait(&mut s, "the turn", |_| launched(&dir, "wait for child") == 1);
        put_away(&mut s, how);
        release(&dir, "child");
        wait(&mut s, "the person's answer", |s| !s.turn_running(2) && launched(&dir, "my own words") == 1);
        assert_eq!(stops(&s, 2), 0, "{how}");
    }
}
