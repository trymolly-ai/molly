//! What an address can't hold as it is, written as `%20` and the like, and read back.

use std::fmt::Write;

/// `text` for an address: letters, digits, `-._~` and what's in `keep` stay as they are.
pub(crate) fn encode(text: &str, keep: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for c in text.chars() {
        if c.is_ascii_alphanumeric() || "-._~".contains(c) || keep.contains(c) {
            out.push(c);
        } else {
            for byte in c.encode_utf8(&mut [0; 4]).bytes() {
                let _ = write!(out, "%{byte:02X}");
            }
        }
    }
    out
}

/// `text` with its escapes read. One that's cut short or isn't hex stays as written, and so does
/// the whole of `text` when what comes out isn't words.
pub(crate) fn decode(text: &str) -> String {
    let mut parts = text.split('%');
    let mut out = parts.next().unwrap_or_default().as_bytes().to_vec();
    for part in parts {
        let escape = part.get(..2).filter(|hex| hex.bytes().all(|b| b.is_ascii_hexdigit()));
        match escape.and_then(|hex| u8::from_str_radix(hex, 16).ok()) {
            Some(byte) => {
                out.push(byte);
                out.extend_from_slice(&part.as_bytes()[2..]);
            }
            None => {
                out.push(b'%');
                out.extend_from_slice(part.as_bytes());
            }
        }
    }
    String::from_utf8(out).unwrap_or_else(|_| text.to_owned())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn whats_written_for_an_address_reads_back() {
        assert_eq!(encode("/home/me/My Project/a#1.rs", "/"), "/home/me/My%20Project/a%231.rs");
        assert_eq!(encode("/tmp/é", "/"), "/tmp/%C3%A9");
        assert_eq!(encode("Molly 0.2.0\n**a&b=c**", ""), "Molly%200.2.0%0A%2A%2Aa%26b%3Dc%2A%2A");
        for text in ["", "a b/c?d#e%f+g", "100% é 漢字 🫖"] {
            assert_eq!(decode(&encode(text, "")), text);
        }
    }

    #[test]
    fn a_broken_escape_stays_as_written() {
        for text in ["%", "50%", "%4", "%zz", "%+1", "%é", "a%2", "%FF"] {
            assert_eq!(decode(text), text);
        }
        assert_eq!(decode("%%41%"), "%A%");
        assert_eq!(decode("%c3%A9%20"), "é ");
    }
}
