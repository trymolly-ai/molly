//! Runs Git with a time limit and a way to cancel it, and clears a lock that a stopped Git left behind.

use std::io::{self, Read, Write};
use std::process::{Child, ChildStdout, Command, ExitStatus, Output, Stdio};
use std::sync::{
    Arc,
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
const OUTPUT_LIMIT: usize = 8 * 1024 * 1024;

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
    let (status, stdout, stderr) = run_collecting(cmd, Stdio::null(), input, cancel, deadline, capture)?;
    Ok(Output { status, stdout, stderr })
}

/// Git and everything it starts keep `held` open until they end.
pub(crate) fn run_holding(
    cmd: &mut Command,
    held: std::fs::File,
    cancel: Option<&Cancel>,
    deadline: Instant,
) -> Result<Output, String> {
    let (status, stdout, stderr) = run_collecting(cmd, held.into(), None, cancel, deadline, capture)?;
    Ok(Output { status, stdout, stderr })
}

pub(crate) fn run_streaming<T: Send + 'static>(
    cmd: &mut Command,
    deadline: Instant,
    read: impl FnOnce(ChildStdout) -> io::Result<T> + Send + 'static,
) -> Result<(ExitStatus, T), String> {
    run_collecting(cmd, Stdio::null(), None, None, deadline, read).map(|(status, output, _)| (status, output))
}

fn run_collecting<T: Send + 'static>(
    cmd: &mut Command,
    stdin: Stdio,
    input: Option<&[u8]>,
    cancel: Option<&Cancel>,
    deadline: Instant,
    read: impl FnOnce(ChildStdout) -> io::Result<T> + Send + 'static,
) -> Result<(ExitStatus, T, Vec<u8>), String> {
    check_deadline(cancel, deadline)?;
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
    }
    let mut child = cmd.spawn().map_err(|e| format!("Couldn't run Git: {e}"))?;
    let result = collect(&mut child, input, cancel, deadline, read);
    if result.is_err() {
        terminate(child);
    }
    result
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
    Stderr(io::Result<Vec<u8>>),
    Input(io::Result<()>),
}

fn collect<T: Send + 'static>(
    child: &mut Child,
    input: Option<&[u8]>,
    cancel: Option<&Cancel>,
    deadline: Instant,
    read: impl FnOnce(ChildStdout) -> io::Result<T> + Send + 'static,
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
    thread::Builder::new()
        .spawn(move || {
            let _ = send.send(Pipe::Stderr(capture(stderr)));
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
    let (mut stdout, mut stderr, mut status) = (None, None, None);
    let mut input_done = input.is_none();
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
        }
        if input_done && let (Some(status), Some(_), Some(_)) = (status, &stdout, &stderr) {
            return Ok((status, stdout.unwrap(), stderr.unwrap()));
        }
        thread::sleep(POLL.min(deadline.saturating_duration_since(Instant::now())));
    }
}

fn capture(pipe: impl Read) -> io::Result<Vec<u8>> {
    let mut bytes = Vec::new();
    pipe.take((OUTPUT_LIMIT + 1) as u64).read_to_end(&mut bytes)?;
    if bytes.len() > OUTPUT_LIMIT {
        return Err(io::Error::other("Git sent back more than Molly can read."));
    }
    Ok(bytes)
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

    #[test]
    fn a_noisy_child_cannot_exceed_the_capture_limit() {
        let error = run(crate::desktop::command("/usr/bin/yes").arg("noisy hook")).unwrap_err();
        assert_eq!(error, "Git sent back more than Molly can read.");
    }
}
