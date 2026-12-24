//! What a file in the Files tab is, and how to read it for the viewer: text and code as text
//! (UTF-16 and binary property lists included), pictures Rune decodes as they are, pictures it
//! can't (HEIC, TIFF, AVIF, PSD) converted by macOS's `sips`, and documents, videos and fonts as
//! a Quick Look thumbnail. Everything here runs off the UI thread.

use std::io::Read as _;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

use crate::icons;

/// Most lines a text preview shows; past them it says so.
pub const PREVIEW_LINES: usize = 3000;
const PREVIEW_BYTES: u64 = 2 * 1024 * 1024;
/// Lines are counted, and a line looked for, this far into a file.
const SCAN_BYTES: u64 = 64 * 1024 * 1024;
/// A line longer than this (minified code) is cut, so one line can't stall the viewer.
const LINE_CHARS: usize = 10_000;
/// The longest side a converted picture or thumbnail is drawn at.
const THUMB_PX: u32 = 1600;
const TOOL_TIMEOUT: Duration = Duration::from_secs(10);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FileKind {
    Text,
    /// A picture Rune decodes itself.
    Raster,
    Svg,
    /// A picture macOS converts first.
    Converted,
    Video,
    Audio,
    Pdf,
    /// Office, iWork and other documents Quick Look can draw.
    Document,
    Font,
    Archive,
    Binary,
}

const RASTER: &[&str] = &["png", "jpg", "jpeg", "gif", "webp", "bmp", "ico", "cur"];
const CONVERTED: &[&str] =
    &["heic", "heif", "tif", "tiff", "avif", "psd", "icns", "tga", "jp2", "dng", "cr2", "nef", "arw"];
const DOCUMENTS: &[&str] = &[
    "doc", "docx", "xls", "xlsx", "ppt", "pptx", "pages", "numbers", "key", "odt", "ods", "odp", "epub", "sketch",
    "fig",
];
const FONTS: &[&str] = &["ttf", "otf", "woff", "woff2", "ttc", "dfont"];
const ARCHIVES: &[&str] =
    &["zip", "gz", "tgz", "bz2", "xz", "zst", "7z", "rar", "tar", "dmg", "pkg", "iso", "jar", "whl", "crate"];
const BINARIES: &[&str] =
    &["exe", "dll", "so", "dylib", "o", "a", "class", "wasm", "bin", "db", "sqlite", "sqlite3", "pyc", "rlib", "node"];

impl FileKind {
    pub fn of(name: &str) -> FileKind {
        let lower = name.to_ascii_lowercase();
        let Some((_, ext)) = lower.rsplit_once('.') else { return FileKind::Text };
        let is = |list: &[&str]| list.contains(&ext);
        if ext == "svg" || ext == "svgz" {
            FileKind::Svg
        } else if is(RASTER) {
            FileKind::Raster
        } else if is(CONVERTED) {
            FileKind::Converted
        } else if ext == "pdf" {
            FileKind::Pdf
        } else if let Some(media) = crate::media::kind(&lower) {
            if media == crate::media::Kind::Video { FileKind::Video } else { FileKind::Audio }
        } else if is(DOCUMENTS) {
            FileKind::Document
        } else if is(FONTS) {
            FileKind::Font
        } else if is(ARCHIVES) {
            FileKind::Archive
        } else if is(BINARIES) {
            FileKind::Binary
        } else {
            FileKind::Text
        }
    }

    /// What the file is, in words: `PNG image`, `PDF document`, `Font`.
    pub fn label(self, name: &str) -> String {
        let ext = name.rsplit_once('.').map(|(_, e)| e.to_ascii_uppercase()).unwrap_or_default();
        match self {
            FileKind::Raster | FileKind::Converted | FileKind::Svg if !ext.is_empty() => format!("{ext} image"),
            FileKind::Raster | FileKind::Converted | FileKind::Svg => "Image".into(),
            FileKind::Pdf => "PDF document".into(),
            FileKind::Video => "Video".into(),
            FileKind::Audio => "Audio".into(),
            FileKind::Document if !ext.is_empty() => format!("{ext} document"),
            FileKind::Document => "Document".into(),
            FileKind::Font => "Font".into(),
            FileKind::Archive => "Archive".into(),
            FileKind::Text => "Text".into(),
            FileKind::Binary => "Binary file".into(),
        }
    }

    pub fn icon(self, name: &str) -> &'static rune::Icon {
        match self {
            FileKind::Raster | FileKind::Converted | FileKind::Svg => &icons::IMAGE,
            FileKind::Video => &icons::VIDEO,
            FileKind::Audio => &icons::SOUND,
            FileKind::Archive => &icons::ARCHIVE,
            FileKind::Text if rune_kit::syntax::lang_for_path(name).is_some() => &icons::CODE_FILE,
            _ => &icons::FILES,
        }
    }

    /// Plays in the Browser tab, where the viewer can only picture it.
    pub fn plays(self) -> bool {
        matches!(self, FileKind::Video | FileKind::Audio)
    }
}

pub enum Read {
    Text(Part),
    /// A picture to draw (the file itself, a converted copy or a thumbnail), the text beside it
    /// for an SVG, and the picture's size in pixels when macOS reports it.
    Visual {
        image: Option<String>,
        text: Option<Part>,
        pixels: Option<(u32, u32)>,
    },
    Unreadable(&'static str),
}

/// The lines of a file that a preview shows.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Part {
    pub text: String,
    /// The first line's number in the file, from 1.
    pub first: usize,
    /// How many lines the file has, unless it's too large to count.
    pub total: Option<usize>,
    /// Some lines were too long to show whole.
    pub shortened: bool,
}

impl Part {
    /// The last line shown (one before `first` when there are none).
    pub fn last(&self) -> usize {
        (self.first + self.text.lines().count()).saturating_sub(1)
    }

    pub fn has(&self, line: usize) -> bool {
        (self.first..=self.last()).contains(&line)
    }
}

/// What tells two versions of a file apart without reading it: when it changed, and its size.
pub type Stamp = (Option<std::time::SystemTime>, u64);

pub fn stamp(path: &Path) -> Option<Stamp> {
    std::fs::metadata(path).ok().map(|m| (m.modified().ok(), m.len()))
}

pub struct Loaded {
    pub read: Read,
    pub kind: FileKind,
    pub bytes: Option<u64>,
    /// The version read. Taken first, so a change during the read shows up as a newer one.
    pub stamp: Option<Stamp>,
}

/// Reads what the viewer shows of `path`: for a long text, the part around `line` (from 1).
pub fn read(path: &Path, line: Option<usize>) -> Loaded {
    let name = path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
    let mut kind = FileKind::of(&name);
    let meta = match std::fs::metadata(path) {
        Ok(meta) => meta,
        Err(e) => return Loaded { read: Read::Unreadable(open_error(&e)), kind, bytes: None, stamp: None },
    };
    let bytes = Some(meta.len());
    let stamp = Some((meta.modified().ok(), meta.len()));
    if meta.is_dir() {
        return Loaded { read: Read::Unreadable("This is a folder. Open it in the file tree."), kind, bytes, stamp };
    }
    if !meta.is_file() {
        return Loaded { read: Read::Unreadable("Only regular files can be previewed."), kind, bytes, stamp };
    }
    let visual = |image: Option<String>, text, pixels| Read::Visual { image, text, pixels };
    let read = match kind {
        FileKind::Raster => visual(Some(path.to_string_lossy().into_owned()), None, pixel_size(path)),
        FileKind::Svg if name.to_ascii_lowercase().ends_with(".svgz") => {
            visual(Some(path.to_string_lossy().into_owned()), None, None)
        }
        FileKind::Svg => match read_text(path, line) {
            Read::Text(part) => visual(Some(path.to_string_lossy().into_owned()), Some(part), None),
            other => other,
        },
        FileKind::Converted => {
            let image = convert(path, &meta).or_else(|| quick_look(path, &meta));
            visual(image, None, pixel_size(path))
        }
        FileKind::Pdf | FileKind::Video | FileKind::Document | FileKind::Font => {
            visual(quick_look(path, &meta), None, None)
        }
        FileKind::Audio | FileKind::Archive | FileKind::Binary => visual(None, None, None),
        FileKind::Text => match read_text(path, line) {
            // Text by name, but binary inside: say what it is instead of showing noise.
            Read::Visual { .. } => {
                kind = FileKind::Binary;
                visual(None, None, None)
            }
            text => text,
        },
    };
    Loaded { read, kind, bytes, stamp }
}

fn open_error(e: &std::io::Error) -> &'static str {
    match e.kind() {
        std::io::ErrorKind::NotFound => "File not found. It may have moved or been deleted.",
        std::io::ErrorKind::PermissionDenied if cfg!(target_os = "macos") => {
            "Molly can’t read this file. Check its permissions in Finder."
        }
        std::io::ErrorKind::PermissionDenied => "Molly can’t read this file. Check its permissions.",
        _ => "Couldn’t open the file. Check that the folder is available.",
    }
}

/// The file as text: UTF-8 (lossy), UTF-16 with its byte-order mark, or a binary property list
/// converted to XML. `Read::Visual` (with nothing in it) means the bytes aren't text.
fn read_text(path: &Path, line: Option<usize>) -> Read {
    const UNFINISHED: Read = Read::Unreadable("Couldn’t finish reading this file. Check the drive and try again.");
    let mut file = match std::fs::File::open(path) {
        Ok(file) => file,
        Err(e) => return Read::Unreadable(open_error(&e)),
    };
    let mut head = Vec::new();
    if (&mut file).take(8000).read_to_end(&mut head).is_err() {
        return UNFINISHED;
    }
    let wide = head.starts_with(&[0xFF, 0xFE]) || head.starts_with(&[0xFE, 0xFF]);
    if !wide && !head.starts_with(b"bplist") {
        if head.contains(&0) {
            return Read::Visual { image: None, text: None, pixels: None };
        }
        return around(line, |first| lines_from(&mut file, first).ok()).map_or(UNFINISHED, Read::Text);
    }
    let (text, whole) = if wide {
        let mut buf = head;
        if file.take(PREVIEW_BYTES + 1 - buf.len() as u64).read_to_end(&mut buf).is_err() {
            return UNFINISHED;
        }
        let whole = buf.len() as u64 <= PREVIEW_BYTES;
        buf.truncate(PREVIEW_BYTES as usize);
        (utf16(&buf).unwrap_or_default(), whole)
    } else {
        match tool_output(crate::desktop::command("plutil").args(["-convert", "xml1", "-o", "-"]).arg(path)) {
            Some(xml) => (String::from_utf8_lossy(&xml).into_owned(), true),
            None => return Read::Visual { image: None, text: None, pixels: None },
        }
    };
    let total = whole.then(|| text.lines().count());
    around(line, |first| Some(clip(&text, first, total))).map_or(UNFINISHED, Read::Text)
}

/// The part `read` gives that shows `line`: from the top when it's among the first lines, else
/// with it in the middle, else (after very wide lines) starting at it. A line the file doesn't
/// have gives the top.
fn around(line: Option<usize>, mut read: impl FnMut(usize) -> Option<Part>) -> Option<Part> {
    let first = line.filter(|l| *l > PREVIEW_LINES).map_or(1, |l| l - PREVIEW_LINES / 2);
    let part = read(first)?;
    let Some(line) = line.filter(|l| !part.has(*l)) else { return Some(part) };
    if part.total.is_none_or(|total| line <= total) {
        let at = read(line)?;
        if at.has(line) {
            return Some(at);
        }
    }
    if first == 1 { Some(part) } else { read(1) }
}

/// The lines of a UTF-8 file from line `first`, up to the preview's limits.
fn lines_from(file: &mut std::fs::File, first: usize) -> std::io::Result<Part> {
    use std::io::{Seek, SeekFrom};
    file.seek(SeekFrom::Start(0))?;
    let mut buf = vec![0; 64 * 1024];
    let (mut at, mut breaks, mut start, mut open) = (0u64, 0usize, (first == 1).then_some(0u64), false);
    let mut counted = false;
    while at < SCAN_BYTES {
        let n = match file.read(&mut buf) {
            Ok(n) => n,
            Err(e) if e.kind() == std::io::ErrorKind::Interrupted => continue,
            Err(e) => return Err(e),
        };
        if n == 0 {
            counted = true;
            break;
        }
        for i in memchr::memchr_iter(b'\n', &buf[..n]) {
            breaks += 1;
            if breaks + 1 == first {
                start = Some(at + i as u64 + 1);
            }
        }
        open = buf[n - 1] != b'\n';
        at += n as u64;
    }
    let total = counted.then_some(breaks + usize::from(open));
    let Some(start) = start else { return Ok(Part { first, total, ..Default::default() }) };
    file.seek(SeekFrom::Start(start))?;
    let mut bytes = Vec::new();
    file.take(PREVIEW_BYTES + 1).read_to_end(&mut bytes)?;
    if bytes.len() as u64 > PREVIEW_BYTES {
        bytes.truncate(PREVIEW_BYTES as usize);
        // End on a whole line, unless one line fills the preview.
        if let Some(end) = memchr::memrchr(b'\n', &bytes) {
            bytes.truncate(end + 1);
        }
    }
    Ok(Part { first, ..clip(&String::from_utf8_lossy(&bytes), 1, total) })
}

/// UTF-16 text by its byte-order mark.
fn utf16(buf: &[u8]) -> Option<String> {
    let little = match buf {
        [0xFF, 0xFE, ..] => true,
        [0xFE, 0xFF, ..] => false,
        _ => return None,
    };
    let units: Vec<u16> = buf[2..]
        .as_chunks::<2>()
        .0
        .iter()
        .map(|c| if little { u16::from_le_bytes([c[0], c[1]]) } else { u16::from_be_bytes([c[0], c[1]]) })
        .collect();
    Some(String::from_utf16_lossy(&units))
}

/// `PREVIEW_LINES` lines of `text` from line `first`, each at most `LINE_CHARS` characters.
fn clip(text: &str, first: usize, total: Option<usize>) -> Part {
    let mut part = Part { first, total, ..Default::default() };
    for line in text.split_inclusive('\n').skip(first - 1).take(PREVIEW_LINES) {
        let body = line.strip_suffix("\r\n").or_else(|| line.strip_suffix('\n')).unwrap_or(line);
        if let Some((at, _)) = body.char_indices().nth(LINE_CHARS) {
            part.shortened = true;
            part.text.push_str(&body[..at]);
            part.text.push('…');
            part.text.push_str(&line[body.len()..]);
        } else {
            part.text.push_str(line);
        }
    }
    part
}

/// A picture's width and height in pixels, as macOS reads them.
fn pixel_size(path: &Path) -> Option<(u32, u32)> {
    let out = tool_output(crate::desktop::command("sips").args(["-g", "pixelWidth", "-g", "pixelHeight"]).arg(path))?;
    let text = String::from_utf8_lossy(&out);
    let value = |key: &str| text.lines().find_map(|l| l.trim().strip_prefix(key)?.trim().parse::<u32>().ok());
    Some((value("pixelWidth:")?, value("pixelHeight:")?))
}

/// Where a converted copy or thumbnail of `path` is kept: one name per file and version, so a
/// changed file is converted again.
fn cache_file(path: &Path, meta: &std::fs::Metadata, what: &str) -> Option<PathBuf> {
    use std::hash::{Hash, Hasher};
    let dir = std::env::temp_dir().join("molly-previews");
    std::fs::create_dir_all(&dir).ok()?;
    let mut h = std::collections::hash_map::DefaultHasher::new();
    (path, meta.len(), meta.modified().ok(), what).hash(&mut h);
    Some(dir.join(format!("{:016x}.png", h.finish())))
}

/// A PNG copy of a picture Rune can't decode, made by `sips`.
fn convert(path: &Path, meta: &std::fs::Metadata) -> Option<String> {
    let out = cache_file(path, meta, "convert")?;
    if !out.exists() {
        tool_output(
            crate::desktop::command("sips")
                .args(["-s", "format", "png", "-Z", &THUMB_PX.to_string()])
                .arg(path)
                .arg("--out")
                .arg(&out),
        )?;
    }
    out.exists().then(|| out.to_string_lossy().into_owned())
}

/// Quick Look's picture of a document, video or font.
fn quick_look(path: &Path, meta: &std::fs::Metadata) -> Option<String> {
    let out = cache_file(path, meta, "quicklook")?;
    if !out.exists() {
        let dir = std::env::temp_dir().join(format!("molly-quicklook-{}", std::process::id()));
        std::fs::create_dir_all(&dir).ok()?;
        tool_output(
            crate::desktop::command("qlmanage").args(["-t", "-s", &THUMB_PX.to_string(), "-o"]).arg(&dir).arg(path),
        );
        let made = dir.join(format!("{}.png", path.file_name()?.to_string_lossy()));
        std::fs::rename(&made, &out).ok()?;
    }
    out.exists().then(|| out.to_string_lossy().into_owned())
}

/// A macOS tool's output, or `None` when it fails or runs past `TOOL_TIMEOUT`.
fn tool_output(cmd: &mut Command) -> Option<Vec<u8>> {
    let mut child = cmd.stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::null()).spawn().ok()?;
    let mut stdout = child.stdout.take()?;
    let reader = std::thread::spawn(move || {
        let mut out = Vec::new();
        let _ = stdout.read_to_end(&mut out);
        out
    });
    let started = Instant::now();
    let status = loop {
        match child.try_wait() {
            Ok(Some(status)) => break status,
            Ok(None) if started.elapsed() < TOOL_TIMEOUT => std::thread::sleep(Duration::from_millis(25)),
            _ => {
                let _ = child.kill();
                let _ = child.wait();
                return None;
            }
        }
    };
    let out = reader.join().ok()?;
    status.success().then_some(out)
}

/// `12,345`.
pub fn grouped(n: usize) -> String {
    let digits = n.to_string();
    let mut out = String::new();
    for (i, d) in digits.chars().enumerate() {
        if i > 0 && (digits.len() - i).is_multiple_of(3) {
            out.push(',');
        }
        out.push(d);
    }
    out
}

/// `1.4 MB`, `820 KB`, `12 bytes`.
pub fn size_label(bytes: u64) -> String {
    match bytes {
        0..1_000 => format!("{bytes} bytes"),
        1_000..1_000_000 => format!("{:.0} KB", bytes as f64 / 1e3),
        1_000_000..1_000_000_000 => format!("{:.1} MB", bytes as f64 / 1e6),
        _ => format!("{:.1} GB", bytes as f64 / 1e9),
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    fn scratch(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("molly-kinds-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn names_say_what_a_file_is() {
        assert_eq!(FileKind::of("logo.PNG"), FileKind::Raster);
        assert_eq!(FileKind::of("icon.svg"), FileKind::Svg);
        assert_eq!(FileKind::of("photo.heic"), FileKind::Converted);
        assert_eq!(FileKind::of("spec.pdf"), FileKind::Pdf);
        assert_eq!(FileKind::of("demo.mov"), FileKind::Video);
        assert_eq!(FileKind::of("song.mp3"), FileKind::Audio);
        assert_eq!(FileKind::of("deck.key"), FileKind::Document);
        assert_eq!(FileKind::of("Inter.woff2"), FileKind::Font);
        assert_eq!(FileKind::of("skills.tar.gz"), FileKind::Archive);
        assert_eq!(FileKind::of("data.xml"), FileKind::Text);
        assert_eq!(FileKind::of("Makefile"), FileKind::Text);
        assert_eq!(FileKind::Raster.label("logo.png"), "PNG image");
        assert_eq!(FileKind::Pdf.label("spec.pdf"), "PDF document");
        assert!(FileKind::Video.plays() && !FileKind::Pdf.plays() && !FileKind::Archive.plays());
    }

    #[test]
    fn text_previews_keep_the_source_line_endings() {
        for text in ["line\n", "line\r\n", "line", "\n", "one\r\ntwo\n"] {
            assert_eq!(clip(text, 1, None), Part { text: text.into(), first: 1, ..Default::default() });
        }
        assert_eq!(clip(&"line\r\n".repeat(PREVIEW_LINES + 1), 1, None).text, "line\r\n".repeat(PREVIEW_LINES));
        assert_eq!(
            clip(&format!("{}\r\nend", "x".repeat(LINE_CHARS + 1)), 1, None),
            Part { text: format!("{}…\r\nend", "x".repeat(LINE_CHARS)), first: 1, total: None, shortened: true }
        );
    }

    #[test]
    fn text_comes_through_in_every_encoding_and_noise_does_not() {
        let dir = scratch("text");
        let long = dir.join("long.txt");
        std::fs::write(&long, (0..PREVIEW_LINES + 5).map(|i| format!("line {i}\n")).collect::<String>()).unwrap();
        assert!(
            matches!(read(&long, None).read, Read::Text(ref p) if (p.last(), p.total) == (PREVIEW_LINES, Some(PREVIEW_LINES + 5)))
        );
        let short = dir.join("short.rs");
        std::fs::write(&short, "fn main() {}\n").unwrap();
        assert!(
            matches!(read(&short, None).read, Read::Text(ref p) if p.text == "fn main() {}\n" && p.total == Some(1) && !p.shortened)
        );
        let minified = dir.join("app.min.js");
        std::fs::write(&minified, "x".repeat(LINE_CHARS * 3)).unwrap();
        assert!(
            matches!(read(&minified, None).read, Read::Text(ref p) if p.shortened && p.text.chars().count() == LINE_CHARS + 1),
            "a giant line is cut"
        );
        let wide = dir.join("notes.txt");
        let mut bytes = vec![0xFF, 0xFE];
        bytes.extend("héllo\nworld".encode_utf16().flat_map(u16::to_le_bytes));
        std::fs::write(&wide, bytes).unwrap();
        assert!(matches!(read(&wide, None).read, Read::Text(ref p) if p.text == "héllo\nworld"), "UTF-16 isn't binary");
        let noise = dir.join("blob");
        std::fs::write(&noise, [1u8, 0, 2, 0]).unwrap();
        let loaded = read(&noise, None);
        assert_eq!(loaded.kind, FileKind::Binary, "binary content, whatever the name");
        assert!(matches!(loaded.read, Read::Visual { image: None, text: None, .. }));
        assert!(matches!(read(&dir, None).read, Read::Unreadable(_)), "a folder isn't a file");
        assert!(matches!(read(&dir.join("gone.rs"), None).read, Read::Unreadable(_)));
        assert_eq!(read(&short, None).bytes, Some(13));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    #[cfg(unix)]
    fn special_files_are_not_opened_as_text_previews() {
        assert!(matches!(read(Path::new("/dev/null"), None).read, Read::Unreadable(_)));
    }

    #[test]
    fn pictures_and_svgs_carry_what_draws_them() {
        let dir = scratch("pictures");
        let svg = dir.join("dot.svg");
        std::fs::write(
            &svg,
            r#"<svg xmlns="http://www.w3.org/2000/svg" width="8" height="8"><circle cx="4" cy="4" r="3"/></svg>"#,
        )
        .unwrap();
        let Read::Visual { image: Some(image), text: Some(Part { text, .. }), .. } = read(&svg, None).read else {
            panic!("an SVG is a picture and its source")
        };
        assert_eq!(Path::new(&image), svg);
        assert!(text.starts_with("<svg"));
        let png = dir.join("one.png");
        std::fs::write(&png, PNG_1X1).unwrap();
        let Read::Visual { image: Some(image), pixels, .. } = read(&png, None).read else {
            panic!("a PNG draws itself")
        };
        assert_eq!(Path::new(&image), png);
        if cfg!(target_os = "macos") {
            assert_eq!(pixels, Some((1, 1)));
        }
        let archive = dir.join("a.zip");
        std::fs::write(&archive, b"PK\x03\x04").unwrap();
        assert!(
            matches!(read(&archive, None).read, Read::Visual { image: None, .. }),
            "an archive has nothing to draw"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    #[cfg(target_os = "macos")]
    #[ignore = "runs macOS's sips, Quick Look and plutil; run by hand"]
    fn macos_tools_picture_and_read_what_rune_cannot() {
        let dir = scratch("macos");
        let png = dir.join("one.png");
        std::fs::write(&png, PNG_1X1).unwrap();
        let tool = |args: &[&str]| {
            assert!(
                crate::desktop::command(args[0]).args(&args[1..]).stdout(Stdio::null()).status().unwrap().success(),
                "{args:?}"
            )
        };
        let tiff = dir.join("one.tiff");
        tool(&["sips", "-s", "format", "tiff", png.to_str().unwrap(), "--out", tiff.to_str().unwrap()]);
        let Read::Visual { image: Some(converted), pixels, .. } = read(&tiff, None).read else {
            panic!("a TIFF converts")
        };
        assert!(converted.ends_with(".png") && Path::new(&converted).exists());
        assert_eq!(pixels, Some((1, 1)));
        let pdf = dir.join("page.pdf");
        tool(&["sips", "-s", "format", "pdf", png.to_str().unwrap(), "--out", pdf.to_str().unwrap()]);
        let loaded = read(&pdf, None);
        assert_eq!(loaded.kind, FileKind::Pdf);
        assert!(matches!(loaded.read, Read::Visual { image: Some(_), .. }), "Quick Look pictures a PDF");
        let plist = dir.join("Info.plist");
        std::fs::write(
            &plist,
            r#"<?xml version="1.0"?><plist version="1.0"><dict><key>Name</key><string>Molly</string></dict></plist>"#,
        )
        .unwrap();
        tool(&["plutil", "-convert", "binary1", plist.to_str().unwrap()]);
        assert!(std::fs::read(&plist).unwrap().starts_with(b"bplist"));
        assert!(
            matches!(read(&plist, None).read, Read::Text(ref p) if p.text.contains("<string>Molly</string>")),
            "a binary plist reads as XML"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn sizes_read_like_finder() {
        assert_eq!(size_label(12), "12 bytes");
        assert_eq!(size_label(820_400), "820 KB");
        assert_eq!(size_label(1_400_000), "1.4 MB");
    }

    /// A 1×1 transparent PNG.
    pub(crate) const PNG_1X1: &[u8] = &[
        0x89, 0x50, 0x4E, 0x47, 0x0D, 0x0A, 0x1A, 0x0A, 0x00, 0x00, 0x00, 0x0D, 0x49, 0x48, 0x44, 0x52, 0x00, 0x00,
        0x00, 0x01, 0x00, 0x00, 0x00, 0x01, 0x08, 0x06, 0x00, 0x00, 0x00, 0x1F, 0x15, 0xC4, 0x89, 0x00, 0x00, 0x00,
        0x0B, 0x49, 0x44, 0x41, 0x54, 0x78, 0x9C, 0x63, 0x60, 0x00, 0x02, 0x00, 0x00, 0x05, 0x00, 0x01, 0x7A, 0x5E,
        0xAB, 0x3F, 0x00, 0x00, 0x00, 0x00, 0x49, 0x45, 0x4E, 0x44, 0xAE, 0x42, 0x60, 0x82,
    ];
}
