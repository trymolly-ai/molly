//! The grip on a sidebar's seam: a small pill that shows under the pointer, leans and bows the way
//! it's pulled, and draws out into a thin line where the sidebar can go no further.
//!
//! The sidebar's edge stays locked to the pointer, so only the grip moves on springs. Past a limit
//! the edge gives a little too, and that is drawn only: the cards' own boxes stretch over what's
//! inside them, so no width changes and no line of text moves. A frame redraws one small shape,
//! and nothing runs once the springs rest.
use std::cell::Cell;
use std::rc::Rc;
use std::time::Duration;

use rune::{Color, El, Live, LiveRev, Shape, Spring, Tx, col, el};

use crate::shell;
use crate::state::Molly;
use crate::theme::{MollyColors, RADIUS_FULL};

/// The pointer's travel that pulls the grip all the way over, and that turning back takes to
/// bring it upright again. It follows distance, so a hand that pauses keeps its pull.
const SLACK: f32 = 8.0;
/// The grip starts to straighten this far before a limit, so arriving there is no surprise.
const TAUT: f32 = 12.0;
/// However far the pointer goes past a limit, the edge never gives more than this.
const GIVE: f32 = 12.0;
/// The share of the first points past a limit that the edge follows.
const YIELD: f32 = 0.55;

/// The pill at rest. With its halo it is exactly as wide as the gutter it sits in.
const PILL: [f32; 2] = [6.0, 42.0];
/// Pulled over, then drawn out against a limit.
const PULLED: [f32; 2] = [2.5, 52.0];
const DRAWN_OUT: [f32; 2] = [1.5, 63.0];
const HALO: f32 = 1.0;
/// How far a full pull carries the middle of the grip off the seam, and how far its ends trail.
const LEAN: f32 = 7.0;
const LEAN_DRAWN_OUT: f32 = 3.0;
const BOW: f32 = 3.0;
/// Room either side of the strip for the grip to lean into.
const REACH: f32 = 24.0;

/// A swing with a little life in it; the rest settle without passing their mark.
const SWING: Spring = Spring::new(0.24, 0.3);
const THIN: Spring = Spring::new(0.26, 0.0);
const DRAW_OUT: Spring = Spring::new(0.18, 0.0);
const SHOW: Spring = Spring::new(0.16, 0.0);
const LET_GO: Spring = Spring::new(0.2, 0.0);
/// The push an arrow key gives, in pulls a second: about half a pull at its furthest.
const NUDGE: f32 = 32.0;
/// A frame that came late moves the springs no further than this.
const LONGEST_STEP: f64 = 1.0 / 30.0;
const CLOCK: rune::WakeKey = rune::WakeKey::new(0x6d6f_6c6c_7967_7270);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Seam {
    Sidebar,
    Rail,
}

impl Seam {
    pub const fn key(self) -> &'static str {
        match self {
            Seam::Sidebar => "sidebar-edge",
            Seam::Rail => "rail-edge",
        }
    }

    /// Which way the seam travels as its pane grows.
    const fn outward(self) -> f32 {
        match self {
            Seam::Sidebar => 1.0,
            Seam::Rail => -1.0,
        }
    }
}

/// How far the edge gives for a pull `past` its limit: less and less, and never [`GIVE`].
fn give(past: f32) -> f32 {
    let pull = past.abs() * YIELD / GIVE;
    (GIVE * pull / (1.0 + pull)).copysign(past)
}

/// The pull that left the edge where it is, so catching it on its way back doesn't jump.
fn pull_for(given: f32) -> f32 {
    let share = (given.abs() / GIVE).min(0.95);
    (GIVE / YIELD * share / (1.0 - share)).copysign(given)
}

/// A value on its way to `goal`.
#[derive(Clone, Copy, Default)]
struct Sprung {
    at: f32,
    speed: f32,
    goal: f32,
}

impl Sprung {
    fn step(&mut self, spring: Spring, dt: f32) {
        if self.rests() {
            return;
        }
        (self.at, self.speed) = spring.sample(self.at, self.speed, self.goal, dt);
        if (self.at - self.goal).abs() < 0.004 && self.speed.abs() < 0.1 {
            self.land();
        }
    }

    fn land(&mut self) {
        (self.at, self.speed) = (self.goal, 0.0);
    }

    fn rests(&self) -> bool {
        self.at == self.goal && self.speed == 0.0
    }
}

/// The pointer has hold of the grip.
#[derive(Clone, Copy)]
struct Held {
    /// Where the grip hangs from. It trails the pointer by at most [`SLACK`], like a short string.
    anchor: f32,
    /// The pull still in the edge when it was caught.
    carried: f32,
}

struct Grip {
    under_pointer: bool,
    /// Focused from the keyboard.
    keyed: bool,
    held: Option<Held>,
    /// -1 to 1: pulled over to the left or the right.
    lean: Sprung,
    /// 0 to 1: thinned by the pull. Slower than the lean, so a quick turn swings through as a line.
    thin: Sprung,
    /// 0 to 1: straightened against a limit.
    strain: Sprung,
    shown: Sprung,
    /// 0 to 1: the quiet grey to the firm one.
    firm: Sprung,
    /// How far the edge has given, in points along the window.
    edge: Sprung,
    look: Rc<Cell<Look>>,
    redraw: LiveRev,
    /// Carries the focus ring along with the grip.
    ring: Live<[f32; 2]>,
}

impl Default for Grip {
    fn default() -> Self {
        Grip {
            under_pointer: false,
            keyed: false,
            held: None,
            lean: Default::default(),
            thin: Default::default(),
            strain: Default::default(),
            shown: Default::default(),
            firm: Default::default(),
            edge: Default::default(),
            look: Default::default(),
            redraw: LiveRev::new(),
            ring: Live::new([0.0; 2]),
        }
    }
}

impl Grip {
    /// Where everything is going. A `still` grip never leaves the seam.
    fn aim(&mut self, still: bool) {
        let held = self.held.is_some();
        // Let go off its seam, it's seen all the way home.
        let away = self.lean.at.abs() > 0.2 || self.edge.at.abs() > 1.0;
        self.shown.goal = f32::from(held || self.under_pointer || self.keyed || (away && !still));
        self.firm.goal = f32::from(held);
        if still || !held {
            self.lean.goal = 0.0;
            self.strain.goal = 0.0;
            self.edge.goal = 0.0;
        }
        self.thin.goal = self.lean.goal.abs();
    }

    fn values(&mut self) -> [(&mut Sprung, Spring); 6] {
        [
            (&mut self.lean, SWING),
            (&mut self.thin, THIN),
            (&mut self.strain, DRAW_OUT),
            (&mut self.shown, SHOW),
            (&mut self.firm, SHOW),
            (&mut self.edge, LET_GO),
        ]
    }

    fn rests(&mut self) -> bool {
        self.values().iter().all(|(value, _)| value.rests())
    }

    fn draw(&self) {
        let was = self.look.get();
        let look = Look { inks: was.inks, ..Look::of(self) };
        if look != was {
            self.look.set(look);
            self.redraw.bump();
            self.ring.set([look.off, 0.0]);
        }
    }
}

/// The grip as drawn, in points from the middle of the seam.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
struct Look {
    off: f32,
    /// How far the ends trail behind the middle.
    bow: f32,
    thick: f32,
    tall: f32,
    shown: f32,
    firm: f32,
    /// Quiet, firm and the halo.
    inks: [Color; 3],
}

impl Look {
    fn of(grip: &Grip) -> Look {
        let mix = |a: f32, b: f32, t: f32| a + (b - a) * t;
        let [thin, strain, shown, firm] = [grip.thin, grip.strain, grip.shown, grip.firm].map(|v| v.at.clamp(0.0, 1.0));
        let lean = grip.lean.at;
        // Only a pulled grip can be drawn out.
        let size = |i: usize| mix(mix(PILL[i], PULLED[i], thin), DRAWN_OUT[i], strain * thin);
        Look {
            off: grip.edge.at + lean * mix(LEAN, LEAN_DRAWN_OUT, strain),
            // A bow would lean out of the focus ring, which stays straight.
            bow: if grip.keyed { 0.0 } else { lean * BOW * (1.0 - strain) },
            // It opens out of the seam's line as it appears.
            thick: size(0) * mix(0.3, 1.0, shown),
            tall: size(1) * mix(0.8, 1.0, shown),
            shown,
            firm,
            inks: Default::default(),
        }
    }

    fn paint(&self, [w, h]: [f32; 2], shape: Shape) -> Shape {
        if self.shown == 0.0 {
            return shape;
        }
        let mid = [w / 2.0 + self.off, h / 2.0];
        let size = [self.thick, self.tall.min(h - 2.0 * HALO)];
        let [quiet, firm, halo] = self.inks;
        let seen = |ink: Color| ink.alpha(ink.a * self.shown);
        let shape = pill(shape, mid, size.map(|v| v + 2.0 * HALO), self.bow, seen(halo));
        pill(shape, mid, size, self.bow, seen(quiet.mix(firm, self.firm)))
    }
}

/// A pill around `mid` whose ends trail its middle by `bow`.
fn pill(shape: Shape, [x, y]: [f32; 2], [thick, tall]: [f32; 2], bow: f32, ink: Color) -> Shape {
    let r = thick / 2.0;
    if bow.abs() < 0.05 {
        return shape.rounded_rect([x - r, y - tall / 2.0, thick, tall], r, ink);
    }
    const SIDE: i32 = 12;
    const CAP: i32 = 5;
    let half = (tall / 2.0 - r).max(0.0);
    let mut outline = Vec::with_capacity(2 * (SIDE + CAP) as usize);
    // Down one side and around the end, then the same turned about for the way back up.
    for turn in [1.0, -1.0] {
        let place = |t: f32| [x - bow * t * t, y + half * t];
        let slope = |t: f32| (2.0 * bow * t).atan2(half);
        for i in 0..=SIDE {
            let t = turn * (2.0 * i as f32 / SIDE as f32 - 1.0);
            let ([px, py], (sin, cos)) = (place(t), slope(t).sin_cos());
            outline.push([px + turn * r * cos, py + turn * r * sin]);
        }
        let ([px, py], start) = (place(turn), slope(turn));
        for i in 1..CAP {
            let (sin, cos) = (start + std::f32::consts::PI * i as f32 / CAP as f32).sin_cos();
            outline.push([px + turn * r * cos, py + turn * r * sin]);
        }
    }
    shape.fill(outline, ink)
}

/// The grips on both seams, and what the cards beside them draw.
pub struct Grips {
    seams: [Grip; 2],
    /// Reduce Motion, or no graphics chip: a plain pill that shows and hides, and hard limits.
    still: Cell<bool>,
    /// The chat card's and the tools card's laid-out widths.
    widths: Cell<[f32; 2]>,
    /// The same two as they're drawn, as shares of those widths.
    drawn: [Live<f32>; 2],
    /// The seam last taken hold of. Only its edge ever gives.
    last: Seam,
    /// The cards follow `drawn` while a seam is held or its edge is on its way back.
    giving: bool,
    running: bool,
    clock: f64,
}

impl Default for Grips {
    fn default() -> Self {
        Grips {
            seams: Default::default(),
            still: Cell::new(false),
            widths: Cell::new([1.0; 2]),
            drawn: [Live::new(1.0), Live::new(1.0)],
            last: Seam::Sidebar,
            giving: false,
            running: false,
            clock: 0.0,
        }
    }
}

impl Grips {
    /// What this build of the window knows: whether anything may move, and the two cards' widths.
    pub fn fit(&self, still: bool, chat: f32, rail: f32) {
        self.still.set(still);
        self.widths.set([chat.max(1.0), rail.max(1.0)]);
        self.stretch();
    }

    /// Lets a full-width part of the chat card follow the edge past its limit. What's inside stays.
    pub fn chat_part(&self, part: El) -> El {
        if !self.giving {
            return part;
        }
        // The far edge stays put.
        let fixed = if self.last == Seam::Sidebar { 1.0 } else { 0.0 };
        part.origin(fixed, 0.5).live_w_frac(&self.drawn[0])
    }

    /// The same for the workspace tools' card.
    pub fn rail_part(&self, part: El) -> El {
        if self.giving && self.last == Seam::Rail { part.origin(1.0, 0.5).live_w_frac(&self.drawn[1]) } else { part }
    }

    /// Carries a line that ends at the chat card's edge on past it, where the stretched card shows.
    /// `outer`: whether its left and right ends are at the card's own.
    pub fn chat_line(&self, line: El, outer: [bool; 2], ink: Color) -> El {
        if !self.giving {
            return line;
        }
        let on = |left: bool| {
            el().fill(ink).w(GIVE).pin(left.then_some(-GIVE), Some(0.0), (!left).then_some(-GIVE), Some(0.0))
        };
        line.children(outer[0].then(|| on(true))).children(outer[1].then(|| on(false)))
    }

    fn stretch(&self) {
        let [chat, rail] = self.widths.get();
        let edge = self.seams[self.last as usize].edge.at;
        let shares = match self.last {
            Seam::Sidebar => [1.0 - edge / chat, 1.0],
            Seam::Rail => [1.0 + edge / chat, 1.0 - edge / rail],
        };
        for (drawn, share) in self.drawn.iter().zip(shares) {
            drawn.set(share);
        }
    }

    /// The pointer took hold of a seam at `x`.
    pub fn hold(&mut self, seam: Seam, x: f32, tx: &mut Tx) {
        if self.last != seam {
            let left = &mut self.seams[self.last as usize];
            left.held = None;
            left.aim(false);
            left.edge.land();
            left.draw();
            self.last = seam;
        }
        let grip = &mut self.seams[seam as usize];
        grip.keyed = false;
        grip.held = Some(Held { anchor: x, carried: pull_for(grip.edge.at * seam.outward()) });
        self.giving = !self.still.get();
        self.stretch();
        self.run(seam, tx);
    }

    /// The pointer is at `x`, asking for a pane `want` wide. Returns the width it may have.
    pub fn pull(&mut self, seam: Seam, x: f32, want: f32, [min, max]: [f32; 2], tx: &mut Tx) -> f32 {
        let still = self.still.get();
        let grip = &mut self.seams[seam as usize];
        let Some(held) = grip.held.as_mut().filter(|_| !still) else { return want.clamp(min, max) };
        let want = want + held.carried;
        let width = want.clamp(min, max);
        held.anchor = held.anchor.clamp(x - SLACK, x + SLACK);
        grip.lean.goal = (x - held.anchor) / SLACK;
        let room = if grip.lean.goal * seam.outward() > 0.0 { max - want } else { want - min };
        grip.strain.goal = (1.0 - room / TAUT).clamp(0.0, 1.0);
        // The edge is under the pointer's own hand, so it gives at once.
        grip.edge.goal = seam.outward() * give(want - width);
        grip.edge.land();
        self.stretch();
        self.run(seam, tx);
        width
    }

    /// Every way a drag ends: let go, cancelled, or its seam gone from under it.
    pub fn release(&mut self, seam: Seam, tx: &mut Tx) {
        let grip = &mut self.seams[seam as usize];
        grip.held = None;
        if grip.edge.at == 0.0 && self.last == seam {
            self.giving = false;
        }
        self.run(seam, tx);
    }

    /// An arrow key moved the seam: a push the same way. `grew` is the pane's side of it.
    pub fn nudge(&mut self, seam: Seam, grew: bool, tx: &mut Tx) {
        let still = self.still.get();
        let grip = &mut self.seams[seam as usize];
        grip.keyed |= tx.focus_visible();
        if !still {
            grip.lean.speed = if grew { NUDGE } else { -NUDGE } * seam.outward();
        }
        self.run(seam, tx);
    }

    fn run(&mut self, seam: Seam, tx: &mut Tx) {
        if self.still.get() {
            return self.land();
        }
        let grip = &mut self.seams[seam as usize];
        grip.aim(false);
        grip.draw();
        if grip.rests() {
            return;
        }
        if !self.running {
            self.running = true;
            self.clock = tx.clock();
        }
        tx.wake_after_key(CLOCK, Duration::ZERO);
    }

    /// Everything where it belongs without motion, at once.
    fn land(&mut self) {
        for grip in &mut self.seams {
            grip.aim(true);
            for (value, _) in grip.values() {
                value.land();
            }
            grip.draw();
        }
        self.running = false;
        self.giving = false;
        self.stretch();
    }

    /// Moves what's moving to `t`. `true` when the edge has come to rest and the cards can stop
    /// following it.
    fn tick(&mut self, t: f64, tx: &mut Tx) -> bool {
        if !self.running {
            return false;
        }
        let gave = self.giving;
        if self.still.get() {
            self.land();
            return gave;
        }
        let dt = (t - self.clock).clamp(0.0, LONGEST_STEP) as f32;
        self.clock = t;
        self.running = false;
        for grip in &mut self.seams {
            for (value, spring) in grip.values() {
                value.step(spring, dt);
            }
            grip.aim(false);
            grip.draw();
            self.running |= !grip.rests();
        }
        self.stretch();
        let last = &self.seams[self.last as usize];
        self.giving &= last.held.is_some() || !last.edge.rests();
        if self.running {
            tx.wake_after_key(CLOCK, Duration::ZERO);
        }
        gave && !self.giving
    }
}

impl Molly {
    /// Run on every poll. `true` when the view must build again.
    pub fn tick_grips(&mut self, t: f64, tx: &mut Tx) -> bool {
        // A chat in its own window has no seams, and its own clock.
        if tx.window_key().is_some_and(|key| self.detached.contains_key(key)) {
            return false;
        }
        self.grips.tick(t, tx)
    }
}

/// The strip over a sidebar's seam, with its grip. The caller places it and says what a drag does.
pub fn strip(s: &Molly, seam: Seam, label: &str, k: &rune_kit::Kit, mc: &MollyColors) -> El {
    let grip = &s.grips.seams[seam as usize];
    let was = grip.look.get();
    let inks = [mc.grip, mc.grip_firm, mc.tray];
    if was.inks != inks {
        grip.look.set(Look { inks, ..was });
        grip.redraw.bump();
    }
    let look = grip.look.clone();
    let shape = el()
        .key(format!("{}-grip", seam.key()))
        .inert()
        .a11y_hidden()
        .pin(Some(-REACH), Some(0.0), Some(-REACH), Some(0.0))
        .shape_with_live(&grip.redraw, move |size, _, shape| look.get().paint(size, shape));
    // Holds the focus ring; the grip itself is the shape.
    let ring = el()
        .key(format!("{}-bar", seam.key()))
        .inert()
        .a11y_hidden()
        .size(PILL[0], PILL[1])
        .radius(RADIUS_FULL)
        .live_offset(&grip.ring)
        .focus_ring_for(seam.key(), 2.0, 1.0, k.c.border_focus);
    shell::resize_strip(seam.key(), label, true)
        // It goes with its pane: left to fade, the grip would hang over the card sliding past.
        .transition(rune::Transition::none())
        .child(shape)
        .child(col().inert().pin(Some(0.0), Some(0.0), Some(0.0), Some(0.0)).center().child(ring))
        .on_hover_change(move |s: &mut Molly, inside, tx| {
            s.grips.seams[seam as usize].under_pointer = inside;
            s.grips.run(seam, tx);
            tx.live_only();
        })
        .on_focus_change(move |s: &mut Molly, focused, tx| {
            s.grips.seams[seam as usize].keyed = focused && tx.focus_visible();
            s.grips.run(seam, tx);
            tx.live_only();
        })
}

#[cfg(test)]
mod tests {
    use super::*;

    const LIMITS: [f32; 2] = [200.0, 360.0];

    /// Runs the clock until nothing asks for another frame; returns the frames it took.
    fn settle(grips: &mut Grips, from: f64) -> usize {
        let frames = (1..=240).find(|&i| {
            grips.tick(from + i as f64 / 120.0, &mut Tx::default());
            !grips.running
        });
        frames.expect("the grip comes to rest")
    }

    fn straight(grips: &Grips, seam: Seam) -> bool {
        let look = grips.seams[seam as usize].look.get();
        look.off == 0.0 && look.bow == 0.0 && grips.drawn.iter().all(|d| d.get() == 1.0) && !grips.giving
    }

    fn near(got: [f32; 3], want: [f32; 3]) -> bool {
        got.iter().zip(want).all(|(g, w)| (g - w).abs() < 0.01)
    }

    #[test]
    fn the_edge_gives_less_and_less_and_never_past_its_end() {
        assert_eq!(give(0.0), 0.0);
        let given: Vec<f32> = (0..=400).map(|i| give(i as f32 * 5.0)).collect();
        assert!(given.windows(2).all(|w| w[1] > w[0]), "a longer pull always shows");
        // Far out, one step gives less than the last by about as much as an f32 can tell apart, so
        // these steps are wide enough to measure.
        let wide: Vec<f32> = given.iter().copied().step_by(10).collect();
        assert!(
            given[..=100].windows(3).chain(wide.windows(3)).all(|w| w[2] - w[1] < w[1] - w[0]),
            "each point gives less than the last"
        );
        assert!(given.iter().all(|&g| g < GIVE));
        assert!(give(1.0) < 1.0, "the pointer runs ahead of the edge from the first point");
        for past in [-300.0, -40.0, 3.0, 25.0, 120.0] {
            assert_eq!(give(-past), -give(past));
            assert!((pull_for(give(past)) - past).abs() < 0.05, "{past}");
        }
    }

    #[test]
    fn a_pull_bends_the_way_it_goes_and_holds_while_the_hand_rests() {
        let (mut grips, mut tx) = (Grips::default(), Tx::default());
        grips.hold(Seam::Sidebar, 500.0, &mut tx);
        assert_eq!(grips.pull(Seam::Sidebar, 520.0, 260.0, LIMITS, &mut tx), 260.0);
        settle(&mut grips, 0.0);
        let look = grips.seams[0].look.get();
        assert!(near([look.off, look.bow, look.thick], [LEAN, BOW, PULLED[0]]), "{look:?}");
        assert_eq!(settle_again(&mut grips), look, "a pause changes nothing and runs nothing");
        // Back past where it hangs from, it swings through to the other side.
        grips.pull(Seam::Sidebar, 520.0 - 2.0 * SLACK, 244.0, LIMITS, &mut tx);
        settle(&mut grips, 2.0);
        assert!((grips.seams[0].look.get().off + LEAN).abs() < 0.01);
        assert!(grips.drawn.iter().all(|d| d.get() == 1.0), "inside its limits the edge is the width alone");
    }

    fn settle_again(grips: &mut Grips) -> Look {
        assert!(!grips.running && !grips.tick(1.9, &mut Tx::default()));
        grips.seams[0].look.get()
    }

    #[test]
    fn past_a_limit_the_width_holds_and_only_the_cards_give() {
        for (seam, want, chat_wider, rail) in [
            (Seam::Sidebar, 100.0, true, 1.0),
            (Seam::Sidebar, 460.0, false, 1.0),
            (Seam::Rail, 100.0, true, -1.0),
            (Seam::Rail, 460.0, false, 2.0),
        ] {
            let (mut grips, mut tx) = (Grips::default(), Tx::default());
            grips.fit(false, 800.0, 400.0);
            grips.hold(seam, 500.0, &mut tx);
            let start = want + if want < LIMITS[0] { 100.0 } else { -100.0 };
            let x = 500.0 + (want - start) * seam.outward();
            let width = grips.pull(seam, x, want, LIMITS, &mut tx);
            assert_eq!(width, want.clamp(LIMITS[0], LIMITS[1]));
            let [chat, tools] = [grips.drawn[0].get(), grips.drawn[1].get()];
            assert_eq!(chat > 1.0, chat_wider, "{seam:?} {want}");
            assert!(((chat - 1.0) * 800.0).abs() < GIVE);
            match rail {
                1.0 => assert_eq!(tools, 1.0),
                _ => assert_eq!(tools > 1.0, rail > 1.0, "{seam:?} {want}"),
            }
            settle(&mut grips, 0.0);
            let look = grips.seams[seam as usize].look.get();
            assert!(near([look.bow, look.thick, look.tall], [0.0, DRAWN_OUT[0], DRAWN_OUT[1]]), "{look:?}");
        }
    }

    #[test]
    fn every_end_of_a_drag_leaves_nothing_bent() {
        for seam in [Seam::Sidebar, Seam::Rail] {
            let (mut grips, mut tx) = (Grips::default(), Tx::default());
            grips.fit(false, 800.0, 400.0);
            grips.hold(seam, 500.0, &mut tx);
            grips.pull(seam, 100.0, -200.0, LIMITS, &mut tx);
            grips.release(seam, &mut tx);
            assert!(grips.giving, "the cards follow the edge home");
            let frames = settle(&mut grips, 0.0);
            assert!(frames <= 60, "home within half a second: {frames} frames");
            assert!(straight(&grips, seam));
            assert_eq!(grips.seams[seam as usize].look.get().shown, 0.0);
            // Let go where it never left its limits, there is nothing for the cards to follow.
            grips.hold(seam, 500.0, &mut tx);
            grips.pull(seam, 510.0, 280.0, LIMITS, &mut tx);
            grips.release(seam, &mut tx);
            assert!(!grips.giving);
        }
    }

    #[test]
    fn catching_the_edge_on_its_way_back_does_not_jump() {
        let (mut grips, mut tx) = (Grips::default(), Tx::default());
        grips.fit(false, 800.0, 400.0);
        grips.hold(Seam::Rail, 500.0, &mut tx);
        grips.pull(Seam::Rail, 560.0, 140.0, LIMITS, &mut tx);
        grips.release(Seam::Rail, &mut tx);
        grips.tick(0.03, &mut tx);
        let edge = grips.seams[1].edge.at;
        assert!(edge > 0.0);
        grips.hold(Seam::Rail, 505.0, &mut tx);
        grips.pull(Seam::Rail, 505.0, 200.0, LIMITS, &mut tx);
        assert!((grips.seams[1].edge.at - edge).abs() < 0.05);
        // Taking the other seam leaves this one flat at once.
        grips.hold(Seam::Sidebar, 240.0, &mut tx);
        assert_eq!(grips.seams[1].edge.at, 0.0);
        assert_eq!(grips.drawn[1].get(), 1.0);
    }

    #[test]
    fn an_arrow_key_nudges_the_grip_the_way_the_seam_went() {
        for (seam, grew, way) in [(Seam::Sidebar, true, 1.0), (Seam::Sidebar, false, -1.0), (Seam::Rail, true, -1.0)] {
            let (mut grips, mut tx) = (Grips::default(), Tx::default());
            grips.nudge(seam, grew, &mut tx);
            let mut furthest = 0.0f32;
            for i in 1..=8 {
                grips.tick(f64::from(i) / 120.0, &mut tx);
                furthest = furthest.max(grips.seams[seam as usize].look.get().off * way);
            }
            assert!((1.0..LEAN).contains(&furthest), "{seam:?}: {furthest}");
            settle(&mut grips, 0.1);
            assert!(straight(&grips, seam));
        }
    }

    #[test]
    fn with_motion_reduced_the_grip_only_shows_and_hides() {
        let (mut grips, mut tx) = (Grips::default(), Tx::default());
        grips.fit(true, 800.0, 400.0);
        grips.hold(Seam::Sidebar, 500.0, &mut tx);
        assert_eq!(grips.pull(Seam::Sidebar, 100.0, -200.0, LIMITS, &mut tx), LIMITS[0]);
        grips.nudge(Seam::Sidebar, true, &mut tx);
        assert!(straight(&grips, Seam::Sidebar) && !grips.running);
        assert_eq!(grips.seams[0].look.get().shown, 1.0);
        grips.release(Seam::Sidebar, &mut tx);
        assert!(straight(&grips, Seam::Sidebar) && !grips.running);
    }

    /// The whole window: however a pull past the limit ends, the width is the user's own and the
    /// cards are back on it.
    #[test]
    fn a_drag_cut_short_puts_the_width_back_and_leaves_nothing_bent() {
        use rune::{Env, Key, KeyEvent, Mods, Runtime};
        type Cut = fn(&mut Runtime<Molly>);
        let cuts: [(&str, Cut); 3] = [
            ("escape", |rt| {
                rt.key(KeyEvent { key: Key::Escape, mods: Mods::default() });
            }),
            ("another window", |rt| rt.window_focus(false)),
            ("the pane closing", |rt| {
                rt.update(|s, _| {
                    s.sidebar.set_open(false);
                    s.rail.set_open(false);
                })
            }),
        ];
        for (end, cut) in cuts {
            for seam in [Seam::Sidebar, Seam::Rail] {
                let mut s = crate::tests::hermetic();
                s.route = crate::state::Route::Chat;
                s.rail.set_open(true);
                let widths = (s.sidebar.width(), s.rail.width());
                let mut rt = Runtime::new(s, shell::view, (1440.0, 780.0), Env::new(false, 1.0));
                rt.poll = Some(|s: &mut Molly, t, tx| s.tick_grips(t, tx));
                rt.frame(0.0);
                let (x, y) = rt.find(seam.key()).expect("the seam is there to drag");
                rt.pointer_move(x, y);
                rt.pointer_down(x, y);
                for i in 1..=20 {
                    rt.pointer_move(x - 10.0 * i as f32 * seam.outward(), y);
                    rt.frame(1.0 / 60.0);
                }
                assert!(rt.state.grips.giving, "{end}: {seam:?} was pulled past its limit");
                cut(&mut rt);
                for _ in 0..90 {
                    rt.frame(1.0 / 60.0);
                }
                assert!(straight(&rt.state.grips, seam) && !rt.state.grips.running, "{end}: {seam:?}");
                assert!(rt.state.grips.seams[seam as usize].held.is_none() && rt.state.resizing.is_none());
                assert_eq!((rt.state.sidebar.width(), rt.state.rail.width()), widths, "{end}: {seam:?}");
            }
        }
    }
}
