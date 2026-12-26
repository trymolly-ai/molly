//! What Molly ends with an agent on Windows, and what stays: an app with a window, a browser above
//! all. The stand-in agent is this program run again, starting the commands a test gives it. It
//! ignores being asked to stop, so Molly has to end it.

use std::collections::BTreeMap;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use super::conn::{Cmd, Driver, Ending, Io};
use super::{Session, open_apps};
use crate::dev_servers::windows::processes;
use crate::state::Molly;
use crate::thread::Thread;

/// Set, to the folder it works in, where this program plays the agent.
const PART: &str = "MOLLY_TEST_AGENT_AT_WORK";
pub(super) const CHAT: usize = 1;

/// Adds a line to a file about every second, until the folder has a file named `stop`, or for two
/// minutes.
const BEAT_CMD: &str = "@echo off\r\nset i=0\r\n:again\r\nif exist stop exit /b\r\necho beat>> %1.txt\r\nset /a i=i+1 >nul\r\nping -n 2 127.0.0.1 >nul\r\nif %i% lss 120 goto again\r\n";

/// `wscript` is a windowed program. This one shows a window, with a command of its own running.
const APP: &str = "new ActiveXObject('WScript.Shell').Run('cmd /d /c beat.cmd app-command', 0, false);\r\nWScript.Echo('A window for a test. It closes by itself.');\r\n";
/// And this one shows none.
const HIDDEN: &str = "var files = new ActiveXObject('Scripting.FileSystemObject');\r\nvar shell = new ActiveXObject('WScript.Shell');\r\nfor (var i = 0; i < 120 && !files.FileExists('stop'); i++) {\r\n  var file = files.OpenTextFile('hidden.txt', 8, true);\r\n  file.WriteLine(i);\r\n  file.Close();\r\n  shell.Run('ping -n 2 127.0.0.1', 0, true);\r\n}\r\n";

/// Says it in the log of a passing run too, which leaves out what tests print.
fn say(text: &str) {
    let _ = writeln!(std::io::stderr(), "\nEnding: {text}");
}

/// The folder the commands write in. They are told to stop once the test is over, however it ends.
pub(super) struct Folder(pub PathBuf);

impl Folder {
    pub(super) fn new() -> Self {
        let dir = std::env::temp_dir().join(format!("molly-ending-{}", uuid::Uuid::now_v7()));
        std::fs::create_dir(&dir).unwrap();
        for (name, text) in [("beat.cmd", BEAT_CMD), ("app.js", APP), ("hidden.js", HIDDEN)] {
            std::fs::write(dir.join(name), text).unwrap();
        }
        Self(dir)
    }

    fn beats(&self, name: &str) -> usize {
        std::fs::read(self.0.join(format!("{name}.txt"))).map_or(0, |text| text.split(|b| *b == b'\n').count())
    }

    pub(super) fn wait_for(&self, names: &[&str]) {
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
    pub(super) fn running<'a>(&self, names: &[&'a str]) -> Vec<&'a str> {
        let before: Vec<usize> = names.iter().map(|name| self.beats(name)).collect();
        std::thread::sleep(Duration::from_secs(6));
        names.iter().zip(before).filter(|(name, before)| self.beats(name) > *before).map(|(name, _)| *name).collect()
    }

    /// The process the agent started as `name`.
    fn pid(&self, name: &str) -> u32 {
        std::fs::read_to_string(self.0.join(format!("{name}.pid"))).unwrap().parse().unwrap()
    }
}

impl Drop for Folder {
    fn drop(&mut self) {
        let _ = std::fs::write(self.0.join("stop"), "");
        // Windows doesn't rename a folder that a program works in, so once it does, all have stopped.
        // `stop` has to stay until then.
        let over = self.0.with_extension("over");
        let until = Instant::now() + Duration::from_secs(3);
        while self.0.exists() && Instant::now() < until {
            if std::fs::rename(&self.0, &over).is_ok() {
                let _ = std::fs::remove_dir_all(&over);
                return;
            }
            std::thread::sleep(Duration::from_millis(50));
        }
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

struct Deaf;

impl Driver for Deaf {
    fn line(&mut self, _line: &str, _io: &mut Io) {}
    fn command(&mut self, _cmd: Cmd, _io: &mut Io) {}
}

/// What an agent is to start: a name, then the program and what it is given.
pub(super) type Command<'a> = (&'a str, Vec<String>);

pub(super) fn command<'a>(name: &'a str, words: &[&str]) -> Command<'a> {
    (name, words.iter().map(|&word| word.to_owned()).collect())
}

/// The agent's part: not a test by itself.
#[test]
#[ignore = "started by the tests below"]
fn an_agent_at_work() {
    let Some(dir) = std::env::var_os(PART).map(PathBuf::from) else { return };
    let commands: Vec<(String, Vec<String>)> =
        serde_json::from_slice(&std::fs::read(dir.join("commands.json")).unwrap()).unwrap();
    let null = std::process::Stdio::null;
    let _running: Vec<_> = commands
        .iter()
        .map(|(name, words)| {
            let mut command = crate::desktop::command(&words[0]);
            command.args(&words[1..]).current_dir(&dir).stdin(null()).stdout(null()).stderr(null());
            let started = command.spawn();
            let _ = match &started {
                Ok(child) => std::fs::write(dir.join(format!("{name}.pid")), child.id().to_string()),
                Err(e) => std::fs::write(dir.join("refused.txt"), format!("{words:?}: {e}")),
            };
            started
        })
        .collect();
    std::thread::sleep(Duration::from_secs(150));
}

/// Adds a chat whose agent starts `commands` in `dir`.
pub(super) fn start_agent(s: &mut Molly, chat: usize, dir: &Path, commands: &[Command]) {
    std::fs::write(dir.join("commands.json"), serde_json::to_vec(commands).unwrap()).unwrap();
    s.threads.push(Thread::new(chat, "Build it".into(), None));
    let mut agent = crate::desktop::command(std::env::current_exe().unwrap());
    agent
        .args(["--exact", "agent::ending_tests::an_agent_at_work", "--ignored", "--nocapture"])
        .env(PART, dir)
        .current_dir(dir);
    let cleared = crate::trust::Cleared::where_hosted(&dir.to_string_lossy());
    let (generation, conn) = s.agents.spawn_conn(chat, agent, Box::new(Deaf), &cleared).unwrap();
    let mut session = Session::new("claude");
    session.generation = generation;
    session.conn = Some(conn);
    session.busy = true;
    s.agents.sessions.insert(chat, session);
}

pub(super) fn molly() -> Molly {
    let mut s = crate::tests::hermetic();
    s.active_thread = Some(CHAT);
    s
}

/// Set, to the folder its agent works in, where this program plays a Molly that is ended.
const MOLLY: &str = "MOLLY_TEST_MOLLY_AT_WORK";

/// That Molly's part: not a test by itself.
#[test]
#[ignore = "started by the tests below"]
fn a_molly_at_work() {
    let Some(dir) = std::env::var_os(MOLLY).map(PathBuf::from) else { return };
    let commands: Vec<(String, Vec<String>)> =
        serde_json::from_slice(&std::fs::read(dir.join("commands.json")).unwrap()).unwrap();
    let commands: Vec<Command> = commands.iter().map(|(name, words)| (name.as_str(), words.clone())).collect();
    let mut s = molly();
    start_agent(&mut s, CHAT, &dir, &commands);
    std::fs::write(dir.join("agent.pid"), s.agents.pids()[0].to_string()).unwrap();
    std::thread::sleep(Duration::from_secs(150));
}

/// The ways Molly ends an agent here. The others come to the same `jobs::kill`.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Way {
    Stop,
    Closing,
    Quitting,
    /// Molly's process is ended, as by Task Manager. It gets to do nothing.
    Crash,
}

/// A Molly with one agent at work, which starts `commands` in `dir`.
enum AtWork {
    Here(Box<Molly>),
    /// In a process of its own.
    There(std::process::Child, PathBuf),
}

impl AtWork {
    fn new(way: Way, dir: &Path, commands: &[Command]) -> Self {
        if way == Way::Crash {
            std::fs::write(dir.join("commands.json"), serde_json::to_vec(commands).unwrap()).unwrap();
            let mut other = crate::desktop::command(std::env::current_exe().unwrap());
            other
                .args(["--exact", "agent::ending_tests::a_molly_at_work", "--ignored", "--nocapture"])
                .env(MOLLY, dir)
                .stdout(std::process::Stdio::null());
            return Self::There(other.spawn().unwrap(), dir.to_owned());
        }
        let mut s = molly();
        start_agent(&mut s, CHAT, dir, commands);
        Self::Here(Box::new(s))
    }

    /// Ends the agent, and returns how long it took to be gone.
    fn end(&mut self, way: Way) -> Duration {
        let since = Instant::now();
        let s = match self {
            Self::Here(s) => s,
            Self::There(molly, dir) => {
                let agent = std::fs::read_to_string(dir.join("agent.pid")).unwrap().parse().unwrap();
                molly.kill().unwrap();
                molly.wait().unwrap();
                while processes().contains_key(&agent) {
                    assert!(since.elapsed() < Duration::from_secs(30), "the agent works on after Molly");
                    std::thread::sleep(Duration::from_millis(20));
                }
                return since.elapsed();
            }
        };
        match way {
            Way::Stop => {
                // The agent doesn't answer the first press; the second ends it.
                s.stop_turn(CHAT);
                s.stop_turn(CHAT);
                assert!(!s.turn_running(CHAT));
            }
            Way::Closing => s.delete_thread(CHAT),
            Way::Quitting => {
                s.agents.shutdown();
                super::conn::jobs::settle(super::conn::jobs::SETTLES);
            }
            Way::Crash => unreachable!("that Molly is in a process of its own"),
        }
        s.agents.take_endings(CHAT).into_iter().for_each(Ending::wait);
        since.elapsed()
    }
}

fn runs(pid: u32, name: &str) -> bool {
    processes().get(&pid).is_some_and(|(_, runs)| runs.eq_ignore_ascii_case(name))
}

/// Ends processes that a test started.
fn close(pids: impl IntoIterator<Item = u32>) {
    let mut command = crate::desktop::command("taskkill");
    command.arg("/f");
    for pid in pids {
        command.args(["/pid", &pid.to_string()]);
    }
    let _ = command.output();
}

const COMMANDS: [&str; 3] = ["command", "own-window", "hidden"];

/// An app with a window stays, with what it runs. A command, a server in a console window of its
/// own and a windowed program that shows no window end.
fn only_an_app_with_a_window_stays(way: Way) {
    let folder = Folder::new();
    let mut agent = AtWork::new(
        way,
        &folder.0,
        &[
            command("command", &["cmd", "/d", "/c", "beat.cmd", "command"]),
            command("own-window", &["cmd", "/d", "/c", "start", "cmd", "/d", "/c", "beat.cmd", "own-window"]),
            command("hidden", &["wscript", "//nologo", "hidden.js"]),
            command("app", &["wscript", "//nologo", "app.js"]),
        ],
    );
    folder.wait_for(&COMMANDS);
    folder.wait_for(&["app-command"]);
    let app = folder.pid("app");
    let until = Instant::now() + Duration::from_secs(30);
    while !open_apps::with_windows().contains(&app) {
        assert!(Instant::now() < until, "the app never showed its window, so nothing was tested");
        std::thread::sleep(Duration::from_millis(50));
    }

    let waited = agent.end(way);
    let left = folder.running(&[&COMMANDS[..], &["app-command"]].concat());
    let open = runs(app, "wscript.exe") && open_apps::with_windows().contains(&app);
    close([app]);
    say(&format!("after {way:?}, which took {waited:?}: the app is open: {open}. Still running: {left:?}"));
    assert!(open, "the app closed with the agent");
    assert_eq!(left, ["app-command"], "only what the app runs goes on");
    // Ten seconds is as long as Molly waits for what won't end.
    assert!(waited < Duration::from_secs(8), "Molly waited for the app");
}

#[test]
fn stop_leaves_an_app_with_a_window_open_and_ends_the_rest() {
    only_an_app_with_a_window_stays(Way::Stop);
}

#[test]
fn closing_a_chat_leaves_an_app_with_a_window_open_and_ends_the_rest() {
    only_an_app_with_a_window_stays(Way::Closing);
}

#[test]
fn quitting_leaves_an_app_with_a_window_open_and_ends_the_rest() {
    only_an_app_with_a_window_stays(Way::Quitting);
}

#[test]
fn a_crash_leaves_an_app_with_a_window_open_and_ends_the_rest() {
    only_an_app_with_a_window_stays(Way::Crash);
}

/// The same with the computer's real browser, opened as agents do. It opens and ends that browser,
/// so it only runs on GitHub's machines (or with `MOLLY_TEST_BROWSER` set), and only while the
/// browser isn't open. Which one it is shows from who asks for the page.
mod browser {
    use super::*;
    use std::io::Read;
    use std::net::{TcpListener, TcpStream};

    type Processes = BTreeMap<u32, (u32, String)>;

    fn say(text: &str) {
        let _ = writeln!(std::io::stderr(), "\nBrowser: {text}");
    }

    /// The process at the `from` end of a connection to the port `to` on this computer.
    fn owner(from: u16, to: u16) -> Option<u32> {
        #[link(name = "iphlpapi")]
        unsafe extern "system" {
            fn GetExtendedTcpTable(
                table: *mut u32,
                size: *mut u32,
                sorted: i32,
                family: u32,
                class: i32,
                zero: u32,
            ) -> u32;
        }
        const IPV4: u32 = 2;
        const ALL_WITH_OWNERS: i32 = 5;
        let mut table = vec![0u32; 1 << 18];
        let mut size = (table.len() * 4) as u32;
        // SAFETY: `size` is the room in `table`, and both outlive the call.
        if unsafe { GetExtendedTcpTable(table.as_mut_ptr(), &mut size, 0, IPV4, ALL_WITH_OWNERS, 0) } != 0 {
            return None;
        }
        // A count, then rows of: state, address, port, other address, other port, process.
        let port = |value: u32| u16::from_be(value as u16);
        let mut rows = table[1..].as_chunks::<6>().0.iter().take(table[0] as usize);
        rows.find(|row| port(row[2]) == from && port(row[4]) == to).map(|row| row[5])
    }

    /// Who asked for the page: the process, and what it calls itself.
    fn asked(listener: &TcpListener) -> Option<(u32, String, TcpStream)> {
        listener.set_nonblocking(true).unwrap();
        let until = Instant::now() + Duration::from_secs(45);
        while Instant::now() < until {
            std::thread::sleep(Duration::from_millis(50));
            let Ok((mut stream, from)) = listener.accept() else { continue };
            stream.set_nonblocking(false).unwrap();
            stream.set_read_timeout(Some(Duration::from_secs(2))).unwrap();
            let mut request = [0; 4096];
            // A browser may connect ahead of time and ask nothing.
            let Ok(read @ 1..) = stream.read(&mut request) else { continue };
            let request = String::from_utf8_lossy(&request[..read]).into_owned();
            let name = request.lines().find_map(|line| line.strip_prefix("User-Agent: ")).unwrap_or("no name");
            let pid = owner(from.port(), listener.local_addr().unwrap().port())?;
            return Some((pid, name.to_owned(), stream));
        }
        None
    }

    /// The processes of `program` that weren't there `before`.
    fn new_ones(program: &str, before: &Processes) -> Processes {
        processes().into_iter().filter(|(pid, (_, name))| name == program && !before.contains_key(pid)).collect()
    }

    /// The browser's processes once it has a window and has started no other for two seconds, and
    /// everything with a window. After eight seconds, whatever is there.
    fn opened(program: &str, before: &Processes) -> (Processes, std::collections::BTreeSet<u32>) {
        let until = Instant::now() + Duration::from_secs(8);
        let (mut open, mut since) = (new_ones(program, before), Instant::now());
        loop {
            std::thread::sleep(Duration::from_millis(100));
            let now = new_ones(program, before);
            if !now.keys().eq(open.keys()) {
                since = Instant::now();
            }
            open = now;
            let seen = open_apps::with_windows();
            let ready = since.elapsed() >= Duration::from_secs(2) && open.keys().any(|pid| seen.contains(pid));
            if ready || Instant::now() >= until {
                return (open, seen);
            }
        }
    }

    /// Ends the browser this test opened, and nothing that was there `before`.
    fn close_all(program: &str, before: &Processes) {
        let until = Instant::now() + Duration::from_secs(15);
        let mut quiet = 0;
        while Instant::now() < until {
            let left = new_ones(program, before);
            if left.is_empty() {
                quiet += 1;
                if quiet == 4 {
                    return;
                }
            } else {
                quiet = 0;
                close(left.into_keys());
            }
            std::thread::sleep(Duration::from_millis(500));
        }
    }

    /// Opens a page from an agent, ends the agent, and returns what went wrong. `None` when no
    /// browser opened, so nothing was tested.
    fn stays(way: Way, through: &str, bash: Option<&Path>, named: &str) -> Option<Vec<&'static str>> {
        let what = format!("[{way:?}; {through}{}{named}]", if named.is_empty() { "" } else { " naming " });
        let folder = Folder::new();
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let page = format!("http://{}/", listener.local_addr().unwrap());
        let before = processes();
        let open = match bash {
            Some(bash) => command("open", &[&bash.to_string_lossy(), "-c", &format!("start {named} '{page}'")]),
            None => {
                let words = ["cmd", "/d", "/c", "start", named, &page];
                command("open", &words.into_iter().filter(|word| !word.is_empty()).collect::<Vec<_>>())
            }
        };
        let beside = command("beside", &["cmd", "/d", "/c", "beat.cmd", "beside"]);
        let mut agent = AtWork::new(way, &folder.0, &[open, beside]);
        folder.wait_for(&["beside"]);

        let Some((pid, name, mut stream)) = asked(&listener) else {
            let new: std::collections::BTreeSet<String> = processes()
                .into_iter()
                .filter(|(pid, _)| !before.contains_key(pid))
                .map(|(_, (_, name))| name)
                .collect();
            say(&format!("{what}: SKIPPED, nothing was tested: no page was opened. New programs since: {new:?}"));
            agent.end(way);
            return None;
        };
        let _ = stream.write_all(
            b"HTTP/1.1 200 OK\r\nContent-Type: text/html\r\nContent-Length: 17\r\nConnection: close\r\n\r\n<h1>A page.</h1>\n",
        );
        drop(stream);
        let program = processes().get(&pid).map(|(_, name)| name.clone()).unwrap_or_default();
        if program.is_empty() || before.values().any(|(_, name)| *name == program) {
            say(&format!("{what}: SKIPPED, nothing was tested: {program:?} was open already"));
            agent.end(way);
            return None;
        }
        let (open, seen) = opened(&program, &before);
        let windows = |all: &Processes| all.keys().filter(|pid| seen.contains(pid)).count();
        say(&format!("{what}: opened {program} ({name}): {} processes, {} with a window", open.len(), windows(&open)));

        let command = folder.pid("beside");
        let waited = agent.end(way);
        // It is one process, so there's nothing to wait for once that is gone.
        let beside = runs(command, "cmd.exe") && !folder.running(&["beside"]).is_empty();
        // What is to end goes on ending for half a second (`jobs::SETTLES`), and for three when Molly
        // is gone (`guard`). The browser has to be there after that too.
        std::thread::sleep(Duration::from_secs(if way == Way::Crash { 4 } else { 2 }));
        let now = new_ones(&program, &before);
        let left = open.keys().filter(|pid| now.contains_key(pid)).count();
        let main =
            open.iter().filter(|(_, (parent, _))| !open.contains_key(parent)).all(|(pid, _)| now.contains_key(pid));
        // A copy of a project is tidied up while the browser is open.
        let free = std::fs::remove_dir_all(&folder.0);
        say(&format!(
            "{what}: after {waited:?} the browser is {}: {left} of {} processes left. The command beside it {}. \
             The agent's folder: {}",
            if main { "STILL THERE" } else { "GONE" },
            open.len(),
            if beside { "STILL RUNS" } else { "ended" },
            free.map_or_else(|e| format!("can't be removed, {e}"), |()| "can be removed".into()),
        ));
        close_all(&program, &before);
        let wrong = [
            (!main || left == 0, "the browser closed"),
            (beside, "the command beside it runs on"),
            (waited >= Duration::from_secs(8), "Molly waited for the browser"),
        ];
        Some(wrong.into_iter().filter_map(|(wrong, what)| wrong.then_some(what)).collect())
    }

    #[test]
    fn a_browser_an_agent_opened_stays_when_the_agent_ends() {
        let asked_for = std::env::var_os("MOLLY_TEST_BROWSER").is_some();
        if !asked_for && std::env::var("GITHUB_ACTIONS").as_deref() != Ok("true") {
            say("SKIPPED: it opens and ends the computer's own browser, so it only runs on GitHub's machines");
            return;
        }
        let programs = std::env::var_os("ProgramFiles").map_or_else(|| r"C:\Program Files".into(), PathBuf::from);
        let bash = Some(programs.join(r"Git\bin\bash.exe")).filter(|bash| bash.is_file());
        if bash.is_none() {
            say("SKIPPED through Git Bash, which isn't here");
        }
        let mut wrong = Vec::new();
        // Closing and quitting end an agent as Stop does (`jobs::kill`), and what each leaves open is
        // tested above, so one way of opening the browser is enough for them.
        for (way, through) in [
            (Way::Stop, "cmd"),
            (Way::Stop, "Git Bash"),
            (Way::Closing, "cmd"),
            (Way::Quitting, "Git Bash"),
            (Way::Crash, "cmd"),
            (Way::Crash, "Git Bash"),
        ] {
            // Without Git Bash, quitting is still tested.
            let bash = bash.as_deref().filter(|_| through == "Git Bash");
            if through == "Git Bash" && bash.is_none() && way != Way::Quitting {
                continue;
            }
            let through = if bash.is_some() { through } else { "cmd" };
            // Where Windows has no default browser yet, it asks which one to use and opens none.
            let found = stays(way, through, bash, "").or_else(|| stays(way, through, bash, "msedge"));
            wrong.extend(found.into_iter().flatten().map(|what| format!("{way:?} through {through}: {what}")));
        }
        assert!(wrong.is_empty(), "{wrong:#?}");
    }
}
