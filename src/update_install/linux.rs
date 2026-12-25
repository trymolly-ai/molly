//! Installs an update on Linux: unpacks it beside the running copy, swaps the two and starts the new one.

use std::ffi::CString;
use std::fs::{self, File};
use std::io::{self, Seek};
use std::os::fd::AsRawFd;
use std::os::unix::ffi::OsStrExt;
use std::os::unix::fs::{DirBuilderExt, PermissionsExt};
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::sync::atomic::AtomicU64;
use std::time::{Duration, Instant};

use super::{Installer, release_asset};

pub(super) fn installer(v: &serde_json::Value, tag: &str, version: &str, arch: &str) -> Option<Installer> {
    let arch = match arch {
        "aarch64" => "arm64",
        "x86_64" => "x64",
        _ => return None,
    };
    release_asset(v, tag, version, &format!("linux-{arch}.tar.gz"))
}

pub(super) fn running_install() -> Option<PathBuf> {
    let data = std::env::var_os("XDG_DATA_HOME")
        .filter(|s| !s.is_empty())
        .map(PathBuf::from)
        .or_else(|| Some(PathBuf::from(std::env::var_os("HOME")?).join(".local/share")))?;
    let current = data.canonicalize().ok()?.join("molly");
    let exe = std::env::current_exe().ok()?;
    (exe == current.join("molly") && !fs::symlink_metadata(&current).ok()?.is_symlink()).then_some(current)
}

fn exchange(a: &Path, b: &Path) -> io::Result<()> {
    let a = CString::new(a.as_os_str().as_bytes())?;
    let b = CString::new(b.as_os_str().as_bytes())?;
    // SAFETY: the pointers name live, NUL-terminated paths for the duration of the call.
    let result =
        unsafe { libc::renameat2(libc::AT_FDCWD, a.as_ptr(), libc::AT_FDCWD, b.as_ptr(), libc::RENAME_EXCHANGE) };
    if result == 0 { Ok(()) } else { Err(io::Error::last_os_error()) }
}

pub(super) fn relaunch(exe: &Path) -> io::Result<()> {
    crate::desktop::command(exe)
        .args(rune::without_relaunch_drops(std::env::args_os().skip(1).collect()))
        .env_remove("RUNE_INSTANCE_HANDED")
        .env("RUNE_RELAUNCH_AFTER", std::process::id().to_string())
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .map(drop)
}

/// Has the disk hold everything written so far on the one `folder` is on. Until then a new file is
/// only in memory, and a power cut leaves it empty or cut short.
fn keep_on_disk(folder: &File) -> io::Result<()> {
    // SAFETY: the descriptor is open during the call.
    if unsafe { libc::syncfs(folder.as_raw_fd()) } == 0 { Ok(()) } else { Err(io::Error::last_os_error()) }
}

/// Whether the program at `exe` runs on this computer: one that needs a library or a glibc it
/// doesn't have starts as well as any other, and only then ends. With nothing to read, the browser
/// tools' server ends at once, without a window or a look at any chat.
fn starts(exe: &Path, wait: Duration) -> bool {
    let trial = crate::desktop::command(exe)
        .arg("--mcp-browser")
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn();
    let Ok(mut trial) = trial else { return false };
    let until = Instant::now() + wait;
    loop {
        match trial.try_wait() {
            Ok(Some(status)) => return status.success(),
            Ok(None) if Instant::now() < until => std::thread::sleep(Duration::from_millis(20)),
            _ => {
                let _ = trial.kill();
                let _ = trial.wait();
                return false;
            }
        }
    }
}

const STAGE: &str = ".molly-update-";
const UNPACK: &str = "Couldn’t unpack the update. Check that the disk isn’t full, then try again.";
const REPLACE: &str = "Molly can’t replace itself in this folder. Check its permissions.";

/// A new copy that runs here, unpacked beside the installed one, and what's left once they swap.
/// Its folder goes when this does.
pub(super) struct Prepared {
    stage: PathBuf,
    staged: PathBuf,
    current: PathBuf,
    /// Locked while this lasts, so no other Molly takes the folder for one that's left over.
    _held: Option<File>,
}

impl Drop for Prepared {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.stage);
    }
}

/// Removes the half gigabyte an update leaves beside `current` when Molly is killed or the power goes
/// while it unpacks. Only a Molly that runs from `current` may ask: its copy is a good one.
pub(super) fn clear_cut_off(current: &Path) {
    for entry in current.parent().and_then(|folder| fs::read_dir(folder).ok()).into_iter().flatten().flatten() {
        let name = entry.file_name();
        let id = name.to_str().and_then(|name| name.strip_prefix(STAGE));
        if id.is_some_and(|id| uuid::Uuid::parse_str(id).is_ok())
            && entry.file_type().is_ok_and(|kind| kind.is_dir())
            && File::open(entry.path()).is_ok_and(|folder| folder.try_lock().is_ok())
        {
            let _ = fs::remove_dir_all(entry.path());
        }
    }
}

pub(super) fn prepare(asset: &Installer, archive: &Path, current: &Path) -> Result<Prepared, &'static str> {
    const INVALID: &str = "The download was damaged, so nothing was installed. Download the update again.";
    let mut file = File::open(archive).map_err(|_| INVALID)?;
    asset.verify(&mut file, io::sink(), &AtomicU64::new(0)).map_err(|_| INVALID)?;
    file.rewind().map_err(|_| INVALID)?;
    let folder = asset.name.strip_suffix(".tar.gz").ok_or(INVALID)?;
    // First, as its room may be what this one needs.
    clear_cut_off(current);
    let stage = current.parent().ok_or(REPLACE)?.join(format!("{STAGE}{}", uuid::Uuid::now_v7()));
    fs::DirBuilder::new().mode(0o700).create(&stage).map_err(|_| REPLACE)?;
    let held = File::open(&stage).ok().filter(|folder| folder.try_lock().is_ok());
    let new = Prepared { staged: stage.join(folder), stage, current: current.to_owned(), _held: held };
    let unpacked = crate::desktop::command("tar")
        .args(["--extract", "--gzip", "--file=-", "--no-same-owner", "--no-same-permissions", "--directory"])
        .arg(&new.stage)
        .stdin(file)
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status();
    if !unpacked.is_ok_and(|s| s.success()) {
        return Err(UNPACK);
    }
    let executable = new.staged.join("molly");
    if !fs::symlink_metadata(&new.staged).is_ok_and(|m| m.is_dir())
        || !fs::symlink_metadata(&executable).is_ok_and(|m| m.is_file() && m.permissions().mode() & 0o100 != 0)
    {
        return Err("The update archive doesn’t contain a runnable copy of Molly.");
    }
    // Long enough for a slow disk to read all of it for the first time.
    if !starts(&executable, Duration::from_secs(60)) {
        return Err("The new Molly doesn’t start on this computer, so nothing was changed.");
    }
    if File::open(&new.stage).and_then(|folder| keep_on_disk(&folder)).is_err() {
        return Err(UNPACK);
    }
    Ok(new)
}

impl Prepared {
    /// Swaps the two copies and starts the new one. The old one goes only when both worked.
    pub(super) fn swap(self, launch: impl FnOnce(&Path) -> io::Result<()>) -> Result<(), &'static str> {
        exchange(&self.current, &self.staged).map_err(|_| REPLACE)?;
        // The swap is on the disk too, before the old copy goes. Not every disk can be asked that.
        let _ = self.current.parent().map(File::open).map(|folder| folder.and_then(|f| f.sync_all()));
        // The new process waits for normal Rune shutdown. Start it by the installed path:
        // /proc/self/exe still identifies the old executable, now in the staging directory.
        if launch(&self.current.join("molly")).is_err() {
            if exchange(&self.current, &self.staged).is_err() {
                eprintln!("molly: the previous installation is at {}", self.staged.display());
                std::mem::forget(self);
                return Err("Molly couldn’t restart or restore the previous version. Reinstall from the release page.");
            }
            return Err("Molly couldn’t restart after updating. The previous version was restored.");
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests;
