//! Terminals Molly runs for ACP agents (`terminal/*`): each command runs in its own process
//! group with stdout and stderr captured into one buffer, trimmed from the front past the
//! agent's byte limit. A ticker posts output changes to the driver's inbox at most every
//! `THROTTLE` (including the last burst), so the tool row that embeds the terminal updates live.

use std::collections::{HashMap, VecDeque};
use std::io::Read;
#[cfg(unix)]
use std::os::unix::process::CommandExt;
use std::process::Stdio;
use std::sync::mpsc::{self, Sender};
use std::sync::{Arc, Condvar, Mutex};
use std::time::{Duration, Instant};

use serde_json::{Value, json};

use super::conn::{Input, Note, group_runs, kill_group};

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
        // A bare command line with no args runs through the user's login shell.
        let mut cmd = if args.is_empty() && command.contains(char::is_whitespace) {
            let shell = std::env::var("SHELL").unwrap_or_else(|_| "/bin/zsh".to_owned());
            let mut c = crate::desktop::command(shell);
            c.args(["-lc", command]);
            c
        } else {
            let mut c = crate::desktop::command(command);
            c.args(&args);
            c
        };
        cmd.current_dir(p["cwd"].as_str().unwrap_or(default_cwd));
        if let Some(path) = path_env {
            cmd.env("PATH", path);
        }
        for e in p["env"].as_array().into_iter().flatten() {
            if let (Some(k), Some(v)) = (e["name"].as_str(), e["value"].as_str()) {
                cmd.env(k, v);
            }
        }
        cmd.stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::piped());
        #[cfg(unix)]
        cmd.process_group(0);
        let mut child = cmd.spawn().map_err(|e| format!("Couldn't run {command}: {e}"))?;
        #[cfg(windows)]
        super::conn::jobs::hold(&child);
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
        let out = String::from_utf8_lossy(b.out.make_contiguous()).into_owned();
        Some(json!({ "output": out, "truncated": truncated, "exitStatus": exit }))
    }

    /// The end of the output so far, for the tool row that shows this terminal.
    pub fn text(&self, id: &str) -> Option<(String, bool)> {
        let t = self.map.get(id)?;
        let mut b = t.lock();
        let exited = b.exit.is_some();
        let shown = String::from_utf8_lossy(tail(b.out.make_contiguous(), SHOWN)).into_owned();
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
