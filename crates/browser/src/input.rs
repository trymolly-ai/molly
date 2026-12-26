//! What a person does in a page, put the way the engine wants it.

use std::time::Instant;

use browser_shared::message::{self, Button, Edit, KeyName, Pointer, Rect, ToEngine};
use browser_shared::one_clipboard;
use rune::{Ime, Key, KeyEvent, Mods};

use crate::TabId;
use crate::pages::Pages;
use crate::tab::{Held, Tab};

/// What became of a key.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Took {
    /// It isn't for the page.
    No,
    Yes,
    /// The app reads its clipboard and gives the page the text ([`Pages::paste`]).
    Paste,
}

impl Held {
    fn of(&mut self, button: Button) -> &mut bool {
        match button {
            Button::Left => &mut self.left,
            Button::Middle => &mut self.middle,
            Button::Right => &mut self.right,
        }
    }

    fn with(self, mods: Mods) -> message::Held {
        // Off a Mac `cmd` only repeats Ctrl, and a page would take it for the Windows key.
        message::Held {
            shift: mods.shift,
            ctrl: mods.ctrl,
            alt: mods.alt,
            meta: mods.logo,
            left: self.left,
            middle: self.middle,
            right: self.right,
        }
    }
}

impl Pages {
    /// The pointer over a page, `x` and `y` points from its corner.
    pub fn pointer(&mut self, tab: TabId, x: f32, y: f32, what: Pointer, mods: Mods) {
        if !(x.is_finite() && y.is_finite()) {
            return;
        }
        let Some(it) = self.tab_mut(tab) else { return };
        let asks = it.asks();
        match what {
            Pointer::Down { button, .. } if !asks => {
                *it.held.of(button) = true;
                it.caret = Rect { x: x.into(), y: y.into(), ..it.caret };
            }
            // A press always gets its release, or the page would go on dragging.
            Pointer::Up { button, .. } => {
                if !std::mem::take(it.held.of(button)) {
                    return;
                }
            }
            Pointer::Leave => {
                if !std::mem::take(&mut it.over) {
                    return;
                }
            }
            _ if asks => return,
            Pointer::Wheel { .. } => it.scrolled = Some(Instant::now()),
            _ => it.over = true,
        }
        let held = it.held.with(mods);
        if matches!(what, Pointer::Down { .. }) {
            // The page has the keyboard before the press, or a field in it wouldn't take it.
            self.focus(Some(tab));
            self.stop_composing(tab);
        }
        // An engine that doesn't answer isn't told every move it missed.
        if self.owes && self.state != crate::State::Running && matches!(what, Pointer::Move | Pointer::Wheel { .. }) {
            return;
        }
        self.tell(tab, |tab| ToEngine::Pointer { tab, x: x.into(), y: y.into(), what, held });
    }

    /// Lets go of what's held in a page, which won't hear of the release.
    pub(crate) fn let_go(&mut self, tab: TabId) {
        for button in [Button::Left, Button::Middle, Button::Right] {
            if self.tab_mut(tab).is_some_and(|it| *it.held.of(button)) {
                self.pointer(tab, 0.0, 0.0, Pointer::Up { button, clicks: 1 }, Mods::default());
            }
        }
    }

    /// A key pressed or let go while a page has the keyboard. `plain` is what the key types on its
    /// own; `again` says it's held down.
    pub fn key(&mut self, tab: TabId, ev: &KeyEvent, plain: Option<char>, down: bool, again: bool) -> Took {
        if (self.keeps)(ev) || self.tab(tab).is_none_or(Tab::asks) {
            return Took::No;
        }
        if let Some(edit) = edit(ev) {
            if !down {
                return Took::Yes;
            }
            if !one_clipboard() && matches!(edit, Edit::Paste | Edit::PastePlain) {
                return Took::Paste;
            }
            self.tell(tab, |tab| ToEngine::Edit { tab, edit });
            return Took::Yes;
        }
        if let Some(larger) = zoom(ev) {
            if down {
                self.zoom(tab, larger);
            }
            return Took::Yes;
        }
        if ev.key == Key::Function(5) && ev.mods.cmd {
            if down {
                self.reload(tab, true);
            }
            return Took::Yes;
        }
        let Some((key, mods)) = named(ev, plain, again) else { return Took::No };
        let held = self.tab(tab).map_or(Held::default(), |it| it.held).with(mods);
        self.tell(tab, |tab| ToEngine::Key { tab, key, down, held });
        Took::Yes
    }

    /// A pinch, or the wheel with the command key: the page goes a step larger or smaller each time
    /// enough of it has come together.
    pub(crate) fn pinch(&mut self, tab: TabId, by: f32) {
        const A_STEP: f32 = 0.1;
        if self.tab(tab).is_none_or(Tab::asks) || !by.is_finite() {
            return;
        }
        self.pinched += by;
        if self.pinched.abs() < A_STEP {
            return;
        }
        let larger = std::mem::take(&mut self.pinched) > 0.0;
        self.zoom(tab, Some(larger));
    }

    /// Text from an input method, for the page that has the keyboard. Whether that took it.
    pub fn ime(&mut self, tab: TabId, ime: &Ime) -> bool {
        let Some(it) = self.tab_mut(tab).filter(|it| !it.asks()) else { return false };
        match ime {
            Ime::Commit(text) => {
                it.composing = false;
                self.insert(tab, text);
                true
            }
            // Some systems send empty ones all the time. Each would clear what's selected.
            Ime::Preedit(text, ..) if text.is_empty() && !it.composing => false,
            Ime::Preedit(text, ..) => {
                it.composing = !text.is_empty();
                self.tell(tab, |tab| ToEngine::Compose { tab, text: text.clone() });
                true
            }
            _ => false,
        }
    }

    pub(crate) fn stop_composing(&mut self, tab: TabId) {
        if self.tab_mut(tab).is_some_and(|it| std::mem::take(&mut it.composing)) {
            self.tell(tab, |tab| ToEngine::Compose { tab, text: String::new() });
        }
    }
}

/// The chords that edit. The engine has no window, so the system's own Edit menu never reaches it.
fn edit(ev: &KeyEvent) -> Option<Edit> {
    let Key::Command(c) = ev.key else { return None };
    if ev.mods.alt || cfg!(target_os = "macos") && ev.mods.ctrl {
        return None;
    }
    Some(match (c.to_ascii_lowercase(), ev.mods.shift) {
        ('a', false) => Edit::SelectAll,
        ('c', false) => Edit::Copy,
        ('x', false) => Edit::Cut,
        ('v', false) => Edit::Paste,
        ('v', true) => Edit::PastePlain,
        ('z', false) => Edit::Undo,
        ('z', true) => Edit::Redo,
        _ => return None,
    })
}

/// Whether a chord makes the page larger, or as it was made.
#[allow(clippy::option_option)]
fn zoom(ev: &KeyEvent) -> Option<Option<bool>> {
    let Key::Command(c) = ev.key else { return None };
    if ev.mods.alt {
        return None;
    }
    match c {
        '+' | '=' => Some(Some(true)),
        '-' | '_' => Some(Some(false)),
        '0' => Some(None),
        _ => None,
    }
}

/// A key as the page hears of it, and the keys held with it.
fn named(ev: &KeyEvent, plain: Option<char>, again: bool) -> Option<(message::Key, Mods)> {
    let mut mods = ev.mods;
    let mut typed = None;
    let of = |c: char| match plain.unwrap_or(c) {
        ' ' => KeyName::Space,
        c => KeyName::Char(c.to_lowercase().next().unwrap_or(c)),
    };
    let key = match &ev.key {
        Key::Text(text) => {
            // AltGr arrives as Ctrl and Alt where there's no such key by itself. What it types is text.
            if !cfg!(target_os = "macos") && mods.ctrl && mods.alt {
                (mods.ctrl, mods.cmd, mods.alt) = (false, false, false);
            }
            let chord = mods.ctrl || mods.cmd || mods.alt && !cfg!(target_os = "macos");
            if !chord {
                typed = Some(text.clone());
            }
            of(text.chars().next()?)
        }
        Key::Command(c) => of(*c),
        Key::Enter => KeyName::Enter,
        Key::Tab => KeyName::Tab,
        Key::Escape => KeyName::Escape,
        Key::Backspace => KeyName::Backspace,
        Key::Delete => KeyName::Delete,
        Key::Left => KeyName::Left,
        Key::Right => KeyName::Right,
        Key::Up => KeyName::Up,
        Key::Down => KeyName::Down,
        Key::Home => KeyName::Home,
        Key::End => KeyName::End,
        Key::PageUp => KeyName::PageUp,
        Key::PageDown => KeyName::PageDown,
        Key::Function(n) => KeyName::F(*n),
        _ => return None,
    };
    Some((message::Key { key, text: typed, again }, mods))
}

#[cfg(test)]
#[path = "input_tests.rs"]
mod tests;
