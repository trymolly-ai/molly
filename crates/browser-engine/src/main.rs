//! Browser engine binary entry point (macOS and Linux; on Windows the shipping launcher is CEF's
//! `bootstrap.exe` renamed to `molly-browser-engine.exe`, which loads `molly-browser-engine.dll`
//! and invokes `RunWinMain` with Chromium's initialized Windows sandbox info).
#![cfg_attr(windows, windows_subsystem = "windows")]

fn main() {
    let code = molly_browser_engine::run_browser(std::ptr::null_mut(), None);
    if code != 0 {
        std::process::exit(code);
    }
}
