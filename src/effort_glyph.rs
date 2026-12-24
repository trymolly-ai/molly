//! The reasoning icons: what each level fills, and the element that draws it. The blocks are in
//! `effort_shapes.rs`.
//!
//! A level looks the same on every agent, because its name decides: High is three blocks whether
//! the agent offers two levels or seven. Only a list with names Molly doesn't know is read by
//! place, lowest first.

use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::rc::Rc;
use std::time::Duration;

use rune::{Color, El, LineCap, LiveRev, Shape, Spring, Tx, canvas_with, canvas_with_live};

use crate::effort_shapes::{self, BLOCKS, BOX, Block, DOT, FULL, Fill, MIDDLES, PARTS};

/// One icon, whole.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct Glyph {
    pub fill: Fill,
    /// How many of its last blocks are orange: the levels that cost far more, and all of them for
    /// a mode that runs on top of the level.
    pub orange: usize,
}

/// The icon a level's name asks for, if Molly knows the name.
fn named(name: &str) -> Option<Glyph> {
    let blocks = |n: u8, orange| Glyph { fill: Fill::Parts(n * PARTS), orange };
    Some(match name.to_ascii_lowercase().as_str() {
        "none" | "off" | "disabled" => blocks(0, 0),
        "default" | "auto" | "automatic" | "adaptive" => Glyph { fill: Fill::Auto, orange: 0 },
        "minimal" => Glyph { fill: Fill::Parts(PARTS / 2), orange: 0 },
        "low" => blocks(1, 0),
        "medium" => blocks(2, 0),
        "high" => blocks(3, 0),
        "xhigh" | "extra" | "extra high" => blocks(4, 0),
        "max" => blocks(4, 1),
        "ultra" => blocks(4, 2),
        "persistent" => blocks(4, 0).with_mode(),
        _ => return None,
    })
}

impl Glyph {
    /// The icon of `current` among an agent's `levels`, given as (value, name) in its own order.
    pub fn new(levels: &[(&str, &str)], current: &str) -> Glyph {
        let known = |(value, name): &(&str, &str)| named(value).or_else(|| named(name));
        // A level outside the list is the agent's business, so nothing says how high it is.
        let Some(at) = levels.iter().position(|(v, _)| v.eq_ignore_ascii_case(current)) else {
            return Glyph { fill: Fill::Auto, orange: 0 };
        };
        // Off and the agent's own choice are never steps; the rest are, once one name is new.
        let step = |level: &&(&str, &str)| !known(level).is_some_and(|g| matches!(g.fill, Fill::Auto | Fill::Parts(0)));
        if let Some(glyph) =
            known(&levels[at]).filter(|_| !step(&&levels[at]) || levels.iter().all(|l| known(l).is_some()))
        {
            return glyph;
        }
        let steps = levels.iter().filter(step).count();
        let place = levels[..=at].iter().filter(step).count();
        let parts =
            if steps <= BLOCKS { place * usize::from(PARTS) } else { (place * usize::from(FULL)).div_ceil(steps) };
        Glyph { fill: Fill::Parts(parts as u8), orange: 0 }
    }

    /// The same level with a mode running on top of it (Ultracode).
    pub fn with_mode(self) -> Glyph {
        Glyph { orange: BLOCKS, ..self }
    }

    fn blocks(self) -> [Block; BLOCKS] {
        effort_shapes::draw(self.fill, self.orange)
    }
}

/// The line left of a hollow block.
const THIN: f32 = 1.0;

fn paint(blocks: &[Block; BLOCKS], size: f32, ink: Color, mut shape: Shape) -> Shape {
    let unit = size / BOX;
    for (b, middle) in blocks.iter().zip(MIDDLES) {
        let color = ink.mix(crate::theme::brand_orange(), b.cue.clamp(0.0, 1.0)).alpha(ink.a * b.ink.clamp(0.0, 1.0));
        let [x, y, side] = [middle[0], middle[1], b.side].map(|n| n * unit);
        if b.hollow <= 0.0 {
            // A dot is round, and its corners stay as it grows.
            let radius = (side / 4.0).max(DOT * unit / 2.0).min(side / 2.0);
            shape = shape.rounded_rect([x - side / 2.0, y - side / 2.0, side, side], radius, color);
            continue;
        }
        // As thick as half the block it's full; from there the line thins from the inside.
        let full = side / 2.0;
        let line = full + ((THIN * unit).min(full) - full) * b.hollow.min(1.0);
        let h = (side - line) / 2.0;
        let corners = vec![[x - h, y - h], [x + h, y - h], [x + h, y + h], [x - h, y + h]];
        shape = shape.stroke_with(corners, true, line, LineCap::Round, color);
    }
    shape
}

/// The icon, still. It is a picture of the name beside it, so screen readers skip it.
pub fn effort_glyph(glyph: Glyph, size: f32, ink: Color) -> El {
    canvas_with(move |[w, h], _| paint(&glyph.blocks(), w.min(h), ink, Shape::with_capacity(BLOCKS)))
        .size(size, size)
        .shrink_by(0.0)
        .a11y_hidden()
}

/// One shape becoming another.
const MORPH: Spring = rune::tok::motion::MORPH;
/// Each changing block starts this long after the one before it, in seconds.
const STAGGER: f32 = 0.022;
/// A frame that came late moves the blocks no further than this, so a hitch is a pause.
const LONGEST_STEP: f64 = 1.0 / 30.0;
const FRAME: Duration = Duration::from_millis(8);
const CLOCK: rune::WakeKey = rune::WakeKey::new(0x6d6f_6c6c_7965_6666);

const NUMBERS: usize = 4;

fn numbers(b: &Block) -> [f32; NUMBERS] {
    [b.side, b.ink, b.hollow, b.cue]
}

fn block([side, ink, hollow, cue]: [f32; NUMBERS]) -> Block {
    Block { side, ink, hollow, cue }
}

/// One block on its way to its next shape.
struct Moving {
    now: [f32; NUMBERS],
    speed: [f32; NUMBERS],
    to: [f32; NUMBERS],
    wait: f32,
}

impl Moving {
    fn still(at: &Block) -> Moving {
        Moving { now: numbers(at), speed: [0.0; NUMBERS], to: numbers(at), wait: 0.0 }
    }

    /// Heads for `to` from wherever it is, at the speed it has.
    fn aim(&mut self, to: &Block, wait: f32) {
        self.to = numbers(to);
        let resting = self.speed.iter().all(|v| v.abs() < 0.01);
        self.wait = if resting { wait } else { 0.0 };
    }

    /// Moves on by `dt` seconds; `true` while there is further to go.
    fn step(&mut self, dt: f32) -> bool {
        let late = (dt - self.wait).max(0.0);
        self.wait = (self.wait - dt).max(0.0);
        let mut moving = self.wait > 0.0;
        for i in 0..NUMBERS {
            let (x, v) = MORPH.sample(self.now[i], self.speed[i], self.to[i], late);
            let landed = (x - self.to[i]).abs() < 0.004 && v.abs() < 0.05;
            (self.now[i], self.speed[i]) = if landed && self.wait <= 0.0 { (self.to[i], 0.0) } else { (x, v) };
            moving |= !landed;
        }
        moving
    }
}

/// An icon on screen that turns from one level into the next.
struct Place {
    glyph: Glyph,
    blocks: Rc<RefCell<Vec<Moving>>>,
    rev: LiveRev,
    moving: bool,
    last: Option<f64>,
    /// The build it was last part of.
    build: u64,
}

impl Place {
    fn at(glyph: Glyph, build: u64) -> Place {
        let blocks = Rc::new(RefCell::new(glyph.blocks().iter().map(Moving::still).collect()));
        Place { glyph, blocks, rev: LiveRev::new(), moving: false, last: None, build }
    }

    fn aim(&mut self, glyph: Glyph) {
        self.glyph = glyph;
        let to = glyph.blocks();
        let mut blocks = self.blocks.borrow_mut();
        let changing: Vec<usize> = (0..BLOCKS).filter(|&i| blocks[i].to != numbers(&to[i])).collect();
        // Going up, the lowest new block leads; coming down, the highest goes first.
        let up = to.iter().map(|b| b.side).sum::<f32>() >= blocks.iter().map(|b| block(b.to).side).sum::<f32>();
        for (n, &i) in changing.iter().enumerate() {
            let turn = if up { n } else { changing.len() - 1 - n };
            blocks[i].aim(&to[i], turn as f32 * STAGGER);
        }
        self.moving = !changing.is_empty();
        self.last = None;
    }
}

/// The icons that move, by the chat they belong to.
#[derive(Default)]
pub struct Glyphs {
    places: RefCell<HashMap<Option<usize>, Place>>,
    build: Cell<u64>,
    /// The window shows every icon instead of Molly (the `reasoning-icons` scene).
    pub sheet: bool,
}

impl Glyphs {
    /// The icon for `chat`'s level. When the level changes it turns into the new one, from
    /// wherever it had got to; another chat's level is simply there. `still` for Reduce Motion.
    pub fn show(&self, chat: Option<usize>, glyph: Glyph, size: f32, ink: Color, still: bool) -> El {
        let mut places = self.places.borrow_mut();
        // Every build shows each icon once, so meeting one again means a new build has begun.
        // An icon that missed one has been off screen: it's forgotten, and comes back in place.
        if places.get(&chat).is_some_and(|p| p.build == self.build.get()) {
            self.build.set(self.build.get() + 1);
            places.retain(|_, p| p.build + 1 >= self.build.get());
        }
        let build = self.build.get();
        let place = places.entry(chat).or_insert_with(|| Place::at(glyph, build));
        place.build = build;
        if place.glyph != glyph {
            if still {
                *place = Place::at(glyph, build);
            } else {
                place.aim(glyph);
                place.rev.bump();
            }
        }
        let blocks = place.blocks.clone();
        canvas_with_live(&place.rev, move |[w, h], _, shape| {
            let blocks = blocks.borrow();
            paint(&std::array::from_fn(|i| block(blocks[i].now)), w.min(h), ink, shape)
        })
        .size(size, size)
        .shrink_by(0.0)
        .a11y_hidden()
    }

    /// Run on every poll. Only the icon repaints: nothing is built or laid out, and nothing is
    /// scheduled once it has landed.
    pub fn tick(&self, t: f64, tx: &mut Tx) {
        let mut moving = false;
        for place in self.places.borrow_mut().values_mut().filter(|p| p.moving) {
            let dt = place.last.map_or(0.0, |last| (t - last).clamp(0.0, LONGEST_STEP));
            place.last = Some(t);
            place.moving = place.blocks.borrow_mut().iter_mut().fold(false, |any, b| b.step(dt as f32) | any);
            place.rev.bump();
            moving |= place.moving;
        }
        if moving {
            tx.wake_after_key(CLOCK, FRAME);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::effort_sheet::LISTS;

    fn glyphs(levels: &[&str]) -> Vec<Glyph> {
        let list: Vec<(&str, &str)> = levels.iter().map(|l| (*l, *l)).collect();
        levels.iter().map(|l| Glyph::new(&list, l)).collect()
    }

    fn parts(levels: &[&str]) -> Vec<Fill> {
        glyphs(levels).iter().map(|g| g.fill).collect()
    }

    #[test]
    fn a_level_looks_the_same_on_every_agent() {
        assert!(
            crate::agent::PROVIDERS.iter().all(|p| LISTS.iter().any(|(id, _)| *id == p.id)),
            "the sheet shows every agent"
        );
        let mut seen: HashMap<&str, Glyph> = HashMap::new();
        for (id, levels) in LISTS {
            for (level, glyph) in levels.iter().zip(glyphs(levels)) {
                assert_eq!(*seen.entry(level).or_insert(glyph), glyph, "{id}: {level}");
            }
        }
        assert_eq!(glyphs(&["low", "high", "max"])[1], glyphs(&["low", "medium", "high", "xhigh", "max"])[2]);
        assert_eq!(glyphs(&["High", "Medium", "Low"])[0], glyphs(&["low", "high"])[1], "in any order");
        assert_eq!(
            Glyph::new(&[("a", "Off"), ("b", "High")], "b"),
            glyphs(&["high"])[0],
            "a value nobody can read, by its name"
        );
    }

    #[test]
    fn names_nobody_has_seen_go_by_their_place() {
        assert_eq!(parts(&["swift", "steady", "deep"]), [4, 8, 12].map(Fill::Parts));
        assert_eq!(
            parts(&["off", "swift", "high", "auto"]),
            [Fill::Parts(0), Fill::Parts(4), Fill::Parts(8), Fill::Auto]
        );
        let long = parts(&["a", "b", "c", "d", "e", "f", "g"]);
        assert!(long.windows(2).all(|w| w[0] != w[1]) && long[6] == Fill::Parts(FULL));
        assert_eq!(Glyph::new(&[("low", "Low")], "gone").fill, Fill::Auto);
    }

    #[test]
    fn orange_marks_what_costs_more() {
        let orange = |levels: &[&str]| glyphs(levels).iter().map(|g| g.orange).collect::<Vec<_>>();
        assert_eq!(orange(&["none", "low", "medium", "high", "xhigh", "default"]), [0; 6]);
        assert_eq!(orange(&["high", "max", "ultra", "persistent"]), [0, 1, 2, BLOCKS]);
    }

    #[test]
    fn every_level_of_every_agent_looks_different() {
        for (id, levels) in LISTS {
            let all: Vec<[Block; BLOCKS]> = glyphs(levels).into_iter().map(Glyph::blocks).collect();
            for a in 0..all.len() {
                for b in 0..a {
                    assert!(all[a] != all[b], "{id}: {} looks like {}", levels[a], levels[b]);
                }
            }
        }
    }

    fn settle(place: &mut Place, seconds: f32) -> bool {
        let mut moving = true;
        for _ in 0..(seconds * 60.0) as usize {
            moving = place.blocks.borrow_mut().iter_mut().fold(false, |any, m| m.step(1.0 / 60.0) | any);
        }
        moving
    }

    fn drawn(place: &Place) -> Vec<[f32; NUMBERS]> {
        place.blocks.borrow().iter().map(|m| m.now).collect()
    }

    #[test]
    fn a_new_level_grows_out_of_the_old_one_and_then_rests() {
        let all = glyphs(&["low", "medium", "high", "xhigh", "max"]);
        let mut place = Place::at(all[0], 0);
        let before = drawn(&place);
        place.aim(all[4]);
        assert_eq!(drawn(&place)[0], before[0], "it starts from what was there");
        settle(&mut place, 0.1);
        let halfway = drawn(&place);
        // Changing your mind turns it round where it is.
        place.aim(all[1]);
        assert_eq!(drawn(&place), halfway);
        assert!(!settle(&mut place, 2.0), "nothing moves once it has landed");
        assert_eq!(drawn(&place), all[1].blocks().iter().map(numbers).collect::<Vec<_>>());
    }

    #[test]
    fn reduce_motion_and_another_chat_land_at_once() {
        let all = glyphs(&["low", "medium", "high"]);
        let ink = Color::WHITE;
        let shown = Glyphs::default();
        let show = |chat, glyph, still| drop(shown.show(chat, glyph, 14.0, ink, still));
        let moving = |chat| shown.places.borrow().get(&chat).is_some_and(|p| p.moving);
        show(Some(1), all[0], true);
        show(Some(1), all[2], true);
        assert!(!moving(Some(1)));
        show(Some(1), all[0], false);
        assert!(moving(Some(1)));
        for _ in 0..3 {
            show(Some(2), all[1], false);
        }
        assert!(!moving(Some(2)));
        show(Some(1), all[2], false);
        assert!(!moving(Some(1)), "a chat you come back to shows its level as it is");
        assert!(shown.places.borrow().len() <= 2);
    }
}
