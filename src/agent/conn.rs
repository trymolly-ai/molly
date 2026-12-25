//! Agent process plumbing. Each harness runs in its own process group with a driver thread
//! that owns its protocol state: stdout lines, UI commands and helper notes all arrive on one
//! inbox, so a driver never shares state across threads and the UI thread never blocks on a
//! pipe. Events go back to the UI over the hub's channel, tagged with the session generation.

use std::collections::VecDeque;
use std::io::{BufRead, BufReader, Write};
#[cfg(unix)]
use std::os::unix::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, ExitStatus, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, Sender};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Duration, Instant};

use rune::Waker;
use serde_json::Value;

use super::{AgentEvent, AgentMsg, TurnConfig};
use crate::thread::Prompt;

const STDERR_TAIL: usize = 12;
const STDERR_LINE: usize = 1000;
const STDERR_BYTES: usize = 64 * 1024;
const STDOUT_BYTES: usize = 8 * 1024 * 1024;
const PIPE_DRAIN: Duration = Duration::from_millis(250);
const WATCH_POLL: Duration = Duration::from_millis(25);
const EXIT_POLL: Duration = Duration::from_millis(10);
const QUIT_GRACE: Duration = Duration::from_millis(250);
const QUIT_REAP: Duration = Duration::from_millis(500);
/// How long to wait for an agent and its commands to be gone once they were made to end. They can't
/// refuse, but a busy computer takes its time.
const GONE_LIMIT: Duration = Duration::from_secs(10);
/// How long an agent has to answer that its chat closed.
const CLOSE_GRACE: Duration = Duration::from_secs(2);
/// How long an agent asked to end has to save its conversation and end its commands.
const END_GRACE: Duration = Duration::from_secs(5);

fn each_line(
    stream: impl std::io::Read,
    limit: usize,
    mut oversized: impl FnMut(),
    mut each: impl FnMut(&[u8], bool) -> bool,
) -> std::io::Result<()> {
    let mut reader = BufReader::new(stream);
    let mut buf = Vec::new();
    let mut truncated = false;
    loop {
        let chunk = match reader.fill_buf() {
            Err(e) if e.kind() == std::io::ErrorKind::Interrupted => continue,
            result => result?,
        };
        if chunk.is_empty() {
            if !buf.is_empty() || truncated {
                each(&buf, truncated);
            }
            return Ok(());
        }
        let newline = chunk.iter().position(|&byte| byte == b'\n');
        let end = newline.unwrap_or(chunk.len());
        let keep = end.min(limit - buf.len());
        let needed = buf.len() + keep;
        if needed > buf.capacity() {
            let capacity = (2 * buf.capacity()).min(limit).max(needed);
            buf.reserve_exact(capacity - buf.len());
        }
        buf.extend_from_slice(&chunk[..keep]);
        if keep < end && !truncated {
            truncated = true;
            oversized();
        }
        reader.consume(end + usize::from(newline.is_some()));
        if newline.is_some() {
            if !each(&buf, truncated) {
                return Ok(());
            }
            buf.clear();
            truncated = false;
        }
    }
}

/// What the UI asks a driver to do.
#[derive(Debug, Clone)]
pub enum Cmd {
    Prompt {
        seq: u64,
        prompt: Prompt,
        cfg: TurnConfig,
    },
    Cancel,
    /// The user picked `option_id` on approval `request_id`.
    Answer {
        request_id: String,
        option_id: String,
    },
    /// The user changed a session setting the agent exposes.
    SetControl {
        id: String,
        value: String,
    },
    /// The user answered form `request_id`; `reply` is `{action, content}`.
    Form {
        request_id: String,
        reply: serde_json::Value,
    },
    /// The user is looking at what fills the context: ask the agent, if it can say.
    Context,
    /// The user picked one of the agent's own sign-in methods.
    Authenticate {
        method_id: String,
    },
    /// A terminal sign-in is running; `status` receives its exit code when it ends.
    /// `confirm` asks the agent to `authenticate` afterwards (the older `terminal-auth` flow).
    AwaitLogin {
        method_id: String,
        status: std::path::PathBuf,
        confirm: bool,
    },
    /// The user gave up on the sign-in under way (to try again, or another way).
    CancelSignIn,
    /// The chat's session is ending: free it with the agent (ACP `session/close`), then exit.
    Close,
}

/// Work finished by a driver's helper threads (terminals it runs for an ACP agent).
pub enum Note {
    /// A complete line to write to the harness (a late JSON-RPC reply).
    Write(String),
    /// A terminal's output changed or it exited.
    Terminal(String),
    /// A terminal sign-in ended with this exit code.
    Login { method_id: String, code: Option<i32>, confirm: bool },
    /// The grace a cancelled `authenticate` (this request id) had to end is over.
    CancelGrace(u64),
    /// The harness's log says the model turned the request down, and why (`Driver::log`).
    Refused(String),
}

/// What a line of a harness's stderr is, for one that logs there (`Driver::log`).
#[derive(Debug, PartialEq)]
pub enum Logged {
    /// The model turned the request down, and why.
    Refused(String),
    /// Its ordinary log, of no use to anyone here.
    Routine,
    /// Anything else, kept to say why the harness exited.
    Other,
}

pub enum Input {
    Line(String),
    Cmd(Cmd),
    Note(Note),
    Eof,
}

/// A protocol driver. It runs on the session's driver thread.
pub trait Driver: Send + 'static {
    /// Called once, before any line arrives (handshakes go here).
    fn start(&mut self, _io: &mut Io) {}
    fn line(&mut self, line: &str, io: &mut Io);
    fn command(&mut self, cmd: Cmd, io: &mut Io);
    fn note(&mut self, _note: Note, _io: &mut Io) {}
    /// Reads the harness's stderr, for one that says there why a request failed. A refusal
    /// arrives as `Note::Refused`.
    fn log(&self) -> Option<fn(&str) -> Logged> {
        None
    }
    /// The harness exited: end anything the driver started for it.
    fn stop(&mut self) {}
    /// Waits until what `stop` ended is gone.
    fn stopped(&mut self) {}
}

pub struct Wiring {
    pub thread_id: usize,
    pub generation: u64,
    pub events: mpsc::SyncSender<AgentMsg>,
    pub waker: Option<Waker>,
}

impl Wiring {
    pub fn emit(&self, event: AgentEvent) -> bool {
        let sent = self.events.send(AgentMsg { thread_id: self.thread_id, generation: self.generation, event }).is_ok();
        if let Some(wake) = &self.waker {
            wake();
        }
        sent
    }
}

/// A driver's outlets: the harness's stdin, the UI, and its own inbox (for helper threads).
pub struct Io {
    stdin: Sender<String>,
    wiring: Wiring,
    inbox: Sender<Input>,
}

impl Io {
    pub fn write(&self, line: String) {
        let _ = self.stdin.send(line);
    }

    pub fn send(&self, v: &Value) {
        self.write(v.to_string());
    }

    pub fn emit(&self, event: AgentEvent) {
        self.wiring.emit(event);
    }

    pub fn inbox(&self) -> Sender<Input> {
        self.inbox.clone()
    }
}

#[cfg(test)]
impl Io {
    /// Outlets for feeding a driver fixture lines in a test: what it emits arrives on the
    /// receiver; what it writes to the harness is dropped.
    pub fn for_test() -> (Io, mpsc::Receiver<AgentMsg>) {
        let (io, _, rx) = Self::for_test_wire();
        (io, rx)
    }

    pub fn for_test_wire() -> (Io, mpsc::Receiver<String>, mpsc::Receiver<AgentMsg>) {
        let (stdin, sent) = mpsc::channel();
        let (events, rx) = mpsc::sync_channel(super::EVENT_QUEUE);
        let (inbox, _) = mpsc::channel();
        (Io { stdin, wiring: Wiring { thread_id: 0, generation: 0, events, waker: None }, inbox }, sent, rx)
    }
}

/// The UI's handle on a running harness.
#[derive(Clone)]
pub struct Conn {
    inbox: Sender<Input>,
    pub(super) process: Arc<Process>,
}

pub(super) struct Process {
    pid: u32,
    state: Mutex<ProcessState>,
    /// Its driver ended what Molly ran for it (`Driver::stop`).
    released: AtomicBool,
}

struct ProcessState {
    child: Child,
    gone: bool,
    /// Ends it should Molly be gone first.
    #[cfg(unix)]
    held: Option<super::guard::Held>,
}

impl Process {
    fn observe_exit(&self) -> std::io::Result<(Option<ExitStatus>, bool)> {
        let mut state = self.state.lock().unwrap_or_else(|e| e.into_inner());
        let status = state.child.try_wait()?;
        if status.is_some() && !state.gone {
            #[cfg(unix)]
            {
                // SAFETY: signal zero only checks for members of the child's process group.
                state.gone = unsafe { libc::killpg(self.pid as libc::pid_t, 0) } != 0
                    && std::io::Error::last_os_error().raw_os_error() == Some(libc::ESRCH);
                if state.gone {
                    state.held = None;
                }
            }
            #[cfg(not(unix))]
            {
                #[cfg(windows)]
                jobs::forget(self.pid);
                state.gone = true;
            }
        }
        Ok((status, state.gone))
    }

    pub(super) fn finished(&self) -> bool {
        self.observe_exit().is_ok_and(|(_, gone)| gone)
    }

    /// Whether nothing of it runs any more. What has ended may still wait to be collected.
    fn ended(&self) -> bool {
        self.observe_exit()
            .is_ok_and(|(status, gone)| (gone && cfg!(unix)) || (status.is_some() && !group_runs(self.pid)))
    }

    fn wait_for_exit(&self, output_error: &OnceLock<(String, Instant)>) -> std::io::Result<ExitStatus> {
        loop {
            if let (Some(status), _) = self.observe_exit()? {
                return Ok(status);
            }
            if output_error.get().is_some_and(|(_, since)| since.elapsed() >= PIPE_DRAIN) {
                self.kill_all();
            }
            std::thread::sleep(WATCH_POLL);
        }
    }

    fn signal(&self, signal: &str) {
        let mut state = self.state.lock().unwrap_or_else(|e| e.into_inner());
        if !state.gone && !kill_group(self.pid, signal) {
            let _ = state.child.kill();
        }
    }

    /// Ends the harness and every command it started, including those in groups of their own,
    /// which it returns: they may take a moment to be gone.
    fn kill_all(&self) -> Vec<strays::Stray> {
        let mut state = self.state.lock().unwrap_or_else(|e| e.into_inner());
        if state.gone {
            return Vec::new();
        }
        // Held still, it can't start anything more while its commands are looked up; once it
        // is gone they no longer lead back to it.
        kill_group(self.pid, "-STOP");
        let strays = strays::of(self.pid);
        if !kill_group(self.pid, "-KILL") {
            let _ = state.child.kill();
        }
        for stray in &strays {
            stray.signal("-KILL");
        }
        strays
    }

    pub(super) fn shutdown_all(processes: Vec<Arc<Self>>) {
        Self::end_within(processes, Vec::new(), QUIT_GRACE);
    }

    /// Ends the harnesses, every command they started and the `strays` known already: those that
    /// don't within `grace` are made to. Returns the commands that may take a moment to be gone.
    fn end_within(
        mut processes: Vec<Arc<Self>>,
        mut strays: Vec<strays::Stray>,
        grace: Duration,
    ) -> Vec<strays::Stray> {
        processes.retain(|p| !p.finished());
        strays.extend(processes.iter().flat_map(|p| strays::of(p.pid)));
        for process in &processes {
            process.signal("-TERM");
        }
        for stray in &strays {
            stray.signal("-TERM");
        }
        let grace = Instant::now() + grace;
        Self::wait_until(&mut processes, grace);
        loop {
            strays.retain(|stray| !stray.ended());
            if strays.is_empty() || Instant::now() >= grace {
                break;
            }
            std::thread::sleep(EXIT_POLL);
        }
        let started_since: Vec<_> = processes.iter().flat_map(|process| process.kill_all()).collect();
        for stray in &strays {
            stray.signal("-KILL");
        }
        strays.extend(started_since);
        Self::wait_until(&mut processes, Instant::now() + QUIT_REAP);
        for process in &processes {
            eprintln!("Molly could not confirm provider process group {} exited.", process.pid);
        }
        strays
    }

    fn wait_until(processes: &mut Vec<Arc<Self>>, deadline: Instant) {
        loop {
            processes.retain(|p| !p.finished());
            let remaining = deadline.saturating_duration_since(Instant::now());
            if processes.is_empty() || remaining.is_zero() {
                return;
            }
            std::thread::sleep(EXIT_POLL.min(remaining));
        }
    }
}

/// Commands a harness started in process groups of their own, which a signal to the harness's
/// group misses. One that detached fully (its parent gone) is no longer the harness's.
mod strays {
    pub(super) struct Stray {
        pid: u32,
        group: u32,
        /// When it started, so a reused id is never signalled.
        start: u64,
    }

    impl Stray {
        pub(super) fn running(&self) -> bool {
            info(self.pid).is_some_and(|(_, _, start)| start == self.start)
        }

        /// Whether it is gone, with everything in the group it leads.
        pub(super) fn ended(&self) -> bool {
            match info(self.pid) {
                // Its number is another program's: that takes an empty group.
                Some((_, _, start)) => start != self.start,
                None => !self.left_running(),
            }
        }

        /// Whether it is gone, but something in the group it leads runs on.
        fn left_running(&self) -> bool {
            self.group == self.pid && info(self.pid).is_none() && super::group_runs(self.pid)
        }

        pub(super) fn signal(&self, signal: &str) {
            // Only its own group: another's may hold processes the harness didn't start.
            if self.left_running() {
                super::kill_group(self.pid, signal);
            } else if self.running() && !(self.group == self.pid && super::kill_group(self.pid, signal)) {
                #[cfg(unix)]
                if let (Ok(pid), Some(signal)) = (libc::pid_t::try_from(self.pid), super::signal_number(signal)) {
                    // SAFETY: kill only reads its two integer arguments; `pid` is a live process.
                    unsafe { libc::kill(pid, signal) };
                }
            }
        }
    }

    /// Whether something in the process group still runs, other than what waits to be collected.
    #[cfg(target_os = "linux")]
    pub(super) fn in_group(group: u32) -> bool {
        pids().into_iter().filter_map(info).any(|(_, of, _)| of == group)
    }

    /// Every descendant of `root` outside its process group.
    pub(super) fn of(root: u32) -> Vec<Stray> {
        let all: Vec<_> = pids().into_iter().filter_map(|pid| Some((pid, info(pid)?))).collect();
        let mut family = std::collections::HashSet::from([root]);
        loop {
            let before = family.len();
            family.extend(
                all.iter().filter(|(_, (parent, ..))| family.contains(parent)).map(|(pid, _)| *pid).collect::<Vec<_>>(),
            );
            if family.len() == before {
                break;
            }
        }
        all.into_iter()
            .filter(|&(pid, (_, group, _))| pid > 1 && pid != root && group != root && family.contains(&pid))
            .map(|(pid, (_, group, start))| Stray { pid, group, start })
            .collect()
    }

    #[cfg(any(target_os = "macos", target_os = "linux"))]
    fn pids() -> Vec<u32> {
        crate::terminal::all_pids().into_iter().filter_map(|pid| u32::try_from(pid).ok()).collect()
    }

    /// A process's parent, group and start time.
    #[cfg(target_os = "macos")]
    fn info(pid: u32) -> Option<(u32, u32, u64)> {
        let size = size_of::<libc::proc_bsdinfo>() as libc::c_int;
        // SAFETY: all-zero is a valid `proc_bsdinfo`, and the call writes at most `size` bytes to it.
        let (read, info) = unsafe {
            let mut info: libc::proc_bsdinfo = std::mem::zeroed();
            let read = libc::proc_pidinfo(pid as libc::c_int, libc::PROC_PIDTBSDINFO, 0, (&raw mut info).cast(), size);
            (read, info)
        };
        (read == size && info.pbi_status != libc::SZOMB).then_some((
            info.pbi_ppid,
            info.pbi_pgid,
            info.pbi_start_tvsec * 1_000_000 + info.pbi_start_tvusec,
        ))
    }

    #[cfg(target_os = "linux")]
    fn info(pid: u32) -> Option<(u32, u32, u64)> {
        let stat = std::fs::read_to_string(format!("/proc/{pid}/stat")).ok()?;
        // The command name, in parentheses, may itself hold spaces and parentheses.
        let fields: Vec<&str> = stat.rsplit_once(')')?.1.split_whitespace().collect();
        (*fields.first()? != "Z").then_some(())?;
        Some((fields.get(1)?.parse().ok()?, fields.get(2)?.parse().ok()?, fields.get(19)?.parse().ok()?))
    }

    // A Windows job already holds everything the harness started.
    #[cfg(not(any(target_os = "macos", target_os = "linux")))]
    fn pids() -> Vec<u32> {
        Vec::new()
    }

    #[cfg(not(any(target_os = "macos", target_os = "linux")))]
    fn info(_pid: u32) -> Option<(u32, u32, u64)> {
        None
    }
}

/// An empty folder of Molly's own, for an agent that is only asked something.
pub(crate) struct ProbeDir(PathBuf);

/// One this old was left behind when Molly was cut off.
const PROBE_LEFT: Duration = Duration::from_secs(24 * 60 * 60);

impl ProbeDir {
    pub(crate) fn new(kind: &str) -> std::io::Result<Self> {
        let place = Self::place().ok_or_else(|| std::io::Error::other("Molly has no folder of its own"))?;
        Self::within(&place, kind)
    }

    /// In Molly's own data (the temporary folder in tests, which keep out of that).
    pub(crate) fn place() -> Option<PathBuf> {
        if cfg!(test) {
            return Some(std::env::temp_dir().join(format!("molly-test-empty-{}", std::process::id())));
        }
        rune::dirs::AppDirs::new(crate::store::APP_ID).map(|dirs| dirs.data().join("empty"))
    }

    fn within(place: &Path, kind: &str) -> std::io::Result<Self> {
        #[cfg_attr(not(unix), allow(unused_mut))]
        let mut private = std::fs::DirBuilder::new();
        #[cfg(unix)]
        std::os::unix::fs::DirBuilderExt::mode(&mut private, 0o700);
        if let Some(data) = place.parent() {
            std::fs::create_dir_all(data)?;
        }
        match private.create(place) {
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => {}
            made => made?,
        }
        for left in std::fs::read_dir(place)?.flatten() {
            let old = left
                .metadata()
                .and_then(|m| m.modified())
                .is_ok_and(|at| at.elapsed().is_ok_and(|age| age > PROBE_LEFT));
            if old && left.file_name().to_string_lossy().starts_with("molly-") {
                let _ = std::fs::remove_dir_all(left.path());
            }
        }
        let path = place.join(format!("molly-{kind}-{}", uuid::Uuid::now_v7()));
        private.create(&path)?;
        Ok(Self(path))
    }

    pub(crate) fn path(&self) -> &Path {
        &self.0
    }
}

impl Drop for ProbeDir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

struct ProbeGroups {
    accepting: bool,
    active: Vec<u32>,
}

impl ProbeGroups {
    const fn new() -> Mutex<Self> {
        Mutex::new(Self { accepting: true, active: Vec::new() })
    }

    fn shutdown(groups: &Mutex<Self>) {
        let mut groups = groups.lock().unwrap_or_else(|e| e.into_inner());
        groups.accepting = false;
        for pid in groups.active.drain(..) {
            kill_group(pid, "-KILL");
        }
    }
}

static PROBE_GROUPS: Mutex<ProbeGroups> = ProbeGroups::new();

pub(crate) fn shutdown_probes() {
    ProbeGroups::shutdown(&PROBE_GROUPS);
}

/// The agents started only to ask what they can do, which close again by themselves.
pub(crate) fn probes() -> Vec<u32> {
    PROBE_GROUPS.lock().unwrap_or_else(|e| e.into_inner()).active.clone()
}

pub(crate) struct ProbeChild(pub Child, &'static Mutex<ProbeGroups>);

impl ProbeChild {
    pub fn spawn(cmd: &mut Command) -> std::io::Result<Self> {
        Self::spawn_in(cmd, &PROBE_GROUPS)
    }

    fn spawn_in(cmd: &mut Command, groups: &'static Mutex<ProbeGroups>) -> std::io::Result<Self> {
        let mut registry = groups.lock().unwrap_or_else(|e| e.into_inner());
        if !registry.accepting {
            return Err(std::io::Error::new(std::io::ErrorKind::Interrupted, "Molly is quitting"));
        }
        let child = spawn_group(cmd)?;
        registry.active.push(child.id());
        Ok(Self(child, groups))
    }
}

impl Drop for ProbeChild {
    fn drop(&mut self) {
        {
            let mut groups = self.1.lock().unwrap_or_else(|e| e.into_inner());
            let pid = self.0.id();
            if let Some(i) = groups.active.iter().position(|&active| active == pid) {
                groups.active.swap_remove(i);
                if !kill_group(pid, "-KILL") {
                    let _ = self.0.kill();
                }
            }
        }
        let _ = self.0.wait();
    }
}

#[cfg(all(test, unix))]
#[test]
fn the_empty_folder_is_closed_to_others_and_old_ones_go() {
    use std::os::unix::fs::PermissionsExt;
    let place = std::env::temp_dir().join(format!("molly-empty-{}/data/empty", std::process::id()));
    let first = ProbeDir::within(&place, "ask").unwrap();
    for folder in [&place, first.path()] {
        assert_eq!(std::fs::metadata(folder).unwrap().permissions().mode() & 0o777, 0o700, "{folder:?}");
    }
    let old = place.join("molly-ask-old");
    std::fs::create_dir(&old).unwrap();
    let long_ago = std::time::SystemTime::now() - 2 * PROBE_LEFT;
    std::fs::File::open(&old).unwrap().set_modified(long_ago).unwrap();
    let second = ProbeDir::within(&place, "ask").unwrap();
    assert!(!old.exists() && first.path().is_dir() && second.path().is_dir());
    drop((first, second));
    assert_eq!(std::fs::read_dir(&place).unwrap().count(), 0);
    std::fs::remove_dir_all(place.ancestors().nth(2).unwrap()).unwrap();
}

#[cfg(all(test, unix))]
#[test]
fn an_agent_started_to_ask_is_known_until_it_closes() {
    let probe = ProbeChild::spawn(Command::new("/bin/sleep").arg("60")).unwrap();
    let pid = probe.0.id();
    assert!(probes().contains(&pid));
    drop(probe);
    assert!(!probes().contains(&pid));
}

#[cfg(all(test, unix))]
#[test]
fn quit_stops_an_in_flight_probe_and_its_helper() {
    use std::os::unix::process::ExitStatusExt;
    use std::time::Duration;

    static GROUPS: Mutex<ProbeGroups> = ProbeGroups::new();
    let mut cmd = Command::new("/bin/sh");
    cmd.args(["-c", "/bin/sleep 60 & echo $!; wait"]).stdout(Stdio::piped());
    let mut probe = ProbeChild::spawn_in(&mut cmd, &GROUPS).unwrap();
    let mut stdout = BufReader::new(probe.0.stdout.take().unwrap());
    let (send, received) = mpsc::channel();
    std::thread::spawn(move || {
        let mut line = String::new();
        stdout.read_line(&mut line).unwrap();
        if send.send(Some(line.trim().parse::<libc::pid_t>().unwrap())).is_ok() {
            line.clear();
            assert_eq!(stdout.read_line(&mut line).unwrap(), 0);
            let _ = send.send(None);
        }
    });
    let deadline = Duration::from_secs(5);
    let helper = received.recv_timeout(deadline).unwrap().unwrap();
    // SAFETY: getpgid only reads the group of the supplied PID.
    assert_eq!(unsafe { libc::getpgid(helper) }, probe.0.id() as libc::pid_t);
    assert!(probe.0.try_wait().unwrap().is_none());

    ProbeGroups::shutdown(&GROUPS);

    assert_eq!(received.recv_timeout(deadline).unwrap(), None);
    assert_eq!(probe.0.wait().unwrap().signal(), Some(libc::SIGKILL));
    assert!(matches!(ProbeChild::spawn_in(&mut cmd, &GROUPS),
        Err(e) if e.kind() == std::io::ErrorKind::Interrupted));
}

#[cfg(all(test, unix))]
#[test]
fn quit_escalates_term_resistant_providers_and_reaps_the_leaders() {
    use std::os::unix::process::ExitStatusExt;

    struct Ready(Sender<u32>);
    impl Driver for Ready {
        fn line(&mut self, line: &str, _io: &mut Io) {
            if let Ok(pid) = line.parse() {
                let _ = self.0.send(pid);
            }
        }
        fn command(&mut self, _cmd: Cmd, _io: &mut Io) {}
    }

    let mut hub = super::Hub::default();
    let mut start = |id, script| {
        let (tx, rx) = mpsc::channel();
        let mut cmd = crate::desktop::command("/bin/sh");
        cmd.args(["-c", script]);
        let (_, conn) = hub.spawn_conn(id, cmd, Box::new(Ready(tx)), &crate::trust::Cleared::for_test()).unwrap();
        let process = conn.process.clone();
        let ready = rx.recv_timeout(Duration::from_secs(5)).unwrap();
        let mut session = super::Session::new("claude");
        session.conn = Some(conn);
        hub.sessions.insert(id, session);
        (process, ready)
    };
    let (stubborn, leader) = start(1, "trap '' TERM; echo $$; read ignored");
    let (graceful, helper) = start(
        2,
        r#"
trap 'exit 0' TERM
/bin/sh -c 'trap "" TERM; echo $$; read ignored </dev/null; while :; do /bin/sleep 60; done' &
wait
"#,
    );
    assert_eq!(stubborn.pid, leader);
    assert_ne!(graceful.pid, helper);
    // SAFETY: getpgid only reads the group of the supplied PID.
    assert_eq!(unsafe { libc::getpgid(helper as libc::pid_t) }, graceful.pid as libc::pid_t);
    hub.close(2);

    hub.shutdown();

    let status = |process: &Process| process.observe_exit().unwrap().0.expect("leader reaped on quit");
    assert_eq!(status(&stubborn).signal(), Some(libc::SIGKILL));
    assert!(status(&graceful).success(), "the other leader handled SIGTERM");
    for pid in [stubborn.pid, graceful.pid] {
        // SAFETY: waitpid with a null status pointer only observes/reaps this child.
        assert_eq!(unsafe { libc::waitpid(pid as libc::pid_t, std::ptr::null_mut(), libc::WNOHANG) }, -1);
        assert_eq!(std::io::Error::last_os_error().raw_os_error(), Some(libc::ECHILD));
    }
    let helper = helper.to_string();
    let deadline = Instant::now() + Duration::from_secs(2);
    loop {
        let out = crate::desktop::command("/bin/ps").args(["-o", "stat=", "-p", &helper]).output().unwrap();
        let state = String::from_utf8_lossy(&out.stdout);
        if state.trim().is_empty() || state.trim_start().starts_with('Z') {
            break;
        }
        assert!(Instant::now() < deadline, "the TERM-resistant helper {helper} survived");
        std::thread::sleep(EXIT_POLL);
    }
}

#[cfg(all(test, any(target_os = "macos", target_os = "linux")))]
#[test]
fn stopping_and_quitting_reach_commands_in_their_own_groups() {
    struct Ready(Sender<libc::pid_t>);
    impl Driver for Ready {
        fn line(&mut self, line: &str, _io: &mut Io) {
            if let Ok(pid) = line.parse() {
                let _ = self.0.send(pid);
            }
        }
        fn command(&mut self, _cmd: Cmd, _io: &mut Io) {}
    }
    // `set -m` gives each job its own process group, as agents' shell tools do.
    let start = |script: &str| {
        let (tx, rx) = mpsc::channel();
        let mut cmd = crate::desktop::command("/bin/bash");
        cmd.args(["-c", script]);
        let (events, received) = mpsc::sync_channel(super::EVENT_QUEUE);
        let conn = Conn::spawn(
            cmd,
            Box::new(Ready(tx)),
            Wiring { thread_id: 0, generation: 0, events, waker: None },
            &crate::trust::Cleared::for_test(),
        )
        .unwrap();
        let helper = rx.recv_timeout(Duration::from_secs(5)).unwrap();
        // SAFETY: getpgid only reads the group of the supplied PID.
        assert_eq!(unsafe { libc::getpgid(helper) }, helper, "the command leads its own group");
        (conn, helper, received)
    };
    let ends = |pid: libc::pid_t| {
        let deadline = Instant::now() + Duration::from_secs(3);
        // SAFETY: signal zero only checks whether the process exists.
        while unsafe { libc::kill(pid, 0) } == 0 {
            if Instant::now() >= deadline {
                // SAFETY: the test's own helper, still running.
                unsafe { libc::kill(pid, libc::SIGKILL) };
                return false;
            }
            std::thread::sleep(EXIT_POLL);
        }
        true
    };
    let (conn, helper, _events) = start("set -m; /bin/sleep 60 & echo $!; wait");
    conn.kill();
    assert!(ends(helper), "force stop left {helper} running");

    let (conn, helper, _events) =
        start("set -m; (trap '' TERM; exec /bin/sleep 60) & trap 'exit 0' TERM; echo $!; wait");
    Process::shutdown_all(vec![conn.process.clone()]);
    assert!(ends(helper), "quitting left {helper} running");

    // Nothing may look at the folder they work in, or take it away, before they are gone.
    let deaf =
        "set -m; (trap '' TERM; exec /bin/sleep 60 >/dev/null 2>&1) & trap '' TERM; echo $!; while :; do wait; done";
    let ways: [(&str, fn(&Conn) -> Ending); 3] =
        [("kill", Conn::kill), ("terminate", Conn::terminate), ("end", |conn| conn.end(false))];
    let ending = ways.map(|(way, end)| {
        let (conn, helper, events) = start(deaf);
        KILLED_LATE.lock().unwrap().push((helper as u32, Duration::from_millis(800)));
        (way, end(&conn), conn, helper as u32, events)
    });
    let early = ending.map(|(way, ending, conn, helper, _events)| {
        ending.wait();
        (group_runs(conn.pid()) || group_runs(helper)).then_some(way)
    });
    assert_eq!(early, [None; 3], "something still runs after these");
}

#[cfg(all(test, target_os = "linux"))]
#[test]
fn what_a_command_starts_late_is_waited_for_too() {
    struct Ready(Sender<u32>);
    impl Driver for Ready {
        fn line(&mut self, line: &str, _io: &mut Io) {
            if let Ok(pid) = line.parse() {
                let _ = self.0.send(pid);
            }
        }
        fn command(&mut self, _cmd: Cmd, _io: &mut Io) {}
    }
    let (tx, rx) = mpsc::channel();
    let mut cmd = crate::desktop::command("/bin/bash");
    // The command's leader listens when asked to end. What it starts once the chat is closing doesn't.
    cmd.args([
        "-c",
        "set -m; /bin/bash -c 'sleep 0.6; (trap \"\" TERM; exec sleep 60) & wait' >/dev/null 2>&1 & echo $!; sleep 1.2",
    ]);
    let (events, _received) = mpsc::sync_channel(super::EVENT_QUEUE);
    let conn = Conn::spawn(
        cmd,
        Box::new(Ready(tx)),
        Wiring { thread_id: 0, generation: 0, events, waker: None },
        &crate::trust::Cleared::for_test(),
    )
    .unwrap();
    let command = rx.recv_timeout(Duration::from_secs(5)).unwrap();
    conn.end(true).wait();
    let runs = group_runs(command);
    if runs {
        kill_group(command, "-KILL");
    }
    assert!(!runs, "what the command started still runs");
}

impl Conn {
    /// Every agent that works in a folder starts here, and none without leave to.
    pub fn spawn(
        mut cmd: Command,
        driver: Box<dyn Driver>,
        wiring: Wiring,
        cleared: &crate::trust::Cleared,
    ) -> std::io::Result<Conn> {
        if !cleared.fits(&cmd) {
            return Err(std::io::Error::other("its folder isn’t trusted"));
        }
        cmd.stdout(Stdio::piped()).stderr(Stdio::piped()).stdin(Stdio::piped());
        let mut child = spawn_group(&mut cmd)?;
        let pid = child.id();
        let stdout = child.stdout.take().expect("piped stdout");
        let stderr = child.stderr.take().expect("piped stderr");
        let mut pipe = child.stdin.take().expect("piped stdin");
        let process = Arc::new(Process {
            pid,
            state: Mutex::new(ProcessState {
                child,
                gone: false,
                #[cfg(unix)]
                held: Some(super::guard::hold(pid)),
            }),
            released: AtomicBool::new(false),
        });

        let (stdin_tx, stdin_rx) = mpsc::channel::<String>();
        std::thread::Builder::new().name("molly-agent-stdin".into()).spawn(move || {
            for line in stdin_rx {
                if pipe.write_all(line.as_bytes()).is_err() || pipe.write_all(b"\n").is_err() || pipe.flush().is_err() {
                    break;
                }
            }
        })?;

        let tail: Arc<Mutex<VecDeque<String>>> = Arc::new(Mutex::new(VecDeque::new()));
        let tail_w = tail.clone();
        let (reading, readers) = mpsc::channel::<()>();
        let stderr_reading = reading.clone();
        let (inbox, rx) = mpsc::channel::<Input>();
        let (reads_log, refusals) = (driver.log(), inbox.clone());
        std::thread::Builder::new().name("molly-agent-stderr".into()).spawn(move || {
            let _ = each_line(
                stderr,
                STDERR_BYTES,
                || {},
                |bytes, truncated| {
                    let line = String::from_utf8_lossy(bytes);
                    let line = line.trim_end_matches('\r');
                    let refused = match reads_log.map_or(Logged::Other, |read| read(line)) {
                        Logged::Routine => return true,
                        Logged::Refused(why) => Some(why),
                        Logged::Other => None,
                    };
                    if let Some(why) = &refused {
                        let _ = refusals.send(Input::Note(Note::Refused(why.clone())));
                    }
                    let line = refused.as_deref().unwrap_or(line);
                    let line = match (line.char_indices().nth(STDERR_LINE), truncated) {
                        (Some((i, _)), _) => format!("{}…", &line[..i]),
                        (None, true) => format!("{line}…"),
                        (None, false) => line.to_owned(),
                    };
                    let mut t = tail_w.lock().unwrap_or_else(|e| e.into_inner());
                    if t.len() == STDERR_TAIL {
                        t.pop_front();
                    }
                    t.push_back(line);
                    true
                },
            );
            drop(stderr_reading);
        })?;

        // Only stdout takes a slot. Commands (especially Stop) must never wait on
        // the UI thread behind a full pipe, even while the driver waits for Rune.
        let (slots, occupied) = mpsc::sync_channel::<()>(128);
        let lines = inbox.clone();
        let output_error = Arc::new(OnceLock::new());
        let stdout_error = output_error.clone();
        let stdout_process = process.clone();
        std::thread::Builder::new().name("molly-agent-stdout".into()).spawn(move || {
            let oversized = || {
                let _ = stdout_error.set(("The agent sent a line longer than 8 MiB.".to_owned(), Instant::now()));
            };
            if let Err(e) = each_line(stdout, STDOUT_BYTES, oversized, |bytes, truncated| {
                if truncated {
                    stdout_process.signal("-KILL");
                    return false;
                }
                let line = String::from_utf8_lossy(bytes);
                let line = line.trim_end_matches('\r');
                line.trim().is_empty() || (slots.send(()).is_ok() && lines.send(Input::Line(line.to_owned())).is_ok())
            }) {
                let _ = stdout_error.set((format!("Couldn’t read what the agent sent: {e}"), Instant::now()));
                stdout_process.signal("-KILL");
            }
            let _ = lines.send(Input::Eof);
            drop(reading);
        })?;

        let (exited, exit) = mpsc::channel();
        let watcher_process = process.clone();
        let watcher_inbox = inbox.clone();
        std::thread::Builder::new().name("molly-agent-exit".into()).spawn(move || {
            let code = match watcher_process.wait_for_exit(&output_error) {
                Ok(status) => status.code(),
                Err(e) => {
                    let _ = output_error.set((format!("Couldn’t tell whether the agent ended: {e}"), Instant::now()));
                    None
                }
            };
            watcher_process.signal("-KILL");
            // Let the final protocol messages land before reporting exit, but don't
            // wait forever on a pipe inherited by a process outside the group.
            let _ = readers.recv_timeout(PIPE_DRAIN);
            let stderr = tail.lock().unwrap_or_else(|e| e.into_inner()).iter().cloned().collect::<Vec<_>>().join("\n");
            let error = output_error.get().map(|(text, _)| text.clone());
            let _ = exited.send((code, stderr, error));
            let _ = watcher_inbox.send(Input::Eof);
        })?;

        let mut io = Io { stdin: stdin_tx, wiring, inbox: inbox.clone() };
        let conn = Conn { inbox, process };
        let ended = conn.process.clone();
        let mut driver = driver;
        std::thread::Builder::new().name("molly-agent-driver".into()).spawn(move || {
            driver.start(&mut io);
            for input in rx.iter() {
                match input {
                    Input::Line(line) => {
                        let _ = occupied.recv();
                        driver.line(&line, &mut io);
                    }
                    Input::Cmd(cmd) => driver.command(cmd, &mut io),
                    Input::Note(Note::Write(line)) => io.write(line),
                    Input::Note(note) => driver.note(note, &mut io),
                    Input::Eof => break,
                }
            }
            driver.stop();
            drop(io.stdin);
            if let Ok((code, stderr, error)) = exit.recv() {
                if let Some(text) = error {
                    io.wiring.emit(AgentEvent::Notice { text, error: true });
                }
                io.wiring.emit(AgentEvent::Exited { code, stderr });
            }
            // The chat needn't wait for this to say that the agent is gone.
            driver.stopped();
            ended.released.store(true, Ordering::Release);
        })?;

        Ok(conn)
    }

    /// A harness that never answers, for scenes and tests: it has already exited.
    pub(super) fn silent() -> std::io::Result<Conn> {
        let (program, args): (_, &[&str]) = if cfg!(windows) { ("cmd", &["/C", "exit"]) } else { ("true", &[]) };
        let child = Command::new(program)
            .args(args)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()?;
        let process = Arc::new(Process {
            pid: child.id(),
            state: Mutex::new(ProcessState {
                child,
                gone: true,
                #[cfg(unix)]
                held: None,
            }),
            released: AtomicBool::new(true),
        });
        Ok(Conn { inbox: mpsc::channel().0, process })
    }

    pub fn send(&self, cmd: Cmd) -> bool {
        self.inbox.send(Input::Cmd(cmd)).is_ok()
    }

    /// The harness's process id (also its process group's).
    pub fn pid(&self) -> u32 {
        self.process.pid
    }

    /// Asks the harness to end, and ends it once it has had time to.
    pub(crate) fn terminate(&self) -> Ending {
        self.process.signal("-TERM");
        self.ending(|process| {
            let mut left = vec![process];
            Process::wait_until(&mut left, Instant::now() + END_GRACE);
            left.iter().flat_map(|process| process.kill_all()).collect()
        })
    }

    /// Ends the harness and every command it started, for a chat that is done with it. One that
    /// was `asked` to close gets a moment to do it by itself.
    pub(super) fn end(&self, asked: bool) -> Ending {
        self.ending(move |process| {
            // Once it's gone, nothing leads to them any more.
            let strays = strays::of(process.pid);
            if asked {
                Process::wait_until(&mut vec![process.clone()], Instant::now() + CLOSE_GRACE);
            }
            Process::end_within(vec![process], strays, END_GRACE)
        })
    }

    /// Ends the harness at once, with every command it started.
    pub(crate) fn kill(&self) -> Ending {
        let strays = self.process.kill_all();
        self.ending(|_| strays)
    }

    /// The harness ended by itself: what Molly ran for it may take a moment more.
    pub(super) fn exited(&self) -> Ending {
        self.ending(|_| Vec::new())
    }

    /// `end` returns the commands to wait for, besides the harness and what Molly ran for it.
    fn ending(&self, end: impl FnOnce(Arc<Process>) -> Vec<strays::Stray> + Send + 'static) -> Ending {
        let process = self.process.clone();
        let (at_work, over) = mpsc::channel();
        let started = std::thread::Builder::new().name("molly-agent-end".into()).spawn(move || {
            let strays = end(process.clone());
            let gone = || {
                process.released.load(Ordering::Acquire) && process.ended() && strays.iter().all(strays::Stray::ended)
            };
            let deadline = Instant::now() + GONE_LIMIT;
            while !gone() && Instant::now() < deadline {
                std::thread::sleep(EXIT_POLL);
            }
            drop(at_work);
        });
        if started.is_err() {
            self.process.kill_all();
        }
        Ending(over)
    }
}

/// A harness on its way out.
pub(crate) struct Ending(mpsc::Receiver<()>);

impl Ending {
    /// Waits until it and the commands ended with it are gone: a few seconds, and more only when
    /// the system can't end one.
    pub(crate) fn wait(self) {
        let _ = self.0.recv();
    }

    pub(super) fn over(&self) -> bool {
        self.0.try_recv() == Err(mpsc::TryRecvError::Disconnected)
    }
}

#[cfg(unix)]
fn signal_number(signal: &str) -> Option<libc::c_int> {
    Some(match signal.trim_start_matches('-') {
        "TERM" => libc::SIGTERM,
        "KILL" => libc::SIGKILL,
        "STOP" => libc::SIGSTOP,
        "INT" => libc::SIGINT,
        "HUP" => libc::SIGHUP,
        _ => return None,
    })
}

/// Groups that end only this long after they're made to, as on a computer with too much to do (tests).
#[cfg(all(test, unix))]
pub(super) static KILLED_LATE: Mutex<Vec<(u32, Duration)>> = Mutex::new(Vec::new());

/// Starts `cmd` in a process group of its own (a job on Windows), so ending it ends what it started.
pub(super) fn spawn_group(cmd: &mut Command) -> std::io::Result<Child> {
    #[cfg(windows)]
    {
        jobs::spawn(cmd)
    }
    #[cfg(not(windows))]
    {
        #[cfg(unix)]
        cmd.process_group(0);
        cmd.spawn()
    }
}

/// Signals a whole process group (`-TERM`, `-KILL`, …). Returns whether it was delivered.
#[cfg(unix)]
pub fn kill_group(pid: u32, signal: &str) -> bool {
    let Some(sig) = signal_number(signal) else {
        return false;
    };
    let Ok(pgid) = libc::pid_t::try_from(pid) else {
        return false;
    };
    #[cfg(test)]
    if sig == libc::SIGKILL
        && let Some(&(_, late)) = KILLED_LATE.lock().unwrap().iter().find(|(group, _)| *group == pid)
    {
        std::thread::spawn(move || {
            std::thread::sleep(late);
            // SAFETY: as below.
            unsafe { libc::killpg(pgid, sig) };
        });
        return true;
    }
    // SAFETY: killpg only reads its two integer arguments.
    pgid > 1 && unsafe { libc::killpg(pgid, sig) } == 0
}

/// Windows has no process groups: the job holding the process stands in for one, and any
/// signal ends everything in it.
#[cfg(windows)]
pub fn kill_group(pid: u32, _signal: &str) -> bool {
    jobs::kill(pid)
}

#[cfg(not(any(unix, windows)))]
pub fn kill_group(_pid: u32, _signal: &str) -> bool {
    false
}

/// Whether anything in the process group (the job, on Windows) still runs. A signal only asks: what
/// it ends may write for a moment longer.
pub(super) fn group_runs(pid: u32) -> bool {
    #[cfg(unix)]
    {
        // SAFETY: signal zero only checks for members of the group.
        let there = libc::pid_t::try_from(pid).is_ok_and(|group| unsafe { libc::killpg(group, 0) } == 0);
        // Linux counts what has ended until its parent collects it, which can take seconds.
        // A look misses what starts during it, by a parent that ends before its turn. What was made
        // to end starts nothing more, so a second look sees that.
        #[cfg(target_os = "linux")]
        let there = there && (strays::in_group(pid) || strays::in_group(pid));
        there
    }
    #[cfg(windows)]
    {
        jobs::running(pid)
    }
    #[cfg(not(any(unix, windows)))]
    {
        let _ = pid;
        false
    }
}

#[cfg(all(test, unix))]
mod stream_tests {
    use super::*;
    use std::io::Read;

    struct Echo;

    impl Driver for Echo {
        fn line(&mut self, line: &str, io: &mut Io) {
            io.emit(AgentEvent::TextDelta(line.to_owned()));
        }

        fn command(&mut self, _cmd: Cmd, _io: &mut Io) {}
    }

    struct TestConn(Conn);

    impl Drop for TestConn {
        fn drop(&mut self) {
            self.0.kill();
        }
    }

    fn shell(script: &str) -> (TestConn, mpsc::Receiver<AgentMsg>) {
        let mut cmd = crate::desktop::command("/bin/sh");
        cmd.args(["-c", script]);
        let (events, received) = mpsc::sync_channel(super::super::EVENT_QUEUE);
        let wiring = Wiring { thread_id: 0, generation: 0, events, waker: None };
        (TestConn(Conn::spawn(cmd, Box::new(Echo), wiring, &crate::trust::Cleared::for_test()).unwrap()), received)
    }

    fn next(events: &mpsc::Receiver<AgentMsg>) -> AgentEvent {
        events.recv_timeout(Duration::from_secs(3)).unwrap().event
    }

    #[test]
    fn bounded_reader_keeps_a_prefix_and_drains_to_the_next_line() {
        let mut lines = Vec::new();
        let mut overflows = 0;
        let stream = (&b"\n"[..]).chain(std::io::repeat(b'x').take(STDERR_BYTES as u64 * 4)).chain(&b"\nlast"[..]);
        each_line(
            stream,
            STDERR_BYTES,
            || overflows += 1,
            |bytes, truncated| {
                lines.push((bytes.len(), truncated));
                true
            },
        )
        .unwrap();
        assert_eq!(lines, [(0, false), (STDERR_BYTES, true), (4, false)]);
        assert_eq!(overflows, 1);
    }

    #[test]
    fn oversized_provider_stdout_ends_the_connection_with_a_clear_error() {
        let (_conn, events) = shell("/usr/bin/head -c 8454144 /dev/zero; /bin/sleep 30");
        let AgentEvent::Notice { text, error: true } = next(&events) else {
            panic!("the oversized line must not reach the driver");
        };
        assert_eq!(text, "The agent sent a line longer than 8 MiB.");
        assert!(matches!(next(&events), AgentEvent::Exited { .. }));
    }

    #[test]
    fn oversized_provider_stderr_cannot_hide_the_next_diagnostic() {
        let (_conn, events) =
            shell("/usr/bin/head -c 262144 /dev/zero >&2; printf '\\nlast diagnostic\\n' >&2; exit 7");
        let AgentEvent::Exited { code, stderr } = next(&events) else {
            panic!("expected the provider to exit");
        };
        assert_eq!(code, Some(7));
        assert!(stderr.starts_with(&"\0".repeat(STDERR_LINE)));
        assert!(stderr.ends_with("…\nlast diagnostic"));
    }

    #[test]
    fn provider_exit_reaps_the_group_even_when_a_helper_keeps_stdout_open() {
        let (conn, events) = shell("/bin/sleep 30 & printf '%s\\n' \"$!\"; exit 17");
        let AgentEvent::TextDelta(helper) = next(&events) else {
            panic!("the last stdout line must arrive before the exit");
        };
        let AgentEvent::Exited { code, .. } = next(&events) else {
            panic!("expected the exit despite the still-open pipe");
        };
        assert_eq!(code, Some(17));
        assert_eq!(conn.0.process.observe_exit().unwrap().0.unwrap().code(), Some(17));
        let deadline = Instant::now() + Duration::from_secs(2);
        loop {
            let out = crate::desktop::command("/bin/ps").args(["-o", "stat=", "-p", &helper]).output().unwrap();
            let state = String::from_utf8_lossy(&out.stdout);
            if state.trim().is_empty() || state.trim_start().starts_with('Z') {
                break;
            }
            assert!(Instant::now() < deadline, "helper {helper} survived the provider");
            std::thread::sleep(EXIT_POLL);
        }
    }
}

/// Windows' counterpart of a process group: a job object per agent or agent terminal, which
/// everything it starts joins. Molly ends what is in the job, except apps with a window
/// (`open_apps`). Windows ends nothing by itself when the job is let go, since it would end those
/// too: `guard` does so when Molly is gone. For a program that asks to leave, see
/// `jobs::ENDS_WHAT_LEAVES`.
#[cfg(windows)]
pub mod jobs {
    use std::collections::{BTreeSet, HashMap};
    use std::io;
    use std::os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle};
    use std::process::{Child, Command};
    use std::sync::Mutex;
    use std::time::{Duration, Instant};

    use windows_sys::Win32::Foundation::{CloseHandle, FILETIME, HANDLE, INVALID_HANDLE_VALUE};
    use windows_sys::Win32::System::Diagnostics::ToolHelp::{
        CreateToolhelp32Snapshot, TH32CS_SNAPTHREAD, THREADENTRY32, Thread32First, Thread32Next,
    };
    use windows_sys::Win32::System::JobObjects::{
        AssignProcessToJobObject, CreateJobObjectW, IsProcessInJob, JOB_OBJECT_LIMIT_BREAKAWAY_OK,
        JOBOBJECT_BASIC_ACCOUNTING_INFORMATION, JOBOBJECT_EXTENDED_LIMIT_INFORMATION,
        JobObjectBasicAccountingInformation, JobObjectBasicProcessIdList, JobObjectExtendedLimitInformation,
        QueryInformationJobObject, SetInformationJobObject, TerminateJobObject,
    };

    use windows_sys::Win32::System::Threading::{
        GetProcessIdOfThread, GetProcessTimes, OpenProcess, OpenThread, PROCESS_QUERY_INFORMATION, PROCESS_TERMINATE,
        ResumeThread, THREAD_QUERY_LIMITED_INFORMATION, THREAD_SUSPEND_RESUME, TerminateProcess,
    };

    use crate::agent::{guard, open_apps};

    /// How long Molly goes on ending what an agent's commands still start, beside an app that stays.
    pub(crate) const SETTLES: Duration = Duration::from_millis(500);

    pub(crate) struct Job(HANDLE);
    // SAFETY: a job handle names a kernel object; any thread may use or close it.
    unsafe impl Send for Job {}

    impl Drop for Job {
        fn drop(&mut self) {
            // SAFETY: the handle came from CreateJobObjectW and is closed once, here.
            unsafe { CloseHandle(self.0) };
        }
    }

    impl Job {
        /// # Safety
        /// `handle` is to a job, and nobody else closes it.
        pub(in crate::agent) unsafe fn from_handle(handle: HANDLE) -> Self {
            Self(handle)
        }

        pub(in crate::agent) fn handle(&self) -> HANDLE {
            self.0
        }

        /// Ends everything in it, and gives that a moment to be gone.
        pub(crate) fn end(&self) {
            // SAFETY: the handle is live as long as `self`.
            unsafe { TerminateJobObject(self.0, 1) };
            for _ in 0..50 {
                if !self.running() {
                    return;
                }
                std::thread::sleep(std::time::Duration::from_millis(10));
            }
        }

        /// Whether anything in it still runs.
        fn running(&self) -> bool {
            // SAFETY: the handle is live as long as `self`, and `info` is a plain struct of the size passed.
            unsafe {
                let mut info: JOBOBJECT_BASIC_ACCOUNTING_INFORMATION = std::mem::zeroed();
                let read = QueryInformationJobObject(
                    self.0,
                    JobObjectBasicAccountingInformation,
                    (&raw mut info).cast(),
                    size_of_val(&info) as u32,
                    std::ptr::null_mut(),
                ) != 0;
                read && info.ActiveProcesses != 0
            }
        }
    }

    impl Job {
        /// The processes in it. `None` when Windows doesn't say.
        fn members(&self) -> Option<BTreeSet<u32>> {
            // Two counts of 32 bits, then the ids, each as wide as a pointer.
            const HEAD: usize = 8 / size_of::<usize>();
            let mut room = 256;
            loop {
                let mut list = vec![0usize; HEAD + room];
                // SAFETY: the handle is live as long as `self`, and `list` has the size passed. The
                // counts are at its start, where a `usize` is aligned for them.
                let (read, assigned, listed) = unsafe {
                    let read = QueryInformationJobObject(
                        self.0,
                        JobObjectBasicProcessIdList,
                        list.as_mut_ptr().cast(),
                        size_of_val(list.as_slice()) as u32,
                        std::ptr::null_mut(),
                    ) != 0;
                    let counts = list.as_ptr().cast::<u32>();
                    (read, *counts as usize, *counts.add(1) as usize)
                };
                if read && listed >= assigned {
                    return Some(list[HEAD..].iter().take(listed).map(|&pid| pid as u32).collect());
                }
                if assigned <= room || room > 1 << 16 {
                    return None;
                }
                room = assigned * 2;
            }
        }

        /// Ends those of its processes, the oldest first: a program would otherwise go on for a
        /// moment as if what it had started and waits for were done.
        fn end_members(&self, pids: impl Iterator<Item = u32>) {
            let mut members: Vec<_> = pids.filter_map(|pid| self.member(pid)).collect();
            members.sort_by_key(|(began, _)| *began);
            for (_, process) in &members {
                // SAFETY: the handle is live while borrowed, and was opened with the right to end it.
                unsafe { TerminateProcess(process.as_raw_handle(), 1) };
            }
        }

        /// One process and when it began, if it is still in the job: its number may be another
        /// program's by now.
        fn member(&self, pid: u32) -> Option<(u64, OwnedHandle)> {
            // SAFETY: the process handle is checked and owned, and names the same process
            // throughout. The times are plain structs.
            unsafe {
                let process = OpenProcess(PROCESS_QUERY_INFORMATION | PROCESS_TERMINATE, 0, pid);
                if process.is_null() {
                    return None;
                }
                let process = OwnedHandle::from_raw_handle(process);
                let mut inside = 0;
                if IsProcessInJob(process.as_raw_handle(), self.0, &mut inside) == 0 || inside == 0 {
                    return None;
                }
                let [mut began, mut ended, mut kernel, mut user]: [FILETIME; 4] = std::mem::zeroed();
                GetProcessTimes(process.as_raw_handle(), &mut began, &mut ended, &mut kernel, &mut user);
                Some((u64::from(began.dwHighDateTime) << 32 | u64::from(began.dwLowDateTime), process))
            }
        }
    }

    /// The job of an agent, of a command Molly runs for one, or of a Git that is stopped.
    struct Held {
        job: Job,
        /// What stays: apps with a window. Once found they do, also when their window closes.
        kept: BTreeSet<u32>,
        /// Ends it should Molly be gone first.
        _guarded: Option<guard::Held>,
    }

    impl Held {
        /// Ends what is in the job, except apps with a window. False when Windows refuses.
        fn end(&mut self) -> bool {
            let members = self.job.members();
            if let Some(members) = &members {
                self.kept = open_apps::among(members, &self.kept);
            }
            if self.kept.is_empty() {
                // SAFETY: the handle is live as long as `self`.
                return unsafe { TerminateJobObject(self.job.0, 1) } != 0;
            }
            self.job.end_members(members.into_iter().flatten().filter(|pid| !self.kept.contains(pid)));
            true
        }

        /// Whether nothing of the agent's runs any more. An app that stays isn't the agent's.
        fn over(&self) -> bool {
            !self.job.running()
                || !self.kept.is_empty() && self.job.members().is_some_and(|members| members.is_subset(&self.kept))
        }

        /// The same for one made to end, which what it started meanwhile is too.
        fn ended(&mut self) -> bool {
            self.over() || {
                self.end();
                self.over()
            }
        }
    }

    static JOBS: Mutex<Option<HashMap<u32, Held>>> = Mutex::new(None);
    /// Jobs made to end, until nothing in them runs but what stays. Locked before `JOBS`.
    static ENDING: Mutex<Vec<(u32, Held)>> = Mutex::new(Vec::new());

    /// Whether ending an agent, or a command Molly runs for one, also ends programs that asked to
    /// leave its job. Git for Windows' shell asks for everything it starts, so without this nothing
    /// run through Git Bash ends. With it, that ends as what `cmd` runs does, servers left in the
    /// background included, and so does a program that leaves on purpose, as a daemon may.
    const ENDS_WHAT_LEAVES: bool = true;

    /// Starts `cmd` in a job of its own, before it can start anything itself.
    pub(super) fn spawn(cmd: &mut Command) -> io::Result<Child> {
        spawn_with(cmd, allowing_breakaway)
    }

    fn spawn_with(cmd: &mut Command, inner: impl FnOnce(&Child) -> io::Result<Job>) -> io::Result<Child> {
        let mut child = crate::desktop::spawn_suspended(cmd)?;
        let job = if ENDS_WHAT_LEAVES {
            // As `in_two_jobs`, but the outer one alone will do: it ends the same programs, and an
            // agent is better off without the inner one than not started.
            around(&child, 0).inspect(|_| drop(inner(&child)))
        } else {
            allowing_breakaway(&child)
        };
        // An agent that can't be put in one still works.
        if let Ok(job) = job {
            keep(child.id(), job);
        }
        // Another program, such as an antivirus, may hold it still a moment longer.
        if let Err(error) = primary_thread(child.id()).and_then(|thread| let_go(&thread)) {
            forget(child.id());
            let _ = end_unstarted(&mut child, Child::kill);
            return Err(error);
        }
        Ok(child)
    }

    fn keep(pid: u32, job: Job) {
        // One with this number is long gone, but may have left something running.
        kill(pid);
        let guarded = guard::hold(&job);
        let held = Held { job, kept: BTreeSet::new(), _guarded: guarded };
        JOBS.lock().unwrap_or_else(|e| e.into_inner()).get_or_insert_with(HashMap::new).insert(pid, held);
    }

    /// Starts Git in a job before it can run, so that [`end_git`] can end what it starts.
    /// `check` is asked last thing: when it refuses, Git never runs. It never runs outside
    /// either job of [`in_two_jobs`]: when one can't be set up, it's ended and that is the error.
    pub(crate) fn spawn_stoppable(
        cmd: &mut Command,
        check: impl FnOnce() -> Result<(), String>,
    ) -> Result<(Child, Job), String> {
        spawn_stoppable_with(cmd, check, |child| in_two_jobs(child, allowing_breakaway), Child::kill)
    }

    /// Ends a Git that was stopped and what it started, except apps with a window, such as a browser
    /// it opened for a sign-in. Gives that a moment to be gone.
    pub(crate) fn end_git(job: Job) {
        let mut held = Held { job, kept: BTreeSet::new(), _guarded: None };
        for _ in 0..50 {
            if held.ended() {
                return;
            }
            std::thread::sleep(Duration::from_millis(10));
        }
    }

    /// Puts `child` in a job that nothing can leave, and in a second one inside it that programs may
    /// leave. One that asks to break away then starts, and is still in the outer job, which Stop
    /// ends. With one job, either such a program couldn't start or Stop would miss it, and miss what
    /// ordinary hooks start too: Git for Windows' own shell breaks away whenever it may.
    fn in_two_jobs(child: &Child, inner: impl FnOnce(&Child) -> io::Result<Job>) -> io::Result<Job> {
        let outer = around(child, 0)?;
        // It lasts as long as what's in it; only the outer one is needed to end that.
        inner(child)?;
        Ok(outer)
    }

    fn allowing_breakaway(child: &Child) -> io::Result<Job> {
        around(child, JOB_OBJECT_LIMIT_BREAKAWAY_OK)
    }

    fn spawn_stoppable_with(
        cmd: &mut Command,
        check: impl FnOnce() -> Result<(), String>,
        assign: impl FnOnce(&Child) -> io::Result<Job>,
        kill: impl FnMut(&mut Child) -> io::Result<()>,
    ) -> Result<(Child, Job), String> {
        let unprepared = |error: io::Error| {
            eprintln!("Molly could not prepare the Git process for cancellation: {error}");
            "Molly couldn’t start Git with Stop available. Try again or run Git in Terminal.".to_string()
        };
        let mut child = crate::desktop::spawn_suspended(cmd).map_err(|e| format!("Couldn't run Git: {e}"))?;
        let job = assign(&child);
        let started = match &job {
            Ok(_) => primary_thread(child.id()).map_err(unprepared).and_then(|thread| {
                check()?;
                resume(&thread).map_err(unprepared)
            }),
            Err(error) => Err(unprepared(io::Error::new(error.kind(), error.to_string()))),
        };
        match (started, job) {
            (Ok(()), Ok(job)) => Ok((child, job)),
            (started, job) => {
                if let Ok(job) = job {
                    job.end();
                }
                end_unstarted(&mut child, kill)?;
                Err(started.err().unwrap_or_default())
            }
        }
    }

    /// Ends a Git that never ran, trying again for a moment. Says so when it can't: the process
    /// does nothing, but only the person can clear it away then.
    fn end_unstarted(child: &mut Child, mut kill: impl FnMut(&mut Child) -> io::Result<()>) -> Result<(), String> {
        let mut failed = None;
        for _ in 0..50 {
            if matches!(child.try_wait(), Ok(Some(_))) {
                return Ok(());
            }
            failed = kill(child).err().or(failed);
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
        if matches!(child.try_wait(), Ok(Some(_))) {
            return Ok(());
        }
        let pid = child.id();
        eprintln!("Molly could not end the suspended process {pid}: {failed:?}");
        Err(format!(
            "Molly couldn’t start Git or close its process. End process {pid} in Task Manager, then try again."
        ))
    }

    fn primary_thread(pid: u32) -> io::Result<OwnedHandle> {
        // SAFETY: the snapshot and thread handles are checked and owned. The child stays alive
        // and suspended during the lookup, and the thread's owning PID is checked again after opening it.
        unsafe {
            let snapshot = CreateToolhelp32Snapshot(TH32CS_SNAPTHREAD, 0);
            if snapshot == INVALID_HANDLE_VALUE {
                return Err(io::Error::last_os_error());
            }
            let snapshot = OwnedHandle::from_raw_handle(snapshot);
            let mut entry = THREADENTRY32 { dwSize: size_of::<THREADENTRY32>() as u32, ..std::mem::zeroed() };
            let mut found = Thread32First(snapshot.as_raw_handle(), &mut entry);
            while found != 0 {
                if entry.th32OwnerProcessID == pid {
                    let thread =
                        OpenThread(THREAD_SUSPEND_RESUME | THREAD_QUERY_LIMITED_INFORMATION, 0, entry.th32ThreadID);
                    if thread.is_null() {
                        return Err(io::Error::last_os_error());
                    }
                    let thread = OwnedHandle::from_raw_handle(thread);
                    if GetProcessIdOfThread(thread.as_raw_handle()) != pid {
                        return Err(io::Error::other("the starter thread changed"));
                    }
                    return Ok(thread);
                }
                entry.dwSize = size_of::<THREADENTRY32>() as u32;
                found = Thread32Next(snapshot.as_raw_handle(), &mut entry);
            }
            Err(io::Error::last_os_error())
        }
    }

    /// Takes back one hold on the thread, and returns how many there were.
    fn let_go(thread: &OwnedHandle) -> io::Result<u32> {
        // SAFETY: the thread handle is live while borrowed and was opened with the right to resume.
        match unsafe { ResumeThread(thread.as_raw_handle()) } {
            u32::MAX => Err(io::Error::last_os_error()),
            holds => Ok(holds),
        }
    }

    fn resume(thread: &OwnedHandle) -> io::Result<()> {
        match let_go(thread)? {
            1 => Ok(()),
            _ => Err(io::Error::other("the starter thread had an unexpected suspend count")),
        }
    }

    fn around(child: &Child, limits: u32) -> io::Result<Job> {
        // SAFETY: the job handle is checked before use and owned by `Job`; `info` is a
        // zeroed plain struct of the size passed; the child's handle stays valid while borrowed.
        unsafe {
            let handle = CreateJobObjectW(std::ptr::null(), std::ptr::null());
            if handle.is_null() {
                return Err(io::Error::last_os_error());
            }
            let job = Job(handle);
            if limits != 0 {
                let mut info: JOBOBJECT_EXTENDED_LIMIT_INFORMATION = std::mem::zeroed();
                info.BasicLimitInformation.LimitFlags = limits;
                if SetInformationJobObject(
                    job.0,
                    JobObjectExtendedLimitInformation,
                    (&raw const info).cast(),
                    size_of_val(&info) as u32,
                ) == 0
                {
                    return Err(io::Error::last_os_error());
                }
            }
            if AssignProcessToJobObject(job.0, child.as_raw_handle()) == 0 {
                return Err(io::Error::last_os_error());
            }
            Ok(job)
        }
    }

    /// Ends what is in `pid`'s job, except apps with a window. False when it has none.
    pub fn kill(pid: u32) -> bool {
        let mut ending = ENDING.lock().unwrap_or_else(|e| e.into_inner());
        ending.retain_mut(|(_, held)| !held.ended());
        let held = JOBS.lock().unwrap_or_else(|e| e.into_inner()).as_mut().and_then(|m| m.remove(&pid));
        let Some(mut held) = held else { return false };
        let asked = held.end();
        // Ending a whole job leaves nothing behind. One by one, a program may start another meanwhile.
        let look_again = !held.kept.is_empty() && !held.over();
        ending.push((pid, held));
        drop(ending);
        if look_again {
            let _ = std::thread::Builder::new().name("molly-agent-rest".into()).spawn(|| settle(SETTLES));
        }
        asked
    }

    /// Waits, at most `limit` for all of them, until what was made to end is gone, and ends what
    /// that started meanwhile.
    pub(crate) fn settle(limit: Duration) {
        let until = Instant::now() + limit;
        loop {
            {
                let mut ending = ENDING.lock().unwrap_or_else(|e| e.into_inner());
                ending.retain_mut(|(_, held)| !held.ended());
                if ending.is_empty() {
                    return;
                }
            }
            if Instant::now() >= until {
                return;
            }
            std::thread::sleep(Duration::from_millis(10));
        }
    }

    /// Ends what is in the `jobs` of a Molly that is gone, except apps with a window, for at most
    /// `limit`.
    pub(in crate::agent) fn end_all(jobs: Vec<Job>, limit: Duration) {
        let left = jobs.into_iter().map(|job| (0, Held { job, kept: BTreeSet::new(), _guarded: None }));
        ENDING.lock().unwrap_or_else(|e| e.into_inner()).extend(left);
        settle(limit);
    }

    #[cfg(test)]
    pub(in crate::agent) fn job_for_test(child: &Child) -> Job {
        allowing_breakaway(child).unwrap()
    }

    /// Lets go of `pid`'s job, ending whatever is still running in it, except apps with a window.
    pub fn forget(pid: u32) {
        kill(pid);
    }

    /// Whether anything of the agent's in `pid`'s job still runs, also once it was made to end.
    pub(crate) fn running(pid: u32) -> bool {
        let mut ending = ENDING.lock().unwrap_or_else(|e| e.into_inner());
        ending.retain_mut(|(_, held)| !held.ended());
        ending.iter().any(|(of, _)| *of == pid)
            || JOBS
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .as_ref()
                .and_then(|m| m.get(&pid))
                .is_some_and(|held| held.job.running())
    }

    /// What happens between Git's launch and its first instruction.
    #[cfg(test)]
    mod tests {
        use super::*;
        use crate::git_process::{Cancel, TOO_LONG, check_deadline};
        use std::os::windows::io::AsHandle;
        use std::path::PathBuf;
        use windows_sys::Win32::Foundation::WAIT_OBJECT_0;
        use windows_sys::Win32::System::Threading::{GetProcessId, WaitForSingleObject};

        const NOT_READY: &str = "Molly couldn’t start Git with Stop available. Try again or run Git in Terminal.";

        /// A stand-in for Git whose first line leaves a file behind.
        struct Wrapper(PathBuf);

        impl Wrapper {
            fn new() -> Self {
                let dir = std::env::temp_dir().join(format!("molly-git-launch-{}", uuid::Uuid::now_v7()));
                std::fs::create_dir(&dir).unwrap();
                std::fs::write(dir.join("git.cmd"), "@echo ran> ran.txt\r\n").unwrap();
                Self(dir)
            }

            fn command(&self) -> Command {
                let mut cmd = crate::desktop::command(self.0.join("git.cmd"));
                cmd.current_dir(&self.0);
                cmd
            }

            fn ran(&self, within: Duration) -> bool {
                let until = Instant::now() + within;
                while !self.0.join("ran.txt").exists() {
                    if Instant::now() >= until {
                        return false;
                    }
                    std::thread::sleep(Duration::from_millis(10));
                }
                true
            }

            /// Launches it with `during` run while it is suspended, and returns why it was refused.
            fn refused(
                &self,
                check: impl FnOnce() -> Result<(), String>,
                during: impl FnOnce(&Child) -> io::Result<Job>,
                kill: impl FnMut(&mut Child) -> io::Result<()>,
            ) -> (String, OwnedHandle) {
                let mut process = None;
                let assign = |child: &Child| {
                    process = Some(child.as_handle().try_clone_to_owned().unwrap());
                    // Long enough for one that isn't suspended to give itself away.
                    assert!(!self.ran(Duration::from_secs(3)), "it ran before it was in the job");
                    during(child)
                };
                let error = spawn_stoppable_with(&mut self.command(), check, assign, kill).err().expect("refused");
                assert!(!self.ran(Duration::from_secs(1)), "it ran after it was refused");
                (error, process.unwrap())
            }
        }

        impl Drop for Wrapper {
            fn drop(&mut self) {
                let _ = std::fs::remove_dir_all(&self.0);
            }
        }

        fn ended(process: &OwnedHandle) -> bool {
            // SAFETY: the handle is live while borrowed.
            unsafe { WaitForSingleObject(process.as_raw_handle(), 0) == WAIT_OBJECT_0 }
        }

        #[test]
        fn a_wrapper_runs_once_it_is_in_the_job() {
            let wrapper = Wrapper::new();
            let (mut child, _job) = spawn_stoppable(&mut wrapper.command(), || Ok(())).unwrap();
            assert!(child.wait().unwrap().success());
            assert!(wrapper.ran(Duration::ZERO));
        }

        #[test]
        fn an_agent_starts_and_ends_without_the_inner_job() {
            let agent = Wrapper::new();
            std::fs::write(agent.0.join("git.cmd"), "@echo ran> ran.txt\r\n@ping -n 60 127.0.0.1 >nul\r\n").unwrap();
            let refused = |_: &Child| Err(io::Error::other("no second job for this test"));
            let mut child = spawn_with(&mut agent.command(), refused).unwrap();
            let ran = agent.ran(Duration::from_secs(15));
            let went_on = child.try_wait().unwrap().is_none();
            assert!(kill(child.id()), "it isn't in a job");
            child.wait().unwrap();
            assert!(ran && went_on, "it was ended instead of started");
        }

        #[test]
        fn an_agent_that_another_program_also_holds_still_starts_once_let_go() {
            use windows_sys::Win32::System::Threading::SuspendThread;
            let agent = Wrapper::new();
            let mut held = None;
            let hold = |child: &Child| {
                let thread = primary_thread(child.id()).unwrap();
                // SAFETY: the handle is live and was opened with the right to suspend.
                assert_eq!(unsafe { SuspendThread(thread.as_raw_handle()) }, 1);
                held = Some(thread);
                allowing_breakaway(child)
            };
            let mut child = spawn_with(&mut agent.command(), hold).unwrap();
            assert!(!agent.ran(Duration::from_secs(1)), "nothing held it");
            assert_eq!(let_go(&held.unwrap()).unwrap(), 1);
            assert!(child.wait().unwrap().success() && agent.ran(Duration::ZERO));
            forget(child.id());
        }

        #[test]
        fn stopping_during_setup_ends_git_before_it_runs() {
            let wrapper = Wrapper::new();
            let cancel = Cancel::default();
            let later = Instant::now() + Duration::from_secs(60);
            let (error, process) = wrapper.refused(
                || check_deadline(Some(&cancel), later),
                |child| {
                    let job = in_two_jobs(child, allowing_breakaway);
                    cancel.cancel();
                    job
                },
                Child::kill,
            );
            assert_eq!(error, "Git was stopped.");
            assert!(ended(&process));
        }

        #[test]
        fn running_out_of_time_during_setup_ends_git_before_it_runs() {
            let wrapper = Wrapper::new();
            // The launch takes longer than this in `refused`.
            let soon = Instant::now() + Duration::from_secs(1);
            let (error, process) = wrapper.refused(
                || check_deadline(None, soon),
                |child| in_two_jobs(child, allowing_breakaway),
                Child::kill,
            );
            assert_eq!(error, TOO_LONG);
            assert!(ended(&process));
        }

        #[test]
        fn git_that_cannot_join_the_job_never_runs() {
            let wrapper = Wrapper::new();
            let (error, process) =
                wrapper.refused(|| Ok(()), |_| Err(io::Error::other("no job for this test")), Child::kill);
            assert_eq!(error, NOT_READY);
            assert!(ended(&process));
        }

        #[test]
        fn git_that_cannot_join_the_inner_job_never_runs() {
            let wrapper = Wrapper::new();
            let (error, process) = wrapper.refused(
                || Ok(()),
                |child| in_two_jobs(child, |_| Err(io::Error::other("no second job for this test"))),
                Child::kill,
            );
            assert_eq!(error, NOT_READY);
            assert!(ended(&process));
        }

        #[test]
        fn ending_git_that_never_ran_is_tried_again() {
            let wrapper = Wrapper::new();
            let mut tries = 0;
            let (error, process) = wrapper.refused(
                || Ok(()),
                |_| Err(io::Error::other("no job for this test")),
                |child| {
                    tries += 1;
                    if tries < 3 { Err(io::Error::other("not yet")) } else { child.kill() }
                },
            );
            assert_eq!(error, NOT_READY);
            assert!(tries >= 3 && ended(&process));
        }

        #[test]
        fn a_paused_git_that_cannot_be_ended_is_reported() {
            let wrapper = Wrapper::new();
            let (error, process) = wrapper.refused(
                || Ok(()),
                |_| Err(io::Error::other("no job for this test")),
                |_| Err(io::Error::other("never")),
            );
            // SAFETY: the handle is a copy of the child's own, with its rights.
            let (left, pid) = unsafe {
                let left = !ended(&process);
                let pid = GetProcessId(process.as_raw_handle());
                TerminateProcess(process.as_raw_handle(), 1);
                WaitForSingleObject(process.as_raw_handle(), 5000);
                (left, pid)
            };
            assert!(left);
            assert!(error.contains(&format!("End process {pid} in Task Manager")), "{error}");
        }
    }
}
