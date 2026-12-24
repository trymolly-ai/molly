//! Windows: CEF's own small program, under Molly's name, makes the sandbox and loads the engine as a
//! DLL. The same program is each of Chromium's processes.

use std::ffi::{c_int, c_void};
use std::io;
use std::path::Path;

use cef::*;

use crate::view::frames::named_card;
use crate::{app, run};

/// What CEF's program calls. `sandbox` is its sandbox, which only it can make.
///
/// # Safety
/// Only CEF's program calls it, once, on its main thread. `sandbox` lives as long as the process.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn RunWinMain(
    _: *mut c_void,
    _: *mut u16,
    _: c_int,
    sandbox: *mut c_void,
    _: *mut c_void,
) -> c_int {
    if sandbox.is_null() {
        eprintln!("the engine couldn't start: there's no sandbox");
        return 1;
    }
    api_hash(cef_dll_sys::CEF_API_VERSION_LAST, 0);
    let program = program_only();
    // It returns at once in the first process, and in a child when that's done.
    let code = execute_process(Some(program.as_main_args()), Some(&mut app::Child::new()), sandbox.cast());
    if code >= 0 { code } else { run(true, sandbox.cast()) }
}

/// The program that's running. What it was given isn't passed on.
pub struct Program(args::Args);

impl Program {
    pub fn as_main_args(&self) -> &MainArgs {
        self.0.as_main_args()
    }
}

pub fn program_only() -> Program {
    Program(args::Args::new())
}

pub fn before_chromium() -> io::Result<()> {
    Ok(())
}

/// CEF finds all its files beside the program.
pub fn add_paths(_: &mut Settings) {}

/// Windows keeps the cookies' key for the person who's signed in.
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
    if std::env::var("MOLLY_BROWSER_GPU").as_deref() == Ok("off") {
        // Drawn by the processor, with the same code as by a card.
        return vec![("use-gl", "angle".into()), ("use-angle", "d3d11-warp".into())];
    }
    // A texture made on one card doesn't open on another.
    named_card().map(|(high, low)| ("use-adapter-luid", format!("{high},{low}"))).into_iter().collect()
}
