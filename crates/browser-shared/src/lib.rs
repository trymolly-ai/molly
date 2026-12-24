//! What Molly and its browser engine, a program of its own, agree on.

pub mod address;
pub mod files;
pub mod message;
pub mod wire;

/// Molly and the engine ship together, and each refuses the other when this differs. It's also the
/// last part of the engine's version. Raise it with every change here.
pub const ENGINE_REVISION: u32 = 42;

/// Whether Molly and the engine copy to one place. Linux has two: Wayland's, which Molly's window uses
/// where there is one, and X11's, which is Chromium's here. The engine starts with Molly's own
/// variables, so both say the same.
pub fn one_clipboard() -> bool {
    let set = |name| std::env::var_os(name).is_some_and(|value| !value.is_empty());
    !cfg!(target_os = "linux") || set("DISPLAY") && !set("WAYLAND_DISPLAY") && !set("WAYLAND_SOCKET")
}
