//! What Chromium starts for pages, graphics and the network on macOS and Linux.

#[cfg(unix)]
fn main() {
    std::process::exit(molly_browser_engine::child())
}

#[cfg(windows)]
fn main() {
    eprintln!("On Windows the engine's own program is its helper too.");
}
