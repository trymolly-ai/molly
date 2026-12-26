//! Linux: every picture goes in its message's bytes.

use browser_shared::message::{Frames as How, Layer};
use cef::AcceleratedPaintInfo;

use crate::tabs::Tab;

#[derive(Default)]
pub struct Frames {}

impl Frames {
    pub fn start_again(&self) {}
}

/// Whether Chromium should hand over its own surfaces.
pub fn shared(_: &How) -> bool {
    false
}

pub fn pass_on(_: &Tab, _: Layer, _: &AcceleratedPaintInfo, _: impl FnOnce() -> u64) {}
