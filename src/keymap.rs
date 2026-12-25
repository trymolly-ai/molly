//! The shortcuts someone has changed (Settings › Shortcuts). A shortcut goes by the keys it came
//! with, so everything that handles one goes on asking for those: what was pressed is turned into
//! the shortcut it stands for before anything looks at it ([`Keymap::meant`]), and the keys a
//! button or a menu shows are looked up here.

use std::collections::BTreeMap;

use rune::{Key, KeyEvent, Mods, PhysicalKeyCode, Tx};
use serde::{Deserialize, Serialize};

use crate::keys;
use crate::shortcuts::{SHORTCUTS, Shortcut};
use crate::state::{JustNow, Molly, Route, SettingsSection};

const MAC: bool = cfg!(target_os = "macos");

/// The places with shortcuts of their own, which they answer first while they have the keyboard.
const PLACES: [&str; 5] = ["Changes", "Board", "Notes", "Terminal", "Browser"];

/// Whether one of a row's keys can be changed. The rest are the system's (⌃⌘F), every text
/// field's (⌘Z, Enter) or a whole row of keys (⌘1–9).
pub fn changeable(sh: &Shortcut, chord: &str) -> bool {
    !PLACES.contains(&sh.group)
        && !["⌘Z", "⌃⌘F"].contains(&chord)
        && event(chord).is_some()
        && !keys::label(chord).is_empty()
}

/// The shortcut that came with `chord`. Where two share it, as ⌘F does, the one a chat has.
fn named(chord: &str) -> Option<&'static Shortcut> {
    SHORTCUTS.iter().rev().find(|sh| sh.keys.iter().any(|&own| own == chord && changeable(sh, own)))
}

/// The key press `chord` stands for, or `None` for one that isn't ⌘ and a key.
fn event(chord: &str) -> Option<KeyEvent> {
    let mut mods = Mods::default();
    let mut rest = chord.chars();
    let key = loop {
        match rest.next()? {
            '⌘' => mods.cmd = true,
            '⇧' => mods.shift = true,
            '⌥' => mods.alt = true,
            '⌃' => mods.ctrl = true,
            '↑' => break Key::Up,
            '↓' => break Key::Down,
            '←' => break Key::Left,
            '→' => break Key::Right,
            c => break Key::Command(c.to_ascii_lowercase()),
        }
    };
    if !mods.cmd || rest.next().is_some() {
        return None;
    }
    if MAC {
        mods.logo = true
    } else {
        mods.ctrl = true
    }
    Some(KeyEvent { key, mods })
}

/// The modifiers held, as a shortcut writes them.
fn held(m: Mods) -> String {
    // Off macOS Ctrl is the ⌘ itself.
    [(MAC && m.ctrl, '⌃'), (m.alt, '⌥'), (m.shift, '⇧'), (m.cmd, '⌘')]
        .iter()
        .filter(|(on, _)| *on)
        .map(|(_, glyph)| *glyph)
        .collect()
}

/// The key a US keyboard types `c` with, for a press that doesn't say.
fn unshifted(c: char) -> char {
    const SHIFTED: &str = "~!@#$%^&*()_+{}|:\"<>?";
    const PLAIN: &str = "`1234567890-=[]\\;',./";
    SHIFTED.chars().position(|s| s == c).and_then(|at| PLAIN.chars().nth(at)).unwrap_or(c)
}

/// What was pressed, as shortcuts are written: by the key itself, then by what it typed. They
/// differ where a layout needs ⇧ for a symbol: `/` is ⇧7 on a German keyboard.
fn pressed(ev: &KeyEvent, base: Option<char>) -> Option<[String; 2]> {
    if !ev.mods.cmd || (!MAC && ev.mods.logo) {
        return None;
    }
    let [by_key, typed] = match ev.key {
        Key::Command(c) if c.is_ascii_graphic() => [
            base.filter(char::is_ascii_graphic).unwrap_or_else(|| unshifted(c)),
            if ev.mods.shift && "{}".contains(c) { unshifted(c) } else { c },
        ],
        Key::Up => ['↑'; 2],
        Key::Down => ['↓'; 2],
        Key::Left => ['←'; 2],
        Key::Right => ['→'; 2],
        _ => return None,
    };
    let mods = held(ev.mods);
    Some([by_key, typed].map(|c| format!("{mods}{}", c.to_ascii_uppercase())))
}

/// The shortcut `typed` is when nothing has been changed. `/` and `.` may come with ⇧
/// (`shell::on_key`).
fn original(typed: &str) -> &str {
    match typed {
        "⇧⌘/" => "⌘/",
        "⇧⌘." => "⌘.",
        typed => typed,
    }
}

/// Why no shortcut can have `chord`, or `None` when one can.
fn refusal(chord: &str) -> Option<String> {
    let keys = keys::label(chord);
    let Some(ev) = event(chord) else { return Some("Use one key with it".into()) };
    let plain = !ev.mods.shift && !ev.mods.alt && !(MAC && ev.mods.ctrl);
    match ev.key {
        Key::Up | Key::Down | Key::Left | Key::Right if held(ev.mods) != "⌥⌘" => {
            Some(format!("{keys} moves around in text"))
        }
        Key::Command(c) if c.is_ascii_digit() => Some("Numbers open the chats in the sidebar".into()),
        Key::Command('+' | '-' | '=') => Some(format!("{keys} zooms")),
        Key::Command('z') if !ev.mods.alt => Some(format!("{keys} is for undo and redo")),
        Key::Command('a' | 'c' | 'v' | 'x' | 'y') if plain => Some(format!("{keys} is for editing text")),
        Key::Command('q' | 'h' | 'm' | '`') if MAC && plain => Some(format!("{keys} belongs to macOS")),
        Key::Command('f') if chord == "⌃⌘F" => Some(format!("{keys} is Full screen")),
        _ => None,
    }
}

/// The places where `chord` does something else, which it goes on doing there.
pub fn elsewhere(chord: &str) -> Vec<&'static str> {
    let keys = keys::label(chord);
    PLACES
        .into_iter()
        .filter(|&place| {
            SHORTCUTS.iter().any(|sh| sh.group == place && keys::table(sh.keys, place == "Terminal").contains(&keys))
        })
        .collect()
}

/// The changed shortcuts: the keys each came with, and the keys it has now.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(transparent)]
pub struct Keymap(BTreeMap<String, String>);

impl Keymap {
    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }

    pub fn changed(&self, id: &str) -> bool {
        self.0.contains_key(id)
    }

    /// Those that still make sense: a file edited by hand, or an older Molly's, may have others.
    fn changes(&self) -> impl Iterator<Item = (&str, &str)> {
        self.0
            .iter()
            .map(|(id, now)| (id.as_str(), now.as_str()))
            .filter(|(id, now)| named(id).is_some() && refusal(now).is_none())
    }

    /// The keys a shortcut has now. None when a newer Molly brought it with keys someone had
    /// already given to another.
    pub fn now<'a>(&'a self, id: &'a str) -> Option<&'a str> {
        if self.0.is_empty() {
            return Some(id);
        }
        self.changes()
            .find(|(changed, _)| *changed == id)
            .map(|(_, now)| now)
            .or_else(|| self.changes().all(|(_, now)| now != id).then_some(id))
    }

    /// [`Keymap::now`] as a menu or a sentence writes it. Empty without any.
    pub fn label(&self, id: &str) -> String {
        self.now(id).map(keys::label).unwrap_or_default()
    }

    /// ` (⌘K)`, to follow the name of what it does. Nothing without any.
    pub fn aside(&self, id: &str) -> String {
        self.now(id).map(|now| format!(" ({})", keys::label(now))).unwrap_or_default()
    }

    /// [`Keymap::now`] as a tooltip's keycaps.
    pub fn caps(&self, id: &str) -> Vec<String> {
        let Some(now) = self.now(id) else { return Vec::new() };
        let glyphs: Vec<String> = now.chars().map(String::from).collect();
        keys::caps(&glyphs.iter().map(String::as_str).collect::<Vec<_>>())
    }

    /// The shortcut that has `chord` now.
    fn holder(&self, chord: &str) -> Option<&'static str> {
        SHORTCUTS
            .iter()
            .flat_map(|sh| sh.keys.iter().filter(move |own| changeable(sh, own)))
            .copied()
            .find(|&id| self.now(id) == Some(chord))
    }

    /// Gives a shortcut new keys. One that had them takes the old ones, so neither is left without.
    pub fn set(&mut self, id: &str, chord: &str) {
        let old = self.now(id).map(str::to_owned);
        let holder = self.holder(chord).filter(|&other| other != id);
        self.0.remove(id);
        if id != chord {
            self.0.insert(id.to_owned(), chord.to_owned());
        }
        if let Some(other) = holder {
            self.0.remove(other);
            if let Some(old) = old.filter(|old| old != other) {
                self.0.insert(other.to_owned(), old);
            }
        }
    }

    pub fn reset(&mut self, id: &str) {
        self.set(id, id);
    }

    /// Every shortcut has its original keys again. Says which were changed.
    pub fn reset_all(&mut self) -> Keymap {
        std::mem::take(self)
    }

    /// The changed shortcut whose keys were pressed.
    fn fired(&self, ev: &KeyEvent, base: Option<char>) -> Option<&str> {
        if self.0.is_empty() {
            return None;
        }
        let pressed = pressed(ev, base)?;
        pressed.iter().find_map(|chord| self.changes().find(|(_, now)| now == chord).map(|(id, _)| id))
    }

    /// The press as Molly's own shortcuts know it: a changed one's comes out as the keys it came
    /// with, and the keys it no longer has come out as nothing.
    pub fn meant(&self, ev: &KeyEvent, base: Option<char>) -> Option<KeyEvent> {
        if let Some(id) = self.fired(ev, base) {
            return event(id);
        }
        let moved = !self.0.is_empty()
            && pressed(ev, base).is_some_and(|[_, typed]| self.changes().any(|(id, _)| id == original(&typed)));
        (!moved).then(|| ev.clone())
    }
}

/// A changed shortcut goes ahead of what has the keyboard, as its new keys may mean something to a
/// text field or a web page. A place that uses them itself, and the shell in a terminal, keep them.
pub fn first(s: &Molly, ev: &KeyEvent, tx: &Tx) -> bool {
    let Some(id) = s.settings.keys.fired(ev, tx.key_base()) else { return false };
    let shell = !MAC && tx.focused() == Some("terminal-screen") && !ev.mods.shift && !ev.mods.alt;
    !shell
        && (tx.focus_within(crate::browser::COMPOSER_KEY)
            || s.settings.keys.now(id).is_none_or(|now| elsewhere(now).is_empty()))
}

/// What came of the keys pressed for a shortcut, when they didn't become its own.
#[derive(Clone, Debug, PartialEq)]
pub enum Trouble {
    /// They can't be a shortcut's, and why.
    Refused(String),
    /// Another shortcut has them.
    Taken { by: &'static str, chord: String },
}

/// The shortcut in Settings that's waiting for its new keys.
#[derive(Clone, Debug, PartialEq)]
pub struct Changing {
    /// Its row in [`SHORTCUTS`]: two rows can show one shortcut.
    pub row: usize,
    pub id: &'static str,
    /// The modifiers down so far.
    pub held: Mods,
    pub trouble: Option<Trouble>,
}

/// The key of the button that shows a row's keys and changes them.
pub fn button_key(row: usize, id: &str) -> String {
    format!("shortcut-keys-{row}-{id}")
}

pub const SWAP_KEY: &str = "shortcut-swap";

impl Changing {
    pub fn new(row: usize, id: &'static str) -> Self {
        Changing { row, id, held: Mods::default(), trouble: None }
    }

    /// The modifiers held, as this system writes them, while no key has come with them.
    pub fn so_far(&self) -> Option<String> {
        Some(keys::label(&held(self.held))).filter(|keys| !keys.is_empty())
    }
}

/// The name of a shortcut that came with `id`.
pub fn name(id: &str) -> &'static str {
    named(id).map_or("", |sh| sh.name)
}

impl Molly {
    /// Gives every shortcut its original keys.
    pub fn reset_all_keys(&mut self) {
        self.changing_keys = None;
        self.just_now.retain(|now| !matches!(now, JustNow::KeysReset(_)));
        let changed = self.settings.keys.reset_all();
        self.just_now.push(JustNow::KeysReset(changed));
        self.next_focus = Some("shortcuts-undo".into());
        self.say("Every shortcut has its original keys");
    }

    /// The changed keys that were just reset, until one is changed again.
    pub fn keys_before_reset(&self) -> Option<&Keymap> {
        self.just_now
            .iter()
            .find_map(|now| match now {
                JustNow::KeysReset(keys) => Some(keys),
                _ => None,
            })
            .filter(|_| self.settings.keys.is_empty())
    }

    pub fn undo_reset_keys(&mut self) {
        let Some(keys) = self.keys_before_reset().cloned() else { return };
        self.settings.keys = keys;
        self.just_now.retain(|now| !matches!(now, JustNow::KeysReset(_)));
        self.next_focus = Some("shortcuts-reset".into());
        self.say("Your keys are back");
    }

    /// Whether the next keys pressed are for a shortcut to have.
    fn changing_here(&self, tx: &Tx) -> bool {
        self.changing_keys.is_some()
            && self.overlay.is_none()
            && self.route == Route::Settings(SettingsSection::Shortcuts)
            && !tx.window_key().is_some_and(|key| self.detached.contains_key(key))
    }

    /// Before every other shortcut, while one waits for its keys.
    pub fn new_keys(&mut self, ev: &KeyEvent, tx: &mut Tx) -> bool {
        if !self.changing_here(tx) {
            return false;
        }
        let Some(changing) = &mut self.changing_keys else { return false };
        match ev.key {
            Key::Escape => {
                self.keep_keys(tx);
                return true;
            }
            // On to the next control, as ever.
            Key::Tab if !ev.mods.cmd => {
                self.changing_keys = None;
                return false;
            }
            // For the button that swaps them.
            Key::Enter if tx.focused() == Some(SWAP_KEY) => return false,
            Key::Text(ref t) if t == " " && !ev.mods.cmd && tx.focused() == Some(SWAP_KEY) => return false,
            _ => {}
        }
        if tx.key_repeat() {
            return true;
        }
        changing.held = Mods::default();
        let refused = |why: String| Some(Trouble::Refused(why));
        let Some([chord, typed]) = pressed(ev, tx.key_base()) else {
            changing.trouble = refused(format!("Hold {} and press a letter or a symbol", keys::label("⌘")));
            return true;
        };
        // The digit row types symbols without ⇧ on some keyboards.
        let digit = matches!(ev.key, Key::Command(_)) && tx.physical_key().is_some_and(is_digit);
        let refusal = if digit { refusal("⌘1") } else { refusal(&chord).or_else(|| refusal(&typed)) };
        if let Some(why) = refusal {
            changing.trouble = refused(why);
            return true;
        }
        let (row, id) = (changing.row, changing.id);
        let keymap = &self.settings.keys;
        let chord = if keymap.holder(original(&typed)).is_some() { original(&typed).to_owned() } else { chord };
        match keymap.holder(&chord).filter(|&by| by != id) {
            Some(by) => {
                changing.trouble = Some(Trouble::Taken { by, chord });
                tx.focus_when_shown(SWAP_KEY, true);
            }
            None => self.give_keys(row, id, &chord, tx),
        }
        true
    }

    /// Gives a shortcut its new keys, swapping with one that has them.
    pub fn give_keys(&mut self, row: usize, id: &'static str, chord: &str, tx: &mut Tx) {
        self.settings.keys.set(id, chord);
        self.changing_keys = None;
        tx.focus(button_key(row, id), true);
        self.say(format!("{}: {}", name(id), self.settings.keys.label(id)));
    }

    /// Stops waiting; the shortcut keeps the keys it has.
    pub fn keep_keys(&mut self, tx: &mut Tx) {
        if let Some(was) = self.changing_keys.take() {
            tx.focus(button_key(was.row, was.id), true);
        }
    }

    /// The modifiers held changed: the waiting shortcut shows them. Whether one was waiting.
    pub fn held_for_keys(&mut self, mods: Mods, tx: &Tx) -> bool {
        if !self.changing_here(tx) {
            return false;
        }
        let Some(changing) = &mut self.changing_keys else { return false };
        changing.held = mods;
        if mods != Mods::default() && matches!(changing.trouble, Some(Trouble::Refused(_))) {
            changing.trouble = None;
        }
        true
    }
}

fn is_digit(key: PhysicalKeyCode) -> bool {
    use PhysicalKeyCode::*;
    matches!(key, Digit0 | Digit1 | Digit2 | Digit3 | Digit4 | Digit5 | Digit6 | Digit7 | Digit8 | Digit9)
}

#[cfg(test)]
#[path = "keymap_tests.rs"]
mod tests;
