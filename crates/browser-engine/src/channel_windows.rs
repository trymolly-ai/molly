//! Windows: two pipes that Molly made, one for each direction, so reading never waits for writing.

use std::fs::{File, OpenOptions};
use std::io;
use std::os::windows::fs::OpenOptionsExt;

use windows::Win32::Storage::FileSystem::{SECURITY_ANONYMOUS, SECURITY_SQOS_PRESENT};

/// The pipe the engine reads, then the one it writes. `MOLLY_BROWSER_CHANNEL` names them in that
/// order with a comma between. Rust opens files so that no process Chromium starts gets a copy.
pub fn take() -> io::Result<(File, File)> {
    let names = std::env::var("MOLLY_BROWSER_CHANNEL").map_err(io::Error::other)?;
    let (reads, writes) = names.split_once(',').ok_or(io::ErrorKind::InvalidInput)?;
    let open = |name: &str, reading: bool| {
        if !name.starts_with(r"\\.\pipe\") {
            return Err(io::ErrorKind::InvalidInput.into());
        }
        // Whoever holds the other end learns nothing about this process from it.
        let flags = (SECURITY_SQOS_PRESENT | SECURITY_ANONYMOUS).0;
        OpenOptions::new().read(reading).write(!reading).security_qos_flags(flags).open(name)
    };
    Ok((open(reads, true)?, open(writes, false)?))
}
