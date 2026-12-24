//! Unpacks a `.tar.zst` as it arrives, into one folder and nowhere else.
//!
//! It takes only what Molly's own archives hold: files and folders, inside one top folder, under
//! names every system can write. Links, devices and the extensions that rename an entry are
//! refused, so there's nothing in an archive that could point outside.

use std::collections::HashMap;
use std::fs::{self, File, OpenOptions};
use std::io::{self, ErrorKind, Read, Write};
use std::path::{Path, PathBuf};

use tar::{Archive, EntryType};

/// How far back compressed data may refer, as a power of two: 8 MB of memory.
const WINDOW: u32 = 23;
/// A file is read and written this much at a time.
const PIECE: usize = 1 << 20;

/// The most an archive may hold, so a small download can't fill the disk.
pub struct Limits {
    pub entries: usize,
    pub file: u64,
    pub total: u64,
}

impl Default for Limits {
    fn default() -> Self {
        Self { entries: 1 << 15, file: 1 << 30, total: 2 << 30 }
    }
}

#[derive(Debug)]
pub enum Error {
    /// It's damaged, cut short or holds something it may not.
    Archive(String),
    /// The disk refused.
    Disk(io::Error),
    /// The computer had no memory left for it.
    Memory,
}

/// Follows an unpacking.
pub trait Watch {
    /// Before each write. An error here counts as the disk's.
    fn writing(&mut self) -> io::Result<()> { Ok(()) }
    /// This file is whole and closed.
    fn finished(&mut self, _file: &Path) {}
}

/// Unpacks `archive` into `into`, which is empty and the caller's. Everything in it has to be
/// inside a folder named `top`. After an error, what was written so far is still there.
pub fn unpack(archive: impl Read, into: &Path, top: &str, limits: &Limits, watch: &mut dyn Watch) -> Result<(), Error> {
    let mut piece = Vec::new();
    piece.try_reserve_exact(PIECE).map_err(|_| Error::Memory)?;
    piece.resize(PIECE, 0);
    let mut stream = zstd::Decoder::new(archive).map_err(unread)?;
    stream.window_log_max(WINDOW).map_err(unread)?;
    let mut archive = Archive::new(stream);
    let mut tree = Tree { into, top, known: HashMap::new() };
    let mut left = limits.total;
    // Raw: extension entries come as themselves instead of being applied, and are refused below.
    for (n, entry) in archive.entries().map_err(unread)?.raw(true).enumerate() {
        let mut entry = entry.map_err(unread)?;
        if n >= limits.entries { return Err(refused("too many files")); }
        let header = entry.header();
        if header.as_ustar().is_none() { return Err(refused("another kind of tar")); }
        let name = String::from_utf8(header.path_bytes().into_owned()).map_err(|_| refused("a name that isn't text"))?;
        let size = entry.size();
        match header.entry_type() {
            EntryType::Directory if size == 0 => tree.folder(name.strip_suffix('/').unwrap_or(&name))?,
            EntryType::Regular => {
                if size > limits.file || size > left { return Err(refused("more than fits")); }
                left -= size;
                let runs = header.mode().map_err(unread)? & 0o111;
                let path = tree.file(&name)?;
                let mut file = create(&path, runs).map_err(Error::Disk)?;
                copy(&mut entry, size, &mut file, &mut piece, watch)?;
                drop(file);
                watch.finished(&path);
            }
            _ => return Err(refused(&format!("{name:?} is neither a file nor a folder"))),
        }
    }
    // Reading the entries stops after the first empty block of the two that end an archive.
    // Without the other it was cut short, and anything but more empty ones doesn't belong.
    let mut stream = archive.into_inner();
    let mut empty = 0;
    loop {
        match stream.read(&mut piece) {
            Ok(0) if empty >= 512 => return Ok(()),
            Ok(0) => return Err(refused("cut short")),
            Ok(n) if piece[..n].iter().all(|b| *b == 0) => empty += n,
            Ok(_) => return Err(refused("something after its end")),
            Err(e) if e.kind() == ErrorKind::Interrupted => {}
            Err(e) => return Err(unread(e)),
        }
    }
}

fn refused(why: &str) -> Error {
    Error::Archive(why.to_owned())
}

/// What went wrong reading. The decoder tells of missing memory only in words.
fn unread(e: io::Error) -> Error {
    if e.kind() == ErrorKind::OutOfMemory || e.to_string().contains("not enough memory") { Error::Memory } else { Error::Archive(e.to_string()) }
}

/// The files and folders made so far.
struct Tree<'a> {
    into: &'a Path,
    top: &'a str,
    /// Each by its lower case name, since most disks don't tell cases apart: its name as written,
    /// and whether it's a folder.
    known: HashMap<String, (String, bool)>,
}

impl Tree<'_> {
    fn folder(&mut self, name: &str) -> Result<(), Error> {
        self.check(name)?;
        self.make(name)
    }

    /// Where the file goes, its folders made.
    fn file(&mut self, name: &str) -> Result<PathBuf, Error> {
        self.check(name)?;
        let Some((parent, _)) = name.rsplit_once('/') else { return Err(refused("a file where its folder should be")) };
        self.make(parent)?;
        if self.known.insert(name.to_ascii_lowercase(), (name.to_owned(), false)).is_some() {
            return Err(refused(&format!("{name:?} twice")));
        }
        Ok(self.into.join(name))
    }

    fn check(&self, name: &str) -> Result<(), Error> {
        let inside = name.split('/').next() == Some(self.top);
        if inside && name.split('/').all(works_everywhere) { Ok(()) } else { Err(refused(&format!("the name {name:?}"))) }
    }

    /// Makes a folder that has been checked, and those it's in.
    fn make(&mut self, name: &str) -> Result<(), Error> {
        let ends = name.match_indices('/').map(|(at, _)| at).chain([name.len()]);
        for folder in ends.map(|end| &name[..end]) {
            match self.known.get(&folder.to_ascii_lowercase()) {
                Some((known, true)) if known == folder => {}
                Some(_) => return Err(refused(&format!("{folder:?} twice"))),
                None => {
                    fs::create_dir(self.into.join(folder)).map_err(Error::Disk)?;
                    self.known.insert(folder.to_ascii_lowercase(), (folder.to_owned(), true));
                }
            }
        }
        Ok(())
    }
}

/// Whether every system can have a file of this name, and reads it as only a name.
fn works_everywhere(name: &str) -> bool {
    let plain = name.bytes().all(|b| matches!(b, b' '..=b'~') && !br#"<>:"/\|?*"#.contains(&b));
    // Windows drops a dot or space at the end, which also covers `.` and `..`.
    plain && !name.is_empty() && !name.ends_with(['.', ' ']) && !is_a_device(name)
}

/// Windows opens these as devices in any folder, whatever comes after a dot.
fn is_a_device(name: &str) -> bool {
    let stem = name.split('.').next().unwrap_or(name).trim_end().to_ascii_uppercase();
    match stem.as_str() {
        "CON" | "PRN" | "AUX" | "NUL" | "CONIN$" | "CONOUT$" => true,
        port => port.strip_prefix("COM").or(port.strip_prefix("LPT")).is_some_and(|n| n.len() == 1 && n.as_bytes()[0].is_ascii_digit()),
    }
}

/// A new file, never one that's there. It can be run if the archive says so (`runs`); no other
/// permission in the archive counts.
fn create(path: &Path, runs: u32) -> io::Result<File> {
    let mut options = OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]
    std::os::unix::fs::OpenOptionsExt::mode(&mut options, 0o644 | runs);
    #[cfg(not(unix))]
    let _ = runs;
    options.open(path)
}

fn copy(from: &mut dyn Read, size: u64, to: &mut File, piece: &mut [u8], watch: &mut dyn Watch) -> Result<(), Error> {
    let mut left = size;
    while left > 0 {
        let now = piece.len().min(usize::try_from(left).unwrap_or(usize::MAX));
        from.read_exact(&mut piece[..now]).map_err(unread)?;
        watch.writing().and_then(|()| to.write_all(&piece[..now])).map_err(Error::Disk)?;
        left -= now as u64;
    }
    Ok(())
}
