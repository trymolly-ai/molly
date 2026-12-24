//! What an archive may and may not write.

use std::fs;
use std::io::{self, ErrorKind, Read};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU32, Ordering};

use safe_download::archive::{Error, Limits, Watch, unpack};
use tar::{EntryType, Header};

const TOP: &str = "Engine";

/// A folder of the test's own, gone when the test is.
struct Folder(PathBuf);

impl Folder {
    fn new() -> Self {
        static MADE: AtomicU32 = AtomicU32::new(0);
        let name = format!("molly-unpack-{}-{}", std::process::id(), MADE.fetch_add(1, Ordering::Relaxed));
        let path = std::env::temp_dir().join(name);
        fs::create_dir_all(path.join("into")).unwrap();
        Self(path)
    }

    fn inside(&self) -> PathBuf { self.0.join("into") }

    /// Every file and folder below, by its path from here.
    fn all(&self) -> Vec<String> {
        fn walk(from: &Path, at: &Path, out: &mut Vec<String>) {
            for entry in fs::read_dir(at).unwrap() {
                let path = entry.unwrap().path();
                out.push(path.strip_prefix(from).unwrap().to_str().unwrap().replace('\\', "/"));
                if path.is_dir() { walk(from, &path, out); }
            }
        }
        let mut out = Vec::new();
        walk(&self.0, &self.0, &mut out);
        out.sort();
        out
    }
}

impl Drop for Folder {
    fn drop(&mut self) { fs::remove_dir_all(&self.0).ok(); }
}

/// An archive written by hand, so that it can say what no ordinary tool would write.
#[derive(Default)]
struct Tar(Vec<u8>);

impl Tar {
    fn header(name: &[u8], kind: EntryType, size: u64) -> Header {
        let mut header = Header::new_ustar();
        header.as_mut_bytes()[..name.len()].copy_from_slice(name);
        header.set_entry_type(kind);
        header.set_size(size);
        header.set_mode(0o644);
        header.set_cksum();
        header
    }

    fn with(mut self, header: &Header, bytes: &[u8]) -> Self {
        self.0.extend_from_slice(header.as_bytes());
        self.0.extend_from_slice(bytes);
        self.0.resize(self.0.len().next_multiple_of(512), 0);
        self
    }

    fn file(self, name: &str, bytes: &[u8]) -> Self {
        self.with(&Self::header(name.as_bytes(), EntryType::Regular, bytes.len() as u64), bytes)
    }

    fn folder(self, name: &str) -> Self {
        self.with(&Self::header(name.as_bytes(), EntryType::Directory, 0), b"")
    }

    fn link(self, kind: EntryType, name: &str, to: &str) -> Self {
        let mut header = Self::header(name.as_bytes(), kind, 0);
        header.set_link_name_literal(to).unwrap();
        header.set_cksum();
        self.with(&header, b"")
    }

    /// Ended as tar ends, and compressed.
    fn done(mut self) -> Vec<u8> {
        self.0.resize(self.0.len() + 1024, 0);
        squeeze(&self.0)
    }
}

fn squeeze(tar: &[u8]) -> Vec<u8> { zstd::encode_all(tar, 1).unwrap() }

#[derive(Default)]
struct Seen { finished: Vec<(PathBuf, u64)>, writes: usize, full_at: Option<usize> }

impl Watch for Seen {
    fn writing(&mut self) -> io::Result<()> {
        self.writes += 1;
        if self.full_at == Some(self.writes) { Err(ErrorKind::StorageFull.into()) } else { Ok(()) }
    }
    fn finished(&mut self, file: &Path) { self.finished.push((file.to_owned(), fs::metadata(file).unwrap().len())); }
}

fn run(folder: &Folder, archive: &[u8]) -> Result<(), Error> {
    unpack(archive, &folder.inside(), TOP, &Limits::default(), &mut Seen::default())
}

/// Refuses it as a bad archive, and leaves nothing outside the top folder.
fn refuses(what: &str, archive: &[u8]) {
    let folder = Folder::new();
    let answer = run(&folder, archive);
    assert!(matches!(answer, Err(Error::Archive(_))), "{what}: {answer:?}");
    let out: Vec<_> = folder.all().into_iter().filter(|p| p != "into" && p != "into/Engine" && !p.starts_with("into/Engine/")).collect();
    assert!(out.is_empty(), "{what} wrote {out:?}");
}

#[test]
fn files_come_out_whole_and_are_told_of_once_closed() {
    let folder = Folder::new();
    let big: Vec<u8> = (0..3_000_000_u32).flat_map(|n| n.to_le_bytes()).collect();
    let archive = Tar::default().folder("Engine/").file("Engine/empty", b"").file("Engine/locales/en-US.pak", b"words").file("Engine/lib core.so", &big).done();
    let mut seen = Seen::default();
    unpack(&archive[..], &folder.inside(), TOP, &Limits::default(), &mut seen).unwrap();
    assert_eq!(folder.all(), ["into", "into/Engine", "into/Engine/empty", "into/Engine/lib core.so", "into/Engine/locales", "into/Engine/locales/en-US.pak"]);
    assert_eq!(fs::read(folder.inside().join("Engine/lib core.so")).unwrap(), big);
    assert_eq!(fs::read(folder.inside().join("Engine/locales/en-US.pak")).unwrap(), b"words");
    let told: Vec<_> = seen.finished.iter().map(|(p, n)| (p.strip_prefix(folder.inside()).unwrap().to_str().unwrap().replace('\\', "/"), *n)).collect();
    assert_eq!(told, [("Engine/empty".into(), 0), ("Engine/locales/en-US.pak".into(), 5), ("Engine/lib core.so".into(), 12_000_000)]);
}

#[test]
fn a_download_that_comes_in_dribbles_unpacks_the_same() {
    struct Dribble<'a>(&'a [u8]);
    impl Read for Dribble<'_> {
        fn read(&mut self, to: &mut [u8]) -> io::Result<usize> { let n = to.len().min(7); self.0.read(&mut to[..n]) }
    }
    let folder = Folder::new();
    let archive = Tar::default().file("Engine/a", &[7; 5000]).done();
    unpack(Dribble(&archive), &folder.inside(), TOP, &Limits::default(), &mut Seen::default()).unwrap();
    assert_eq!(fs::read(folder.inside().join("Engine/a")).unwrap(), [7; 5000]);
}

#[test]
fn a_long_name_split_as_tar_splits_it_is_one_name() {
    let folder = Folder::new();
    let deep = format!("Engine/{}", "d".repeat(90));
    let mut header = Tar::header(b"file", EntryType::Regular, 2);
    header.as_mut_bytes()[345..345 + deep.len()].copy_from_slice(deep.as_bytes());
    header.set_cksum();
    run(&folder, &Tar::default().with(&header, b"ok").done()).unwrap();
    assert_eq!(fs::read(folder.inside().join(deep).join("file")).unwrap(), b"ok");
}

#[test]
fn nothing_is_written_outside_the_top_folder() {
    for name in ["../out", "Engine/../out", "Engine/../../out", "/out", "Engine/a/../../../out", "out", "Other/a", "engine/a", "./Engine/a", "Engine/./a", "Engine//a", "Engine\\..\\out", "C:\\out", "C:out", "\\\\host\\share\\out"] {
        refuses(name, &Tar::default().file(name, b"x").done());
    }
    for name in ["..", "../out/", "/", ".", "Engine/../out/", "Other/"] {
        refuses(name, &Tar::default().folder(name).done());
    }
    refuses("a file called as the folder", &Tar::default().file("Engine", b"x").done());
}

#[test]
fn a_name_one_system_would_read_differently_is_refused() {
    for name in ["a:b", "a|b", "a?", "a*", "a<b", "a>b", "a\"b", "a\\b", "a\u{1}b", "a\nb", "a\u{7f}", "end.", "end ", "CON", "con", "nul.txt", "Aux.a.b", "COM1", "lpt9.dll", "PRN"] {
        refuses(name, &Tar::default().file(&format!("Engine/{name}"), b"x").done());
        refuses(name, &Tar::default().folder(&format!("Engine/{name}/")).done());
    }
    refuses("not text", &Tar::default().with(&Tar::header(b"Engine/\xff\xfe", EntryType::Regular, 1), b"x").done());
    let folder = Folder::new();
    let fine = Tar::default().file("Engine/console", b"").file("Engine/COM10", b"").file("Engine/.hidden", b"").file("Engine/a b.c-d_e+f", b"");
    run(&folder, &fine.done()).unwrap();
}

#[test]
fn only_files_and_folders_are_taken() {
    for kind in [EntryType::Symlink, EntryType::Link] {
        for to in ["/etc/passwd", "../../out", "a"] {
            refuses(to, &Tar::default().file("Engine/a", b"x").link(kind, "Engine/link", to).done());
        }
    }
    // The way out through a link: a link to outside, then a file in it.
    refuses("through a link", &Tar::default().link(EntryType::Symlink, "Engine/way", "../..").file("Engine/way/out", b"x").done());
    for kind in [EntryType::Fifo, EntryType::Char, EntryType::Block, EntryType::Continuous, EntryType::GNUSparse] {
        refuses("a device", &Tar::default().with(&Tar::header(b"Engine/a", kind, 0), b"").done());
    }
    // Extensions that rename the entry after them.
    for kind in [EntryType::GNULongName, EntryType::GNULongLink, EntryType::XHeader, EntryType::XGlobalHeader] {
        let text = b"17 path=../../out\n";
        refuses("an extension", &Tar::default().with(&Tar::header(b"Engine/a", kind, text.len() as u64), text).file("Engine/b", b"x").done());
    }
    refuses("a folder with contents", &Tar::default().with(&Tar::header(b"Engine/a/", EntryType::Directory, 3), b"abc").done());
}

#[test]
fn an_entry_never_replaces_another() {
    refuses("twice", &Tar::default().file("Engine/a", b"1").file("Engine/a", b"2").done());
    refuses("a folder over a file", &Tar::default().file("Engine/a", b"1").folder("Engine/a/").done());
    refuses("a file in a file", &Tar::default().file("Engine/a", b"1").file("Engine/a/b", b"2").done());
    refuses("a file over a folder", &Tar::default().folder("Engine/a/").file("Engine/a", b"2").done());
    let folder = Folder::new();
    fs::create_dir(folder.inside().join("Engine")).unwrap();
    fs::write(folder.inside().join("Engine/a"), "mine").unwrap();
    assert!(run(&folder, &Tar::default().file("Engine/a", b"theirs").done()).is_err());
    assert_eq!(fs::read(folder.inside().join("Engine/a")).unwrap(), b"mine");
}

#[test]
fn names_that_differ_only_in_case_are_the_same_name() {
    refuses("files", &Tar::default().file("Engine/a", b"1").file("Engine/A", b"2").done());
    refuses("folders", &Tar::default().file("Engine/d/a", b"1").file("Engine/D/b", b"2").done());
}

#[test]
fn a_damaged_or_cut_archive_is_refused() {
    let whole = Tar::default().file("Engine/a", &[9; 2000]).file("Engine/b", b"b");
    let raw = whole.0.clone();
    let good = whole.done();
    run(&Folder::new(), &good).unwrap();
    for cut in [0, 3, good.len() / 2, good.len() - 1] { refuses("cut", &good[..cut]); }
    for end in [raw.len(), raw.len() - 100, 512, 700] { refuses("cut inside", &squeeze(&raw[..end])); }
    let one = [&raw[..], &[0; 512]].concat();
    refuses("half its end", &squeeze(&one));
    let after = [&raw[..], &[0; 1024], b"more"].concat();
    refuses("more after its end", &squeeze(&after));
    let mut hidden = [&raw[..], &[0; 1024]].concat();
    hidden.extend(Tar::default().file("Engine/c", b"c").0);
    refuses("an entry after its end", &squeeze(&hidden));
    refuses("junk after the stream", &[&good[..], b"junk"].concat());
    refuses("not compressed", &raw);
    refuses("another kind of file", b"PK\x03\x04 a zip");
    let mut wrong = raw.clone();
    wrong[0] = b'F';
    wrong.resize(raw.len() + 1024, 0);
    refuses("a header that doesn't add up", &squeeze(&wrong));
    // More empty blocks than needed are how tar fills up a tape.
    let padded = [&raw[..], &[0; 10240]].concat();
    run(&Folder::new(), &squeeze(&padded)).unwrap();
}

#[test]
fn an_archive_cant_fill_the_disk() {
    let says = |size| Tar::default().with(&Tar::header(b"Engine/a", EntryType::Regular, size), b"").done();
    refuses("a file of 2 GB", &says(2 << 30));
    refuses("a file of 8 GB", &says((8 << 30) - 1));
    let limits = || Limits { entries: 3, file: 100, total: 150 };
    let ok = |tar: Tar| {
        let folder = Folder::new();
        unpack(&tar.done()[..], &folder.inside(), TOP, &limits(), &mut Seen::default())
    };
    ok(Tar::default().file("Engine/a", &[1; 100]).file("Engine/b", &[1; 50])).unwrap();
    for tar in [
        Tar::default().file("Engine/a", &[1; 101]),
        Tar::default().file("Engine/a", &[1; 100]).file("Engine/b", &[1; 51]),
        Tar::default().file("Engine/a", b"").file("Engine/b", b"").file("Engine/c", b"").file("Engine/d", b""),
    ] {
        assert!(matches!(ok(tar), Err(Error::Archive(_))));
    }
}

#[test]
fn an_archive_cant_ask_for_much_memory() {
    use std::io::Write;
    let mut far = zstd::Encoder::new(Vec::new(), 1).unwrap();
    far.window_log(27).unwrap();
    let mut tar = Tar::default().file("Engine/a", b"x").0;
    tar.resize(tar.len() + 1024, 0);
    far.write_all(&tar).unwrap();
    refuses("128 MB", &far.finish().unwrap());
}

#[test]
fn a_disk_that_fails_isnt_a_bad_archive() {
    let folder = Folder::new();
    let archive = Tar::default().file("Engine/a", b"a").file("Engine/b", b"b").done();
    let mut seen = Seen { full_at: Some(2), ..Seen::default() };
    let answer = unpack(&archive[..], &folder.inside(), TOP, &Limits::default(), &mut seen);
    assert!(matches!(&answer, Err(Error::Disk(e)) if e.kind() == ErrorKind::StorageFull), "{answer:?}");
    assert_eq!(seen.finished.len(), 1, "a file that wasn't written isn't told of");
}

#[test]
#[cfg(unix)]
fn a_program_can_run_and_no_other_permission_comes_along() {
    use std::os::unix::fs::PermissionsExt;
    let folder = Folder::new();
    let mut tar = Tar::default();
    for (name, mode) in [("Engine/run", 0o4777), ("Engine/words", 0o666), ("Engine/shut", 0o000)] {
        let mut header = Tar::header(name.as_bytes(), EntryType::Regular, 1);
        header.set_mode(mode);
        header.set_cksum();
        tar = tar.with(&header, b"x");
    }
    run(&folder, &tar.done()).unwrap();
    let mode = |name: &str| fs::metadata(folder.inside().join(name)).unwrap().permissions().mode() & 0o7777;
    assert_eq!(mode("Engine/run") & 0o7000, 0);
    assert_eq!(mode("Engine/run") & 0o700, 0o700);
    assert_eq!(mode("Engine/words") & 0o111, 0);
    assert_eq!(mode("Engine/words") & 0o022, 0, "only its owner can change it");
    assert_eq!(mode("Engine/shut") & 0o600, 0o600);
}
