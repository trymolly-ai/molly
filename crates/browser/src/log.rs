//! What the engine writes to its standard error, kept in its profile folder with when it started
//! and how it ended. The engine gets a pipe and not the file, so nothing in it can fill the disk.

use std::fs::{File, OpenOptions};
use std::io::Write;
use std::path::Path;

/// The most that's kept of each run.
const MOST: usize = 256 * 1024;
/// How much of the end is remembered, to go with a failure.
const TAIL: usize = 1024;

#[derive(Default)]
pub(crate) struct Log {
    file: Option<File>,
    written: usize,
    tail: Vec<u8>,
}

impl Log {
    /// Begins a new file and keeps the one before. Without a file, only the end is remembered.
    pub fn begin(profile: &Path) -> Log {
        let path = profile.join("engine-stderr.log");
        let _ = std::fs::rename(&path, profile.join("engine-stderr.prev.log"));
        Log { file: open(&path).ok(), ..Log::default() }
    }

    /// Takes in what the engine wrote.
    pub fn take(&mut self, said: &[u8]) {
        self.write(said);
        self.tail.extend_from_slice(&said[said.len().saturating_sub(TAIL)..]);
        self.tail.drain(..self.tail.len().saturating_sub(TAIL));
    }

    /// A line of Molly's own.
    pub fn note(&mut self, line: &str) {
        self.write(format!("molly: {line}\n").as_bytes());
    }

    fn write(&mut self, bytes: &[u8]) {
        let fits = &bytes[..bytes.len().min(MOST - self.written)];
        self.written += fits.len();
        if let Some(file) = &mut self.file {
            let _ = file.write_all(fits);
        }
    }

    /// The last few lines the engine wrote.
    pub fn last(&self) -> String {
        let said = String::from_utf8_lossy(&self.tail);
        let mut lines: Vec<&str> = said.lines().rev().map(str::trim).filter(|line| !line.is_empty()).take(4).collect();
        lines.reverse();
        let lines = lines.join(" / ");
        lines.char_indices().rev().nth(499).map_or(&*lines, |(at, _)| &lines[at..]).to_owned()
    }
}

/// Never through a link, which could make Molly write over another file.
fn open(path: &Path) -> std::io::Result<File> {
    let mut how = OpenOptions::new();
    how.write(true).create(true).truncate(true);
    #[cfg(unix)]
    std::os::unix::fs::OpenOptionsExt::custom_flags(
        std::os::unix::fs::OpenOptionsExt::mode(&mut how, 0o600),
        libc::O_NOFOLLOW,
    );
    #[cfg(windows)]
    std::os::windows::fs::OpenOptionsExt::custom_flags(
        &mut how,
        windows_sys::Win32::Storage::FileSystem::FILE_FLAG_OPEN_REPARSE_POINT,
    );
    how.open(path)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_run_fills_no_more_than_its_share_and_the_run_before_is_kept() {
        let folder = std::env::temp_dir().join(format!("molly-engine-log-{}", std::process::id()));
        std::fs::create_dir_all(&folder).unwrap();
        let mut log = Log::begin(&folder);
        for _ in 0..200 {
            log.take(&[b'x'; 5000]);
        }
        log.take(b"\nfirst\n\nsecond\nthird\nfourth\nfifth\n");
        assert_eq!(log.last(), "second / third / fourth / fifth");
        assert_eq!(std::fs::metadata(folder.join("engine-stderr.log")).unwrap().len(), MOST as u64);
        log.take("ö".repeat(900).as_bytes());
        assert_eq!(log.last().chars().count(), 500);
        Log::begin(&folder).note("started");
        assert_eq!(std::fs::read_to_string(folder.join("engine-stderr.log")).unwrap(), "molly: started\n");
        assert_eq!(std::fs::metadata(folder.join("engine-stderr.prev.log")).unwrap().len(), MOST as u64);
        std::fs::remove_dir_all(folder).unwrap();
    }

    #[cfg(unix)]
    #[test]
    fn nothing_is_written_through_a_link() {
        let folder = std::env::temp_dir().join(format!("molly-engine-log-link-{}", std::process::id()));
        std::fs::create_dir_all(&folder).unwrap();
        std::fs::write(folder.join("mine"), "kept").unwrap();
        std::os::unix::fs::symlink(folder.join("mine"), folder.join("log")).unwrap();
        assert!(open(&folder.join("log")).is_err());
        assert_eq!(std::fs::read_to_string(folder.join("mine")).unwrap(), "kept");
        std::fs::remove_dir_all(folder).unwrap();
    }
}
