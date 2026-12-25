//! The login shell's `PATH`. An app opened from Finder gets a minimal one, and agents installed
//! with npm or bun need the person's own to be found and to find `node`. An installer adds its
//! folder to a shell profile, so this is read again once one of those changes. Windows keeps the
//! same list in the registry, where a new entry never reaches a program that is already running.

#[cfg(not(windows))]
use std::path::{Path, PathBuf};
use std::sync::{RwLock, RwLockReadGuard};

struct Login {
    path: Option<String>,
    /// What the profiles looked like when it was read. `None`: not read yet.
    profiles: Option<u64>,
    /// They changed while the shell was read, too.
    restless: bool,
}

static LOGIN: RwLock<Login> = RwLock::new(Login { path: None, profiles: None, restless: false });

fn login() -> RwLockReadGuard<'static, Login> {
    LOGIN.read().unwrap_or_else(|e| e.into_inner())
}

/// Reads it in the background as Molly opens. `done` runs on that thread once it's known, so
/// agents installed only there (npm under nvm, say) can be looked for again.
pub fn warm_login_path(done: impl FnOnce() + Send + 'static) {
    std::thread::spawn(|| {
        reread_login_path();
        done();
    });
}

pub(super) fn login_path() -> Option<String> {
    login().path.clone()
}

/// Reads it now, which starts the person's shell. Says whether it is a different list. A shell
/// that gives no answer leaves the last one standing.
pub(crate) fn reread_login_path() -> bool {
    let before = profiles_stamp();
    let read = read_login_path();
    let after = profiles_stamp();
    let mut login = LOGIN.write().unwrap_or_else(|e| e.into_inner());
    let (profiles, restless) = as_read(before, after, login.restless);
    (login.profiles, login.restless) = (Some(profiles), restless);
    let changed = read.is_some() && read != login.path;
    if changed {
        login.path = read;
    }
    changed
}

/// What the profiles count as having been like when they were read. An edit made while the shell
/// ran is for the next look to see. Two reads in a row like that is a profile that writes to
/// itself each time a shell starts, and reading it again for that would never end.
fn as_read(before: u64, after: u64, restless: bool) -> (u64, bool) {
    let moved = before != after;
    (if moved && restless { after } else { before }, moved)
}

/// Whether a profile changed since it was read. Only looks at files.
pub(crate) fn login_path_stale() -> bool {
    let read = login().profiles;
    read.is_some_and(|read| read != profiles_stamp())
}

/// The shell has been asked and gave no answer.
pub(crate) fn login_path_unknown() -> bool {
    let login = login();
    login.path.is_none() && login.profiles.is_some()
}

/// Every file a login shell takes its `PATH` from, and the folders some of them are in.
#[cfg(not(windows))]
fn profiles(home: &Path, config: &Path, zdotdir: Option<&Path>) -> Vec<PathBuf> {
    const ZSH: [&str; 4] = [".zshenv", ".zprofile", ".zshrc", ".zlogin"];
    let own = [".bash_profile", ".bash_login", ".bashrc", ".profile"].map(|name| home.join(name));
    let fish = ["config.fish", "conf.d", "fish_variables"].map(|name| config.join("fish").join(name));
    let shared = ["/etc/paths", "/etc/paths.d", "/etc/zshenv", "/etc/zprofile", "/etc/profile", "/etc/profile.d"]
        .map(PathBuf::from);
    // `~/.zshenv` can move the rest of zsh's, most often to here.
    let zsh = [Some(home), Some(&config.join("zsh")), zdotdir]
        .into_iter()
        .flatten()
        .flat_map(|dir| ZSH.map(|name| dir.join(name)))
        .collect::<Vec<_>>();
    zsh.into_iter().chain(own).chain(fish).chain(shared).collect()
}

/// Stands for what is in these files, from when each last changed and how long it is.
#[cfg(not(windows))]
fn stamp(files: &[PathBuf]) -> u64 {
    use std::hash::{Hash, Hasher};
    let mut h = std::collections::hash_map::DefaultHasher::new();
    for file in files {
        std::fs::metadata(file).ok().map(|m| (m.len(), m.modified().ok())).hash(&mut h);
    }
    h.finish()
}

#[cfg(not(windows))]
fn profiles_stamp() -> u64 {
    let var = |name: &str| std::env::var_os(name).filter(|v| !v.is_empty()).map(PathBuf::from);
    let Some(home) = rune::dirs::home() else { return 0 };
    let config = var("XDG_CONFIG_HOME").unwrap_or_else(|| home.join(".config"));
    stamp(&profiles(&home, &config, var("ZDOTDIR").as_deref()))
}

#[cfg(windows)]
fn profiles_stamp() -> u64 {
    use std::hash::{Hash, Hasher};
    let mut h = std::collections::hash_map::DefaultHasher::new();
    read_login_path().hash(&mut h);
    h.finish()
}

#[cfg(not(windows))]
fn read_login_path() -> Option<String> {
    let shell = std::env::var("SHELL").ok().filter(|shell| Path::new(shell).is_file()).or_else(|| {
        ["/bin/zsh", "/bin/bash", "/bin/sh"].into_iter().find(|shell| Path::new(shell).is_file()).map(str::to_owned)
    })?;
    let mut cmd = crate::desktop::command(shell);
    cmd.args(["-ilc", "printf '__MOLLY_PATH__%s__MOLLY_PATH__' \"$PATH\""]);
    read_login_path_from(cmd, std::time::Duration::from_secs(5))
}

#[cfg(not(windows))]
pub(super) fn read_login_path_from(mut cmd: std::process::Command, timeout: std::time::Duration) -> Option<String> {
    use std::process::Stdio;
    use std::time::{Duration, Instant};
    let deadline = Instant::now() + timeout;
    let mut child =
        super::conn::ProbeChild::spawn(cmd.stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::null())).ok()?;
    let mut stdout = std::io::BufReader::new(child.0.stdout.take()?);
    let (send, recv) = std::sync::mpsc::channel();
    std::thread::Builder::new()
        .spawn(move || {
            // Up to the second mark and no further: what a profile leaves running keeps the output open.
            let (mut out, mut marks) = (Vec::new(), 0);
            while marks < 2 && std::io::BufRead::read_until(&mut stdout, b'_', &mut out).is_ok_and(|read| read > 0) {
                marks += usize::from(out.ends_with(b"__MOLLY_PATH__"));
            }
            let _ = send.send(String::from_utf8(out));
        })
        .ok()?;
    let out = recv.recv_timeout(deadline.saturating_duration_since(Instant::now())).ok()?.ok()?;
    while child.0.try_wait().ok()?.is_none() {
        let left = deadline.saturating_duration_since(Instant::now());
        if left.is_zero() {
            return None;
        }
        std::thread::sleep(left.min(Duration::from_millis(20)));
    }
    let path = out.split("__MOLLY_PATH__").nth(1)?.trim().to_owned();
    (!path.is_empty()).then_some(path)
}

/// The computer's list, then the person's own, as a new terminal would get them.
#[cfg(windows)]
fn read_login_path() -> Option<String> {
    use windows_sys::Win32::System::Registry::{HKEY_CURRENT_USER, HKEY_LOCAL_MACHINE};
    let lists = [
        registry_path(HKEY_LOCAL_MACHINE, r"SYSTEM\CurrentControlSet\Control\Session Manager\Environment"),
        registry_path(HKEY_CURRENT_USER, "Environment"),
    ];
    let all = lists.into_iter().flatten().filter(|list| !list.is_empty()).collect::<Vec<_>>().join(";");
    (!all.is_empty()).then_some(all)
}

/// A key's `Path`, with `%NAME%` in it filled in.
#[cfg(windows)]
fn registry_path(root: windows_sys::Win32::System::Registry::HKEY, key: &str) -> Option<String> {
    use windows_sys::Win32::System::Registry::{RRF_RT_REG_SZ, RegGetValueW};
    let wide = |s: &str| s.encode_utf16().chain(std::iter::once(0)).collect::<Vec<u16>>();
    let (key, name) = (wide(key), wide("Path"));
    // Longer than the system lets one be.
    let mut value = vec![0u16; 32 * 1024];
    let mut bytes = (value.len() * 2) as u32;
    // SAFETY: both names end in NUL, and `bytes` is the size of `value`, which outlives the call.
    let status = unsafe {
        RegGetValueW(
            root,
            key.as_ptr(),
            name.as_ptr(),
            RRF_RT_REG_SZ,
            std::ptr::null_mut(),
            value.as_mut_ptr().cast(),
            &mut bytes,
        )
    };
    if status != 0 {
        return None;
    }
    let len = value.iter().position(|&c| c == 0).unwrap_or(value.len());
    String::from_utf16(&value[..len]).ok()
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;

    #[test]
    fn a_profile_that_leaves_something_running_still_gives_its_path() {
        // As `some-helper &` in ~/.zshrc does: it holds on to the shell's output after the shell ends.
        let mut cmd = crate::desktop::command("/bin/sh");
        cmd.args(["-c", "sleep 3 & printf '__MOLLY_PATH__/login/bin__MOLLY_PATH__'"]);
        let path = read_login_path_from(cmd, std::time::Duration::from_secs(1));
        assert_eq!(path.as_deref(), Some("/login/bin"));
    }

    #[test]
    fn a_profile_that_rewrites_itself_is_read_once_for_each_change() {
        // Each start of the shell leaves the file different from how it found it.
        let mut file = 0;
        let mut restless = false;
        let mut read = |file: &mut u64| {
            let before = *file;
            *file += 1;
            let (profiles, again) = as_read(before, *file, restless);
            restless = again;
            profiles
        };
        assert_ne!(read(&mut file), file, "it could have been an installer: look again");
        assert_eq!(read(&mut file), file, "it does this every time: that was the last of it");
        file += 1;
        assert_eq!(read(&mut file), file, "a real edit is one more read");
        assert_eq!(as_read(7, 7, true), (7, false), "and once it holds still, it's an ordinary file again");
    }

    #[test]
    fn a_profile_an_installer_wrote_to_is_noticed() {
        let home = std::env::temp_dir().join(format!("molly-profiles-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&home);
        let config = home.join(".config");
        std::fs::create_dir_all(config.join("fish/conf.d")).unwrap();
        std::fs::write(home.join(".zshrc"), "autoload -U compinit\n").unwrap();
        let read = || stamp(&profiles(&home, &config, None));
        let before = read();
        assert_eq!(read(), before, "nothing changed");
        std::fs::write(home.join("notes.txt"), "not a profile").unwrap();
        assert_eq!(read(), before);
        std::fs::write(home.join(".zshrc"), "autoload -U compinit\nexport PATH=\"$HOME/.new/bin:$PATH\"\n").unwrap();
        let edited = read();
        assert_ne!(edited, before);
        std::fs::write(home.join(".zprofile"), "").unwrap();
        assert_ne!(read(), edited, "a profile that wasn't there before");
        let _ = std::fs::remove_dir_all(&home);
    }
}
