//! Files on a board. A look at the disk now and then, off the UI thread, says which are there:
//! drawing only reads what the last one found, and a file that comes back shows itself again.

use std::cell::RefCell;
use std::collections::hash_map::Entry;
use std::collections::{BTreeSet, HashMap};
use std::path::Path;
use std::sync::mpsc::{Receiver, TryRecvError, channel};
use std::time::Duration;

use rune::{El, SurfaceFit, Tx, col, icon, row};
use rune_kit::Kit;

use super::{Look, PAD, first_line, title_of};
use crate::board::model::{Board, Kind};
use crate::file_kinds::{FileKind, Stamp};
use crate::icons;
use crate::pages::attachments;
use crate::state::Molly;
use crate::streamer::{self, one_line};
use crate::theme::{self, MollyColors};
use crate::thread::Attachment;

/// Seconds between looks, while a board with files on it can be seen.
const EVERY: f64 = 2.5;
const WAKE: rune::WakeKey = rune::WakeKey::new(0x5c4e_d0b7);
/// The longest sides, in points, a picture is decoded at: the first that's enough for its size on
/// the screen.
const DECODE: [f32; 3] = [160.0, 480.0, 1_440.0];
/// Cards taller than this have their file's name at the top, as a note has its words.
const TALL: f32 = 96.0;

#[derive(Clone, Copy, Debug, PartialEq)]
enum There {
    File,
    Folder,
    Missing,
}

struct Seen {
    what: There,
    stamp: Option<Stamp>,
    /// Counts the file's versions, so a changed picture is read again.
    version: u8,
}

type Found = Vec<(String, There, Option<Stamp>)>;

/// What the last look at the disk found.
#[derive(Default)]
pub(crate) struct Disk {
    seen: HashMap<String, Seen>,
    looking: Option<Receiver<Found>>,
    last: Option<f64>,
    /// The size and version each picture was last drawn from. It stays while another loads.
    drawn: RefCell<HashMap<String, (f32, u8)>>,
}

impl Disk {
    fn is(&self, path: &str, what: There) -> bool {
        self.seen.get(path).is_some_and(|seen| seen.what == what)
    }

    /// Whether the last look found nothing at `path`.
    pub fn missing(&self, path: &str) -> bool {
        self.is(path, There::Missing)
    }

    /// Takes in what a look found. True when that changes what's drawn.
    fn land(&mut self, found: Found) -> bool {
        let mut changed = false;
        for (path, what, stamp) in found {
            match self.seen.entry(path) {
                Entry::Vacant(new) => {
                    changed |= what != There::File;
                    new.insert(Seen { what, stamp, version: 0 });
                }
                Entry::Occupied(mut was) if (was.get().what, was.get().stamp) != (what, stamp) => {
                    let version = was.get().version.wrapping_add(u8::from(what == There::File));
                    was.insert(Seen { what, stamp, version });
                    changed = true;
                }
                Entry::Occupied(_) => {}
            }
        }
        changed
    }
}

fn look(paths: Vec<String>) -> Found {
    paths
        .into_iter()
        .map(|path| match std::fs::metadata(&path) {
            Ok(m) if m.is_dir() => (path, There::Folder, None),
            Ok(m) => (path, There::File, Some((m.modified().ok(), m.len()))),
            Err(_) => (path, There::Missing, None),
        })
        .collect()
}

fn paths(board: &Board) -> impl Iterator<Item = &str> {
    board.cards.iter().flat_map(|c| {
        let (own, with): (Option<&str>, &[Attachment]) = match &c.kind {
            Kind::File { path } => (Some(path), &[]),
            Kind::Note { files, .. } => (None, files),
            _ => (None, &[]),
        };
        own.into_iter().chain(with.iter().map(|f| f.path.as_str()))
    })
}

impl Molly {
    /// Run on every poll: looks for the files of the board that's showing. Nothing is scheduled
    /// while it can't be seen. True when a look changed something.
    pub(crate) fn poll_board_files(&mut self, now: f64, tx: &mut Tx) -> bool {
        let mut changed = false;
        match self.board_files.looking.as_ref().map(Receiver::try_recv) {
            Some(Ok(found)) => {
                self.board_files.looking = None;
                changed = self.board_files.land(found);
            }
            Some(Err(TryRecvError::Disconnected)) => self.board_files.looking = None,
            Some(Err(TryRecvError::Empty)) | None => {}
        }
        let board = if self.board_showing() && tx.window_visible() { self.board(self.board_key()) } else { None };
        let disk = &self.board_files;
        let Some(new) = board.and_then(|b| paths(b).map(|path| !disk.seen.contains_key(path)).reduce(|a, b| a | b))
        else {
            self.board_files.last = None;
            tx.cancel_wake(WAKE);
            return changed;
        };
        if disk.looking.is_none() && (new || disk.last.is_none_or(|last| now - last >= EVERY)) {
            let all: BTreeSet<&str> = board.into_iter().flat_map(paths).collect();
            let all = all.into_iter().map(str::to_owned).collect();
            self.board_files.last = Some(now);
            changed |= self.look_for(all);
        }
        let wait = self.board_files.last.map_or(EVERY, |last| EVERY - (now - last));
        tx.wake_after_key(WAKE, Duration::from_secs_f64(wait.clamp(0.1, EVERY)));
        changed
    }

    fn look_for(&mut self, paths: Vec<String>) -> bool {
        if cfg!(test) || rune::is_headless() {
            return self.board_files.land(look(paths));
        }
        let (found, looking) = channel();
        let (_, waker) = self.jobs.sender();
        let started = std::thread::Builder::new().name("molly-board-files".into()).spawn(move || {
            if found.send(look(paths)).is_ok()
                && let Some(wake) = waker
            {
                wake();
            }
        });
        if started.is_ok() {
            self.board_files.looking = Some(looking);
        }
        false
    }
}

pub(super) fn name(path: &str) -> &str {
    Path::new(path).file_name().and_then(|name| name.to_str()).unwrap_or(path)
}

/// The folder a file is in, as people write it.
fn folder(path: &str) -> Option<String> {
    let folder = Path::new(path).parent()?.to_str().filter(|f| !f.is_empty())?;
    let home = rune::dirs::home().is_some_and(|home| home == Path::new(folder));
    Some(if home { "~".to_owned() } else { crate::agent::tilde(folder) })
}

/// A file in full, for its label and tooltip.
pub(super) fn said(s: &Molly, path: &str) -> String {
    let name = name(path);
    let what = if s.board_files.is(path, There::Missing) {
        "Missing".to_owned()
    } else if s.board_files.is(path, There::Folder) {
        "Folder".to_owned()
    } else {
        FileKind::of(name).label(name)
    };
    [Some(name.to_owned()), Some(what), folder(path)].into_iter().flatten().collect::<Vec<_>>().join(" · ")
}

/// A picture that's enough for `side` points on the screen. While it loads, the one drawn before
/// stays, so zooming and a change on disk never leave a hole.
pub(super) fn picture(s: &Molly, path: &str, side: f32) -> rune::Image {
    let version = s.board_files.seen.get(path).map_or(0, |seen| seen.version);
    let size = DECODE.into_iter().find(|size| side <= *size).unwrap_or(DECODE[DECODE.len() - 1]);
    let image = s.picture_version(path, size, version);
    let mut drawn = s.board_files.drawn.borrow_mut();
    if image.is_ready() {
        drawn.insert(path.to_owned(), (size, version));
    } else if image.error().is_none()
        && let Some(&(size, version)) = drawn.get(path)
    {
        let before = s.picture_version(path, size, version);
        if before.is_ready() {
            return before;
        }
        drawn.remove(path);
    }
    image
}

/// How large the picture that's up for `path` is, in its own pixels.
#[cfg(test)]
pub(super) fn shown_size(s: &Molly, path: &str) -> Option<[f32; 2]> {
    let image = picture(s, path, DECODE[0]);
    image.is_ready().then(|| image.intrinsic_size()).flatten()
}

/// What's on a file's card.
pub(super) fn card(s: &Molly, path: &str, [w, h]: [f32; 2], look: Look, far: bool, k: &Kit, mc: &MollyColors) -> El {
    let (missing, is_folder) = (s.board_files.is(path, There::Missing), s.board_files.is(path, There::Folder));
    let own = name(path);
    let body = |e: El| e.size(w, h).help(streamer::plain(&said(s, path)));
    let drawn = !missing && !is_folder && matches!(FileKind::of(own), FileKind::Raster | FileKind::Svg);
    if let Some(image) = drawn.then(|| picture(s, path, w.max(h) * look.scale)).filter(|image| image.error().is_none())
    {
        if !image.is_ready() {
            return body(row())
                .center()
                .child(icon(&icons::IMAGE, theme::ICON_TOOL).color(mc.text_muted).a11y_hidden());
        }
        return body(row()).fill(mc.picture_mat).pixels_fit(image.pixels(), SurfaceFit::Fill);
    }
    if far {
        return body(first_line(&title_of(own), [w, h], look, k, mc));
    }
    let drawing = |glyph| row().size(26.0, 26.0).ml(-2.0).center().child(icon(glyph, 20.0).color(mc.text_muted));
    let glyph = if missing {
        drawing(&icons::ALERT)
    } else if is_folder {
        drawing(&icons::FOLDER)
    } else {
        attachments::file_page(own)
    };
    let state = if missing {
        Some("Missing")
    } else if is_folder {
        Some("Folder")
    } else {
        None
    };
    let about = [state.map(str::to_owned), folder(path)].into_iter().flatten().collect::<Vec<_>>().join(" · ");
    let body = body(row()).px(PAD).gap(1.25 * theme::GUTTER);
    let body = if h > TALL { body.items_start().pt(PAD) } else { body.center_y() };
    body.child(glyph.shrink_by(0.0).a11y_hidden()).child(
        col()
            .grow(1.0)
            .min_w(0.0)
            .child(
                one_line(own.to_owned()).font(k.ty.ui).color(if missing { mc.text_muted } else { mc.text }).min_w(0.0),
            )
            .children((!about.is_empty()).then(|| one_line(about).font(k.ty.small).color(mc.text_muted).min_w(0.0))),
    )
}

/// A file that came with a note, under its words.
pub(super) fn tile(s: &Molly, key: String, f: &Attachment, k: &Kit, mc: &MollyColors) -> El {
    attachments::file_on_board(s, key, f, s.board_files.is(&f.path, There::Missing), k, mc)
}
