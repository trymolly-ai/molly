//! Text between Rust and CEF, and what's cleaned out of a page's words before Molly shows them.

use cef::{CefString, CefStringUserfree};

pub fn cef(text: &str) -> CefString {
    CefString::from(text)
}

/// What a callback was given.
pub fn given(text: Option<&CefString>) -> String {
    text.map(ToString::to_string).unwrap_or_default()
}

/// What a getter answered.
pub fn owned(text: CefStringUserfree) -> String {
    CefString::from(&text).to_string()
}

/// At most `most` characters of a page's words, without what can turn them around or hide in them:
/// "exe" could read as "pdf".
pub fn shown(text: &str, most: usize) -> String {
    text.chars().filter(|c| !hides(*c) && (!c.is_control() || matches!(c, '\n' | '\t'))).take(most).collect()
}

/// The same on one line.
pub fn line(text: &str, most: usize) -> String {
    shown(text, most).replace(['\n', '\t'], " ")
}

fn hides(c: char) -> bool {
    matches!(c, '\u{61c}' | '\u{200e}' | '\u{200f}' | '\u{202a}'..='\u{202e}' | '\u{2066}'..='\u{2069}' | '\u{feff}')
}

/// The start of `text` that fits in `most` bytes, cut between characters.
pub fn cut(text: &str, most: usize) -> &str {
    &text[..text.floor_char_boundary(most)]
}

/// 128 random bits as text, which nobody can guess.
pub fn random() -> std::io::Result<String> {
    let mut bytes = [0; 16];
    getrandom::fill(&mut bytes).map_err(std::io::Error::other)?;
    Ok(bytes.iter().map(|b| format!("{b:02x}")).collect())
}

/// Bytes as part of an address. Only what means itself everywhere stays as it is.
pub fn encoded(segment: &str) -> String {
    segment.bytes().fold(String::new(), |mut to, b| {
        match b {
            b if b.is_ascii_alphanumeric() || b"-_.!~*'()".contains(&b) => to.push(b as char),
            b => to.push_str(&format!("%{b:02X}")),
        }
        to
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_pages_words_cant_turn_around_or_hide() {
        assert_eq!(shown("a\u{202e}fdp.exe\u{0}\u{9b}\u{feff}\nb\tc", 100), "afdp.exe\nb\tc");
        assert_eq!(shown("ééé", 2), "éé");
        assert_eq!(line("a\nb", 9), "a b");
    }

    #[test]
    fn text_is_cut_between_characters() {
        assert_eq!(cut("aé", 2), "a");
        assert_eq!(cut("aé", 3), "aé");
        assert_eq!(cut("", 3), "");
    }

    #[test]
    fn a_name_becomes_part_of_an_address() {
        assert_eq!(encoded("a b&é#.html"), "a%20b%26%C3%A9%23.html");
        assert_eq!(random().unwrap().len(), 32);
        assert_ne!(random().unwrap(), random().unwrap());
    }
}
