//! Reading the agents' chat files: one JSON record a line, some of them many megabytes long.

use std::fs::File;
use std::io::{self, BufRead, BufReader, Read, Seek, SeekFrom};
use std::path::Path;

/// The longest record that's read. Longer ones hold pictures or whole files, and are passed over.
const LONGEST: usize = 32 << 20;

pub struct Lines {
    from: Box<dyn BufRead>,
    /// How far into the file a record may start, in bytes left.
    left: u64,
    line: Vec<u8>,
}

impl Lines {
    /// Opens a chat file for reading only. Codex packs its older ones (`.zst`).
    pub fn open(path: &Path) -> io::Result<Lines> {
        let file = File::open(path)?;
        let from: Box<dyn BufRead> = if path.extension().is_some_and(|e| e == "zst") {
            Box::new(BufReader::new(zstd::Decoder::new(file)?))
        } else {
            Box::new(BufReader::with_capacity(64 << 10, file))
        };
        Ok(Lines { from, left: u64::MAX, line: Vec::new() })
    }

    /// Stops at the first record that starts after `bytes` of the file.
    pub fn up_to(mut self, bytes: u64) -> Lines {
        self.left = bytes;
        self
    }

    /// The next record. `None` at the end, or where the file can't be read any further: what came
    /// before still counts.
    pub fn next(&mut self) -> Option<&[u8]> {
        while self.left > 0 {
            self.line.clear();
            let mut long = false;
            let mut any = false;
            loop {
                let Ok(chunk) = self.from.fill_buf() else { return None };
                if chunk.is_empty() {
                    break;
                }
                any = true;
                let end = memchr::memchr(b'\n', chunk);
                let part = &chunk[..end.unwrap_or(chunk.len())];
                long |= self.line.len() + part.len() > LONGEST;
                if !long {
                    self.line.extend_from_slice(part);
                }
                let used = end.map_or(chunk.len(), |n| n + 1);
                self.from.consume(used);
                self.left = self.left.saturating_sub(used as u64);
                if end.is_some() {
                    break;
                }
            }
            if !any {
                return None;
            }
            if !long && !self.line.trim_ascii().is_empty() {
                mend(&mut self.line);
                return Some(self.line.trim_ascii());
            }
        }
        None
    }
}

/// The whole records in the last `bytes` of a file, oldest first.
pub fn tail(path: &Path, bytes: u64) -> io::Result<Vec<u8>> {
    let mut file = File::open(path)?;
    let len = file.metadata()?.len();
    file.seek(SeekFrom::Start(len.saturating_sub(bytes)))?;
    let mut out = Vec::new();
    file.take(bytes).read_to_end(&mut out)?;
    if len > bytes {
        let first = memchr::memchr(b'\n', &out).map_or(out.len(), |n| n + 1);
        out.drain(..first);
    }
    mend(&mut out);
    Ok(out)
}

/// What a line holds. A record that was cut off can have the next one right after it: then that one.
pub fn parse<'a, T: serde::Deserialize<'a>>(line: &'a [u8]) -> Option<T> {
    if let Ok(whole) = serde_json::from_slice(line) {
        return Some(whole);
    }
    // How the agents' records begin. Parts of one can begin the same way, but don't end the line.
    let mut starts: Vec<usize> = [&b"{\"parentUuid\":"[..], b"{\"type\":", b"{\"timestamp\":"]
        .iter()
        .flat_map(|start| memchr::memmem::find_iter(line, start).take(64))
        .filter(|&at| at > 0)
        .collect();
    starts.sort_unstable();
    starts.into_iter().find_map(|at| serde_json::from_slice(&line[at..]).ok())
}

/// Puts a replacement mark in place of damaged characters, so they don't cost the record they're
/// in: bytes that aren't UTF-8, and halves of a pair (`\ud83d` alone), which JSON can write but
/// text can't hold.
fn mend(line: &mut Vec<u8>) {
    if std::str::from_utf8(line).is_err() {
        *line = String::from_utf8_lossy(line).into_owned().into_bytes();
    }
    // Few lines have any.
    if memchr::memmem::find(line, b"\\ud").is_none() && memchr::memmem::find(line, b"\\uD").is_none() {
        return;
    }
    let unit = |line: &[u8], at: usize| {
        let hex = line.get(at..at + 6)?.strip_prefix(b"\\u")?;
        u16::from_str_radix(std::str::from_utf8(hex).ok()?, 16).ok()
    };
    let mut at = 0;
    while let Some(next) = line.get(at..).and_then(|rest| memchr::memchr(b'\\', rest)) {
        at += next;
        at += match unit(line, at) {
            Some(0xd800..=0xdbff) if matches!(unit(line, at + 6), Some(0xdc00..=0xdfff)) => 12,
            Some(0xd800..=0xdfff) => {
                line[at + 2..at + 6].copy_from_slice(b"fffd");
                6
            }
            // Whatever is escaped here, a second backslash too, starts nothing itself.
            _ => 2,
        };
    }
}

/// The start of `s`, at most `most` bytes of it.
pub fn clip(mut s: String, most: usize) -> String {
    if s.len() > most {
        s.truncate(s.floor_char_boundary(most));
        s.push_str("\n…");
    }
    s
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn records_are_read_whole_and_only_as_far_as_asked() {
        let dir = std::env::temp_dir().join(format!("molly-lines-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("a.jsonl");
        let long = "x".repeat(LONGEST + 1);
        std::fs::write(&path, format!("one\n\n{long}\ntwo\r\nhalf")).unwrap();
        let all = |mut lines: Lines| {
            let mut out = Vec::new();
            while let Some(l) = lines.next() {
                out.push(String::from_utf8(l.to_vec()).unwrap());
            }
            out
        };
        assert_eq!(
            all(Lines::open(&path).unwrap()),
            ["one", "two", "half"],
            "a record too long to be words is passed over"
        );
        assert_eq!(all(Lines::open(&path).unwrap().up_to(4)), ["one"]);
        assert_eq!(all(Lines::open(&path).unwrap().up_to(2)), ["one"], "a record that was started is read whole");
        assert_eq!(tail(&path, 9).unwrap(), b"half", "never half a record");
        let packed = dir.join("a.jsonl.zst");
        std::fs::write(&packed, zstd::encode_all(&b"one\ntwo\n"[..], 0).unwrap()).unwrap();
        assert_eq!(all(Lines::open(&packed).unwrap()), ["one", "two"]);
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn only_damaged_characters_are_replaced() {
        let mended = |line: &[u8]| {
            let mut line = line.to_vec();
            mend(&mut line);
            String::from_utf8(line).unwrap()
        };
        let whole = r"\ud83d\ude00 \u00e9 \\ud83d 你好";
        assert_eq!(mended(whole.as_bytes()), whole);
        assert_eq!(mended(br"\\\ud83d \uDE00 \ud83d\ud83d\ude00 \ud8"), r"\\\ufffd \ufffd \ufffd\ud83d\ude00 \ud8");
        assert_eq!(mended(b"caf\xe9"), "caf\u{fffd}");
    }
}
