//! Where designs are kept: `designs/<id>.html`, and `designs/<id>-<w>x<h>.png` for how one looks.
//! An id is a hash of the page's text, so a page never changes and is kept once however many
//! cards show it.

use std::cell::RefCell;
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, Instant, SystemTime};

use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

/// Most bytes of HTML one design holds.
pub(crate) const MAX_PAGE: usize = 2_000_000;
/// How long a picture is kept.
const KEPT: Duration = Duration::from_secs(30 * 24 * 60 * 60);
/// How long a page whose file was gone goes without another look. A card asks on every frame.
const AGAIN: Duration = Duration::from_secs(1);

/// One page, by what's in it: 32 hex digits. Anything else read from a file is no page.
#[derive(Clone, Debug, Default, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(transparent)]
pub(crate) struct PageId(String);

impl PageId {
    pub fn of(html: &str) -> PageId {
        PageId(Sha256::digest(html.as_bytes())[..16].iter().map(|b| format!("{b:02x}")).collect())
    }

    /// Whether it can name a file here.
    pub fn is_sound(&self) -> bool {
        self.0.len() == 32 && self.0.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'))
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }
}

pub(crate) struct Store {
    dir: Option<PathBuf>,
    /// Pages read or written in this run.
    read: RefCell<HashMap<PageId, Arc<str>>>,
    /// When the file of each other page was last looked for.
    gone: RefCell<HashMap<PageId, Instant>>,
    /// The sizes each page has a picture of, the latest last. Read from the folder once.
    pictures: RefCell<Option<HashMap<PageId, Vec<[u32; 2]>>>>,
}

/// A size the way a picture's name says it.
fn whole(size: [f32; 2]) -> [u32; 2] {
    size.map(|v| v.round() as u32)
}

impl Default for Store {
    fn default() -> Self {
        Store { dir: dir(), read: RefCell::default(), gone: RefCell::default(), pictures: RefCell::default() }
    }
}

impl Store {
    /// The designs in another Molly's folder.
    pub fn at(dir: PathBuf) -> Store {
        Store { dir: Some(dir), ..Store::default() }
    }

    pub fn dir(&self) -> Option<&Path> {
        self.dir.as_deref()
    }
}

/// Scenes and tests have a place of their own.
fn dir() -> Option<PathBuf> {
    if cfg!(test) || rune::is_headless() {
        return Some(std::env::temp_dir().join(format!(
            "molly-designs-{}-{:?}",
            std::process::id(),
            std::thread::current().id()
        )));
    }
    rune::dirs::AppDirs::new(crate::store::APP_ID).map(|d| d.data().join("designs"))
}

/// A picture, written whole or not at all. One a power cut takes is made again.
pub(crate) fn write(path: &Path, bytes: &[u8]) -> std::io::Result<()> {
    let part = path.with_extension("part");
    std::fs::write(&part, bytes)?;
    std::fs::rename(&part, path)
}

/// A page, on the disk itself before it takes its name: nothing else has a copy.
fn write_page(path: &Path, html: &str) -> std::io::Result<()> {
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir)?;
    }
    let part = path.with_extension("part");
    let mut file = std::fs::File::create(&part)?;
    std::io::Write::write_all(&mut file, html.as_bytes())?;
    file.sync_all()?;
    std::fs::rename(&part, path)
}

impl Store {
    /// Keeps `html` and says which page it is.
    pub fn keep(&self, html: &str) -> Result<PageId, String> {
        if html.trim().is_empty() {
            return Err("there's nothing in it.".into());
        }
        if html.len() > MAX_PAGE {
            return Err(format!("that's {} KB; a design holds {} KB.", html.len() / 1000, MAX_PAGE / 1000));
        }
        let id = PageId::of(html);
        let path = self.file(&id).ok_or("Molly has nowhere to keep it.")?;
        // One a full disk or a power cut left damaged is written again.
        if std::fs::read(&path).ok().as_deref() != Some(html.as_bytes()) {
            write_page(&path, html).map_err(|e| format!("it couldn't be saved: {e}."))?;
        }
        self.read.borrow_mut().insert(id.clone(), html.into());
        Ok(id)
    }

    /// The page's HTML; `None` while its file is gone. It can come back, as from a backup.
    pub fn html(&self, id: &PageId) -> Option<Arc<str>> {
        if let Some(kept) = self.read.borrow().get(id) {
            return Some(kept.clone());
        }
        if self.gone.borrow().get(id).is_some_and(|at| at.elapsed() < AGAIN) {
            return None;
        }
        let html: Option<Arc<str>> = self.file(id).and_then(|path| std::fs::read_to_string(path).ok()).map(Into::into);
        match &html {
            Some(html) => drop(self.read.borrow_mut().insert(id.clone(), html.clone())),
            None => drop(self.gone.borrow_mut().insert(id.clone(), Instant::now())),
        }
        html
    }

    /// The page's own file.
    pub fn file(&self, id: &PageId) -> Option<PathBuf> {
        id.is_sound().then(|| self.dir.as_ref().map(|dir| dir.join(format!("{}.html", id.as_str()))))?
    }

    /// Where the picture of the page `size` large is kept, whether or not there is one yet.
    pub fn picture(&self, id: &PageId, size: [f32; 2]) -> Option<PathBuf> {
        let [w, h] = whole(size);
        id.is_sound().then(|| self.dir.as_ref().map(|dir| dir.join(format!("{}-{w}x{h}.png", id.as_str()))))?
    }

    pub fn keep_picture(&self, id: &PageId, size: [f32; 2], png: &[u8]) -> Option<PathBuf> {
        let path = self.picture(id, size)?;
        std::fs::create_dir_all(path.parent()?).ok()?;
        write(&path, png).ok()?;
        self.have_picture(id, size);
        Some(path)
    }

    /// The picture of the page `size` large is in its place now.
    pub fn have_picture(&self, id: &PageId, size: [f32; 2]) {
        self.with_pictures(|all| {
            let sizes = all.entry(id.clone()).or_default();
            sizes.retain(|had| *had != whole(size));
            sizes.push(whole(size));
        });
    }

    /// The picture of the page `size` large, or until there is one its latest of another size.
    /// With the size it is of.
    pub fn pictured(&self, id: &PageId, size: [f32; 2]) -> Option<(String, [f32; 2])> {
        let there = self.with_pictures(|all| {
            let sizes = all.get(id)?;
            sizes.iter().find(|had| **had == whole(size)).or(sizes.last()).copied()
        })?;
        let there = there.map(|v| v as f32);
        Some((self.picture(id, there)?.to_string_lossy().into_owned(), there))
    }

    fn with_pictures<R>(&self, with: impl FnOnce(&mut HashMap<PageId, Vec<[u32; 2]>>) -> R) -> R {
        let mut pictures = self.pictures.borrow_mut();
        with(pictures.get_or_insert_with(|| {
            let mut all: HashMap<PageId, Vec<[u32; 2]>> = HashMap::new();
            let files = self.dir.as_ref().and_then(|dir| std::fs::read_dir(dir).ok());
            for (id, size) in files
                .into_iter()
                .flatten()
                .flatten()
                .filter_map(|file| pictured_in(&file.file_name().to_string_lossy()))
            {
                all.entry(id).or_default().push(size);
            }
            all
        }))
    }

    /// When the page was made.
    pub fn made(&self, id: &PageId) -> Option<i64> {
        let made = self.file(id)?.metadata().and_then(|m| m.modified()).ok()?;
        made.duration_since(SystemTime::UNIX_EPOCH).ok().map(|d| d.as_secs() as i64)
    }

    /// Looks for pictures anew the next time one is wanted.
    pub fn forget_pictures(&self) {
        self.pictures.take();
    }
}

/// Removes pictures older than `KEPT`: one still wanted is taken again. Pages stay, however old:
/// they are the person's, and small.
pub(crate) fn sweep() {
    let Some(files) = dir().and_then(|dir| std::fs::read_dir(dir).ok()) else { return };
    let now = SystemTime::now();
    for file in files.flatten() {
        let old = file
            .metadata()
            .and_then(|m| m.modified())
            .ok()
            .and_then(|at| now.duration_since(at).ok())
            .is_some_and(|age| age > KEPT);
        if old && pictured_in(&file.file_name().to_string_lossy()).is_some() {
            let _ = std::fs::remove_file(file.path());
        }
    }
}

/// The page and size a picture's file name says.
fn pictured_in(name: &str) -> Option<(PageId, [u32; 2])> {
    let (id, size) = name.strip_suffix(".png")?.split_once('-')?;
    let (w, h) = size.split_once('x')?;
    let id = PageId(id.to_owned());
    let size = [w.parse().ok()?, h.parse().ok()?];
    id.is_sound().then_some((id, size))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_design_is_back_once_its_file_is() {
        let dir = std::env::temp_dir().join(format!("molly-design-back-{}", uuid::Uuid::now_v7()));
        let id = Store::at(dir.clone()).keep("<h1>Tides</h1>").unwrap();
        let store = Store::at(dir.clone());
        let (file, away) = (store.file(&id).unwrap(), dir.join("away"));
        std::fs::rename(&file, &away).unwrap();
        assert_eq!(store.html(&id), None);
        std::fs::rename(&away, &file).unwrap();
        assert_eq!(store.html(&id), None, "it isn't looked for on every frame");
        std::thread::sleep(AGAIN);
        assert_eq!(store.html(&id).as_deref(), Some("<h1>Tides</h1>"));
        // Once read, it no longer needs the file.
        std::fs::remove_dir_all(dir).unwrap();
        assert!(store.html(&id).is_some());
    }
}
