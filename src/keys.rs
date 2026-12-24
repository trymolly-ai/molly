//! Shortcut labels for this desktop. Shortcuts are written once with the Mac's glyphs (`⇧⌘B`);
//! on Windows and Linux they read the way those desktops write them (`Ctrl+Shift+B`). The
//! terminal keeps plain Ctrl for the shell there, so its own shortcuts add Shift, as GNOME
//! Terminal and Konsole do.

const MAC: bool = cfg!(target_os = "macos");

pub(crate) fn command_enter_label() -> &'static str {
    if MAC { "⌘ + Enter" } else { "Ctrl + Enter" }
}

pub(crate) fn shift_command_enter_label() -> &'static str {
    if MAC { "⇧ + ⌘ + Enter" } else { "Ctrl + Shift + Enter" }
}

pub(crate) fn is_command_enter(event: &rune::KeyEvent) -> bool {
    !event.mods.shift && is_any_command_enter(event)
}

pub(crate) fn is_shift_command_enter(event: &rune::KeyEvent) -> bool {
    event.mods.shift && is_any_command_enter(event)
}

fn is_any_command_enter(event: &rune::KeyEvent) -> bool {
    event.key == rune::Key::Enter && !event.mods.alt
        // Off the Mac, Rune reports Ctrl as both.
        && if MAC { event.mods.cmd && !event.mods.ctrl } else { event.mods.ctrl && !event.mods.logo }
}

/// One shortcut as this desktop writes it, or `None` for a Mac-only chord (⌃ beside ⌘, which
/// is just Ctrl elsewhere).
fn written(chord: &str, terminal: bool) -> Option<String> {
    if MAC {
        return Some(chord.to_owned());
    }
    let (mut ctrl, mut alt, mut shift, mut both) = (false, false, false, 0);
    let mut rest = String::new();
    for c in chord.chars() {
        match c {
            '⌘' | '⌃' => {
                both += 1;
                ctrl = true;
            }
            '⌥' => alt = true,
            '⇧' => shift = true,
            c => rest.push(c),
        }
    }
    if both > 1 {
        return None;
    }
    // Copy, paste, new tab and the rest take Shift inside the terminal; a ⌘-click doesn't.
    if terminal && ctrl && !rest.starts_with('-') {
        shift = true;
    }
    // What the pointer does with them held, not the minus key.
    let rest = match rest.strip_prefix('-') {
        Some(act) if !act.is_empty() => act.to_owned(),
        _ => rest,
    };
    let mut parts: Vec<&str> = Vec::new();
    if ctrl {
        parts.push("Ctrl");
    }
    if alt {
        parts.push("Alt");
    }
    if shift {
        parts.push("Shift");
    }
    let mods = parts.join("+");
    Some(match (mods.is_empty(), rest.is_empty()) {
        (true, _) => rest,
        (false, true) => mods,
        (false, false) => format!("{mods}+{rest}"),
    })
}

/// A shortcut written in a sentence or beside a menu item: `⇧⌘G` here, `Ctrl+Shift+G` elsewhere.
pub fn label(chord: &str) -> String {
    written(chord, false).unwrap_or_default()
}

/// A tooltip's keycaps, each modifier and the key its own cap.
pub fn caps(keys: &[&str]) -> Vec<String> {
    if MAC {
        return keys.iter().map(|k| (*k).to_owned()).collect();
    }
    let chord: String = keys.concat();
    let Some(text) = written(&chord, false) else { return Vec::new() };
    text.split('+').map(str::to_owned).collect()
}

/// A tooltip's keycaps for one of the terminal's own shortcuts (Shift added off macOS).
pub fn terminal_caps(keys: &[&str]) -> Vec<String> {
    if MAC {
        return caps(keys);
    }
    written(&keys.concat(), true).map(|t| t.split('+').map(str::to_owned).collect()).unwrap_or_default()
}

/// A shortcut table's alternatives, one cap each, as this desktop writes them; `terminal` for
/// the terminal's own shortcuts.
pub fn table(keys: &[&str], terminal: bool) -> Vec<String> {
    keys.iter().filter_map(|k| written(k, terminal)).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn command_enter_is_the_key_as_a_window_reports_it() {
        use rune::{Key, KeyEvent, Mods};
        let held = Mods { cmd: true, ctrl: !MAC, logo: MAC, ..Mods::default() };
        let enter = |mods| KeyEvent { key: Key::Enter, mods };
        assert!(is_command_enter(&enter(held)) && !is_shift_command_enter(&enter(held)));
        let shifted = Mods { shift: true, ..held };
        assert!(is_shift_command_enter(&enter(shifted)) && !is_command_enter(&enter(shifted)));
        assert!(!is_command_enter(&enter(Mods::default())));
        assert!(!is_command_enter(&enter(Mods { alt: true, ..held })));
    }

    #[test]
    fn shortcuts_read_as_this_desktop_writes_them() {
        if MAC {
            assert_eq!(label("⇧⌘G"), "⇧⌘G");
            assert_eq!(caps(&["⌥", "⌘", "I"]), ["⌥", "⌘", "I"]);
            assert_eq!(table(&["⇧⌘B", "⌃⌘S"], false), ["⇧⌘B", "⌃⌘S"]);
            return;
        }
        assert_eq!(label("⇧⌘G"), "Ctrl+Shift+G");
        assert_eq!(label("⌥⌘I"), "Ctrl+Alt+I");
        assert_eq!(label("⌘,"), "Ctrl+,");
        assert_eq!(caps(&["⌥", "⌘", "I"]), ["Ctrl", "Alt", "I"]);
        assert_eq!(table(&["⇧⌘B", "⌃⌘S"], false), ["Ctrl+Shift+B"], "a Mac-only chord drops out");
        assert_eq!(table(&["⌘T"], true), ["Ctrl+Shift+T"], "the terminal keeps plain Ctrl for the shell");
        assert_eq!(table(&["⌘-click"], true), ["Ctrl+click"]);
        assert_eq!(table(&["⌥-drag"], false), ["Alt+drag"]);
        assert_eq!(table(&["Esc", "⇧Enter"], false), ["Esc", "Shift+Enter"]);
    }
}
