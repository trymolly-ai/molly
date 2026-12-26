//! The engine on macOS and Linux. On Windows CEF's own program loads the library.

#[cfg(unix)]
fn main() {
    std::process::exit(molly_browser_engine::engine())
}

#[cfg(windows)]
fn main() {
    eprintln!("On Windows the engine is molly-browser-engine.dll, which CEF's bootstrap.exe runs.");
}
