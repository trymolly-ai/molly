//! Compile the same JSON protocol as the pane without linking Rune.
use crate::extensions::ExtensionActionSnapshot;

#[path = "../../browser-pane/src/device.rs"]
pub mod device;

#[path = "../../browser-pane/src/wire_types.rs"]
mod wire_types;
pub use wire_types::*;
