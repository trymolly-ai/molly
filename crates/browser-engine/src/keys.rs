//! Which numbers a key has. Pages read them back as `code` and `keyCode`.

use browser_shared::files::System;
use browser_shared::message::KeyName;

/// Windows' number of the key, which Chromium uses on every system, and the system's own. Zeros when
/// the character has no key of its own: its code would be that of another key, as `(` is Down's.
pub fn codes(key: KeyName, system: System) -> (i32, i32) {
    let Some((windows, mac, linux)) = row(key) else { return (0, 0) };
    (
        windows,
        match system {
            System::Mac => mac,
            System::Linux => linux,
            System::Windows => 0,
        },
    )
}

/// The character that goes with a key, whether it types it or not. macOS has one for every key, and
/// Chromium takes a key without one for Shift or another that's only held.
pub fn character(key: KeyName, system: System) -> char {
    match key {
        KeyName::Char(c) => c.to_lowercase().next().unwrap_or(c),
        KeyName::Enter => '\r',
        KeyName::Space => ' ',
        _ if system != System::Mac => '\0',
        KeyName::Backspace => '\u{7f}',
        KeyName::Tab => '\t',
        KeyName::Escape => '\u{1b}',
        KeyName::Up => '\u{f700}',
        KeyName::Down => '\u{f701}',
        KeyName::Left => '\u{f702}',
        KeyName::Right => '\u{f703}',
        KeyName::Delete => '\u{f728}',
        KeyName::Home => '\u{f729}',
        KeyName::End => '\u{f72b}',
        KeyName::PageUp => '\u{f72c}',
        KeyName::PageDown => '\u{f72d}',
        // F1 is U+F704 and the others follow.
        KeyName::F(n) => char::from_u32(0xf703 + u32::from(n)).unwrap_or('\0'),
    }
}

/// By the place on a US keyboard: Windows' virtual key, macOS' virtual key, and Linux' key code
/// plus eight, as X11 counts.
fn row(key: KeyName) -> Option<(i32, i32, i32)> {
    const LETTERS: [(&str, i32, [i32; 10]); 3] = [
        ("qwertyuiop", 24, [12, 13, 14, 15, 17, 16, 32, 34, 31, 35]),
        ("asdfghjkl", 38, [0, 1, 2, 3, 5, 4, 38, 40, 37, 0]),
        ("zxcvbnm", 52, [6, 7, 8, 9, 11, 45, 46, 0, 0, 0]),
    ];
    const F_MAC: [i32; 12] = [122, 120, 99, 118, 96, 97, 98, 100, 101, 109, 103, 111];
    Some(match key {
        KeyName::Enter => (0x0d, 36, 36),
        KeyName::Backspace => (0x08, 51, 22),
        KeyName::Delete => (0x2e, 117, 119),
        KeyName::Tab => (0x09, 48, 23),
        KeyName::Escape => (0x1b, 53, 9),
        KeyName::Space | KeyName::Char(' ') => (0x20, 49, 65),
        KeyName::Left => (0x25, 123, 113),
        KeyName::Up => (0x26, 126, 111),
        KeyName::Right => (0x27, 124, 114),
        KeyName::Down => (0x28, 125, 116),
        KeyName::Home => (0x24, 115, 110),
        KeyName::End => (0x23, 119, 115),
        KeyName::PageUp => (0x21, 116, 112),
        KeyName::PageDown => (0x22, 121, 117),
        KeyName::F(n @ 1..=12) => {
            (0x6f + i32::from(n), F_MAC[usize::from(n) - 1], if n < 11 { 66 + i32::from(n) } else { 84 + i32::from(n) })
        }
        KeyName::F(_) => return None,
        KeyName::Char(c) => {
            let c = c.to_ascii_lowercase();
            for (letters, linux, mac) in LETTERS {
                if let Some(at) = letters.find(c) {
                    return Some((c.to_ascii_uppercase() as i32, mac[at], linux + at as i32));
                }
            }
            match c {
                '1'..='9' => (
                    c as i32,
                    [18, 19, 20, 21, 23, 22, 26, 28, 25][c as usize - '1' as usize],
                    c as i32 - '1' as i32 + 10,
                ),
                '0' => (0x30, 29, 19),
                '-' => (0xbd, 27, 20),
                '=' => (0xbb, 24, 21),
                '[' => (0xdb, 33, 34),
                ']' => (0xdd, 30, 35),
                '\\' => (0xdc, 42, 51),
                ';' => (0xba, 41, 47),
                '\'' => (0xde, 39, 48),
                '`' => (0xc0, 50, 49),
                ',' => (0xbc, 43, 59),
                '.' => (0xbe, 47, 60),
                '/' => (0xbf, 44, 61),
                _ => return None,
            }
        }
    })
}

/// What Windows sends along with a key: once, where the key is, and whether it's one of those that
/// came later, such as the arrows.
#[cfg(windows)]
pub fn windows_native(key: i32, up: bool) -> i32 {
    use windows::Win32::UI::Input::KeyboardAndMouse::{MAPVK_VK_TO_VSC_EX, MapVirtualKeyW};
    // SAFETY: it only looks in the keyboard's table.
    let scan = unsafe { MapVirtualKeyW(key as u32, MAPVK_VK_TO_VSC_EX) };
    let later = scan & 0xff00 != 0 || matches!(key, 0x21..=0x28 | 0x2e);
    let let_go = if up { 0b11 << 30 } else { 0 };
    (1 | (scan & 0xff) << 16 | u32::from(later) << 24 | let_go) as i32
}

#[cfg(test)]
mod tests {
    use super::*;
    use KeyName::*;

    #[test]
    fn keys_have_the_numbers_pages_expect() {
        for (key, windows, mac, linux) in [
            (Enter, 0x0d, 36, 36),
            (Left, 0x25, 123, 113),
            (Down, 0x28, 125, 116),
            (PageDown, 0x22, 121, 117),
            (F(1), 0x70, 122, 67),
            (F(10), 0x79, 109, 76),
            (F(11), 0x7a, 103, 95),
            (F(12), 0x7b, 111, 96),
            (Char('q'), 0x51, 12, 24),
            (Char('P'), 0x50, 35, 33),
            (Char('a'), 0x41, 0, 38),
            (Char('l'), 0x4c, 37, 46),
            (Char('m'), 0x4d, 46, 58),
            (Char('1'), 0x31, 18, 10),
            (Char('9'), 0x39, 25, 18),
            (Char('0'), 0x30, 29, 19),
            (Char('/'), 0xbf, 44, 61),
            (Space, 0x20, 49, 65),
        ] {
            assert_eq!(codes(key, System::Mac), (windows, mac), "{key:?}");
            assert_eq!(codes(key, System::Linux), (windows, linux), "{key:?}");
        }
    }

    #[test]
    fn every_key_of_a_mac_has_a_character() {
        for key in
            [Enter, Tab, Escape, Backspace, Delete, Space, Left, Right, Up, Down, Home, End, PageUp, PageDown, F(1)]
        {
            assert_ne!(character(key, System::Mac), '\0', "{key:?}");
        }
        assert_eq!((character(F(1), System::Mac), character(F(12), System::Mac)), ('\u{f704}', '\u{f70f}'));
        assert_eq!((character(Left, System::Linux), character(Char('A'), System::Windows)), ('\0', 'a'));
    }

    #[test]
    fn a_character_without_a_key_isnt_another_key() {
        for c in ['(', '&', 'é', '%', '😀'] {
            assert_eq!(codes(Char(c), System::Linux), (0, 0), "{c}");
        }
        assert_eq!(codes(F(13), System::Mac), (0, 0));
    }
}
