//! The painted shore behind the first run: the pictures, and the clock that moves them. It runs
//! only while something moves; a step at rest costs nothing.

use std::time::Duration;

use rune::{Color, El, Live, Pixels, ShaderSpec, Spring, Tx, el};

use super::Step;
use crate::backdrop::{DOT_PITCH, Preset, preset_pixels};
use crate::state::Molly;

pub(super) const CLOCK: rune::WakeKey = rune::WakeKey::new(0x6d6f_6c6c_7973_686f);
pub(super) const FRAME: Duration = Duration::from_millis(8);
/// A frame that took longer than this moves no further, so a pause never jumps.
pub(super) const LONGEST_STEP: f64 = 0.034;

/// The card comes in over the picture on this, and the picture draws aside under it on it too.
pub const ASIDE: Spring = Spring::new(0.55, 0.0);
const RISE: Spring = Spring::new(0.9, 0.0);
const ARRIVE: Spring = Spring::new(1.3, 0.0);

/// What stays in the middle beside the card, as a share of the picture's width: the moored boat by
/// day, the low sun and its path on the water by night.
pub(super) const FOCUS: [f32; 2] = [0.255, 0.71];

#[derive(Clone, Copy, Default)]
struct Moving {
    now: f32,
    speed: f32,
    to: f32,
}

impl Moving {
    fn at(now: f32) -> Moving {
        Moving { now, speed: 0.0, to: now }
    }

    fn resting(&self) -> bool {
        self.now == self.to && self.speed == 0.0
    }

    fn step(&mut self, spring: Spring, dt: f64, still: bool) {
        let (now, speed) = spring.sample(self.now, self.speed, self.to, dt as f32);
        let landed = still || (now - self.to).abs() < 0.0008 && speed.abs() < 0.01;
        (self.now, self.speed) = if landed { (self.to, 0.0) } else { (now, speed) };
    }
}

pub struct Art {
    /// By theme, light first. Decoded off the main thread, the one on screen first.
    pictures: [Option<Pixels>; 2],
    asked: [bool; 2],
    aside: Moving,
    filled: Moving,
    there: Moving,
    last: Option<f64>,
    live: Live<[f32; 4]>,
}

impl Default for Art {
    fn default() -> Self {
        Art {
            pictures: [None, None],
            asked: [false; 2],
            aside: Moving::default(),
            filled: Moving::default(),
            there: Moving::default(),
            last: None,
            live: Live::new([0.0; 4]),
        }
    }
}

fn pose(step: Step) -> (f32, f32) {
    // The first step already shows some of the shore, and the last all of it.
    match step {
        Step::Welcome => (0.0, 0.0),
        Step::Agents => (1.0, 0.0),
        Step::Projects => (1.0, 1.0),
    }
}

impl Art {
    pub fn place(&mut self, step: Step) {
        let (aside, filled) = pose(step);
        (self.aside, self.filled) = (Moving::at(aside), Moving::at(filled));
        self.show();
    }

    pub fn loaded(&self) -> bool {
        self.pictures.iter().all(Option::is_some)
    }

    pub fn aim(&mut self, step: Step) {
        (self.aside.to, self.filled.to) = pose(step);
    }

    /// Headed for the whole window, with all of it there (`arrival.rs`).
    pub fn open(&mut self) {
        (self.aside.to, self.filled.to) = (0.0, 1.0);
    }

    /// The clock's values, for another shader over the same picture.
    pub fn live(&self) -> &Live<[f32; 4]> {
        &self.live
    }

    /// Everything where it is headed, for a scene.
    pub fn rest(&mut self) {
        self.there.to = 1.0;
        for part in [&mut self.aside, &mut self.filled, &mut self.there] {
            *part = Moving::at(part.to);
        }
        self.show();
    }

    fn show(&self) {
        self.live.set([self.aside.now, self.filled.now, self.there.now, self.opening()]);
    }

    /// 1 while it is headed for the whole window. The leaving card covers its edge then.
    fn opening(&self) -> f32 {
        if self.aside.to == 0.0 { 1.0 } else { 0.0 }
    }

    /// The card has come all the way in, or gone.
    pub fn settled(&self) -> bool {
        self.aside.resting()
    }

    /// Moves what's moving. Only the picture draws again, not the view. Says when the card settles.
    pub fn tick(&mut self, t: f64, still: bool, tx: &mut Tx) -> bool {
        let resting = self.aside.resting() && self.filled.resting() && self.there.resting();
        if resting {
            self.last = None;
            return false;
        }
        let coming = !self.settled();
        let dt = self.last.map_or(0.0, |last| (t - last).clamp(0.0, LONGEST_STEP));
        self.last = Some(t);
        self.aside.step(ASIDE, dt, still);
        self.filled.step(RISE, dt, still);
        self.there.step(ARRIVE, dt, still);
        self.show();
        if self.aside.resting() && self.filled.resting() && self.there.resting() {
            self.last = None;
            tx.cancel_wake(CLOCK);
        } else {
            tx.wake_after_key(CLOCK, FRAME);
        }
        coming && self.settled()
    }

    /// The picture, behind everything. `side` is where the card's left edge rests. With Reduce
    /// Motion each step has a picture of its own, and one fades into the next.
    pub fn layer(&self, dark: bool, ground: Color, side: f32, reduced: bool) -> Option<El> {
        let (picture, shape) = self.picture(dark)?;
        let shader = rune::ElementShader::new(SPEC.with(Clone::clone));
        let shader = if reduced {
            shader.uniform_vec4([self.aside.to, self.filled.to, 1.0, self.opening()])
        } else {
            shader.live_vec4(&self.live)
        } // 0..3
        .uniform_vec4([ground.r, ground.g, ground.b, side]) // 4..7
        .uniform_vec4([FOCUS[usize::from(dark)], DOT_PITCH, if dark { 1.0 } else { 0.0 }, shape]); // 8..11
        let layer = if reduced {
            el().key(format!("onboarding-art-{}-{}", self.aside.to, self.filled.to))
                .transition(rune::Transition::opacity())
        } else {
            el().key("onboarding-art")
        };
        Some(layer.pin(Some(0.0), Some(0.0), Some(0.0), Some(0.0)).a11y_hidden().child(picture).shader(shader))
    }

    /// The picture over all of the window, and its width over its height.
    pub fn picture(&self, dark: bool) -> Option<(El, f32)> {
        let picture = self.pictures[usize::from(dark)].as_ref()?;
        let (wide, high) = picture.size();
        Some((
            el().key(if dark { "onboarding-night" } else { "onboarding-day" })
                .pin(Some(0.0), Some(0.0), Some(0.0), Some(0.0))
                .pixels_fit(picture, rune::SurfaceFit::Fill)
                .transition(rune::Transition::none()),
            wide as f32 / high as f32,
        ))
    }
}

thread_local! {
    static SPEC: ShaderSpec = ShaderSpec::new(include_str!("art.wgsl"));
}

fn decode(dark: bool) -> Pixels {
    let picture = preset_pixels(Preset::Shore, dark);
    Pixels::from_rgba(picture.width(), picture.height(), picture.into_raw())
}

impl Molly {
    /// The theme on screen gets its picture first; the other follows once it has landed, so
    /// choosing a theme never waits for one. Says whether one was asked for just now.
    pub(super) fn load_art(&mut self) -> bool {
        let dark = self.theme_reveal.seen.get().is_some_and(|seen| self.is_dark(seen.system_dark));
        let first = usize::from(dark);
        let art = &mut self.onboarding.art;
        let Some(i) = [first, 1 - first]
            .into_iter()
            .find(|i| !art.asked[*i])
            .filter(|i| *i == first || art.pictures[first].is_some())
        else {
            return false;
        };
        art.asked[i] = true;
        self.spawn_job(move || {
            let picture = decode(i == 1);
            Box::new(move |s: &mut Molly| {
                if s.onboarding.is_open() {
                    s.onboarding.art.pictures[i] = Some(picture);
                    s.onboarding.art.there.to = 1.0;
                }
            })
        });
        true
    }
}
