//! What an agent puts in front of the person in a chat: a picture, a file, a folder or a link,
//! as a card. A picture is copied into Molly's own folder, so it outlasts the temp file it came
//! from and travels with the chat; a file or folder is shown where it is.

use std::io::{Read, Seek};
use std::path::{Path, PathBuf};
use std::time::Duration;

use serde_json::{Value, json};

use crate::browser_agent::Call;
use crate::state::Molly;
use crate::thread::{Item, ShownKind};

/// The largest picture shown, and the most of a page read to find its icon.
const PICTURE_MAX: u64 = 12 * 1024 * 1024;
const PAGE_MAX: u64 = 2 * 1024 * 1024;
const TIMEOUT: Duration = Duration::from_secs(12);

/// Where shown pictures are kept.
pub fn shown_dir() -> Option<PathBuf> {
    if cfg!(test) {
        return Some(std::env::temp_dir().join(format!("molly-test-shown-{}", std::process::id())));
    }
    rune::dirs::AppDirs::new(crate::store::APP_ID).map(|d| d.data().join("shown"))
}

/// Whether a path is a picture Molly keeps for a chat.
pub fn is_stored(path: &str) -> bool {
    shown_dir().is_some_and(|dir| Path::new(path).parent() == Some(dir.as_path()))
}

/// What a picture's bytes are, whatever its name says.
pub fn sniff(b: &[u8]) -> Option<&'static str> {
    if b.starts_with(&[0x89, b'P', b'N', b'G', 0x0d, 0x0a, 0x1a, 0x0a]) {
        Some("png")
    } else if b.starts_with(&[0xFF, 0xD8, 0xFF]) {
        Some("jpg")
    } else if b.starts_with(b"GIF87a") || b.starts_with(b"GIF89a") {
        Some("gif")
    } else if b.len() >= 12 && &b[..4] == b"RIFF" && &b[8..12] == b"WEBP" {
        Some("webp")
    } else if b.len() >= 26 && b.starts_with(b"BM") && b[6..10] == [0, 0, 0, 0] {
        Some("bmp")
    } else if b.len() >= 22 && b.starts_with(&[0, 0, 1, 0]) {
        Some("ico")
    } else {
        let head = String::from_utf8_lossy(&b[..b.len().min(2048)]);
        (head.trim_start().starts_with('<') && head.contains("<svg")).then_some("svg")
    }
}

/// A picture's width and height in pixels, read from its header. `None` for a vector image or a
/// header that isn't what it claims.
pub fn dimensions(b: &[u8], ext: &str) -> Option<(u32, u32)> {
    let be16 = |at: usize| Some(u32::from(u16::from_be_bytes([*b.get(at)?, *b.get(at + 1)?])));
    let le16 = |at: usize| Some(u32::from(u16::from_le_bytes([*b.get(at)?, *b.get(at + 1)?])));
    let be32 = |at: usize| Some(u32::from_be_bytes([*b.get(at)?, *b.get(at + 1)?, *b.get(at + 2)?, *b.get(at + 3)?]));
    let le32 = |at: usize| Some(u32::from_le_bytes([*b.get(at)?, *b.get(at + 1)?, *b.get(at + 2)?, *b.get(at + 3)?]));
    let (w, h) = match ext {
        "png" => (be32(16)?, be32(20)?),
        "gif" => (le16(6)?, le16(8)?),
        "bmp" => (le32(18)?, (le32(22)? as i32).unsigned_abs()),
        "ico" => {
            let count = le16(4)? as usize;
            let mut best = (0, 0);
            for n in 0..count.min(64) {
                let at = 6 + n * 16;
                let (w, h) = (u32::from(*b.get(at)?), u32::from(*b.get(at + 1)?));
                // 0 means 256.
                let (w, h) = (if w == 0 { 256 } else { w }, if h == 0 { 256 } else { h });
                if w * h > best.0 * best.1 {
                    best = (w, h);
                }
            }
            best
        }
        "jpg" => {
            let mut i = 2;
            loop {
                while *b.get(i)? != 0xFF {
                    i += 1;
                }
                while *b.get(i)? == 0xFF {
                    i += 1;
                }
                let marker = *b.get(i)?;
                i += 1;
                match marker {
                    0x01 | 0xD0..=0xD9 => continue,
                    0xC0..=0xCF if !matches!(marker, 0xC4 | 0xC8 | 0xCC) => break (be16(i + 5)?, be16(i + 3)?),
                    _ => i += be16(i)? as usize,
                }
            }
        }
        "webp" => match b.get(12..16)? {
            b"VP8 " => (le16(26)? & 0x3FFF, le16(28)? & 0x3FFF),
            b"VP8L" => {
                let bits = le32(21)?;
                (1 + (bits & 0x3FFF), 1 + ((bits >> 14) & 0x3FFF))
            }
            b"VP8X" => {
                let le24 = |at: usize| {
                    Some(u32::from(*b.get(at)?) | u32::from(*b.get(at + 1)?) << 8 | u32::from(*b.get(at + 2)?) << 16)
                };
                (1 + le24(24)?, 1 + le24(27)?)
            }
            _ => return None,
        },
        _ => return None,
    };
    (w > 0 && h > 0).then_some((w, h))
}

/// "812 B", "34 KB", "2.4 MB".
pub fn size_label(bytes: u64) -> String {
    if bytes < 1024 {
        format!("{bytes} B")
    } else if bytes < 1024 * 1024 {
        format!("{} KB", bytes.div_ceil(1024))
    } else {
        format!("{:.1} MB", bytes as f64 / (1024.0 * 1024.0))
    }
}

/// An address resolved against the page it was found on. `None` for what can't be fetched
/// (a `data:` address, nothing at all).
pub fn join(base: &str, href: &str) -> Option<String> {
    let href = href.trim();
    if href.is_empty() || href.starts_with("data:") {
        return None;
    }
    if href.starts_with("http://") || href.starts_with("https://") {
        return Some(href.to_owned());
    }
    let (scheme, rest) = base.split_once("://")?;
    if let Some(r) = href.strip_prefix("//") {
        return Some(format!("{scheme}://{r}"));
    }
    let (host, path) = match rest.find('/') {
        Some(i) => (&rest[..i], &rest[i..]),
        None => (rest, "/"),
    };
    if href.starts_with('/') {
        return Some(format!("{scheme}://{host}{href}"));
    }
    let path = path.split(['?', '#']).next().unwrap_or("/");
    let dir = &path[..path.rfind('/').map_or(0, |i| i + 1)];
    Some(format!("{scheme}://{host}{dir}{href}"))
}

/// The host of an address, for a card's name.
pub fn host_of(url: &str) -> String {
    let rest = url.split_once("://").map_or(url, |(_, r)| r);
    let host = rest.split(['/', '?', '#']).next().unwrap_or(rest);
    host.rsplit('@').next().unwrap_or(host).to_owned()
}

/// The value of an attribute in one tag: `href="x"`, `href='x'` or `href=x`.
fn attribute(tag: &str, lower: &str, name: &str) -> Option<String> {
    let mut from = 0;
    while let Some(p) = lower[from..].find(name) {
        let at = from + p;
        from = at + name.len();
        let before_ok = at == 0 || lower.as_bytes()[at - 1].is_ascii_whitespace();
        let rest = lower[from..].trim_start();
        if !before_ok || !rest.starts_with('=') {
            continue;
        }
        let eq = lower.len() - rest.len();
        let value = tag[eq + 1..].trim_start();
        return Some(match value.chars().next()? {
            q @ ('"' | '\'') => value[1..].split(q).next()?.to_owned(),
            _ => value.split(|c: char| c.is_whitespace() || c == '>').next()?.to_owned(),
        });
    }
    None
}

/// The icon a page names for itself: a picture it links (a PNG or SVG before an ICO), resolved
/// against `base`.
pub fn favicon_href(html: &str, base: &str) -> Option<String> {
    let lower = html.to_ascii_lowercase();
    let mut found: Vec<String> = Vec::new();
    let mut at = 0;
    while let Some(p) = lower[at..].find("<link") {
        let start = at + p;
        let end = lower[start..].find('>').map_or(lower.len(), |e| start + e);
        at = end.max(start + 5);
        let (tag, tag_lower) = (&html[start..end], &lower[start..end]);
        let Some(rel) = attribute(tag, tag_lower, "rel") else { continue };
        let is_icon =
            rel.to_ascii_lowercase().split_whitespace().any(|r| r == "icon" || r.starts_with("apple-touch-icon"));
        if !is_icon {
            continue;
        }
        if let Some(url) = attribute(tag, tag_lower, "href").and_then(|h| join(base, &h)) {
            found.push(url);
        }
    }
    let modern = |u: &String| {
        let path = u.split(['?', '#']).next().unwrap_or(u).to_ascii_lowercase();
        [".png", ".svg", ".webp", ".jpg", ".jpeg"].iter().any(|e| path.ends_with(e))
    };
    found.iter().find(|u| modern(u)).or_else(|| found.first()).cloned()
}

/// A path as the agent wrote it: `~/` is the home folder, a relative one sits in the chat's folder.
/// One on another computer that isn't in that folder is taken for a name inside it, so it's safe to
/// look for what comes back.
pub fn resolve(path: &str, cwd: Option<&str>) -> PathBuf {
    let full = written(path, cwd);
    if !crate::other_computers::outside(&full, cwd.map(Path::new)) {
        return full;
    }
    let names = path.split(['/', '\\']).filter(|name| !matches!(*name, "" | "~" | "." | "..") && !name.contains(':'));
    names.fold(cwd.map(PathBuf::from).unwrap_or_default(), |at, name| at.join(name))
}

fn written(path: &str, cwd: Option<&str>) -> PathBuf {
    let path = path.trim();
    if let Some(rest) = path.strip_prefix("~/")
        && let Some(home) = rune::dirs::home()
    {
        return home.join(rest);
    }
    let p = Path::new(path);
    match cwd {
        Some(dir) if p.is_relative() => Path::new(dir).join(p),
        _ => p.to_path_buf(),
    }
}

/// What a worker made ready for a card.
#[derive(Debug)]
struct Prepared {
    kind: ShownKind,
    target: String,
    name: String,
    detail: String,
    size: Option<[u32; 2]>,
}

fn store(bytes: &[u8], ext: &str) -> Result<PathBuf, String> {
    let dir = shown_dir().ok_or("Molly has nowhere to keep pictures.")?;
    let path = dir.join(format!("{}.{ext}", uuid::Uuid::now_v7().simple()));
    crate::store::write_atomic(&path, bytes).map_err(|e| format!("Couldn't keep the picture: {e}"))?;
    Ok(path)
}

fn picture(bytes: Vec<u8>, name: String) -> Result<Prepared, String> {
    let ext = sniff(&bytes).ok_or("That isn't a picture Molly can show (png, jpg, gif, webp, bmp, ico or svg).")?;
    let size = dimensions(&bytes, ext).map(|(w, h)| [w, h]);
    let path = store(&bytes, ext)?;
    let weight = size_label(bytes.len() as u64);
    let detail = match size {
        Some([w, h]) => format!("{w}×{h} · {weight}"),
        None => weight,
    };
    Ok(Prepared { kind: ShownKind::Image, target: path.to_string_lossy().into_owned(), name, detail, size })
}

fn local(path: &str, cwd: Option<&str>) -> Result<Prepared, String> {
    if crate::other_computers::outside(&written(path, cwd), cwd.map(Path::new)) {
        return Err(format!("{path} is on another computer, outside this chat's folder."));
    }
    let p = resolve(path, cwd);
    let meta = std::fs::metadata(&p).map_err(|_| format!("There's no file or folder at {}.", p.display()))?;
    let name = p.file_name().map_or_else(|| p.display().to_string(), |n| n.to_string_lossy().into_owned());
    let target = p.to_string_lossy().into_owned();
    if meta.is_dir() {
        return Ok(Prepared { kind: ShownKind::Folder, target, name, detail: "Folder".into(), size: None });
    }
    let not_regular = || format!("{name} isn't a regular file Molly can show.");
    if !meta.is_file() {
        return Err(not_regular());
    }
    let read_error = |e| format!("Couldn't read {name}: {e}");
    let mut options = std::fs::OpenOptions::new();
    options.read(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.custom_flags(libc::O_NONBLOCK);
    }
    let mut file = options.open(&p).map_err(read_error)?;
    let meta = file.metadata().map_err(read_error)?;
    if !meta.is_file() {
        return Err(not_regular());
    }
    let mut head = vec![0u8; 2048];
    let n = file.read(&mut head).map_err(read_error)?;
    if sniff(&head[..n]).is_some() {
        let too_large =
            |size| format!("{name} is {}; Molly shows pictures up to {}.", size_label(size), size_label(PICTURE_MAX));
        if meta.len() > PICTURE_MAX {
            return Err(too_large(meta.len()));
        }
        file.rewind().map_err(read_error)?;
        let mut bytes = Vec::new();
        file.take(PICTURE_MAX + 1).read_to_end(&mut bytes).map_err(read_error)?;
        if bytes.len() as u64 > PICTURE_MAX {
            return Err(too_large(bytes.len() as u64));
        }
        return picture(bytes, name);
    }
    Ok(Prepared { kind: ShownKind::File, target, name, detail: size_label(meta.len()), size: None })
}

enum Fetched {
    Bytes(Vec<u8>),
    NotAPicture,
}

/// One GET. With `only_pictures`, a page that isn't a picture comes back as `NotAPicture`
/// without its body being read.
fn get(url: &str, cap: u64, only_pictures: bool) -> Result<Fetched, String> {
    let agent = safe_download::client(url).timeout_global(Some(TIMEOUT)).user_agent("Molly").build().new_agent();
    let mut res = agent.get(url).call().map_err(|e| format!("Couldn't load {url}: {e}"))?;
    let kind = res.headers().get("content-type").and_then(|v| v.to_str().ok()).unwrap_or_default().to_ascii_lowercase();
    let path = url.split(['?', '#']).next().unwrap_or(url).to_ascii_lowercase();
    let named = [".png", ".jpg", ".jpeg", ".gif", ".webp", ".bmp", ".ico", ".svg"].iter().any(|e| path.ends_with(e));
    if only_pictures && !kind.starts_with("image/") && !named {
        return Ok(Fetched::NotAPicture);
    }
    let bytes = res
        .body_mut()
        .with_config()
        .limit(cap)
        .read_to_vec()
        .map_err(|e| format!("Couldn't read {url} (pictures up to {}): {e}", size_label(cap)))?;
    Ok(Fetched::Bytes(bytes))
}

fn remote(url: &str) -> Result<Prepared, String> {
    if !(url.starts_with("http://") || url.starts_with("https://")) {
        return Err("url must start with http:// or https://".into());
    }
    match get(url, PICTURE_MAX, true)? {
        Fetched::Bytes(b) => {
            let name = url
                .split(['?', '#'])
                .next()
                .and_then(|u| u.rsplit('/').next())
                .filter(|n| !n.is_empty())
                .map_or_else(|| host_of(url), str::to_owned);
            picture(b, name)
        }
        Fetched::NotAPicture => Ok(Prepared {
            kind: ShownKind::Link,
            target: url.to_owned(),
            name: host_of(url),
            detail: url.to_owned(),
            size: None,
        }),
    }
}

fn favicon(site: &str) -> Result<Prepared, String> {
    let base = if site.contains("://") { site.to_owned() } else { format!("https://{site}") };
    let host = host_of(&base);
    let mut tries: Vec<String> = Vec::new();
    if let Ok(Fetched::Bytes(page)) = get(&base, PAGE_MAX, false) {
        tries.extend(favicon_href(&String::from_utf8_lossy(&page), &base));
    }
    let root = join(&base, "/favicon.ico").expect("a root path joins");
    if !tries.contains(&root) {
        tries.push(root);
    }
    let mut last = format!("{host} has no icon Molly could load.");
    for url in tries {
        match get(&url, PICTURE_MAX, false) {
            Ok(Fetched::Bytes(b)) if sniff(&b).is_some() => return picture(b, format!("{host} icon")),
            Ok(_) => {}
            Err(e) => last = e,
        }
    }
    Err(last)
}

impl Molly {
    /// `show`: puts a card in the chat for what the agent names, and tells it where the picture
    /// or file is, so it can pass it on.
    pub(crate) fn agent_show(&mut self, call: Call) {
        let arg = |key: &str| {
            call.args.get(key).and_then(Value::as_str).map(str::trim).filter(|s| !s.is_empty()).map(str::to_owned)
        };
        let (path, url, site) = (arg("path"), arg("url"), arg("favicon"));
        if [&path, &url, &site].iter().filter(|a| a.is_some()).count() != 1 {
            return call.answer(Err("Give exactly one of path, url or favicon.".into()));
        }
        let caption: String = arg("caption").unwrap_or_default().chars().take(300).collect();
        let cwd = self.chat_folder_path(call.thread);
        self.spawn_job(move || {
            let made = match (path, url, site) {
                (Some(p), ..) => local(&p, cwd.as_deref()),
                (_, Some(u), _) => remote(&u),
                (.., Some(s)) => favicon(&s),
                _ => unreachable!("one was given"),
            };
            Box::new(move |s: &mut Molly| s.land_shown(call, caption, made))
        });
    }

    fn land_shown(&mut self, call: Call, caption: String, made: Result<Prepared, String>) {
        let p = match made {
            Ok(p) => p,
            Err(e) => return call.answer(Err(e)),
        };
        let Some(t) = self.threads.iter_mut().find(|t| t.id == call.thread) else {
            if p.kind == ShownKind::Image {
                discard(&p.target);
            }
            return call.answer(Err("That chat is gone.".into()));
        };
        let reply = match p.kind {
            ShownKind::Image | ShownKind::File => {
                format!("Shown in the chat: {} ({}). Path: {}", p.name, p.detail, p.target)
            }
            ShownKind::Folder | ShownKind::Link | ShownKind::Board => format!("Shown in the chat: {}.", p.name),
        };
        t.push(Item::Shown { what: p.kind, target: p.target, name: p.name, caption, detail: p.detail, size: p.size });
        call.answer(Ok(json!({ "text": reply })));
    }

    /// Deletes a kept picture once no chat shows it (a fork shares its parent's pictures) and no
    /// board has it.
    pub(crate) fn discard_shown(&self, path: &str) {
        let used = self
            .threads
            .iter()
            .any(|t| t.items.iter().any(|i| matches!(i, Item::Shown { target, .. } if target == path)))
            || self.board_has(path)
            || self.store.as_ref().is_some_and(crate::store::Store::has_hidden_history);
        if !used {
            discard(path);
        }
    }
}

/// Deletes a picture Molly kept; any other file is left alone.
pub fn discard(path: &str) {
    if is_stored(path) {
        let _ = std::fs::remove_file(path);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The smallest files of each type, built by hand.
    fn png(w: u32, h: u32) -> Vec<u8> {
        let mut b = vec![0x89, b'P', b'N', b'G', 0x0d, 0x0a, 0x1a, 0x0a, 0, 0, 0, 13, b'I', b'H', b'D', b'R'];
        b.extend(w.to_be_bytes());
        b.extend(h.to_be_bytes());
        b.extend([8, 6, 0, 0, 0]);
        b
    }

    #[test]
    fn pictures_are_known_by_their_bytes_and_measured_from_their_headers() {
        assert_eq!(sniff(&png(3, 2)), Some("png"));
        assert_eq!(dimensions(&png(640, 480), "png"), Some((640, 480)));
        let mut gif = b"GIF89a".to_vec();
        gif.extend([32, 0, 16, 0]);
        assert_eq!((sniff(&gif), dimensions(&gif, "gif")), (Some("gif"), Some((32, 16))));
        // A JPEG: SOI, an APP0 segment to skip, then a start-of-frame of 200 wide, 100 high.
        let jpg = [0xFF, 0xD8, 0xFF, 0xE0, 0, 4, 0, 0, 0xFF, 0xC0, 0, 17, 8, 0, 100, 0, 200, 3];
        assert_eq!((sniff(&jpg), dimensions(&jpg, "jpg")), (Some("jpg"), Some((200, 100))));
        // An icon file with a 16 and a 0 (= 256) pixel entry: the larger one.
        let mut ico = vec![0, 0, 1, 0, 2, 0];
        ico.extend([16, 16, 0, 0, 1, 0, 32, 0, 0, 0, 0, 0, 0, 0, 0, 0]);
        ico.extend([0, 0, 0, 0, 1, 0, 32, 0, 0, 0, 0, 0, 0, 0, 0, 0]);
        assert_eq!((sniff(&ico), dimensions(&ico, "ico")), (Some("ico"), Some((256, 256))));
        assert_eq!(sniff(b"<?xml version='1.0'?><svg xmlns='http://www.w3.org/2000/svg'/>"), Some("svg"));
        assert_eq!(dimensions(b"<svg/>", "svg"), None, "a vector image has no pixels");
        assert_eq!(sniff(b"just some notes"), None);
        assert_eq!(dimensions(&png(0, 5), "png"), None, "an empty size is no size");
        assert_eq!(dimensions(&[0x89, b'P'], "png"), None, "a cut-off header is not a size");
    }

    #[test]
    fn a_path_leads_to_this_computer_or_into_the_folder() {
        let folder = std::env::temp_dir().join("shop");
        let cwd = folder.to_str();
        assert_eq!(resolve("a.txt", cwd), folder.join("a.txt"));
        assert_eq!(resolve(" src/a.rs ", cwd), folder.join("src/a.rs"));
        assert_eq!(resolve(folder.join("a.txt").to_str().unwrap(), None), folder.join("a.txt"));
        #[cfg(windows)]
        {
            assert_eq!(resolve(r"\\nas\work\a.txt", cwd), folder.join(r"nas\work\a.txt"));
            assert!(local(r"\\nas\work\a.txt", cwd).is_err_and(|why| why.contains("another computer")));
            let shared = Some(r"\\nas\work\shop");
            assert_eq!(resolve("a.txt", shared), Path::new(r"\\nas\work\shop\a.txt"));
            assert_eq!(resolve(r"\\nas\work\shop\a.txt", shared), Path::new(r"\\nas\work\shop\a.txt"));
        }
    }

    #[test]
    fn a_page_names_its_icon_and_relative_links_resolve() {
        let page = r#"<head><link rel="stylesheet" href="/a.css">
            <LINK REL="shortcut icon" HREF="/favicon.ico">
            <link rel='icon' type='image/png' href='icons/32.png?v=2'></head>"#;
        assert_eq!(
            favicon_href(page, "https://x.test/docs/start").as_deref(),
            Some("https://x.test/docs/icons/32.png?v=2"),
            "a png before an ico"
        );
        assert_eq!(
            favicon_href(r#"<link rel="icon" href="//cdn.test/i.ico">"#, "https://x.test/").as_deref(),
            Some("https://cdn.test/i.ico")
        );
        assert_eq!(
            favicon_href(r#"<link rel=apple-touch-icon href=/touch.png>"#, "https://x.test").as_deref(),
            Some("https://x.test/touch.png")
        );
        assert_eq!(favicon_href("<p>nothing</p>", "https://x.test/"), None);
        assert_eq!(join("https://x.test/a/b", "../c.png").as_deref(), Some("https://x.test/a/../c.png"));
        assert_eq!(join("https://x.test", "data:image/png;base64,AAAA"), None);
        assert_eq!(host_of("https://me:pw@www.x.test:8080/a?b#c"), "www.x.test:8080");
    }

    #[test]
    fn weights_read_in_the_unit_that_fits() {
        assert_eq!(size_label(812), "812 B");
        assert_eq!(size_label(34 * 1024 + 1), "35 KB");
        assert_eq!(size_label(2_500_000), "2.4 MB");
    }

    #[test]
    #[cfg(unix)]
    fn a_special_file_is_not_shown_as_a_regular_file() {
        assert!(local("/dev/null", None).is_err());
    }

    #[test]
    fn a_local_picture_is_kept_and_a_file_or_folder_is_shown_where_it_is() {
        let dir = std::env::temp_dir().join(format!("molly-shown-{}-local", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(dir.join("sub")).unwrap();
        std::fs::write(dir.join("shot.dat"), png(1440, 900)).unwrap();
        std::fs::write(dir.join("notes.txt"), "hello").unwrap();
        let cwd = dir.to_string_lossy().into_owned();
        // A picture is told by its bytes, not its name, and copied.
        let shot = local("shot.dat", Some(&cwd)).unwrap();
        assert_eq!((shot.kind, shot.size, shot.name.as_str()), (ShownKind::Image, Some([1440, 900]), "shot.dat"));
        assert!(is_stored(&shot.target) && std::path::Path::new(&shot.target).is_file());
        assert!(shot.detail.starts_with("1440×900"), "{}", shot.detail);
        let notes = local("notes.txt", Some(&cwd)).unwrap();
        assert_eq!((notes.kind, notes.detail.as_str()), (ShownKind::File, "5 B"));
        assert!(!is_stored(&notes.target), "a file stays where it is");
        assert_eq!(local("sub", Some(&cwd)).unwrap().kind, ShownKind::Folder);
        assert!(local("missing.png", Some(&cwd)).unwrap_err().contains("no file or folder"));
        discard(&shot.target);
        discard(&notes.target);
        assert!(!std::path::Path::new(&shot.target).exists(), "a kept picture goes");
        assert!(dir.join("notes.txt").exists(), "a file that isn't Molly's stays");
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// A one-request web server on this machine.
    fn serve(routes: Vec<(&'static str, &'static str, Vec<u8>)>) -> String {
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = listener.local_addr().unwrap();
        std::thread::spawn(move || {
            for stream in listener.incoming().flatten().take(8) {
                let mut stream = stream;
                let mut buf = [0u8; 2048];
                let n = stream.read(&mut buf).unwrap_or(0);
                let line = String::from_utf8_lossy(&buf[..n]).lines().next().unwrap_or_default().to_owned();
                let hit = routes.iter().find(|(path, ..)| line.contains(&format!(" {path} ")));
                let (status, kind, body) =
                    hit.map_or(("404 Not Found", "text/plain", Vec::new()), |(_, k, b)| ("200 OK", *k, b.clone()));
                let head = format!(
                    "HTTP/1.1 {status}\r\nContent-Type: {kind}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                    body.len()
                );
                use std::io::Write;
                let _ = stream.write_all(head.as_bytes());
                let _ = stream.write_all(&body);
            }
        });
        format!("http://{addr}")
    }

    #[test]
    fn a_picture_url_is_kept_a_web_page_is_a_link_and_a_favicon_is_found_from_the_page() {
        let site = serve(vec![
            ("/logo.png", "image/png", png(64, 64)),
            ("/", "text/html", br#"<link rel="icon" href="/brand/mark.png">"#.to_vec()),
            ("/brand/mark.png", "image/png", png(32, 32)),
            ("/page", "text/html", b"<h1>hi</h1>".to_vec()),
        ]);
        let logo = remote(&format!("{site}/logo.png")).unwrap();
        assert_eq!((logo.kind, logo.size, logo.name.as_str()), (ShownKind::Image, Some([64, 64]), "logo.png"));
        let page = remote(&format!("{site}/page")).unwrap();
        assert_eq!(
            (page.kind, page.name.starts_with("127.0.0.1")),
            (ShownKind::Link, true),
            "a page is a link, its body never read"
        );
        let icon = favicon(&site).unwrap();
        assert_eq!((icon.kind, icon.size), (ShownKind::Image, Some([32, 32])), "the icon the page names, not a guess");
        assert!(remote(&format!("{site}/nothing.png")).is_err());
        assert!(remote("file:///etc/passwd").unwrap_err().contains("http"));
        for p in [logo, icon] {
            discard(&p.target);
        }
    }
}
