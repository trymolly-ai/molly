//! How a message crosses: two lengths, the message as JSON, then the bytes that go with it, such
//! as a picture. Neither side believes the other's lengths: they're checked before anything is
//! kept, and a message that's too long is read past.

use std::io::{self, ErrorKind, Read, Write};

use serde::{Serialize, de::DeserializeOwned};

/// The longest message without its bytes. A script's answer is the longest there is.
pub const LONGEST_MESSAGE: usize = 2 << 20;
/// The most bytes with one: a whole page's picture on an 8K screen.
pub const MOST_BYTES: usize = 160 << 20;

/// Writes one message. The caller writes from one thread, so two never mix.
pub fn write(to: &mut dyn Write, message: &impl Serialize, bytes: &[u8]) -> io::Result<()> {
    let message = serde_json::to_vec(message)?;
    if message.len() > LONGEST_MESSAGE || bytes.len() > MOST_BYTES {
        return Err(ErrorKind::InvalidInput.into());
    }
    let mut start = Vec::with_capacity(8 + message.len());
    start.extend((message.len() as u32).to_le_bytes());
    start.extend((bytes.len() as u32).to_le_bytes());
    start.extend(message);
    to.write_all(&start)?;
    to.write_all(bytes)?;
    to.flush()
}

/// The next message, or `None` for one that can't be read, which is skipped. An error is the end.
pub fn read<M: DeserializeOwned>(from: &mut dyn Read) -> io::Result<Option<(M, Vec<u8>)>> {
    let mut lengths = [0; 8];
    from.read_exact(&mut lengths)?;
    let [message, bytes] = [&lengths[..4], &lengths[4..]].map(|n| u32::from_le_bytes(n.try_into().unwrap()) as usize);
    let message = part(from, message, LONGEST_MESSAGE)?;
    let bytes = part(from, bytes, MOST_BYTES)?;
    Ok(message.zip(bytes).and_then(|(message, bytes)| Some((serde_json::from_slice(&message).ok()?, bytes))))
}

/// The next `length` bytes. They're kept as they come rather than made room for ahead, so a length
/// alone costs nothing.
fn part(from: &mut dyn Read, length: usize, most: usize) -> io::Result<Option<Vec<u8>>> {
    let mut part = from.take(length as u64);
    if length > most {
        return if io::copy(&mut part, &mut io::sink())? == length as u64 {
            Ok(None)
        } else {
            Err(ErrorKind::UnexpectedEof.into())
        };
    }
    let mut kept = Vec::with_capacity(length.min(1 << 20));
    part.read_to_end(&mut kept)?;
    if kept.len() == length { Ok(Some(kept)) } else { Err(ErrorKind::UnexpectedEof.into()) }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_message_and_its_bytes_arrive_whole() {
        let mut sent = Vec::new();
        write(&mut sent, &"one", b"pixels").unwrap();
        write(&mut sent, &"two", b"").unwrap();
        let mut from = &sent[..];
        assert_eq!(read::<String>(&mut from).unwrap(), Some(("one".into(), b"pixels".to_vec())));
        assert_eq!(read::<String>(&mut from).unwrap(), Some(("two".into(), vec![])));
        assert!(read::<String>(&mut from).is_err());
    }

    #[test]
    fn what_cant_be_read_is_skipped_and_the_next_still_arrives() {
        let mut sent = Vec::new();
        write(&mut sent, &1, b"abc").unwrap();
        let long = LONGEST_MESSAGE + 1;
        sent.extend((long as u32).to_le_bytes());
        sent.extend(0_u32.to_le_bytes());
        sent.resize(sent.len() + long, b'x');
        write(&mut sent, &"good", b"").unwrap();
        let mut from = &sent[..];
        assert_eq!(read::<String>(&mut from).unwrap(), None);
        assert_eq!(read::<String>(&mut from).unwrap(), None);
        assert_eq!(read::<String>(&mut from).unwrap().unwrap().0, "good");
    }

    #[test]
    fn a_length_with_nothing_behind_it_is_the_end() {
        for lengths in [[4_u32, 0], [0, MOST_BYTES as u32], [u32::MAX, u32::MAX]] {
            let sent: Vec<u8> = lengths.iter().flat_map(|n| n.to_le_bytes()).chain([1, 2]).collect();
            assert!(read::<String>(&mut &sent[..]).is_err());
        }
    }
}
