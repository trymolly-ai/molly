//! Pictures a view shows from a file (the Files viewer, a shown picture, a marked-up
//! screenshot). The image cache keeps a picture only while something draws it, and a view
//! drops its handle when it returns, so on a slow machine a decode can be dropped before its
//! worker starts and the view waits forever. A picture still loading is held here instead,
//! from the poll after a view asked for it until the view has drawn it once. One that can't be
//! drawn is remembered, because no view holds it: asked for anew each time the view is built,
//! its place would blink between loading and its name.

use std::cell::RefCell;
use std::collections::HashMap;
use std::path::Path;
use std::time::{Duration, Instant};

use crate::state::Molly;

/// A local picture is decoded down to the room it's shown in, so a large camera photo or scan
/// (up to 100 megapixels, 20,000 pixels a side) opens instead of being refused at Rune's
/// default 8,192 pixels.
const LARGE: rune::ImageLimits = rune::ImageLimits::new()
    .with_max_source_side(20_000)
    .with_max_source_pixels(100_000_000)
    .with_max_source_alloc(400 << 20);

/// The image cache tells pictures apart by path, size and limits, not by what's in the file, so
/// a newer version of one gets a limit of its own.
const fn limits(version: u8) -> rune::ImageLimits {
    LARGE.with_max_source_alloc((400 << 20) + version as u64)
}

#[derive(Default)]
pub struct Pictures {
    /// Asked for by views since the last poll, still loading: path, decode size in points and version.
    wanted: RefCell<Vec<(String, f32, u8)>>,
    /// Held while loading; `true` once it landed and the view was asked to draw it.
    held: Vec<(String, f32, u8, rune::Image, bool)>,
    /// Those that couldn't be drawn.
    failed: RefCell<Vec<Failed>>,
    pub(crate) external: HashMap<(usize, String), Option<rune::Image>>,
}

struct Failed {
    path: String,
    size: f32,
    version: u8,
    image: rune::Image,
    /// The file as it was, and when that was last looked at.
    file: Option<(u64, std::time::SystemTime)>,
    looked: Instant,
}

/// How long a file that couldn't be drawn goes without another look.
const LOOK: Duration = Duration::from_secs(1);

/// The file that couldn't be drawn. One written this moment may be whole by now, so it isn't
/// taken for the one that failed.
fn stamp_failed(path: &str) -> Option<(u64, std::time::SystemTime)> {
    stamp(path).filter(|(_, at)| !at.elapsed().is_ok_and(|ago| ago < 2 * LOOK))
}

/// What tells a file apart from the same one written again.
fn stamp(path: &str) -> Option<(u64, std::time::SystemTime)> {
    let file = std::fs::metadata(path).ok()?;
    Some((file.len(), file.modified().ok()?))
}

pub(crate) fn local_reply_image(src: &str, cwd: Option<&str>) -> Option<String> {
    let path = if let Some(path) = src.strip_prefix("file://") {
        let path = path.strip_prefix("localhost/").map_or(path.to_owned(), |p| format!("/{p}"));
        if !path.starts_with('/') {
            return None;
        }
        #[cfg(windows)]
        let path = if path.as_bytes().get(2) == Some(&b':') { path[1..].to_owned() } else { path };
        path
    } else {
        src.to_owned()
    };
    let path = crate::percent::decode(&path);
    let path = Path::new(&path);
    let folder = cwd.map(Path::new);
    if crate::other_computers::outside(&folder.unwrap_or(Path::new("")).join(path), folder) {
        return None;
    }
    let workspace = cwd.and_then(|dir| Path::new(dir).canonicalize().ok());
    let full = if path.is_absolute() { path.to_owned() } else { workspace.as_ref()?.join(path) };
    let full = full.canonicalize().ok()?;
    let allowed = workspace
        .into_iter()
        .chain(
            [crate::shown::shown_dir(), crate::agent::pasted_dir()]
                .into_iter()
                .flatten()
                .filter_map(|root| root.canonicalize().ok()),
        )
        .any(|root| full.starts_with(root));
    (allowed && full.is_file()).then(|| full.to_string_lossy().into_owned())
}

pub(crate) fn external_reply_image(src: &str) -> bool {
    src.parse::<ureq::http::Uri>().is_ok_and(|url| {
        url.scheme_str() == Some("https") && url.authority().is_some_and(|a| !a.as_str().contains('@'))
    })
}

impl Pictures {
    /// The picture that couldn't be drawn, until its file has changed.
    fn still_failed(&self, path: &str, size: f32, version: u8) -> Option<rune::Image> {
        let mut failed = self.failed.borrow_mut();
        let at = failed.iter().position(|f| f.path == path && f.size == size && f.version == version)?;
        let f = &mut failed[at];
        if f.looked.elapsed() >= LOOK {
            f.looked = Instant::now();
            if stamp(path) != f.file {
                failed.remove(at);
                return None;
            }
        }
        Some(f.image.clone())
    }
}

impl Molly {
    pub(crate) fn load_reply_image(&mut self, thread: usize, url: String) {
        let key = (thread, url.clone());
        if !external_reply_image(&url) || self.pictures.external.contains_key(&key) {
            return;
        }
        self.pictures.external.insert(key.clone(), None);
        let pending_key = key.clone();
        if !self.try_spawn_job(move || {
            let fetched = (|| {
                let agent = safe_download::client(&url)
                    .https_only(true)
                    .timeout_global(Some(std::time::Duration::from_secs(12)))
                    .build()
                    .new_agent();
                let mut res = agent.get(&url).call().ok()?;
                let bytes = res.body_mut().with_config().limit(12 << 20).read_to_vec().ok()?;
                crate::shown::sniff(&bytes)?;
                Some(bytes)
            })();
            Box::new(move |s| {
                let image = s.images.load_scaled(fetched.unwrap_or_default(), 360.0, s.ui_scale);
                if let Some(pending) = s.pictures.external.get_mut(&pending_key) {
                    *pending = Some(image);
                }
            })
        }) {
            self.pictures.external.insert(key, Some(self.images.load(Vec::<u8>::new())));
        }
    }

    /// The picture at `path`, decoded to fit `size` points: held until it lands when it's
    /// still loading.
    pub fn picture(&self, path: &str, size: f32) -> rune::Image {
        self.picture_version(path, size, 0)
    }

    /// `picture`, for a file that can change while it's shown: each `version` decodes anew.
    pub fn picture_version(&self, path: &str, size: f32, version: u8) -> rune::Image {
        if let Some(image) = self.pictures.still_failed(path, size, version) {
            return image;
        }
        let image = self.images.file_scaled_with_limits(path, size, self.ui_scale, limits(version));
        if !image.is_ready() {
            let mut wanted = self.pictures.wanted.borrow_mut();
            if !wanted.iter().any(|(p, s, v)| p == path && *s == size && *v == version) {
                wanted.push((path.to_owned(), size, version));
            }
        } else if image.error().is_some() {
            self.pictures.failed.borrow_mut().push(Failed {
                path: path.to_owned(),
                size,
                version,
                image: image.clone(),
                file: stamp_failed(path),
                looked: Instant::now(),
            });
        }
        image
    }

    /// Whether every picture and drawing a view asked for has landed.
    pub(crate) fn pictures_landed(&self) -> bool {
        self.pictures.wanted.borrow().is_empty() && self.pictures.held.is_empty() && self.drawings.landed()
    }

    /// Holds the pictures views asked for, and rebuilds the view when one lands. A landed one
    /// is let go a poll later, once the view that draws it holds it itself.
    pub fn sync_pictures(&mut self) -> bool {
        let p = &mut self.pictures;
        // Pictures from the web are held for the chat that shows them, and go with it.
        if !p.external.is_empty() {
            p.external.retain(|(chat, _), _| self.threads.iter().any(|t| t.id == *chat));
        }
        p.held.retain(|(.., landed)| !landed);
        for (path, size, version) in p.wanted.take() {
            if !p.held.iter().any(|(hp, hs, hv, ..)| *hp == path && *hs == size && *hv == version) {
                let image = self.images.file_scaled_with_limits(&path, size, self.ui_scale, limits(version));
                p.held.push((path, size, version, image, false));
            }
        }
        let mut changed = self.drawings.sync();
        for (.., image, landed) in &mut p.held {
            if image.is_ready() {
                *landed = true;
                changed = true;
            }
        }
        changed
    }
}

#[cfg(test)]
mod tests {
    use crate::state::Molly;

    #[test]
    fn a_loading_picture_is_held_until_the_view_draws_it() {
        let dir = std::env::temp_dir().join(format!("molly-pictures-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("dot.svg");
        // Enough in it that it can't land between asking for it and looking.
        let dots = r#"<rect width="4" height="4"/>"#.repeat(20_000);
        std::fs::write(&path, format!(r#"<svg xmlns="http://www.w3.org/2000/svg" width="4" height="4">{dots}</svg>"#))
            .unwrap();
        let path = path.to_string_lossy().into_owned();
        let mut s = Molly::default();
        let image = s.picture(&path, 64.0);
        drop(image);
        assert_eq!(s.pictures.wanted.borrow().len(), 1, "a view asked for it while it loads");
        let mut landed = false;
        // Drawing that many takes seconds on a busy machine. It ends as soon as the picture lands.
        let patience = std::time::Duration::from_secs(30);
        let asked = std::time::Instant::now();
        while !landed && asked.elapsed() < patience {
            landed = s.sync_pictures();
            std::thread::sleep(std::time::Duration::from_millis(5));
        }
        assert!(landed, "the held decode finishes even though the view let go");
        assert!(s.picture(&path, 64.0).is_ready(), "the view gets the landed picture back");
        assert!(!s.sync_pictures() && s.pictures.held.is_empty(), "then it's let go");

        // Wider than Rune's default 8,192 pixels, as a panorama or a large camera photo is.
        let (w, h) = (9000u32, 32u32);
        let png = rune::FramePixels { width: w, height: h, scale: 1.0, rgba: vec![200u8; (w * h * 4) as usize].into() }
            .to_png()
            .unwrap();
        let wide = dir.join("wide.png");
        std::fs::write(&wide, png).unwrap();
        let wide = wide.to_string_lossy().into_owned();
        // Kept, as a view would: it can be ready at once, and then nothing lands.
        let image = s.picture(&wide, 512.0);
        let asked = std::time::Instant::now();
        while !image.is_ready() && asked.elapsed() < patience {
            s.sync_pictures();
            std::thread::sleep(std::time::Duration::from_millis(5));
        }
        assert!(image.is_ready() && image.error().is_none(), "a large picture opens, scaled to its room");
        assert!(image.intrinsic_size().is_some_and(|[w, h]| w > h && h > 0.0), "drawn in proportion");
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// Each is drawn from its own pixels, up to a few megabytes, for as long as it's held.
    #[test]
    fn pictures_from_the_web_go_with_the_chat_that_showed_them() {
        let mut s = crate::tests::hermetic();
        for id in 1..=2 {
            s.threads.push(crate::thread::Thread::new(id, "Pictures".into(), None));
            let image = s.images.rgba(720, 540, vec![200; 720 * 540 * 4]);
            s.pictures.external.insert((id, "https://example.com/a.png".into()), Some(image));
        }
        s.delete_thread(1);
        s.sync_pictures();
        let held: Vec<usize> = s.pictures.external.keys().map(|(id, _)| *id).collect();
        assert_eq!(held, [2], "a deleted chat's pictures are still held");
    }

    /// A picture that was deleted, or was still being written, as the view is built over and over.
    #[test]
    fn one_that_cant_be_drawn_doesnt_load_again_until_its_file_changes() {
        let dir = std::env::temp_dir().join(format!("molly-pictures-gone-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let file = dir.join("shot.png");
        let path = file.to_string_lossy().into_owned();
        let mut s = Molly::default();
        let lands = |s: &mut Molly| {
            // Kept, as a view keeps what it draws.
            let mut image = s.picture(&path, 64.0);
            let asked = std::time::Instant::now();
            while !image.is_ready() && asked.elapsed().as_secs() < 30 {
                s.sync_pictures();
                std::thread::sleep(std::time::Duration::from_millis(5));
                image = s.picture(&path, 64.0);
            }
            for _ in 0..3 {
                s.sync_pictures();
            }
            image
        };
        assert!(lands(&mut s).error().is_some());
        for _ in 0..20 {
            assert!(s.picture(&path, 64.0).error().is_some(), "it goes on saying so, and never loads in between");
            assert!(!s.sync_pictures(), "nothing to draw anew");
        }

        std::fs::write(
            &file,
            rune::FramePixels { width: 4, height: 4, scale: 1.0, rgba: vec![200u8; 64].into() }.to_png().unwrap(),
        )
        .unwrap();
        for f in s.pictures.failed.get_mut() {
            f.looked -= super::LOOK;
        }
        let image = lands(&mut s);
        assert!(image.is_ready() && image.error().is_none(), "once the file is there, it's drawn");
        assert!(s.pictures.failed.get_mut().is_empty());
        let _ = std::fs::remove_dir_all(&dir);
    }
}
