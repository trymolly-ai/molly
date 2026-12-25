//! The letters of an HTML file, whatever encoding it's written in.

use encoding_rs::{Encoding, REPLACEMENT, UTF_8, UTF_16BE, UTF_16LE, WINDOWS_1252};

use crate::design::source;

/// The page in a file's `bytes`, read in the encoding it's written in as a browser would. It's kept
/// as UTF-8, so that is what it says of itself from then on.
pub(super) fn page(bytes: &[u8]) -> String {
    let marked = Encoding::for_bom(bytes).map(|(encoding, _)| encoding);
    let wide = || match bytes {
        [b'<', 0, ..] => Some(UTF_16LE),
        [0, b'<', ..] => Some(UTF_16BE),
        _ => None,
    };
    let Some(encoding) = marked.or_else(wide).or_else(|| other_encoding(bytes)) else {
        return String::from_utf8_lossy(bytes).into_owned();
    };
    let mut page = encoding.decode(bytes).0.into_owned();
    for (at, new, _) in source::encodings(&page).into_iter().rev() {
        page.replace_range(at, new);
    }
    page
}

/// What `bytes` are written in when that isn't UTF-8: what the page says, or what a browser takes
/// one to be that doesn't say.
fn other_encoding(bytes: &[u8]) -> Option<&'static Encoding> {
    if std::str::from_utf8(bytes).is_ok() {
        return None;
    }
    let page = String::from_utf8_lossy(bytes);
    let said = source::encodings(&page).first().and_then(|(_, _, name)| Encoding::for_label(name.as_bytes()));
    // A page that can be read this far isn't UTF-16, whatever it says, and a browser shows nothing
    // at all of one in the few encodings it refuses.
    match said.filter(|said| ![UTF_16LE, UTF_16BE, REPLACEMENT].contains(said)) {
        Some(said) => Some(said).filter(|said| *said != UTF_8),
        // UTF-8 with a little of it damaged still has more letters whole than not.
        None => {
            let (broken, whole): (Vec<char>, Vec<char>) =
                page.chars().filter(|c| !c.is_ascii()).partition(|c| *c == char::REPLACEMENT_CHARACTER);
            (broken.len() >= whole.len()).then_some(WINDOWS_1252)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_page_is_read_in_the_encoding_its_file_has() {
        let say = |meta: &str| format!("<html><head>{meta}</head><body>Café “Привет”</body></html>");
        let wide = |page: &str, bytes: fn(u16) -> [u8; 2]| page.encode_utf16().flat_map(bytes).collect::<Vec<u8>>();
        let (old, new) = (say("<meta charset=utf-16>"), say("<meta charset=utf-8>"));
        for bytes in [
            wide(&format!("\u{feff}{old}"), u16::to_le_bytes),
            wide(&format!("\u{feff}{old}"), u16::to_be_bytes),
            wide(&old, u16::to_le_bytes),
            wide(&old, u16::to_be_bytes),
            new.clone().into_bytes(),
        ] {
            assert_eq!(page(&bytes), new);
        }
        // What the page says of itself, either way of saying it.
        assert_eq!(
            page(b"<meta charset=\"windows-1251\"><p>\xcf\xf0\xe8\xe2\xe5\xf2</p>"),
            "<meta charset=\"utf-8\"><p>Привет</p>"
        );
        assert_eq!(
            page(b"<meta http-equiv=Content-Type content='text/html; charset=Shift_JIS'><p>\x92\xaa</p>"),
            "<meta http-equiv=Content-Type content='text/html; charset=utf-8'><p>潮</p>"
        );
        // It can't be UTF-16 and say so in single letters.
        assert_eq!(page(b"<meta charset=utf-16><p>Caf\xe9</p>"), "<meta charset=utf-8><p>Café</p>");
        // Its words are kept when a browser would refuse the encoding.
        assert_eq!(page(b"<meta charset=iso-2022-kr><p>Caf\xe9</p>"), "<meta charset=utf-8><p>Café</p>");
        // One that doesn't say is what a browser takes it for, or UTF-8 when most of it is.
        assert_eq!(page(b"<p>Caf\xe9 \x93x\x94</p>"), "<p>Café “x”</p>");
        assert_eq!(page("<p>Café, thé</p>".as_bytes()), "<p>Café, thé</p>");
        assert_eq!(page(&["<p>Café, thé".as_bytes(), &b"\xff</p>"[..]].concat()), "<p>Café, thé\u{fffd}</p>");
    }
}
