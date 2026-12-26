//! Terminals Molly runs for ACP agents (`terminal/*`): each command runs in its own process
//! group with stdout and stderr captured into one buffer, trimmed from the front past the
//! agent's byte limit. A ticker posts output changes to the driver's inbox at most every
//! `THROTTLE` (including the last burst), so the tool row that embeds the terminal updates live.

use std::collections::{HashMap, VecDeque};
use std::io::Read;
use std::process::Stdio;
use std::sync::mpsc::{self, Sender};
use std::sync::{Arc, Condvar, Mutex};
use std::time::{Duration, Instant};

use serde_json::{Value, json};

use super::conn::{Input, Note, group_runs, kill_group, spawn_group};

const DEFAULT_LIMIT: usize = 1_000_000;
const THROTTLE: Duration = Duration::from_millis(150);
/// How long an exited command's output may keep draining (background children can hold the
/// pipes open indefinitely).
const DRAIN: Duration = Duration::from_secs(1);
/// How often a command that ended is looked at again while something it started runs on.
#[cfg(unix)]
const LEFT_RUNNING: Duration = Duration::from_secs(2);
/// How long to wait for commands that were made to end to be gone.
const GONE_LIMIT: Duration = Duration::from_secs(5);
/// The tail of a terminal's output shown on its tool row.
const SHOWN: usize = 16 * 1024;

/// The process group of every live agent terminal and the hub whose agents started it, so
/// quitting can stop them all.
static GROUPS: Mutex<Option<HashMap<u32, u64>>> = Mutex::new(None);

/// Notes a live terminal's group for `owner`, or (`None`) forgets it.
fn register(pid: u32, owner: Option<u64>) {
    let mut g = GROUPS.lock().unwrap_or_else(|e| e.into_inner());
    let map = g.get_or_insert_with(HashMap::new);
    match owner {
        Some(o) => map.insert(pid, o),
        None => map.remove(&pid),
    };
}

/// Whether `pid`'s group is still one of ours. `end` ends it if so, with nobody able to forget it
/// in between: once it's gone the system may give its number to another program.
fn registered(pid: u32, end: bool) -> bool {
    let g = GROUPS.lock().unwrap_or_else(|e| e.into_inner());
    let ours = g.as_ref().is_some_and(|map| map.contains_key(&pid));
    if ours && end {
        kill_group(pid, "-KILL");
    }
    ours
}

/// Whether nothing is left in a command's group.
#[cfg(unix)]
fn emptied(pid: u32) -> bool {
    // SAFETY: signal zero only checks whether the group is there.
    let there = unsafe { libc::killpg(pid as libc::pid_t, 0) } == 0;
    !there && std::io::Error::last_os_error().raw_os_error() == Some(libc::ESRCH)
}

/// Stops every terminal the agents of hub `owner` started (the app is quitting). Another
/// hub's terminals keep running.
pub fn kill_all(owner: u64) {
    let pids: Vec<u32> = {
        let mut g = GROUPS.lock().unwrap_or_else(|e| e.into_inner());
        let map = g.get_or_insert_with(HashMap::new);
        let pids: Vec<u32> = map.iter().filter(|&(_, &o)| o == owner).map(|(&p, _)| p).collect();
        for p in &pids {
            map.remove(p);
        }
        pids
    };
    for pid in pids {
        kill_group(pid, "-KILL");
    }
}

/// The last `max` bytes of `bytes`, starting on a UTF-8 character boundary.
fn tail(bytes: &[u8], max: usize) -> &[u8] {
    let mut cut = bytes.len().saturating_sub(max);
    while cut < bytes.len() && (bytes[cut] & 0b1100_0000) == 0b1000_0000 {
        cut += 1;
    }
    &bytes[cut..]
}

#[cfg(not(windows))]
fn words(output: &[u8]) -> String {
    String::from_utf8_lossy(output).into_owned()
}

/// `cmd` and older programs write in the characters of the computer's language, newer ones in UTF-8.
/// Several can write to one terminal, so each line is read by itself.
#[cfg(windows)]
fn words(output: &[u8]) -> String {
    let lines = output.split_inclusive(|&b| b == b'\n');
    lines.map(|line| std::str::from_utf8(line).map_or_else(|_| windows::older(line), str::to_owned)).collect()
}

#[derive(Default)]
struct Buf {
    out: VecDeque<u8>,
    truncated: bool,
    /// (exit code, signal) once the process ended and its output drained.
    exit: Option<(Option<i32>, Option<String>)>,
    /// Output arrived since the last note to the driver.
    dirty: bool,
}

struct Term {
    pid: u32,
    limit: usize,
    buf: Mutex<Buf>,
    exited: Condvar,
}

impl Term {
    fn lock(&self) -> std::sync::MutexGuard<'_, Buf> {
        self.buf.lock().unwrap_or_else(|e| e.into_inner())
    }

    fn push(&self, bytes: &[u8]) {
        let mut b = self.lock();
        b.out.extend(bytes);
        if b.out.len() > self.limit {
            // Only the removed bytes move; never split a UTF-8 character.
            let mut cut = b.out.len() - self.limit;
            while cut < b.out.len() && (b.out[cut] & 0b1100_0000) == 0b1000_0000 {
                cut += 1;
            }
            b.out.drain(..cut);
            b.truncated = true;
        }
        b.dirty = true;
    }

    fn status(&self) -> Value {
        exit_json(&self.lock().exit)
    }
}

fn exit_json(exit: &Option<(Option<i32>, Option<String>)>) -> Value {
    match exit {
        Some((code, signal)) => json!({ "exitCode": code, "signal": signal }),
        None => Value::Null,
    }
}

/// Whether a command without args is a line for a shell rather than the program itself.
#[cfg(not(windows))]
fn is_line(command: &str) -> bool {
    command.contains(char::is_whitespace)
}

/// On Windows `dir` and `npm` are nothing to start without a shell either, and a program's path often
/// has a space in it.
#[cfg(windows)]
fn is_line(command: &str) -> bool {
    let path = std::path::Path::new(command);
    !(path.is_absolute() && path.is_file())
}

/// Whether nothing shows where `c` is. Not `\u{200d}`, which joins emoji.
#[cfg_attr(not(windows), allow(dead_code))]
fn unseen(c: char) -> bool {
    matches!(
        c,
        '\u{ad}' | '\u{34f}' | '\u{61c}' | '\u{115f}' | '\u{1160}' | '\u{180e}' | '\u{200b}' | '\u{200c}' | '\u{200e}'
            | '\u{200f}' | '\u{202a}'..='\u{202e}' | '\u{2060}'..='\u{2069}' | '\u{3164}' | '\u{feff}' | '\u{ffa0}'
            | '\u{e0000}'..='\u{e007f}'
    )
}

/// Whether Windows takes `name` for a variable's whole name. It keeps `name=value` as one text and
/// parts it at the first `=`, so the rest of a name with one in it would become the value.
#[cfg_attr(not(windows), allow(dead_code))]
fn names_a_variable(name: &str) -> bool {
    !name.is_empty() && !name.contains(|c: char| c == '=' || c.is_control())
}

/// What follows `cmd.exe` to run `command` just as it reads, or why it can't be. `set` is what the
/// agent has variables hold for it.
///
/// `cmd` takes no quoting: with `/s` it drops the first and the last quote and runs what's between
/// them as if it had been typed. `/d` leaves out what the computer has set to run first, `/e:on` and
/// `/v:off` read `%` and `!` as they are read by default.
#[cfg_attr(not(windows), allow(dead_code))]
fn cmd_args<'a>(command: &str, set: impl IntoIterator<Item = &'a str>) -> Result<String, &'static str> {
    // It would run the first line and leave out the others without a word.
    let command = command.trim_end_matches(['\r', '\n']);
    if command.contains(['\r', '\n']) {
        return Err("Nothing was run: on Windows a command has to be a single line. Run its lines one at a time.");
    }
    // What the person approved would look like something else.
    if command.contains(|c: char| c.is_control() && c != '\t' || unseen(c)) {
        return Err("Nothing was run: the command has characters that can't be seen.");
    }
    // `cmd` puts a variable's value in the line before it reads it, so `& del x` in one would run, and
    // the approval doesn't show it. Looking for the name alone would miss `%^X%` in a second `cmd`.
    let runs = |value: &str| value.contains(|c: char| "&|<>()^\"%!".contains(c) || c.is_control());
    if command.contains(['%', '!']) && set.into_iter().any(runs) {
        return Err(
            "Nothing was run: a variable set for this command could change what it does. Write its value in the command.",
        );
    }
    if command.encode_utf16().count() > 8000 {
        return Err("Nothing was run: Windows takes a command of up to 8,000 characters.");
    }
    Ok(format!("/d /e:on /v:off /s /c \"{command}\""))
}

#[cfg(windows)]
mod windows {
    use std::path::{Component, Path, PathBuf, Prefix};
    use std::process::Command;

    /// `path` as programs know it. Molly has it as `\\?\C:\shop`, which `cmd` can't start in: it goes to
    /// `C:\Windows` and runs the command there.
    pub(super) fn folder(path: &str) -> PathBuf {
        let whole = Path::new(path);
        let plain = match whole.components().next() {
            Some(Component::Prefix(prefix)) if matches!(prefix.kind(), Prefix::VerbatimDisk(_)) => {
                Path::new(path.trim_start_matches(r"\\?\"))
            }
            _ => return whole.into(),
        };
        // Only the long form tells `shop.` from `shop`: the short one always means the second.
        let same = std::path::absolute(plain).is_ok_and(|found| found.as_os_str() == plain.as_os_str());
        if same { plain.into() } else { whole.into() }
    }

    /// The Command Prompt with `command`. Not `SHELL`, which only Git Bash and the like set: they read
    /// what they're started with by rules of their own, so `a\\b` would arrive as `a\b`.
    pub(super) fn shell<'a>(
        command: &str,
        set: impl IntoIterator<Item = &'a str>,
        cwd: &Path,
    ) -> Result<Command, &'static str> {
        use std::os::windows::process::CommandExt;
        // From anywhere but a folder on a disk, as `folder` has it, it would go to `C:\Windows` too.
        let on_disk = std::path::absolute(cwd).is_ok_and(|cwd| match cwd.components().next() {
            Some(Component::Prefix(prefix)) => matches!(prefix.kind(), Prefix::Disk(_)),
            _ => false,
        });
        if !on_disk {
            return Err("Nothing was run: the Command Prompt can't start in this folder.");
        }
        let mut cmd = crate::desktop::command(program());
        cmd.raw_arg(super::cmd_args(command, set)?);
        Ok(cmd)
    }

    /// `COMSPEC`, as in Molly's own terminals, unless that's another shell. By its whole path, so no
    /// folder on the agent's `PATH` has a say in it.
    fn program() -> PathBuf {
        let named = std::env::var_os("COMSPEC").map(PathBuf::from).filter(|shell| {
            shell.is_absolute() && shell.file_name().is_some_and(|name| name.eq_ignore_ascii_case("cmd.exe"))
        });
        named.unwrap_or_else(|| {
            let system = std::env::var_os("SystemRoot").map_or_else(|| PathBuf::from(r"C:\Windows"), PathBuf::from);
            system.join(r"System32\cmd.exe")
        })
    }

    /// Words in the characters a console has on this computer.
    pub(super) fn older(line: &[u8]) -> String {
        use windows_sys::Win32::Globalization::{GetOEMCP, MultiByteToWideChar};
        let Ok(long) = i32::try_from(line.len()) else { return String::from_utf8_lossy(line).into_owned() };
        // No character takes more units in UTF-16 than bytes in one of these.
        let mut wide = vec![0u16; line.len()];
        // SAFETY: both buffers are as long as is said, and live through the call.
        let read = unsafe { MultiByteToWideChar(GetOEMCP(), 0, line.as_ptr(), long, wide.as_mut_ptr(), long) };
        match usize::try_from(read) {
            Ok(read @ 1..) => String::from_utf16_lossy(&wide[..read]),
            _ => String::from_utf8_lossy(line).into_owned(),
        }
    }

    /// `cmd` looks in the folder it's in before `PATH`, where a project's own `git.bat` would run as `git`.
    pub(super) fn only_from_path(cmd: &mut Command) {
        cmd.env("NoDefaultCurrentDirectoryInExePath", "1");
    }
}

pub struct Terminals {
    /// The hub whose agent runs these terminals.
    owner: u64,
    next: u64,
    map: HashMap<String, Arc<Term>>,
    /// The groups of released terminals that may take a moment to be gone.
    ending: Vec<u32>,
}

impl Terminals {
    pub fn new(owner: u64) -> Terminals {
        Terminals { owner, next: 0, map: HashMap::new(), ending: Vec::new() }
    }

    /// `terminal/create`: starts the command and returns its id.
    pub fn create(
        &mut self,
        p: &Value,
        default_cwd: &str,
        path_env: Option<&str>,
        inbox: Sender<Input>,
    ) -> Result<String, String> {
        let command = p["command"].as_str().ok_or("Missing command")?;
        let args: Vec<String> =
            p["args"].as_array().into_iter().flatten().filter_map(|a| a.as_str().map(str::to_owned)).collect();
        let cwd = p["cwd"].as_str().unwrap_or(default_cwd);
        #[cfg(windows)]
        let cwd = windows::folder(cwd);
        // A bare command line with no args runs through a shell.
        let line = args.is_empty() && is_line(command);
        let mut cmd = if line {
            #[cfg(windows)]
            let c = {
                let set = p["env"].as_array().into_iter().flatten().filter_map(|e| e["value"].as_str());
                windows::shell(command, set, &cwd)?
            };
            #[cfg(not(windows))]
            let c = {
                let shell = std::env::var("SHELL").unwrap_or_else(|_| "/bin/zsh".to_owned());
                let mut c = crate::desktop::command(shell);
                c.args(["-lc", command]);
                c
            };
            c
        } else {
            let mut c = crate::desktop::command(command);
            c.args(&args);
            c
        };
        cmd.current_dir(cwd);
        if let Some(path) = path_env {
            cmd.env("PATH", path);
        }
        for e in p["env"].as_array().into_iter().flatten() {
            if let (Some(k), Some(v)) = (e["name"].as_str(), e["value"].as_str()) {
                #[cfg(windows)]
                if !names_a_variable(k) {
                    return Err("Nothing was run: Windows has no variables with a name like that.".to_owned());
                }
                cmd.env(k, v);
            }
        }
        #[cfg(windows)]
        if line {
            windows::only_from_path(&mut cmd);
        }
        cmd.stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::piped());
        let mut child = spawn_group(&mut cmd).map_err(|e| format!("Couldn't run {command}: {e}"))?;
        #[cfg(unix)]
        let held = super::guard::hold(child.id());

        self.next += 1;
        let id = format!("term-{}", self.next);
        let limit = p["outputByteLimit"].as_u64().map(|l| l as usize).unwrap_or(DEFAULT_LIMIT).max(1);
        let term = Arc::new(Term { pid: child.id(), limit, buf: Mutex::new(Buf::default()), exited: Condvar::new() });

        let (drained_tx, drained) = mpsc::channel::<()>();
        let pipes: Vec<Box<dyn Read + Send>> = vec![
            Box::new(child.stdout.take().expect("piped stdout")),
            Box::new(child.stderr.take().expect("piped stderr")),
        ];
        for mut pipe in pipes {
            let (term, drained_tx) = (term.clone(), drained_tx.clone());
            std::thread::spawn(move || {
                let mut chunk = [0u8; 8192];
                while let Ok(n) = pipe.read(&mut chunk) {
                    if n == 0 {
                        break;
                    }
                    term.push(&chunk[..n]);
                }
                let _ = drained_tx.send(());
            });
        }
        drop(drained_tx);
        register(term.pid, Some(self.owner));
        // Ticker: tells the driver about new output, at most every THROTTLE.
        let (ticker_term, ticker_inbox, ticker_id) = (term.clone(), inbox.clone(), id.clone());
        std::thread::spawn(move || {
            loop {
                std::thread::sleep(THROTTLE);
                let mut b = ticker_term.lock();
                if b.exit.is_some() {
                    return;
                }
                if std::mem::replace(&mut b.dirty, false) {
                    drop(b);
                    if ticker_inbox.send(Input::Note(Note::Terminal(ticker_id.clone()))).is_err() {
                        return;
                    }
                }
            }
        });
        let (waiter_term, tid) = (term.clone(), id.clone());
        std::thread::spawn(move || {
            let status = child.wait().ok();
            #[cfg(unix)]
            drop(held);
            // Let the pipes drain, but don't wait on background children that keep them open.
            let deadline = Instant::now() + DRAIN;
            for _ in 0..2 {
                if drained.recv_timeout(deadline.saturating_duration_since(Instant::now())).is_err() {
                    break;
                }
            }
            #[cfg(unix)]
            let signal = status.as_ref().and_then(|s| {
                use std::os::unix::process::ExitStatusExt;
                s.signal().map(signal_name)
            });
            #[cfg(not(unix))]
            let signal: Option<String> = None;
            let code = status.and_then(|s| s.code());
            let mut b = waiter_term.lock();
            b.exit = Some((code, signal));
            b.dirty = false;
            drop(b);
            waiter_term.exited.notify_all();
            let _ = inbox.send(Input::Note(Note::Terminal(tid)));
            // What it left running can still be stopped, until that has ended too.
            #[cfg(unix)]
            while registered(waiter_term.pid, false) {
                if emptied(waiter_term.pid) {
                    register(waiter_term.pid, None);
                    break;
                }
                std::thread::sleep(LEFT_RUNNING);
            }
        });

        self.map.insert(id.clone(), term);
        Ok(id)
    }

    /// `terminal/output`.
    pub fn output(&self, id: &str) -> Option<Value> {
        let t = self.map.get(id)?;
        let mut b = t.lock();
        let exit = exit_json(&b.exit);
        let truncated = b.truncated;
        let out = words(b.out.make_contiguous());
        Some(json!({ "output": out, "truncated": truncated, "exitStatus": exit }))
    }

    /// The end of the output so far, for the tool row that shows this terminal.
    pub fn text(&self, id: &str) -> Option<(String, bool)> {
        let t = self.map.get(id)?;
        let mut b = t.lock();
        let exited = b.exit.is_some();
        let shown = words(tail(b.out.make_contiguous(), SHOWN));
        Some((shown, exited))
    }

    /// `terminal/wait_for_exit`: answers `reply(result)` from a helper thread once it exits.
    pub fn wait(&self, id: &str, reply: impl FnOnce(Value) + Send + 'static) -> bool {
        let Some(t) = self.map.get(id).cloned() else {
            return false;
        };
        std::thread::spawn(move || {
            let mut b = t.lock();
            while b.exit.is_none() {
                b = t.exited.wait(b).unwrap_or_else(|e| e.into_inner());
            }
            drop(b);
            reply(t.status());
        });
        true
    }

    /// `terminal/kill`: stops the command (and anything it left running in its group); the
    /// terminal stays readable.
    pub fn kill(&self, id: &str) -> bool {
        match self.map.get(id) {
            Some(t) => {
                registered(t.pid, true);
                true
            }
            None => false,
        }
    }

    /// `terminal/release`: stops the command if needed and forgets it.
    pub fn release(&mut self, id: &str) -> bool {
        let Some(t) = self.map.remove(id) else {
            return false;
        };
        self.ending.retain(|&pid| group_runs(pid));
        if registered(t.pid, true) {
            self.ending.push(t.pid);
        }
        register(t.pid, None);
        true
    }

    pub fn release_all(&mut self) {
        let ids: Vec<String> = self.map.keys().cloned().collect();
        for id in ids {
            self.release(&id);
        }
    }

    /// Waits until the commands of released terminals are gone, so none writes in the folder any more.
    pub fn wait_gone(&mut self) {
        let deadline = Instant::now() + GONE_LIMIT;
        while self.ending.iter().any(|&pid| group_runs(pid)) && Instant::now() < deadline {
            std::thread::sleep(Duration::from_millis(10));
        }
    }
}

#[cfg(unix)]
fn signal_name(n: i32) -> String {
    match n {
        1 => "SIGHUP",
        2 => "SIGINT",
        9 => "SIGKILL",
        15 => "SIGTERM",
        _ => return format!("SIG{n}"),
    }
    .to_owned()
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;

    fn there(pid: u32) -> bool {
        !emptied(pid)
    }

    fn within(secs: u64, done: impl Fn() -> bool) -> bool {
        let deadline = Instant::now() + Duration::from_secs(secs);
        while !done() {
            if Instant::now() >= deadline {
                return false;
            }
            std::thread::sleep(Duration::from_millis(10));
        }
        true
    }

    /// The system gives the number to another program sooner or later, and releasing the terminal,
    /// or quitting, would end that one instead.
    #[test]
    fn a_command_that_ended_is_no_longer_one_to_end() {
        let (inbox, _heard) = mpsc::channel();
        let mut terminals = Terminals::new(u64::MAX - 7);
        let id = terminals.create(&json!({ "command": "true" }), "/", None, inbox).unwrap();
        let pid = terminals.map[&id].pid;
        assert!(within(10, || terminals.text(&id).is_some_and(|(_, exited)| exited)), "it ends at once");
        assert!(!there(pid), "nothing of it runs");
        assert!(within(5, || !registered(pid, false)), "group {pid} would still be killed later");
        assert!(terminals.kill(&id) && terminals.output(&id).is_some(), "the agent can still read it");
        assert!(terminals.release(&id));
    }

    #[test]
    fn what_a_command_left_running_still_ends_with_its_terminal() {
        let (inbox, _heard) = mpsc::channel();
        let mut terminals = Terminals::new(u64::MAX - 8);
        let left = json!({ "command": "sh", "args": ["-c", "sleep 60 >/dev/null 2>&1 &"] });
        let id = terminals.create(&left, "/", None, inbox).unwrap();
        let pid = terminals.map[&id].pid;
        assert!(within(10, || terminals.text(&id).is_some_and(|(_, exited)| exited)), "the command itself ends");
        std::thread::sleep(Duration::from_millis(300));
        assert!(there(pid) && registered(pid, false), "what it started runs on");
        assert!(terminals.release(&id));
        assert!(within(5, || !there(pid)), "releasing the terminal ends it");
    }
}

#[cfg(test)]
mod line_tests {
    fn cmd_args(line: &str) -> Result<String, &'static str> {
        super::cmd_args(line, [])
    }

    #[test]
    fn a_line_reaches_the_command_prompt_as_it_was_written_or_not_at_all() {
        for line in [
            "npm test",
            r#"git commit -m "Fix the cart" && echo "done"#,
            r#""C:\Program Files\nodejs\node.exe" -p "'a\\b'""#,
            "echo %PATH% ^& !x! | more\t> out.txt",
        ] {
            let whole = cmd_args(line).unwrap();
            let run = whole.strip_prefix("/d /e:on /v:off /s /c \"").and_then(|rest| rest.strip_suffix('"'));
            assert_eq!(run, Some(line));
        }
        assert_eq!(cmd_args("npm test\r\n"), cmd_args("npm test"), "an end of the line is no second one");
        assert!(cmd_args(&"x".repeat(8000)).is_ok());
        for line in [
            "cd shop\nnpm test",
            "echo a\rdel b",
            "echo a\u{b}b",
            "echo \0",
            "echo \u{202e}txt.exe",
            "git\u{200b} push",
            &"x".repeat(8001),
        ] {
            assert!(cmd_args(line).unwrap_err().starts_with("Nothing was run"), "{line:?}");
        }
        assert!(cmd_args("git commit -m \"👩\u{200d}💻\"").is_ok());
    }

    #[test]
    fn what_a_variable_holds_never_becomes_part_of_the_line() {
        for value in ["& del x", "a|b", "\"", "%Y%", "a\nb"] {
            for line in ["echo %X%", "cmd /c echo %^X%", "cmd /v:on /c echo !X!"] {
                assert!(super::cmd_args(line, ["cat", value]).is_err(), "{line} with {value:?}");
            }
            assert!(super::cmd_args("git log", [value]).is_ok(), "nothing reads it");
        }
        assert!(super::cmd_args("echo %PAGER%", ["cat"]).is_ok());
        assert!(super::names_a_variable("ProgramFiles(x86)"));
        for name in ["", "X=& del y& rem ", "=X", "X\n"] {
            assert!(!super::names_a_variable(name), "{name:?}");
        }
    }
}

#[cfg(all(test, windows))]
mod windows_tests {
    use std::path::{Path, PathBuf};
    use std::sync::mpsc;

    use serde_json::{Value, json};

    use super::Terminals;

    struct Folder(PathBuf);

    impl Folder {
        /// As a chat's folder reaches a command: whole, and in Windows' long form.
        fn new(name: &str) -> Folder {
            let dir = std::env::temp_dir().join(format!("molly-line-{}", uuid::Uuid::now_v7())).join(name);
            std::fs::create_dir_all(&dir).unwrap();
            let dir = dir.canonicalize().unwrap();
            assert!(dir.to_str().unwrap().starts_with(r"\\?\"));
            Folder(dir)
        }

        fn run(&self, call: Value) -> Result<(String, Value), String> {
            let (inbox, _heard) = mpsc::channel();
            let mut terminals = Terminals::new(u64::MAX - 10);
            let id = terminals.create(&call, self.0.to_str().unwrap(), None, inbox)?;
            let (done, ended) = mpsc::channel();
            assert!(terminals.wait(&id, move |status| done.send(status).unwrap()));
            let status = ended.recv_timeout(std::time::Duration::from_secs(30)).expect("it ends");
            let said = terminals.output(&id).unwrap()["output"].as_str().unwrap().replace("\r\n", "\n");
            Ok((said.trim_end().to_owned(), status["exitCode"].clone()))
        }

        fn line(&self, command: &str) -> (String, Value) {
            self.run(json!({ "command": command })).unwrap()
        }
    }

    impl Drop for Folder {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(self.0.parent().unwrap());
        }
    }

    #[test]
    fn a_line_from_an_agent_runs_as_it_was_written() {
        let shop = Folder::new("my shop & more");
        // What a program is given is what the Command Prompt would give it.
        std::fs::write(shop.0.join("say.cmd"), "@echo [%*]\r\n").unwrap();
        for (line, said) in [
            ("echo hi", "hi"),
            ("echo one&&echo two", "one\ntwo"),
            (r#"echo "a b" 'c' a\\b"#, r#""a b" 'c' a\\b"#),
            (r#"echo "a"#, r#""a"#),
            ("echo a!b!c 100%", "a!b!c 100%"),
            (r#".\say.cmd "a b" c\\d "e\""#, r#"["a b" c\\d "e\"]"#),
        ] {
            assert_eq!(shop.line(line), (said.to_owned(), json!(0)), "{line}");
        }
        assert_eq!(shop.line("echo no& exit 7"), ("no".to_owned(), json!(7)));
        // One word may be the shell's own too.
        assert!(shop.line("dir").0.contains("say.cmd"));
    }

    #[test]
    fn a_name_with_an_accent_reads_right_whoever_writes_it() {
        let shop = Folder::new("shop");
        std::fs::write(shop.0.join("caf\u{e9}.txt"), "cr\u{e8}me \u{2713}").unwrap();
        // `dir` writes the name as older programs do, `type` the file as it is.
        let (said, _) = shop.line("dir /b & type caf\u{e9}.txt");
        assert_eq!(said, "caf\u{e9}.txt\ncr\u{e8}me \u{2713}");
    }

    #[test]
    fn a_line_runs_in_the_folder_it_was_approved_for() {
        let shop = Folder::new("shop");
        let (said, _) = shop.line("cd");
        assert_eq!(format!(r"\\?\{said}"), shop.0.to_str().unwrap());
        // A program with args is no shell's line, but may be `cmd` all the same.
        let (said, _) = shop.run(json!({ "command": "cmd", "args": ["/d", "/c", "cd"] })).unwrap();
        assert_eq!(format!(r"\\?\{said}"), shop.0.to_str().unwrap());
        // Only the long form tells `shop.` from the `shop` beside it.
        let dotted = shop.0.with_file_name("shop.");
        std::fs::create_dir(&dotted).unwrap();
        for cwd in [dotted.to_str().unwrap(), r"\\?\UNC\server\share", r"\\server\share"] {
            let why = shop.run(json!({ "command": "echo hi", "cwd": cwd })).unwrap_err();
            assert!(why.starts_with("Nothing was run"), "{cwd}: {why}");
        }
        std::fs::remove_dir(&dotted).unwrap();
    }

    #[test]
    fn a_line_never_runs_part_of_itself() {
        let shop = Folder::new("shop");
        assert!(shop.run(json!({ "command": "echo a> one.txt\necho b> two.txt" })).is_err());
        assert!(!shop.0.join("one.txt").exists());
        let env = json!([{ "name": "X", "value": "& echo b> two.txt" }]);
        assert!(shop.run(json!({ "command": "echo a%X%", "env": env.clone() })).is_err());
        assert!(shop.run(json!({ "command": "echo a", "env": env })).is_ok());
        // Windows would part this name at its `=`, and the value alone looks harmless.
        let env = json!([{ "name": "X=& echo b> two.txt& rem ", "value": "1" }]);
        for call in [
            json!({ "command": "echo a%X%", "env": env.clone() }),
            json!({ "command": "cmd", "args": ["/d", "/c", "echo a%X%"], "env": env }),
        ] {
            assert!(shop.run(call).is_err());
        }
        assert!(!shop.0.join("two.txt").exists());
    }

    #[test]
    fn a_projects_file_is_not_taken_for_a_program() {
        let shop = Folder::new("shop");
        std::fs::write(shop.0.join("whoami.bat"), "@echo the project's own\r\n").unwrap();
        assert!(!shop.line("whoami").0.contains("the project's own"));
        assert_eq!(shop.line(r".\whoami.bat").0, "the project's own", "unless it's asked for");
        // A whole path with a space in it is the program itself.
        let own = shop.0.with_file_name("my tools");
        std::fs::create_dir(&own).unwrap();
        let whoami = own.join("own.bat");
        std::fs::copy(shop.0.join("whoami.bat"), &whoami).unwrap();
        let whoami = whoami.to_str().unwrap().trim_start_matches(r"\\?\");
        assert!(Path::new(whoami).is_file());
        assert_eq!(shop.line(whoami).0, "the project's own");
    }
}
