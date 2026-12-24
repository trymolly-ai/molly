//! Only macOS asks the person for a camera or microphone itself. Elsewhere Molly's question is the
//! only one.

use crate::tabs::Tab;

pub fn prepare(_: &Tab) {}
pub fn heard(_: u64, _: &str, _: &[u8]) {}
