//! The folder that holds the person's cookies and sign-ins, and who may use it: one engine at a
//! time, since two Chromiums in one profile destroy it.

use std::fs::{self, File, OpenOptions, TryLockError};
use std::io;
use std::path::{Path, PathBuf};
use std::sync::OnceLock;

/// What came of the folder that Molly named.
pub struct Profile {
    pub folder: PathBuf,
    /// Held for the engine's whole life.
    _lock: File,
    /// It's emptied and gone after this run.
    passing: bool,
}

static FOLDER: OnceLock<PathBuf> = OnceLock::new();

/// The folder in use.
pub fn folder() -> &'static Path {
    FOLDER.get().map_or(Path::new(""), PathBuf::as_path)
}

impl Profile {
    /// The lasting folder, or one for this run alone when another engine has it, or when `lasting` says
    /// its cookies can't be read by this engine, which would make Chromium delete them.
    pub fn open(named: PathBuf, lasting: impl FnOnce(&Path) -> bool) -> io::Result<Self> {
        if !named.is_absolute() {
            return Err(io::Error::other("MOLLY_BROWSER_PROFILE names no whole path"));
        }
        private_folder(&named)?;
        let beside = with_ending(&named, "-throwaway");
        sweep(&beside);
        let profile = match lock(&named)? {
            Some(lock) if lasting(&named) => Self { folder: named, _lock: lock, passing: false },
            taken => {
                eprintln!(
                    "the profile {}, so this run uses an empty one",
                    if taken.is_some() { "can't be read safely" } else { "is in use" }
                );
                let folder = beside.join(format!("pid-{}", std::process::id()));
                private_folder(&beside)?;
                private_folder(&folder)?;
                let lock = lock(&folder)?.ok_or(io::ErrorKind::ResourceBusy)?;
                Self { folder, _lock: lock, passing: true }
            }
        };
        let _ = FOLDER.set(profile.folder.clone());
        Ok(profile)
    }

    /// An empty folder for what Chromium writes for a moment, which goes with this run. When the run is
    /// killed the next one removes it.
    pub fn temporary(&self) -> io::Result<PathBuf> {
        remove_temporary(&self.folder);
        let folder = temporary_folder(&self.folder)?;
        #[cfg(unix)]
        if let Err(e) = fs::write(self.folder.join(TEMPORARY), folder.as_os_str().as_encoded_bytes()) {
            remove(&folder);
            return Err(e);
        }
        Ok(folder)
    }

    /// After Chromium ended.
    pub fn close(self) {
        let Self { folder, _lock: lock, passing } = self;
        remove_temporary(&folder);
        // Windows removes no file that's open.
        drop(lock);
        if passing {
            remove(&folder);
            // Another run may still have its folder there.
            if let Some(all) = folder.parent() {
                let _ = fs::remove_dir(all);
            }
        }
    }
}

/// The file in a profile that names its folder for a moment's files.
#[cfg(unix)]
const TEMPORARY: &str = "temporary-folder";

#[cfg(windows)]
fn temporary_folder(profile: &Path) -> io::Result<PathBuf> {
    let folder = profile.join("Temp");
    private_folder(&folder)?;
    Ok(folder)
}

/// Chromium has a socket in it, whose whole path may have about a hundred letters. Most profiles are
/// too deep for that, and so is a Mac's own folder for such files.
#[cfg(unix)]
fn temporary_folder(_: &Path) -> io::Result<PathBuf> {
    use std::os::unix::ffi::{OsStrExt, OsStringExt};
    const NAME: &str = "molly-XXXXXX";
    const SOCKET: &str = "org.chromium.Chromium.XXXXXX/SingletonSocket";
    // SAFETY: an address of zeros is one.
    let room = unsafe { std::mem::zeroed::<libc::sockaddr_un>() }.sun_path.len();
    let usual = std::env::temp_dir();
    let base = if usual.join(NAME).join(SOCKET).as_os_str().len() < room { usual } else { "/tmp".into() };
    let mut path = base.join(NAME).as_os_str().as_bytes().to_vec();
    path.push(0);
    // SAFETY: the name ends with a zero, and the function writes over the six letters before it. The
    // folder is new and nobody else's.
    if unsafe { libc::mkdtemp(path.as_mut_ptr().cast()) }.is_null() {
        return Err(io::Error::last_os_error());
    }
    path.pop();
    Ok(std::ffi::OsString::from_vec(path).into())
}

#[cfg(windows)]
fn remove_temporary(profile: &Path) {
    remove(&profile.join("Temp"));
}

/// Removes the folder that a run had, which the profile names. Nothing but such a folder ever goes:
/// the name has to be one that `mkdtemp` made for Molly.
#[cfg(unix)]
fn remove_temporary(profile: &Path) {
    let file = profile.join(TEMPORARY);
    let Ok(folder) = fs::read_to_string(&file).map(PathBuf::from) else { return };
    let made = |name: &std::ffi::OsStr| {
        let letters = name.as_encoded_bytes().strip_prefix(b"molly-");
        letters.is_some_and(|letters| letters.len() == 6 && letters.iter().all(u8::is_ascii_alphanumeric))
    };
    if folder.is_absolute() && folder.file_name().is_some_and(made) {
        remove(&folder);
    }
    let _ = fs::remove_file(file);
}

fn with_ending(path: &Path, ending: &str) -> PathBuf {
    let mut name = path.as_os_str().to_owned();
    name.push(ending);
    name.into()
}

fn private_folder(folder: &Path) -> io::Result<()> {
    fs::create_dir_all(folder)?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(folder, fs::Permissions::from_mode(0o700))?;
    }
    Ok(())
}

/// The lock of a profile, or `None` when another engine has it. The file is never emptied: an older
/// engine may hold it during an update.
fn lock(folder: &Path) -> io::Result<Option<File>> {
    let file = OpenOptions::new().create(true).truncate(false).write(true).open(folder.join("engine.lock"))?;
    match file.try_lock() {
        Ok(()) => Ok(Some(file)),
        Err(TryLockError::WouldBlock) => Ok(None),
        Err(TryLockError::Error(e)) => Err(e),
    }
}

/// Removes the folders of runs that ended without doing so.
fn sweep(folder: &Path) {
    for one in fs::read_dir(folder).into_iter().flatten().flatten() {
        if let Ok(Some(lock)) = lock(&one.path()) {
            drop(lock);
            remove_temporary(&one.path());
            remove(&one.path());
        }
    }
}

/// Rust removes links in it, not what they lead to.
fn remove(folder: &Path) {
    if let Err(e) = fs::remove_dir_all(folder)
        && e.kind() != io::ErrorKind::NotFound
    {
        eprintln!("an old folder stays: {e}");
    }
}

/// Marks a file as from the web, if Chromium didn't, so the system warns before it's opened.
#[cfg(target_os = "linux")]
pub fn mark_from_web(_: &Path, _: &str) {}

#[cfg(target_os = "macos")]
pub fn mark_from_web(file: &Path, _: &str) {
    use std::os::unix::ffi::OsStrExt;
    let Ok(path) = std::ffi::CString::new(file.as_os_str().as_bytes()) else { return };
    let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap_or_default().as_secs();
    let mark = format!("0083;{now:08x};Molly;");
    // SAFETY: the names end with a zero and the length is the mark's own. XATTR_CREATE keeps a mark
    // that's there already.
    unsafe {
        libc::setxattr(
            path.as_ptr(),
            c"com.apple.quarantine".as_ptr(),
            mark.as_ptr().cast(),
            mark.len(),
            0,
            libc::XATTR_NOFOLLOW | libc::XATTR_CREATE,
        );
    }
}

#[cfg(windows)]
pub fn mark_from_web(file: &Path, url: &str) {
    let mark = with_ending(file, ":Zone.Identifier");
    if mark.exists() {
        return;
    }
    // Only the site: the rest of an address can hold what gives access.
    let site = browser_shared::address::origin(url).unwrap_or_default();
    let from = if site.is_empty() { String::new() } else { format!("HostUrl={site}/\r\n") };
    // A disk without room for marks has none to give.
    let _ = fs::write(mark, format!("[ZoneTransfer]\r\nZoneId=3\r\n{from}"));
}

#[cfg(test)]
mod tests {
    use super::*;

    fn folder(name: &str) -> PathBuf {
        let folder = std::env::temp_dir().join(format!("molly-profile-{name}-{}", std::process::id()));
        remove(&folder);
        folder
    }

    #[test]
    fn a_second_engine_gets_a_folder_that_goes_with_it() {
        let named = folder("two");
        let first = Profile::open(named.clone(), |_| true).unwrap();
        fs::write(named.join("cookies"), "kept").unwrap();
        assert_eq!(first.folder, named);
        let second = Profile::open(named.clone(), |_| true).unwrap();
        assert!(second.passing && second.folder != named);
        let passing = second.folder.clone();
        second.close();
        assert!(!passing.exists());
        first.close();
        // Free again, and what's in it stayed.
        let third = Profile::open(named.clone(), |_| true).unwrap();
        assert_eq!(fs::read_to_string(third.folder.join("cookies")).unwrap(), "kept");
        third.close();
        remove(&named);
        remove(&with_ending(&named, "-throwaway"));
    }

    #[test]
    fn a_profile_that_cant_be_read_isnt_touched_and_dead_runs_are_swept() {
        let named = folder("key");
        let dead = with_ending(&named, "-throwaway").join("pid-1");
        fs::create_dir_all(&dead).unwrap();
        let profile = Profile::open(named.clone(), |_| false).unwrap();
        assert!(profile.passing && !dead.exists());
        profile.close();
        remove(&named);
        remove(&with_ending(&named, "-throwaway"));
    }

    #[test]
    fn a_moments_files_go_with_their_run_or_with_the_next_one() {
        // As deep as a profile gets, and further than a socket's path can.
        let named = folder("temporary").join("a name of the usual length for a person/and for a folder".repeat(2));
        let killed = Profile::open(named.clone(), |_| true).unwrap();
        let left = killed.temporary().unwrap();
        fs::write(left.join("x"), "").unwrap();
        drop(killed);
        let next = Profile::open(named.clone(), |_| true).unwrap();
        let its = next.temporary().unwrap();
        assert!(!left.join("x").exists());
        assert_eq!(fs::read_dir(&its).unwrap().count(), 0);
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            assert_eq!(fs::metadata(&its).unwrap().permissions().mode() & 0o777, 0o700);
            std::os::unix::net::UnixListener::bind(its.join("org.chromium.Chromium.abcdef-SingletonSocket")).unwrap();
        }
        next.close();
        assert!(!its.exists());
        // A folder that no engine made is left alone, whatever the profile says.
        #[cfg(unix)]
        for name in ["kept", "Temp", "molly-kept", "molly-kept-for-good"] {
            let kept = folder("others").join(name);
            fs::create_dir_all(&kept).unwrap();
            fs::write(named.join(TEMPORARY), kept.to_str().unwrap()).unwrap();
            remove_temporary(&named);
            assert!(kept.exists(), "{name}");
        }
        remove(&folder("others"));
        remove(&folder("temporary"));
    }

    #[test]
    fn a_profile_without_a_whole_path_is_refused() {
        assert!(Profile::open("profile".into(), |_| true).is_err());
    }
}
