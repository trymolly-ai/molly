//! What the person does in a page: pointer, wheel, keys, text, and searching it.

use std::cell::{Cell, RefCell};

use browser_shared::files::System;
use browser_shared::message::{Button, Edit, Held, Key, KeyName, Pointer, ToMolly};
use browser_shared::one_clipboard;
use cef::*;

use crate::channel::{say, say_with};
use crate::tabs::{self, Tab};
use crate::{keys, pump, text, view};

const SHIFT: u32 = 1 << 1;
const CTRL: u32 = 1 << 2;
const ALT: u32 = 1 << 3;
const LEFT: u32 = 1 << 4;
const MIDDLE: u32 = 1 << 5;
const RIGHT: u32 = 1 << 6;
const META: u32 = 1 << 7;
const ALT_GR: u32 = 1 << 12;
const AGAIN: u32 = 1 << 13;

/// More text than this isn't put in a page or on the clipboard at once. The engine is busy with this
/// much for an eighth of a second, in which every tab waits. A page can take far longer, when the text
/// is in many lines.
const LONGEST_TEXT: usize = 4 << 20;

/// Nowhere in particular: at the caret.
const AT_CARET: Range = Range { from: u32::MAX, to: u32::MAX };

#[derive(Default)]
pub struct Input {
    focused: Cell<bool>,
    /// An input method is putting text together.
    composing: Cell<bool>,
    /// What the wheel moved that's less than Chromium can be told.
    rest: Cell<(f64, f64)>,
    search: RefCell<String>,
    /// A new search only counts. This is the way it still has to go to its first place.
    first: Cell<Option<bool>>,
    found: Cell<(u32, u32)>,
}

fn flags(held: Held) -> u32 {
    [
        (held.shift, SHIFT),
        (held.ctrl, CTRL),
        (held.alt, ALT),
        (held.meta, META),
        (held.left, LEFT),
        (held.middle, MIDDLE),
        (held.right, RIGHT),
    ]
    .iter()
    .filter(|(on, _)| *on)
    .fold(0, |all, (_, flag)| all | flag)
}

pub fn pointer(tab: &Tab, (x, y): (f64, f64), what: Pointer, held: Held) {
    let Some(host) = tab.host() else { return };
    // Which buttons are held goes with every event, or moving with one held selects no text.
    let event = MouseEvent { x: x.round() as i32, y: y.round() as i32, modifiers: flags(held) };
    let click = |button, clicks: u8, up: bool| {
        let button = match button {
            Button::Left => MouseButtonType::LEFT,
            Button::Middle => MouseButtonType::MIDDLE,
            Button::Right => MouseButtonType::RIGHT,
        };
        host.send_mouse_click_event(Some(&event), button, up.into(), clicks.clamp(1, 3).into());
    };
    let covered = tab.asks.covers_page();
    match what {
        Pointer::Move => host.send_mouse_move_event(Some(&event), 0),
        Pointer::Leave => host.send_mouse_move_event(Some(&event), 1),
        Pointer::Down { button, clicks } if !covered => {
            // Chromium opens no menu while another is open.
            tab.asks.refuse_menu(tab);
            tab.popups.pressed();
            click(button, clicks, false);
        }
        // Also under a dialog, or the page goes on as if the button was held.
        Pointer::Up { button, clicks } => click(button, clicks, true),
        Pointer::Wheel { dx, dy } if !covered => {
            let (x, y, rest) = whole_steps((dx, dy), tab.input.rest.get(), wheel_units());
            tab.input.rest.set(rest);
            if (x, y) != (0, 0) {
                host.send_mouse_wheel_event(Some(&event), x, y);
            }
        }
        Pointer::Down { .. } | Pointer::Wheel { .. } => {}
    }
}

/// The wheel's points in Chromium's units, and the points left for the next time. A slow finger on a
/// trackpad moves less than one at a time, and Chromium forgets whatever part of a point the units of
/// one event come to. So these come to whole ones, and a bit more where that fits: exactly one could
/// round to none.
fn whole_steps(moved: (f64, f64), rest: (f64, f64), units: (f64, f64)) -> (i32, i32, (f64, f64)) {
    /// Less than anyone moves, and more than the sums here are off.
    const HAIR: f64 = 1e-6;
    let one = |moved: f64, rest: f64, unit: f64| {
        let moved = if moved.is_finite() { moved.clamp(-1e6, 1e6) } else { 0.0 };
        // Turning around starts from nothing.
        let all = if moved * rest < 0.0 { moved } else { moved + rest };
        let whole = (all.abs() + HAIR).floor();
        let sent = if whole < 1.0 { 0.0 } else { ((whole + 1.0) * unit - HAIR).ceil() - 1.0 };
        let gone = (sent / unit + HAIR).floor();
        ((sent * all.signum()) as i32, all - gone * all.signum())
    };
    let (x, rest_x) = one(moved.0, rest.0, units.0);
    let (y, rest_y) = one(moved.1, rest.1, units.1);
    (x, y, (rest_x, rest_y))
}

#[cfg(not(windows))]
fn wheel_units() -> (f64, f64) {
    (1.0, 1.0)
}

/// Windows counts 120 for a notch, and Chromium turns that into the lines or characters the person
/// set, 100/3 points each. Molly has already done the same, so this undoes it.
#[cfg(windows)]
fn wheel_units() -> (f64, f64) {
    use windows::Win32::UI::WindowsAndMessaging::{
        SPI_GETWHEELSCROLLCHARS, SPI_GETWHEELSCROLLLINES, SYSTEM_PARAMETERS_INFO_UPDATE_FLAGS, SystemParametersInfoW,
    };
    let ask = |what| {
        let mut lines = 3_u32;
        // SAFETY: both settings are one number, written to `lines`.
        let asked = unsafe {
            SystemParametersInfoW(what, 0, Some((&raw mut lines).cast()), SYSTEM_PARAMETERS_INFO_UPDATE_FLAGS(0))
        };
        units_a_point(if asked.is_ok() { lines } else { 3 })
    };
    (ask(SPI_GETWHEELSCROLLCHARS), ask(SPI_GETWHEELSCROLLLINES))
}

/// "A whole page" is a huge number, and none is no answer. Both count as the usual three.
#[cfg(any(windows, test))]
fn units_a_point(lines: u32) -> f64 {
    120.0 / (f64::from(if (1..=100).contains(&lines) { lines } else { 3 }) * 100.0 / 3.0)
}

/// What a key types, or nothing for a chord. Windows and Linux report AltGr as Ctrl and Alt, and macOS
/// types with Alt alone.
fn typed(key: &Key, held: Held, system: System) -> Option<String> {
    let chord = held.meta || (held.ctrl != held.alt && (held.ctrl || system != System::Mac));
    if chord {
        return None;
    }
    match key.key {
        // Without it no form is sent.
        KeyName::Enter => Some("\r".into()),
        KeyName::Space if key.text.is_none() => Some(" ".into()),
        KeyName::Tab | KeyName::Escape | KeyName::Backspace | KeyName::Delete => None,
        _ => key.text.clone().filter(|t| !t.is_empty() && !t.chars().any(char::is_control)),
    }
}

pub fn key(tab: &Tab, key: &Key, down: bool, held: Held) {
    let Some(host) = tab.host() else { return };
    if down && tab.asks.covers_page() {
        return;
    }
    let (code, native) = keys::codes(key.key, System::HERE);
    #[cfg(windows)]
    let native = native | keys::windows_native(code, !down);
    let again = if key.again { AGAIN } else { 0 };
    let plain = keys::character(key.key, System::HERE).encode_utf16(&mut [0; 2])[0];
    let event = KeyEvent {
        type_: if down { KeyEventType::RAWKEYDOWN } else { KeyEventType::KEYUP },
        modifiers: flags(held) | again,
        windows_key_code: code,
        native_key_code: native,
        is_system_key: (cfg!(windows) && held.alt && !held.ctrl).into(),
        character: plain,
        unmodified_character: plain,
        ..Default::default()
    };
    host.send_key_event(Some(&event));
    if down {
        tab.popups.pressed();
    }
    let Some(text) = typed(key, held, System::HERE).filter(|_| down) else { return };
    // Held together they made this character, so to the page they're one key and no chord.
    let modifiers =
        if held.ctrl && held.alt { flags(Held { ctrl: false, alt: false, ..held }) | ALT_GR } else { flags(held) }
            | again;
    for unit in text.encode_utf16() {
        let code = if cfg!(windows) { unit.into() } else { code };
        host.send_key_event(Some(&KeyEvent {
            type_: KeyEventType::CHAR,
            modifiers,
            windows_key_code: code,
            character: unit,
            unmodified_character: unit,
            is_system_key: 0,
            ..event.clone()
        }));
    }
}

pub fn focus(tab: &Tab, focused: bool) {
    tab.input.focused.set(focused);
    if !focused {
        compose(tab, "");
    }
    refocus(tab);
}

/// Only a tab that's shown has the keyboard.
pub fn refocus(tab: &Tab) {
    if let Some(host) = tab.host() {
        host.set_focus((tab.input.focused.get() && tab.view.shown()).into());
    }
}

pub fn edit(tab: &Tab, edit: Edit) {
    if tab.asks.covers_page() {
        return;
    }
    let Some(frame) = tab.browser().and_then(|b| b.focused_frame().or_else(|| b.main_frame())) else { return };
    match edit {
        Edit::Undo => frame.undo(),
        Edit::Redo => frame.redo(),
        Edit::SelectAll => frame.select_all(),
        // Two clipboards would break each other, so then Molly keeps the only one and pastes with
        // `Insert`.
        Edit::Copy if !one_clipboard() => copy_selection(tab),
        Edit::Cut if !one_clipboard() => {
            copy_selection(tab);
            frame.del();
        }
        Edit::Paste | Edit::PastePlain if !one_clipboard() => {}
        Edit::Copy => frame.copy(),
        Edit::Cut => frame.cut(),
        Edit::Paste => frame.paste(),
        Edit::PastePlain => frame.paste_and_match_style(),
    }
}

fn copy_selection(tab: &Tab) {
    let text = text::cut(&tab.view.selection.borrow(), LONGEST_TEXT).to_owned();
    if !text.is_empty() {
        say_with(ToMolly::CopiedText, text.into_bytes());
    }
}

pub fn insert(tab: &Tab, inserted: &str) {
    if tab.asks.covers_page() || inserted.is_empty() {
        return;
    }
    tab.input.composing.set(false);
    let Some(host) = tab.host() else { return };
    host.ime_commit_text(Some(&text::cef(text::cut(inserted, LONGEST_TEXT))), Some(&AT_CARET), 0);
}

pub fn compose(tab: &Tab, composed: &str) {
    let Some(host) = tab.host() else { return };
    if composed.is_empty() {
        // Input methods say it's over again and again, and each time would undo a selection.
        if tab.input.composing.replace(false) {
            host.ime_cancel_composition();
        }
        return;
    }
    if tab.asks.covers_page() {
        return;
    }
    tab.input.composing.set(true);
    let composed = text::cut(composed, LONGEST_TEXT);
    let end = composed.encode_utf16().count() as u32;
    let line = CompositionUnderline { range: Range { from: 0, to: end }, color: 0xff00_0000, ..Default::default() };
    host.ime_set_composition(
        Some(&text::cef(composed)),
        Some(&[line]),
        Some(&AT_CARET),
        Some(&Range { from: end, to: end }),
    );
}

pub fn find(tab: &Tab, words: &str, forward: bool, again: bool) {
    let Some(host) = tab.host() else { return };
    if words.is_empty() {
        return stop_find(tab);
    }
    let same = *tab.input.search.borrow() == words;
    if !same {
        tab.input.found.set((0, 0));
        tab.input.first.set(Some(forward));
    }
    tab.input.search.replace(words.into());
    host.find(Some(&text::cef(words)), forward.into(), 0, (again && same).into());
}

pub fn stop_find(tab: &Tab) {
    tab.input.search.take();
    if let Some(host) = tab.host() {
        host.stop_finding(1);
    }
}

/// What's known of a search after another report. Chromium sends -1 for what it doesn't know yet.
fn found((current, total): (u32, u32), count: i32, active: i32) -> (u32, u32) {
    let total = u32::try_from(count).unwrap_or(total);
    (u32::try_from(active).unwrap_or(current).min(total), total)
}

wrap_find_handler! {
    pub struct Finds { tab: u64 }

    impl FindHandler {
        fn on_find_result(&self, _browser: Option<&mut Browser>, _search: i32, count: i32, _rect: Option<&Rect>, active: i32, last: i32) {
            let Some(tab) = tabs::get(self.tab) else { return };
            if tab.input.search.borrow().is_empty() { return; }
            let (current, total) = found(tab.input.found.get(), count, active);
            tab.input.found.set((current, total));
            if last != 0 && total > 0 && let Some(forward) = tab.input.first.take() && current == 0 {
                let words = tab.input.search.borrow().clone();
                pump::later(move || find(&tab, &words, forward, true));
                return;
            }
            say(ToMolly::Found { tab: self.tab, current, total });
        }
    }
}

wrap_focus_handler! {
    pub struct Focusing { tab: u64 }

    impl FocusHandler {
        fn on_set_focus(&self, _browser: Option<&mut Browser>, source: FocusSource) -> i32 {
            // A page that loads doesn't take the keyboard. The person may be typing elsewhere.
            (source == FocusSource::NAVIGATION && tabs::get(self.tab).is_none_or(|t| !t.input.focused.get())).into()
        }
    }
}

/// So the page's cursor and Molly's are the same.
pub fn cursor(tab: u64, kind: CursorType) {
    if let Some(tab) = tabs::get(tab) {
        view::set_cursor(&tab, kind);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn key(key: KeyName, text: Option<&str>) -> Key {
        Key { key, text: text.map(Into::into), again: false }
    }

    #[test]
    fn a_wheel_moves_as_far_as_molly_says() {
        assert_eq!((units_a_point(u32::MAX), units_a_point(0)), (units_a_point(3), units_a_point(3)));
        // Whatever the person set, and however the points come, Chromium moves by the same.
        for lines in [1, 2, 3, 5, 10, 100] {
            let unit = units_a_point(lines);
            for step in [0.4, 1.0, 25.5, 100.0, -0.7, -33.3] {
                let (mut moved, mut rest) = (0.0, (0.0, 0.0));
                for _ in 0..200 {
                    let (_, y, left) = whole_steps((0.0, step), rest, (unit, unit));
                    // It keeps only the whole points of each.
                    moved += (f64::from(y) / unit + f64::from(y.signum()) * 1e-9).trunc();
                    rest = left;
                }
                // Less than the smallest thing it can be told may be left.
                let left = 200.0 * step - moved;
                assert!(left.abs() < 1.0 + 1.0 / unit && left * step > -1e-3, "{lines} lines, {step}: {left}");
            }
        }
    }

    #[test]
    fn small_moves_add_up_and_turning_around_starts_afresh() {
        let (mut moved, mut rest) = (0, (0.0, 0.0));
        for _ in 0..10 {
            let (_, y, left) = whole_steps((0.0, 0.3), rest, (1.0, 1.0));
            (moved, rest) = (moved + y, left);
        }
        assert_eq!(moved, 3);
        assert_eq!(whole_steps((0.0, -1.0), (0.0, 0.9), (1.0, 1.0)).1, -1);
        assert_eq!(whole_steps((f64::NAN, f64::INFINITY), (0.0, 0.0), (1.0, 1.0)), (0, 0, (0.0, 0.0)));
    }

    #[test]
    fn a_chord_types_nothing_and_alt_gr_does() {
        let held = Held::default();
        let (ctrl, alt, meta) = (Held { ctrl: true, ..held }, Held { alt: true, ..held }, Held { meta: true, ..held });
        let gr = Held { ctrl: true, alt: true, ..held };
        let e = key(KeyName::Char('e'), Some("€"));
        for system in [System::Mac, System::Windows, System::Linux] {
            assert_eq!(typed(&e, held, system).as_deref(), Some("€"));
            assert_eq!(typed(&e, gr, system).as_deref(), Some("€"));
            for chord in [ctrl, meta] {
                assert_eq!(typed(&e, chord, system), None);
            }
        }
        assert_eq!(typed(&e, alt, System::Mac).as_deref(), Some("€"));
        assert_eq!(typed(&e, alt, System::Windows), None);
    }

    #[test]
    fn enter_sends_a_form_and_tab_types_nothing() {
        let held = Held::default();
        assert_eq!(typed(&key(KeyName::Enter, None), held, System::HERE).as_deref(), Some("\r"));
        assert_eq!(typed(&key(KeyName::Space, None), held, System::HERE).as_deref(), Some(" "));
        assert_eq!(typed(&key(KeyName::Tab, Some("\t")), held, System::HERE), None);
        assert_eq!(typed(&key(KeyName::Char('x'), None), held, System::HERE), None);
        assert_eq!("😀".encode_utf16().count(), 2);
    }

    #[test]
    fn a_search_keeps_what_it_knows() {
        assert_eq!(found((0, 0), 3, 0), (0, 3));
        assert_eq!(found((2, 3), -1, -1), (2, 3));
        assert_eq!(found((2, 3), 0, 0), (0, 0));
    }
}
