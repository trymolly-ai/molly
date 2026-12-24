//! Which files a page may read, and where a download may be written.
//!
//! A path is judged by its text first, since on Windows merely touching `\\host\share` signs the
//! person in there. Then it's opened one part at a time, each inside the one before and never
//! through a link, so nothing can be swapped between the check and the use.

#[cfg(unix)]
#[path = "files/unix.rs"]
mod disk;
#[cfg(windows)]
#[path = "files/windows.rs"]
mod disk;
mod names;

use std::fs::File;
use std::io::{self, ErrorKind};
use std::path::{Path, PathBuf};

pub(crate) use names::unseen;
pub use names::{decoded, is_local, may_read, may_show, path_of, safe_name};

/// Whose rules for paths apply. Tests try every system's on any.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum System {
    Mac,
    Windows,
    Linux,
}

impl System {
    pub const HERE: System = if cfg!(windows) {
        System::Windows
    } else if cfg!(target_os = "macos") {
        System::Mac
    } else {
        System::Linux
    };
}

/// What a file is, by the last part of its name.
pub fn content_type(name: &str) -> &'static str {
    let ending = name.rsplit_once('.').map_or("", |(_, ending)| ending);
    match &*ending.to_ascii_lowercase() {
        "html" | "htm" => "text/html; charset=utf-8",
        "css" => "text/css; charset=utf-8",
        "js" | "mjs" | "cjs" => "text/javascript; charset=utf-8",
        "json" | "map" => "application/json; charset=utf-8",
        "txt" | "log" => "text/plain; charset=utf-8",
        "md" | "markdown" => "text/markdown; charset=utf-8",
        "csv" => "text/csv; charset=utf-8",
        "xml" => "application/xml; charset=utf-8",
        "yaml" | "yml" => "text/yaml; charset=utf-8",
        "svg" => "image/svg+xml",
        "png" => "image/png",
        "jpg" | "jpeg" => "image/jpeg",
        "gif" => "image/gif",
        "webp" => "image/webp",
        "avif" => "image/avif",
        "bmp" => "image/bmp",
        "ico" => "image/x-icon",
        "woff" => "font/woff",
        "woff2" => "font/woff2",
        "ttf" => "font/ttf",
        "otf" => "font/otf",
        "wasm" => "application/wasm",
        "mp4" | "m4v" => "video/mp4",
        "webm" => "video/webm",
        "ogg" | "ogv" => "video/ogg",
        "mp3" => "audio/mpeg",
        "wav" => "audio/wav",
        "pdf" => "application/pdf",
        _ => "application/octet-stream",
    }
}

/// The folder a page may read, with every link on the way followed, or `None` when it would show
/// the page too much: a page reads everything in its folder and below. Use only the answer from
/// then on. Without a known `home` nothing is shown, as it can't be told apart.
pub fn page_folder(folder: &Path, home: Option<&Path>) -> Option<PathBuf> {
    let (asked, home) = (folder.to_str()?, home?.to_str()?);
    if !may_show(asked, home, System::HERE) {
        return None;
    }
    let (_, true_home) = follow(home).ok()?;
    if !may_show(asked, &true_home, System::HERE) {
        return None;
    }
    let (_, found) = follow(asked).ok()?;
    let fits = may_show(&found, home, System::HERE) && may_show(&found, &true_home, System::HERE);
    fits.then(|| found.into())
}

/// Where a download for `path` is written, its folder's links followed. `None` when that isn't an
/// existing folder on this computer, when it's in one of `keep_out`, or when something other than
/// a plain file has the name. `keep_out` is for the browser's own folders: a page that could write
/// there would rewrite its cookies and permissions.
pub fn save_place(path: &Path, keep_out: &[&Path]) -> Option<PathBuf> {
    let path = path.to_str()?;
    if !is_local(path, System::HERE) || path.ends_with(['/', std::path::MAIN_SEPARATOR]) {
        return None;
    }
    let (parent, name) = path.rsplit_once(['/', std::path::MAIN_SEPARATOR])?;
    if name == "." {
        return None;
    }
    // The root itself loses its slash above.
    let (folder, parent) = follow(&format!("{parent}/")).ok()?;
    for keep_out in keep_out {
        let keep_out = keep_out.to_str()?;
        let found = follow(keep_out).map(|(_, found)| found);
        if names::is_in(&parent, keep_out) || found.is_ok_and(|found| names::is_in(&parent, &found)) {
            return None;
        }
    }
    disk::is_free(&folder, name).ok()?.then(|| Path::new(&parent).join(name))
}

/// An open folder, kept open for a tab's life. What's opened inside is found from it and not from
/// its path, so another folder put in its place is never read.
pub struct Folder {
    folder: File,
    path: String,
    id: disk::Id,
}

impl Folder {
    /// Opens what `page_folder` answered. Any link on the way is an error by now.
    pub fn open(folder: &Path) -> io::Result<Folder> {
        let path = folder.to_str().ok_or(ErrorKind::InvalidInput)?;
        let folder = open(path)?;
        Ok(Folder { path: disk::true_path(&folder)?, id: disk::id(&folder)?, folder })
    }

    /// Opens a file to read, by its decoded name inside the folder, with `/` between its parts.
    /// `opened` says it's the page the person opened: its name may start with a dot or look like a
    /// key's. Any other file like that stays unread, as would `.env` for a page saved from the web.
    pub fn file(&self, name: &str, opened: bool) -> io::Result<File> {
        if !may_read(name, opened, System::HERE) {
            return Err(denied("not a page's to read"));
        }
        // The folder that's there now has to be the same, or the page would go on showing one that's gone.
        if disk::id(&open(&self.path)?)? != self.id {
            return Err(ErrorKind::NotFound.into());
        }
        let mut parts: Vec<&str> = name.split('/').collect();
        let last = parts.pop().ok_or(ErrorKind::InvalidInput)?;
        let mut inside = None;
        for part in parts {
            inside = Some(self::inside(inside.as_ref().unwrap_or(&self.folder), part)?);
        }
        let file = disk::file(inside.as_ref().unwrap_or(&self.folder), last)?;
        // The disk may know it under another name: `.ENV`, or Windows' short `SECRET~1`.
        let path = disk::true_path(&file)?;
        let name = names::below(&path, &self.path).ok_or_else(|| denied("moved out of its folder"))?;
        let name = if cfg!(windows) { name.replace('\\', "/") } else { name.to_owned() };
        if may_read(&name, opened, System::HERE) { Ok(file) } else { Err(denied("not a page's to read")) }
    }
}

/// What a name in a folder is.
enum Found {
    Folder(File),
    /// Where the link points, as it's written.
    Link(String),
}

/// The folder called `name` in `parent`, which isn't a link.
fn inside(parent: &File, name: &str) -> io::Result<File> {
    match disk::folder(parent, name)? {
        Found::Folder(folder) => Ok(folder),
        Found::Link(_) => Err(denied("a link")),
    }
}

/// The folder at `path`, without a single link on the way.
fn open(path: &str) -> io::Result<File> {
    if !is_local(path, System::HERE) {
        return Err(denied("not a path on this computer"));
    }
    let mut folder = disk::root(path)?;
    for part in names::parts(path, System::HERE) {
        folder = inside(&folder, part)?;
    }
    Ok(folder)
}

/// The folder at `path` and its true path. A link on the way starts the walk again from the top
/// with its target in place, so that a target is checked just like the path itself.
fn follow(path: &str) -> io::Result<(File, String)> {
    const MOST_LINKS: usize = 8;
    let mut path = path.to_owned();
    'walk: for _ in 0..=MOST_LINKS {
        if !is_local(&path, System::HERE) {
            return Err(denied("not a path on this computer"));
        }
        let mut folder = disk::root(&path)?;
        let parts: Vec<&str> = names::parts(&path, System::HERE).collect();
        for (n, part) in parts.iter().enumerate() {
            match disk::folder(&folder, part)? {
                Found::Folder(inside) => folder = inside,
                Found::Link(to) => {
                    let parent = disk::true_path(&folder)?;
                    path = names::through(&parent, &to, &parts[n + 1..], System::HERE)
                        .ok_or_else(|| denied("a link out of this computer"))?;
                    continue 'walk;
                }
            }
        }
        let found = disk::true_path(&folder)?;
        return if is_local(&found, System::HERE) {
            Ok((folder, found))
        } else {
            Err(denied("not a path on this computer"))
        };
    }
    Err(denied("too many links"))
}

fn denied(why: &'static str) -> io::Error {
    io::Error::new(ErrorKind::PermissionDenied, why)
}
