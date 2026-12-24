//! The profile picture: a photo of your own, or one of Molly's small dithered gradients. The
//! first of those is drawn from the display name, so every name starts with a picture of its own.
//! What is chosen, and how a photo becomes a picture, is in `profile_picture.rs`.

use std::cell::RefCell;
use std::collections::BTreeMap;
use std::f32::consts::{FRAC_PI_2, TAU};

use rune::{El, ImageFilter, Pixels, Spring, SpringPair, SurfaceFit, Transition, el};
use serde::{Deserialize, Serialize};

use crate::state::Molly;
use crate::theme;

/// An ordered dither's thresholds (a 4 by 4 Bayer matrix), in sixteenths.
const BAYER: [[u8; 4]; 4] = [[0, 8, 2, 10], [12, 4, 14, 6], [3, 11, 1, 9], [15, 7, 13, 5]];
/// The new picture grows in over the old one, which stays whole until it is covered.
const GROW: Spring = Spring::new(0.36, 0.16);
const COVERED: Spring = Spring::new(0.34, 0.0);
/// Longer than any of them grows.
const OUTLAST: Spring = Spring::new(0.7, 0.0);

/// One of Molly's own pictures.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
pub enum Drawn {
    /// The gradient the display name makes.
    #[default]
    Name,
    Tide,
    Fern,
    Dusk,
    Bloom,
    Ripple,
    Moon,
    Honey,
}

impl Drawn {
    pub const ALL: [Drawn; 8] =
        [Self::Name, Self::Tide, Self::Fern, Self::Dusk, Self::Bloom, Self::Ripple, Self::Moon, Self::Honey];

    pub fn label(self) -> &'static str {
        match self {
            Self::Name => "From your name",
            Self::Tide => "Tide",
            Self::Fern => "Fern",
            Self::Dusk => "Dusk",
            Self::Bloom => "Bloom",
            Self::Ripple => "Ripple",
            Self::Moon => "Moon",
            Self::Honey => "Honey",
        }
    }

    /// Cells along one side. At 20, 40 and 100pt every cell covers whole pixels.
    fn cells(self) -> usize {
        if self == Self::Name { 10 } else { 20 }
    }

    /// How far along its ramp the picture is at a point, from its middle to half a side out.
    fn level(self, name: &str, x: f32, y: f32) -> f32 {
        let from = |cx: f32, cy: f32| (x - cx).hypot(y - cy);
        let round = y.atan2(x);
        match self {
            // A bent gradient whose direction and bend come from the name.
            Self::Name => {
                let hash = hashed(name);
                let (sin, cos) = ((hash % 16) as f32 / 16.0 * TAU).sin_cos();
                let phase = (hash >> 8 & 0xff) as f32 / 255.0 * TAU;
                0.5 + x * cos + y * sin + 0.14 * ((y * cos - x * sin) * TAU + phase).sin()
            }
            // Swells rolling through.
            Self::Tide => 0.5 - 0.46 * ((y * 1.75 + 0.17 * (x * TAU * 0.95 + 0.5).sin()) * TAU).cos() + y * 0.12,
            // Fronds, one under the other.
            Self::Fern => ((y + 0.5 - x.abs() * 0.95) * 1.9 + 0.35).rem_euclid(1.0) * 0.96,
            // A low sun, and its light on the water.
            Self::Dusk if y < 0.12 => (0.3 + (y + 0.5) * 0.75) * smooth(0.2, 0.42, from(0.0, 0.06)),
            Self::Dusk => {
                0.98 - 0.55 * (1.0 - x.abs() / (0.12 + (y - 0.12) * 0.5)).max(0.0) - 0.1 * (y * TAU * 8.0).cos()
            }
            // Five petals.
            Self::Bloom => {
                0.04 + from(0.0, 0.0) * 1.35
                    - 0.34 * smooth(0.05, 0.3, from(0.0, 0.0)) * (5.0 * (round + FRAC_PI_2)).cos()
            }
            // Rings from a drop, off centre.
            Self::Ripple => 0.5 - 0.48 * (from(-0.22, -0.2) * TAU * 2.3 + 0.3).cos(),
            // A crescent: one disc less another.
            Self::Moon if from(-0.03, 0.03) < 0.355 && from(0.13, -0.1) > 0.3 => {
                0.02 + 0.25 * smooth(0.42, 0.3, from(0.13, -0.1))
            }
            Self::Moon => 0.66 + 0.32 * smooth(-0.5, 0.4, y),
            // A spoonful turning.
            Self::Honey => {
                0.5 + 0.5 * (round + from(0.0, 0.0) * TAU * 1.5 + 0.6).sin() * smooth(-0.05, 0.2, from(0.0, 0.0))
            }
        }
    }

    /// Which colour of the ramp each of `side` by `side` cells takes, row by row: stepped by the
    /// dither, not blended.
    fn steps_across(self, name: &str, side: usize) -> Vec<usize> {
        let middle = (side - 1) as f32 / 2.0;
        let last = theme::avatar_ramp(self).len() - 1;
        (0..side * side)
            .map(|i| {
                let (x, y) = (i % side, i / side);
                let level = self
                    .level(name, (x as f32 - middle) / side as f32, (y as f32 - middle) / side as f32)
                    .clamp(0.0, 1.0)
                    * last as f32;
                let step = level.floor();
                let threshold = (f32::from(BAYER[y % 4][x % 4]) + 0.5) / 16.0;
                (step as usize + usize::from(level - step > threshold)).min(last)
            })
            .collect()
    }

    /// The picture, a pixel to a cell: `Nearest` keeps the cells sharp at every size.
    fn pixels(self, name: &str) -> Pixels {
        thread_local! {
            /// The pictures drawn so far, and the name each is of: the sidebar shows one on every frame.
            static KNOWN: RefCell<BTreeMap<Drawn, (String, Pixels)>> = const { RefCell::new(BTreeMap::new()) };
        }
        let of = if self == Self::Name { name } else { "" };
        KNOWN.with_borrow_mut(|known| match known.get(&self) {
            Some((drawn, pixels)) if drawn == of => pixels.clone(),
            _ => {
                let pixels = self.paint(of, self.cells(), theme::avatar_ramp(self));
                known.insert(self, (of.to_owned(), pixels.clone()));
                pixels
            }
        })
    }

    /// The picture filling a circle `size` points across.
    pub fn build(self, name: &str, size: f32) -> El {
        framed(&self.pixels(name), size, theme::RADIUS_FULL)
    }

    fn paint(self, name: &str, side: usize, ramp: [[u8; 3]; 4]) -> Pixels {
        let rgba = self
            .steps_across(name, side)
            .into_iter()
            .flat_map(|step| {
                let [r, g, b] = ramp[step];
                [r, g, b, 255]
            })
            .collect();
        Pixels::from_rgba(side as u32, side as u32, rgba)
    }
}

fn framed(pixels: &Pixels, size: f32, radius: f32) -> El {
    el().size(size, size)
        .radius(radius)
        .a11y_hidden()
        .pixels_fit(pixels, SurfaceFit::Fill)
        .image_filter(ImageFilter::Nearest)
}

/// Someone else's picture: the gradient their name makes, in a colour the name picks too, so
/// people tell apart down a list.
pub fn person(name: &str, size: f32) -> El {
    framed(&named(name, Drawn::Name.cells()), size, theme::RADIUS_FULL)
}

/// A project's picture when it has no logo of its own: a person's, square, in fewer cells.
pub fn project(name: &str) -> El {
    framed(&named(name, (theme::BADGE / 2.0) as usize), theme::BADGE, theme::RADIUS_BADGE)
}

/// The gradient `name` makes in its own colour, `side` cells across.
fn named(name: &str, side: usize) -> Pixels {
    /// More people and projects than show at once.
    const KEPT: usize = 256;
    thread_local! {
        static NAMED: RefCell<BTreeMap<(usize, String), Pixels>> = const { RefCell::new(BTreeMap::new()) };
    }
    NAMED.with_borrow_mut(|known| {
        let key = (side, name.to_owned());
        if let Some(pixels) = known.get(&key) {
            return pixels.clone();
        }
        if known.len() >= KEPT {
            known.clear();
        }
        let pixels = Drawn::Name.paint(name, side, theme::person_ramp(stirred(hashed(name))));
        known.insert(key, pixels.clone());
        pixels
    })
}

/// Spreads a hash over all its bits: short names that share letters would share a colour too.
fn stirred(mut h: u32) -> u32 {
    h = (h ^ (h >> 16)).wrapping_mul(0x85eb_ca6b);
    h = (h ^ (h >> 13)).wrapping_mul(0xc2b2_ae35);
    h ^ (h >> 16)
}

fn hashed(name: &str) -> u32 {
    name.bytes().fold(2166136261u32, |h, b| (h ^ u32::from(b)).wrapping_mul(16777619))
}

/// 0 at `from`, 1 at `to`, eased between.
fn smooth(from: f32, to: f32, v: f32) -> f32 {
    let t = ((v - from) / (to - from)).clamp(0.0, 1.0);
    t * t * (3.0 - 2.0 * t)
}

/// Your picture, `size` points across. A photo that can't be shown gives way to the drawn one.
pub fn build(s: &Molly, size: f32) -> El {
    let chosen = &s.settings.profile_picture;
    let photo = chosen.photo.as_ref().and_then(|file| {
        Some((file.clone(), crate::profile_picture::shown(file, (size * s.ui_scale).round() as u32)?))
    });
    // A picture is told from the next by its key. The one from the name keeps its own while the
    // name is typed, so letters change it in place.
    let (key, picture) = match &photo {
        Some((file, pixels)) => (
            file.clone(),
            el().size(size, size)
                .radius(theme::RADIUS_FULL)
                .pixels_fit(pixels, SurfaceFit::Fill)
                // On top: an image covers its own element's border.
                .child(el().size(size, size).radius(theme::RADIUS_FULL).border(1.0, theme::photo_edge())),
        ),
        None => (format!("{:?}", chosen.drawn), chosen.drawn.build(&s.profile_display_name(), size)),
    };
    let grow = if s.reduced_motion_seen.get() {
        Transition::none()
    } else {
        let mut small =
            if s.picture.growing { Transition::scale(0.5).allow_small_scale() } else { Transition::identity() };
        // Whole early on, so it is seen to grow rather than to fade.
        small.insertion.opacity_window = (0.0, 0.35);
        Transition::asymmetric(small, Transition::identity().fade_last(0.05)).springs(SpringPair::new(GROW, COVERED))
    };
    // Changed again before that, the old picture is gone while the next two still grow. So the new
    // one also comes in whole beneath them all, and leaves once they're done: what opens at the
    // edge is the picture, never what's behind it.
    let beneath = (s.picture.growing && !s.reduced_motion_seen.get()).then(|| {
        let whole = match &photo {
            Some((_, pixels)) => el().size(size, size).radius(theme::RADIUS_FULL).pixels_fit(pixels, SurfaceFit::Fill),
            None => chosen.drawn.build(&s.profile_display_name(), size),
        };
        whole
            .key(format!("beneath-{}", s.picture.over))
            .pin(Some(0.0), Some(0.0), None, None)
            .paint_order(i16::MIN + s.picture.over.rem_euclid(1024))
            .transition(Transition::identity().fade_last(0.05).springs(SpringPair::new(Spring::NONE, OUTLAST)))
    });
    // Only the change moves, in a popover too: the picture itself comes with what it's in.
    el().size(size, size)
        .radius(theme::RADIUS_FULL)
        .a11y_hidden()
        .animated_changes()
        .transition(Transition::none())
        .children(beneath)
        .child(picture.key(key).pin(Some(0.0), Some(0.0), None, None).paint_order(s.picture.over).transition(grow))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::BTreeSet;

    fn steps(of: Drawn, name: &str) -> Vec<usize> {
        of.steps_across(name, of.cells())
    }

    #[test]
    fn a_name_keeps_its_picture_and_other_names_get_their_own() {
        let of = |name| steps(Drawn::Name, name);
        assert_eq!(of("Molly"), of("Molly"));
        assert_ne!(of("Molly"), of("River"));
        for name in ["", "Molly", "River", "山田"] {
            let used: BTreeSet<usize> = of(name).into_iter().collect();
            assert!(used.len() >= 3, "{name:?} is a gradient, not a flat disc: {used:?}");
        }
    }

    #[test]
    fn people_with_short_names_get_colours_of_their_own() {
        let of = |name: &str| theme::person_ramp(stirred(hashed(name)));
        let names = ["alex", "chloe", "sam", "ana", "riley", "maria", "jordan", "noor", "kim", "lee"];
        assert!(names.iter().map(|n| of(n)).collect::<BTreeSet<_>>().len() >= 5);
    }

    #[test]
    fn every_drawn_picture_uses_its_whole_ramp_and_looks_like_no_other() {
        let mut seen = BTreeSet::new();
        for drawn in Drawn::ALL.into_iter().filter(|d| *d != Drawn::Name) {
            let cells = steps(drawn, "");
            assert_eq!(cells.iter().collect::<BTreeSet<_>>().len(), 4, "{drawn:?}");
            assert_eq!(cells, steps(drawn, "Molly"), "{drawn:?} is the same for everyone");
            assert!(seen.insert(cells), "{drawn:?} has a pattern of its own");
        }
        let ramps: BTreeSet<_> = Drawn::ALL.into_iter().map(theme::avatar_ramp).collect();
        let names: BTreeSet<_> = Drawn::ALL.into_iter().map(Drawn::label).collect();
        assert_eq!((ramps.len(), names.len()), (Drawn::ALL.len(), Drawn::ALL.len()));
    }
}
