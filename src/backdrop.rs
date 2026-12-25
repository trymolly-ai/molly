//! Chat backgrounds: a picture (your own, or one of Molly's) behind the chat card, with an
//! optional effect, kept readable by measurement rather than by hope.
//!
//! Layers, bottom to top (`layer`): the prepared picture, a veil in the card's own colour over
//! all of it, a stronger wash behind the reading column that feathers out to the sides, and
//! fades under the header and above the composer. The veil is not a fixed number: when a
//! picture is prepared Molly measures the light it has where text goes (`Tone`), and
//! `veil_floor` finds the least veil that keeps body and muted text at AA (4.5:1) over the
//! brightest part of it, in that theme and contrast. Visibility can only open the picture down to that floor.
//!
//! Preparing (`prepare`) happens once, off the main thread: decode, orient, shrink to
//! `LONGEST_EDGE`, apply the effect, blur if asked, measure, and save a PNG named by a hash of
//! its source and settings, so a moved or deleted original never breaks it and the work is
//! never repeated.

mod still;
mod textures;

use std::hash::{Hash, Hasher};
use std::io::Cursor;
use std::path::{Path, PathBuf};

use image::{DynamicImage, ImageDecoder, ImageReader, RgbaImage, imageops};
use rune::Color;
use serde::{Deserialize, Serialize};

/// The longest side a prepared picture keeps: sharp on a 1440pt-wide chat at 2x once cropped
/// to the card, and a quarter of the memory of a camera original.
const LONGEST_EDGE: u32 = 2560;
/// Pictures larger than this aren't read: room for a phone's or camera's largest PNG.
pub const MAX_BYTES: u64 = 48 * 1024 * 1024;
const MAX_PIXELS: u64 = 120_000_000;
/// What a picture that stops partway is answered with.
pub(crate) const DAMAGED: &str = "That picture is damaged or incomplete. Choose another one.";

/// Which picture: none, one of Molly's own, or one you chose (kept as Molly's copy).
#[derive(Clone, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum Source {
    #[default]
    Off,
    Preset(Preset),
    /// The original's path, kept to show its name; Molly draws its own copy (`Prepared::path`).
    Custom(String),
}

/// Molly's own pictures, drawn by `preset_pixels` so they need no file and suit any theme.
/// Saves naming a picture Molly no longer has (Flower Clouds, and Dunes and Nocturne before it)
/// read as Shoreline, so they load rather than fail.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum Preset {
    /// A shore under a low light, painted to suit each theme: Bradford's *The Coast of Labrador*
    /// (1866) by day, Heade's *Point Judith* (1867–68) by moonlight. Every new chat starts here.
    #[serde(alias = "Redon", alias = "Dunes", alias = "Nocturne")]
    Shore,
}

impl Preset {
    pub const ALL: [Preset; 1] = [Preset::Shore];

    pub fn label(self) -> &'static str {
        match self {
            Preset::Shore => "Shoreline",
        }
    }

    pub fn key(self) -> &'static str {
        match self {
            Preset::Shore => "backdrop-shore",
        }
    }
}

/// What the picture is made of. All but Dots are drawn into it once, when it's prepared
/// (`textures`). Saves naming a texture Molly no longer has open with the one that took its place.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum Effect {
    #[default]
    None,
    /// The picture thins out into a grid of dots and leaves the card bare where you read and
    /// write. Drawn live (`backdrop.wgsl`), so the dots sit on whole pixels at any window size.
    Dots,
    /// Pen dots, more of them where there's more to draw.
    #[serde(alias = "Dither")]
    Stipple,
    /// Cut lines that bend over what's in the picture and swell with it.
    #[serde(alias = "Scanlines")]
    Engraving,
    /// Small uneven tiles set in grout.
    #[serde(alias = "Halftone")]
    Mosaic,
    /// Cross stitch on cloth.
    #[serde(alias = "Ascii")]
    Stitch,
}

impl Effect {
    pub const ALL: [Effect; 6] =
        [Effect::Dots, Effect::Stipple, Effect::Engraving, Effect::Mosaic, Effect::Stitch, Effect::None];

    pub fn label(self) -> &'static str {
        match self {
            Effect::None => "None",
            Effect::Dots => "Dots",
            Effect::Stipple => "Stipple",
            Effect::Engraving => "Engraving",
            Effect::Mosaic => "Mosaic",
            Effect::Stitch => "Stitch",
        }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum Scope {
    /// Only a new chat's empty page.
    Empty,
    #[default]
    All,
}

impl Scope {
    pub fn label(self) -> &'static str {
        match self {
            Scope::Empty => "New chats",
            Scope::All => "All chats",
        }
    }
}

/// How the picture moves on its own. Every motion is slow (well under 0.2 Hz, Apple's line for
/// sustained motion), is drawn less often the longer you're away (`frames`), pauses when the window
/// is hidden, and holds still under Reduce motion.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum Motion {
    #[default]
    Still,
    /// Banks of mist cross the picture on a light wind.
    #[serde(alias = "Drift")]
    Mist,
    /// A slow warp, like the picture under moving water.
    Flow,
    /// The whole picture rises and falls in light over 12 s.
    Breathe,
}

impl Motion {
    pub const ALL: [Motion; 4] = [Motion::Still, Motion::Mist, Motion::Flow, Motion::Breathe];

    pub fn label(self) -> &'static str {
        match self {
            Motion::Still => "Still",
            Motion::Mist => "Mist",
            Motion::Flow => "Flow",
            Motion::Breathe => "Breathe",
        }
    }

    fn code(self) -> f32 {
        match self {
            Motion::Still => 0.0,
            Motion::Mist => 1.0,
            Motion::Flow => 2.0,
            Motion::Breathe => 3.0,
        }
    }
}

/// What the picture does under the pointer. Only where there's no text: the reading column's
/// veil stays at its floor, so a pointer over a message never lowers its contrast.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum Pointer {
    #[default]
    Off,
    /// Light pools under the pointer.
    Spotlight,
    /// The picture comes through its veil under the pointer, as if you'd wiped the glass.
    Reveal,
    /// The picture swells a little under the pointer.
    Lens,
    /// The picture leans away from the pointer, 10pt at most.
    Parallax,
}

impl Pointer {
    pub const ALL: [Pointer; 5] = [Pointer::Off, Pointer::Spotlight, Pointer::Reveal, Pointer::Lens, Pointer::Parallax];

    pub fn label(self) -> &'static str {
        match self {
            Pointer::Off => "Off",
            Pointer::Spotlight => "Spotlight",
            Pointer::Reveal => "Reveal",
            Pointer::Lens => "Lens",
            Pointer::Parallax => "Parallax",
        }
    }

    fn code(self) -> f32 {
        match self {
            Pointer::Off => 0.0,
            Pointer::Spotlight => 1.0,
            Pointer::Reveal => 2.0,
            Pointer::Lens => 3.0,
            Pointer::Parallax => 4.0,
        }
    }
}

/// A colour wash over the picture: its shadows and highlights drawn from two colours, so any
/// photo sits in Molly's palette.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum Tint {
    #[default]
    Natural,
    /// Molly orange highlights over the card's shadows.
    Ember,
    /// A cool blue.
    Tide,
    /// Greys only.
    Mono,
}

impl Tint {
    pub const ALL: [Tint; 4] = [Tint::Natural, Tint::Ember, Tint::Tide, Tint::Mono];

    pub fn label(self) -> &'static str {
        match self {
            Tint::Natural => "Natural",
            Tint::Ember => "Ember",
            Tint::Tide => "Tide",
            Tint::Mono => "Mono",
        }
    }

    /// Mix, shadow and highlight (sRGB hex) for a theme.
    fn colours(self, dark: bool) -> (f32, &'static str, &'static str) {
        match (self, dark) {
            (Tint::Natural, _) => (0.0, "#000000", "#FFFFFF"),
            (Tint::Ember, true) => (0.85, "#0E0A08", "#FF8A3D"),
            (Tint::Ember, false) => (0.85, "#7A2E0A", "#FFF4EC"),
            (Tint::Tide, true) => (0.85, "#06090F", "#7FA6FF"),
            (Tint::Tide, false) => (0.85, "#1C2E66", "#F1F5FF"),
            (Tint::Mono, true) => (1.0, "#0A0A0A", "#E6E6E6"),
            (Tint::Mono, false) => (1.0, "#3A3A3A", "#FFFFFF"),
        }
    }
}

/// A background setting chosen from a menu in Customize background.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Choice {
    Scope,
    Tint,
    Motion,
    Pointer,
}

impl Choice {
    /// What its row and its menu are called.
    pub fn title(self) -> &'static str {
        match self {
            Choice::Scope => "Show on",
            Choice::Tint => "Tint",
            Choice::Motion => "Motion",
            Choice::Pointer => "Pointer",
        }
    }

    /// The row that opens its menu.
    pub fn key(self) -> &'static str {
        match self {
            Choice::Scope => "preview-scope",
            Choice::Tint => "preview-tint",
            Choice::Motion => "preview-motion",
            Choice::Pointer => "preview-pointer",
        }
    }

    /// Its choices: name, whether it's the one in use, and the settings with it chosen.
    pub fn options(self, b: &Settings) -> Vec<(&'static str, bool, Settings)> {
        fn each<T: Copy + PartialEq>(
            b: &Settings,
            all: &[T],
            now: T,
            label: fn(T) -> &'static str,
            set: fn(&mut Settings, T),
        ) -> Vec<(&'static str, bool, Settings)> {
            all.iter()
                .map(|&v| {
                    let mut next = b.clone();
                    set(&mut next, v);
                    (label(v), v == now, next)
                })
                .collect()
        }
        match self {
            Choice::Scope => each(b, &[Scope::Empty, Scope::All], b.scope, Scope::label, |b, v| b.scope = v),
            Choice::Tint => each(b, &Tint::ALL, b.tint, Tint::label, |b, v| b.tint = v),
            Choice::Motion => each(b, &Motion::ALL, b.motion, Motion::label, |b, v| b.motion = v),
            Choice::Pointer => each(b, &Pointer::ALL, b.pointer, Pointer::label, |b, v| b.pointer = v),
        }
    }
}

/// The chat background settings, saved with the rest.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Settings {
    pub source: Source,
    pub effect: Effect,
    /// How soft the picture is, 0 (sharp) to 1 (soft colour only). Applied when it's prepared.
    #[serde(deserialize_with = "amount")]
    pub blur: f32,
    /// How much of the picture shows, 0 (a hint) to 1 (all it can). Behind the reading column it
    /// never goes past the readability floor (`veils`); past that only the edges get brighter.
    /// Saves from before the sliders wrote `strength` as a word; that's read in its place.
    #[serde(alias = "strength", deserialize_with = "amount")]
    pub visibility: f32,
    pub scope: Scope,
    pub motion: Motion,
    pub pointer: Pointer,
    pub tint: Tint,
    /// Film grain, 0 to 1.
    #[serde(deserialize_with = "amount")]
    pub grain: f32,
    /// Darkening toward the card's edges, 0 to 1.
    #[serde(deserialize_with = "amount")]
    pub vignette: f32,
    /// Ripples through the picture from where you click empty space.
    pub ripple: bool,
    /// The latest of Molly's own looks this workspace has been given (`introduce`); 0 in saves
    /// from before there were any.
    #[serde(default)]
    pub edition: u8,
}

/// Molly's current look for new chats: Shoreline in dots.
const EDITION: u8 = 2;

impl Default for Settings {
    fn default() -> Self {
        Settings {
            source: Source::Preset(Preset::Shore),
            effect: Effect::Dots,
            blur: 0.0,
            visibility: NEW_CHAT_VISIBILITY,
            scope: Scope::Empty,
            motion: Motion::Still,
            pointer: Pointer::Off,
            tint: Tint::Natural,
            grain: 0.0,
            vignette: 0.0,
            ripple: false,
            edition: EDITION,
        }
    }
}

/// A 0..1 amount, read from a number or from the words earlier saves used for the same thing
/// (Blur, Strength, Grain and Vignette were choices before they were sliders), so an older
/// workspace always loads. Anything else falls back to nothing rather than failing the load.
fn amount<'de, D: serde::Deserializer<'de>>(d: D) -> Result<f32, D::Error> {
    #[derive(Deserialize)]
    #[serde(untagged)]
    enum Saved {
        Number(f32),
        Word(String),
        Other(serde::de::IgnoredAny),
    }
    Ok(match Saved::deserialize(d)? {
        Saved::Number(n) if n.is_finite() => n.clamp(0.0, 1.0),
        Saved::Word(w) => match w.as_str() {
            "Off" => 0.0,
            "Low" => 0.4,
            "Soft" => 0.3,
            "Subtle" => 0.3,
            "Balanced" => BALANCED_VISIBILITY,
            "High" | "Strong" => 0.8,
            "Vivid" => 0.85,
            _ => 0.0,
        },
        _ => 0.0,
    })
}

/// What "Balanced" meant before Visibility was a slider.
const BALANCED_VISIBILITY: f32 = 0.55;

/// Where Visibility starts. A new chat's only text on the picture is its heading, so the
/// painting itself can show.
pub const NEW_CHAT_VISIBILITY: f32 = 1.0;

/// Prepared blur levels: the blur slider snaps to these when it's prepared, so a drag prepares
/// once per step reached, not once per pixel.
pub const BLUR_STEPS: f32 = 10.0;

impl Settings {
    /// The blur actually prepared: `blur` on its steps (`BLUR_STEPS`).
    pub fn prepared_blur(&self) -> f32 {
        (self.blur.clamp(0.0, 1.0) * BLUR_STEPS).round() / BLUR_STEPS
    }
}

impl Settings {
    /// Gives a workspace saved before new chats had a picture Molly's own, once, and one that
    /// shows Molly's picture plain its dots. A picture of your own stays as it is, and None or
    /// another texture chosen after this is kept.
    pub fn introduce(&mut self) {
        if self.edition < EDITION {
            match self.source {
                Source::Off => *self = Settings::default(),
                Source::Preset(_) if self.effect == Effect::None => self.effect = Effect::Dots,
                _ => {}
            }
        }
        self.edition = EDITION;
    }

    /// The same picture, shown in the same chats, with its look back as Molly draws it.
    pub fn fresh(&self) -> Settings {
        Settings { source: self.source.clone(), scope: self.scope, edition: self.edition, ..Default::default() }
    }

    /// Whether anything beyond the picture, its texture and how strong it is has been changed.
    pub fn finished(&self) -> bool {
        self.motion != Motion::Still
            || self.pointer != Pointer::Off
            || self.tint != Tint::Natural
            || self.grain > 0.0
            || self.vignette > 0.0
            || self.ripple
    }

    /// Whether anything here moves on its own, so the clock has to run.
    pub fn animates(&self) -> bool {
        self.source != Source::Off && (self.motion != Motion::Still || self.grain > 0.0)
    }

    /// Whether nothing in the finished picture ever moves, so it can be drawn once (`still.rs`).
    fn holds_still(&self) -> bool {
        self.motion == Motion::Still && self.pointer == Pointer::Off && self.grain == 0.0 && !self.ripple
    }

    /// Whether the live shader is needed at all; a plain still picture draws without it.
    pub fn shaded(&self) -> bool {
        self.effect == Effect::Dots || self.finished()
    }
}

/// The values the live shader reads each frame, moved without rebuilding the view.
pub struct Live {
    pub time: rune::Live<f32>,
    /// The pointer in the card's own unit square, or (-1, -1) once it's left.
    pub pointer: rune::Live<[f32; 2]>,
    /// How much the pointer effect shows: eased toward `inside` by the clock (0.2 s), so it
    /// fades in on enter and out on leave rather than snapping.
    pub presence: rune::Live<f32>,
    pub inside: bool,
    /// The pointer as drawn: eased toward the real one so the effect trails it softly.
    pub target: [f32; 2],
    /// How far through its life the last ripple is (0 to 1), and where it began (unit square);
    /// `-1` for none.
    pub ripple: rune::Live<[f32; 4]>,
    pub started: std::time::Instant,
    pub(crate) last_input: std::time::Instant,
    pub(crate) ripple_at: Option<std::time::Instant>,
}

impl Default for Live {
    fn default() -> Self {
        let now = std::time::Instant::now();
        Live {
            time: rune::Live::new(0.0),
            pointer: rune::Live::new([-1.0, -1.0]),
            presence: rune::Live::new(0.0),
            inside: false,
            target: [-1.0, -1.0],
            ripple: rune::Live::new([-1.0, 0.0, 0.0, 0.0]),
            started: now,
            last_input: now,
            ripple_at: None,
        }
    }
}

/// How long a ripple takes to cross the picture and settle.
const RIPPLE_SECS: f32 = 1.8;

const CLOCK: rune::WakeKey = rune::WakeKey::new(0x6d6f_6c6c_7962_6731);

/// How many times a second a background moving on its own is drawn, `idle` seconds after the last
/// input: 20 while you're at it, easing down to 8 over your first half minute away, so it never
/// changes pace in one step.
fn frames(idle: f32) -> f32 {
    20.0 - 12.0 * (idle / 30.0).clamp(0.0, 1.0)
}

impl crate::state::Molly {
    /// Moves the background's clock: as often as `frames` says, not at all when the
    /// window's hidden or nothing animates. A ripple runs at 60 fps while it's alive. Under
    /// Reduce motion the clock holds still (grain stays still too).
    pub fn tick_backdrop(&mut self, tx: &mut rune::Tx) {
        let b = &self.settings.backdrop;
        let now = std::time::Instant::now();
        let ripple_live =
            b.ripple && self.backdrop_live.ripple_at.is_some_and(|t| now.duration_since(t).as_secs_f32() < RIPPLE_SECS);
        // The pointer effect eases (presence toward in/out, position toward the pointer) at
        // 60 fps while it's moving, and stops once it's settled.
        let live = &mut self.backdrop_live;
        let want = if live.inside && b.pointer != Pointer::Off { 1.0 } else { 0.0 };
        let p = live.presence.get();
        let drawn = live.pointer.get();
        let easing = b.pointer != Pointer::Off
            && ((p - want).abs() > 0.002
                || (live.target[0] >= 0.0 && (drawn[0] - live.target[0]).hypot(drawn[1] - live.target[1]) > 0.0005));
        if easing {
            let k = if self.reduced_motion_seen.get() { 1.0 } else { 0.25 };
            live.presence.set(p + (want - p) * k);
            if live.target[0] >= 0.0 {
                let from = if drawn[0] < 0.0 { live.target } else { drawn };
                live.pointer.set([
                    from[0] + (live.target[0] - from[0]) * k * 1.4,
                    from[1] + (live.target[1] - from[1]) * k * 1.4,
                ]);
            }
        }
        let b = &self.settings.backdrop;
        let running = (b.animates() || ripple_live)
            && tx.window_visible()
            && self.backdrop_shown()
            && !self.reduced_motion_seen.get();
        if easing && !running {
            tx.wake_after_key(CLOCK, std::time::Duration::from_secs_f32(1.0 / 60.0));
            return;
        }
        if !running {
            tx.cancel_wake(CLOCK);
            if self.backdrop_live.ripple_at.is_some() && !ripple_live {
                self.backdrop_live.ripple_at = None;
                self.backdrop_live.ripple.set([-1.0, 0.0, 0.0, 0.0]);
            }
            return;
        }
        self.backdrop_live.time.set(now.duration_since(self.backdrop_live.started).as_secs_f32());
        if let Some(at) = self.backdrop_live.ripple_at {
            let through = now.duration_since(at).as_secs_f32() / RIPPLE_SECS;
            let [_, x, y, _] = self.backdrop_live.ripple.get();
            self.backdrop_live.ripple.set(if through < 1.0 { [through, x, y, 0.0] } else { [-1.0, 0.0, 0.0, 0.0] });
            if through >= 1.0 {
                self.backdrop_live.ripple_at = None;
            }
        }
        let idle = now.duration_since(self.backdrop_live.last_input).as_secs_f32();
        let fps = if easing || ripple_live { 60.0 } else { frames(idle) };
        tx.wake_after_key(CLOCK, std::time::Duration::from_secs_f32(1.0 / fps));
    }

    /// The pointer moved over the chat card at `uv` (its unit square).
    /// Only the pointer's live values move here, so the view needn't build again: the
    /// handler says so (`live_only`) only when it changed nothing else. It never does when the
    /// background's settings changed since the last build, so a choice made in the same
    /// frame (a click as the pointer crosses into the card) always shows.
    pub fn backdrop_pointer(&mut self, uv: [f32; 2], tx: &mut rune::Tx) {
        self.backdrop_live.last_input = std::time::Instant::now();
        if self.settings.backdrop.pointer == Pointer::Off {
            return;
        }
        self.backdrop_live.target = uv;
        self.backdrop_live.inside = true;
        self.tick_backdrop(tx);
        if self.backdrop_settings_drawn() {
            tx.live_only();
        }
    }

    /// The pointer entered (`true`) or left the chat card.
    pub fn backdrop_presence(&mut self, inside: bool, tx: &mut rune::Tx) {
        if self.settings.backdrop.pointer == Pointer::Off {
            return;
        }
        self.backdrop_live.inside = inside;
        self.tick_backdrop(tx);
        if self.backdrop_settings_drawn() {
            tx.live_only();
        }
    }

    /// Whether the background on screen was built from the settings as they are now.
    fn backdrop_settings_drawn(&self) -> bool {
        self.backdrop_drawn.borrow().as_ref() == Some(&self.settings.backdrop)
    }

    /// A press on empty space in the card: a ripple begins there.
    pub fn backdrop_ripple(&mut self, uv: [f32; 2]) {
        if !self.settings.backdrop.ripple || self.reduced_motion_seen.get() {
            return;
        }
        let now = std::time::Instant::now();
        self.backdrop_live.ripple_at = Some(now);
        self.backdrop_live.last_input = now;
        self.backdrop_live.ripple.set([0.0, uv[0], uv[1], 0.0]);
    }
}

/// The light a prepared picture has where text goes, as relative luminance (0 black to 1
/// white): the brightest and darkest of the 5% to 95% of cells under the reading column, so a
/// single star or shadow doesn't move the veil.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct Tone {
    pub bright: f32,
    pub dark: f32,
}

/// A picture ready to draw: Molly's copy, and what it measured.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Prepared {
    /// The `Settings` it was made from (`fingerprint`), so a change knows to prepare again.
    pub stamp: u64,
    pub path: String,
    pub tone: Tone,
    /// The light where a new chat has text on the picture itself: its header line and heading.
    #[serde(default)]
    pub heading: Option<Tone>,
    /// The picture's light for the window's ground (`light`).
    #[serde(default)]
    pub light: Option<String>,
}

impl Prepared {
    fn new(stamp: u64, path: &Path, picture: &RgbaImage, effect: Effect) -> Self {
        // Dots leave the heading's place bare, so only the header's button is on the picture.
        let heading = if effect == Effect::Dots { corner_tone(picture) } else { heading_tone(picture) };
        Prepared {
            stamp,
            path: path.to_string_lossy().into_owned(),
            tone: tone(picture),
            heading: Some(heading),
            light: None,
        }
    }
}

/// What a picture's look depends on, for its file name and to know when it's stale.
pub fn fingerprint(s: &Settings, dark: bool, original: Option<&[u8]>) -> u64 {
    let mut h = std::collections::hash_map::DefaultHasher::new();
    (9u8, &s.source, s.effect, (s.prepared_blur() * BLUR_STEPS) as u8, dark).hash(&mut h);
    if let Some(bytes) = original {
        bytes.len().hash(&mut h);
        bytes[..bytes.len().min(1 << 16)].hash(&mut h);
        bytes[bytes.len().saturating_sub(1 << 16)..].hash(&mut h);
    }
    h.finish()
}

/// Where Molly keeps prepared backgrounds.
pub fn dir() -> Option<PathBuf> {
    if cfg!(test) {
        return Some(std::env::temp_dir().join(format!("molly-test-backgrounds-{}", std::process::id())));
    }
    rune::dirs::AppDirs::new(crate::store::APP_ID).map(|d| d.data().join("backgrounds"))
}

/// Asks for one of the pictures `decode` reads.
pub(crate) fn dialog(title: &str) -> rune::FileDialogOptions {
    rune::FileDialogOptions {
        title: title.into(),
        filters: vec![("Pictures".into(), ["png", "jpg", "jpeg", "webp", "gif"].map(String::from).to_vec())],
        ..Default::default()
    }
}

/// Decodes and shrinks a chosen picture.
fn open(path: &Path) -> Result<(RgbaImage, Vec<u8>), String> {
    let (image, bytes) = decode(path, |image| {
        if image.width().max(image.height()) > LONGEST_EDGE {
            image.resize(LONGEST_EDGE, LONGEST_EDGE, imageops::FilterType::Lanczos3)
        } else {
            image
        }
    })?;
    Ok((image.to_rgba8(), bytes))
}

/// Decodes a chosen picture the way up it was taken, refusing what's too large to read safely.
/// `shrink` gets it before it is turned, which holds the whole picture twice.
/// Profile pictures read theirs with it too (`profile_picture.rs`).
pub(crate) fn decode(
    path: &Path,
    shrink: impl FnOnce(DynamicImage) -> DynamicImage,
) -> Result<(DynamicImage, Vec<u8>), String> {
    let file =
        std::fs::metadata(path).ok().filter(std::fs::Metadata::is_file).ok_or("Molly couldn't read that file.")?;
    if file.len() > MAX_BYTES {
        return Err("That picture is larger than 48 MB. Choose a smaller one.".into());
    }
    let bytes = std::fs::read(path).map_err(|_| "Molly couldn't read that file.".to_owned())?;
    Ok((decoded(&bytes, shrink)?, bytes))
}

/// The picture in `bytes`, as [`decode`] gives it.
pub(crate) fn decoded(bytes: &[u8], shrink: impl FnOnce(DynamicImage) -> DynamicImage) -> Result<DynamicImage, String> {
    let unreadable = || "Molly couldn't read that picture. Use PNG, JPEG, WebP or GIF.".to_owned();
    let reader = ImageReader::new(Cursor::new(bytes)).with_guessed_format().map_err(|_| unreadable())?;
    let (w, h) = reader.into_dimensions().map_err(|_| unreadable())?;
    let too_many = || "That picture has too many pixels. Choose a smaller one.".to_owned();
    if u64::from(w) * u64::from(h) > MAX_PIXELS {
        return Err(too_many());
    }
    let reader = ImageReader::new(Cursor::new(bytes)).with_guessed_format().map_err(|_| unreadable())?;
    let mut decoder = reader.into_decoder().map_err(|_| unreadable())?;
    // Deep colour takes twice the memory a pixel.
    if decoder.total_bytes() > 4 * MAX_PIXELS {
        return Err(too_many());
    }
    let orientation = decoder.orientation().unwrap_or(image::metadata::Orientation::NoTransforms);
    let mut image = shrink(DynamicImage::from_decoder(decoder).map_err(|_| DAMAGED.to_owned())?);
    image.apply_orientation(orientation);
    Ok(image)
}

/// Prepares `s`'s picture for `dark` (an effect's paper and ink follow the theme), writing it
/// into `dir`. Runs off the main thread; nothing here touches the UI.
pub fn prepare(s: &Settings, dark: bool, dir: &Path) -> Result<Option<Prepared>, String> {
    let (source, original) = match &s.source {
        Source::Off => return Ok(None),
        Source::Preset(p) => (preset_pixels(*p, dark), None),
        Source::Custom(path) => {
            let (image, bytes) = open(Path::new(path))?;
            (image, Some(bytes))
        }
    };
    let stamp = fingerprint(s, dark, original.as_deref());
    let path = dir.join(format!("background-{stamp:016x}.png"));
    let ground = dir.join(format!("light-{stamp:016x}.png"));
    if !ground.is_file() {
        let _ = std::fs::create_dir_all(dir);
        // Without it the ground is plain, which is no reason to go without the picture.
        let partial = ground.with_extension("png.part");
        let saved = light(&source, dark).save_with_format(&partial, image::ImageFormat::Png).is_ok();
        if !saved || std::fs::rename(&partial, &ground).is_err() {
            let _ = std::fs::remove_file(&partial);
        }
        prune(dir, "light-", 6);
    }
    let ground = ground.is_file().then(|| ground.to_string_lossy().into_owned());
    let ready =
        |picture: &RgbaImage| Prepared { light: ground.clone(), ..Prepared::new(stamp, &path, picture, s.effect) };
    if let Ok(existing) = image::open(&path) {
        return Ok(Some(ready(&existing.to_rgba8())));
    }
    let mut picture = textures::draw(&source, s.effect, dark);
    let blur = s.prepared_blur();
    if blur > 0.0 {
        // 0 to 24 px at the longest edge: from softened detail to colour alone.
        let scale = picture.width().max(picture.height()) as f32 / LONGEST_EDGE as f32;
        picture = imageops::fast_blur(&picture, blur * 24.0 * scale.max(0.25));
    }
    std::fs::create_dir_all(dir).map_err(|_| "Molly couldn't save the background.".to_owned())?;
    let mut out = Cursor::new(Vec::new());
    DynamicImage::ImageRgba8(picture.clone())
        .write_to(&mut out, image::ImageFormat::Png)
        .map_err(|_| "Molly couldn't save the background.".to_owned())?;
    // Written whole, then renamed, so a half-written file is never drawn.
    let partial = path.with_extension("png.part");
    std::fs::write(&partial, out.into_inner()).and_then(|_| std::fs::rename(&partial, &path)).map_err(|_| {
        let _ = std::fs::remove_file(&partial);
        "Molly couldn't save the background.".to_owned()
    })?;
    prune(dir, "background-", 6);
    Ok(Some(ready(&picture)))
}

/// The colours of `picture` with nothing left to make out: what lies on the window's ground. It's
/// blurred here, once, and small, so drawing it costs no more than any other picture. Held within
/// what text on the ground can be read on (`theme::light_range`).
fn light(picture: &RgbaImage, dark: bool) -> RgbaImage {
    let (w, h) = picture.dimensions();
    let small = imageops::resize(
        picture,
        LIGHT_EDGE,
        (LIGHT_EDGE * h / w.max(1)).clamp(1, 2 * LIGHT_EDGE),
        imageops::FilterType::Triangle,
    );
    let mut soft = imageops::fast_blur(&small, LIGHT_EDGE as f32 / 20.0);
    let [least, most] = crate::theme::light_range(dark);
    for p in soft.pixels_mut() {
        for v in &mut p.0[..3] {
            *v = (*v).clamp(least, most);
        }
        p[3] = 255;
    }
    soft
}
const LIGHT_EDGE: u32 = 160;

/// The picture's light over the window's ground, with the desktop's own light still in it where
/// the window is glass. More Contrast asks for a plain ground.
pub fn ground(s: &crate::state::Molly, dark: bool, glass: bool, still: bool) -> Option<rune::El> {
    if s.contrast() != crate::state::Contrast::Standard {
        return None;
    }
    let i = usize::from(dark);
    // The one before stays until the next has loaded, as the picture itself does.
    let image = [&s.settings.backdrop_prepared[i], &s.backdrop_shown_last[i]]
        .into_iter()
        .filter(|_| s.settings.backdrop.source != Source::Off)
        .filter_map(|p| p.as_ref()?.light.as_deref())
        .map(|path| s.picture(path, LIGHT_EDGE as f32))
        .find(rune::Image::is_ready)?;
    let light = crate::theme::light_alpha(dark) * if glass { 0.7 } else { 1.0 };
    Some(
        rune::el()
            .key("ground-light")
            .a11y_hidden()
            .pin(Some(0.0), Some(0.0), Some(0.0), Some(0.0))
            .pixels_fit(image.pixels(), rune::SurfaceFit::Fill)
            .opacity(light)
            .transition(if still { rune::Transition::none() } else { rune::Transition::opacity() }),
    )
}

/// Keeps the newest `keep` of the files named `prefix…` (switching back is instant) and removes
/// the rest.
fn prune(dir: &Path, prefix: &str, keep: usize) {
    let Ok(entries) = std::fs::read_dir(dir) else { return };
    let mut files: Vec<(std::time::SystemTime, PathBuf)> = entries
        .flatten()
        .filter(|e| e.file_name().to_string_lossy().starts_with(prefix))
        .filter_map(|e| Some((e.metadata().ok()?.modified().ok()?, e.path())))
        .collect();
    files.sort_by_key(|file| std::cmp::Reverse(file.0));
    for (_, path) in files.into_iter().skip(keep) {
        let _ = std::fs::remove_file(path);
    }
}

fn linear(v: u8) -> f32 {
    rune::color::extended_srgb_decode(v as f32 / 255.0)
}

fn luminance(p: &image::Rgba<u8>) -> f32 {
    0.2126 * linear(p[0]) + 0.7152 * linear(p[1]) + 0.0722 * linear(p[2])
}

/// The light where text goes: the middle 70% of the width (the reading column on any card
/// shape the picture is cropped to), all of the height. `bright` and `dark` are single pixels at
/// the 99.5th and 0.5th percentile, not averages: text sits on a dithered dot as readily as on
/// the field around it, so the floor must hold over the brightest dot that's more than a stray.
pub fn tone(image: &RgbaImage) -> Tone {
    tone_where(image, |x, _| (0.15..0.85).contains(&x))
}

/// The height a card needs for a new chat's heading to stay where `heading_tone` measures,
/// with recent chats under it and a few lines in the box. A shorter one lifts it.
pub const HEADING_MIN_H: f32 = 640.0;

/// The light behind a new chat's heading (`launch::HEADING_AT`) and the button at the end of
/// its header line, the only things there straight on the picture.
pub fn heading_tone(image: &RgbaImage) -> Tone {
    tone_where(image, |x, y| ((0.34..0.66).contains(&x) && (0.26..0.45).contains(&y)) || (x > 0.85 && y < 0.09))
}

/// The light behind the button at the end of a new chat's header line.
fn corner_tone(image: &RgbaImage) -> Tone {
    tone_where(image, |x, y| x > 0.85 && y < 0.09)
}

/// The light where `keep` accepts a point, given as its share of the width and the height.
fn tone_where(image: &RgbaImage, keep: impl Fn(f32, f32) -> bool) -> Tone {
    let (w, h) = image.dimensions();
    if w == 0 || h == 0 {
        return Tone { bright: 0.0, dark: 0.0 };
    }
    // A histogram of luminance over every second pixel each way: exact enough, and fast.
    let mut bins = [0u32; 1024];
    let mut n = 0u32;
    for y in (0..h).step_by(2) {
        for x in (0..w).step_by(2).filter(|&x| keep((x as f32 + 0.5) / w as f32, (y as f32 + 0.5) / h as f32)) {
            let l = luminance(image.get_pixel(x, y));
            bins[((l.clamp(0.0, 1.0) * 1023.0).round()) as usize] += 1;
            n += 1;
        }
    }
    let at = |q: f32| {
        let want = (n as f32 * q).round() as u32;
        let mut seen = 0;
        for (i, c) in bins.iter().enumerate() {
            seen += c;
            if seen >= want.max(1) {
                return i as f32 / 1023.0;
            }
        }
        1.0
    };
    Tone { bright: at(0.995), dark: at(0.005) }
}

/// WCAG contrast between two relative luminances.
fn contrast(a: f32, b: f32) -> f32 {
    (a.max(b) + 0.05) / (a.min(b) + 0.05)
}

/// The least veil (0 to 1) of `card` over a picture whose light runs `tone.dark..tone.bright`
/// that keeps `ink` at `target` contrast against the result everywhere. Blending is in sRGB,
/// as the window composites.
pub fn veil_floor(tone: Tone, card: Color, ink: Color, target: f32) -> f32 {
    let enc = |v: f32| rune::color::extended_srgb_encode(v);
    let dec = |v: f32| rune::color::extended_srgb_decode(v);
    // A grey of the picture's luminance stands for it: what the veil mixes is light, not hue.
    let mixed = |veil: f32, l: f32| {
        let ch = |c: f32| dec(veil * enc(c) + (1.0 - veil) * enc(l));
        0.2126 * ch(card.r) + 0.7152 * ch(card.g) + 0.0722 * ch(card.b)
    };
    let ink_l = ink.luminance();
    let ok = |veil: f32| [tone.bright, tone.dark].iter().all(|&l| contrast(ink_l, mixed(veil, l)) >= target);
    if ok(0.0) {
        return 0.0;
    }
    let (mut lo, mut hi) = (0.0f32, 1.0f32);
    for _ in 0..18 {
        let mid = (lo + hi) * 0.5;
        if ok(mid) {
            hi = mid;
        } else {
            lo = mid;
        }
    }
    hi
}

/// The veils the layers use: over the whole card, and the stronger one behind the column.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Veils {
    pub edge: f32,
    pub column: f32,
}

/// The veils for a picture, a theme and a strength. Behind the column: the floor for muted
/// text (`text_muted`, the quietest ink there) at `target`, plus a small margin, never less
/// than strength asks. At the edges: what strength asks, but never so little the picture
/// fights the column's feather.
pub fn veils(tone: Tone, visibility: f32, card: Color, muted: Color, target: f32) -> Veils {
    let v = visibility.clamp(0.0, 1.0);
    let floor = (veil_floor(tone, card, muted, target) + 0.04).min(1.0);
    // One even veil over the whole picture, no bands or fades: from 0.96 (a hint) down to the
    // floor at full Visibility, so text anywhere on the card keeps its contrast.
    let even = floor + (0.96 - floor).max(0.0) * (1.0 - v);
    let drawn = drawn_alpha(even);
    Veils { edge: drawn, column: drawn }
}

/// The alpha to draw for a veil that should cover `wanted` of the picture. Measured on screen,
/// the window lets about 1.3 times more of the picture through a translucent fill than an
/// sRGB blend predicts (a 0.78 veil over white shows as 0.72), so the alpha asked for is raised
/// to land where the measurement wanted it.
fn drawn_alpha(wanted: f32) -> f32 {
    (1.0 - (1.0 - wanted.clamp(0.0, 1.0)) / 1.3).clamp(0.0, 1.0)
}

/// The contrast text must keep at each Contrast setting.
pub fn text_target(contrast: crate::state::Contrast) -> f32 {
    match contrast {
        crate::state::Contrast::Standard => 4.5,
        crate::state::Contrast::High => 5.65,
        crate::state::Contrast::Maximum => 7.0,
    }
}

/// How much of a frosted panel is its own colour, when its text would allow less.
const FROST: f32 = 0.64;

/// A panel over the picture on a new chat: frosted, as clear as `ink` on it allows. Solid when
/// there's no picture under it.
pub fn frosted(s: &crate::state::Molly, panel: rune::El, dark: bool, surface: Color, ink: Color) -> rune::El {
    let shown = s.backdrop_shown().then(|| s.settings.backdrop_prepared[usize::from(dark)].as_ref()).flatten();
    let Some(picture) = shown else { return panel.fill(surface) };
    // Dots leave the card bare behind the box, so its tray is nearly solid: glass over nothing
    // only looks faint.
    if s.settings.backdrop.effect == Effect::Dots {
        // Without a graphics card the blur would be worked out again for each letter typed, and dots
        // showing through without it only look like dirt: the panel is solid.
        return if BY_PROCESSOR.get() {
            panel.fill(surface)
        } else {
            panel.fill(surface.alpha(0.92)).backdrop_blur(24.0)
        };
    }
    let floor = veil_floor(picture.tone, surface, ink, text_target(s.contrast())) + 0.04;
    panel.fill(surface.alpha(drawn_alpha(floor.max(FROST)))).backdrop_blur(24.0)
}

/// What Visibility's tooltip says, from what's chosen and what the picture measured.
pub fn advice(s: &Settings, tone: Option<Tone>) -> Option<&'static str> {
    let busy = tone.is_some_and(|t| t.bright - t.dark > 0.35);
    let bright = tone.is_some_and(|t| t.bright > 0.55);
    match () {
        // On a new chat there's no chat to scan yet, so only how strong it is matters.
        _ if s.scope == Scope::Empty && (0.15..=0.85).contains(&s.visibility) => None,
        _ if s.scope == Scope::All && s.visibility > 0.85 && (busy || bright) => {
            Some("A bright, busy picture at full strength can make the chat harder to scan. Text stays readable.")
        }
        _ if s.visibility > 0.85 => Some("As visible as Molly allows while keeping text readable."),
        _ if s.visibility < 0.15 => Some("Barely there. Good if you want the chat to stay quiet."),
        _ if s.blur < 0.1 && busy && s.effect == Effect::None => {
            Some("A busy picture: a little blur or an effect keeps it calm behind the chat.")
        }
        _ => None,
    }
}

// ── Preparing, from the app ──────────────────────────────────────────────────────────────

/// What's being prepared now, and the last failure to say under the setting.
#[derive(Default)]
pub struct Job {
    /// The fingerprint being prepared for each theme, so a second ask doesn't start another.
    pub running: [Option<u64>; 2],
    pub error: Option<String>,
    /// Small previews of Molly's pictures for Settings, by theme, once drawn.
    pub thumbs: [Option<Vec<(Preset, String)>>; 2],
    thumbs_running: [bool; 2],
    /// A detail of the chosen picture in every texture, by theme, for Customize background.
    pub textures: [Option<(Source, Vec<(Effect, String)>)>; 2],
    textures_running: [Option<Source>; 2],
    /// The finished picture for each theme, drawn once where there's no graphics card, and the
    /// card's size.
    still: [std::cell::RefCell<still::Still>; 2],
    card: Option<[f32; 2]>,
    /// Whether the shader draws it instead, with a theme's whole picture.
    shader_has: [std::cell::Cell<bool>; 2],
    /// The picture the shader took over from the one drawn once, which it doesn't fade in again.
    took_over: [std::cell::Cell<Option<u64>>; 2],
    /// The same for the small pictures to choose from.
    previews: std::cell::RefCell<Vec<(still::Look, still::Still)>>,
}

/// A texture swatch's picture, in pixels: twice its size on screen.
const SWATCH: (u32, u32) = (160, 96);

/// Draws a detail of `source` in every texture into `dir`: the right of Molly's pictures, where
/// their moon and cliffs are, or all of your own. Dots' is the plain detail; its dots are drawn
/// live over it (`dots_preview`).
pub fn swatches(source: &Source, dark: bool, dir: &Path) -> Option<Vec<(Effect, String)>> {
    let mut h = std::collections::hash_map::DefaultHasher::new();
    let changed = match source {
        Source::Custom(p) => std::fs::metadata(p).ok()?.modified().ok(),
        _ => None,
    };
    (3u8, source, dark, changed).hash(&mut h);
    let name = h.finish();
    let path = |e: Effect| dir.join(format!("texture-{name:016x}-{}.png", e.label().to_lowercase()));
    if !Effect::ALL.iter().all(|&e| path(e).is_file()) {
        let picture = match source {
            Source::Off => return None,
            Source::Preset(p) => {
                let whole = preset_pixels(*p, dark);
                let (w, h) = whole.dimensions();
                imageops::crop_imm(&whole, w * 11 / 20, h / 20, w * 9 / 20, h / 2).to_image()
            }
            Source::Custom(p) => open(Path::new(p)).ok()?.0,
        };
        let small = DynamicImage::ImageRgba8(picture)
            .resize_to_fill(SWATCH.0, SWATCH.1, imageops::FilterType::Triangle)
            .to_rgba8();
        std::fs::create_dir_all(dir).ok()?;
        for e in Effect::ALL {
            textures::draw(&small, e, dark).save(path(e)).ok()?;
        }
        prune(dir, "texture-", 6 * Effect::ALL.len());
    }
    Some(Effect::ALL.into_iter().map(|e| (e, path(e).to_string_lossy().into_owned())).collect())
}

impl crate::state::Molly {
    /// Draws Customize background's texture swatches for `dark`, once per picture, off the main
    /// thread. The ones for the picture before stay until the new ones are ready.
    pub fn sync_backdrop_textures(&mut self, dark: bool) {
        let i = usize::from(dark);
        let source = self.settings.backdrop.source.clone();
        let job = &self.backdrop_job;
        if source == Source::Off
            || job.textures_running[i].as_ref() == Some(&source)
            || job.textures[i].as_ref().is_some_and(|(s, _)| *s == source)
        {
            return;
        }
        let Some(dir) = dir() else { return };
        self.backdrop_job.textures_running[i] = Some(source.clone());
        self.spawn_job(move || {
            let made = swatches(&source, dark, &dir).unwrap_or_default();
            Box::new(move |s: &mut crate::state::Molly| {
                if s.backdrop_job.textures_running[i].as_ref() != Some(&source) {
                    return;
                }
                s.backdrop_job.textures_running[i] = None;
                s.backdrop_job.textures[i] = Some((source, made));
            })
        });
    }
}

impl crate::state::Molly {
    /// Draws Settings' preview of each of Molly's pictures for `dark`, once, off the main thread.
    pub fn sync_backdrop_thumbs(&mut self, dark: bool) {
        let i = usize::from(dark);
        if self.backdrop_job.thumbs[i].is_some() || self.backdrop_job.thumbs_running[i] {
            return;
        }
        let Some(dir) = dir() else { return };
        self.backdrop_job.thumbs_running[i] = true;
        self.spawn_job(move || {
            let made: Vec<(Preset, String)> = Preset::ALL
                .into_iter()
                .filter_map(|p| {
                    let path = dir.join(format!("thumb-{}-{}.png", p.key(), if dark { "dark" } else { "light" }));
                    if !path.is_file() {
                        std::fs::create_dir_all(&dir).ok()?;
                        let small = DynamicImage::ImageRgba8(preset_pixels(p, dark)).resize_to_fill(
                            320,
                            200,
                            imageops::FilterType::Triangle,
                        );
                        small.save(&path).ok()?;
                    }
                    Some((p, path.to_string_lossy().into_owned()))
                })
                .collect();
            Box::new(move |s: &mut crate::state::Molly| {
                s.backdrop_job.thumbs_running[i] = false;
                s.backdrop_job.thumbs[i] = Some(made);
            })
        });
    }
}

impl crate::state::Molly {
    /// Prepares the background for `dark` if its settings changed since it was last prepared.
    /// Cheap to call every poll: it compares settings and returns at once when nothing changed.
    pub fn sync_backdrop(&mut self, dark: bool) {
        let settings = self.settings.backdrop.clone();
        let i = usize::from(dark);
        if self.backdrop_job.shader_has[i].get() && !BY_PROCESSOR.get() {
            self.backdrop_job.still[i].take();
        }
        if settings.source == Source::Off {
            self.settings.backdrop_prepared[i] = None;
            return;
        }
        // Presets and custom pictures alike are named by their settings; a custom picture's
        // bytes join its name once read, so this compares the settings part.
        let want = fingerprint(&settings, dark, None);
        let have = self.settings.backdrop_prepared[i].as_ref().map(|p| p.stamp);
        let current = self.backdrop_stamps[i] == Some(want)
            && have.is_some()
            && self.settings.backdrop_prepared[i].as_ref().is_some_and(|p| Path::new(&p.path).is_file());
        if current || self.backdrop_job.running[i] == Some(want) {
            return;
        }
        let Some(dir) = dir() else { return };
        self.backdrop_job.running[i] = Some(want);
        self.spawn_job(move || {
            let result = prepare(&settings, dark, &dir);
            Box::new(move |s: &mut crate::state::Molly| {
                if s.backdrop_job.running[i] != Some(want) {
                    return;
                }
                s.backdrop_job.running[i] = None;
                match result {
                    Ok(prepared) => {
                        s.backdrop_job.error = None;
                        // The one drawn until now stays drawable until the new one decodes.
                        let old = s.settings.backdrop_prepared[i].take();
                        if old.is_some() {
                            s.backdrop_shown_last[i] = old;
                        }
                        s.settings.backdrop_prepared[i] = prepared;
                        s.backdrop_stamps[i] = Some(want);
                    }
                    Err(why) => {
                        s.backdrop_job.error = Some(why);
                        s.backdrop_stamps[i] = Some(want);
                    }
                }
            })
        });
    }

    /// Asks for a picture to use as the chat background.
    pub fn choose_backdrop_image(&mut self, tx: &mut rune::Tx) {
        tx.open_file(dialog("Choose a background picture"), |s: &mut crate::state::Molly, picked, _| match picked {
            Ok(Some(path)) => {
                s.backdrop_job.error = None;
                // Picking the same file again (edited since) prepares it afresh.
                s.backdrop_stamps = [None, None];
                s.backdrop_job.textures = [None, None];
                s.settings.backdrop.source = Source::Custom(path.to_string_lossy().into_owned());
            }
            Ok(None) => {}
            Err(e) => s.notify(format!("Couldn’t open the file picker. {e}")),
        });
    }

    /// Whether the chat on screen shows the background now.
    pub fn backdrop_shown(&self) -> bool {
        let b = &self.settings.backdrop;
        // While customizing, it shows whatever "Show on" says, so every choice can be seen.
        b.source != Source::Off
            && self.route == crate::state::Route::Chat
            && !self.onboarding.is_open()
            && !self.board_showing()
            && (self.backdrop_preview.is_some()
                || b.scope == Scope::All
                || self.current_thread().is_none_or(|t| t.items.is_empty()))
    }
}

// ── Drawing ──────────────────────────────────────────────────────────────────────────────

/// A chat page's own fill: clear while the background shows behind it, so the picture and its
/// veils (which keep text at AA) are what's under the text; the card's colour otherwise.
pub fn page_fill(s: &crate::state::Molly, card: Color) -> Color {
    // The card itself comes in with the end of setup, and the page must not be there before it.
    if s.arriving() {
        return Color::TRANSPARENT;
    }
    if s.backdrop_shown() && s.settings.backdrop_prepared.iter().any(Option::is_some) {
        Color::TRANSPARENT
    } else {
        card
    }
}

/// The picture `layers` would draw for this theme, asked for before the chat is on screen.
pub(crate) fn ahead(s: &crate::state::Molly, dark: bool) -> Option<rune::Image> {
    let prepared = s.settings.backdrop_prepared[usize::from(dark)].as_ref()?;
    Some(s.picture(&prepared.path, LONGEST_EDGE as f32 / s.ui_scale.max(1.0)))
}

/// The layers behind the chat card, in its coordinates. `card` is its fill, `ink` the quietest
/// ink straight on the picture, `target` the contrast it must keep (higher with more Contrast).
/// `landing` says it's a new chat's page, whose heading is the only text on the picture, and
/// `height` is the card's. `arriving` is the end of setup bringing it in.
/// Returns nothing while the picture loads.
pub fn layers(
    s: &crate::state::Molly,
    dark: bool,
    card: Color,
    ink: Color,
    target: f32,
    (landing, height): (bool, f32),
    reduced_motion: bool,
    arriving: Option<&crate::onboarding::arrival::Veil>,
) -> Option<rune::El> {
    use rune::{col, el};
    if !s.backdrop_shown() {
        return None;
    }
    let i = usize::from(dark);
    let size = LONGEST_EDGE as f32 / s.ui_scale.max(1.0);
    // What's drawn: the picture just prepared once it has decoded; until then the one before it
    // stays, so a change never blinks to the bare card or a "Loading" line.
    let fresh = s.settings.backdrop_prepared[i].as_ref();
    let b = &s.settings.backdrop;
    let roomy = landing && height >= HEADING_MIN_H;
    let veiled = |prepared: &Prepared| {
        let light = prepared.heading.filter(|_| roomy).unwrap_or(prepared.tone);
        let mut v = veils(light, b.visibility, card, ink, target);
        // Dots leave a new chat's heading on the bare card: with nothing else needing a veil, the
        // picture is as painted, and Visibility alone quiets it.
        if roomy && b.effect == Effect::Dots && veil_floor(light, card, ink, target) == 0.0 {
            v.edge = 0.96 * (1.0 - b.visibility.clamp(0.0, 1.0));
        }
        v
    };
    // Without a graphics card a still picture is drawn once, not by the shader for every frame. A
    // computer with one starts this way too, until its card is ready, and both look the same.
    let still = b.shaded() && b.holds_still() && arriving.is_none();
    let once = still && BY_PROCESSOR.get();
    let has_still = |stamp| still && s.backdrop_job.still[i].borrow().of_picture(stamp);
    let finished = |prepared: &Prepared| {
        let size = s.backdrop_job.card?;
        let zoom = size[1] / height.max(1.0);
        Some(look(b, prepared.stamp, dark, card, veiled(prepared).edge, landing, size, zoom, s.ui_scale))
    };
    // The whole picture is only asked for to draw from: kept loaded without being on screen, it
    // would be decoded again at every letter typed.
    let drawn = fresh.filter(|_| once).filter(|p| {
        let look = finished(p);
        look.is_some() && s.backdrop_job.still[i].borrow().has(look.as_ref())
    });
    let fresh_image = fresh.filter(|_| drawn.is_none()).map(|p| s.picture(&p.path, size));
    let (prepared, image) = match (fresh, fresh_image) {
        (Some(p), None) => (p, None),
        (Some(p), Some(img)) if img.is_ready() => (p, Some(img)),
        // The card has another size, which stretches what it had until that's drawn. Or the graphics
        // card has just taken over, and its shader waits for the whole picture to load again.
        (Some(p), _) if has_still(p.stamp) => (p, None),
        _ => {
            let shown = s.backdrop_shown_last[i].as_ref()?;
            if has_still(shown.stamp) {
                (shown, None)
            } else {
                let img = s.picture(&shown.path, size);
                if !img.is_ready() {
                    return None;
                }
                (shown, Some(img))
            }
        }
    };
    *s.backdrop_drawn.borrow_mut() = Some(b.clone());
    let v = veiled(prepared);
    let once = once || image.is_none();
    // The shader's first frame takes the still picture's place, and looks the same.
    if !once && has_still(prepared.stamp) {
        s.backdrop_job.took_over[i].set(Some(prepared.stamp));
    }
    let took_over = s.backdrop_job.took_over[i].get() == Some(prepared.stamp);
    s.backdrop_job.shader_has[i].set(!once);
    let veil = |a: f32| card.alpha(a.clamp(0.0, 1.0));
    // Fades in once ready; nothing moves under Reduce motion.
    let fade = if reduced_motion { rune::Transition::none() } else { rune::Transition::opacity() };
    // Keyed by its file, so a new effect, blur or picture crossfades over the last (the old
    // one leaves with the same fade as the new one arrives): Stipple melts into Mosaic.
    let mut crossfade = if reduced_motion {
        rune::Transition::none()
    } else {
        rune::Transition {
            springs: rune::SpringPair::new(rune::Spring::new(0.6, 0.0), rune::Spring::new(0.6, 0.0)),
            ..rune::Transition::opacity()
        }
    };
    if took_over {
        crossfade.insertion = rune::Transition::none().insertion;
    }
    let picture = image.as_ref().filter(|_| !once).map(|image| {
        let picture = el()
            .key(format!("backdrop-picture-{:016x}", prepared.stamp))
            .pin(Some(0.0), Some(0.0), Some(0.0), Some(0.0))
            .pixels_fit(image.pixels(), rune::SurfaceFit::Fill)
            .transition(crossfade);
        // A sidebar pulled past its limit widens the card a little, and the picture goes with it.
        s.grips.chat_part(picture)
    });
    // While the next one is being prepared, a soft light passes over the picture now shown, so
    // the change is felt as it's made.
    let preparing = s.backdrop_job.running[i].is_some();
    let picture = col()
        .key("backdrop-pictures")
        .pin(Some(0.0), Some(0.0), Some(0.0), Some(0.0))
        .children(picture)
        .children((preparing && !reduced_motion).then(|| shimmer(card, dark)));
    let picture = if took_over { picture.transition(rune::Transition::none()) } else { picture };
    // The picture and its edge veil are drawn together, so the live shader (when anything is
    // live) can move, tint and light the picture and open the edge veil under the pointer. The
    // column's wash stays outside it: nothing the shader does can lower the text's floor.
    let edge = el().key("backdrop-veil").pin(Some(0.0), Some(0.0), Some(0.0), Some(0.0)).fill(veil(v.edge));
    let edge = s.grips.chat_part(edge);
    let lit = col().key("backdrop-lit").pin(Some(0.0), Some(0.0), Some(0.0), Some(0.0)).child(picture);
    let lit = s.grips.chat_part(lit);
    let lit = if once {
        let mut still = s.backdrop_job.still[i].borrow_mut();
        if let (Some(look), Some(image)) = (finished(prepared), &image) {
            still.ask(look, image.pixels());
        }
        let drawn = el()
            .key("backdrop-still")
            .pin(Some(0.0), Some(0.0), Some(0.0), Some(0.0))
            .pixels_fit(still.shown(), rune::SurfaceFit::Fill);
        s.grips
            .chat_part(col().key("backdrop-lit").pin(Some(0.0), Some(0.0), Some(0.0), Some(0.0)))
            .on_layout(|s: &mut crate::state::Molly, [_, _, w, h]| s.backdrop_job.card = Some([w, h]))
            .child(drawn)
    } else if b.shaded() {
        lit.shader(shader(s, b, dark, card, v.edge, landing, arriving))
    } else {
        lit.child(edge)
    };
    // Under the page even as it leaves, or it would fade away over what comes.
    let mut root = col()
        .key("backdrop")
        .paint_order(-1)
        .pin(Some(0.0), Some(0.0), Some(0.0), Some(0.0))
        .a11y_hidden()
        .transition(fade)
        .child(lit);
    // The pointer is watched over the whole card without taking it: hover and presses still
    // reach the chat, and a press that no control handled (empty space) starts a ripple.
    if b.pointer != Pointer::Off || b.ripple {
        root = root
            .on_pointer_move_local(|s: &mut crate::state::Molly, p, tx| {
                s.backdrop_pointer([p.x / p.w.max(1.0), p.y / p.h.max(1.0)], tx)
            })
            .on_hover_change(|s: &mut crate::state::Molly, inside, tx| s.backdrop_presence(inside, tx))
            .on_any_press(|s: &mut crate::state::Molly, button, p, tx| {
                if button == rune::PointerButton::Primary && !crate::shell::outside(&p) {
                    s.backdrop_ripple([p.x / p.w.max(1.0), p.y / p.h.max(1.0)]);
                    s.tick_backdrop(tx);
                }
            });
    }
    Some(root)
}

/// A band of light that sweeps across the picture while its next look is prepared: Molly's
/// preparing state, on the picture itself instead of in words.
pub fn shimmer(card: Color, dark: bool) -> rune::El {
    // Not worth asking a computer without a graphics card for one, which it wouldn't give back.
    if BY_PROCESSOR.get() {
        return rune::el();
    }
    let glow = if dark { Color::WHITE.alpha(0.10) } else { card.alpha(0.55) };
    rune::el()
        .key("backdrop-shimmer")
        .pin(Some(0.0), Some(0.0), Some(0.0), Some(0.0))
        .shader(rune::ElementShader::new(SHIMMER.with(Clone::clone)).with_clock().uniform_color(glow))
        .transition(rune::Transition::opacity())
}

const SHIMMER_SRC: &str = r#"
@fragment
fn fs_main(in: RuneShaderIn) -> @location(0) vec4<f32> {
    let glow = vec4<f32>(rune_param(0u), rune_param(1u), rune_param(2u), rune_param(3u));
    // A soft diagonal band, 1.6 s across the card and back out the other side.
    let x = in.uv.x + in.uv.y * 0.35;
    let p = fract(u_rune.time / 1.6) * 1.8 - 0.4;
    let band = exp(-pow((x - p) / 0.14, 2.0));
    return vec4<f32>(glow.rgb * glow.a * band, glow.a * band);
}
"#;

thread_local! {
    static SHIMMER: rune::ShaderSpec = rune::ShaderSpec::new(SHIMMER_SRC);
}

const SHADER_SRC: &str = include_str!("backdrop.wgsl");
const ARRIVING_SRC: &str = concat!(
    include_str!("backdrop.wgsl"),
    "\n",
    include_str!("onboarding/wave.wgsl"),
    "\n",
    include_str!("backdrop_arriving.wgsl")
);

thread_local! {
    static SPEC: rune::ShaderSpec = rune::ShaderSpec::new(SHADER_SRC);
    static ARRIVING: rune::ShaderSpec = rune::ShaderSpec::with_entry_point(ARRIVING_SRC, "fs_arriving");
}

/// What the background is drawn with, at rest and as setup brings it in.
pub(crate) fn specs() -> [rune::ShaderSpec; 2] {
    [SPEC.with(Clone::clone), ARRIVING.with(Clone::clone)]
}

/// The live shader for these settings: the static values packed in its param order
/// (`backdrop.wgsl`), with time, pointer, presence and ripple bound live.
fn shader(
    s: &crate::state::Molly,
    b: &Settings,
    dark: bool,
    card: Color,
    edge: f32,
    landing: bool,
    arriving: Option<&crate::onboarding::arrival::Veil>,
) -> rune::ElementShader {
    let (tint, shadow, light) = b.tint.colours(dark);
    let hex = |h: &str| rune::color::hex(h).unwrap_or(Color::BLACK);
    let (shadow, light) = (hex(shadow), hex(light));
    let [spec, behind] = specs();
    let live = &s.backdrop_live;
    let shader = rune::ElementShader::new(if arriving.is_some() { &behind } else { &spec })
        .live_f32(&live.time) // 0
        .uniform_f32(b.motion.code()) // 1
        .uniform_f32(1.0) // 2
        .live_vec2(&live.pointer) // 3, 4
        .uniform_f32(b.pointer.code()) // 5
        .live_f32(&live.presence) // 6
        .uniform_f32(POINTER_RADIUS) // 7
        .uniform_f32(b.grain.clamp(0.0, 1.0) * 0.14) // 8
        .uniform_f32(tint) // 9
        .uniform_vec4([shadow.r, shadow.g, shadow.b, light.r]) // 10..13
        .uniform_vec2([light.g, light.b]) // 14, 15
        .uniform_f32(b.vignette.clamp(0.0, 1.0) * 0.8) // 16
        .live_vec4(&live.ripple) // 17..20 (life, x, y, -)
        .uniform_f32(if dark { 1.0 } else { 0.0 }) // 21
        .uniform_vec4([card.r, card.g, card.b, edge]) // 22..25
        .uniform_f32(column_reach()) // 26
        .uniform_f32(match (b.effect, landing) {
            // 27
            (Effect::Dots, true) => 2.0,
            (Effect::Dots, false) => 1.0,
            _ => 0.0,
        })
        .uniform_f32(DOT_PITCH); // 28
    match arriving {
        Some(veil) => veil.on(shader),
        None => shader,
    } // 29..38
}

/// The same values as [`shader`]'s, for drawing the picture once. `size` is the card's in the
/// window, which Interface size makes `zoom` times what the card itself counts.
fn look(
    b: &Settings,
    stamp: u64,
    dark: bool,
    card: Color,
    edge: f32,
    landing: bool,
    size: [f32; 2],
    zoom: f32,
    scale: f32,
) -> still::Look {
    let srgb = |c: Color| [c.r, c.g, c.b].map(rune::color::extended_srgb_encode);
    let (tint, shadow, light) = b.tint.colours(dark);
    let hex = |h: &str| srgb(rune::color::hex(h).unwrap_or(Color::BLACK));
    still::Look {
        stamp,
        size: size.map(|side| side / zoom),
        scale: scale * zoom,
        dark,
        card: srgb(card),
        edge,
        column: column_reach(),
        dots: match (b.effect, landing) {
            (Effect::Dots, true) => 2,
            (Effect::Dots, false) => 1,
            _ => 0,
        },
        tint,
        shadow: hex(shadow),
        light: hex(light),
        vignette: b.vignette.clamp(0.0, 1.0) * 0.8,
        pitch: DOT_PITCH,
    }
}

/// The dots' pitch, in points.
pub(crate) const DOT_PITCH: f32 = 4.0;

/// A small, still preview of the picture at `path`, in dots when `dots`, over `card`: `size` large, in
/// points, and read at `sharp` points. `None` while the picture loads.
pub fn preview(
    s: &crate::state::Molly,
    path: &str,
    sharp: f32,
    size: [f32; 2],
    dots: bool,
    dark: bool,
    card: Color,
) -> Option<rune::El> {
    let filling = || rune::el().pin(Some(0.0), Some(0.0), Some(0.0), Some(0.0));
    let showing = |pixels: &rune::Pixels| filling().pixels_fit(pixels, rune::SurfaceFit::Fill);
    let picture = || Some(s.picture(path, sharp)).filter(rune::Image::is_ready);
    if !dots {
        return picture().map(|picture| showing(picture.pixels()));
    }
    if !BY_PROCESSOR.get() {
        return picture().map(|picture| filling().child(showing(picture.pixels())).shader(dots_preview(dark, card)));
    }
    // Drawn once without a graphics card, as the background itself is.
    let zoom = s.settings.interface_scale.map_or(1.0, |percent| f32::from(percent) / 100.0);
    let mut h = std::collections::hash_map::DefaultHasher::new();
    path.hash(&mut h);
    let still = still::Look {
        stamp: h.finish(),
        size,
        scale: s.ui_scale * zoom,
        dots: 3,
        column: 0.0,
        pitch: PREVIEW_PITCH,
        ..look(&Settings::default(), 0, dark, card, 0.0, false, size, 1.0, 1.0)
    };
    let mut drawn = s.backdrop_job.previews.borrow_mut();
    let at = drawn.iter().position(|(of, _)| *of == still);
    let at = match at {
        Some(at) => at,
        None => {
            let picture = picture()?;
            // More than any page shows at once.
            if drawn.len() >= 32 {
                drawn.clear();
            }
            let mut new = still::Still::default();
            new.ask(still.clone(), picture.pixels());
            drawn.push((still, new));
            drawn.len() - 1
        }
    };
    Some(showing(drawn[at].1.shown()))
}

/// The dots' pitch in a preview, in points.
const PREVIEW_PITCH: f32 = 2.0;

fn dots_preview(dark: bool, card: Color) -> rune::ElementShader {
    let spec = SPEC.with(Clone::clone);
    rune::ElementShader::new(&spec)
        .uniform_vec4([0.0, 0.0, 0.0, -1.0]) // 0..3: still, no pointer
        .uniform_vec4([-1.0, 0.0, 0.0, 1.0]) // 4..7
        .uniform_vec4([0.0; 4]) // 8..11: no grain, no tint
        .uniform_vec4([0.0; 4]) // 12..15
        .uniform_vec4([0.0, -1.0, 0.0, 0.0]) // 16..19: no vignette or ripple
        .uniform_vec4([0.0, if dark { 1.0 } else { 0.0 }, card.r, card.g]) // 20..23
        .uniform_vec4([card.b, 0.0, 1.0, 3.0]) // 24..27
        .uniform_f32(PREVIEW_PITCH) // 28
}

/// The reading column's half-width plus its feather, as a share of the card's width: where the
/// pointer may never thin the veil.
fn column_reach() -> f32 {
    let share = COLUMN_SHARE.with(|c| c.get()).unwrap_or(0.62).clamp(0.2, 1.0);
    let half = share / 2.0;
    half + (half * 0.4).min(0.18)
}

/// How far the pointer's effect reaches, in points: about a paragraph's width.
const POINTER_RADIUS: f32 = 260.0;

thread_local! {
    /// Whether the processor draws the window being built (set as each window starts its view).
    pub static BY_PROCESSOR: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
    /// The reading column's share of the card's width this frame (set by the shell).
    pub static COLUMN_SHARE: std::cell::Cell<Option<f32>> = const { std::cell::Cell::new(None) };
}

// ── Molly's own pictures ─────────────────────────────────────────────────────────────────

const PRESET_W: u32 = 1600;
const PRESET_H: u32 = 1000;

/// William Bradford's *The Coast of Labrador*, for light themes (public domain via the Art
/// Institute of Chicago, CC0).
const SHORE_DAY: &[u8] = include_bytes!("../packaging/backgrounds/bradford-coast-of-labrador.jpg");
/// Martin Johnson Heade's *Point Judith, Rhode Island*, for dark ones (public domain via the
/// Cleveland Museum of Art, CC0).
const SHORE_NIGHT: &[u8] = include_bytes!("../packaging/backgrounds/heade-point-judith.jpg");

/// Molly's pictures: the shore as painted, day or night with the theme.
pub fn preset_pixels(preset: Preset, dark: bool) -> RgbaImage {
    let open = |bytes: &[u8]| {
        image::load_from_memory(bytes).map(|i| i.to_rgba8()).unwrap_or_else(|_| RgbaImage::new(PRESET_W, PRESET_H))
    };
    match preset {
        Preset::Shore => open(if dark { SHORE_NIGHT } else { SHORE_DAY }),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn flat(l: u8) -> RgbaImage {
        RgbaImage::from_pixel(64, 64, image::Rgba([l, l, l, 255]))
    }

    #[test]
    fn the_veil_floor_keeps_muted_text_at_aa_over_the_brightest_and_darkest_light() {
        let card_dark = rune::color::hex("#171717").unwrap();
        let muted_dark = rune::color::hex("#C6C6C6").unwrap();
        // A white picture under light-grey text on a dark card needs a heavy veil; a black one
        // needs none.
        let white = tone(&flat(255));
        let black = tone(&flat(0));
        let heavy = veil_floor(white, card_dark, muted_dark, 4.5);
        assert!(heavy > 0.6, "{heavy}");
        assert_eq!(veil_floor(black, card_dark, muted_dark, 4.5), 0.0);
        // Whatever it finds holds: blend and check.
        let enc = rune::color::extended_srgb_encode;
        let dec = rune::color::extended_srgb_decode;
        let mixed = dec(heavy * enc(card_dark.r) + (1.0 - heavy) * enc(1.0));
        assert!(contrast(muted_dark.luminance(), mixed) >= 4.49);
    }

    #[test]
    fn every_visibility_stays_at_or_above_the_floor() {
        let card = rune::color::hex("#FFFFFF").unwrap();
        let muted = rune::color::hex("#4C4C4C").unwrap();
        let t = tone(&flat(10));
        let floor = veil_floor(t, card, muted, 4.5);
        for v in [0.0, 0.3, 0.6, 0.8, 1.0] {
            assert!(veils(t, v, card, muted, 4.5).column >= floor, "{v}");
        }
    }

    #[test]
    fn saves_from_before_the_sliders_still_load() {
        let old = r#"{"source":{"Custom":"/x.jpg"},"effect":"Halftone","blur":"Off","strength":"Vivid","scope":"All",
            "motion":"Still","pointer":"Off","tint":"Natural","grain":"Off","vignette":"High","ripple":false}"#;
        let s: Settings = serde_json::from_str(old).expect("an older save loads");
        assert_eq!((s.blur, s.grain), (0.0, 0.0));
        assert_eq!(s.visibility, 0.85);
        assert_eq!(s.vignette, 0.8);
        assert_eq!(s.effect, Effect::Mosaic);
        let new: Settings = serde_json::from_str(&serde_json::to_string(&s).unwrap()).unwrap();
        assert_eq!(new, s, "and saves back as numbers");
    }

    #[test]
    fn saves_naming_a_retired_picture_load_as_the_shore() {
        for name in ["Dunes", "Nocturne", "Redon"] {
            let s: Settings = serde_json::from_str(&format!(r#"{{"source":{{"Preset":"{name}"}}}}"#)).expect("loads");
            assert_eq!(s.source, Source::Preset(Preset::Shore), "{name}");
        }
    }

    #[test]
    fn saves_naming_a_retired_texture_or_motion_load_as_what_took_its_place() {
        for (name, now) in [
            ("Dither", Effect::Stipple),
            ("Scanlines", Effect::Engraving),
            ("Halftone", Effect::Mosaic),
            ("Ascii", Effect::Stitch),
        ] {
            let s: Settings = serde_json::from_str(&format!(r#"{{"effect":"{name}","motion":"Drift","ripple":true}}"#))
                .expect("loads");
            assert_eq!((s.effect, s.motion, s.ripple), (now, Motion::Mist, true), "{name}");
        }
    }

    #[test]
    fn a_moving_background_slows_down_gently_while_you_are_away() {
        assert_eq!((frames(0.0), frames(30.0), frames(3600.0)), (20.0, 8.0, 8.0));
        assert!((1..30).all(|s| frames(s as f32 - 1.0) - frames(s as f32) < 0.5));
    }

    #[test]
    fn effects_keep_the_size_and_follow_the_theme_paper() {
        let src = RgbaImage::from_fn(120, 80, |x, _| image::Rgba([(x * 2) as u8, 80, 160, 255]));
        for e in Effect::ALL {
            for dark in [false, true] {
                let out = textures::draw(&src, e, dark);
                assert_eq!(out.dimensions(), src.dimensions(), "{e:?}");
            }
        }
        // Light paper stays light: a light theme's mosaic is mostly bright.
        let light = tone(&textures::draw(&src, Effect::Mosaic, false));
        let dark = tone(&textures::draw(&src, Effect::Mosaic, true));
        assert!(light.bright > dark.bright);
    }

    #[test]
    fn a_new_chat_heading_keeps_its_contrast_over_the_shore_at_full_visibility() {
        for dark in [true, false] {
            let mc = crate::theme::colors(dark);
            let light = heading_tone(&preset_pixels(Preset::Shore, dark));
            let veil = veils(light, 1.0, mc.page_card, mc.text, 4.5).column;
            assert!(veil >= veil_floor(light, mc.page_card, mc.text, 4.5), "dark={dark}");
            assert!(veil < 0.5, "the painting shows, dark={dark}: {veil}");
        }
    }

    #[test]
    fn new_chats_get_the_shore_once_and_none_stays_none() {
        // Saved before new chats had a picture.
        let mut s: Settings = serde_json::from_str(r#"{"source":"Off","scope":"All"}"#).unwrap();
        s.introduce();
        assert_eq!(s, Settings::default());
        s.source = Source::Off;
        let mut again: Settings = serde_json::from_str(&serde_json::to_string(&s).unwrap()).unwrap();
        again.introduce();
        assert_eq!(again.source, Source::Off, "None chosen since is kept");
        // Molly's picture shown plain gets its dots once; a texture chosen since is kept.
        let mut plain: Settings =
            serde_json::from_str(r#"{"source":{"Preset":"Shore"},"effect":"None","scope":"Empty"}"#).unwrap();
        plain.introduce();
        assert_eq!(plain.effect, Effect::Dots);
        plain.effect = Effect::None;
        plain.introduce();
        assert_eq!(plain.effect, Effect::None);
        let mut own: Settings = serde_json::from_str(r#"{"source":{"Custom":"/x.jpg"},"scope":"All"}"#).unwrap();
        own.introduce();
        assert_eq!((own.source, own.scope), (Source::Custom("/x.jpg".into()), Scope::All), "a chosen picture is kept");
    }

    #[test]
    fn presets_draw_without_a_file() {
        for p in Preset::ALL {
            let img = preset_pixels(p, true);
            assert!(img.width() >= 1000, "{p:?}");
        }
    }
}
