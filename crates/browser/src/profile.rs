//! The folder the engine keeps cookies, sign-ins and everything else about the web in.

use std::ffi::OsString;
use std::fs::{self, File, TryLockError};
use std::io;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use sha2::{Digest, Sha256};

/// Which folder that is. Each copy of Molly has its own, named after where its program is, so two
/// of them never share one. The name can't change: people would lose their sign-ins.
pub(crate) fn folder(state: &Path, molly: &Path, chosen: Option<OsString>) -> PathBuf {
    if let Some(chosen) = chosen.filter(|folder| !folder.is_empty()) {
        return chosen.into();
    }
    state.join(format!("browser-profile-{}", tag(molly)))
}

fn tag(molly: &Path) -> String {
    Sha256::digest(molly.as_os_str().as_encoded_bytes())[..4].iter().map(|byte| format!("{byte:02x}")).collect()
}

/// Makes the folder, for this person's eyes only.
pub(crate) fn make(profile: &Path) -> io::Result<()> {
    fs::create_dir_all(profile)?;
    #[cfg(unix)]
    fs::set_permissions(profile, std::os::unix::fs::PermissionsExt::from_mode(0o700))?;
    Ok(())
}

/// Gives the engine before time to let go of the folder: two of them would damage it. The new engine
/// takes the lock itself, so it's only looked at here.
pub(crate) fn let_the_last_one_leave(profile: &Path, longest: Duration, stop: impl Fn() -> bool) {
    let until = Instant::now() + longest;
    while !stop() && Instant::now() < until {
        let Ok(lock) =
            File::options().read(true).write(true).create(true).truncate(false).open(profile.join("engine.lock"))
        else {
            return;
        };
        match lock.try_lock() {
            Err(TryLockError::WouldBlock) => std::thread::sleep(Duration::from_millis(20)),
            Ok(()) | Err(TryLockError::Error(_)) => return,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_profile_keeps_the_name_it_always_had() {
        // The start of what `sha256sum` says about each path.
        let named = |molly: &str| folder(Path::new("/state"), Path::new(molly), None);
        assert_eq!(named("/Applications/Molly.app/Contents/MacOS/molly"), Path::new("/state/browser-profile-d5d39806"));
        assert_eq!(named("/home/ada/molly/molly"), Path::new("/state/browser-profile-6cc278bf"));
        assert_eq!(
            named("/Users/zoë/Apps/Mölly.app/Contents/MacOS/molly"),
            Path::new("/state/browser-profile-a451eff9")
        );
        assert_eq!(
            folder(Path::new("/state"), Path::new("/molly"), Some("/elsewhere".into())),
            Path::new("/elsewhere")
        );
        assert_eq!(
            folder(Path::new("/state"), Path::new("/home/ada/molly/molly"), Some("".into())),
            named("/home/ada/molly/molly")
        );
    }

    #[test]
    fn a_start_waits_for_the_engine_before_it_to_let_go() {
        let profile = std::env::temp_dir().join(format!("molly-profile-lock-{}", std::process::id()));
        make(&profile).unwrap();
        let held = File::create(profile.join("engine.lock")).unwrap();
        held.lock().unwrap();
        let began = Instant::now();
        let_the_last_one_leave(&profile, Duration::from_millis(60), || false);
        assert!(began.elapsed() >= Duration::from_millis(60), "it was held all along");
        let_the_last_one_leave(&profile, Duration::from_secs(20), || true);
        std::thread::spawn(move || {
            std::thread::sleep(Duration::from_millis(50));
            drop(held);
        });
        let_the_last_one_leave(&profile, Duration::from_secs(20), || false);
        assert!(began.elapsed() < Duration::from_secs(10));
        fs::remove_dir_all(profile).unwrap();
    }
}
