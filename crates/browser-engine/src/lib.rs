//! The program that holds Chromium for Molly.
//!
//! It draws pages without a window and passes them what the person does. Molly starts it, and talks
//! to it over a channel that nobody else can open ([`browser_shared::message`]). It's a program of its
//! own because a crash in a page's machinery shouldn't take Molly along, and because Chromium's
//! sandbox needs programs of its own.

mod app;
mod asks;
mod channel;
// CEF's macro makes a function of it that takes each handler.
#[allow(clippy::too_many_arguments)]
mod client;
mod contexts;
mod downloads;
mod input;
mod keys;
mod language;
mod menus;
mod permissions;
mod popups;
mod preferences;
mod preview;
mod profile;
mod pump;
mod requests;
#[cfg_attr(target_os = "linux", path = "start_linux.rs")]
#[cfg_attr(target_os = "macos", path = "start_mac.rs")]
#[cfg_attr(windows, path = "start_windows.rs")]
mod start;
mod tabs;
mod text;
mod tools;
mod view;

use std::path::Path;
use std::sync::Arc;
use std::time::Instant;

use cef::*;

#[cfg(windows)]
pub use start::RunWinMain;
#[cfg(unix)]
pub use start::child;

/// Runs the engine until Molly goes or says so. Gives back the program's exit code.
#[cfg(unix)]
pub fn engine() -> i32 {
    // A child is made to look at the sandbox, which has to be before there's a second thread.
    let sandbox = start::sandboxed();
    run(sandbox, std::ptr::null_mut())
}

fn run(sandbox: bool, sandbox_info: *mut u8) -> i32 {
    match try_run(sandbox, sandbox_info) {
        Ok(()) => 0,
        Err(e) => {
            eprintln!("the engine couldn't start: {e}");
            1
        }
    }
}

fn try_run(sandbox: bool, sandbox_info: *mut u8) -> std::io::Result<()> {
    let start = Instant::now();
    // For the log. One that ends or hangs at its start had no other chance to say where.
    let step = |what: &str| eprintln!("starting {what} after {} ms", start.elapsed().as_millis());
    let (reader, writer) = channel::take()?;
    #[cfg(target_os = "macos")]
    {
        // Trial only. "old" loads as before, after AppKit. "busy" has threads that use memory meanwhile.
        let trial = std::env::var("MOLLY_TRIAL").unwrap_or_default();
        let stop = Arc::new(std::sync::atomic::AtomicBool::new(false));
        let busy: Vec<_> = (0..if trial == "busy" { 4 } else { 0 })
            .map(|n: usize| {
                let stop = stop.clone();
                std::thread::spawn(move || {
                    let mut kept = std::collections::VecDeque::new();
                    for i in 0_usize.. {
                        kept.push_back(vec![1_u8; 16 + (i * 37 + n) % 4000]);
                        if kept.len() > 50 {
                            kept.pop_front();
                        }
                        if stop.load(std::sync::atomic::Ordering::Relaxed) {
                            break;
                        }
                    }
                })
            })
            .collect();
        if trial != "old" {
            step(&format!("to load Chromium in {} thread", start::threads()));
            start::load_chromium()?;
        }
        stop.store(true, std::sync::atomic::Ordering::Relaxed);
        for one in busy {
            let _ = one.join();
        }
    }
    step("with the profile");
    let named = std::env::var_os("MOLLY_BROWSER_PROFILE")
        .ok_or_else(|| std::io::Error::other("MOLLY_BROWSER_PROFILE isn't set"))?;
    let key = start::CookieKey::choose();
    let profile = profile::Profile::open(named.into(), |folder| key.reads(folder))?;
    let temporary = profile.temporary()?;
    // SAFETY: there's only this thread so far.
    unsafe {
        for name in ["TMP", "TEMP", "TMPDIR"] {
            std::env::set_var(name, &temporary);
        }
        // Chromium would write the keys of every secure connection to the file it names.
        std::env::remove_var("SSLKEYLOGFILE");
    }
    preferences::clean(&profile.folder)
        .map_err(|e| std::io::Error::other(format!("the profile couldn't be cleaned: {e}")))?;

    step("with the system");
    start::before_chromium()?;
    // Chooses the API that the rest was built for. It has to be the first call.
    api_hash(cef_dll_sys::CEF_API_VERSION_LAST, 0);
    let mut own = start::switches();
    own.extend(key.switch().map(|name| (name, String::new())));
    let mut app = app::Engine::new(Arc::new(own));
    let program = start::program_only();
    step("Chromium");
    let started = initialize(
        Some(program.as_main_args()),
        Some(&settings(&profile.folder, sandbox, &key)),
        Some(&mut app),
        sandbox_info,
    );
    if started == 0 {
        return Err(std::io::Error::other(format!("Chromium ended with {}", get_exit_code())));
    }

    channel::start(reader, writer)?;
    step("to listen");
    pump::run();
    // First every browser, then Chromium, then the rest. The other way loses the last cookies.
    tabs::close_all();
    pump::run_until(|| !tabs::any_alive(), tabs::TIME_TO_CLOSE);
    channel::finish();
    shutdown();
    profile.close();
    Ok(())
}

fn settings(profile: &Path, sandbox: bool, key: &start::CookieKey) -> Settings {
    let path = |path: &Path| text::cef(&path.to_string_lossy());
    let language = std::env::var("MOLLY_BROWSER_LANGUAGE").unwrap_or_default();
    let (service, account) = key.names();
    let mut settings = Settings {
        no_sandbox: (!sandbox).into(),
        command_line_args_disabled: 1,
        external_message_pump: 1,
        windowless_rendering_enabled: 1,
        root_cache_path: path(profile),
        cache_path: path(&profile.join("Default")),
        persist_session_cookies: 1,
        // Beside the program it would break a signed app, and fail where that can't be written to.
        log_file: path(&profile.join("debug.log")),
        log_severity: LogSeverity::WARNING,
        locale: text::cef(language::usual(&language)),
        accept_language_list: text::cef(&language::accepted(&language)),
        background_color: 0xffff_ffff,
        keychain_service_name: text::cef(service),
        keychain_account_name: text::cef(account),
        ..Default::default()
    };
    start::add_paths(&mut settings);
    settings
}
