//! macOS and Linux: Molly's socket is the engine's standard input.

use std::fs::File;
use std::io;
use std::os::fd::{AsRawFd, FromRawFd, OwnedFd};
use std::os::unix::net::UnixStream;

/// Both ends of the channel, taken off standard input so no process Chromium starts gets a copy:
/// one could speak for the engine, or hide its end from Molly. What libraries print goes to the log.
pub fn take() -> io::Result<(UnixStream, UnixStream)> {
    // SAFETY: only standard descriptors are named, and the copy is checked before it's owned.
    let ours = unsafe { libc::fcntl(libc::STDIN_FILENO, libc::F_DUPFD_CLOEXEC, 3) };
    if ours < 0 {
        return Err(io::Error::last_os_error());
    }
    // SAFETY: `ours` was just made and nothing else has it.
    let channel = UnixStream::from(unsafe { OwnedFd::from_raw_fd(ours) });
    // Only a socket is Molly's. A terminal or a file isn't.
    channel.local_addr()?;
    let nothing = File::open("/dev/null")?;
    // SAFETY: both descriptors of each call are open.
    let moved = unsafe { [libc::dup2(nothing.as_raw_fd(), 0), libc::dup2(libc::STDERR_FILENO, 1)] };
    if moved.contains(&-1) {
        return Err(io::Error::last_os_error());
    }
    Ok((channel.try_clone()?, channel))
}
