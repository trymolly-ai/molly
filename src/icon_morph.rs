//! Keys that answer for themselves. Press Copy and that key's own icon turns into a check, then
//! back again, so nothing has to pop up elsewhere to say it worked. A key with two states (Reload
//! and Stop) turns from one into the other the same way.
//!
//! The drawings come from `icons.rs`: each outline is read once and resampled, so any icon can
//! become any other. Every icon on screen follows one board, so a copy key inside a cached reply
//! moves without that reply being built or laid out again.

use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::rc::Rc;
use std::time::Duration;

use rune::shape::{SvgPathSink, parse_svg_path};
use rune::{Color, El, Icon, LineCap, LiveRev, Shape, Spring, Tx, canvas_with_live};

use crate::icons;
use crate::state::Overlay;

/// One drawing becoming another.
const MORPH: Spring = rune::tok::motion::MORPH;
/// How long a check stays before the icon comes back, from the press.
const HOLD: f64 = 1.6;
/// How long a menu stays to show its check, from the press.
const MENU_HOLD: f64 = 0.6;
/// A frame that came late moves an icon no further than this, so a hitch is a pause.
const LONGEST_STEP: f64 = 1.0 / 30.0;
const FRAME: Duration = Duration::from_millis(8);
const CLOCK: rune::WakeKey = rune::WakeKey::new(0x6d6f_6c6c_7969_636f);

/// The box and line weight every outline in `icons.rs` is drawn with.
const BOX: f32 = 16.0;
const WEIGHT: f32 = 1.35;
/// Points along a line. Every line has the same number, so any line can become any other.
const POINTS: usize = 64;

/// When an icon that has turned goes back.
#[derive(Clone, Copy, PartialEq)]
enum Back {
    /// Not on its own: it shows a state.
    Never,
    /// This many seconds after the next poll, which has the time a press doesn't.
    In(f64),
    At(f64),
    /// It's on its way, or there.
    Gone,
}

impl Back {
    fn waits(self) -> bool {
        matches!(self, Back::In(_) | Back::At(_))
    }
}

/// How far one key's icon has turned: 0 is its own, 1 the other.
struct Place {
    now: f32,
    speed: f32,
    to: f32,
    back: Back,
    last: Option<f64>,
}

impl Place {
    fn at(now: f32) -> Place {
        Place { now, speed: 0.0, to: now, back: Back::Never, last: None }
    }

    fn resting(&self) -> bool {
        self.now == self.to && self.speed == 0.0
    }

    fn step(&mut self, t: f64, still: bool) {
        let dt = self.last.map_or(0.0, |last| (t - last).clamp(0.0, LONGEST_STEP));
        self.last = Some(t);
        let (now, speed) = MORPH.sample(self.now, self.speed, self.to, dt as f32);
        let landed = still || (now - self.to).abs() < 0.004 && speed.abs() < 0.05;
        (self.now, self.speed) = if landed { (self.to, 0.0) } else { (now, speed) };
        if landed {
            self.last = None;
        }
    }
}

#[derive(Default)]
struct Board {
    rev: LiveRev,
    /// Only keys that have turned, or are turning. Every other one shows its own icon.
    places: RefCell<HashMap<String, Place>>,
}

/// The keys that answer for themselves, by key. Cloning it shares it.
#[derive(Clone, Default)]
pub struct Morphs {
    board: Rc<Board>,
    /// A menu to close once its check has been seen.
    menu: Rc<Cell<Option<(Overlay, Back)>>>,
}

impl Morphs {
    /// The icon of the key `key`, which turns into a check when [`Self::answer`] names that key.
    /// `ink` is the icon's, then the check's.
    pub fn answering(&self, key: impl Into<String>, icon: &'static Icon, size: f32, ink: [Color; 2]) -> El {
        self.draw(key.into(), [icon, &icons::CHECK], size, ink)
    }

    /// The icon of a key with two states: `icons[1]` while `on`.
    pub fn switching(&self, key: impl Into<String>, icons: [&'static Icon; 2], on: bool, size: f32, ink: Color) -> El {
        let key = key.into();
        let to = f32::from(u8::from(on));
        let mut places = self.board.places.borrow_mut();
        match places.get_mut(&key) {
            Some(place) if place.to != to => {
                place.to = to;
                self.board.rev.bump();
            }
            Some(_) => {}
            // It comes on screen in the state it's in.
            None => {
                places.insert(key.clone(), Place::at(to));
            }
        }
        drop(places);
        self.draw(key, icons, size, [ink; 2])
    }

    fn draw(&self, key: String, [from, to]: [&'static Icon; 2], size: f32, ink: [Color; 2]) -> El {
        let (board, figure) = (self.board.clone(), figure(from, to));
        canvas_with_live(&self.board.rev, move |[w, h], _, shape| {
            let now = board.places.borrow().get(&key).map_or(0.0, |place| place.now);
            figure.paint(now, w.min(h), ink[0].mix(ink[1], now.clamp(0.0, 1.0)), shape)
        })
        .size(size, size)
        .shrink_by(0.0)
        .a11y_hidden()
    }

    /// `key` did what it says: its icon turns into a check for a moment.
    pub fn answer(&self, key: impl Into<String>) {
        let mut places = self.board.places.borrow_mut();
        let place = places.entry(key.into()).or_insert_with(|| Place::at(0.0));
        (place.to, place.back) = (1.0, Back::In(HOLD));
        self.board.rev.bump();
    }

    /// Whether `key` is showing its check.
    pub fn answered(&self, key: &str) -> bool {
        self.board.places.borrow().get(key).is_some_and(|place| place.back.waits())
    }

    /// Closes `menu` once the check on its row has been seen.
    pub fn then_close(&self, menu: Overlay) {
        self.menu.set(Some((menu, Back::In(MENU_HOLD))));
    }

    /// It didn't work after all, so no key keeps its check.
    pub fn take_back(&self) {
        for place in self.board.places.borrow_mut().values_mut().filter(|p| p.back.waits()) {
            (place.to, place.back) = (0.0, Back::Gone);
        }
        self.board.rev.bump();
    }

    /// Run on every poll. Only the icons repaint, and nothing is scheduled once they rest.
    /// Returns a menu whose time is up, and whether a check went, for words that change with it.
    /// `still` for Reduce Motion: icons swap at once.
    pub fn tick(&self, t: f64, still: bool, tx: &mut Tx) -> (Option<Overlay>, bool) {
        let mut next = f64::INFINITY;
        let mut due = |back: &mut Back| {
            if let Back::In(wait) = *back {
                *back = Back::At(t + wait);
            }
            let Back::At(when) = *back else { return false };
            if t < when {
                next = next.min(when - t);
            }
            t >= when
        };
        let mut menu = None;
        if let Some((overlay, mut back)) = self.menu.take() {
            if due(&mut back) {
                menu = Some(overlay);
            } else {
                self.menu.set(Some((overlay, back)));
            }
        }
        let (mut drawn, mut moving, mut went) = (false, false, false);
        self.board.places.borrow_mut().retain(|_, place| {
            if due(&mut place.back) {
                (place.to, place.back) = (0.0, Back::Gone);
                went = true;
            }
            if !place.resting() {
                place.step(t, still);
                drawn = true;
            }
            moving |= !place.resting();
            !place.resting() || place.back != Back::Gone
        });
        if drawn {
            self.board.rev.bump();
        }
        if moving {
            tx.wake_after_key(CLOCK, FRAME);
        } else if next.is_finite() {
            tx.wake_after_key(CLOCK, Duration::from_secs_f64(next.max(0.001)));
        }
        (menu, went)
    }
}

type Line = [[f32; 2]; POINTS];

/// A line of an icon as it's drawn there.
#[derive(Clone, Debug, Default)]
struct Outline {
    points: Vec<[f32; 2]>,
    closed: bool,
}

/// One line on its way from one icon to the other. A line only one of them has is `None` in the
/// other: it slips away under the main line, or grows out of its own middle.
struct Pair {
    drawn: [Option<Outline>; 2],
    line: [Line; 2],
}

struct Figure(Vec<Pair>);

thread_local! {
    static FIGURES: RefCell<HashMap<(&'static str, &'static str), Rc<Figure>>> = RefCell::default();
}

fn figure(from: &'static Icon, to: &'static Icon) -> Rc<Figure> {
    FIGURES.with_borrow_mut(|all| {
        all.entry((from.name, to.name)).or_insert_with(|| Rc::new(Figure::new(from, to))).clone()
    })
}

impl Figure {
    fn new(from: &Icon, to: &Icon) -> Figure {
        // Longest first, so the line that makes one icon becomes the one that makes the other.
        let [a, b] = [from, to].map(|icon| {
            let mut lines = outlines(icon.body);
            lines.sort_by(|a, b| length(b).total_cmp(&length(a)));
            lines
        });
        let lead = b.first().map_or([BOX / 2.0; 2], |o| middle(&o.points));
        let pairs = (0..a.len().max(b.len())).map(|i| {
            let drawn = [a.get(i).cloned(), b.get(i).cloned()];
            let line = match &drawn {
                [Some(a), Some(b)] => {
                    let b = sample(b, 0.0);
                    [closest(a, &b), b]
                }
                [Some(a), None] => {
                    let a = sample(a, 0.0);
                    [a, a.map(|p| toward(p, lead, 0.4))]
                }
                [None, Some(b)] => {
                    let b = sample(b, 0.0);
                    [[b[POINTS / 2]; POINTS], b]
                }
                [None, None] => [[[0.0; 2]; POINTS]; 2],
            };
            Pair { drawn, line }
        });
        Figure(pairs.collect())
    }

    /// Draws the figure `now` of the way from one icon to the other.
    fn paint(&self, now: f32, size: f32, ink: Color, mut shape: Shape) -> Shape {
        let unit = size / BOX;
        for pair in &self.0 {
            // At rest it is the icon itself, to the point.
            let end = if now == 0.0 {
                Some(0)
            } else if now == 1.0 {
                Some(1)
            } else {
                None
            };
            if let Some(end) = end {
                if let Some(o) = &pair.drawn[end] {
                    let points: Vec<[f32; 2]> = o.points.iter().map(|p| p.map(|n| n * unit)).collect();
                    shape = shape.stroke_with(points, o.closed, WEIGHT * unit, LineCap::Round, ink);
                }
                continue;
            }
            // A line that goes is gone by halfway, and one that comes starts there.
            let weight = match &pair.drawn {
                [Some(_), Some(_)] => 1.0,
                [Some(_), None] => 1.0 - 2.0 * now,
                _ => 2.0 * now - 1.0,
            }
            .clamp(0.0, 1.0)
                * WEIGHT
                * unit;
            if weight < 0.05 {
                continue;
            }
            let line: Line = std::array::from_fn(|i| toward(pair.line[0][i], pair.line[1][i], now).map(|n| n * unit));
            shape = shape.stroke(corners(&line), weight, ink);
        }
        shape
    }
}

/// The points where a path turns. Those along a straight run would each show as a bump, since a
/// stroke rounds every joint.
fn corners(path: &[[f32; 2]]) -> Vec<[f32; 2]> {
    let mut out = vec![path[0]];
    for i in 1..path.len() - 1 {
        let (from, at, next) = (out[out.len() - 1], path[i], path[i + 1]);
        let (a, b) = ([at[0] - from[0], at[1] - from[1]], [next[0] - at[0], next[1] - at[1]]);
        let straight = (a[0] * b[1] - a[1] * b[0]).abs() < 0.001 * a[0].hypot(a[1]) * b[0].hypot(b[1]) + 1e-6;
        if !straight || a[0] * b[0] + a[1] * b[1] < 0.0 {
            out.push(at);
        }
    }
    out.push(path[path.len() - 1]);
    out
}

fn toward(from: [f32; 2], to: [f32; 2], share: f32) -> [f32; 2] {
    [from[0] + (to[0] - from[0]) * share, from[1] + (to[1] - from[1]) * share]
}

fn apart(a: [f32; 2], b: [f32; 2]) -> f32 {
    (a[0] - b[0]).hypot(a[1] - b[1])
}

fn middle(points: &[[f32; 2]]) -> [f32; 2] {
    let n = points.len().max(1) as f32;
    [0, 1].map(|axis| points.iter().map(|p| p[axis]).sum::<f32>() / n)
}

/// The corners of a line in order, back to the first when it's closed.
fn around(o: &Outline) -> Vec<[f32; 2]> {
    let mut points = o.points.clone();
    if o.closed {
        points.extend(o.points.first());
    }
    points
}

fn length(o: &Outline) -> f32 {
    around(o).windows(2).map(|w| apart(w[0], w[1])).sum()
}

/// `POINTS` even steps along a line, from `start` of the way round a closed one.
fn sample(o: &Outline, start: f32) -> Line {
    let (points, whole) = (around(o), length(o));
    std::array::from_fn(|i| {
        let share = i as f32 / (POINTS - 1) as f32;
        let share = if o.closed && start > 0.0 { (start + share).fract() } else { share };
        let mut left = share * whole;
        for w in points.windows(2) {
            let step = apart(w[0], w[1]);
            if left <= step {
                return toward(w[0], w[1], if step > 0.0 { left / step } else { 0.0 });
            }
            left -= step;
        }
        points.last().copied().unwrap_or_default()
    })
}

/// The line walked from the end, and round the way, that leaves it the least to travel to `to`.
/// A closed line opens where that is, so a sheet of paper unfolds into a check.
fn closest(from: &Outline, to: &Line) -> Line {
    let starts = if from.closed { POINTS } else { 1 };
    let travel = |line: &Line| line.iter().zip(to).map(|(a, b)| apart(*a, *b).powi(2)).sum::<f32>();
    (0..starts)
        .map(|i| sample(from, i as f32 / starts as f32))
        .flat_map(|line| {
            let mut back = line;
            back.reverse();
            [line, back]
        })
        .min_by(|a, b| travel(a).total_cmp(&travel(b)))
        .unwrap_or(*to)
}

/// Reads the lines out of an icon's drawing. Filled dots have no line, so they're left out.
fn outlines(body: &str) -> Vec<Outline> {
    let mut out = Lines::default();
    for tag in body.split('<').skip(1) {
        let attr = |name: &str| {
            let (_, rest) = tag.split_once(&format!(" {name}=\""))?;
            rest.split_once('"').map(|(value, _)| value)
        };
        let number = |name| attr(name).and_then(|n| n.parse::<f32>().ok()).unwrap_or(0.0);
        if attr("stroke") == Some("none") {
            continue;
        }
        if tag.starts_with("path ") {
            let _ = parse_svg_path(attr("d").unwrap_or_default(), &mut out);
        } else if tag.starts_with("rect ") {
            let (x, y, w, h, r) = (number("x"), number("y"), number("width"), number("height"), number("rx"));
            let d = format!(
                "M{} {y}h{}a{r} {r} 0 0 1 {r} {r}v{}a{r} {r} 0 0 1 -{r} {r}h{}a{r} {r} 0 0 1 -{r} -{r}v{}a{r} {r} 0 0 1 {r} -{r}Z",
                x + r,
                w - 2.0 * r,
                h - 2.0 * r,
                2.0 * r - w,
                2.0 * r - h
            );
            let _ = parse_svg_path(&d, &mut out);
        } else if tag.starts_with("circle ") {
            let (x, y, r) = (number("cx"), number("cy"), number("r"));
            let _ = parse_svg_path(
                &format!("M{} {y}a{r} {r} 0 0 1 {} 0a{r} {r} 0 0 1 -{} 0Z", x - r, 2.0 * r, 2.0 * r),
                &mut out,
            );
        }
    }
    out.0.retain(|o| o.points.len() > 1);
    out.0
}

/// Straight pieces a curve is cut into.
const PIECES: usize = 12;

#[derive(Default)]
struct Lines(Vec<Outline>);

impl Lines {
    /// The line being drawn. After a closed one, the pen goes on from where that began.
    fn open(&mut self) -> &mut Outline {
        if self.0.last().is_none_or(|o| o.closed) {
            let from = self.0.last().and_then(|o| o.points.first().copied()).unwrap_or_default();
            self.0.push(Outline { points: vec![from], closed: false });
        }
        self.0.last_mut().expect("pushed above")
    }

    fn curve(&mut self, at: impl Fn(f32) -> [f32; 2]) {
        self.open().points.extend((1..=PIECES).map(|i| at(i as f32 / PIECES as f32)));
    }

    fn pen(&self) -> [f32; 2] {
        self.0
            .last()
            .and_then(|o| if o.closed { o.points.first() } else { o.points.last() })
            .copied()
            .unwrap_or_default()
    }
}

impl SvgPathSink for Lines {
    fn is_empty(&self) -> bool {
        self.0.is_empty()
    }

    fn move_to(&mut self, p: [f32; 2]) {
        self.0.push(Outline { points: vec![p], closed: false });
    }

    fn line_to(&mut self, p: [f32; 2]) {
        self.open().points.push(p);
    }

    fn quad_to(&mut self, c: [f32; 2], p: [f32; 2]) {
        let from = self.pen();
        self.curve(|t| toward(toward(from, c, t), toward(c, p, t), t));
    }

    fn curve_to(&mut self, c1: [f32; 2], c2: [f32; 2], p: [f32; 2]) {
        let from = self.pen();
        self.curve(|t| {
            let (a, b, c) = (toward(from, c1, t), toward(c1, c2, t), toward(c2, p, t));
            toward(toward(a, b, t), toward(b, c, t), t)
        });
    }

    /// Molly's icons only use parts of circles, so one radius does.
    fn arc_to(&mut self, from: [f32; 2], r: f32, _: f32, _: f32, large: bool, sweep: bool, to: [f32; 2]) {
        let half = apart(from, to) / 2.0;
        let r = r.max(half);
        // The middle sits off the chord, on the side the two flags pick.
        let off = (r * r - half * half).max(0.0).sqrt() * if large == sweep { -1.0 } else { 1.0 } / (2.0 * half);
        let mid = toward(from, to, 0.5);
        let c = [mid[0] - (to[1] - from[1]) * off, mid[1] + (to[0] - from[0]) * off];
        let angle = |p: [f32; 2]| (p[1] - c[1]).atan2(p[0] - c[0]);
        let start = angle(from);
        let turn = (angle(to) - start).rem_euclid(std::f32::consts::TAU);
        let turn = if sweep { turn } else { turn - std::f32::consts::TAU };
        self.curve(|t| {
            let (sin, cos) = (start + turn * t).sin_cos();
            [c[0] + r * cos, c[1] + r * sin]
        });
    }

    fn close(&mut self) {
        if let Some(o) = self.0.last_mut() {
            if o.points.len() > 2 && apart(o.points[0], o.points[o.points.len() - 1]) < 0.01 {
                o.points.pop();
            }
            o.closed = true;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn near(a: [f32; 2], b: [f32; 2]) -> bool {
        apart(a, b) < 0.02
    }

    #[test]
    fn icons_are_read_as_they_are_drawn() {
        let copy = outlines(icons::COPY.body);
        assert_eq!(
            copy.iter().map(|o| o.closed).collect::<Vec<_>>(),
            [true, false],
            "the front sheet, then the one behind"
        );
        let x: Vec<f32> = copy[0].points.iter().map(|p| p[0]).collect();
        let span = |v: &[f32]| (v.iter().copied().fold(f32::MAX, f32::min), v.iter().copied().fold(f32::MIN, f32::max));
        assert!(near(span(&x).into(), [5.5, 14.2]), "{:?}", span(&x));
        let check = outlines(icons::CHECK.body);
        assert_eq!(check.len(), 1);
        assert_eq!(check[0].points, [[2.4, 8.2], [6.2, 12.0], [13.6, 4.0]]);
        // A circle's far side, so arcs turn the right way.
        let search = outlines(icons::SEARCH.body);
        assert!(search[0].closed && search[0].points.iter().all(|p| (apart(*p, [6.95, 6.95]) - 5.15).abs() < 0.01));
    }

    #[test]
    fn a_figure_starts_as_one_icon_and_ends_as_the_other() {
        for (from, to) in [
            (&icons::COPY, &icons::CHECK),
            (&icons::FILES, &icons::CHECK),
            (&icons::CODE_FILE, &icons::CHECK),
            (&icons::REFRESH, &icons::CLOSE),
        ] {
            let f = Figure::new(from, to);
            let (a, b) = (outlines(from.body), outlines(to.body));
            assert_eq!(f.0.len(), a.len().max(b.len()));
            for pair in &f.0 {
                if let Some(o) = &pair.drawn[1] {
                    assert!(
                        near(pair.line[1][0], o.points[0]) && near(pair.line[1][POINTS - 1], *o.points.last().unwrap()),
                        "{}",
                        to.name
                    );
                }
                if let Some(o) = &pair.drawn[0] {
                    let ends = [pair.line[0][0], pair.line[0][POINTS - 1]];
                    assert!(
                        if o.closed { near(ends[0], ends[1]) } else { o.points.iter().any(|p| near(*p, ends[0])) },
                        "{}",
                        from.name
                    );
                }
            }
        }
    }

    #[test]
    fn a_check_shows_for_a_moment_on_the_key_that_was_pressed() {
        let morphs = Morphs::default();
        let mut place = Place::at(0.0);
        morphs.answer("a");
        assert!(morphs.answered("a") && !morphs.answered("b"));
        morphs.take_back();
        assert!(!morphs.answered("a"));
        place.to = 1.0;
        for i in 0..120 {
            place.step(f64::from(i) / 60.0, false);
        }
        assert!(place.resting() && place.now == 1.0);
        place.to = 0.0;
        place.step(3.0, true);
        assert!(place.resting() && place.now == 0.0, "Reduce Motion lands at once");
    }
}
