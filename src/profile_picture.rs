//! Your profile picture: one of Molly's drawn ones (`avatar.rs`) or a photo of your own.
//!
//! A photo is read off the main thread, shown behind a circle to be moved and zoomed (`View`),
//! and saved as a small square PNG in Molly's own data. The file chosen is never changed, so it
//! can be moved or deleted afterwards. Settings name the copy; without one, or when it can't be
//! read, the drawn picture shows. The picker itself is `overlays/profile_picture.rs`.

use std::cell::RefCell;
use std::io::Cursor;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};

use image::{DynamicImage, ImageBuffer, ImageFormat, ImageReader, Rgba, RgbaImage, imageops};
use rune::{Live, Pixels, Tx};
use serde::{Deserialize, Deserializer, Serialize};

use crate::avatar::Drawn;
use crate::state::{Molly, Overlay};
use crate::theme;

/// The saved copy's side in pixels: sharp at 100pt and 2x, the largest the picture shows.
const SIDE: u32 = 256;
/// The most a photo keeps on its short and long sides while it is placed: at the closest zoom
/// the circle still holds `SIDE` pixels, and a panorama stays a texture any GPU takes.
const SHORT: f32 = SIDE as f32 * CLOSEST;
const LONG: f32 = 4096.0;
/// How far in the zoom goes, over the photo just covering the circle.
pub const CLOSEST: f32 = 4.0;
/// The circle the photo is placed behind, in points.
pub const CIRCLE: f32 = 160.0;

/// The key that opens the picker, in Settings.
pub const SETTINGS_KEY: &str = "settings-picture";
/// Where the picker's focus goes once a photo is there to place, and once it isn't.
pub const STAGE_KEY: &str = "picture-stage";
pub const CHOOSE_KEY: &str = "picture-choose";
pub const ERROR_KEY: &str = "picture-error";

// ── What is chosen ──

/// The saved choice. The drawn picture stays chosen under a photo, for when the photo goes.
#[derive(Clone, Debug, Default, PartialEq, Serialize)]
pub struct Picture {
    pub drawn: Drawn,
    /// The photo's copy, by its name in `dir`.
    pub photo: Option<String>,
}

/// The saved choice. Whatever this version doesn't know counts as not chosen, and never costs
/// the workspace it is saved in.
pub fn saved<'de, D: Deserializer<'de>>(d: D) -> Result<Picture, D::Error> {
    let saved = serde_json::Value::deserialize(d)?;
    Ok(Picture {
        drawn: saved.get("drawn").and_then(|drawn| Drawn::deserialize(drawn).ok()).unwrap_or_default(),
        photo: saved.get("photo").and_then(|file| file.as_str()).filter(|file| ours(file)).map(str::to_owned),
    })
}

// ── Files ──

/// Where Molly keeps the photo's copy. Scenes and tests have a place of their own.
fn dir() -> Option<PathBuf> {
    if cfg!(test) || rune::is_headless() {
        return Some(std::env::temp_dir().join(format!(
            "molly-pictures-{}-{:?}",
            std::process::id(),
            std::thread::current().id()
        )));
    }
    rune::dirs::AppDirs::new(crate::store::APP_ID).map(|d| d.data().join("profile"))
}

/// Whether `file` is a name `save` gives. No other file is ever read or removed by its saved name.
fn ours(file: &str) -> bool {
    file.strip_prefix("picture-")
        .and_then(|name| name.strip_suffix(".png"))
        .is_some_and(|id| !id.is_empty() && id.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-'))
}

fn copy_of(file: &str) -> Option<PathBuf> {
    ours(file).then(dir)?.map(|dir| dir.join(file))
}

/// Writes the copy and returns its name. Every copy has a name of its own, so a picture that is
/// replaced is never drawn from the one before.
fn save(square: RgbaImage) -> Result<String, String> {
    let failed = || "Molly couldn't save that picture. Check that the disk isn't full.".to_owned();
    let mut png = Cursor::new(Vec::new());
    DynamicImage::ImageRgba8(square).write_to(&mut png, ImageFormat::Png).map_err(|_| failed())?;
    let file = format!("picture-{}.png", uuid::Uuid::now_v7().simple());
    crate::store::write_atomic(&copy_of(&file).ok_or_else(failed)?, &png.into_inner()).map_err(|_| failed())?;
    Ok(file)
}

/// Removes the copy named `old` and any made before it, which a full disk or a quit at the wrong
/// moment left behind. Their names sort by when they were made. `kept` is the one in use.
fn clear(old: &str, kept: Option<&str>) {
    for entry in dir().and_then(|dir| std::fs::read_dir(dir).ok()).into_iter().flatten().flatten() {
        let name = entry.file_name();
        if name.to_str().is_some_and(|name| name.starts_with("picture-") && name <= old && Some(name) != kept) {
            let _ = std::fs::remove_file(entry.path());
        }
    }
}

fn read_copy(file: &str) -> Option<RgbaImage> {
    let mut reader = ImageReader::open(copy_of(file)?).ok()?.with_guessed_format().ok()?;
    let mut limits = image::Limits::default();
    (limits.max_image_width, limits.max_image_height) = (Some(4 * SIDE), Some(4 * SIDE));
    reader.limits(limits);
    Some(reader.decode().ok()?.into_rgba8())
}

/// The photo's copy, `px` pixels across. It is read once and kept at each size that shows, so
/// the sidebar asks for nothing new on its frames. `None` when the copy is missing or damaged.
pub fn shown(file: &str, px: u32) -> Option<Pixels> {
    struct Shown {
        file: String,
        copy: Option<RgbaImage>,
        sizes: Vec<(u32, Pixels)>,
    }
    thread_local! {
        static SHOWN: RefCell<Option<Shown>> = const { RefCell::new(None) };
    }
    SHOWN.with_borrow_mut(|shown| {
        if shown.as_ref().is_none_or(|shown| shown.file != file) {
            *shown = Some(Shown { file: file.to_owned(), copy: read_copy(file), sizes: Vec::new() });
        }
        let Shown { copy, sizes, .. } = shown.as_mut()?;
        let copy = copy.as_ref()?;
        let px = px.clamp(1, copy.width().max(1));
        if let Some((_, pixels)) = sizes.iter().find(|(size, _)| *size == px) {
            return Some(pixels.clone());
        }
        // Shrunk to exactly the pixels it covers, which a texture's filtering would soften.
        let sized = imageops::resize(copy, px, px, imageops::FilterType::Lanczos3);
        let pixels = Pixels::from_rgba(px, px, sized.into_raw());
        // Every scale a window has been shown at adds three; a dozen is more than one screen needs.
        if sizes.len() == 12 {
            sizes.remove(0);
        }
        sizes.push((px, pixels.clone()));
        Some(pixels)
    })
}

// ── Placing a photo ──

/// Where the circle's square sits on a photo. It never leaves the photo, so the circle never
/// has a gap. Distances are in circles, from the circle's middle, whatever its size on screen.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct View {
    /// The photo's size in pixels.
    photo: [f32; 2],
    /// 1 has the photo's short side just covering the circle.
    zoom: f32,
    /// The pixel in the circle's middle.
    middle: [f32; 2],
}

impl View {
    fn new(photo: [f32; 2]) -> Self {
        Self { photo, zoom: 1.0, middle: photo.map(|side| side / 2.0) }
    }

    /// The square's side in photo pixels.
    fn side(&self) -> f32 {
        self.photo[0].min(self.photo[1]) / self.zoom
    }

    fn kept(mut self) -> Self {
        let half = self.side() / 2.0;
        for (at, side) in self.middle.iter_mut().zip(self.photo) {
            *at = at.max(half).min(side - half);
        }
        self
    }

    fn moved(mut self, by: [f32; 2]) -> Self {
        let side = self.side();
        for (at, by) in self.middle.iter_mut().zip(by) {
            *at -= by * side;
        }
        self.kept()
    }

    /// Zoomed with the pixel under `at` staying where it is, as far as the photo's edges allow.
    fn zoomed(mut self, zoom: f32, at: [f32; 2]) -> Self {
        let before = self.side();
        self.zoom = if zoom.is_finite() { zoom.clamp(1.0, CLOSEST) } else { 1.0 };
        let after = self.side();
        for (middle, at) in self.middle.iter_mut().zip(at) {
            *middle += at * (before - after);
        }
        self.kept()
    }

    /// The whole photo's place, `[x, y, w, h]` from the circle's top left.
    fn place(&self) -> [f32; 4] {
        let side = self.side();
        [0.5 - self.middle[0] / side, 0.5 - self.middle[1] / side, self.photo[0] / side, self.photo[1] / side]
    }

    /// The square in whole pixels, inside the photo: `[x, y, side]`.
    fn square(&self) -> [u32; 3] {
        let [w, h] = self.photo.map(|side| side as u32);
        let side = (self.side().round() as u32).clamp(1, w.min(h));
        let from = |middle: f32, room: u32| ((middle - side as f32 / 2.0).round().max(0.0) as u32).min(room - side);
        [from(self.middle[0], w), from(self.middle[1], h), side]
    }
}

/// A photo read and ready to place.
struct Photo {
    size: [u32; 2],
    rgba: Arc<[u8]>,
}

/// How a JPEG ends. Its decoder makes up whatever is missing in grey, which nobody means to use.
#[derive(Debug, PartialEq)]
enum End {
    Marked,
    /// Every pass over the picture has at least begun, and no end marker follows. Some cameras and
    /// scanners never write one.
    Unmarked,
    /// It stops with parts of the picture still to come, as a half-finished download would.
    Short,
}

fn end(jpeg: &[u8]) -> End {
    // How many of the lowest bits of its 64 frequencies each colour is still without. A picture
    // that sharpens as it loads brings them in passes.
    let mut missing: Vec<(u8, [u8; 64])> = Vec::new();
    let mut at = 2;
    loop {
        // A thumbnail among what comes before the picture has an end of its own.
        match jpeg.get(at..at + 2) {
            Some([0xff, 0xd9]) => return End::Marked,
            Some([0xff, 1..=0xfe]) => {}
            // A marker can come after filling, or after a few stray bytes.
            Some(_) => {
                at += 1;
                continue;
            }
            None => break,
        }
        let length = jpeg.get(at + 2..at + 4).map_or(2, |l| usize::from(u16::from_be_bytes([l[0], l[1]]))).max(2);
        let (marker, Some(part)) = (jpeg[at + 1], jpeg.get(at + 4..at + 2 + length)) else { return End::Short };
        at += 2 + length;
        match marker {
            0xc0..=0xc2 => {
                missing = part
                    .get(6..)
                    .unwrap_or_default()
                    .as_chunks::<3>()
                    .0
                    .iter()
                    .map(|colour| (colour[0], [u8::MAX; 64]))
                    .collect()
            }
            0xda => {
                let colours = 2 * usize::from(part.first().copied().unwrap_or_default());
                let (Some(which), Some(&[from, to, bits])) =
                    (part.get(1..1 + colours), part.get(1 + colours..4 + colours))
                else {
                    return End::Short;
                };
                for (_, left) in missing.iter_mut().filter(|(id, _)| which.iter().step_by(2).any(|w| w == id)) {
                    for left in left.iter_mut().take(usize::from(to) + 1).skip(from.into()) {
                        *left = bits & 0xf;
                    }
                }
                let data = &jpeg[at..];
                at += data
                    .windows(2)
                    .position(|pair| pair[0] == 0xff && !matches!(pair[1], 0 | 0xd0..=0xd7))
                    .unwrap_or(data.len());
            }
            _ => {}
        }
    }
    if missing.iter().any(|(_, left)| left.iter().any(|bits| *bits > 0)) { End::Short } else { End::Unmarked }
}

/// The picture in a JPEG without its end marker, if all of it is there: then whatever follows the
/// file changes nothing. The marker also has the decoder draw the last rows, which it gives up on
/// when the file runs out under it.
fn ended(jpeg: &[u8], look: fn(DynamicImage) -> DynamicImage) -> Option<DynamicImage> {
    let with = |more: [u8; 64]| {
        let whole = [jpeg.strip_suffix(&[0xff]).unwrap_or(jpeg), &more, &[0xff, 0xd9]].concat();
        crate::backdrop::decoded(&whole, look).ok()
    };
    let (image, other) = (with([0; 64])?, with(std::array::from_fn(|i| (i * 37 + 91) as u8 & 0x7f))?);
    (image.as_bytes() == other.as_bytes()).then_some(image)
}

/// Lays what is clear on a mat.
fn matted(image: DynamicImage) -> DynamicImage {
    if !image.color().has_alpha() {
        return image;
    }
    let mut image = image.into_rgba8();
    for pixel in image.pixels_mut().filter(|pixel| pixel[3] < 255) {
        let alpha = u16::from(pixel[3]);
        for (ink, mat) in pixel.0.iter_mut().zip(theme::AVATAR_MAT) {
            *ink = ((u16::from(*ink) * alpha + u16::from(mat) * (255 - alpha)) / 255) as u8;
        }
        pixel[3] = 255;
    }
    image.into()
}

fn shrunk(image: DynamicImage) -> DynamicImage {
    let (w, h) = (image.width() as f32, image.height() as f32);
    let fit = (SHORT / w.min(h)).min(LONG / w.max(h));
    if fit >= 1.0 {
        return image;
    }
    let [w, h] = [w, h].map(|side| ((side * fit).round() as u32).max(1));
    image.resize_exact(w, h, imageops::FilterType::CatmullRom)
}

fn read(path: &Path) -> Result<Photo, String> {
    // The mat goes under first: shrinking mixes in the colour of what is clear, often black.
    let look: fn(DynamicImage) -> DynamicImage = |image| shrunk(matted(image));
    let (mut image, bytes) = crate::backdrop::decode(path, look)?;
    if bytes.starts_with(&[0xff, 0xd8]) {
        let end = end(&bytes);
        if end == End::Unmarked
            && let Some(whole) = ended(&bytes, look)
        {
            image = whole;
        } else if end != End::Marked {
            return Err(crate::backdrop::DAMAGED.into());
        }
    }
    let image = image.into_rgba8();
    Ok(Photo { size: [image.width(), image.height()], rgba: image.into_raw().into() })
}

/// The square under `view`, at the size it is kept.
fn cut(photo: &Photo, view: View) -> Option<RgbaImage> {
    let [w, h] = photo.size;
    let whole = ImageBuffer::<Rgba<u8>, &[u8]>::from_raw(w, h, &photo.rgba)?;
    let [x, y, side] = view.square();
    let square = RgbaImage::from_fn(side, side, |across, down| *whole.get_pixel(x + across, y + down));
    Some(imageops::resize(&square, SIDE, SIDE, imageops::FilterType::Lanczos3))
}

/// The photo being placed.
pub struct Crop {
    photo: Arc<Photo>,
    pub pixels: Pixels,
    view: View,
    /// The view a drag started from: the photo follows the pointer from there, however far past
    /// an edge it went.
    held: View,
    /// The whole photo's place in points from the circle's top left, which a drag moves without
    /// building the window again.
    pub place: Live<[f32; 4]>,
}

impl Crop {
    fn new(photo: Photo, images: &rune::ImageCache) -> Self {
        let [w, h] = photo.size;
        let view = View::new([w as f32, h as f32]);
        // Shown at once, and again with its mips, which keep it from shimmering far out.
        let pixels = Pixels::from_shared(w, h, photo.rgba.clone());
        images.rgba_into(&pixels, w, h, photo.rgba.clone());
        Self { photo: Arc::new(photo), pixels, view, held: view, place: Live::new(view.place().map(|v| v * CIRCLE)) }
    }

    fn set(&mut self, view: View) {
        self.view = view;
        self.place.set(self.points());
    }

    /// The photo's place now, as `place` has it.
    pub fn points(&self) -> [f32; 4] {
        self.view.place().map(|v| v * CIRCLE)
    }

    pub fn hold(&mut self) {
        self.held = self.view;
    }

    /// Follows a drag `by` points from where it was held.
    pub fn drag(&mut self, by: [f32; 2]) {
        self.set(self.held.moved(by.map(|v| v / CIRCLE)));
    }

    pub fn let_go(&mut self, cancelled: bool) {
        if cancelled {
            self.set(self.held);
        }
    }

    pub fn nudge(&mut self, by: [f32; 2]) {
        self.set(self.view.moved(by.map(|v| v / CIRCLE)));
    }

    /// Zooms by `factor` about a point given from the circle's middle.
    pub fn zoom_by(&mut self, factor: f32, at: [f32; 2]) {
        self.set(self.view.zoomed(self.view.zoom * factor, at.map(|v| v / CIRCLE)));
    }

    pub fn zoom(&self) -> f32 {
        self.view.zoom
    }

    /// The zoom as the slider has it, 0 to 1: every step of it magnifies by as much.
    pub fn slide(&self) -> f32 {
        self.view.zoom.ln() / CLOSEST.ln()
    }

    pub fn slide_to(&mut self, at: f32) {
        self.set(self.view.zoomed(CLOSEST.powf(at), [0.0; 2]));
    }
}

// ── The picker ──

/// What the open picker is doing. Closing it leaves only the counts.
#[derive(Default)]
pub struct Picker {
    pub crop: Option<Crop>,
    pub opening: bool,
    pub saving: bool,
    pub error: Option<String>,
    /// The key of the picture a dragged file is over.
    pub drop_over: Option<&'static str>,
    /// Counts the photos asked for, so only the last one asked for is read and shown.
    turn: Arc<AtomicU64>,
    /// Where the focus goes next, and whether it shows there: it does for who came by keyboard.
    focus: Option<(&'static str, bool)>,
    /// An error just came up, maybe under the fold of a short window.
    failed: bool,
    pub by_key: bool,
    /// The picture changed since the last frame, maybe out of a job.
    changed: bool,
    /// This frame shows the change, so the new picture grows in. On any other, a page that
    /// brings the picture with it brings it whole.
    pub growing: bool,
    /// Counts the changes: each new picture paints over the one it replaces.
    pub over: i16,
}

impl Molly {
    fn picture_open(&self) -> bool {
        matches!(self.overlay, Some(Overlay::ProfilePicture(_)))
    }

    /// Asks for a photo to use.
    pub fn choose_photo(&mut self, tx: &mut Tx) {
        tx.open_file(crate::backdrop::dialog("Choose a photo"), |s: &mut Molly, picked, tx| match picked {
            // The picker closed behind the dialog: there's nowhere left to place it.
            Ok(Some(path)) if s.picture_open() => {
                tx.animated();
                s.open_photo(path);
            }
            Ok(_) => {}
            Err(e) => s.picture_failed(format!("Couldn’t open the file picker. {e}")),
        });
    }

    /// Reads `path` to place it in the picker.
    pub fn open_photo(&mut self, path: PathBuf) {
        /// One at a time: the largest takes half a gigabyte while it is read.
        static READING: Mutex<()> = Mutex::new(());
        (self.picture.opening, self.picture.error) = (true, None);
        let asked = self.picture.turn.clone();
        let turn = asked.fetch_add(1, Ordering::Relaxed) + 1;
        self.spawn_job(move || {
            let _one = READING.lock().unwrap_or_else(|e| e.into_inner());
            if asked.load(Ordering::Relaxed) != turn {
                return Box::new(|_| {});
            }
            // A decoder that gives up on a damaged file is an answer too.
            let photo =
                std::panic::catch_unwind(|| read(&path)).unwrap_or_else(|_| Err(crate::backdrop::DAMAGED.into()));
            Box::new(move |s: &mut Molly| s.photo_opened(turn, photo))
        });
    }

    fn photo_opened(&mut self, turn: u64, photo: Result<Photo, String>) {
        if turn != self.picture.turn.load(Ordering::Relaxed) || !self.picture_open() {
            return;
        }
        self.picture.opening = false;
        match photo {
            Ok(photo) => {
                self.picture.crop = Some(Crop::new(photo, &self.images));
                self.picture.focus = Some((STAGE_KEY, self.picture.by_key));
            }
            Err(why) => self.picture_failed(why),
        }
    }

    fn picture_failed(&mut self, why: String) {
        (self.picture.error, self.picture.failed) = (Some(why), true);
    }

    /// Back to the pictures, with nothing changed.
    pub fn leave_photo(&mut self, by_key: bool) {
        if self.picture.saving {
            return;
        }
        (self.picture.crop, self.picture.error) = (None, None);
        self.picture.focus = Some((CHOOSE_KEY, by_key));
    }

    /// Saves what the circle shows as the picture.
    pub fn use_photo(&mut self) {
        let Some(crop) = self.picture.crop.as_ref().filter(|_| !self.picture.saving) else { return };
        let (photo, view) = (crop.photo.clone(), crop.view);
        (self.picture.saving, self.picture.error) = (true, None);
        self.spawn_job(move || {
            let file = cut(&photo, view).ok_or_else(|| "Molly couldn't read that picture.".to_owned()).and_then(save);
            Box::new(move |s: &mut Molly| s.photo_saved(file))
        });
    }

    fn photo_saved(&mut self, file: Result<String, String>) {
        self.picture.saving = false;
        match file {
            Ok(file) => {
                self.set_picture(Picture { drawn: self.settings.profile_picture.drawn, photo: Some(file) });
                if self.picture_open() {
                    self.overlay = None;
                }
                self.say("Your picture has changed.");
            }
            Err(why) if self.picture_open() => self.picture_failed(why),
            Err(why) => self.notify(why),
        }
    }

    pub fn choose_drawn(&mut self, drawn: Drawn) {
        self.picture.error = None;
        self.set_picture(Picture { drawn, photo: None });
    }

    pub fn remove_photo(&mut self, by_key: bool) {
        self.picture.focus = Some((CHOOSE_KEY, by_key));
        self.choose_drawn(self.settings.profile_picture.drawn);
    }

    fn set_picture(&mut self, next: Picture) {
        if next == self.settings.profile_picture {
            return;
        }
        self.picture.changed = true;
        self.picture.over = self.picture.over.wrapping_add(1);
        let kept = next.photo.clone();
        let Some(old) = std::mem::replace(&mut self.settings.profile_picture, next).photo else { return };
        // The old copy goes once the saved settings no longer name it, so quitting in between
        // never leaves them naming a file that's gone.
        let saved = self.persist_turn_intent();
        self.spawn_job(move || {
            if saved.recv() == Ok(true) {
                clear(&old, kept.as_deref());
            }
            Box::new(|_| {})
        });
    }

    /// Once a frame: forgets a closed picker's photo, and moves the focus to what replaced what had it.
    pub fn sync_picture(&mut self, tx: &mut Tx) -> bool {
        let p = &mut self.picture;
        let changed = std::mem::take(&mut p.changed);
        // Drawn once more when it's over, without what only came for the change (`avatar.rs`).
        let grown = std::mem::replace(&mut p.growing, changed);
        // Nothing moves for a job unless it is asked to.
        if changed || grown {
            tx.animated();
        }
        let failed = std::mem::take(&mut p.failed);
        if failed {
            tx.scroll_into_view(ERROR_KEY);
        }
        let focus = p.focus.take();
        if let Some((key, ring)) = focus {
            tx.focus_when_shown(key, ring);
        }
        let stale = !self.picture_open() && {
            let p = &self.picture;
            p.crop.is_some() || p.opening || p.saving || p.error.is_some()
        };
        if stale {
            let Picker { drop_over, over, growing, .. } = self.picture;
            let turn = std::mem::take(&mut self.picture.turn);
            turn.fetch_add(1, Ordering::Relaxed);
            self.picture = Picker { turn, drop_over, over, growing, ..Default::default() };
        }
        changed || grown || failed || focus.is_some() || stale
    }
}

/// Snapshot fixtures (`--scene picture-…`). Never default state.
pub mod scenes {
    use super::*;
    use crate::state::SettingsSection;

    /// A made-up photo, portrait like a phone's: a lighthouse at dusk, drawn here.
    pub fn photo(w: u32, h: u32) -> RgbaImage {
        let mix = |a: [f32; 3], b: [f32; 3], t: f32| {
            std::array::from_fn::<f32, 3, _>(|i| a[i] + (b[i] - a[i]) * t.clamp(0.0, 1.0))
        };
        RgbaImage::from_fn(w, h, |px, py| {
            let (x, y) =
                ((px as f32 - w as f32 / 2.0) / w.min(h) as f32, (py as f32 - h as f32 / 2.0) / w.min(h) as f32);
            let mut c = mix([40.0, 52.0, 104.0], [255.0, 176.0, 128.0], (y + 0.62) * 1.05);
            let sun = (x + 0.22).hypot(y - 0.1);
            c = mix(c, [255.0, 236.0, 190.0], (0.13 - sun) * 90.0);
            c = mix(c, [255.0, 208.0, 150.0], (0.4 - sun) * 1.1);
            for (far, base, swell, ink) in
                [(5.0, 0.2, 0.05, [142.0, 98.0, 128.0]), (9.0, 0.3, 0.035, [86.0, 66.0, 110.0])]
            {
                c = mix(c, ink, (y - base + swell * (x * far + base * 9.0).sin()) * 260.0);
            }
            let lean = 0.055 + (y + 0.2) * 0.05;
            if (-0.24..0.36).contains(&y) && (x - 0.16).abs() < lean {
                let band = ((y + 0.24) / 0.12) as i32 % 2 == 0;
                c = mix(
                    if band { [226.0, 78.0, 66.0] } else { [246.0, 238.0, 228.0] },
                    [60.0, 40.0, 70.0],
                    (x - 0.16) / lean * 0.45,
                );
            }
            if (-0.33..-0.24).contains(&y) && (x - 0.16).abs() < 0.04 {
                c = [255.0, 232.0, 150.0];
            }
            if (-0.38..-0.33).contains(&y) && (x - 0.16).abs() < 0.05 + (y + 0.33) {
                c = [52.0, 40.0, 74.0];
            }
            Rgba([c[0] as u8, c[1] as u8, c[2] as u8, 255])
        })
    }

    fn file(name: &str, image: RgbaImage) -> PathBuf {
        let path = dir().unwrap_or_default().join(name);
        let _ = std::fs::create_dir_all(dir().unwrap_or_default());
        let _ = image.save(&path);
        path
    }

    pub fn general(s: &mut Molly) {
        s.profile_name = rune::TextEdit::new("Ada Lovelace");
        s.open_settings(SettingsSection::General);
    }

    /// The picker over Settings.
    pub fn open(s: &mut Molly) {
        general(s);
        s.overlay = Some(Overlay::ProfilePicture(SETTINGS_KEY));
    }

    /// A photo is the picture.
    pub fn set(s: &mut Molly) {
        general(s);
        let photo = read(&file("lighthouse.png", photo(900, 1200))).ok();
        let file = photo.and_then(|photo| {
            let view = View::new(photo.size.map(|side| side as f32)).zoomed(1.35, [0.1, -0.05]);
            save(cut(&photo, view)?).ok()
        });
        s.settings.profile_picture.photo = file;
    }

    pub fn set_open(s: &mut Molly) {
        set(s);
        s.overlay = Some(Overlay::ProfilePicture(SETTINGS_KEY));
    }

    pub fn crop(s: &mut Molly) {
        open(s);
        s.open_photo(file("lighthouse.png", photo(900, 1200)));
    }

    pub fn crop_wide(s: &mut Molly) {
        open(s);
        s.open_photo(file("lighthouse-wide.png", photo(1600, 900)));
    }

    /// A large photo is still being read. Without a window they all open at once.
    pub fn opening(s: &mut Molly) {
        set_open(s);
        s.picture.opening = true;
    }

    /// A file that isn't a picture was chosen.
    pub fn error(s: &mut Molly) {
        open(s);
        let path = file("notes.png", photo(1, 1));
        let _ = std::fs::write(&path, "Not a picture.");
        s.open_photo(path);
    }
}

#[cfg(test)]
#[path = "profile_picture_tests.rs"]
mod tests;
