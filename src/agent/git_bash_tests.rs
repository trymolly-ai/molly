//! Whether what an agent runs through Git Bash on Windows ends with Stop, and with its chat.
//!
//! Git for Windows' shell breaks away from an agent's job by itself (`conn::jobs`). The stand-in
//! agent (`ending_tests`) starts the same command four ways: through `cmd` and through Git Bash,
//! each once waited for and once left in the background, as a server is.

use std::io::Write;
use std::path::PathBuf;

use serde_json::json;

use super::conn::Ending;
use super::ending_tests::{CHAT, Folder, command, molly, start_agent};
use super::terminal::Terminals;
use crate::state::Molly;

/// As `beat.cmd`. The smallest Git for Windows has no `sleep`.
const BEAT_SH: &str = "i=0\nwhile [ $i -lt 120 ] && [ ! -e stop ]; do\n  echo $i >> \"$1.txt\"\n  i=$((i+1))\n  ping -n 2 127.0.0.1 > /dev/null\ndone\n";

/// What the agent starts: it waits for two of them, and left two in the background.
const ALL: [&str; 4] = ["cmd", "git-bash", "cmd-background", "git-bash-background"];

/// Says it in the log of a passing run too, which leaves out what tests print.
fn say(text: &str) {
    let _ = writeln!(std::io::stderr(), "\nGit Bash: {text}");
}

/// Git for Windows' shell, or `None` once it's said that the test is skipped.
fn git_bash() -> Option<PathBuf> {
    let programs = std::env::var_os("ProgramFiles").map_or_else(|| PathBuf::from(r"C:\Program Files"), PathBuf::from);
    let bash = programs.join(r"Git\bin\bash.exe");
    if !bash.is_file() {
        say(&format!("SKIPPED, nothing was tested: there is no {}", bash.display()));
        return None;
    }
    Some(bash)
}

fn folder() -> Folder {
    let folder = Folder::new();
    std::fs::write(folder.0.join("beat.sh"), BEAT_SH).unwrap();
    folder
}

/// Adds a chat whose agent is at work in `folder`, with all four commands running.
fn at_work(s: &mut Molly, chat: usize, folder: &Folder) {
    let bash = git_bash().unwrap();
    let bash = bash.to_string_lossy();
    start_agent(
        s,
        chat,
        &folder.0,
        &[
            command("cmd", &["cmd", "/d", "/c", "beat.cmd", "cmd"]),
            command("cmd-left", &["cmd", "/d", "/c", "start", "/b", "cmd", "/d", "/c", "beat.cmd", "cmd-background"]),
            command("git-bash", &[&bash, "-c", "sh ./beat.sh git-bash"]),
            command("git-bash-left", &[&bash, "-c", "sh ./beat.sh git-bash-background > /dev/null 2>&1 &"]),
        ],
    );
    folder.wait_for(&ALL);
}

/// What still runs once Molly takes the agent and its commands to be gone.
fn left_after(what: &str, s: &mut Molly, folder: &Folder) -> Vec<&'static str> {
    s.agents.take_endings(CHAT).into_iter().for_each(Ending::wait);
    let running = folder.running(&ALL);
    report(what, &ALL, &running);
    running
}

fn report(what: &str, started: &[&str], running: &[&str]) {
    let ended: Vec<_> = started.iter().filter(|name| !running.contains(name)).collect();
    say(&format!("after {what}: STILL RUNNING {running:?}, ended {ended:?}"));
}

#[test]
fn stop_and_then_closing_the_chat_end_what_an_agent_runs_through_git_bash() {
    if git_bash().is_none() {
        return;
    }
    let folder = folder();
    let mut s = molly();
    at_work(&mut s, CHAT, &folder);
    // The agent doesn't answer the first press; the second ends it.
    s.stop_turn(CHAT);
    s.stop_turn(CHAT);
    assert!(!s.turn_running(CHAT));
    let stopped = left_after("Stop", &mut s, &folder);
    s.delete_thread(CHAT);
    let closed = left_after("Stop and then closing the chat", &mut s, &folder);
    assert!(
        stopped.is_empty() && closed.is_empty(),
        "still running after Stop: {stopped:?}, and after closing the chat too: {closed:?}"
    );
}

#[test]
fn closing_a_chat_ends_what_its_agent_runs_through_git_bash() {
    if git_bash().is_none() {
        return;
    }
    let folder = folder();
    let mut s = molly();
    at_work(&mut s, CHAT, &folder);
    s.delete_thread(CHAT);
    let closed = left_after("closing the chat", &mut s, &folder);
    assert!(closed.is_empty(), "still running after closing the chat: {closed:?}");
}

/// Some agents have Molly run their commands, each in a job of its own.
#[test]
fn a_command_molly_runs_for_an_agent_through_git_bash_ends_with_it() {
    let Some(bash) = git_bash() else { return };
    let folder = folder();
    let (inbox, _heard) = std::sync::mpsc::channel();
    let mut terminals = Terminals::new(u64::MAX - 9);
    let dir = folder.0.to_string_lossy();
    let command = json!({ "command": bash, "args": ["-c", "sh ./beat.sh git-bash"] });
    terminals.create(&command, &dir, None, inbox.clone()).unwrap();
    terminals.create(&json!({ "command": "cmd", "args": ["/d", "/c", "beat.cmd", "cmd"] }), &dir, None, inbox).unwrap();
    let started = ["git-bash", "cmd"];
    folder.wait_for(&started);
    terminals.release_all();
    terminals.wait_gone();
    let running = folder.running(&started);
    report("ending the commands Molly ran", &started, &running);
    assert!(running.is_empty(), "still running: {running:?}");
}

/// What a person started in Molly's own terminal, another chat's agent, and a program Molly never
/// started all go on when an agent is stopped and its chat closed.
#[test]
fn ending_an_agent_ends_nothing_else_that_runs_through_git_bash() {
    let Some(bash) = git_bash() else { return };
    let (folder, other) = (folder(), folder());
    let mut s = molly();
    at_work(&mut s, CHAT, &folder);
    at_work(&mut s, CHAT + 1, &other);
    let dir = folder.0.to_string_lossy().into_owned();
    // The terminal takes a program's arguments as they are, and this path has a space.
    std::fs::write(folder.0.join("own.cmd"), format!("@\"{}\" ./beat.sh own-terminal\r\n", bash.display())).unwrap();
    let fit = crate::terminal::Fit::new(560.0, 520.0, 1.0);
    let program = Some(("cmd".to_owned(), ["/d", "/c", "own.cmd"].map(str::to_owned).to_vec()));
    let _terminal = crate::terminal::Shell::spawn(9, &dir, program, &fit, false, s.jobs.sender()).unwrap();
    let mut outside =
        crate::desktop::command(&bash).args(["./beat.sh", "outside"]).current_dir(&folder.0).spawn().unwrap();
    let kept = ["own-terminal", "outside"];
    folder.wait_for(&kept);

    s.stop_turn(CHAT);
    s.stop_turn(CHAT);
    s.delete_thread(CHAT);
    s.agents.take_endings(CHAT).into_iter().for_each(Ending::wait);

    let running = folder.running(&kept);
    let others = other.running(&ALL);
    report("ending another chat's agent, of a person's own", &kept, &running);
    report("ending another chat's agent, of this one's", &ALL, &others);
    std::fs::write(folder.0.join("stop"), "").unwrap();
    outside.wait().unwrap();
    assert_eq!((running.len(), others.len()), (2, 4), "only {running:?} and {others:?} still run");
}
