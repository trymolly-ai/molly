//! A letter as a key by itself, for shortcuts without ⌘.

use rune::{PhysicalKeyCode, Tx};

/// The letter a key stands for, whatever it `typed`: `j` with Caps Lock on, and where another
/// script's letter is on the key with a J on it (`о` in Russian). Anything else is as typed.
pub fn letter(typed: &str, tx: &Tx) -> String {
    let mut chars = typed.chars();
    let one = chars.next().filter(|c| c.is_alphabetic() && chars.next().is_none());
    match one {
        // Latin letters with a mark (`é`, `ł`) are letters of their own.
        Some(c) if c >= '\u{370}' => tx.physical_key().and_then(at).map_or_else(|| typed.to_owned(), String::from),
        Some(_) => typed.to_lowercase(),
        None => typed.to_owned(),
    }
}

/// The letter on `key` of a US keyboard.
fn at(key: PhysicalKeyCode) -> Option<char> {
    use PhysicalKeyCode::*;
    const LETTERS: [PhysicalKeyCode; 26] = [
        KeyA, KeyB, KeyC, KeyD, KeyE, KeyF, KeyG, KeyH, KeyI, KeyJ, KeyK, KeyL, KeyM,
        KeyN, KeyO, KeyP, KeyQ, KeyR, KeyS, KeyT, KeyU, KeyV, KeyW, KeyX, KeyY, KeyZ,
    ];
    LETTERS.iter().position(|&k| k == key).map(|n| char::from(b'a' + n as u8))
}
