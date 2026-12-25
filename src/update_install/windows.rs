//! Updating on Windows: the release's own installer, checked against the release, runs without a
//! window once Molly has quit, and opens Molly again (`packaging/windows/molly.nsi`).

use std::fs::File;
use std::io;
use std::path::{Path, PathBuf};
use std::sync::atomic::AtomicU64;

use super::{Installer, release_asset};

pub(super) fn installer(v: &serde_json::Value, tag: &str, version: &str) -> Option<Installer> {
    // Windows on ARM runs the same one.
    release_asset(v, tag, version, "windows-x64-setup.exe")
}

/// The folder Molly runs from when the installer put it there.
#[cfg(windows)]
pub(super) fn running_install() -> Option<PathBuf> {
    installed_at(&PathBuf::from(std::env::var_os("LOCALAPPDATA")?), &std::env::current_exe().ok()?)
}

/// Only a copy in the folder the installer uses can be replaced by it.
fn installed_at(local: &Path, exe: &Path) -> Option<PathBuf> {
    let folder = local.join("Programs").join("Molly");
    (exe.parent()?.canonicalize().ok()? == folder.canonicalize().ok()? && folder.join("uninstall.exe").is_file())
        .then_some(folder)
}

/// The checked installer, open from the check until it starts, so nothing can change it in between.
pub(super) struct Prepared {
    setup: PathBuf,
    _open: File,
}

pub(super) fn prepare(asset: &Installer, setup: &Path) -> Result<Prepared, &'static str> {
    const INVALID: &str = "The download was damaged, so nothing was installed. Download the update again.";
    let file = open_unchangeable(setup).map_err(|_| INVALID)?;
    asset.verify(&file, io::sink(), &AtomicU64::new(0)).map_err(|_| INVALID)?;
    Ok(Prepared { setup: setup.to_owned(), _open: file })
}

impl Prepared {
    /// Starts the installer, which waits for this Molly to quit before it changes anything.
    pub(super) fn start(self, launch: impl FnOnce(&Path) -> io::Result<()>) -> Result<(), &'static str> {
        launch(&self.setup).map_err(|_| "Windows didn’t start the update. Open the downloaded file to install it.")
    }
}

fn open_unchangeable(path: &Path) -> io::Result<File> {
    let mut options = File::options();
    options.read(true);
    #[cfg(windows)]
    {
        use std::os::windows::fs::OpenOptionsExt;
        const FILE_SHARE_READ: u32 = 1;
        options.share_mode(FILE_SHARE_READ);
    }
    options.open(path)
}

#[cfg(windows)]
pub(super) fn launch(setup: &Path) -> io::Result<()> {
    use std::os::windows::process::CommandExt;
    const CREATE_NO_WINDOW: u32 = 0x0800_0000;
    const CREATE_BREAKAWAY_FROM_JOB: u32 = 0x0100_0000;
    // Not in a job Molly runs in, which could end it with Molly; a job may refuse that.
    let start = |flags| {
        crate::desktop::command(setup)
            .args(["/S", "/UPDATE"])
            .current_dir(std::env::temp_dir())
            .creation_flags(flags)
            .spawn()
            .map(drop)
    };
    start(CREATE_NO_WINDOW | CREATE_BREAKAWAY_FROM_JOB).or_else(|_| start(CREATE_NO_WINDOW))
}

#[cfg(test)]
mod tests {
    use super::*;
    use sha2::{Digest, Sha256};
    use std::fs;

    fn install(
        asset: &Installer,
        setup: &Path,
        launch: impl FnOnce(&Path) -> io::Result<()>,
    ) -> Result<(), &'static str> {
        prepare(asset, setup)?.start(launch)
    }

    #[test]
    fn only_the_checked_installer_starts() {
        let dir = std::env::temp_dir().join(format!("molly-setup-test-{}", uuid::Uuid::now_v7()));
        fs::create_dir(&dir).unwrap();
        let name = "Molly-1.2.3-windows-x64-setup.exe";
        let release = serde_json::json!({"assets": [{
            "name": name, "browser_download_url": format!("{}/download/v1.2.3/{name}", crate::updates::RELEASES),
            "size": 5, "digest": format!("sha256:{:x}", Sha256::digest(b"setup")),
        }]});
        let asset = installer(&release, "v1.2.3", "1.2.3").unwrap();
        assert!(installer(&release, "v1.2.4", "1.2.4").is_none());
        let setup = dir.join(name);
        fs::write(&setup, b"seTup").unwrap();
        assert!(install(&asset, &setup, |_| panic!("a changed installer must not start")).is_err());
        fs::write(&setup, b"setup").unwrap();
        assert!(install(&asset, &setup, |_| Err(io::Error::other("fixture: refused"))).is_err());
        let mut started = None;
        install(&asset, &setup, |path| {
            started = Some(path.to_owned());
            Ok(())
        })
        .unwrap();
        assert_eq!(started, Some(setup));
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn only_an_installed_copy_updates_itself() {
        let local = std::env::temp_dir().join(format!("molly-installed-test-{}", uuid::Uuid::now_v7()));
        let folder = local.join("Programs").join("Molly");
        fs::create_dir_all(&folder).unwrap();
        let exe = folder.join("molly.exe");
        assert_eq!(installed_at(&local, &exe), None, "a folder the installer didn't make");
        fs::write(folder.join("uninstall.exe"), b"").unwrap();
        assert_eq!(installed_at(&local, &exe), Some(folder));
        assert_eq!(installed_at(&local, &local.join("molly.exe")), None);
        fs::remove_dir_all(local).unwrap();
    }
}
