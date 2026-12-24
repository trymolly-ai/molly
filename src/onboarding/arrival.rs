//! How setup ends. The card leaves and the painted shore opens to the whole window; its dots
//! gather into "Welcome to Molly"; then a wave goes out from the words, and the app comes in
//! behind it: the chat card dot by dot, then the parts of it in the order they are read.
//!
//! The shore, the card behind the wave and the words are drawn by `arrival.wgsl`, on the same dots
//! as New chat's background, so nothing is cut away: the last frame of this is the app itself.
//! One clock moves a few `Live` values, and every part of the app that comes in is bound to one
//! (`come`) only while this runs. The view builds three times: as setup closes, once more while
//! the words hold still, to have the app ready under them, and when it's over.
//!
//! With Reduce Motion, or no graphics chip, the words fade in, hold, and the app fades in.

use std::cell::{Cell, RefCell};
use std::time::Duration;

use rune::{Color, Cx, Drag, El, ElementShader, Live, Phase, ShaderSpec, Tx, el, icon, text};

use super::art::{Art, FOCUS, LONGEST_STEP};
use crate::backdrop::DOT_PITCH;
use crate::shell;
use crate::state::{Molly, Route};
use crate::theme::{self, GUTTER, MollyColors};

const CLOCK: rune::WakeKey = rune::WakeKey::new(0x6d6f_6c6c_7961_7272);

// ── When things happen, in seconds ──
/// A press this soon was the last of a double click on the key that began it, and the card is
/// still on its way out.
const DEAF: f64 = 0.36;
// On the words' clock, which starts as setup closes: when each starts, and how long it takes.
const OPEN: [f64; 2] = [0.18, 1.25];
const LINE: [f64; 2] = [0.46, 0.80];
const MARK: [f64; 2] = [0.56, 1.00];
/// The app is built under the words here, while nothing but the dots' slow drift moves.
const READY: f64 = 1.75;
const WAVE: f64 = 2.35;
// On the wave's.
const LEAVE: f64 = 0.30;
const FRONT: f64 = 1.05;
const FLY: f64 = 0.80;
/// The card's hairline, once its dots have met.
const EDGE: [f64; 2] = [0.95, 0.4];
const OVER: f64 = 1.62;
/// How much faster the rest goes once a key or a click asks for the app.
const HURRY: f64 = 1.7;
// The plain one: the words fade in once the card has gone, hold whole, and are out of the way of
// the app that fades in after them.
const WORDS_IN: [f64; 2] = [0.20, 0.35];
const HOLD: f64 = 1.2;
const WORDS_OUT: [f64; 2] = [0.0, 0.18];
const APP_IN: [f64; 2] = [0.14, 0.36];

/// The last row that starts later than the one before it: a long list is there with the rest.
const ROWS: usize = 17;

/// A part of the app that comes in by itself.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Part {
    /// A whole pane, which only the plain arrival fades. The others are in one.
    Pane,
    /// The sidebar's lines, from the top. Each asks for its place as it's built.
    Row,
    /// The small wordmark, there when the large one has landed on it.
    Mark,
    Toggle,
    /// The header's tools, and the workspace tools' card.
    Tools,
    /// The grips between the panes.
    Seam,
    /// The chat box, or what a new chat shows instead of it.
    Box,
    /// The box's controls, left to right.
    Control,
    Recent,
    Name,
}

struct Slot {
    part: Part,
    nth: usize,
    shown: Live<f32>,
    offset: Live<[f32; 2]>,
}

/// When a part starts on the wave's clock, how long it takes, and where it comes from. Each is
/// carried the way the wave goes: the sidebar toward its edge, the box up into its place.
fn cue(part: Part, nth: usize) -> (f64, f64, [f32; 2]) {
    let n = nth as f64;
    match part {
        Part::Pane => (0.0, 0.0, [0.0; 2]),
        Part::Mark => (FLY, 0.0, [0.0; 2]),
        Part::Toggle => (0.66, 0.4, [8.0, 0.0]),
        Part::Row => (0.60 + 0.030 * n.min(ROWS as f64), 0.50, [14.0, 0.0]),
        Part::Box => (0.74, 0.68, [0.0, 30.0]),
        Part::Control => (0.90 + 0.05 * n, 0.46, [-8.0, 0.0]),
        Part::Tools => (0.94, 0.5, [-10.0, 0.0]),
        Part::Seam => (1.0, 0.5, [0.0; 2]),
        Part::Recent => (0.98, 0.56, [0.0, 20.0]),
        Part::Name => (1.10, 0.5, [0.0, 10.0]),
    }
}

/// When the heading's `nth` word starts, and how long it takes.
fn word_cue(nth: usize) -> (f64, f64) {
    (0.56 + 0.065 * nth as f64, 0.62)
}

const HEADING: usize = 8;

/// Fast at first, then a long soft landing (a spring that never passes its rest), over at 1.
fn land(p: f64) -> f32 {
    const K: f64 = 8.5;
    let at = |x: f64| 1.0 - (1.0 + K * x) * (-K * x).exp();
    (at(p.clamp(0.0, 1.0)) / at(1.0)) as f32
}

/// Gentle at both ends, more so where it lands.
fn glide(p: f64) -> f32 {
    let u = 1.0 - (1.0 - p.clamp(0.0, 1.0)).powi(3);
    (u * u * (3.0 - 2.0 * u)) as f32
}

fn part_of(now: f64, [start, secs]: [f64; 2]) -> f64 {
    ((now - start) / secs).clamp(0.0, 1.0)
}

/// What the poll should do about a step of the clock.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Step {
    Wait,
    /// The app goes in under the words.
    Ready,
    Over,
}

pub struct Arrival {
    /// Reduce Motion, or no graphics chip.
    plain: bool,
    /// Seconds since setup closed. The words stop where they are when the wave sets off.
    words: f64,
    wave: Option<f64>,
    hurried: bool,
    ready: bool,
    last: Option<f64>,
    /// How far the painting has drawn back, how far it has moved to New chat's, the wave, the clock.
    shore: Live<[f32; 4]>,
    /// The line, the mark, how far they have let go, and whether the mark has set off.
    letters: Live<[f32; 4]>,
    /// The words, and the shore behind them. The plain ones fade by these; the others are only taken
    /// away once there is nothing of them left, so that they cost nothing for the rest of it.
    faded: Live<f32>,
    under: Live<f32>,
    /// How far the wave has gone when it has left the window behind it, of its whole way.
    spent: Cell<f32>,
    /// The wordmark on its way to its own place: whether it shows, where, how large, and its ink.
    flying: Live<f32>,
    flight: Live<[f32; 2]>,
    size: Live<f32>,
    ink: Live<Color>,
    /// Where it goes, and the inks it leaves and lands in. A window with no wordmark has none.
    home: Cell<Option<Home>>,
    /// The chat card's hairline, and what it comes to.
    edge: Live<Color>,
    outline: Cell<Color>,
    heading: [Live<[f32; 4]>; HEADING / 4],
    slots: RefCell<Vec<Slot>>,
    /// Rows and controls given a place in this build.
    counted: Cell<[usize; 2]>,
}

#[derive(Clone, Copy)]
struct Home {
    by: [f32; 2],
    scale: f32,
    inks: [Color; 2],
}

impl Arrival {
    fn new(plain: bool, ink: Color) -> Self {
        Arrival {
            plain,
            words: 0.0,
            wave: None,
            hurried: false,
            ready: false,
            last: None,
            shore: Live::new([0.0; 4]),
            letters: Live::new([0.0; 4]),
            faded: Live::new(0.0),
            under: Live::new(1.0),
            spent: Cell::new(1.0),
            flying: Live::new(0.0),
            flight: Live::new([0.0; 2]),
            size: Live::new(1.0),
            ink: Live::new(ink),
            home: Cell::new(None),
            edge: Live::new(Color::TRANSPARENT),
            outline: Cell::new(Color::TRANSPARENT),
            heading: std::array::from_fn(|_| Live::new([0.0; 4])),
            slots: RefCell::default(),
            counted: Cell::default(),
        }
    }

    /// It takes the keyboard and the pointer: a press asks for the app and does nothing else.
    fn holds_input(&self) -> bool {
        !self.hurried
    }

    fn hurry(&mut self) {
        if self.words < DEAF {
            return;
        }
        self.hurried = true;
        self.wave.get_or_insert(0.0);
    }

    fn step(&mut self, t: f64) -> Step {
        let dt = self.last.map_or(0.0, |last| (t - last).clamp(0.0, LONGEST_STEP));
        self.last = Some(t);
        let (wave_at, over, ready) = if self.plain {
            let whole = WORDS_IN[0] + WORDS_IN[1];
            (whole + HOLD, APP_IN[0] + APP_IN[1], whole + HOLD * 0.5)
        } else {
            (WAVE, OVER, READY)
        };
        match &mut self.wave {
            Some(wave) => *wave += dt * if self.hurried { HURRY } else { 1.0 },
            None => {
                self.words += dt;
                if self.words >= wave_at {
                    self.wave = Some(0.0);
                }
            }
        }
        self.show();
        if !self.ready && (self.words >= ready || self.wave.is_some()) {
            self.ready = true;
            // The wave waits for the app it brings in.
            self.last = None;
            return Step::Ready;
        }
        if self.wave.is_some_and(|wave| wave >= over) { Step::Over } else { Step::Wait }
    }

    fn show(&self) {
        let (words, wave) = (self.words, self.wave.unwrap_or(0.0));
        if self.plain {
            let app = part_of(wave, APP_IN) as f32;
            self.faded.set((part_of(words, WORDS_IN) * (1.0 - part_of(wave, WORDS_OUT))) as f32);
            self.under.set(1.0 - app);
            for slot in self.slots.borrow().iter() {
                slot.shown.set(if slot.part == Part::Pane { app } else { 1.0 });
            }
            return;
        }
        let front = part_of(wave, [0.0, FRONT]).powf(1.25) as f32;
        let open = part_of(words + wave, OPEN);
        // The shore goes on opening when a press cut the words short.
        let since = words + wave;
        let settle = part_of(since, [WAVE - 0.25, 0.85]).max(part_of(wave, [0.0, 0.65]));
        self.shore.set([
            (open * open * (3.0 - 2.0 * open)) as f32,
            (settle * settle * (3.0 - 2.0 * settle)) as f32,
            front,
            since as f32,
        ]);
        self.under.set(if front < self.spent.get() { 1.0 } else { 0.0 });
        self.faded.set(if wave < LEAVE { 1.0 } else { 0.0 });
        let home = self.home.get();
        let gone = self.wave.is_some() && home.is_some() && words >= MARK[0] + MARK[1];
        self.letters.set([
            part_of(words, LINE) as f32,
            part_of(words, MARK) as f32,
            part_of(wave, [0.0, LEAVE]) as f32,
            if gone { 1.0 } else { 0.0 },
        ]);
        if let Some(home) = home {
            let landed = wave >= FLY;
            self.flying.set(if gone && !landed { 1.0 } else { 0.0 });
            // Along a shallow arc, clear of the line over it: it's across before it's up.
            let p = part_of(wave, [0.04, FLY - 0.04]);
            let (x, y) = (glide(p), glide(p.powf(1.5)));
            self.flight.set([home.by[0] * x, home.by[1] * y]);
            self.size.set(1.0 + (home.scale - 1.0) * x);
            let [from, to] = home.inks;
            let mix = |a: f32, b: f32| a + (b - a) * x;
            self.ink.set(Color {
                r: mix(from.r, to.r),
                g: mix(from.g, to.g),
                b: mix(from.b, to.b),
                a: mix(from.a, to.a),
            });
        }
        for (k, four) in self.heading.iter().enumerate() {
            four.set(std::array::from_fn(|i| {
                let (start, secs) = word_cue(k * 4 + i);
                land(part_of(wave, [start, secs]))
            }));
        }
        let outline = self.outline.get();
        self.edge.set(outline.alpha(outline.a * part_of(wave, EDGE) as f32));
        for slot in self.slots.borrow().iter() {
            slot.set(wave, gone);
        }
    }

    fn slot(&self, part: Part, nth: usize) -> (Live<f32>, Live<[f32; 2]>) {
        let mut slots = self.slots.borrow_mut();
        let at = slots.iter().position(|slot| slot.part == part && slot.nth == nth).unwrap_or_else(|| {
            let slot = Slot { part, nth, shown: Live::new(0.0), offset: Live::new([0.0; 2]) };
            if !self.plain {
                slot.set(self.wave.unwrap_or(0.0), false);
            }
            slots.push(slot);
            slots.len() - 1
        });
        (slots[at].shown.clone(), slots[at].offset.clone())
    }

    fn count(&self, which: usize) -> usize {
        let mut counted = self.counted.get();
        counted[which] += 1;
        self.counted.set(counted);
        counted[which] - 1
    }
}

impl Slot {
    /// `flown`: the large wordmark is on its way to the small one, which waits for it.
    fn set(&self, wave: f64, flown: bool) {
        let (start, secs, by) =
            if self.part == Part::Mark && !flown { (FLY - 0.2, 0.4, [0.0; 2]) } else { cue(self.part, self.nth) };
        let p = if secs == 0.0 { if wave >= start { 1.0 } else { 0.0 } } else { part_of(wave, [start, secs]) };
        let at = if self.part == Part::Pane { 1.0 } else { land(p) };
        // It's clear a little before it has landed.
        self.shown.set((at * 1.12).min(1.0));
        self.offset.set(by.map(|v| v * (1.0 - at)));
    }
}

/// `el` as it comes in with the app, and just `el` at any other time.
pub fn come(s: &Molly, part: Part, el: El) -> El {
    let Some(a) = s.arrival() else { return el };
    if a.plain != (part == Part::Pane) {
        return el;
    }
    let nth = match part {
        Part::Row => a.count(0),
        Part::Control => a.count(1),
        _ => 0,
    };
    let (shown, offset) = a.slot(part, nth);
    let el = el.live_opacity(&shown);
    if a.plain { el } else { el.live_offset(&offset) }
}

thread_local! {
    static SPECS: [ShaderSpec; 4] = {
        let source: std::sync::Arc<str> = concat!(include_str!("art.wgsl"), "\n", include_str!("wave.wgsl"), "\n", include_str!("arrival.wgsl")).into();
        ["fs_shore", "fs_card", "fs_words", "fs_line"].map(|entry| ShaderSpec::with_entry_point(source.clone(), entry))
    };
}

fn shader(nth: usize) -> ElementShader {
    SPECS.with(|specs| ElementShader::new(&specs[nth]))
}

/// Where the words are, for a window this large.
struct Place {
    middle: [f32; 2],
    /// The wordmark's width and height, and its left and top.
    mark: [f32; 4],
    /// The line's.
    line: [f32; 4],
    font: rune::TextStyle,
    /// Everything their dots reach, on the dots' own grid.
    around: [f32; 4],
}

const WORDS: &str = "Welcome to";

/// The strip the window is moved by, as high as a page's header.
const TOP: f32 = GUTTER + theme::PANE_HEADER_H;

fn place((width, height): (f32, f32)) -> Place {
    let tall = shell::WORDMARK_H / shell::WORDMARK_W;
    // A whole number of small wordmarks across, so it lands on that one exactly.
    let times = (width * 0.29 / shell::WORDMARK_W)
        .round()
        .clamp(4.0, 10.0)
        .min(((width - 6.0 * GUTTER) / shell::WORDMARK_W).floor())
        .min((height * 0.7 / shell::WORDMARK_W).floor())
        .max(2.0);
    let mark = [times * shell::WORDMARK_W, times * shell::WORDMARK_W * tall];
    let font = theme::arrival_title(mark[0]);
    let line = [rune::text::advance(WORDS, font).ceil() + 2.0, font.line_px()];
    let gap = (mark[0] * 0.05).round();
    let middle = [width * 0.5, height * 0.47];
    let top = (middle[1] - (line[1] + gap + mark[1]) * 0.5).round();
    let at = |w: f32| ((width - w) * 0.5).round();
    let line = [line[0], line[1], at(line[0]), top];
    let mark = [mark[0], mark[1], at(mark[0]), top + line[1] + gap];
    let grid = |v: f32| (v / DOT_PITCH).floor() * DOT_PITCH;
    let room = 11.0 * GUTTER;
    let (left, up) = (grid(mark[2].min(line[2]) - room), grid(top - room));
    let around = [left, up, 2.0 * (width * 0.5 - left), mark[3] + mark[1] + room - up];
    Place { middle, mark, line, font, around }
}

/// `EDGE` and `TRAIL` in `wave.wgsl`.
const AHEAD: f32 = 64.0;
const TRAIL: f32 = 120.0;

/// How far of its whole way the wave has gone once the last dot of the shore is behind it: the
/// distances are `wave.wgsl`'s, and the last is what its noise can hold it back by.
fn spent(middle: [f32; 2], (width, height): (f32, f32)) -> f32 {
    const BEND: f32 = 40.0;
    let furthest = (middle[0].max(width - middle[0]) * 0.82).hypot(middle[1].max(height - middle[1]));
    (furthest + AHEAD + BEND) / (furthest + 3.0 * TRAIL)
}

/// The shore, under everything. `card` is where New chat's card is.
fn shore(s: &Molly, a: &Arrival, dark: bool, mc: &MollyColors, window: (f32, f32), card: [f32; 4]) -> Option<El> {
    if a.plain {
        return s
            .onboarding
            .art
            .layer(dark, mc.tray, super::view::card_left(window.0), true)
            .map(|el| el.live_opacity(&a.under));
    }
    let art = &s.onboarding.art;
    let (picture, shape) = art.picture(dark)?;
    let [mx, my] = place(window).middle;
    a.spent.set(spent([mx, my], window));
    Some(
        el().key("onboarding-art")
            .pin(Some(0.0), Some(0.0), Some(0.0), Some(0.0))
            .a11y_hidden()
            .child(picture)
            .live_opacity(&a.under)
            .shader(
                shader(0)
                    .live_vec4(art.live())
                    .live_vec4(&a.shore) // 0..7
                    .uniform_vec4([mc.tray.r, mc.tray.g, mc.tray.b, super::view::card_left(window.0)]) // 8..11
                    .uniform_vec4([FOCUS[usize::from(dark)], DOT_PITCH, if dark { 1.0 } else { 0.0 }, shape]) // 12..15
                    .uniform_vec4(card)
                    .uniform_vec2([mx, my]),
            ),
    ) // 16..21
}

/// The words themselves, and over everything the window's one press.
fn words(a: &Arrival, mc: &MollyColors, window: (f32, f32)) -> Vec<El> {
    let place = place(window);
    let [left, top, wide, high] = place.around;
    let line = text(WORDS).font(place.font).color(mc.text).pin(
        Some(place.line[2] - left),
        Some(place.line[3] - top),
        None,
        None,
    );
    let both = el()
        .key("arrival-words")
        .a11y_hidden()
        .paint_order(shell::OVERLAY)
        .pin(Some(left), Some(top), None, None)
        .size(wide, high)
        .child(line)
        .child(shell::wordmark("arrival-wordmark", place.mark[0], mc.text).pin(
            Some(place.mark[2] - left),
            Some(place.mark[3] - top),
            None,
            None,
        ));
    let mut layers = Vec::with_capacity(3);
    if a.plain {
        layers.push(both.live_opacity(&a.faded));
    } else {
        layers.push(
            both.live_opacity(&a.faded).shader(
                shader(2)
                    .live_vec4(&a.letters) // 0..3
                    .uniform_vec4([place.middle[0] - left, place.middle[1] - top, place.mark[0] * 0.5, 0.0]) // 4..7
                    .uniform_vec4([DOT_PITCH, (place.line[3] + place.line[1] + place.mark[3]) * 0.5 - top, 0.0, 0.0]) // 8..11
                    .uniform_vec4([
                        place.line[2] - left,
                        place.line[2] + place.line[0] - left,
                        place.mark[2] - left,
                        place.mark[2] + place.mark[0] - left,
                    ]),
            ),
        ); // 12..15
        if a.home.get().is_some() {
            layers.push(
                el().key("arrival-mark")
                    .a11y_hidden()
                    .paint_order(shell::OVERLAY)
                    .pin(Some(place.mark[2]), Some(place.mark[3]), None, None)
                    .size(place.mark[0], place.mark[1])
                    .clip_soft(0.0)
                    .origin(0.0, 0.0)
                    .live_opacity(&a.flying)
                    .live_offset(&a.flight)
                    .live_scale(&a.size)
                    .child(
                        rune::row()
                            .size(place.mark[0], place.mark[1])
                            .center_y()
                            .child(icon(&crate::wordmark::MOLLY_WORDMARK, place.mark[0]).live_text_color(&a.ink)),
                    ),
            );
        }
    }
    if a.holds_input() {
        // It hears every button, and keeps the press from what's coming in under it.
        layers.push(
            el().key("arrival-press")
                .a11y_hidden()
                .paint_order(shell::REVEAL)
                .pin(Some(0.0), Some(0.0), Some(0.0), Some(0.0))
                .hit()
                .on_press(|_: &mut Molly| {})
                .on_any_press(|s: &mut Molly, button, p, _| {
                    if button != rune::PointerButton::Primary || p.y >= TOP {
                        s.hurry_arrival();
                    }
                }),
        );
        // The window is still moved by its top. There a press asks for the app as it's let go, once
        // it's known that it moved nothing.
        layers.push(
            el().key("arrival-drag")
                .a11y_hidden()
                .paint_order(shell::REVEAL)
                .pin(Some(0.0), Some(0.0), Some(0.0), None)
                .h(TOP)
                .hit()
                .on_drag(|s: &mut Molly, d: &mut Drag, tx| match d.phase {
                    Phase::Move if d.dx.hypot(d.dy) >= 0.5 * GUTTER => {
                        // The system takes the pointer from here, and says nothing of its release.
                        tx.cancel_pointer();
                        tx.drag_window();
                    }
                    Phase::Up if !d.cancelled() => s.hurry_arrival(),
                    _ => {}
                }),
        );
    }
    layers
}

/// The window while the words come together: nothing of the app is in it yet.
pub fn build(s: &Molly, zoom: f32, cx: &mut Cx<Molly>) -> El {
    let dark = s.is_dark(cx.system_dark());
    let reduced = cx.is_reduced_motion();
    let mc = theme::ground(dark);
    let size = cx.window_size();
    s.viewport.set(size);
    s.reduced_motion_seen.set(reduced);
    s.theme_reveal.seen.set(Some(crate::theme_reveal::Seen {
        system_dark: cx.system_dark(),
        still: reduced || cx.renderer_kind().is_cpu(),
        ground: mc.tray,
        zoom,
    }));
    shell::top_line(s, cx, zoom);
    let glass = crate::glass::look(s, cx);
    let root = el()
        .key(shell::ROOT)
        .w_full()
        .h_full()
        .fill(crate::glass::ground(glass, &mc))
        .children(crate::glass::underlay(glass, &mc));
    let Some(a) = s.arrival() else { return root };
    let picture =
        if cx.renderer_kind().is_cpu() { None } else { shore(s, a, dark, &mc, size, [0.0, 0.0, size.0, size.1]) };
    root.children(picture)
        .child(el().key("onboarding-drag").pin(Some(0.0), Some(0.0), Some(0.0), None).h(TOP).window_drag())
        .children(words(a, &mc, size))
        .children(crate::window_buttons::layer(s, cx).into_iter().map(|el| el.paint_order(shell::LIGHTS)))
}

/// Every shader this draws with, somewhere it isn't seen. The first use of one is where it's
/// compiled, and that must not cost the first frame of the wave.
pub fn warm() -> El {
    let all = (0..4).map(shader).chain(crate::backdrop::specs().map(|spec| ElementShader::new(&spec)));
    el().key("arrival-warm").a11y_hidden().absolute(4.0 * GUTTER, 0.0).children(
        all.enumerate().map(|(nth, shader)| {
            el().absolute(nth as f32, 0.0).size(1.0, 1.0).child(el().size(1.0, 1.0)).shader(shader)
        }),
    )
}

/// What the shell adds while the app comes in.
#[derive(Default)]
pub struct Stage {
    /// Under the panes, and over them.
    pub under: Vec<El>,
    pub over: Vec<El>,
    /// Brings in the card's ground and background dot by dot behind the wave (`veiled`). The card
    /// has no fill of its own then.
    pub veil: Option<Veil>,
}

pub struct Veil {
    shore: Live<[f32; 4]>,
    /// The card's left and top, and the window's width and height.
    place: [f32; 4],
    middle: [f32; 2],
    dark: bool,
}

impl Veil {
    /// What a background's own shader needs to draw itself behind the wave (`backdrop_arriving.wgsl`).
    pub fn on(&self, shader: ElementShader) -> ElementShader {
        shader.live_vec4(&self.shore).uniform_vec4(self.place).uniform_vec2(self.middle)
    }
}

/// The arrival over the app, `None` at any other time. `card` is where the chat's card is, and
/// `mark` where the small wordmark is, if the window has one.
pub fn stage(
    s: &Molly,
    window: (f32, f32),
    card: [f32; 4],
    mark: Option<f32>,
    cpu: bool,
    dark: bool,
    mc: &MollyColors,
) -> Option<Stage> {
    let a = s.arrival()?;
    a.counted.set([0; 2]);
    let at = place(window);
    a.home.set(mark.filter(|_| !a.plain).map(|left| Home {
        by: [left - at.mark[2], GUTTER + (theme::PANE_HEADER_H - shell::WORDMARK_H) * 0.5 - at.mark[3]],
        scale: shell::WORDMARK_W / at.mark[0],
        inks: [mc.text, mc.text_quiet],
    }));
    let picture = if cpu { None } else { shore(s, a, dark, mc, window, card) };
    if a.plain {
        return Some(Stage { under: picture.into_iter().collect(), over: words(a, mc, window), veil: None });
    }
    let veil = Veil { shore: a.shore.clone(), place: [card[0], card[1], window.0, window.1], middle: at.middle, dark };
    a.outline.set(mc.elevation.sheet_contact.color);
    Some(Stage { under: picture.into_iter().collect(), over: words(a, mc, window), veil: Some(veil) })
}

/// The chat card's background, on the card's own fill while a `veil` brings both in. One that is
/// `shaded` draws both itself, in the one pass.
pub fn veiled(veil: Option<Veil>, backdrop: Option<El>, shaded: bool, mc: &MollyColors) -> Option<El> {
    let Some(veil) = veil else { return backdrop };
    if shaded && backdrop.is_some() {
        return backdrop;
    }
    let bare = || el().key("backdrop").a11y_hidden().pin(Some(0.0), Some(0.0), Some(0.0), Some(0.0));
    Some(
        backdrop.unwrap_or_else(bare).fill(mc.page_card).shader(
            shader(1)
                .live_vec4(&veil.shore) // 0..3
                .uniform_vec4(veil.place) // 4..7
                .uniform_vec4([veil.middle[0], veil.middle[1], DOT_PITCH, if veil.dark { 1.0 } else { 0.0 }]) // 8..11
                .uniform_color(mc.page_card),
        ),
    ) // 12..15
}

/// The card with its hairline still to come: before its dots meet it would outline nothing.
pub fn edged(s: &Molly, sheet: El) -> El {
    match s.arrival().filter(|a| !a.plain) {
        Some(a) => sheet.live_shadow(&a.edge),
        None => sheet,
    }
}

/// New chat's heading, on these lines. While it comes in, each of its words lands by itself.
pub fn heading(s: &Molly, heading: El, lines: &[&str], font: rune::TextStyle) -> El {
    let Some(a) = s.arrival().filter(|a| !a.plain) else { return heading };
    let ends = word_ends(lines, font);
    // Room for a word to rise through, with the heading where it was.
    const RISE: f32 = 2.0 * GUTTER;
    heading.py(RISE).my(-RISE).shader(
        shader(3)
            .live_vec4(&a.heading[0])
            .live_vec4(&a.heading[1]) // 0..7
            .uniform_vec4([ends[0], ends[1], ends[2], ends[3]])
            .uniform_vec4([ends[4], ends[5], ends[6], ends[7]]),
    ) // 8..15
}

/// Where each of a centred heading's words ends, in the middle of the space after it, as the shader
/// counts: every line is `LINE_W` further than the one over it, and its last word takes what's left.
fn word_ends(lines: &[&str], font: rune::TextStyle) -> [f32; HEADING] {
    const LINE_W: f32 = 4096.0;
    let long = |words: &str| rune::text::advance(words, font);
    let half_space = (long("a b") - long("ab")) * 0.5;
    let longest = lines.iter().map(|line| long(line)).fold(0.0, f32::max);
    let last = lines.len() as f32 * LINE_W - 1.0;
    let mut ends = [last; HEADING];
    let words = lines.iter().enumerate().flat_map(|(nth, line)| {
        let start = nth as f32 * LINE_W;
        let inset = (longest - long(line)) * 0.5;
        line.match_indices(' ')
            .map(move |(at, _)| start + inset + long(&line[..at]) + half_space)
            .chain([start + LINE_W - 1.0])
    });
    for (end, at) in ends[..HEADING - 1].iter_mut().zip(words) {
        *end = at;
    }
    ends
}

impl Molly {
    /// Setup is done: the words, then the app. Nothing plays where nothing moves the clock.
    pub(super) fn open_arrival(&mut self, art: Art) {
        let Some(seen) = self.theme_reveal.seen.get() else { return };
        self.onboarding.art = art;
        self.onboarding.art.open();
        self.onboarding.arrival = Some(Arrival::new(seen.still, theme::colors(self.is_dark(seen.system_dark)).text));
        // The chat box takes the keyboard once it's there.
        self.pending_focus = None;
        self.say("Welcome to Molly");
    }

    /// Setup has just been finished, and the app is still on its way.
    pub(crate) fn arriving(&self) -> bool {
        self.arrival().is_some()
    }

    /// The app is in the view by now, under the words or coming in.
    pub(crate) fn arrival_under_way(&self) -> bool {
        self.arrival().is_some_and(|a| a.ready)
    }

    /// What the view draws of it. Once something else is opened that's nothing, so what was opened
    /// is whole from its first frame, before the next tick ends this.
    fn arrival(&self) -> Option<&Arrival> {
        self.onboarding.arrival.as_ref().filter(|_| !self.elsewhere())
    }

    /// Something else was opened meanwhile, from the menu or a notification.
    fn elsewhere(&self) -> bool {
        self.route != Route::Chat || self.active_thread.is_some() || self.overlay.is_some()
    }

    fn hurry_arrival(&mut self) {
        let Some(a) = self.onboarding.arrival.as_mut().filter(|a| a.holds_input()) else { return };
        a.hurry();
        // What's typed next is for the chat.
        if a.hurried {
            self.focus_composer_soon();
        }
    }

    /// A chat in a window of its own goes on as it was.
    fn in_its_own_window(&self, tx: &Tx) -> bool {
        tx.window_key().is_some_and(|key| self.detached.contains_key(key))
    }

    /// Any key goes to the app, and does nothing else on its way.
    pub(crate) fn arrival_key(&mut self, tx: &mut Tx) -> bool {
        let Some(a) = self.onboarding.arrival.as_ref() else { return false };
        if self.in_its_own_window(tx) {
            return false;
        }
        // Return, still held from the last step, or the key that asked for the app.
        if tx.key_repeat() {
            return true;
        }
        if !a.holds_input() {
            return false;
        }
        self.hurry_arrival();
        tx.instant();
        true
    }

    /// Run on every poll while it lasts. Nothing is scheduled after.
    pub(super) fn tick_arrival(&mut self, t: f64, tx: &mut Tx) -> bool {
        if self.in_its_own_window(tx) {
            return false;
        }
        let dark = self.theme_reveal.seen.get().is_some_and(|seen| self.is_dark(seen.system_dark));
        // New chat's background stays decoded until that draws it.
        self.onboarding.ahead = crate::backdrop::ahead(self, dark).or(self.onboarding.ahead.take());
        let elsewhere = self.elsewhere();
        let Some(a) = self.onboarding.arrival.as_mut() else { return false };
        self.onboarding.art.tick(t, a.plain, tx);
        match if elsewhere { Step::Over } else { a.step(t) } {
            Step::Wait => {
                tx.wake_after_key(CLOCK, Duration::ZERO);
                false
            }
            Step::Ready => {
                tx.wake_after_key(CLOCK, Duration::ZERO);
                // It's all there at once, for the wave to bring in.
                tx.instant();
                true
            }
            Step::Over => {
                let hurried = a.hurried;
                tx.cancel_wake(CLOCK);
                self.onboarding.arrival = None;
                self.onboarding.art = Art::default();
                if !hurried && !elsewhere {
                    self.focus_composer_soon();
                }
                tx.instant();
                true
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The heading's shader tells its words apart by these, on one line and on two.
    #[test]
    fn every_word_of_the_heading_ends_before_the_next_begins() {
        let font = theme::launch_title(false);
        let long = |words: &str| rune::text::advance(words, font);
        let one = word_ends(&["What should Molly work on?"], font);
        assert!(one[..5].windows(2).all(|pair| pair[0] < pair[1]), "{one:?}");
        assert!(one[0] > long("What") && one[0] < long("What s"));
        assert!(one[4..].iter().all(|end| *end > long("What should Molly work on?")), "{one:?}");

        let two = word_ends(&["What should", "Molly work on?"], font);
        assert!(two[..5].windows(2).all(|pair| pair[0] < pair[1]), "{two:?}");
        let inset = (long("Molly work on?") - long("What should")) * 0.5;
        assert!(two[0] > inset + long("What") && two[0] < inset + long("What s"), "the shorter line is centred");
        assert!(
            two[1] > inset + long("What should") && two[1] < two[2] - long("Molly"),
            "a line's last word takes the rest of it"
        );
    }

    /// Hidden sooner, the shore would blink out where the wave hadn't been.
    #[test]
    fn the_shore_is_drawn_until_the_wave_has_passed_all_of_it() {
        let source = include_str!("wave.wgsl");
        for said in [format!("const EDGE: f32 = {AHEAD:?};"), format!("const TRAIL: f32 = {TRAIL:?};")] {
            assert!(source.contains(&said), "{said}");
        }
        for window in
            [(560.0, 480.0), (840.0, 600.0), (1240.0, 780.0), (1512.0, 945.0), (3440.0, 1440.0), (900.0, 2000.0)]
        {
            let spent = spent(place(window).middle, window);
            assert!((0.4..1.0).contains(&spent), "{spent} in {window:?}");
        }
    }
}
