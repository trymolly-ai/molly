//! Whether what an agent runs through Git Bash on Windows ends with Stop, and with its chat.
//!
//! Git for Windows' shell breaks away from an agent's job by itself (`conn::jobs`). The stand-in agent is this program run again. It ignores being asked to stop, so Molly
//! has to end it, and it starts the same command four ways: through `cmd` and through Git Bash,
//! each once waited for and once left in the background, as a server is.

use std::io::Write;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use serde_json::json;

use super::conn::{Cmd, Driver, Ending, Io};
use super::{Session, terminal::Terminals};
use crate::state::Molly;
use crate::thread::Thread;

/// Set, to the folder it works in, where this program plays the agent.
const PART: &str = "MOLLY_TEST_GIT_BASH_AGENT";
const CHAT: usize = 1;

/// Each adds a line to a file about every second, until the folder has a file named `stop`, or
/// for two minutes. The smallest Git for Windows has no `sleep`.
const BEAT_SH: &str = "i=0\nwhile [ $i -lt 120 ] && [ ! -e stop ]; do\n  echo $i >> \"$1.txt\"\n  i=$((i+1))\n  ping -n 2 127.0.0.1 > /dev/null\ndone\n";
const BEAT_CMD: &str = "@echo off\r\nset i=0\r\n:again\r\nif exist stop exit /b\r\necho beat>> %1.txt\r\nset /a i=i+1 >nul\r\nping -n 2 127.0.0.1 >nul\r\nif %i% lss 120 goto again\r\n";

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

/// The folder the commands write in. They are told to stop once the test is over, however it ends.
struct Folder(PathBuf);

impl Folder {
    fn new() -> Self {
        let dir = std::env::temp_dir().join(format!("molly-git-bash-{}", uuid::Uuid::now_v7()));
        std::fs::create_dir(&dir).unwrap();
        std::fs::write(dir.join("beat.sh"), BEAT_SH).unwrap();
        std::fs::write(dir.join("beat.cmd"), BEAT_CMD).unwrap();
        Self(dir)
    }

    fn beats(&self, name: &str) -> usize {
        std::fs::read(self.0.join(format!("{name}.txt"))).map_or(0, |text| text.split(|b| *b == b'\n').count())
    }

    fn wait_for(&self, names: &[&str]) {
        let until = Instant::now() + Duration::from_secs(60);
        for name in names {
            while self.beats(name) < 3 {
                let why = std::fs::read_to_string(self.0.join("refused.txt")).unwrap_or_default();
                assert!(Instant::now() < until, "{name} never ran, so nothing was tested. {why}");
                std::thread::sleep(Duration::from_millis(50));
            }
        }
    }

    /// Which of `names` still write in the folder.
    fn running<'a>(&self, names: &[&'a str]) -> Vec<&'a str> {
        let before: Vec<usize> = names.iter().map(|name| self.beats(name)).collect();
        std::thread::sleep(Duration::from_secs(6));
        names.iter().zip(before).filter(|(name, before)| self.beats(name) > *before).map(|(name, _)| *name).collect()
    }
}

impl Drop for Folder {
    fn drop(&mut self) {
        let _ = std::fs::write(self.0.join("stop"), "");
        std::thread::sleep(Duration::from_secs(3));
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

struct Deaf;

impl Driver for Deaf {
    fn line(&mut self, _line: &str, _io: &mut Io) {}
    fn command(&mut self, _cmd: Cmd, _io: &mut Io) {}
}

/// The agent's part: not a test by itself.
#[test]
#[ignore = "started by the tests below"]
fn an_agent_at_work() {
    let Some(dir) = std::env::var_os(PART).map(PathBuf::from) else { return };
    let bash = git_bash().unwrap();
    let start = |program: &Path, args: &[&str]| {
        let null = std::process::Stdio::null;
        let mut command = crate::desktop::command(program);
        command.args(args).current_dir(&dir).stdin(null()).stdout(null()).stderr(null());
        command.spawn().map_err(|e| std::fs::write(dir.join("refused.txt"), format!("{args:?}: {e}")))
    };
    let cmd = Path::new("cmd");
    let _running = [
        start(cmd, &["/d", "/c", "beat.cmd", "cmd"]),
        start(cmd, &["/d", "/c", "start", "/b", "cmd", "/d", "/c", "beat.cmd", "cmd-background"]),
        start(&bash, &["-c", "sh ./beat.sh git-bash"]),
        start(&bash, &["-c", "sh ./beat.sh git-bash-background > /dev/null 2>&1 &"]),
    ];
    std::thread::sleep(Duration::from_secs(120));
}

/// A chat whose agent is at work in `folder`, with all four commands running.
fn at_work(folder: &Folder) -> Molly {
    let mut s = crate::tests::hermetic();
    s.active_thread = Some(CHAT);
    start_agent(&mut s, CHAT, folder);
    s
}

fn start_agent(s: &mut Molly, chat: usize, folder: &Folder) {
    s.threads.push(Thread::new(chat, "Build it".into(), None));
    let mut agent = crate::desktop::command(std::env::current_exe().unwrap());
    agent
        .args(["--exact", "agent::git_bash_tests::an_agent_at_work", "--ignored", "--nocapture"])
        .env(PART, &folder.0)
        .current_dir(&folder.0);
    let (generation, conn) = s.agents.spawn_conn(chat, agent, Box::new(Deaf)).unwrap();
    let mut session = Session::new("claude");
    session.generation = generation;
    session.conn = Some(conn);
    session.busy = true;
    s.agents.sessions.insert(chat, session);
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
    let folder = Folder::new();
    let mut s = at_work(&folder);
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
    let folder = Folder::new();
    let mut s = at_work(&folder);
    s.delete_thread(CHAT);
    let closed = left_after("closing the chat", &mut s, &folder);
    assert!(closed.is_empty(), "still running after closing the chat: {closed:?}");
}

/// Some agents have Molly run their commands, each in a job of its own.
#[test]
fn a_command_molly_runs_for_an_agent_through_git_bash_ends_with_it() {
    let Some(bash) = git_bash() else { return };
    let folder = Folder::new();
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
    let (folder, other) = (Folder::new(), Folder::new());
    let mut s = at_work(&folder);
    start_agent(&mut s, CHAT + 1, &other);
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
