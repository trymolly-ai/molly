//! Starting the engine on macOS and Linux: it gets one end of a socket as its standard input,
//! which nobody else can reach.

use std::io::{self, Read, Write};
use std::net::Shutdown;
use std::os::fd::OwnedFd;
use std::os::unix::net::UnixStream;
use std::os::unix::process::ExitStatusExt;
use std::path::Path;
use std::process::{Child, Command, Stdio};
use std::time::{Duration, Instant};

use crate::failure::Exit;

pub(crate) struct Started {
    pub read: Box<dyn Read + Send>,
    pub write: Box<dyn Write + Send>,
    pub errors: Box<dyn Read + Send>,
    pub process: Process,
    pub cut: Cut,
}

pub(crate) fn start(mut command: Command, _folder: &Path) -> io::Result<Started> {
    // Neither end is passed on to other programs that Molly starts.
    let (ours, theirs) = UnixStream::pair()?;
    let mut process =
        command.stdin(Stdio::from(OwnedFd::from(theirs))).stdout(Stdio::null()).stderr(Stdio::piped()).spawn()?;
    // The command keeps the engine's end, which has to go for the channel to ever close.
    drop(command);
    let errors = process.stderr.take().ok_or(io::ErrorKind::BrokenPipe)?;
    Ok(Started {
        read: Box::new(ours.try_clone()?),
        write: Box::new(Sending(ours.try_clone()?)),
        errors: Box::new(errors),
        process: Process(process),
        cut: Cut(ours),
    })
}

/// Molly's half of the talk. When it's dropped the engine hears that nothing more comes.
struct Sending(UnixStream);

impl Write for Sending {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        self.0.write(bytes)
    }
    fn flush(&mut self) -> io::Result<()> {
        self.0.flush()
    }
}

impl Drop for Sending {
    fn drop(&mut self) {
        let _ = self.0.shutdown(Shutdown::Write);
    }
}

/// Closes the channel. An engine that doesn't leave then is killed by whoever watches it.
pub(crate) struct Cut(UnixStream);

impl Cut {
    pub fn cut(&self) {
        let _ = self.0.shutdown(Shutdown::Both);
    }
}

pub(crate) struct Process(Child);

impl Process {
    /// Waits a little for the program to end by itself, then ends it.
    pub fn end(&mut self, patience: Duration, folder: &Path) -> Exit {
        let until = Instant::now() + patience;
        while Instant::now() < until {
            if let Ok(Some(status)) = self.0.try_wait() {
                let signal = status.signal();
                return Exit {
                    code: status.code().map(|code| code as u32),
                    signal,
                    broken_seal: signal == Some(libc::SIGKILL) && broken_seal(folder),
                    ..Exit::default()
                };
            }
            std::thread::sleep(Duration::from_millis(5));
        }
        let _ = self.0.kill();
        let _ = self.0.wait();
        Exit::default()
    }
}

/// Whether a file of the engine was changed since it was signed. macOS checks each piece of a program as
/// it's loaded and kills it when one doesn't fit, without a word why (Apple's TN3126). `codesign` says
/// so. Without `--deep` it hardly looks at Chromium itself, which is a framework inside the engine.
#[cfg(target_os = "macos")]
fn broken_seal(folder: &Path) -> bool {
    let check = Command::new("/usr/bin/codesign")
        .args(["--verify", "--deep"])
        .arg(folder)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status();
    check.is_ok_and(|status| !status.success())
}

#[cfg(not(target_os = "macos"))]
fn broken_seal(_folder: &Path) -> bool {
    false
}
