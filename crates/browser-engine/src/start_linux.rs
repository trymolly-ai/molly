//! Linux: which display and graphics Chromium uses, and whether its sandbox can hold.

use std::ffi::{CStr, CString, c_char, c_int, c_void};
use std::path::Path;

use cef::*;

use crate::{app, text};

/// A process that Chromium started.
pub fn child() -> i32 {
    api_hash(cef_dll_sys::CEF_API_VERSION_LAST, 0);
    execute_process(Some(args::Args::new().as_main_args()), Some(&mut app::Child::new()), std::ptr::null_mut())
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
    let mut all = Box::new([name.as_ptr().cast_mut(), std::ptr::null_mut()]);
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
    let set = |name| std::env::var_os(name).is_some_and(|v| !v.is_empty());
    let gpu = std::env::var("MOLLY_BROWSER_GPU").as_deref() != Ok("off") && graphics_card();
    let chosen = drawing(x_answers(), set("WAYLAND_DISPLAY") || set("WAYLAND_SOCKET"), gpu);
    chosen.iter().map(|(name, value)| (*name, value.to_string())).chain([("password-store", "basic".into())]).collect()
}

/// X11 also in a Wayland session: there Chromium draws pages without a window at half their
/// sharpness on a fine screen. Nothing is ever shown on that display.
fn drawing(x: bool, wayland: bool, gpu: bool) -> &'static [(&'static str, &'static str)] {
    // Pages, WebGL and WebGPU must share one device, or canvases stay black.
    const X_GPU: &[(&str, &str)] = &[
        ("ozone-platform", "x11"),
        ("use-gl", "angle"),
        ("use-angle", "vulkan"),
        ("disable-software-rasterizer", ""),
        ("enable-features", "Vulkan,WebGPUService,VulkanFromANGLE,DefaultANGLEVulkan"),
    ];
    const WAYLAND_GPU: &[(&str, &str)] = &[("ozone-platform", "wayland"), X_GPU[1], X_GPU[2], X_GPU[3], X_GPU[4]];
    match (x, wayland, gpu) {
        (true, _, true) => X_GPU,
        (true, _, false) => &[("ozone-platform", "x11"), ("disable-gpu", "")],
        (_, true, true) => WAYLAND_GPU,
        (_, true, false) => &[("ozone-platform", "wayland"), ("disable-gpu", "")],
        _ => &[("ozone-platform", "headless"), ("disable-gpu", "")],
    }
}

fn graphics_card() -> bool {
    let nodes = std::fs::read_dir("/dev/dri").into_iter().flatten().flatten();
    nodes
        .filter(|n| n.file_name().to_string_lossy().starts_with("renderD"))
        .any(|n| std::fs::OpenOptions::new().read(true).write(true).open(n.path()).is_ok())
}

/// Whether there's an X server, also Wayland's own. The library is there already: libcef needs it.
fn x_answers() -> bool {
    type Connect = unsafe extern "C" fn(*const c_char, *mut c_int) -> *mut c_void;
    type Error = unsafe extern "C" fn(*mut c_void) -> c_int;
    type Disconnect = unsafe extern "C" fn(*mut c_void);
    // SAFETY: the names end with a zero.
    let find = |name: &CStr| unsafe { libc::dlsym(libc::RTLD_DEFAULT, name.as_ptr()) };
    let (connect, error, disconnect) =
        (find(c"xcb_connect"), find(c"xcb_connection_has_error"), find(c"xcb_disconnect"));
    if connect.is_null() || error.is_null() || disconnect.is_null() {
        return false;
    }
    // SAFETY: these are the functions' types in xcb. A connection is never null, and is let go of
    // whether it worked or not.
    unsafe {
        let connection = std::mem::transmute::<*mut c_void, Connect>(connect)(std::ptr::null(), std::ptr::null_mut());
        let works = std::mem::transmute::<*mut c_void, Error>(error)(connection) == 0;
        std::mem::transmute::<*mut c_void, Disconnect>(disconnect)(connection);
        works
    }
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
    fn x_is_taken_before_wayland_and_no_display_needs_no_card() {
        let platform = |x, wayland, gpu| drawing(x, wayland, gpu)[0].1;
        for wayland in [true, false] {
            for gpu in [true, false] {
                assert_eq!(platform(true, wayland, gpu), "x11");
            }
        }
        assert_eq!(platform(false, true, true), "wayland");
        assert_eq!(platform(false, false, true), "headless");
        for (x, wayland, gpu) in [(true, true, false), (false, true, false), (false, false, true)] {
            assert!(drawing(x, wayland, gpu).contains(&("disable-gpu", "")));
        }
        assert!(drawing(true, false, true).contains(&("use-angle", "vulkan")));
    }
}
