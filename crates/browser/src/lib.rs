//! Molly's browser. The pages run in the engine, a program of its own that holds Chromium, so a
//! page that crashes or misbehaves never takes Molly along. This crate finds that program, starts
//! it, talks to it, keeps the tabs, draws their pages and sends them what a person does.
//!
//! [`Pages`] is all of it. The app tells it what to do, and asks it now and then for the
//! [`News`]. Nothing the engine says is believed before it's checked.

mod engine;
mod failure;
mod input;
mod log;
mod news;
mod page;
mod pages;
mod picture;
mod place;
mod profile;
mod question;
mod sites;
mod stand_in;
mod tab;

#[cfg(target_os = "macos")]
mod macos;
#[cfg(unix)]
#[path = "unix.rs"]
mod system;
#[cfg(windows)]
#[path = "windows.rs"]
mod system;

pub use browser_shared::message::{
    Button, Cursor, Dialog, DialogAnswer, DialogKind, Edit, Menu, MenuChoice, Permission, PermissionAnswer, Pointer,
    Rect, SignIn, Source,
};
pub use browser_shared::{address, files, message, one_clipboard};

pub use failure::{Failure, Why};
pub use input::Took;
pub use news::{Event, News};
pub use pages::{Answer, Home, Pages, State};
pub use question::Question;
pub use stand_in::StandIn;
pub use tab::{Asks, Broke, Permissions, Tab};

/// Molly's number for a tab, for as long as Molly runs.
pub type TabId = u64;
