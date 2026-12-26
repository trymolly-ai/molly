//! Linux: which display and graphics Chromium uses, and whether its sandbox can hold.

use std::ffi::{CStr, CString, c_char, c_int, c_void};
use std::path::Path;
use std::ptr::{null, null_mut};

use cef::*;

use crate::{app, text};

/// A process that Chromium started.
pub fn child() -> i32 {
    api_hash(cef_dll_sys::CEF_API_VERSION_LAST, 0);
    execute_process(Some(args::Args::new().as_main_args()), Some(&mut app::Child::new()), null_mut())
}

/// The program's name without anything that was given to it, for as long as it runs.
pub struct Program {
    _name: Box<CString>,
    _all: Box<[*mut c_char; 2]>,
    main: MainArgs,
}

impl Program {
    pub fn as_main_args(&self) -> &MainArgs {
        &self.main
    }
}

pub fn program_only() -> Program {
    let name = Box::new(CString::from(c"molly-browser-engine"));
    let mut all = Box::new([name.as_ptr().cast_mut(), null_mut()]);
    let main = MainArgs { argc: 1, argv: all.as_mut_ptr() };
    Program { _name: name, _all: all, main }
}

pub fn before_chromium() -> std::io::Result<()> {
    Ok(())
}

/// The helper beside the engine is every other process.
pub fn add_paths(settings: &mut Settings) {
    if let Ok(here) = std::env::current_exe() {
        settings.browser_subprocess_path =
            text::cef(&here.with_file_name("molly-browser-engine-helper").to_string_lossy());
    }
}

/// A keyring can ask for a password, or never answer, so cookies are kept as they always were.
pub struct CookieKey;

impl CookieKey {
    pub fn choose() -> Self {
        Self
    }
    pub fn reads(&self, _: &Path) -> bool {
        true
    }
    pub fn switch(&self) -> Option<&'static str> {
        None
    }
    pub fn names(&self) -> (&'static str, &'static str) {
        ("", "")
    }
}

pub fn switches() -> Vec<(&'static str, String)> {
    let display = display(x_lets_us_in, wayland_answers);
    let mut switches = vec![("ozone-platform", display.into()), ("password-store", "basic".into())];
    // Chromium would do without a card by itself. But first it tries Mesa's drawing on the processor, whose
    // threads are there before the sandbox is. Then it leaves the sandbox out for the process that draws,
    // which reads what pages send it. Where there is a card, the rest is Chromium's choice.
    let off = std::env::var("MOLLY_BROWSER_GPU").as_deref() == Ok("off");
    if off || display == "headless" || !card_opens(Path::new("/dev/dri")) {
        switches.push(("disable-gpu", String::new()));
        // On a busy computer a thread can still be ending when the sandbox should begin, and by default
        // Chromium then goes on without. This has it wait for the thread, and start anew if that's no use.
        // A card's driver may have threads that stay, so with one it's left as it is.
        switches.push(("gpu-sandbox-failures-fatal", "yes".into()));
    }
    switches
}

/// Whether this person may use a graphics card. The kernel has a file for each that can draw without a
/// screen, `renderD` and a number.
fn card_opens(folder: &Path) -> bool {
    let opens = |file: &Path| std::fs::File::options().read(true).write(true).open(file).is_ok();
    std::fs::read_dir(folder)
        .into_iter()
        .flatten()
        .flatten()
        .any(|file| file.file_name().as_encoded_bytes().starts_with(b"renderD") && opens(&file.path()))
}

/// Where Chromium keeps its clipboard, and what tells it that there's a person to ask. It shows nothing
/// there. Alone it would take Wayland in a Wayland session. But that shares the clipboard only with the
/// window that has the keyboard, and the engine has none: other programs wouldn't get what a page
/// copies, nor pages what the person copied. X11 shares it with every program.
fn display(x: impl Fn() -> bool, wayland: impl Fn() -> bool) -> &'static str {
    if x() {
        "x11"
    } else if wayland() {
        "wayland"
    } else {
        "headless"
    }
}

/// Chromium ends at its start when the X server that `DISPLAY` names is gone or refuses it, so this asks
/// first, as xcb's manual says: a connection is always given, also a failed one, and is always let go.
fn x_lets_us_in() -> bool {
    /// One of xcb's functions. It's there already, since libcef needs it.
    fn xcb<F: Copy>(name: &CStr) -> Option<F> {
        const { assert!(size_of::<F>() == size_of::<*mut c_void>()) };
        // SAFETY: the name ends with a zero.
        let found = unsafe { libc::dlsym(libc::RTLD_DEFAULT, name.as_ptr()) };
        // SAFETY: `F` is as large, and each caller names the type that xcb.h gives the function.
        (!found.is_null()).then(|| unsafe { std::mem::transmute_copy(&found) })
    }
    type Connection = *mut c_void;
    let connect = xcb::<unsafe extern "C" fn(*const c_char, *mut c_int) -> Connection>(c"xcb_connect");
    let has_error = xcb::<unsafe extern "C" fn(Connection) -> c_int>(c"xcb_connection_has_error");
    let disconnect = xcb::<unsafe extern "C" fn(Connection)>(c"xcb_disconnect");
    let (Some(connect), Some(has_error), Some(disconnect)) = (connect, has_error, disconnect) else { return false };
    // SAFETY: no name means the one in `DISPLAY`, and nobody needs the screen's number. The connection
    // is used only until it's let go.
    unsafe {
        let connection = connect(null(), null_mut());
        let error = has_error(connection);
        disconnect(connection);
        error == 0
    }
}

/// The same for Wayland, whose socket is in the person's runtime folder unless its whole path is given.
fn wayland_answers() -> bool {
    let Some(name) = std::env::var_os("WAYLAND_DISPLAY").filter(|name| !name.is_empty()) else { return false };
    let socket = Path::new(&std::env::var_os("XDG_RUNTIME_DIR").unwrap_or_default()).join(name);
    socket.is_absolute() && std::os::unix::net::UnixStream::connect(socket).is_ok()
}

/// Whether Chromium's sandbox will work. It needs namespaces of the user's own, which some systems
/// forbid, and Chromium doesn't start at all when it's asked for one that it can't have.
pub fn sandboxed() -> bool {
    // SAFETY: it only reads who runs this.
    let why = if unsafe { libc::geteuid() } == 0 {
        "Chromium has none for root"
    } else if namespaces_work() {
        return true;
    } else {
        "the system forbids namespaces"
    };
    eprintln!("pages run without Chromium's sandbox: {why}");
    false
}

/// Tries in a child what the sandbox does. Making the first namespace isn't enough: Ubuntu lets
/// that pass, and then forbids everything in it.
fn namespaces_work() -> bool {
    // SAFETY: it only reads who runs this.
    let (user, group) = unsafe { (libc::geteuid(), libc::getegid()) };
    let maps = [
        (c"/proc/self/setgroups", CString::from(c"deny")),
        (c"/proc/self/uid_map", CString::new(format!("0 {user} 1")).unwrap_or_default()),
        (c"/proc/self/gid_map", CString::new(format!("0 {group} 1")).unwrap_or_default()),
    ];
    // SAFETY: there's one thread. The child calls only what's allowed after a fork and never
    // returns. All it uses was made before.
    unsafe {
        let child = libc::fork();
        if child == 0 {
            if libc::unshare(libc::CLONE_NEWUSER) != 0 {
                libc::_exit(1);
            }
            for (file, words) in &maps {
                let file = libc::open(file.as_ptr(), libc::O_WRONLY);
                if file < 0 || libc::write(file, words.as_ptr().cast(), words.as_bytes().len()) < 0 {
                    libc::_exit(1);
                }
                libc::close(file);
            }
            libc::_exit(if libc::unshare(libc::CLONE_NEWPID | libc::CLONE_NEWNET) == 0 { 0 } else { 1 });
        }
        let mut status = 0;
        child > 0
            && libc::waitpid(child, &mut status, 0) == child
            && libc::WIFEXITED(status)
            && libc::WEXITSTATUS(status) == 0
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn without_a_card_nothing_draws_unlocked() {
        let all = switches();
        let has = |name| all.iter().any(|(n, _)| *n == name);
        assert_eq!(has("disable-gpu"), has("gpu-sandbox-failures-fatal"));
        assert!(has("disable-gpu") || card_opens(Path::new("/dev/dri")));
    }

    #[test]
    fn only_a_card_that_opens_counts() {
        let folder = &std::env::temp_dir().join(format!("molly-cards-{}", std::process::id()));
        assert!(!card_opens(folder));
        std::fs::create_dir(folder).unwrap();
        assert!(!card_opens(folder));
        std::fs::write(folder.join("card0"), "").unwrap();
        std::fs::create_dir(folder.join("renderD129")).unwrap();
        assert!(!card_opens(folder));
        std::fs::write(folder.join("renderD128"), "").unwrap();
        assert!(card_opens(folder));
        std::fs::remove_dir_all(folder).unwrap();
    }

    #[test]
    fn x_is_taken_before_wayland_and_isnt_asked_twice() {
        let never = || unreachable!("X11 is there");
        assert_eq!(display(|| true, never), "x11");
        assert_eq!([display(|| false, || true), display(|| false, || false)], ["wayland", "headless"]);
    }
}
