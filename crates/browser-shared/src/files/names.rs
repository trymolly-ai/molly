//! The rules for paths that need no look at the disk.

use std::path::PathBuf;

use super::System;
use crate::address::percent_decoded;

/// Linux takes no longer one (`PATH_MAX`), and nobody has one on the others.
const LONGEST_PATH: usize = 4096;

/// Marks that make a name read as another. These are all with Unicode's property `Bidi_Control`,
/// which turn the text after them around, and U+FEFF, which some programs drop from the start of a
/// text, so that they'd see another name than was checked. Others that don't show are part of
/// honest names: the joiners in Persian and in emoji, the word breaks of Thai.
pub fn unseen(c: char) -> bool {
    matches!(c, '\u{61c}' | '\u{200e}' | '\u{200f}' | '\u{202a}'..='\u{202e}' | '\u{2066}'..='\u{2069}' | '\u{feff}')
}

/// A name in an address without its percent codes, or `None` when the codes are malformed or hide
/// a separator or a control character.
pub fn decoded(name: &str) -> Option<String> {
    let codes = name.to_ascii_lowercase();
    if ["%2f", "%5c", "%00"].iter().any(|code| codes.contains(code)) {
        return None;
    }
    let name = String::from_utf8(percent_decoded(name.as_bytes())?).ok()?;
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
/// chose `name`, so it may try to look like another or to lead elsewhere. The rules are those of
/// Microsoft's "Naming Files", the strictest there are.
pub fn safe_name(name: &str) -> String {
    /// What Molly adds when the name is taken.
    const NUMBER: usize = " (999)".len();
    /// Half of the 260 characters that Windows allows a path. More, and a folder with a long name
    /// has no room for the file; less, and more names lose their start.
    const MOST: usize = 260 / 2 - NUMBER;
    /// Linux and macOS allow a name 255 bytes, and a letter can have four.
    const MOST_BYTES: usize = 255 - NUMBER;
    let mut bytes = 0;
    // From the end, which stays: it says what kind of file it is.
    let mut kept: Vec<char> = name
        .chars()
        .rev()
        .filter(|c| !unseen(*c))
        // Not dropped, or `a/b` would read as `ab`. Every system takes a `_`, and none for a sign.
        .map(|c| if c.is_control() || r#"<>:"/\|?*"#.contains(c) { '_' } else { c })
        .skip_while(|c| matches!(c, '.' | ' '))
        // Less than the most, for the sign in front of a device's name.
        .take(MOST - 1)
        .take_while(|c| {
            bytes += c.len_utf8();
            bytes < MOST_BYTES
        })
        .collect();
    while kept.last() == Some(&' ') {
        kept.pop();
    }
    let name: String = kept.iter().rev().collect();
    match &*name {
        "" => "download".into(),
        _ if is_device(&name) => format!("_{name}"),
        _ => name,
    }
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
    // Folders in which a name is a server's, or stands for one, so that a mere look at it calls that
    // server. What's mounted anywhere else is known by its kind once it's open.
    let parts: Vec<String> = parts(path, system).take(4).map(str::to_lowercase).collect();
    let parts: Vec<&str> = parts.iter().map(String::as_str).collect();
    match parts[..] {
        // The automounter's, as Linux and macOS set it up.
        ["net" | "misc" | "network", ..] => false,
        ["home", ..] if system == System::Mac => false,
        // The Andrew File System's cells, by the kernel's documentation.
        ["afs", ..] => false,
        // Where GNOME, by gvfsd-fuse(1), and KDE put the servers opened in their file managers.
        ["run", "user", _, name] => name != "gvfs" && !name.starts_with("kio-fuse"),
        _ => true,
    }
}

/// Whether a page may read a whole folder, as far as its text says. It would read what's below it
/// too, so a folder has to be one of the person's own and hold only a part of what they have.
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

    // Never told apart by case, which at worst refuses a neighbour on Linux.
    let lower = |path: &str| -> Vec<String> { parts(path, system).map(str::to_lowercase).collect() };
    let (names, at_home) = (lower(folder), lower(home));
    let names: Vec<&str> = names.iter().map(String::as_str).collect();
    if if windows { is_of_windows(&names) } else { is_of_unix(&names) } {
        return false;
    }
    let same_disk = !windows || folder[..1].eq_ignore_ascii_case(&home[..1]);
    if !same_disk || names.iter().zip(&at_home).any(|(name, home)| name != home) {
        return true;
    }
    // What's shorter than the home's own path is around it, with other people's in it.
    names.get(at_home.len()..).is_some_and(|inside| !is_wide(inside, windows))
}

/// Whether a folder on a Windows disk is the system's, or that of everyone's homes. The names are
/// those of Microsoft's Known Folders, in small letters.
fn is_of_windows(folder: &[&str]) -> bool {
    let Some(first) = folder.first() else { return true };
    folder == ["users"]
        // `Program Files (x86)` and `(Arm)`; `$Recycle.Bin` and what an update unpacks.
        || first.starts_with("program files")
        || first.starts_with('$')
        || ["windows", "windows.old", "programdata", "system volume information"].contains(first)
}

/// The same on macOS and Linux, by Apple's File System Programming Guide and file-hierarchy(7).
/// Other disks, `/tmp`, `/srv`, `/opt` and `/var/www` hold people's pages.
fn is_of_unix(folder: &[&str]) -> bool {
    // Where macOS really keeps its `/etc`, `/var` and `/tmp`.
    let folder = folder.strip_prefix(&["private"]).unwrap_or(folder);
    match folder {
        [] | ["users" | "home" | "var" | "run"] | ["var", "home"] | ["run", _] => true,
        // Programs and what they need.
        ["bin" | "sbin" | "usr" | "lib" | "lib32" | "lib64" | "system" | "library", ..] => true,
        // Starting up, everyone's settings and the administrator's home.
        ["boot" | "efi" | "etc" | "root", ..] => true,
        // No files at all but the running system, with ways round this such as `/proc/self/cwd`.
        ["dev" | "proc" | "sys", ..] => true,
        _ => false,
    }
}

/// Whether a folder, by its path in the person's home, holds all there is of something: the home
/// itself, where files of every kind gather, and what programs keep, such as keys and mail.
fn is_wide(inside: &[&str], windows: bool) -> bool {
    match inside {
        // It can take over Desktop and Documents, and a company's has more to its name.
        [first, rest @ ..] if windows && first.starts_with("onedrive") => is_wide(rest, false),
        [] | ["desktop" | "documents" | "downloads"] => true,
        ["library" | "appdata"] | ["library" | "appdata", _] => true,
        [name] => name.starts_with('.'),
        _ => false,
    }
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

/// Whether a file or folder is hidden, or by its name keeps keys or passwords. What pages are made
/// of isn't taken for a copy of a key: `public.key.html` is a page.
fn is_secret(name: &str) -> bool {
    let name = name.to_lowercase();
    // `server.key~` is what an editor leaves of `server.key`.
    let name = name.trim_end_matches(['~', '.', ' ']);
    let mut parts = name.split('.');
    let first = parts.next().unwrap_or_default();
    // A dot in front hides it: `.env`, `.git`, `.ssh`, `.npmrc`.
    if first.is_empty() || matches!(first, "credentials" | "secrets") {
        return true;
    }
    let endings: Vec<&str> = parts.collect();
    if endings.last().is_some_and(|ending| is_key(ending)) {
        return true;
    }
    // `server.key.bak`, and SSH's `id_ed25519_work`, but not the half that's for others.
    let known = super::content_type(name) != "application/octet-stream";
    let ssh = first.strip_prefix("id_").is_some_and(|kind| {
        // The kinds of key in RFC 4253, 5656 and 8709.
        ["rsa", "dsa", "ecdsa", "ed25519"].iter().any(|known| kind.starts_with(known))
    });
    !known && (endings.iter().any(|ending| is_key(ending)) || ssh && endings.last() != Some(&"pub"))
}

/// Whether files with this ending hold private keys: as text (RFC 7468), alone (RFC 5958), with
/// their certificate (RFC 7292), in Java's and Android's stores, and PuTTY's.
fn is_key(ending: &str) -> bool {
    matches!(ending, "pem" | "key" | "p8" | "p12" | "pfx" | "jks" | "keystore" | "ppk")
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

/// Whether a file that Windows keeps in a special way is still only a file. Of the tags in Microsoft's
/// list (MS-FSCC 2.1.2.1), these say how the bytes of this one file are kept. The others are links,
/// things that aren't files, what only servers and containers have, and what's no longer used.
#[cfg(any(windows, test))]
pub(super) fn is_storage(tag: u32) -> bool {
    /// In OneDrive or another cloud folder. The 16 there are differ in `CLOUD_MASK`.
    const CLOUD: u32 = 0x9000_001a;
    const CLOUD_MASK: u32 = 0xf000;
    /// Stored once for several files with the same in them.
    const DEDUP: u32 = 0x8000_0013;
    /// Compressed, as Windows does with programs.
    const WOF: u32 = 0x8000_0017;
    tag & !CLOUD_MASK == CLOUD || tag == DEDUP || tag == WOF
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
    fn only_storage_marks_leave_a_file_a_file() {
        for tag in [0x9000_001a, 0x9000_101a, 0x9000_f01a, 0x8000_0017, 0x8000_0013] {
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
            // No longer used, by the list, and variants there are none of.
            0x8000_0021,
            0x8000_1013,
            0x8000_1017,
            // For servers: DFS, NFS, single-instance storage.
            0x8000_000a,
            0x8000_0014,
            0x8000_0007,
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
