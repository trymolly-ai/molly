//! macOS: the app object that Chromium needs, its framework, and which key the cookies have.

use std::cell::Cell;
use std::ffi::{CString, c_char, c_void};
use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::ptr::{null, null_mut};

use cef::application_mac::{CefAppProtocol, CrAppControlProtocol, CrAppProtocol};
use cef::*;
use objc2::rc::Retained;
use objc2::runtime::{Bool, NSObjectProtocol};
use objc2::{AnyThread, ClassType, DefinedClass, MainThreadMarker, define_class, msg_send};
use objc2_app_kit::{NSApplication, NSEvent, NSImage, NSImageNameApplicationIcon};
use objc2_foundation::NSSize;

use crate::{app, text};

/// A process that Chromium started. Its sandbox closes before anything big is loaded into it.
pub fn child() -> i32 {
    let args = args::Args::new();
    let mut sandbox = sandbox::Sandbox::new();
    sandbox.initialize(args.as_main_args());
    let Ok(program) = std::env::current_exe() else { return 1 };
    let framework = library_loader::LibraryLoader::new(&program, true);
    if !framework.load() {
        return 1;
    }
    api_hash(cef_dll_sys::CEF_API_VERSION_LAST, 0);
    execute_process(Some(args.as_main_args()), Some(&mut app::Child::new()), null_mut())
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

/// Chromium's helpers are always in a sandbox here.
pub fn sandboxed() -> bool {
    true
}

struct Handling {
    event: Cell<bool>,
}

define_class!(
    // SAFETY: NSApplication may be subclassed, and nothing of it is replaced but `sendEvent:`, which
    // passes every event on.
    #[unsafe(super(NSApplication))]
    #[name = "MollyBrowserEngineApplication"]
    #[ivars = Handling]
    /// Chromium asks its app whether an event is being handled, and ends when it can't.
    struct Application;

    impl Application {
        #[unsafe(method(sendEvent:))]
        fn send_event(&self, event: &NSEvent) {
            let before = self.ivars().event.replace(true);
            // SAFETY: the superclass has this method, with these types.
            let _: () = unsafe { msg_send![super(self), sendEvent: event] };
            self.ivars().event.set(before);
        }
    }

    // SAFETY: the method has the protocol's type.
    unsafe impl CrAppProtocol for Application {
        #[unsafe(method(isHandlingSendEvent))]
        unsafe fn is_handling_send_event(&self) -> Bool { Bool::new(self.ivars().event.get()) }
    }

    // SAFETY: the method has the protocol's type.
    unsafe impl CrAppControlProtocol for Application {
        #[unsafe(method(setHandlingSendEvent:))]
        unsafe fn set_handling_send_event(&self, handling: Bool) { self.ivars().event.set(handling.as_bool()); }
    }

    // SAFETY: it asks for nothing of its own.
    unsafe impl CefAppProtocol for Application {}
);

/// Loads Chromium's framework, which a nested app has at a place of its own. It takes over the process's
/// memory while it loads, and ends the engine when another thread uses some in that moment. So this comes
/// before AppKit, the keychain, and all else of the system's that has threads.
pub fn load_chromium() -> io::Result<()> {
    let framework = library_loader::LibraryLoader::new(&std::env::current_exe()?, false);
    if !framework.load() {
        return Err(io::Error::other("Chromium's framework couldn't be loaded"));
    }
    // It stays loaded until the process ends.
    std::mem::forget(framework);
    Ok(())
}

/// How many threads this process has.
pub fn threads() -> i32 {
    // SAFETY: numbers alone, for which zeros are fine. The system writes no more than the size it's given.
    unsafe {
        let mut task: libc::proc_taskinfo = std::mem::zeroed();
        let size = size_of_val(&task) as i32;
        libc::proc_pidinfo(libc::getpid(), libc::PROC_PIDTASKINFO, 0, (&raw mut task).cast(), size);
        task.pti_threadnum
    }
}

/// Whoever asks for the app first decides its class, so this comes before anything else that wants one.
pub fn before_chromium() -> io::Result<()> {
    MainThreadMarker::new().ok_or_else(|| io::Error::other("this isn't the main thread"))?;
    // SAFETY: `sharedApplication` on the subclass makes one, and gives it back every other time. It
    // starts zeroed, which is how the flag starts too.
    let application: Option<Retained<NSApplication>> = unsafe { msg_send![Application::class(), sharedApplication] };
    if !application.is_some_and(|application| application.isKindOfClass(Application::class())) {
        return Err(io::Error::other("macOS gave no application, or another one"));
    }
    name_an_icon();
    if std::env::var("MOLLY_TRIAL").as_deref() == Ok("old") {
        eprintln!("the old way, in {} threads", threads());
        load_chromium()?;
    }
    Ok(())
}

/// With each download Chromium draws an icon for the Dock, where the engine has none. It would wait for
/// macOS to look that icon up, and every page with it. An image that has the name already is found first.
fn name_an_icon() {
    let empty = NSImage::initWithSize(NSImage::alloc(), NSSize::new(16.0, 16.0));
    // SAFETY: the name is one of AppKit's own, there from the start.
    if !empty.setName(Some(unsafe { NSImageNameApplicationIcon })) {
        eprintln!("the empty icon couldn't have its name");
    }
    // A name lasts only as long as its image.
    std::mem::forget(empty);
}

/// The engine is an app inside Molly's, where CEF's guess for its parts is wrong.
pub fn add_paths(settings: &mut Settings) {
    let Some(contents) =
        std::env::current_exe().ok().and_then(|e| Some(e.canonicalize().ok()?.parent()?.parent()?.to_owned()))
    else {
        return;
    };
    settings.framework_dir_path =
        text::cef(&contents.join("Frameworks/Chromium Embedded Framework.framework").to_string_lossy());
    if let Some(bundle) = contents.parent() {
        settings.main_bundle_path = text::cef(&bundle.to_string_lossy());
    }
}

pub fn switches() -> Vec<(&'static str, String)> {
    if std::env::var("MOLLY_BROWSER_GPU").as_deref() == Ok("off") {
        vec![("disable-gpu", String::new())]
    } else {
        Vec::new()
    }
}

/// What the cookies are encrypted with. Chromium deletes the ones it can't read, so an engine with
/// one key never opens a profile written with the other.
pub enum CookieKey {
    /// The person's keychain, which gives it to Molly's own signed engine without asking.
    Keychain,
    /// None but Chromium's stand-in. With any other signature macOS would ask for a password.
    Mock,
    /// Molly's signed engine without a keychain it can use now.
    Neither,
}

const RECORD: &str = "molly-cookie-key";

impl CookieKey {
    pub fn choose() -> Self {
        let wants_mock = std::env::var("MOLLY_BROWSER_MOCK_KEYCHAIN").as_deref() == Ok("1");
        match (signed_by_molly(), !wants_mock && keychain_is_open()) {
            (true, true) => Self::Keychain,
            (true, false) => Self::Neither,
            (false, _) => Self::Mock,
        }
    }

    /// Whether the profile's cookies are this key's. A new profile is marked with it.
    pub fn reads(&self, profile: &Path) -> bool {
        let own = match self {
            Self::Keychain => "keychain",
            Self::Mock => "mock",
            Self::Neither => return false,
        };
        let record = profile.join(RECORD);
        match written_with(&record, profile) {
            Some(key) => key == own,
            None => fs::write(record, own).is_ok(),
        }
    }

    pub fn switch(&self) -> Option<&'static str> {
        if matches!(self, Self::Keychain) { None } else { Some("use-mock-keychain") }
    }

    pub fn names(&self) -> (&'static str, &'static str) {
        ("Molly Browser Safe Storage", "Molly Browser")
    }
}

/// Which key a profile has, or `None` when it has no cookies yet. Before there was a record all of
/// them had the keychain's.
fn written_with(record: &Path, profile: &Path) -> Option<String> {
    match fs::read_to_string(record) {
        Ok(key) => Some(key.trim().into()),
        Err(e) if e.kind() != io::ErrorKind::NotFound => Some(String::new()),
        Err(_) => {
            let places: [PathBuf; 2] = [profile.join("Default/Cookies"), profile.join("Default/Network/Cookies")];
            places.iter().any(|p| p.exists()).then(|| "keychain".into())
        }
    }
}

#[link(name = "Security", kind = "framework")]
unsafe extern "C" {
    fn SecCodeCopySelf(flags: u32, code: *mut *const c_void) -> i32;
    fn SecRequirementCreateWithString(text: *const c_void, flags: u32, requirement: *mut *const c_void) -> i32;
    fn SecCodeCheckValidity(code: *const c_void, flags: u32, requirement: *const c_void) -> i32;
    fn SecKeychainGetStatus(keychain: *const c_void, status: *mut u32) -> i32;
}

#[link(name = "CoreFoundation", kind = "framework")]
unsafe extern "C" {
    fn CFStringCreateWithCString(allocator: *const c_void, text: *const c_char, encoding: u32) -> *const c_void;
    fn CFRelease(object: *const c_void);
}

/// Whether this process is a whole, unchanged engine that Molly's team signed for the world.
fn signed_by_molly() -> bool {
    const UTF8: u32 = 0x0800_0100;
    let Some(team) =
        option_env!("MOLLY_TEAM_ID").filter(|t| !t.is_empty() && t.bytes().all(|b| b.is_ascii_alphanumeric()))
    else {
        return false;
    };
    let rule = format!(
        "identifier \"com.chloevpin.molly.browser-engine\" and anchor apple generic and certificate 1[field.1.2.840.113635.100.6.2.6] exists \
         and certificate leaf[field.1.2.840.113635.100.6.1.13] exists and certificate leaf[subject.OU] = \"{team}\""
    );
    let Ok(rule) = CString::new(rule) else { return false };
    // SAFETY: each object is checked before it's used, and let go of once.
    unsafe {
        let (mut code, mut requirement) = (null(), null());
        let text = CFStringCreateWithCString(null(), rule.as_ptr(), UTF8);
        if text.is_null() {
            return false;
        }
        let valid = SecCodeCopySelf(0, &mut code) == 0
            && SecRequirementCreateWithString(text, 0, &mut requirement) == 0
            && SecCodeCheckValidity(code, 0, requirement) == 0;
        for object in [text, code, requirement] {
            if !object.is_null() {
                CFRelease(object);
            }
        }
        valid
    }
}

/// Whether the person's usual keychain can be read and written now. Asking shows no window.
fn keychain_is_open() -> bool {
    const UNLOCKED_READ_WRITE: u32 = 0b111;
    let mut status = 0;
    // SAFETY: null is the usual keychain, and the answer is one number.
    unsafe { SecKeychainGetStatus(null(), &mut status) == 0 && status & UNLOCKED_READ_WRITE == UNLOCKED_READ_WRITE }
}
