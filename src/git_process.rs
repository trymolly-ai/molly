//! Runs Git with a time limit and a way to cancel it, and clears a lock that a stopped Git left behind.

use std::io::{self, Read, Write};
use std::process::{Child, ChildStdout, Command, ExitStatus, Output, Stdio};
use std::sync::{
    Arc, Mutex,
    atomic::{AtomicBool, Ordering},
    mpsc,
};
use std::thread;
use std::time::{Duration, Instant};

pub(crate) const TIMEOUT: Duration = Duration::from_secs(30);
/// For another copy of all of a project's files, however many it has. Cancel ends it sooner.
pub(crate) const COPY_LIMIT: Duration = Duration::from_secs(5 * 60);
pub(crate) const TOO_LONG: &str = "Git took too long, so Molly stopped it.";
const POLL: Duration = Duration::from_millis(10);
/// The first looks at whether Git is done come this soon: most of what Molly asks takes it a few
/// milliseconds, and going back to a message asks dozens of things, one after the other.
const SOON: Duration = Duration::from_micros(500);
const OUTPUT_LIMIT: usize = 8 * 1024 * 1024;
/// How long to wait for the end of what Git said once it has ended itself. All of it is there by
/// then, but something a hook left running can hold on to where it was said for hours.
pub(crate) const LAST_WORDS: Duration = Duration::from_secs(2);

/// How often to ask Git again when it [`crashed`].
pub(crate) const TRIES: usize = 3;

/// Whether Git was ended by the system. On macOS and Linux that happens when a large file is made
/// shorter while Git reads it, as when an agent writes it anew.
#[cfg(unix)]
pub(crate) fn crashed(status: ExitStatus) -> bool {
    // A script that stands in for Git says it as a number.
    status.code().is_none_or(|code| code == 128 + libc::SIGBUS)
}

#[cfg(not(unix))]
pub(crate) fn crashed(_: ExitStatus) -> bool {
    false
}

/// Takes away the lock on `dir`'s index that a Git which crashed left behind, or every later
/// commit there would be refused, an agent's too. One from before it `began` is another program's.
pub(crate) fn unlock(dir: &std::path::Path, began: std::time::SystemTime) {
    // A little earlier, since files are dated by a clock that ticks slower.
    let began = began - Duration::from_millis(20);
    let Ok(out) = run(crate::agent::git_command()
        .args(["rev-parse", "--git-path", "index.lock"])
        .current_dir(dir)
        .env_remove("GIT_INDEX_FILE"))
    else {
        return;
    };
    if !out.status.success() {
        return;
    }
    let lock = dir.join(crate::agent::git_path_line(&String::from_utf8_lossy(&out.stdout)));
    if lock.symlink_metadata().and_then(|m| m.modified()).is_ok_and(|at| at >= began) {
        let _ = std::fs::remove_file(lock);
    }
}

#[derive(Clone, Default)]
pub(crate) struct Cancel(Arc<AtomicBool>);

impl Cancel {
    pub(crate) fn cancel(&self) {
        self.0.store(true, Ordering::Relaxed);
    }

    pub(crate) fn cancelled(&self) -> bool {
        self.0.load(Ordering::Relaxed)
    }
}

pub(crate) fn run(cmd: &mut Command) -> Result<Output, String> {
    run_until(cmd, None, None, Instant::now() + TIMEOUT)
}

pub(crate) fn run_until(
    cmd: &mut Command,
    input: Option<&[u8]>,
    cancel: Option<&Cancel>,
    deadline: Instant,
) -> Result<Output, String> {
    capturing(cmd, Stdio::null(), input, cancel, deadline)
}

fn capturing(
    cmd: &mut Command,
    stdin: Stdio,
    input: Option<&[u8]>,
    cancel: Option<&Cancel>,
    deadline: Instant,
) -> Result<Output, String> {
    let said = Said::default();
    let hear = said.clone();
    let read = move |pipe| hear.listen(pipe, OUTPUT_LIMIT);
    let (status, (), stderr) = run_collecting(cmd, stdin, input, cancel, deadline, read, Some(()))?;
    let stdout = said.take();
    Ok(Output { status, stdout, stderr })
}

/// Git and everything it starts keep `held` open until they end.
pub(crate) fn run_holding(
    cmd: &mut Command,
    held: std::fs::File,
    cancel: Option<&Cancel>,
    deadline: Instant,
) -> Result<Output, String> {
    capturing(cmd, held.into(), None, cancel, deadline)
}

pub(crate) fn run_streaming<T: Send + 'static>(
    cmd: &mut Command,
    deadline: Instant,
    read: impl FnOnce(ChildStdout) -> io::Result<T> + Send + 'static,
) -> Result<(ExitStatus, T), String> {
    run_collecting(cmd, Stdio::null(), None, None, deadline, read, None).map(|(status, output, _)| (status, output))
}

/// `unread` stands for what `read` returns when Git has ended and something else still holds its
/// output. Without it, that is waited for.
fn run_collecting<T: Send + 'static>(
    cmd: &mut Command,
    stdin: Stdio,
    input: Option<&[u8]>,
    cancel: Option<&Cancel>,
    deadline: Instant,
    read: impl FnOnce(ChildStdout) -> io::Result<T> + Send + 'static,
    unread: Option<T>,
) -> Result<(ExitStatus, T, Vec<u8>), String> {
    check_deadline(cancel, deadline)?;
    if !crate::trust::lets_git_run(cmd) {
        return Err(crate::trust::NO_GIT_YET.into());
    }
    cmd.stdin(if input.is_some() { Stdio::piped() } else { stdin })
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .env("GIT_TERMINAL_PROMPT", "0")
        // Molly reads what Git says, and it says it in the computer's language otherwise.
        .env("LANGUAGE", "en");
    #[cfg(unix)]
    {
        use std::os::unix::process::CommandExt;
        cmd.process_group(0);
        ask_elsewhere(cmd);
    }
    #[cfg(not(windows))]
    let mut child = cmd.spawn().map_err(|e| format!("Couldn't run Git: {e}"))?;
    #[cfg(windows)]
    let (mut child, job) = crate::agent::conn::jobs::spawn_stoppable(cmd, || check_deadline(cancel, deadline))?;
    let result = collect(&mut child, input, cancel, deadline, read, unread);
    if result.is_err() {
        #[cfg(windows)]
        crate::agent::conn::jobs::end_git(job);
        terminate(child);
        // A Windows process can't clean up when its job is terminated. Leave the index lock
        // alone: Git can release it before a hook ends, and another Git may already hold it.
    }
    result
}

/// Molly started from a terminal has it in common with all it starts. SSH would ask for a password
/// there, where nobody looks, and stand still until Git's time is up. Without a terminal it asks in
/// a window if the system has one for that, or says it can't.
#[cfg(unix)]
pub(crate) fn ask_elsewhere(cmd: &mut Command) {
    use std::os::unix::process::CommandExt;
    static STARTED_IN_ONE: std::sync::LazyLock<bool> =
        std::sync::LazyLock::new(|| std::fs::File::open("/dev/tty").is_ok());
    // Only then: a command with a step of its own takes longer to start.
    if !*STARTED_IN_ONE {
        return;
    }
    let leave = || {
        // SAFETY: these may all be called between fork and exec, and touch nothing of Molly's.
        unsafe {
            let terminal = libc::open(c"/dev/tty".as_ptr(), libc::O_RDWR | libc::O_CLOEXEC);
            if terminal >= 0 {
                libc::ioctl(terminal, libc::TIOCNOTTY as _);
                libc::close(terminal);
            }
        }
        Ok(())
    };
    // SAFETY: `leave` allocates nothing and takes no locks.
    unsafe { cmd.pre_exec(leave) };
}

pub(crate) fn check_deadline(cancel: Option<&Cancel>, deadline: Instant) -> Result<(), String> {
    if cancel.is_some_and(Cancel::cancelled) {
        Err("Git was stopped.".into())
    } else if Instant::now() >= deadline {
        Err(TOO_LONG.into())
    } else {
        Ok(())
    }
}

enum Pipe<T> {
    Stdout(io::Result<T>),
    Stderr(io::Result<()>),
    Input(io::Result<()>),
}

fn collect<T: Send + 'static>(
    child: &mut Child,
    input: Option<&[u8]>,
    cancel: Option<&Cancel>,
    deadline: Instant,
    read: impl FnOnce(ChildStdout) -> io::Result<T> + Send + 'static,
    mut unread: Option<T>,
) -> Result<(ExitStatus, T, Vec<u8>), String> {
    let (tx, rx) = mpsc::channel();
    let stdout = child.stdout.take().expect("piped stdout");
    let send = tx.clone();
    thread::Builder::new()
        .spawn(move || {
            let _ = send.send(Pipe::Stdout(read(stdout)));
        })
        .map_err(|e| e.to_string())?;
    let stderr = child.stderr.take().expect("piped stderr");
    let send = tx.clone();
    let complaint = Said::default();
    let hear = complaint.clone();
    thread::Builder::new()
        .spawn(move || {
            let _ = send.send(Pipe::Stderr(hear.listen(stderr, OUTPUT_LIMIT)));
        })
        .map_err(|e| e.to_string())?;
    if let Some(bytes) = input {
        let mut stdin = child.stdin.take().expect("piped stdin");
        let bytes = bytes.to_vec();
        thread::Builder::new()
            .spawn(move || {
                let _ = tx.send(Pipe::Input(stdin.write_all(&bytes)));
            })
            .map_err(|e| e.to_string())?;
    }
    let (mut stdout, mut stderr, mut status, mut ended) = (None, None, None, None);
    let mut input_done = input.is_none();
    let began = Instant::now();
    loop {
        check_deadline(cancel, deadline)?;
        for event in rx.try_iter() {
            match event {
                Pipe::Stdout(result) => stdout = Some(result.map_err(|e| e.to_string())?),
                Pipe::Stderr(result) => stderr = Some(result.map_err(|e| e.to_string())?),
                Pipe::Input(result) => {
                    if let Err(e) = result
                        && e.kind() != io::ErrorKind::BrokenPipe
                    {
                        return Err(e.to_string());
                    }
                    input_done = true;
                }
            }
        }
        if status.is_none() {
            status = child.try_wait().map_err(|e| e.to_string())?;
            ended = status.map(|_| Instant::now());
        }
        if ended.is_some_and(|at| at.elapsed() >= LAST_WORDS) && (stdout.is_some() || unread.is_some()) {
            stdout = stdout.or_else(|| unread.take());
            (stderr, input_done) = (Some(()), true);
        }
        if input_done
            && stderr.is_some()
            && let Some(status) = status
            && let Some(said) = stdout.take()
        {
            return Ok((status, said, complaint.take()));
        }
        thread::sleep(nap(began.elapsed()).min(deadline.saturating_duration_since(Instant::now())));
    }
}

/// How long to wait before looking again at a Git that has `run` this long: ever longer, up to [`POLL`]
/// from 80 milliseconds on.
fn nap(run: Duration) -> Duration {
    (run / 8).clamp(SOON, POLL)
}

/// What a program has said so far on one of its pipes.
#[derive(Clone, Default)]
pub(crate) struct Said(Arc<Mutex<Vec<u8>>>);

impl Said {
    pub(crate) fn listen(&self, mut pipe: impl Read, most: usize) -> io::Result<()> {
        let mut piece = vec![0; 64 * 1024];
        loop {
            let n = match pipe.read(&mut piece) {
                Ok(0) => return Ok(()),
                Ok(n) => n,
                Err(e) if e.kind() == io::ErrorKind::Interrupted => continue,
                Err(e) => return Err(e),
            };
            let mut said = self.0.lock().unwrap_or_else(|e| e.into_inner());
            if said.len() + n > most {
                return Err(io::Error::other("Git sent back more than Molly can read."));
            }
            said.extend_from_slice(&piece[..n]);
        }
    }

    pub(crate) fn take(&self) -> Vec<u8> {
        std::mem::take(&mut self.0.lock().unwrap_or_else(|e| e.into_inner()))
    }
}

#[cfg(unix)]
fn terminate(mut child: Child) {
    let group = -(child.id() as libc::pid_t);
    // SAFETY: Git was started in its own process group.
    unsafe { libc::kill(group, libc::SIGTERM) };
    let deadline = Instant::now() + Duration::from_millis(150);
    while Instant::now() < deadline {
        let reaped = matches!(child.try_wait(), Ok(Some(_)));
        // SAFETY: signal zero only checks whether the process group still exists.
        if unsafe { libc::kill(group, 0) } != 0 && reaped {
            return;
        }
        thread::sleep(POLL);
    }
    // SAFETY: the group can outlive the Git leader while a hook is still running.
    unsafe { libc::kill(group, libc::SIGKILL) };
    let deadline = Instant::now() + Duration::from_millis(150);
    while Instant::now() < deadline {
        if matches!(child.try_wait(), Ok(Some(_))) {
            return;
        }
        thread::sleep(POLL);
    }
    // A child stuck in a kernel call must not delay the result delivered to the chat.
    let _ = thread::Builder::new().spawn(move || {
        let _ = child.wait();
    });
}

#[cfg(not(unix))]
fn terminate(mut child: Child) {
    let _ = child.kill();
    let _ = child.wait();
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;
    use std::path::{Path, PathBuf};

    struct HookRepo(PathBuf);

    impl HookRepo {
        fn new() -> Self {
            use std::os::unix::fs::PermissionsExt;
            let root = std::env::temp_dir().join(format!("molly-git-hook-{}", uuid::Uuid::now_v7()));
            std::fs::create_dir(&root).unwrap();
            let repo = Self(root);
            for args in [
                &["init", "-q"][..],
                &[
                    "-c",
                    "user.name=Molly",
                    "-c",
                    "user.email=test@example.invalid",
                    "-c",
                    "commit.gpgsign=false",
                    "commit",
                    "--allow-empty",
                    "-qm",
                    "base",
                ],
            ] {
                assert!(run(crate::agent::git_command().current_dir(&repo.0).args(args)).unwrap().status.success());
            }
            let hooks = repo.0.join("hooks");
            std::fs::create_dir(&hooks).unwrap();
            let hook = hooks.join("post-checkout");
            std::fs::write(
                &hook,
                r#"#!/bin/sh
trap '' TERM
echo "$$" > "$HOOK_ROOT/hook.pid"
/bin/sh -c 'trap "" TERM; echo "$$" > "$HOOK_ROOT/descendant.pid"; while :; do /bin/sleep 1; done' &
wait
"#,
            )
            .unwrap();
            std::fs::set_permissions(&hook, std::fs::Permissions::from_mode(0o700)).unwrap();
            repo
        }

        fn checkout(&self, cancel: Option<&Cancel>, timeout: Duration) -> Result<Output, String> {
            let mut git = crate::agent::git_command();
            git.current_dir(&self.0)
                .env("HOOK_ROOT", &self.0)
                .arg("-c")
                .arg(format!("core.hooksPath={}", self.0.join("hooks").display()))
                .args(["worktree", "add", "-b", "molly/test"])
                .arg(self.0.join("worktree"));
            run_until(&mut git, None, cancel, Instant::now() + timeout)
        }

        fn assert_stopped(&self) {
            for file in ["hook.pid", "descendant.pid"] {
                let pid = std::fs::read_to_string(self.0.join(file)).expect("hook process started");
                let gone = || {
                    let out =
                        crate::desktop::command("/bin/ps").args(["-o", "stat=", "-p", pid.trim()]).output().unwrap();
                    let status = String::from_utf8_lossy(&out.stdout);
                    status.trim().is_empty() || status.trim_start().starts_with('Z')
                };
                let deadline = Instant::now() + Duration::from_secs(2);
                while !gone() {
                    assert!(Instant::now() < deadline, "process {} was left running", pid.trim());
                    thread::sleep(POLL);
                }
            }
        }
    }

    impl Drop for HookRepo {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    fn wait_for(path: &Path) {
        let deadline = Instant::now() + Duration::from_secs(5);
        while !path.is_file() {
            assert!(Instant::now() < deadline, "hook did not write {}", path.display());
            thread::sleep(POLL);
        }
    }

    #[test]
    fn a_quick_git_is_seen_to_end_at_once_and_a_slow_one_is_looked_at_no_more_than_before() {
        let looks = |from: Duration, until: Duration| {
            let (mut at, mut looks) = (from, 0);
            while at < until {
                at += nap(at);
                looks += 1;
            }
            looks
        };
        assert!(nap(Duration::from_millis(2)) < Duration::from_millis(1));
        assert!(nap(Duration::from_millis(20)) < Duration::from_millis(3));
        let second = Duration::from_secs(1);
        assert_eq!(looks(second, 2 * second), 100);
        assert!(looks(Duration::ZERO, second) < 130);
    }

    #[test]
    fn checkout_timeout_kills_git_hooks_and_their_descendants() {
        let repo = HookRepo::new();
        let start = Instant::now();
        let error = repo.checkout(None, Duration::from_secs(2)).unwrap_err();
        assert_eq!(error, "Git took too long, so Molly stopped it.");
        assert!(start.elapsed() < Duration::from_secs(5));
        repo.assert_stopped();
    }

    #[test]
    fn cancellation_kills_a_running_checkout_instead_of_waiting_for_its_timeout() {
        let repo = HookRepo::new();
        let cancel = Cancel::default();
        thread::scope(|scope| {
            let work = scope.spawn(|| repo.checkout(Some(&cancel), Duration::from_secs(10)));
            wait_for(&repo.0.join("descendant.pid"));
            let start = Instant::now();
            cancel.cancel();
            assert_eq!(work.join().unwrap().unwrap_err(), "Git was stopped.");
            assert!(start.elapsed() < Duration::from_secs(2));
        });
        repo.assert_stopped();
    }

    /// As a hook that starts a server or watches files does, without sending its output elsewhere.
    #[test]
    fn what_a_hook_leaves_running_does_not_hold_up_git() {
        let start = Instant::now();
        let mut script = crate::desktop::command("/bin/sh");
        script.args(["-c", "echo out; echo err >&2; /bin/sleep 30 & echo $! >&2; exit 3"]);
        let out = run_until(&mut script, None, None, start + Duration::from_secs(20)).expect("it ended by itself");
        assert!(start.elapsed() < Duration::from_secs(10), "{:?}", start.elapsed());
        assert_eq!((out.status.code(), out.stdout.as_slice()), (Some(3), &b"out\n"[..]));
        let said = String::from_utf8(out.stderr).unwrap();
        let left = said.strip_prefix("err\n").unwrap().trim();
        // It isn't Git, so it goes on.
        assert!(crate::desktop::command("/bin/kill").arg(left).status().unwrap().success(), "{left} was ended");
    }

    /// As SSH does for a key with a password, when Molly was started from a terminal. The test starts
    /// itself again in one, since it may have none.
    #[test]
    fn a_password_asked_for_in_the_terminal_molly_was_started_from_holds_nothing_up() {
        const HERE: &str = "MOLLY_TEST_IN_A_TERMINAL";
        if std::env::var_os(HERE).is_some() {
            assert!(std::fs::File::open("/dev/tty").is_ok(), "it's in a terminal");
            let start = Instant::now();
            let mut ask = crate::desktop::command("/bin/sh");
            ask.args(["-c", "read answer < /dev/tty"]);
            let out = run_until(&mut ask, None, None, start + Duration::from_secs(5)).expect("it didn't wait");
            assert!(!out.status.success());
            return;
        }
        let test = "git_process::tests::a_password_asked_for_in_the_terminal_molly_was_started_from_holds_nothing_up";
        let (mut ours, mut its) = (-1, -1);
        let (name, looks, size) = (std::ptr::null_mut(), std::ptr::null_mut(), std::ptr::null_mut());
        // SAFETY: both numbers outlive the call, and the rest may be left out.
        assert_eq!(unsafe { libc::openpty(&mut ours, &mut its, name, looks, size) }, 0);
        let mut molly = crate::desktop::command(std::env::current_exe().unwrap());
        molly.args(["--exact", test]).env(HERE, "1").stdin(Stdio::null());
        // SAFETY: both may be called between fork and exec.
        unsafe {
            std::os::unix::process::CommandExt::pre_exec(&mut molly, move || {
                if libc::setsid() < 0 || libc::ioctl(its, libc::TIOCSCTTY as _, 0) < 0 {
                    return Err(io::Error::last_os_error());
                }
                Ok(())
            });
        }
        let out = molly.output().unwrap();
        // SAFETY: nothing else has these, which were opened above.
        unsafe { (libc::close(ours), libc::close(its)) };
        let said = String::from_utf8_lossy(&out.stdout);
        assert!(out.status.success() && said.contains("1 passed"), "{said}");
    }

    #[test]
    fn a_noisy_child_cannot_exceed_the_capture_limit() {
        let error = run(crate::desktop::command("/usr/bin/yes").arg("noisy hook")).unwrap_err();
        assert_eq!(error, "Git sent back more than Molly can read.");
    }
}

#[cfg(all(test, windows))]
mod windows_tests {
    use super::*;

    fn folder() -> std::path::PathBuf {
        let dir = std::env::temp_dir().join(format!("molly-git-stop-{}", uuid::Uuid::now_v7()));
        std::fs::create_dir(&dir).unwrap();
        dir
    }

    fn wait_for(file: &std::path::Path) {
        let until = Instant::now() + Duration::from_secs(30);
        while !file.exists() {
            assert!(Instant::now() < until, "{} never came", file.display());
            thread::sleep(POLL);
        }
    }

    /// The `git.exe` that Git for Windows puts on the `PATH` starts the real one and waits for it.
    #[test]
    fn a_git_started_by_another_stops_with_it() {
        let dir = folder();
        std::fs::write(dir.join("git.cmd"), "@cmd /d /c real.cmd\r\n").unwrap();
        std::fs::write(
            dir.join("real.cmd"),
            "@echo started> started.txt\r\n@ping -n 5 127.0.0.1 >nul\r\n@echo done> committed.txt\r\n",
        )
        .unwrap();
        let cancel = Cancel::default();
        let stopped = thread::scope(|scope| {
            let work = scope.spawn(|| {
                let mut git = crate::desktop::command(dir.join("git.cmd"));
                run_until(git.current_dir(&dir), None, Some(&cancel), Instant::now() + Duration::from_secs(60))
            });
            wait_for(&dir.join("started.txt"));
            cancel.cancel();
            work.join().unwrap().unwrap_err()
        });
        assert_eq!(stopped, "Git was stopped.");
        thread::sleep(Duration::from_secs(7));
        let went_on = dir.join("committed.txt").exists();
        let _ = std::fs::remove_dir_all(&dir);
        assert!(!went_on, "it finished anyway");
    }

    #[test]
    fn stopping_git_launched_immediately_by_a_wrapper_preserves_the_index_lock() {
        let dir = folder();
        let git = |args: &[&str]| {
            let mut git = crate::agent::git_command();
            git.current_dir(&dir).args(["-c", "user.name=Molly", "-c", "user.email=test@example.invalid"]).args(args);
            git
        };
        let ok = |args: &[&str]| {
            let out = run(&mut git(args)).unwrap();
            assert!(out.status.success(), "{args:?}: {}", String::from_utf8_lossy(&out.stderr));
            String::from_utf8(out.stdout).unwrap()
        };
        ok(&["init", "-q"]);
        ok(&["commit", "--allow-empty", "-qm", "First"]);
        let hook = dir.join(".git").join("hooks").join("pre-commit");
        std::fs::create_dir_all(hook.parent().unwrap()).unwrap();
        // The smallest Git for Windows has no `sleep`.
        let waits = "#!/bin/sh\necho started > started.txt\nping -n 5 127.0.0.1 > /dev/null || exit 0\n";
        std::fs::write(&hook, waits).unwrap();
        std::fs::write(dir.join("notes.txt"), "one").unwrap();
        ok(&["add", "notes.txt"]);
        let wrapper = dir.join("wrapper.cmd");
        // Launch Git on the first line, without a pause or any other work in the wrapper.
        std::fs::write(
            &wrapper,
            "@git -c user.name=Molly -c user.email=test@example.invalid commit -qm Second --only notes.txt\r\n",
        )
        .unwrap();
        let cancel = Cancel::default();
        let stopped = thread::scope(|scope| {
            let work = scope.spawn(|| {
                let until = Instant::now() + Duration::from_secs(60);
                run_until(crate::desktop::command(&wrapper).current_dir(&dir), None, Some(&cancel), until)
            });
            wait_for(&dir.join("started.txt"));
            cancel.cancel();
            work.join().unwrap().unwrap_err()
        });
        assert_eq!(stopped, "Git was stopped.");
        thread::sleep(Duration::from_secs(7));
        assert_eq!(ok(&["log", "--format=%s"]).trim(), "First", "it was made anyway");
        std::fs::remove_file(&hook).unwrap();
        let lock = dir.join(".git").join("index.lock");
        assert!(lock.is_file(), "a stopped Git's lock needs manual recovery");
        let blocked = run(&mut git(&["add", "notes.txt"])).unwrap();
        assert!(!blocked.status.success());
        assert!(String::from_utf8_lossy(&blocked.stderr).contains("index.lock"));
        std::fs::remove_file(lock).unwrap();
        ok(&["commit", "-qm", "Third"]);
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// Git lets go of the index while the hook of a plain commit runs, and an agent can commit then.
    #[test]
    fn another_commit_begun_during_the_hook_of_a_stopped_one_is_made() {
        let dir = folder();
        let git = |args: &[&str]| {
            let mut git = crate::agent::git_command();
            git.current_dir(&dir).args(["-c", "user.name=Molly", "-c", "user.email=test@example.invalid"]).args(args);
            git
        };
        let ok = |args: &[&str]| {
            let out = run(&mut git(args)).unwrap();
            assert!(out.status.success(), "{args:?}: {}", String::from_utf8_lossy(&out.stderr));
            String::from_utf8(out.stdout).unwrap()
        };
        ok(&["init", "-q"]);
        std::fs::write(dir.join("notes.txt"), "one").unwrap();
        ok(&["add", "notes.txt"]);
        ok(&["commit", "-qm", "First"]);
        let waits = "#!/bin/sh\necho started > started.txt\nping -n 6 127.0.0.1 > /dev/null || exit 0\n";
        std::fs::create_dir_all(dir.join(".git").join("hooks")).unwrap();
        std::fs::write(dir.join(".git").join("hooks").join("pre-commit"), waits).unwrap();
        std::fs::write(dir.join("notes.txt"), "two").unwrap();
        ok(&["add", "notes.txt"]);
        let cancel = Cancel::default();
        let until = Instant::now() + Duration::from_secs(60);
        thread::scope(|scope| {
            let ours = scope.spawn(|| run_until(&mut git(&["commit", "-qm", "Ours"]), None, Some(&cancel), until));
            wait_for(&dir.join("started.txt"));
            let theirs = scope.spawn(|| run(&mut git(&["commit", "-qam", "Theirs"])));
            let lock = dir.join(".git").join("index.lock");
            wait_for(&lock);
            cancel.cancel();
            assert_eq!(ours.join().unwrap().unwrap_err(), "Git was stopped.");
            assert!(lock.exists(), "the other commit's lock was taken away");
            assert!(theirs.join().unwrap().unwrap().status.success());
        });
        assert_eq!(ok(&["log", "--format=%s"]), "Theirs\nFirst\n");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_lock_that_another_program_made_stays() {
        let dir = folder();
        assert!(run(crate::agent::git_command().current_dir(&dir).args(["init", "-q"])).unwrap().status.success());
        std::fs::write(dir.join("git.cmd"), "@echo started> started.txt\r\n@ping -n 30 127.0.0.1 >nul\r\n").unwrap();
        let lock = dir.join(".git").join("index.lock");
        let cancel = Cancel::default();
        thread::scope(|scope| {
            let work = scope.spawn(|| {
                let mut git = crate::desktop::command(dir.join("git.cmd"));
                run_until(
                    git.current_dir(&dir).args(["commit", "--only", "notes.txt"]),
                    None,
                    Some(&cancel),
                    Instant::now() + TIMEOUT,
                )
            });
            // The wrapper stands in for Git waiting in a post-commit hook with the index unlocked.
            wait_for(&dir.join("started.txt"));
            std::fs::write(&lock, "another Git process").unwrap();
            cancel.cancel();
            assert_eq!(work.join().unwrap().unwrap_err(), "Git was stopped.");
        });
        assert_eq!(std::fs::read_to_string(&lock).unwrap(), "another Git process");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn what_a_hook_leaves_running_goes_on_once_git_is_done() {
        let dir = folder();
        std::fs::write(dir.join("git.cmd"), "@start \"\" /b cmd /d /c left.cmd\r\n@exit /b 0\r\n").unwrap();
        std::fs::write(dir.join("left.cmd"), "@ping -n 5 127.0.0.1 >nul\r\n@echo on> went-on.txt\r\n").unwrap();
        let mut git = crate::desktop::command(dir.join("git.cmd"));
        assert!(run(git.current_dir(&dir)).unwrap().status.success());
        assert!(!dir.join("went-on.txt").exists(), "Git's end wasn't waited past");
        wait_for(&dir.join("went-on.txt"));
        let _ = std::fs::remove_dir_all(&dir);
    }
    /// Set where this program is run again to play a part in one of the tests below.
    const PART: &str = "MOLLY_TEST_GIT_PART";

    /// This program, run again for the one test `name`.
    fn again(name: &str) -> Command {
        let mut me = crate::desktop::command(std::env::current_exe().unwrap());
        me.args(["--exact", &format!("git_process::windows_tests::{name}")]).env(PART, "1");
        me
    }

    #[test]
    fn a_program_that_breaks_away_starts_and_stops_with_git() {
        use std::os::windows::process::CommandExt;
        use windows_sys::Win32::System::Threading::{CREATE_BREAKAWAY_FROM_JOB, CREATE_NO_WINDOW};
        if std::env::var_os(PART).is_some() {
            let left = Command::new("cmd")
                .args(["/d", "/c", "left.cmd"])
                .creation_flags(CREATE_NO_WINDOW | CREATE_BREAKAWAY_FROM_JOB)
                .spawn();
            if let Err(error) = left {
                std::fs::write("refused.txt", error.to_string()).unwrap();
            }
            thread::sleep(Duration::from_secs(20));
            return;
        }
        let dir = folder();
        std::fs::write(
            dir.join("left.cmd"),
            "@echo started> started.txt\r\n@ping -n 5 127.0.0.1 >nul\r\n@echo on> went-on.txt\r\n",
        )
        .unwrap();
        let cancel = Cancel::default();
        let stopped = thread::scope(|scope| {
            let work = scope.spawn(|| {
                let mut me = again("a_program_that_breaks_away_starts_and_stops_with_git");
                run_until(me.current_dir(&dir), None, Some(&cancel), Instant::now() + Duration::from_secs(60))
            });
            let until = Instant::now() + Duration::from_secs(15);
            while !dir.join("started.txt").exists() && Instant::now() < until {
                thread::sleep(POLL);
            }
            cancel.cancel();
            work.join().unwrap().unwrap_err()
        });
        assert_eq!(stopped, "Git was stopped.");
        assert!(
            dir.join("started.txt").exists(),
            "it didn't start: {:?}",
            std::fs::read_to_string(dir.join("refused.txt"))
        );
        thread::sleep(Duration::from_secs(7));
        assert!(!dir.join("went-on.txt").exists(), "it went on after Stop");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_native_program_that_a_hook_started_stops_with_git() {
        if std::env::var_os(PART).is_some() {
            std::fs::write("started.txt", "").unwrap();
            thread::sleep(Duration::from_secs(4));
            std::fs::write("went-on.txt", "").unwrap();
            return;
        }
        let dir = folder();
        assert!(run(crate::agent::git_command().current_dir(&dir).args(["init", "-q"])).unwrap().status.success());
        let hooks = dir.join(".git").join("hooks");
        std::fs::create_dir_all(&hooks).unwrap();
        std::fs::write(
            hooks.join("pre-commit"),
            "#!/bin/sh\n\"$NATIVE\" --exact git_process::windows_tests::a_native_program_that_a_hook_started_stops_with_git\n",
        )
        .unwrap();
        let native = std::env::current_exe().unwrap().to_string_lossy().replace('\\', "/");
        let cancel = Cancel::default();
        let stopped = thread::scope(|scope| {
            let work = scope.spawn(|| {
                let mut git = crate::agent::git_command();
                git.args(["-c", "user.name=Molly", "-c", "user.email=test@example.invalid"])
                    .args(["commit", "--allow-empty", "-qm", "First"])
                    .current_dir(&dir)
                    .env(PART, "1")
                    .env("NATIVE", native);
                run_until(&mut git, None, Some(&cancel), Instant::now() + Duration::from_secs(60))
            });
            wait_for(&dir.join("started.txt"));
            cancel.cancel();
            work.join().unwrap().unwrap_err()
        });
        assert_eq!(stopped, "Git was stopped.");
        thread::sleep(Duration::from_secs(6));
        assert!(!dir.join("went-on.txt").exists(), "the hook's program went on after Stop");
        let made = run(crate::agent::git_command().current_dir(&dir).args(["rev-parse", "--verify", "-q", "HEAD"]));
        assert!(!made.unwrap().status.success(), "the commit was made anyway");
        let _ = std::fs::remove_dir_all(&dir);
    }
}
