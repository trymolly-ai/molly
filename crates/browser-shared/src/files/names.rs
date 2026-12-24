//! The rules for paths that need no look at the disk.

use std::path::PathBuf;

use super::System;
use crate::address::percent_decoded;

const LONGEST_PATH: usize = 4096;

/// Marks that turn the direction of text or don't show at all, so a name reads as another.
pub(crate) fn unseen(c: char) -> bool {
    matches!(c, '\u{61c}' | '\u{200e}' | '\u{200f}' | '\u{202a}'..='\u{202e}' | '\u{2066}'..='\u{2069}' | '\u{feff}')
}

/// A name in an address without its percent codes, or `None` when the codes are malformed or hide
/// a separator or a control character.
pub fn decoded(name: &str) -> Option<String> {
    let codes = name.to_ascii_lowercase();
    if ["%2f", "%5c", "%00"].iter().any(|code| codes.contains(code)) {
        return None;
    }
    let name = String::from_utf8(percent_decoded(name)?).ok()?;
    (!name.contains(char::is_control)).then_some(name)
}

/// The path a `file:` address names, or `None` when it names none on this computer.
pub fn path_of(file_url: &str, system: System) -> Option<PathBuf> {
    let (scheme, rest) = file_url.trim().split_once("://")?;
    if !scheme.eq_ignore_ascii_case("file") {
        return None;
    }
    let path = rest.split(['?', '#']).next()?.replace('\\', "/");
    // Anything before the third slash, or a fourth, is another computer.
    let path = path.strip_prefix('/').filter(|path| !path.starts_with('/'))?;
    let mut parts = Vec::new();
    for part in path.split('/') {
        match decoded(part)? {
            part if part.is_empty() || part == "." => {}
            part if part == ".." => drop(parts.pop()?),
            part => parts.push(part),
        }
    }
    if system != System::Windows {
        return Some(format!("/{}", parts.join("/")).into());
    }
    let (drive, parts) = parts.split_first()?;
    if !matches!(drive.as_bytes(), [letter, b':'] if letter.is_ascii_alphabetic())
        || !parts.iter().all(|part| opens_as_written(part))
    {
        return None;
    }
    Some(format!("{drive}/{}", parts.join("/")).into())
}

/// A name for a download that's safe on every system and shows what it is. The page or its server
/// chose `name`, so it may try to look like another or to lead elsewhere.
pub fn safe_name(name: &str) -> String {
    /// In characters. Windows allows 255 UTF-16 units, and Molly adds a number when it's taken.
    const LONGEST: usize = 120;
    /// Linux counts bytes, up to 255.
    const MOST_BYTES: usize = 240;
    let mut start = name.len().saturating_sub(4096);
    while !name.is_char_boundary(start) {
        start += 1;
    }
    let name: String = name[start..]
        .chars()
        .filter(|c| !unseen(*c))
        .map(|c| if c.is_control() || r#"<>:"/\|?*"#.contains(c) { '_' } else { c })
        .collect();
    let name = name.trim_start_matches(' ').trim_end_matches(['.', ' ']);
    // The end stays: it says what kind of file it is.
    let end = |name: &str, longest: usize, most: usize| {
        let mut bytes = 0;
        let kept = name
            .chars()
            .rev()
            .take(longest)
            .take_while(|c| {
                bytes += c.len_utf8();
                bytes <= most
            })
            .count();
        name.char_indices().rev().take(kept).last().map_or(0, |(at, _)| at)
    };
    let name = if name.is_empty() { "file" } else { name[end(name, LONGEST, MOST_BYTES)..].trim_start_matches(' ') };
    if is_device(name) { format!("_{}", &name[end(name, LONGEST - 1, MOST_BYTES - 1)..]) } else { name.to_owned() }
}

/// Whether a path is whole and on this computer, as far as its text says.
pub fn is_local(path: &str, system: System) -> bool {
    let slash = |c: char| c == '/' || c == '\\';
    if path.is_empty() || path.len() > LONGEST_PATH || path.contains(|c: char| c.is_control() || unseen(c)) {
        return false;
    }
    // Two slashes start a server's name, or one of Windows' ways round its own checks.
    if path.starts_with(slash) && path[1..].starts_with(slash) || path.split(slash).any(|part| part == "..") {
        return false;
    }
    if system == System::Windows {
        let whole = matches!(path.as_bytes(), [letter, b':', b'/' | b'\\', ..] if letter.is_ascii_alphabetic());
        return whole && parts(path, system).all(opens_as_written);
    }
    if !path.starts_with('/') {
        return false;
    }
    // Even listing these makes the system call a server.
    let parts: Vec<String> = parts(path, system).take(4).map(str::to_lowercase).collect();
    let parts: Vec<&str> = parts.iter().map(String::as_str).collect();
    !matches!(parts[..], ["net" | "network" | "misc" | "afs", ..] | ["run", "user", _, "gvfs"])
}

/// Whether a page may read a whole folder, as far as its text says. Refused are the system's own
/// folders and those so wide that everything of the person's is in them.
pub fn may_show(folder: &str, home: &str, system: System) -> bool {
    if !is_local(folder, system) || !is_local(home, system) {
        return false;
    }
    let windows = system == System::Windows;
    let slash = |c: char| c == '/' || windows && c == '\\';
    let inner = &folder[if windows { 3 } else { 1 }..];
    let inner = inner.strip_suffix(slash).unwrap_or(inner);
    // This refuses the root of the disk too.
    if inner.split(slash).any(|part| part.is_empty() || part == ".") {
        return false;
    }

    let lower = |path: &str| -> Vec<String> { parts(path, system).map(str::to_lowercase).collect() };
    let names = lower(folder);
    let names: Vec<&str> = names.iter().map(String::as_str).collect();
    let refused = if windows {
        matches!(
            names[..],
            ["users"]
                | [
                    "windows" | "program files" | "program files (x86)" | "programdata" | "system volume information",
                    ..
                ]
        )
    } else {
        matches!(
            names[..],
            ["users" | "home" | "var" | "private"] | ["var", "home"] | ["private", "var"] | ["private", "etc", ..]
        ) || matches!(
            names[0],
            "etc" | "system" | "library" | "usr" | "bin" | "sbin" | "dev" | "proc" | "sys" | "boot" | "root"
        )
    };
    if refused {
        return false;
    }

    if windows && !folder[..1].eq_ignore_ascii_case(&home[..1]) {
        return true;
    }
    // Only Linux takes `documents` for another folder than `Documents`.
    let whole = |path: &str| {
        if system == System::Linux { parts(path, system).map(str::to_owned).collect() } else { lower(path) }
    };
    let (folder, home) = (whole(folder), whole(home));
    if home.starts_with(&folder) {
        return false;
    }
    let Some(inside) = folder.strip_prefix(&home[..]) else { return true };
    let mut inside: Vec<String> = inside.iter().map(|part| part.to_lowercase()).collect();
    // Windows often keeps the person's Desktop and Documents in OneDrive's folder.
    if windows && inside[0].starts_with("onedrive") {
        inside.remove(0);
    }
    let inside: Vec<&str> = inside.iter().map(String::as_str).collect();
    !matches!(
        inside[..],
        [] | ["desktop" | "documents" | "downloads" | "library" | "appdata"] | ["appdata", "local" | "roaming"]
    )
}

/// Whether a page may read the file of this name in its folder, as far as the name says. `opened`
/// is for the page the person opened, which is right in the folder.
pub fn may_read(name: &str, opened: bool, system: System) -> bool {
    if name.is_empty() || name.len() > LONGEST_PATH || name.contains(|c: char| c == '\\' || c.is_control()) {
        return false;
    }
    if matches!(name.as_bytes(), [letter, b':', ..] if letter.is_ascii_alphabetic()) {
        return false;
    }
    if name.split('/').any(|part| {
        part.is_empty() || part == "." || part == ".." || system == System::Windows && !opens_as_written(part)
    }) {
        return false;
    }
    if opened { !name.contains('/') } else { !name.split('/').any(is_secret) }
}

/// Whether a name is hidden or one that keys and passwords are kept under.
fn is_secret(name: &str) -> bool {
    let name = name.to_ascii_lowercase();
    name.starts_with('.')
        || ["id_rsa", "id_dsa", "id_ecdsa", "id_ed25519"].contains(&&*name)
        || matches!(name.split('.').next(), Some("credentials" | "secrets"))
        || [".pem", ".key", ".pfx", ".p12"].iter().any(|ending| name.ends_with(ending))
}

/// Whether Windows opens exactly this name: not another without the dots and spaces at its end,
/// not a stream hidden behind a colon, and not a device.
fn opens_as_written(name: &str) -> bool {
    !name.ends_with(['.', ' ']) && !name.contains([':', '<', '>', '"', '|', '?', '*']) && !is_device(name)
}

/// Whether Windows takes the name for a device, whatever its ending and in any folder.
fn is_device(name: &str) -> bool {
    let name = name.split('.').next().unwrap_or_default().trim_matches(' ').to_ascii_uppercase();
    if ["CON", "PRN", "AUX", "NUL", "CONIN$", "CONOUT$"].contains(&&*name) {
        return true;
    }
    let number = name.strip_prefix("COM").or_else(|| name.strip_prefix("LPT"));
    number.is_some_and(|n| matches!(n.as_bytes(), [b'0'..=b'9']) || ["¹", "²", "³"].contains(&n))
}

/// The names in a path that `is_local` takes, without the drive.
pub(super) fn parts(path: &str, system: System) -> impl Iterator<Item = &str> {
    let windows = system == System::Windows;
    let path = if windows { path.get(3..).unwrap_or_default() } else { path };
    path.split(move |c| c == '/' || windows && c == '\\').filter(|part| !part.is_empty() && *part != ".")
}

/// Whether a path is `folder` or in it. Case is never told apart: it's asked to keep pages out.
pub(super) fn is_in(path: &str, folder: &str) -> bool {
    let parts = |path: &str| -> Vec<String> {
        path.split(['/', '\\']).filter(|part| !part.is_empty() && *part != ".").map(str::to_lowercase).collect()
    };
    parts(path).starts_with(&parts(folder))
}

/// What's left of `path` below `folder`, both as the system wrote them.
pub(super) fn below<'a>(path: &'a str, folder: &str) -> Option<&'a str> {
    let rest = path.strip_prefix(folder)?;
    if folder.ends_with(std::path::MAIN_SEPARATOR) { Some(rest) } else { rest.strip_prefix(std::path::MAIN_SEPARATOR) }
}

/// The whole path when a link in `parent`, itself free of links, leads to `target` and `rest` comes
/// after it. `None` when the target isn't a plain path. The answer still has to pass `is_local`.
pub(super) fn through(parent: &str, target: &str, rest: &[&str], system: System) -> Option<String> {
    let windows = system == System::Windows;
    let slash = |c: char| c == '/' || windows && c == '\\';
    let whole = if is_local(target, system) {
        target.to_owned()
    } else {
        // From the drive's root, another drive's, or a server.
        if target.is_empty() || target.starts_with(slash) || windows && target.contains(':') {
            return None;
        }
        let mut folders: Vec<&str> = parts(parent, system).collect();
        let mut target = target;
        // Only at the start: after another name, which may be a link too, `..` could be anywhere.
        while let Some(rest) = target.strip_prefix("..").filter(|rest| rest.is_empty() || rest.starts_with(slash)) {
            folders.pop()?;
            target = rest.trim_start_matches(slash);
        }
        folders.push(target);
        format!("{}/{}", if windows { &parent[..2] } else { "" }, folders.join("/"))
    };
    Some([&[&*whole], rest].concat().join("/"))
}

/// Whether a drive with this name in Windows' own list of devices is a disk of this computer. A
/// network drive has to be known by its name, since other questions about it already go to its server.
#[cfg(any(windows, test))]
pub(super) fn is_local_device(device: &str) -> bool {
    let device = device.to_lowercase();
    device.starts_with(r"\device\")
        && !["mup", "lanmanredirector", "webdavredirector", "rdpdr"].iter().any(|away| device[8..].starts_with(away))
        && !["hgfs", "vboxminirdr", "vmci"].iter().any(|shared| device.contains(shared))
}

/// Whether a file that Windows keeps in a special way is still only a file: in OneDrive or another
/// cloud folder, compressed, or stored once for several. Links and the rest aren't.
#[cfg(any(windows, test))]
pub(super) fn is_storage(tag: u32) -> bool {
    tag & !0xf000 == 0x9000_001a || matches!(tag, 0x8000_0021 | 0x8000_0017 | 0x8000_0013)
}

/// Where a Windows link leads, from its raw data. `None` for anything that isn't a link to a path.
#[cfg(any(windows, test))]
pub(super) fn link_target(data: &[u8]) -> Option<String> {
    let number = |at: usize| Some(usize::from(u16::from_le_bytes(data.get(at..at + 2)?.try_into().ok()?)));
    // The names of a symbolic link come after its flags, those of a junction right away.
    let names = match u32::from_le_bytes(data.get(..4)?.try_into().ok()?) {
        0xa000_000c => 20,
        0xa000_0003 => 16,
        _ => return None,
    };
    let (start, length) = (names + number(8)?, number(10)?);
    let name: Vec<u16> =
        data.get(start..start + length)?.as_chunks().0.iter().map(|unit| u16::from_le_bytes(*unit)).collect();
    let name = String::from_utf16(&name).ok()?;
    // How Windows writes a whole path for itself. Kept before a server or a disk without a letter,
    // which nothing takes for a path.
    let plain = name.strip_prefix(r"\??\").filter(|name| name.get(1..3) == Some(r":\"));
    Some(plain.unwrap_or(&name).to_owned())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_link_leads_where_its_text_says_or_nowhere() {
        use System::{Linux, Windows};
        let through = |parent: &str, target: &str, system| {
            super::through(parent, target, &["rest"], system).filter(|path| is_local(path, system))
        };
        for (target, found) in [
            ("/srv/a", Some("/srv/a/rest")),
            ("b", Some("/home/ana/b/rest")),
            ("../bob/c", Some("/home/bob/c/rest")),
            ("..", Some("/home//rest")),
            ("../../../x", None),
            ("a/../b", None),
            ("//server/x", None),
            ("", None),
            ("/net/server", None),
            ("../../net/server", None),
            ("/a/../b", None),
        ] {
            assert_eq!(through("/home/ana", target, Linux).as_deref(), found, "{target:?}");
        }
        for (target, found) in [
            (r"D:\a", Some(r"D:\a/rest")),
            (r"..\b", Some("C:/Users/b/rest")),
            ("b", Some("C:/Users/ana/b/rest")),
            (r"\b", None),
            (r"\\server\x", None),
            (r"\??\UNC\server\x", None),
            ("D:b", None),
            (r"\??\Volume{1}\", None),
            (r"D:\..\x", None),
        ] {
            assert_eq!(through(r"C:\Users\ana", target, Windows).as_deref(), found, "{target:?}");
        }
    }

    #[test]
    fn only_a_disk_of_this_computer_is_a_local_device() {
        for device in [r"\Device\HarddiskVolume3", r"\Device\VeraCryptVolumeD"] {
            assert!(is_local_device(device), "{device}");
        }
        for device in [
            r"\??\UNC\server\share",
            r"\Device\Mup\server\share",
            r"\Device\LanmanRedirector\;X:0\server\share",
            r"\DEVICE\WebDavRedirector\x",
            r"\Device\RdpDr\;Z:1\tsclient\c",
            r"\Device\hgfs\;Z:0\vmware-host",
            r"\Device\VBoxMiniRdr\;E:\vboxsvr\x",
            r"\??\C:\folder",
            "",
        ] {
            assert!(!is_local_device(device), "{device}");
        }
    }

    #[test]
    fn only_storage_marks_leave_a_file_a_file() {
        for tag in [0x9000_001a, 0x9000_101a, 0x9000_f01a, 0x8000_0021, 0x8000_0017, 0x8000_0013] {
            assert!(is_storage(tag), "{tag:x}");
        }
        for tag in [
            0,
            0xa000_000c,
            0xa000_0003,
            0xa000_001d,
            0xa000_0019,
            0x8000_001b,
            0x8000_0023,
            0x9000_001c,
            0x9001_001a,
            u32::MAX,
        ] {
            assert!(!is_storage(tag), "{tag:x}");
        }
    }

    #[test]
    fn a_windows_link_is_read_from_its_data() {
        let data = |tag: u32, flags: usize, target: &str| {
            let name: Vec<u8> = target.encode_utf16().flat_map(u16::to_le_bytes).collect();
            let mut data = tag.to_le_bytes().to_vec();
            data.extend([0; 4]);
            data.extend(0_u16.to_le_bytes());
            data.extend((name.len() as u16).to_le_bytes());
            data.extend(vec![0; 4 + flags]);
            data.extend(name);
            data
        };
        assert_eq!(link_target(&data(0xa000_0003, 0, r"\??\C:\a b")).as_deref(), Some(r"C:\a b"));
        assert_eq!(link_target(&data(0xa000_000c, 4, r"..\b")).as_deref(), Some(r"..\b"));
        assert_eq!(link_target(&data(0xa000_0003, 0, r"\??\Volume{1}\")).as_deref(), Some(r"\??\Volume{1}\"));
        assert_eq!(link_target(&data(0xa000_000c, 4, r"\??\UNC\server\x")).as_deref(), Some(r"\??\UNC\server\x"));
        assert_eq!(link_target(&data(0xa000_001d, 0, r"\??\C:\a")), None);
        let whole = data(0xa000_000c, 4, r"C:\folder");
        for length in 0..whole.len() {
            assert_eq!(link_target(&whole[..length]), None);
        }
    }

    #[test]
    fn a_folder_isnt_taken_for_its_neighbour() {
        assert!(is_in("/home/ana/Profile/x", "/home/ana/profile") && is_in("/a", "/a/"));
        assert!(!is_in("/home/ana/profile2", "/home/ana/profile"));
        if cfg!(unix) {
            assert_eq!(below("/a/b/c", "/a/b"), Some("c"));
            assert_eq!(below("/a/bc", "/a/b"), None);
            assert_eq!(below("/a", "/"), Some("a"));
        }
    }
}
