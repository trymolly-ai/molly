//! `guard` for Windows: ends the agents, and the commands Molly runs for them, when Molly is gone
//! without having ended them. Windows could do it by itself, but would end a browser an agent opened
//! too. So a second Molly with no window waits for the first one's end, and ends what `conn::jobs`
//! would have.
//!
//! It is started with the first agent, by a thread of its own that nothing waits for, and ends when
//! there has been none for a moment. Its input names the jobs, by handles of its own to them. Molly
//! is gone once the handle to Molly's process says so, and nothing is ended before.

use std::collections::HashMap;
use std::io::{BufRead, Write};
use std::os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle};
use std::process::{Child, Command, Stdio};
use std::sync::Mutex;
use std::sync::mpsc::{self, RecvTimeoutError, Sender};
use std::time::Duration;

use windows_sys::Win32::Foundation::{DUPLICATE_SAME_ACCESS, DuplicateHandle, HANDLE, WAIT_OBJECT_0};
use windows_sys::Win32::System::Threading::{GetCurrentProcess, PROCESS_SYNCHRONIZE, WaitForSingleObject};

use super::conn::jobs::Job;

/// What the second Molly is started with.
pub(crate) const FLAG: &str = "--end-agents";
/// How long it stays with no agent at work, for the next one.
const LINGERS: Duration = Duration::from_secs(10);
/// How long after its input closes Molly may take to be gone.
const GOES: Duration = Duration::from_secs(5);
/// How long it goes on ending what an agent's commands still start.
const ENDS: Duration = Duration::from_secs(3);

enum Word {
    Hold(u64, OwnedHandle),
    LetGo(u64),
}

static WORDS: Mutex<Option<Sender<Word>>> = Mutex::new(None);

/// A job that ends with Molly, until this is dropped.
pub(super) struct Held(u64);

/// `None` when Windows gives no second handle to the job.
pub(super) fn hold(job: &Job) -> Option<Held> {
    static NEXT: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(1);
    let id = NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    // SAFETY: this process's own handle is always valid, and the new handle is nobody else's.
    let own = unsafe { OwnedHandle::from_raw_handle(duplicate(job.handle(), GetCurrentProcess(), None).ok()?) };
    tell(Word::Hold(id, own));
    Some(Held(id))
}

impl Drop for Held {
    fn drop(&mut self) {
        tell(Word::LetGo(self.0));
    }
}

fn tell(word: Word) {
    let mut words = WORDS.lock().unwrap_or_else(|e| e.into_inner());
    if words.is_none() {
        let (sender, heard) = mpsc::channel();
        let started =
            std::thread::Builder::new().name("molly-guard".into()).spawn(move || Guard::default().run(&heard));
        *words = started.is_ok().then_some(sender);
    }
    if let Some(words) = &*words {
        let _ = words.send(word);
    }
}

/// A handle to `handle`'s object for the process `to`: its value there.
fn duplicate(handle: HANDLE, to: HANDLE, access: Option<u32>) -> std::io::Result<HANDLE> {
    let mut there = std::ptr::null_mut();
    let options = if access.is_none() { DUPLICATE_SAME_ACCESS } else { 0 };
    // SAFETY: `handle` is live while the caller has it, `to` names a process, and `there` is written.
    let made = unsafe { DuplicateHandle(GetCurrentProcess(), handle, to, &mut there, access.unwrap_or(0), 0, options) };
    if made == 0 { Err(std::io::Error::last_os_error()) } else { Ok(there) }
}

/// Molly's side.
#[derive(Default)]
struct Guard {
    helper: Option<Child>,
    held: HashMap<u64, OwnedHandle>,
}

impl Guard {
    fn run(mut self, words: &mpsc::Receiver<Word>) {
        loop {
            let word = if self.helper.is_none() && self.held.is_empty() {
                words.recv().map_err(|_| RecvTimeoutError::Disconnected)
            } else {
                words.recv_timeout(LINGERS)
            };
            match word {
                Ok(word) => self.hear(word),
                Err(RecvTimeoutError::Timeout) => self.look(),
                Err(RecvTimeoutError::Disconnected) => return,
            }
        }
    }

    fn hear(&mut self, word: Word) {
        let told = match word {
            Word::Hold(id, job) => {
                self.held.insert(id, job);
                self.name(id)
            }
            Word::LetGo(id) => {
                self.held.remove(&id);
                self.write(&format!("- {id}\n"))
            }
        };
        // There is none yet, or it was ended.
        if told.is_err() {
            self.look_after();
        }
    }

    /// With nothing said for a while: the helper goes if nobody is at work, and is there if someone is.
    fn look(&mut self) {
        let there = self.helper.as_mut().is_some_and(|helper| matches!(helper.try_wait(), Ok(None)));
        if self.held.is_empty() || !there {
            self.look_after();
        }
    }

    fn look_after(&mut self) {
        // Its input closes, and with nothing to end it ends.
        self.let_helper_go();
        if !self.held.is_empty() {
            self.start();
        }
    }

    /// A helper that knows of every job.
    fn start(&mut self) {
        self.let_helper_go();
        let named = start_helper().and_then(|helper| {
            let helper = self.helper.insert(helper);
            // SAFETY: this process's own handle is always valid.
            let molly = duplicate(unsafe { GetCurrentProcess() }, helper.as_raw_handle(), Some(PROCESS_SYNCHRONIZE))?;
            self.write(&format!("molly {}\n", molly as usize))?;
            self.held.keys().copied().collect::<Vec<_>>().into_iter().try_for_each(|id| self.name(id))
        });
        if let Err(e) = named {
            self.let_helper_go();
            eprintln!("Agents may outlive Molly if it crashes: {e}");
        }
    }

    fn name(&mut self, id: u64) -> std::io::Result<()> {
        let (Some(helper), Some(job)) = (&self.helper, self.held.get(&id)) else {
            return Err(std::io::ErrorKind::NotFound.into());
        };
        let there = duplicate(job.as_raw_handle(), helper.as_raw_handle(), None)?;
        self.write(&format!("+ {id} {}\n", there as usize))
    }

    fn write(&mut self, line: &str) -> std::io::Result<()> {
        match self.helper.as_mut().and_then(|helper| helper.stdin.as_mut()) {
            Some(input) => input.write_all(line.as_bytes()),
            None => Err(std::io::ErrorKind::NotFound.into()),
        }
    }

    fn let_helper_go(&mut self) {
        // Closing its input is all it takes. Molly being here, it ends nothing.
        self.helper = None;
    }
}

fn start_helper() -> std::io::Result<Child> {
    use std::os::windows::process::CommandExt;
    use windows_sys::Win32::System::Threading::{CREATE_BREAKAWAY_FROM_JOB, CREATE_NO_WINDOW};
    let start = |flags| {
        let mut command = Command::new(std::env::current_exe()?);
        #[cfg(not(test))]
        command.arg(FLAG);
        #[cfg(test)]
        command.args(["--exact", "agent::guard::tests::the_helper", "--ignored"]).env(FLAG, "1");
        // Not in Molly's folder, which an update replaces.
        command
            .current_dir(std::env::temp_dir())
            .creation_flags(flags)
            .stdin(Stdio::piped())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
    };
    // Not in a job Molly itself runs in, which could end it with Molly; a job may refuse that.
    start(CREATE_NO_WINDOW | CREATE_BREAKAWAY_FROM_JOB).or_else(|_| start(CREATE_NO_WINDOW))
}

/// The helper's side: hears of the jobs until Molly closes its input, then ends those it still
/// has if that is because Molly is gone.
pub(crate) fn watch() {
    let mut molly = None;
    let mut held: HashMap<u64, Job> = HashMap::new();
    for line in std::io::stdin().lock().lines() {
        let Ok(line) = line else { break };
        let words: Vec<&str> = line.split(' ').collect();
        let handle = |word: &str| word.parse::<usize>().ok().filter(|&h| h != 0).map(|h| h as HANDLE);
        match words[..] {
            // SAFETY: Molly made these handles in this process, for it alone, and names each once.
            ["molly", there] => molly = handle(there).map(|h| unsafe { OwnedHandle::from_raw_handle(h) }),
            ["+", id, there] => {
                if let (Ok(id), Some(h)) = (id.parse(), handle(there)) {
                    // SAFETY: as above.
                    held.insert(id, unsafe { Job::from_handle(h) });
                }
            }
            ["-", id] => {
                id.parse().ok().and_then(|id: u64| held.remove(&id));
            }
            // Cut off, or not Molly's: what it means can't be told.
            _ => {}
        }
    }
    let Some(molly) = molly.filter(|_| !held.is_empty()) else { return };
    // SAFETY: the handle is live, and was made with the right to wait for it.
    let gone = unsafe { WaitForSingleObject(molly.as_raw_handle(), GOES.as_millis() as u32) } == WAIT_OBJECT_0;
    if gone {
        super::conn::jobs::end_all(held.into_values().collect(), ENDS);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The helper, where Molly is a test: not a test by itself.
    #[test]
    #[ignore = "started for each program that has agents at work"]
    fn the_helper() {
        if std::env::var_os(FLAG).is_some() {
            watch();
        }
    }

    fn second_handle(job: &Job) -> OwnedHandle {
        // SAFETY: this process's own handle is always valid, and the new handle is nobody else's.
        unsafe { OwnedHandle::from_raw_handle(duplicate(job.handle(), GetCurrentProcess(), None).unwrap()) }
    }

    fn helper_ends(guard: &mut Guard, within: Duration) -> bool {
        let helper = guard.helper.as_mut().unwrap();
        let until = std::time::Instant::now() + within;
        while std::time::Instant::now() < until {
            if helper.try_wait().unwrap().is_some() {
                return true;
            }
            std::thread::sleep(Duration::from_millis(20));
        }
        false
    }

    /// As when someone ends it in Task Manager.
    #[test]
    fn a_helper_that_was_ended_is_started_again_while_an_agent_works() {
        let mut agent =
            crate::desktop::command("ping").args(["-n", "60", "127.0.0.1"]).stdout(Stdio::null()).spawn().unwrap();
        let job = super::super::conn::jobs::job_for_test(&agent);
        let mut guard = Guard::default();
        for id in [1, 2] {
            guard.hear(Word::Hold(id, second_handle(&job)));
        }
        let end = |guard: &mut Guard| {
            let helper = guard.helper.as_mut().unwrap();
            helper.kill().unwrap();
            helper.wait().unwrap();
            helper.id()
        };
        let first = end(&mut guard);
        guard.hear(Word::LetGo(1));
        assert!(guard.helper.as_ref().is_some_and(|helper| helper.id() != first), "at the next word");
        assert!(!helper_ends(&mut guard, Duration::from_secs(1)));
        end(&mut guard);
        guard.look();
        assert!(!helper_ends(&mut guard, Duration::from_secs(1)), "or after a while without one");
        guard.hear(Word::LetGo(2));
        guard.look();
        assert!(guard.helper.is_none(), "with no agent left it goes");
        agent.kill().unwrap();
        agent.wait().unwrap();
    }

    /// As when Molly lets the helper go, or it fails to hear Molly.
    #[test]
    fn a_helper_that_hears_no_more_ends_nothing_while_molly_is_here_and_goes() {
        let mut agent =
            crate::desktop::command("ping").args(["-n", "60", "127.0.0.1"]).stdout(Stdio::null()).spawn().unwrap();
        let job = super::super::conn::jobs::job_for_test(&agent);
        let mut guard = Guard::default();
        guard.held.insert(1, second_handle(&job));
        guard.start();
        assert!(!helper_ends(&mut guard, Duration::from_secs(2)), "it stays while there is an agent");
        drop(guard.helper.as_mut().unwrap().stdin.take());
        assert!(helper_ends(&mut guard, GOES + Duration::from_secs(10)), "it never went");
        let runs = agent.try_wait().unwrap().is_none();
        agent.kill().unwrap();
        agent.wait().unwrap();
        assert!(runs, "it ended an agent while Molly was here");
    }

    #[test]
    fn a_helper_with_no_agent_left_goes_at_once() {
        let mut guard = Guard::default();
        guard.start();
        drop(guard.helper.as_mut().unwrap().stdin.take());
        assert!(helper_ends(&mut guard, Duration::from_secs(10)));
    }
}
