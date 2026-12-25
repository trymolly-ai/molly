//! Getting a newer Molly onto this computer: the release's file for it (a disk image, an archive or
//! an installer) downloaded in the background, its size and SHA-256 checked against the release,
//! then, only when the person asks, installed over this copy of Molly and Molly restarted. Nothing restarts on its own, and
//! chats still working are named before anything stops them. The app keeps macOS's download
//! quarantine, so a build without a Developer ID may need approving again after it restarts.

use std::fs::{self, File};
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
#[cfg(target_os = "macos")]
use std::process::Stdio;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Duration;

use sha2::{Digest, Sha256};

use crate::state::{Molly, Overlay, Toast, ToastOffer};
use crate::updates::RELEASES;

#[cfg(target_os = "linux")]
mod linux;
#[cfg(any(test, windows))]
mod windows;

/// How often the download's progress redraws while it runs.
const PROGRESS_EVERY: Duration = Duration::from_millis(100);

/// Puts an update that's unpacked and checked in this Molly's place, which takes a moment. Dropped
/// instead, it leaves Molly as it was.
#[cfg(any(test, target_os = "linux", target_os = "macos", windows))]
type Swap = Box<dyn FnOnce() -> Result<(), &'static str> + Send>;

/// The release's disk image for this Mac.
#[derive(Clone, Debug, PartialEq)]
pub struct Installer {
    pub(crate) name: String,
    pub(crate) url: String,
    pub(crate) bytes: u64,
    pub(crate) sha256: String,
}

#[derive(Default)]
pub enum Download {
    #[default]
    Idle,
    /// Bytes so far, shared with the download's thread.
    Fetching(Arc<AtomicU64>),
    Ready(PathBuf),
    #[cfg(any(target_os = "linux", target_os = "macos", windows))]
    Installing,
    /// Why it stopped, and the disk image when one was downloaded (an install that couldn't
    /// replace this copy still has it to open by hand).
    Failed {
        why: &'static str,
        image: Option<PathBuf>,
        /// Whether trying again can help, once the person has seen to what's wrong.
        again: bool,
    },
}

impl Download {
    /// How far the download is, from 0 to 1.
    pub fn fraction(&self, total: u64) -> Option<f32> {
        match self {
            Download::Fetching(done) if total > 0 => {
                Some((done.load(Ordering::Relaxed) as f64 / total as f64).min(1.0) as f32)
            }
            _ => None,
        }
    }

    pub fn done_bytes(&self) -> u64 {
        if let Download::Fetching(done) = self { done.load(Ordering::Relaxed) } else { 0 }
    }
}

/// Only the exact artifact published by package-app.sh for this version and CPU.
#[cfg(any(test, target_os = "macos"))]
fn installer(v: &serde_json::Value, tag: &str, version: &str, arch: &str) -> Option<Installer> {
    let cpu = match arch {
        "aarch64" => "Apple-Silicon",
        "x86_64" => "Intel",
        _ => return None,
    };
    release_asset(v, tag, version, &format!("{cpu}.dmg"))
}

pub(crate) fn native_installer(v: &serde_json::Value, tag: &str, version: &str) -> Option<Installer> {
    #[cfg(target_os = "macos")]
    return installer(v, tag, version, std::env::consts::ARCH);
    #[cfg(target_os = "linux")]
    return linux::installer(v, tag, version, std::env::consts::ARCH);
    #[cfg(windows)]
    return windows::installer(v, tag, version);
    #[cfg(not(any(target_os = "macos", target_os = "linux", windows)))]
    {
        let _ = (v, tag, version);
        None
    }
}

fn release_asset(v: &serde_json::Value, tag: &str, version: &str, suffix: &str) -> Option<Installer> {
    if !version.bytes().all(|c| c == b'.' || c.is_ascii_digit()) {
        return None;
    }
    let name = format!("Molly-{version}-{suffix}");
    let url = format!("{RELEASES}/download/{tag}/{name}");
    let asset = v["assets"].as_array()?.iter().find(|a| a["name"] == name && a["browser_download_url"] == url)?;
    let sha256 = asset["digest"].as_str()?.strip_prefix("sha256:")?.to_ascii_lowercase();
    let bytes = asset["size"].as_u64()?;
    if !(1..=1024 * 1024 * 1024).contains(&bytes)
        || sha256.len() != 64
        || !sha256.bytes().all(|c| c.is_ascii_hexdigit())
    {
        return None;
    }
    Some(Installer { name, url, bytes, sha256 })
}

impl Installer {
    pub fn bytes(&self) -> u64 {
        self.bytes
    }

    fn verify(&self, mut input: impl Read, mut output: impl Write, progress: &AtomicU64) -> Result<(), ()> {
        let mut digest = Sha256::new();
        let mut buf = [0; 64 * 1024];
        let mut left = self.bytes;
        loop {
            let n = input.read(&mut buf).map_err(|_| ())?;
            if n == 0 {
                break;
            }
            left = left.checked_sub(n as u64).ok_or(())?;
            digest.update(&buf[..n]);
            output.write_all(&buf[..n]).map_err(|_| ())?;
            progress.fetch_add(n as u64, Ordering::Relaxed);
        }
        (left == 0 && format!("{:x}", digest.finalize()) == self.sha256).then_some(()).ok_or(())
    }

    fn stage(&self, progress: &AtomicU64) -> Result<PathBuf, ()> {
        self.stage_in(&downloads().ok_or(())?, progress, || {
            Ok(agent(&self.url).get(&self.url).call().map_err(|_| ())?.into_body().into_reader())
        })
    }

    /// The verified download in `folder`, fetched unless it's there. Anything else in it is an older
    /// update, or what was left when Molly quit during a download.
    fn stage_in<R: Read>(
        &self,
        folder: &Path,
        progress: &AtomicU64,
        fetch: impl FnOnce() -> Result<R, ()>,
    ) -> Result<PathBuf, ()> {
        let dir = folder.join(&self.sha256);
        let path = dir.join(&self.name);
        clear_except(folder, &dir);
        clear_except(&dir, &path);
        fs::create_dir_all(&dir).map_err(|_| ())?;
        if let Ok(file) = File::open(&path)
            && self.verify(file, std::io::sink(), progress).is_ok()
        {
            return Ok(path);
        }
        progress.store(0, Ordering::Relaxed);
        let body = fetch()?;
        let partial = dir.join(format!("{}.part", uuid::Uuid::now_v7()));
        let mut file = File::create_new(&partial).map_err(|_| ())?;
        let result = (|| {
            self.verify(body, &mut file, progress)?;
            file.sync_all().map_err(|_| ())?;
            #[cfg(target_os = "macos")]
            quarantine(&partial)?;
            fs::rename(&partial, &path).map_err(|_| ())?;
            Ok(path)
        })();
        if result.is_err() {
            let _ = fs::remove_file(partial);
        }
        result
    }
}

/// Where updates are downloaded to.
fn downloads() -> Option<PathBuf> {
    Some(rune::dirs::AppDirs::new(crate::store::APP_ID)?.cache().join("Updates"))
}

/// This Molly is the newest, so nothing that's left of an update is of use any more. Run off the UI
/// thread.
pub(crate) fn clear_downloads() {
    if let Some(folder) = downloads() {
        let _ = fs::remove_dir_all(folder);
    }
    #[cfg(target_os = "linux")]
    if let Some(current) = linux::running_install() {
        linux::clear_cut_off(&current);
    }
}

/// How many bytes still fit on the disk `folder` is on, where the system says.
fn room(folder: &Path) -> Option<u64> {
    #[cfg(unix)]
    {
        use std::os::unix::ffi::OsStrExt;
        let folder = std::ffi::CString::new(folder.as_os_str().as_bytes()).ok()?;
        // SAFETY: a zeroed statvfs is valid, and the path is NUL-terminated and lives during the call.
        let mut disk: libc::statvfs = unsafe { std::mem::zeroed() };
        (unsafe { libc::statvfs(folder.as_ptr(), &mut disk) } == 0).then(|| disk.f_bavail as u64 * disk.f_frsize as u64)
    }
    #[cfg(not(unix))]
    {
        let _ = folder;
        None
    }
}

fn why_no_download(room: Option<u64>, bytes: u64) -> &'static str {
    if room.is_some_and(|room| room < bytes) {
        "There isn’t enough room on the disk for the update. Make some room, then try again."
    } else {
        "Couldn’t download or verify the update. Check your connection."
    }
}

/// Removes what's in `folder` but for `keep`. What can't be removed is left for the next time.
fn clear_except(folder: &Path, keep: &Path) {
    for entry in fs::read_dir(folder).into_iter().flatten().flatten() {
        let path = entry.path();
        if path == keep {
            continue;
        }
        let _ = if entry.file_type().is_ok_and(|kind| kind.is_dir()) {
            fs::remove_dir_all(path)
        } else {
            fs::remove_file(path)
        };
    }
}

/// Gives up when nothing comes for a while, not after a set time: an update is some 200 MB, which a
/// slow connection takes long over.
fn agent(url: &str) -> ureq::Agent {
    const SILENCE: Option<Duration> = Some(Duration::from_secs(60));
    safe_download::client(url)
        .https_only(true)
        .timeout_resolve(SILENCE)
        .timeout_connect(SILENCE)
        .timeout_per_read(SILENCE)
        .user_agent("Molly")
        .build()
        .new_agent()
}

// A native HTTP client doesn't get Safari's automatic download quarantine. Keep macOS's own
// check of a downloaded app in place.
#[cfg(target_os = "macos")]
fn quarantine(path: &Path) -> Result<(), ()> {
    let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_err(|_| ())?;
    let value = format!("0083;{:x};Molly;{}", now.as_secs(), uuid::Uuid::now_v7());
    let status = crate::desktop::command("/usr/bin/xattr")
        .args(["-w", "com.apple.quarantine", &value])
        .arg(path)
        .status()
        .map_err(|_| ())?;
    status.success().then_some(()).ok_or(())
}

/// A download mark with what Finder adds to it when someone moves an app: macOS still checks the app
/// but runs it from where it is. Without it macOS runs a marked app from a read-only copy elsewhere,
/// where Molly couldn't install its next update.
#[cfg(any(test, target_os = "macos"))]
fn moved_by_hand(mark: &str) -> Option<String> {
    const DO_NOT_TRANSLOCATE: u32 = 0x0100;
    let (flags, rest) = mark.trim().split_once(';')?;
    let flags = u32::from_str_radix(flags, 16).ok()? | DO_NOT_TRANSLOCATE;
    Some(format!("{flags:04x};{rest}"))
}

/// Has macOS run the app at `bundle` from there. One it can't mark still installs.
#[cfg(target_os = "macos")]
fn run_in_place(bundle: &Path) {
    let xattr = |args: &[&str]| {
        let mut cmd = crate::desktop::command("/usr/bin/xattr");
        cmd.args(args).arg(bundle).stderr(Stdio::null());
        cmd
    };
    let mark = xattr(&["-p", "com.apple.quarantine"]).output().ok().filter(|out| out.status.success());
    if let Some(mark) = mark.and_then(|out| moved_by_hand(&String::from_utf8_lossy(&out.stdout))) {
        let _ = xattr(&["-w", "com.apple.quarantine", &mark]).status();
    }
}

/// The `.app` this process runs from, or `None` for a build run from source.
#[cfg(target_os = "macos")]
fn running_bundle() -> Option<PathBuf> {
    let exe = std::env::current_exe().ok()?.canonicalize().ok()?;
    exe.ancestors().find(|p| p.extension().is_some_and(|e| e == "app")).map(Path::to_path_buf)
}

/// What a bundle's `Info.plist` says for `key`.
#[cfg(target_os = "macos")]
fn bundle_value(bundle: &Path, key: &str) -> Option<String> {
    let out = crate::desktop::command("plutil")
        .args(["-extract", key, "raw", "-o", "-"])
        .arg(bundle.join("Contents/Info.plist"))
        .stderr(Stdio::null())
        .output()
        .ok()?;
    out.status.success().then(|| String::from_utf8_lossy(&out.stdout).trim().to_owned())
}

/// The disk image's Molly, copied beside `current`: mounted read-only and checked to be Molly at
/// `version`.
#[cfg(target_os = "macos")]
fn prepare(image: &Path, current: &Path, version: &str) -> Result<Staged, &'static str> {
    let mount = std::env::temp_dir().join(format!("molly-update-{}", uuid::Uuid::now_v7()));
    let _ = fs::create_dir_all(&mount);
    let attached = crate::desktop::command("hdiutil")
        .args(["attach", "-nobrowse", "-readonly", "-noautoopen", "-quiet", "-mountpoint"])
        .arg(&mount)
        .arg(image)
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status();
    if !attached.is_ok_and(|s| s.success()) {
        return Err("Couldn’t open the downloaded disk image.");
    }
    let result = copy_from(&mount, current, version);
    let _ = crate::desktop::command("hdiutil")
        .args(["detach", "-quiet"])
        .arg(&mount)
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status();
    let _ = fs::remove_dir(&mount);
    result.map(Staged)
}

/// A new copy beside the installed one, removed unless it took its place.
#[cfg(target_os = "macos")]
struct Staged(PathBuf);

#[cfg(target_os = "macos")]
impl Drop for Staged {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

/// Puts the new copy where `current` is. The old one is removed after the swap.
#[cfg(target_os = "macos")]
fn swap(staged: &Staged, current: &Path) -> Result<(), &'static str> {
    let parent = current.parent().ok_or("Couldn’t find where Molly is installed.")?;
    let name = current.file_name().ok_or("Couldn’t find where Molly is installed.")?.to_string_lossy();
    let old = parent.join(format!(".{name}.old-{}", uuid::Uuid::now_v7()));
    fs::rename(current, &old).map_err(|_| "Molly can’t replace itself in this folder. Check its permissions.")?;
    if fs::rename(&staged.0, current).is_err() {
        let _ = fs::rename(&old, current);
        return Err("Molly can’t replace itself in this folder. Check its permissions.");
    }
    // The running process keeps its files open; removing the old copy doesn't disturb it.
    std::thread::spawn(move || {
        let _ = fs::remove_dir_all(old);
    });
    Ok(())
}

#[cfg(target_os = "macos")]
fn copy_from(mount: &Path, current: &Path, version: &str) -> Result<PathBuf, &'static str> {
    let found = fs::read_dir(mount)
        .map_err(|_| "Couldn’t read the downloaded disk image.")?
        .flatten()
        .map(|e| e.path())
        .find(|p| {
            p.extension().is_some_and(|e| e == "app")
                && bundle_value(p, "CFBundleIdentifier").as_deref() == Some(crate::store::APP_ID)
        })
        .ok_or("The disk image doesn’t contain Molly.")?;
    if bundle_value(&found, "CFBundleShortVersionString").as_deref() != Some(version) {
        return Err("The disk image holds a different version of Molly.");
    }
    let parent = current.parent().ok_or("Couldn’t find where Molly is installed.")?;
    // A name of its own, as the copy of an earlier try may still be on its way out.
    let staged = parent.join(format!(".Molly.update-{}.app", uuid::Uuid::now_v7()));
    let copied =
        crate::desktop::command("ditto").arg(&found).arg(&staged).stdout(Stdio::null()).stderr(Stdio::null()).status();
    if !copied.is_ok_and(|s| s.success()) {
        let _ = fs::remove_dir_all(&staged);
        return Err("Molly can’t write to the folder it’s installed in. Check its permissions.");
    }
    run_in_place(&staged);
    Ok(staged)
}

impl Molly {
    pub(crate) fn offer_update(&mut self, update: Option<crate::updates::Update>) {
        if self.update != update {
            self.update = update;
            self.update_download = Download::Idle;
            self.update_confirm = false;
        }
        if self.settings.download_updates {
            self.download_update();
        }
    }

    pub fn open_update(&mut self) {
        self.update_confirm = false;
        self.overlay = Some(Overlay::Update);
    }

    pub fn download_update(&mut self) {
        let Some(asset) = self.update.as_ref().and_then(|u| u.installer.clone()) else { return };
        if cfg!(test)
            || rune::is_headless()
            || !matches!(self.update_download, Download::Idle | Download::Failed { image: None, .. })
        {
            return;
        }
        let progress = Arc::new(AtomicU64::new(0));
        self.update_download = Download::Fetching(progress.clone());
        self.spawn_job(move || {
            let result = asset
                .stage(&progress)
                .map_err(|()| why_no_download(downloads().and_then(|d| d.ancestors().find_map(room)), asset.bytes));
            Box::new(move |s: &mut Molly| {
                if s.update.as_ref().and_then(|u| u.installer.as_ref()) != Some(&asset) {
                    return;
                }
                s.update_download = match result {
                    Ok(path) => {
                        let version = s.update.as_ref().map(|u| u.version.clone()).unwrap_or_default();
                        // Said once, quietly; the sidebar's key keeps offering it.
                        if s.overlay != Some(Overlay::Update) {
                            s.toast = Some(Toast {
                                message: format!("Molly {version} is ready to install"),
                                undo: false,
                                open_chat: None,
                                offer: Some(ToastOffer::InstallUpdate),
                            });
                        }
                        Download::Ready(path)
                    }
                    Err(why) => Download::Failed { why, image: None, again: true },
                };
            })
        });
    }

    /// Try again, after a download or an install that failed. What's downloaded is checked once more
    /// and used if it's whole.
    pub fn retry_update(&mut self) {
        if matches!(self.update_download, Download::Failed { again: true, .. }) {
            self.update_download = Download::Idle;
            self.download_update();
        }
    }

    /// Chats still working, which a restart would stop.
    pub fn chats_working(&self) -> usize {
        self.threads.iter().filter(|t| self.chat_busy(t.id)).count()
    }

    /// Install and restart, asked for by the person. With chats still working, the update
    /// window says so first and installs only once `anyway`.
    pub fn install_update(&mut self, anyway: bool) {
        let Download::Ready(image) = &self.update_download else { return };
        let image = image.clone();
        if !image.is_file() {
            self.update_download =
                Download::Failed { why: "The downloaded update is gone. Download it again.", image: None, again: true };
            return;
        }
        if self.chats_working() > 0 && !anyway {
            self.update_confirm = true;
            return;
        }
        // Restarting quits, so it asks as any quit does when the latest changes can't be saved.
        if !self.may_quit() {
            return;
        }
        #[cfg(not(any(target_os = "linux", target_os = "macos", windows)))]
        {
            self.update_download = Download::Failed {
                why: "Molly can’t replace itself on this system.",
                image: Some(image),
                again: false,
            };
        }
        #[cfg(any(target_os = "linux", target_os = "macos", windows))]
        self.install_native_update(image, anyway);
    }

    #[cfg(any(target_os = "linux", target_os = "macos", windows))]
    fn install_native_update(&mut self, image: PathBuf, anyway: bool) {
        #[cfg(target_os = "linux")]
        let (Some(current), Some(asset)) =
            (linux::running_install(), self.update.as_ref().and_then(|u| u.installer.clone()))
        else {
            self.update_download = Download::Failed {
                why: "Molly can update only a copy installed with install.sh.",
                image: Some(image),
                again: false,
            };
            return;
        };
        #[cfg(windows)]
        let (Some(_), Some(asset)) =
            (windows::running_install(), self.update.as_ref().and_then(|u| u.installer.clone()))
        else {
            self.update_download = Download::Failed {
                why: "This copy of Molly wasn’t installed, so it can’t replace itself. Open the downloaded file to install Molly.",
                image: Some(image),
                again: false,
            };
            return;
        };
        #[cfg(target_os = "macos")]
        let Some(current) = running_bundle() else {
            self.update_download = Download::Failed {
                why: "This copy of Molly runs from source, so it can’t replace itself. Open the disk image to install.",
                image: Some(image),
                again: false,
            };
            return;
        };
        #[cfg(target_os = "macos")]
        if current.components().any(|part| part.as_os_str() == "AppTranslocation") {
            self.update_download = Download::Failed {
                why: "macOS runs this Molly from a read-only copy, so it can’t replace itself. In Finder, move Molly out of Applications and back, then open it again.",
                image: Some(image),
                again: false,
            };
            return;
        }
        #[cfg(target_os = "macos")]
        let version = self.update.as_ref().map(|u| u.version.clone()).unwrap_or_default();
        self.update_confirm = false;
        self.update_download = Download::Installing;
        self.spawn_job(move || {
            #[cfg(target_os = "linux")]
            let ready = linux::prepare(&asset, &image, &current)
                .map(|new| -> Swap { Box::new(move || new.swap(linux::relaunch)) });
            #[cfg(windows)]
            let ready =
                windows::prepare(&asset, &image).map(|new| -> Swap { Box::new(move || new.start(windows::launch)) });
            #[cfg(target_os = "macos")]
            let ready =
                prepare(&image, &current, &version).map(|new| -> Swap { Box::new(move || swap(&new, &current)) });
            Box::new(move |s: &mut Molly| match ready {
                Ok(swap) => s.finish_update(swap, image, anyway),
                Err(why) => s.update_download = Download::Failed { why, image: Some(image), again: true },
            })
        });
    }

    /// The last look before Molly quits. Unpacking takes a while, in which a chat can start or the
    /// disk fill up: then nothing is replaced, and the person is asked as if they'd just pressed.
    #[cfg(any(test, target_os = "linux", target_os = "macos", windows))]
    fn finish_update(&mut self, swap: Swap, image: PathBuf, anyway: bool) {
        let cut_off = !anyway && self.chats_working() > 0;
        if cut_off || !self.may_quit() {
            self.update_download = Download::Ready(image);
            if cut_off {
                self.open_update();
                self.update_confirm = true;
            }
            // Removing what was unpacked takes a moment too.
            std::thread::spawn(move || drop(swap));
            return;
        }
        self.spawn_job(move || {
            let done = swap();
            Box::new(move |s: &mut Molly| match done {
                Ok(()) => s.update_relaunch = true,
                Err(why) => s.update_download = Download::Failed { why, image: Some(image), again: true },
            })
        });
    }

    /// Shows the downloaded disk image in Finder, to install by hand.
    pub fn reveal_update(&mut self) {
        let image = match &self.update_download {
            Download::Ready(path) | Download::Failed { image: Some(path), .. } => path.clone(),
            _ => return,
        };
        self.overlay = None;
        self.reveal_in_finder(&image.to_string_lossy());
    }

    /// Each poll: redraws the download's progress while it runs, and restarts once an install
    /// is in place (quitting saves everything first, as any quit does).
    pub fn sync_update(&mut self, tx: &mut rune::Tx) -> bool {
        if std::mem::take(&mut self.update_relaunch) {
            // The new copy (Linux) or the installer (Windows) already waits for this one to quit.
            #[cfg(any(target_os = "linux", windows))]
            tx.quit();
            #[cfg(not(any(target_os = "linux", windows)))]
            tx.relaunch();
            return true;
        }
        if let Download::Fetching(done) = &self.update_download {
            tx.wake_after(PROGRESS_EVERY);
            let now = done.load(Ordering::Relaxed);
            return std::mem::replace(&mut self.update_seen, now) != now;
        }
        false
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    pub(crate) fn fixture(bytes: u64) -> Installer {
        Installer {
            name: "Molly-0.3.0-Apple-Silicon.dmg".into(),
            url: format!("{RELEASES}/download/v0.3.0/Molly-0.3.0-Apple-Silicon.dmg"),
            bytes,
            sha256: "0".repeat(64),
        }
    }

    #[test]
    fn mac_installers_match_the_release_cpu_size_and_digest() {
        let mut release = serde_json::json!({"assets": [{
            "name": "Molly-1.2.3-Apple-Silicon.dmg",
            "browser_download_url": format!("{RELEASES}/download/v1.2.3/Molly-1.2.3-Apple-Silicon.dmg"),
            "size": 3, "digest": format!("sha256:{:x}", Sha256::digest(b"abc")),
        }]});
        let asset = installer(&release, "v1.2.3", "1.2.3", "aarch64").unwrap();
        assert!(installer(&release, "v1.2.3", "1.2.3", "x86_64").is_none());
        assert!(installer(&release, "v1.2.4", "1.2.4", "aarch64").is_none());
        let progress = AtomicU64::new(0);
        for data in ["ab", "abcd", "xyz"] {
            assert!(asset.verify(data.as_bytes(), Vec::new(), &progress).is_err());
        }
        progress.store(0, Ordering::Relaxed);
        let mut out = Vec::new();
        asset.verify(&b"abc"[..], &mut out, &progress).unwrap();
        assert_eq!(
            (out.as_slice(), progress.load(Ordering::Relaxed)),
            (&b"abc"[..], 3),
            "progress counts what arrived"
        );
        release["assets"][0]["browser_download_url"] = serde_json::json!("https://example.org/not-molly.dmg");
        assert!(installer(&release, "v1.2.3", "1.2.3", "aarch64").is_none());
    }

    #[test]
    fn a_download_leaves_only_itself_on_the_disk() {
        let folder = std::env::temp_dir().join(format!("molly-downloads-{}", uuid::Uuid::now_v7()));
        let asset = Installer { sha256: format!("{:x}", Sha256::digest(b"abc")), ..fixture(3) };
        let dir = folder.join(&asset.sha256);
        let older = folder.join("an older update");
        for (dir, file) in [(&dir, "cut off.part"), (&older, "Molly-0.2.0.dmg")] {
            fs::create_dir_all(dir).unwrap();
            fs::write(dir.join(file), "abcdef").unwrap();
        }
        let progress = AtomicU64::new(0);
        let left = || {
            let names = |dir: &Path| -> Vec<_> {
                fs::read_dir(dir).unwrap().flatten().map(|e| e.file_name().into_string().unwrap()).collect()
            };
            (names(&folder), names(&dir))
        };
        let only = (vec![asset.sha256.clone()], vec![asset.name.clone()]);
        let path = asset.stage_in(&folder, &progress, || Ok(&b"abc"[..])).unwrap();
        assert_eq!((fs::read(&path).unwrap(), left()), (b"abc".to_vec(), only.clone()));
        let again = asset.stage_in(&folder, &progress, || -> Result<&[u8], ()> { panic!("it's here already") });
        assert_eq!((again, left()), (Ok(path.clone()), only));
        fs::write(&path, "abd").unwrap();
        assert!(asset.stage_in(&folder, &progress, || Ok(&b"ab"[..])).is_err());
        assert!(!left().1.iter().any(|name| name.ends_with(".part")), "a failed download leaves nothing half done");
        fs::remove_dir_all(folder).unwrap();
    }

    #[test]
    fn a_slow_download_may_take_as_long_as_it_needs() {
        let agent = agent(RELEASES);
        let limits = agent.config().timeouts();
        assert_eq!((limits.global, limits.per_call, limits.recv_body), (None, None, None));
        let stalls = agent.config().timeout_per_read();
        assert!(stalls.is_some() && limits.connect.is_some(), "one that stalls still ends");
    }

    #[test]
    fn progress_reads_as_a_fraction() {
        let done = Arc::new(AtomicU64::new(12_000_000));
        let d = Download::Fetching(done.clone());
        assert_eq!(d.fraction(48_000_000), Some(0.25));
        done.store(60_000_000, Ordering::Relaxed);
        assert_eq!(d.fraction(48_000_000), Some(1.0), "never past the whole");
        assert_eq!(Download::Idle.fraction(48_000_000), None);
    }

    #[test]
    fn completing_an_install_requests_restart_in_the_same_poll() {
        use rune::{Env, Runtime};
        let mut rt = Runtime::new(crate::tests::hermetic(), crate::shell::view, (560.0, 480.0), Env::new(false, 1.0));
        rt.update(|s, tx| {
            let (sender, _) = s.jobs.sender();
            sender.send(Box::new(|s| s.update_relaunch = true)).unwrap();
            crate::poll(s, 0.0, tx);
        });
        assert!(!rt.state.update_relaunch, "the job's restart must not wait for another poll");
        assert!(rt.take_shell_request().is_some(), "the completed install requests restart");
    }

    #[test]
    fn working_chats_hold_the_restart_until_asked_again() {
        let mut s = crate::tests::hermetic();
        let image = std::env::temp_dir().join(format!("molly-update-{}.dmg", std::process::id()));
        std::fs::write(&image, b"dmg").unwrap();
        let mut busy = crate::thread::Thread::new(1, "Still working".into(), None);
        busy.status = crate::thread::ThreadStatus::Working;
        s.threads.push(busy);
        s.update_download = Download::Ready(image.clone());
        s.install_update(false);
        assert!(s.update_confirm, "a working chat is named before anything stops");
        assert!(matches!(s.update_download, Download::Ready(_)), "nothing installs yet");
        // A test binary isn't an app bundle: asked again, it says so and keeps the image to open.
        s.install_update(true);
        assert!(matches!(&s.update_download, Download::Failed { image: Some(p), .. } if *p == image));
        assert!(!s.update_relaunch, "never restarts on its own");
        let _ = std::fs::remove_file(image);
    }

    #[test]
    fn the_update_window_walks_from_download_to_restart() {
        use crate::updates::Update;
        use rune::{Env, Runtime};
        let update = Update {
            version: "0.3.0".into(),
            url: format!("{RELEASES}/tag/v0.3.0"),
            installer: Some(fixture(48_000_000)),
        };
        let image = std::env::temp_dir().join(format!("molly-window-{}.dmg", std::process::id()));
        std::fs::write(&image, b"dmg").unwrap();
        for dark in [false, true] {
            let theme = if dark { "dark" } else { "light" };
            let mut s = crate::tests::hermetic();
            s.update = Some(update.clone());
            let mut busy = crate::thread::Thread::new(1, "Port the settings page".into(), None);
            busy.status = crate::thread::ThreadStatus::Working;
            s.threads.push(busy);
            let mut rt = Runtime::new(s, crate::shell::view, (1240.0, 780.0), Env::new(dark, 1.0));
            rt.set_system_reduced_motion(true);
            rt.frame(0.0);
            assert!(rt.find("sidebar-update-dot").is_some(), "a step is waiting");
            let click = |rt: &mut Runtime<Molly>, key: &str| {
                let (x, y) = rt.find(key).unwrap_or_else(|| panic!("{key} should show"));
                rt.pointer_down(x, y);
                rt.pointer_up(x, y);
                rt.frame(0.0);
            };
            click(&mut rt, "sidebar-update");
            assert!(rt.find("update-download").is_some());
            let dialog = |rt: &Runtime<Molly>| {
                rt.elements().into_iter().find(|e| e.key.as_deref() == Some("update-dialog")).unwrap().rect
            };
            let initial = dialog(&rt);
            crate::tests::snap_window(&mut rt, &format!("update-window-available-{theme}"));
            // Downloading: progress in the window and on the key, which loses its dot.
            let done = Arc::new(AtomicU64::new(20_000_000));
            rt.update(|s, _| s.update_download = Download::Fetching(done.clone()));
            rt.frame(0.0);
            assert_eq!(dialog(&rt), initial, "starting the download keeps the dialog in place");
            assert!(rt.find("update-bar-fill").is_some() && rt.find("sidebar-update-dot").is_none());
            let [_, _, w, _] =
                rt.elements().into_iter().find(|e| e.key.as_deref() == Some("update-bar-fill")).unwrap().rect;
            assert!((w - 368.0 * 20.0 / 48.0).abs() < 1.0, "the bar shows how far: {w}");
            crate::tests::snap_window(&mut rt, &format!("update-window-downloading-{theme}"));
            // Ready: installing waits for a press, and a working chat is named first.
            let path = image.clone();
            rt.update(move |s, _| s.update_download = Download::Ready(path));
            rt.frame(0.0);
            crate::tests::snap_window(&mut rt, &format!("update-window-ready-{theme}"));
            assert_eq!(dialog(&rt), initial, "install actions appear without moving the dialog");
            click(&mut rt, "update-install");
            assert!(rt.find("update-warning").is_some() && matches!(rt.state.update_download, Download::Ready(_)));
            crate::tests::snap_window(&mut rt, &format!("update-window-confirm-{theme}"));
            click(&mut rt, "update-wait");
            assert_eq!(rt.state.overlay, None, "Wait leaves everything as it was");
            assert!(matches!(rt.state.update_download, Download::Ready(_)) && !rt.state.update_relaunch);
            // A ready update says so on the sidebar's key.
            let label = rt
                .elements()
                .into_iter()
                .find(|e| e.key.as_deref() == Some("sidebar-update"))
                .and_then(|e| e.label.clone());
            assert_eq!(label.as_deref(), Some("Molly 0.3.0 is ready to install"));
            crate::tests::snap_window(&mut rt, &format!("update-sidebar-ready-{theme}"));
        }
        let _ = std::fs::remove_file(image);
    }

    #[test]
    fn installing_asks_before_it_quits_with_unsaved_chats() {
        let root = std::env::temp_dir().join(format!("molly-update-unsaved-{}", uuid::Uuid::now_v7()));
        std::fs::create_dir_all(root.join("workspace.json.tmp")).unwrap();
        let mut s = crate::tests::hermetic();
        // As with a full disk: what's new can't be written.
        s.store = Some(crate::store::Store::open_at(root.clone()).0);
        let image = root.join("Molly-0.3.0.dmg");
        std::fs::write(&image, b"dmg").unwrap();
        s.update_download = Download::Ready(image);
        s.install_update(false);
        let (asked, waits) = (s.overlay.take(), matches!(s.update_download, Download::Ready(_)));
        drop(s);
        std::fs::remove_dir_all(root).unwrap();
        assert_eq!(asked, Some(Overlay::ConfirmQuit), "as Quit asks, before the latest words are lost");
        assert!(waits, "and nothing is installed until they're saved or given up");
    }

    #[test]
    fn a_chat_sent_while_an_update_unpacks_isnt_cut_off() {
        let mut s = crate::tests::hermetic();
        let image = PathBuf::from("Molly-0.3.0.dmg");
        // Nothing worked when Install and restart was pressed. The person closed the window and went on.
        s.update_download = Download::Installing;
        let mut busy = crate::thread::Thread::new(1, "Port the settings page".into(), None);
        busy.status = crate::thread::ThreadStatus::Working;
        s.threads.push(busy);
        s.finish_update(Box::new(|| panic!("nothing may be replaced")), image.clone(), false);
        assert!(!s.update_relaunch, "Molly doesn't quit on a chat it never named");
        assert!(matches!(&s.update_download, Download::Ready(path) if *path == image), "the update stays ready");
        assert!(s.update_confirm && s.overlay == Some(Overlay::Update), "and the chat is named now");
        // Restart anyway, pressed before the unpacking, still means it.
        s.finish_update(Box::new(|| Ok(())), image, true);
        assert!(s.update_relaunch);
    }

    #[test]
    fn a_failed_install_can_be_tried_again() {
        use crate::updates::Update;
        use rune::{Env, Runtime};
        // Both leave the download in place: a damaged one, and a folder or disk that's since been put right.
        for why in [
            "The download was damaged, so nothing was installed. Download the update again.",
            "Molly can’t replace itself in this folder. Check its permissions.",
        ] {
            let mut s = crate::tests::hermetic();
            s.update = Some(Update {
                version: "0.3.0".into(),
                url: format!("{RELEASES}/tag/v0.3.0"),
                installer: Some(fixture(3)),
            });
            s.update_download = Download::Failed { why, image: Some("Molly-0.3.0.dmg".into()), again: true };
            s.overlay = Some(Overlay::Update);
            let mut rt = Runtime::new(s, crate::shell::view, (1240.0, 780.0), Env::new(false, 1.0));
            rt.set_system_reduced_motion(true);
            rt.frame(0.0);
            assert!(rt.find("update-failed").is_some());
            let (x, y) = rt.find("update-retry").unwrap_or_else(|| panic!("only restarting Molly gets past: {why}"));
            assert!(rt.find("update-reveal").is_some());
            rt.pointer_down(x, y);
            rt.pointer_up(x, y);
            rt.frame(0.0);
            assert!(matches!(rt.state.update_download, Download::Idle), "tests never reach the network");
        }
    }

    #[test]
    fn a_full_disk_is_named_when_a_download_fails() {
        assert!(why_no_download(Some(99), 100).contains("room"));
        for enough in [Some(100), None] {
            assert!(why_no_download(enough, 100).contains("connection"));
        }
        #[cfg(unix)]
        assert!(room(&std::env::temp_dir()).is_some_and(|room| room > 0));
    }

    /// macOS runs a quarantined app from a read-only copy at a made-up path unless it is marked as
    /// moved, which Finder does when someone drags it into Applications. From there Molly could
    /// never replace itself again.
    #[cfg(target_os = "macos")]
    #[test]
    fn an_installed_update_runs_from_where_it_was_installed() {
        const TRANSLOCATE: u32 = 0x0080;
        const DO_NOT_TRANSLOCATE: u32 = 0x0100;
        let run = |program: &str, args: &[&std::ffi::OsStr]| {
            let out = crate::desktop::command(program).args(args).output().unwrap();
            assert!(out.status.success(), "{program}: {}", String::from_utf8_lossy(&out.stderr));
            String::from_utf8_lossy(&out.stdout).trim().to_owned()
        };
        let root = std::env::temp_dir().join(format!("molly-installed-{}", uuid::Uuid::now_v7()));
        let bundle = |at: PathBuf, version: &str| {
            fs::create_dir_all(at.join("Contents/MacOS")).unwrap();
            let plist = format!(
                "<?xml version=\"1.0\"?><plist version=\"1.0\"><dict><key>CFBundleIdentifier</key><string>{}</string>\
                 <key>CFBundleShortVersionString</key><string>{version}</string></dict></plist>",
                crate::store::APP_ID
            );
            fs::write(at.join("Contents/Info.plist"), plist).unwrap();
            fs::write(at.join("Contents/MacOS/molly"), "").unwrap();
            at
        };
        let current = bundle(root.join("Applications/Molly.app"), "1.0.0");
        bundle(root.join("image/Molly.app"), "1.1.0");
        let (from, image) = (root.join("image"), root.join("Molly.dmg"));
        let args = ["create", "-quiet", "-fs", "HFS+", "-srcfolder"].map(std::ffi::OsStr::new);
        run("hdiutil", &[&args[..], &[from.as_os_str(), image.as_os_str()]].concat());
        quarantine(&image).unwrap();
        swap(&prepare(&image, &current, "1.1.0").unwrap(), &current).unwrap();
        assert_eq!(bundle_value(&current, "CFBundleShortVersionString").as_deref(), Some("1.1.0"));
        let mark = crate::desktop::command("/usr/bin/xattr")
            .args(["-p", "com.apple.quarantine"])
            .arg(&current)
            .output()
            .unwrap();
        let mark = String::from_utf8_lossy(&mark.stdout).trim().to_owned();
        let flags = u32::from_str_radix(mark.split(';').next().unwrap(), 16).unwrap_or(0);
        assert_ne!(flags & (TRANSLOCATE | DO_NOT_TRANSLOCATE), TRANSLOCATE, "macOS would move it: {mark}");
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn an_installed_copy_is_marked_as_moved_and_keeps_the_rest_of_its_mark() {
        assert_eq!(moved_by_hand("0083;65f0;Molly;AB-1\n").as_deref(), Some("0183;65f0;Molly;AB-1"));
        assert_eq!(moved_by_hand("0183;65f0;Molly;AB-1").as_deref(), Some("0183;65f0;Molly;AB-1"));
        assert_eq!(moved_by_hand("no mark"), None);
    }
}
