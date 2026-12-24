//! Line-delimited JSON wire protocol between `crates/browser-pane` and `molly-browser-engine`.

use rune::{Cursor, KeyPlatform, Mods, PointerButton};
use serde::{Deserialize, Serialize};
use crate::device;

#[path = "wire_types.rs"]
mod wire_types;
pub use wire_types::*;

/// The keys held, for the engine: Control, Alt, Shift and Meta (⌘, or the Windows key). `cmd` is
/// the primary key reported beside its own flag (`ctrl` off macOS, `logo` on it), so it adds
/// nothing unless an event names it alone (a script), where it stands for the primary key.
pub fn pack_mods(m: Mods) -> u8 {
    let mac = KeyPlatform::current() == KeyPlatform::Mac;
    let scripted = m.cmd && !m.ctrl && !m.logo;
    let mut bits = 0;
    if m.shift {
        bits |= MOD_SHIFT;
    }
    if m.ctrl || (scripted && !mac) {
        bits |= MOD_CTRL;
    }
    if m.alt {
        bits |= MOD_ALT;
    }
    if m.logo || (scripted && mac) {
        bits |= MOD_CMD;
    }
    bits
}

impl From<PointerButton> for PointerBtn {
    fn from(b: PointerButton) -> Self {
        match b {
            PointerButton::Secondary => Self::Secondary,
            PointerButton::Middle => Self::Middle,
            _ => Self::Primary,
        }
    }
}

impl CursorKind {
    pub fn to_rune(self) -> Cursor {
        match self {
            Self::Default => Cursor::Default,
            Self::Pointer => Cursor::Pointer,
            Self::Text => Cursor::Text,
            Self::Crosshair => Cursor::Crosshair,
            Self::ResizeColumn => Cursor::ResizeColumn,
            Self::ResizeRow => Cursor::ResizeRow,
            Self::Grab => Cursor::Grab,
            Self::Grabbing => Cursor::Grabbing,
            Self::NotAllowed => Cursor::NotAllowed,
            Self::Move => Cursor::Move,
        }
    }
}

/// Live toolbar button snapshot for one loaded extension (`apps/browser-engine/src/extensions/mod.rs`).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ExtensionActionSnapshot {
    pub ext_id: String,
    pub name: String,
    pub version: String,
    pub title: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub popup: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub options: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub icon: Option<String>,
    #[serde(default)]
    pub badge_text: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub badge_color: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub badge_text_color: Option<String>,
    #[serde(default = "default_true")]
    pub enabled: bool,
}

fn default_true() -> bool {
    true
}

/// A human download awaiting an OS Save dialog choice in the host app (`EngineMsg::DownloadSaveRequest`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DownloadSaveRequest {
    pub tab_id: u64,
    pub id: u64,
    pub name: String,
    pub mime: String,
    pub executable: bool,
}

impl DialogKind {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Alert => "alert",
            Self::Confirm => "confirm",
            Self::Prompt => "prompt",
            Self::Leave => "leave",
        }
    }
}

impl PermissionKind {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Camera => "camera",
            Self::Microphone => "microphone",
            Self::Location => "location",
            Self::Notifications => "notifications",
            Self::ClipboardRead => "clipboard-read",
        }
    }
}

impl ContextKind {
    pub fn is_supported(&self, partitions: bool, remote_proxy: bool) -> bool {
        match self {
            Self::Default => true,
            Self::Preview { .. } | Self::Artifact { .. } | Self::Private => partitions,
            // Remote servers ALWAYS require an authenticated loopback tunnel proxy (never direct).
            Self::RemoteServer { .. } => partitions && remote_proxy,
        }
    }
}
