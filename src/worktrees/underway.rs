//! Git is making or removing a worktree. A file beside the folder says so until it's done, and
//! Git holds that file open: after Molly was cut off, one still held means Git is still at it,
//! and one nobody holds means it was cut off too and left half a folder.
use std::fs::File;
use std::io::{Read as _, Seek as _, Write as _};
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use crate::git_process::{self, Cancel};

pub(super) struct Underway {
    note: PathBuf,
    file: File,
    /// Git was cut off while it removed the folder, which had nothing to lose.
    pub(super) half_removed: bool,
}

const REMOVING: &str = "removing";

fn note_for(folder: &Path) -> Option<PathBuf> {
    Some(folder.with_file_name(format!(".{}.underway", folder.file_name()?.to_str()?)))
}

pub(super) fn left_by(folder: &Path) -> bool {
    note_for(folder).is_some_and(|note| note.exists())
}

impl Underway {
    /// Waits for a Git that is still at work in `folder`.
    pub(super) fn begin(folder: &Path, cancel: Option<&Cancel>, deadline: Instant) -> Result<Underway, String> {
        let note = note_for(folder).ok_or("Its folder’s name has characters Molly can’t use.")?;
        loop {
            if let Some(mut file) =
                take(&note).map_err(|e| format!("Molly can’t write in the folder it goes in. {e}"))?
            {
                let mut said = String::new();
                let _ = file.read_to_string(&mut said);
                return Ok(Underway { note, file, half_removed: said == REMOVING });
            }
            git_process::check_deadline(cancel, deadline)?;
            std::thread::sleep(Duration::from_millis(100));
        }
    }

    pub(super) fn removing(&mut self) -> std::io::Result<()> {
        self.file.set_len(0)?;
        self.file.rewind()?;
        self.file.write_all(REMOVING.as_bytes())?;
        self.file.sync_all()
    }

    /// What Git keeps open while it works.
    pub(super) fn held(&self) -> std::io::Result<File> {
        self.file.try_clone()
    }

    pub(super) fn done(self) {
        let Underway { note, file, .. } = self;
        drop(file);
        let _ = std::fs::remove_file(note);
    }
}

/// `None` while another process has it.
#[cfg(not(windows))]
fn take(note: &Path) -> std::io::Result<Option<File>> {
    let file = File::options().read(true).write(true).create(true).truncate(false).open(note)?;
    match file.try_lock() {
        Ok(()) => Ok(Some(file)),
        Err(std::fs::TryLockError::WouldBlock) => Ok(None),
        // Some shared drives have no locks.
        Err(std::fs::TryLockError::Error(_)) => Ok(Some(file)),
    }
}

/// A lock there ends with the process that took it, so nobody else may open the file instead.
#[cfg(windows)]
fn take(note: &Path) -> std::io::Result<Option<File>> {
    use std::os::windows::fs::OpenOptionsExt;
    const SHARING_VIOLATION: i32 = 32;
    match File::options().read(true).write(true).create(true).truncate(false).share_mode(0).open(note) {
        Ok(file) => Ok(Some(file)),
        Err(e) if e.raw_os_error() == Some(SHARING_VIOLATION) => Ok(None),
        Err(e) => Err(e),
    }
}
