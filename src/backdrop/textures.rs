//! The ways Molly can make a background picture by hand: in stippled ink, engraved lines, mosaic
//! tiles or cross stitch. Each is drawn into the picture once, when it's prepared.
//!
//! They share one idea: a sheet of paper with a faint wash of the picture's own colours, and the
//! picture worked on it in one material. Dark themes work light on dark paper and light themes dark
//! on light, so a texture never turns a light theme's page into a dark one. Sizes are in points of
//! a chat about 1440 points wide, so a texture reads the same whatever the picture's size.

use std::sync::OnceLock;

use image::{Rgba, RgbaImage, imageops};

use super::Effect;

type Rgb = [f32; 3];

/// `picture` worked in `effect`.
pub fn draw(picture: &RgbaImage, effect: Effect, dark: bool) -> RgbaImage {
    let (w, h) = picture.dimensions();
    if w == 0 || h == 0 {
        return picture.clone();
    }
    let sheet = Sheet { picture, dark, pt: (w.max(h) as f32 / 1440.0).max(1.0) };
    match effect {
        // Dots are drawn live, over the plain picture (`backdrop.wgsl`).
        Effect::None | Effect::Dots => picture.clone(),
        Effect::Stipple => sheet.stipple(),
        Effect::Engraving => sheet.engraving(),
        Effect::Mosaic => sheet.mosaic(),
        Effect::Stitch => sheet.stitch(),
    }
}

/// A picture being worked by hand.
struct Sheet<'a> {
    picture: &'a RgbaImage,
    dark: bool,
    /// Pixels in a point.
    pt: f32,
}

impl Sheet<'_> {
    /// The picture with detail smaller than `points` gone.
    fn softened(&self, points: f32) -> Soft {
        let (w, h) = self.picture.dimensions();
        let by = (points * self.pt).max(1.0);
        let small = |side: u32| ((side as f32 / by).round() as u32).clamp(1, side);
        let small = imageops::thumbnail(self.picture, small(w), small(h));
        let step = [small.width() as f32 / w as f32, small.height() as f32 / h as f32];
        Soft {
            cells: small.pixels().map(rgb).collect(),
            across: small.width() as usize,
            down: small.height() as usize,
            step,
        }
    }

    /// The bare sheet: the theme's paper, washed with the picture's broad colours.
    fn paper(&self) -> Paper {
        Paper { bare: if self.dark { [17.0, 16.0, 16.0] } else { [250.0, 248.0, 244.0] }, wash: self.softened(48.0) }
    }

    /// The sheet with each pixel as `at` has it, worked out by every core at once: a picture is
    /// millions of pixels, and someone is waiting to see it.
    fn worked(&self, at: impl Fn(u32, u32) -> Rgb + Sync) -> RgbaImage {
        let (w, h) = self.picture.dimensions();
        let mut out = RgbaImage::new(w, h);
        let hands = std::thread::available_parallelism().map_or(1, usize::from).min(8);
        let rows = (h as usize).div_ceil(hands);
        std::thread::scope(|scope| {
            for (band, pixels) in out.chunks_mut(rows * w as usize * 4).enumerate() {
                let at = &at;
                scope.spawn(move || {
                    for (i, px) in pixels.as_chunks_mut::<4>().0.iter_mut().enumerate() {
                        let c = at((i % w as usize) as u32, (band * rows + i / w as usize) as u32);
                        px.copy_from_slice(&solid(c).0);
                    }
                });
            }
        });
        out
    }

    /// How much is worked where the picture is `c`: what stands out from the paper most, most.
    fn amount(&self, c: Rgb) -> f32 {
        let light = (0.2126 * c[0] + 0.7152 * c[1] + 0.0722 * c[2]) / 255.0;
        // A night picture is mostly dark, so its middle lights are drawn up to be seen.
        if self.dark { light.powf(0.7) } else { 1.0 - light }
    }

    /// The picture's colour as ink: a little further from the paper, to hold up in thin marks.
    fn ink(&self, c: Rgb) -> Rgb {
        if self.dark { blend(c, [255.0; 3], 0.16) } else { blend(c, [0.0; 3], 0.24) }
    }

    /// Pen dots of nearly one size, set down by hand: more of them where there's more to draw.
    fn stipple(&self) -> RgbaImage {
        let paper = self.paper();
        let mut out = self.worked(|x, y| paper.at(x, y));
        let tone = self.softened(2.0);
        let (w, h) = out.dimensions();
        let points = scatter();
        // The patch of points is laid over the sheet edge to edge, and is made to meet itself.
        let patch = SCATTER_SIDE * self.pt;
        for down in 0..=(h as f32 / patch) as u32 {
            for across in 0..=(w as f32 / patch) as u32 {
                for (rank, at) in points.iter().enumerate() {
                    let (x, y) = ((across as f32 + at[0]) * patch, (down as f32 + at[1]) * patch);
                    if x >= w as f32 || y >= h as f32 {
                        continue;
                    }
                    let c = tone.at(x as u32, y as u32);
                    let amount = self.amount(c);
                    // Points are in the order they'd be added, each as far from the rest as it can
                    // be, so the first of them are evenly spread however many are wanted.
                    if (rank as f32 + 0.5) / points.len() as f32 > amount {
                        continue;
                    }
                    self.dot(&mut out, (x, y), (0.72 + 0.4 * amount) * self.pt, self.ink(c));
                }
            }
        }
        out
    }

    /// One round dot of ink, with a soft edge a pixel wide.
    fn dot(&self, out: &mut RgbaImage, (x, y): (f32, f32), radius: f32, ink: Rgb) {
        let (w, h) = out.dimensions();
        let span = |c: f32, side: u32| (c - radius - 1.0).max(0.0) as u32..((c + radius + 2.0) as u32).min(side);
        for py in span(y, h) {
            for px in span(x, w) {
                let from = (px as f32 + 0.5 - x).hypot(py as f32 + 0.5 - y);
                let cover = (radius + 0.5 - from).clamp(0.0, 1.0);
                if cover > 0.0 {
                    let under = rgb(out.get_pixel(px, py));
                    out.put_pixel(px, py, solid(blend(under, ink, cover)));
                }
            }
        }
    }

    /// Cut lines that climb over what's in the picture and swell where there's more to draw, with
    /// a second set across them in the deepest parts.
    fn engraving(&self) -> RgbaImage {
        const PITCH: f32 = 4.5;
        let paper = self.paper();
        let form = self.softened(22.0);
        let tone = self.softened(2.5);
        let pitch = PITCH * self.pt;
        // A line's cover at `along` lines down the sheet, `share` of the pitch wide.
        let line = |along: f32, share: f32| {
            let from = ((along - along.floor()) - 0.5).abs() * pitch;
            (share * pitch * 0.5 + 0.5 - from).clamp(0.0, 1.0)
        };
        self.worked(|x, y| {
            let c = tone.at(x, y);
            let bare = paper.at(x, y);
            let amount = self.amount(c);
            let climb = self.amount(form.at(x, y)) * 3.5;
            let (x, y) = (x as f32 / pitch, y as f32 / pitch);
            let first = line(y + x * 0.16 + climb, 0.08 + 0.72 * amount);
            let deep = ((amount - 0.6) / 0.4).clamp(0.0, 1.0);
            let second = if deep > 0.0 { line(y * 0.8 - x * 0.6 - climb * 0.5, 0.5 * deep) } else { 0.0 };
            blend(bare, self.ink(c), first.max(second))
        })
    }

    /// Small uneven tiles, each of one colour, lit from above and set in grout.
    fn mosaic(&self) -> RgbaImage {
        const TILE: f32 = 11.0;
        let side = TILE * self.pt;
        let (w, h) = self.picture.dimensions();
        let tone = self.softened(TILE * 0.6);
        let paper = self.paper();
        // The tile in a column and row: its middle, nudged off the grid, every other row half a
        // tile along; and how much lighter or darker than its neighbours it was fired.
        let columns = (w as f32 / side) as i32 + 4;
        let rows = (h as f32 / side) as i32 + 4;
        let tiles: Vec<([f32; 2], Rgb)> = (0..rows * columns)
            .map(|i| {
                let (column, row) = (i % columns - 1, i / columns - 1);
                let chance = shuffled(i as u64);
                let nudge = |bits: u64| ((bits & 0xffff) as f32 / 65535.0 - 0.5) * 0.52;
                let half = if row.rem_euclid(2) == 1 { 0.5 } else { 0.0 };
                let x = (column as f32 + 0.5 + half + nudge(chance)) * side;
                let y = (row as f32 + 0.5 + nudge(chance >> 16)) * side;
                let c = tone.at((x.max(0.0) as u32).min(w - 1), (y.max(0.0) as u32).min(h - 1));
                let fired = nudge(chance >> 32) * 0.22;
                ([x, y], if fired > 0.0 { blend(c, [255.0; 3], fired) } else { blend(c, [0.0; 3], -fired) })
            })
            .collect();
        self.worked(|x, y| {
            let grout = paper.at(x, y);
            let (x, y) = (x as f32 + 0.5, y as f32 + 0.5);
            let (column, row) = ((x / side) as i32 + 1, (y / side) as i32 + 1);
            // The two nearest tiles: this one, and the one it meets.
            let mut near = [(f32::MAX, 0usize); 2];
            for r in row - 1..=row + 1 {
                for c in column - 2..=column + 1 {
                    if r < 0 || c < 0 || r >= rows || c >= columns {
                        continue;
                    }
                    let i = (r * columns + c) as usize;
                    let [tx, ty] = tiles[i].0;
                    let far = (x - tx) * (x - tx) + (y - ty) * (y - ty);
                    if far < near[0].0 {
                        near = [(far, i), near[0]];
                    } else if far < near[1].0 {
                        near[1] = (far, i);
                    }
                }
            }
            let ([ax, ay], c) = tiles[near[0].1];
            let [bx, by] = tiles[near[1].1].0;
            // How far in from the edge the two share, and which way that edge faces.
            let (dx, dy) = (bx - ax, by - ay);
            let apart = dx.hypot(dy).max(0.001);
            let inside = ((ax + bx) * 0.5 - x) * dx / apart + ((ay + by) * 0.5 - y) * dy / apart;
            let set = ((inside - 0.6 * self.pt) + 0.5).clamp(0.0, 1.0);
            let bevel = (1.0 - (inside / self.pt - 0.6) / 1.8).clamp(0.0, 1.0) * 0.2;
            let lit = -(dx * 0.5 + dy * 0.87) / apart * bevel;
            let c = if lit > 0.0 { blend(c, [255.0; 3], lit) } else { blend(c, [0.0; 3], -lit) };
            blend(grout, c, set)
        })
    }

    /// A cross of two threads in each square of the cloth, one laid over the other.
    fn stitch(&self) -> RgbaImage {
        const SQUARE: f32 = 11.0;
        let side = (SQUARE * self.pt).round().max(4.0);
        let (w, h) = self.picture.dimensions();
        let tone = self.softened(SQUARE);
        let paper = self.paper();
        self.worked(|x, y| {
            let (column, row) = ((x as f32 / side).floor(), (y as f32 / side).floor());
            let middle = |i: f32, last: u32| (((i + 0.5) * side) as u32).min(last - 1);
            let c = tone.at(middle(column, w), middle(row, h));
            // Stitches thin out to bare cloth where the picture is as good as paper.
            let worked = ((self.amount(c) - 0.02) / 0.2).clamp(0.0, 1.0);
            // From the square's middle, along each of its two threads.
            let u = ((x as f32 + 0.5) / side - column) * 2.0 - 1.0;
            let v = ((y as f32 + 0.5) / side - row) * 2.0 - 1.0;
            let (up, down) = ((u - v) * std::f32::consts::FRAC_1_SQRT_2, (u + v) * std::f32::consts::FRAC_1_SQRT_2);
            const HALF: f32 = 0.34;
            let soft = side * 0.5;
            // A thread `off` to its side and `along` its length: how much it covers, and its light,
            // which falls away toward its sides and where it goes into the cloth.
            let thread = |off: f32, along: f32| {
                let cover = ((HALF - off.abs()) * soft + 0.5).clamp(0.0, 1.0)
                    * ((1.24 - along.abs()) * soft + 0.5).clamp(0.0, 1.0);
                let round = off / HALF;
                (cover * worked, 1.06 - 0.26 * round * round - 0.16 * along * along)
            };
            // Thread on light cloth keeps the picture's own color, and its shade is lighter.
            let (ink, shadow) = if self.dark { (self.ink(c), 1.0) } else { (c, 0.45) };
            let shade = |by: f32| ink.map(|v| v * (1.0 + (by - 1.0) * shadow));
            let (under, under_light) = thread(up, down);
            let (over, over_light) = thread(down, up);
            let laid = blend(paper.at(x, y), shade(under_light * 0.8), under);
            blend(laid, shade(over_light), over)
        })
    }
}

/// A picture without its detail: a few cells, read smoothly between their middles.
struct Soft {
    cells: Vec<Rgb>,
    across: usize,
    down: usize,
    /// Cells in a pixel, across and down.
    step: [f32; 2],
}

impl Soft {
    fn at(&self, x: u32, y: u32) -> Rgb {
        let place = |i: u32, step: f32, cells: usize| {
            let at = ((i as f32 + 0.5) * step - 0.5).clamp(0.0, (cells - 1) as f32);
            (at as usize, (at as usize + 1).min(cells - 1), at.fract())
        };
        let (left, right, u) = place(x, self.step[0], self.across);
        let (top, bottom, v) = place(y, self.step[1], self.down);
        let row = |y: usize| blend(self.cells[y * self.across + left], self.cells[y * self.across + right], u);
        blend(row(top), row(bottom), v)
    }
}

struct Paper {
    bare: Rgb,
    wash: Soft,
}

impl Paper {
    fn at(&self, x: u32, y: u32) -> Rgb {
        blend(self.bare, self.wash.at(x, y), 0.28)
    }
}

/// The side of `scatter`'s patch, in points.
const SCATTER_SIDE: f32 = 78.0;

/// Points in a unit square that meets itself at its edges, in the order to add them. Each is the
/// loneliest of a few tried, so any number of them from the start is evenly spread without
/// lining up.
fn scatter() -> &'static [[f32; 2]] {
    static POINTS: OnceLock<Vec<[f32; 2]>> = OnceLock::new();
    POINTS.get_or_init(|| {
        const COUNT: usize = 1800;
        const TRIED: usize = 9;
        let mut points: Vec<[f32; 2]> = Vec::with_capacity(COUNT);
        let mut turn = 0u64;
        while points.len() < COUNT {
            let mut best = ([0.0; 2], -1.0f32);
            for _ in 0..TRIED {
                turn += 1;
                let chance = shuffled(turn);
                let at = [chance as u32 as f32 / 4_294_967_296.0, (chance >> 32) as f32 / 4_294_967_296.0];
                let room = points
                    .iter()
                    .map(|p| {
                        let gap = |i: usize| {
                            let d = (p[i] - at[i]).abs();
                            d.min(1.0 - d)
                        };
                        gap(0) * gap(0) + gap(1) * gap(1)
                    })
                    .fold(f32::MAX, f32::min);
                if room > best.1 {
                    best = (at, room);
                }
            }
            points.push(best.0);
        }
        points
    })
}

/// A number with nothing left to see of `n` in it, always the same one (SplitMix64).
fn shuffled(n: u64) -> u64 {
    let mut z = n.wrapping_add(1).wrapping_mul(0x9e37_79b9_7f4a_7c15);
    z = (z ^ (z >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
    z = (z ^ (z >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
    z ^ (z >> 31)
}

fn rgb(px: &Rgba<u8>) -> Rgb {
    [px[0], px[1], px[2]].map(f32::from)
}

fn solid(c: Rgb) -> Rgba<u8> {
    let [r, g, b] = c.map(|v| v.round().clamp(0.0, 255.0) as u8);
    Rgba([r, g, b, 255])
}

/// From `a` to `b`, by `t`.
fn blend(a: Rgb, b: Rgb, t: f32) -> Rgb {
    std::array::from_fn(|i| a[i] + (b[i] - a[i]) * t)
}

#[cfg(test)]
mod tests {
    use super::*;

    const WORKED: [Effect; 4] = [Effect::Stipple, Effect::Engraving, Effect::Mosaic, Effect::Stitch];

    fn grey(l: u8) -> RgbaImage {
        RgbaImage::from_pixel(200, 160, Rgba([l, l, l, 255]))
    }

    fn light(p: &RgbaImage) -> f32 {
        p.pixels().map(|p| f32::from(p[1])).sum::<f32>() / (p.width() * p.height()) as f32
    }

    /// The most two neighbouring pixels differ by.
    fn steepest(p: &RgbaImage) -> u8 {
        (1..p.width())
            .flat_map(|x| (0..p.height()).map(move |y| (x, y)))
            .map(|(x, y)| p.get_pixel(x, y)[1].abs_diff(p.get_pixel(x - 1, y)[1]))
            .max()
            .unwrap()
    }

    #[test]
    fn a_texture_follows_the_pictures_light_in_both_themes() {
        for e in WORKED {
            for dark in [false, true] {
                let [low, mid, high] = [40, 128, 215].map(|l| light(&draw(&grey(l), e, dark)));
                assert!(low + 15.0 < mid && mid + 15.0 < high, "{e:?} dark={dark}: {low} {mid} {high}");
            }
        }
    }

    #[test]
    fn a_texture_is_made_of_marks_and_is_the_same_every_time() {
        for e in WORKED {
            for dark in [false, true] {
                let once = draw(&grey(128), e, dark);
                assert!(steepest(&once) > 12, "{e:?} dark={dark}");
                assert!(once == draw(&grey(128), e, dark), "{e:?} dark={dark}");
            }
        }
    }

    #[test]
    fn a_texture_draws_on_pictures_of_any_shape() {
        for (w, h) in [(1, 1), (1, 40), (40, 1), (3, 2), (2600, 5)] {
            for e in WORKED {
                let out = draw(&RgbaImage::from_pixel(w, h, Rgba([90, 120, 150, 255])), e, true);
                assert_eq!(out.dimensions(), (w, h), "{e:?}");
            }
        }
    }

    #[test]
    fn stippled_points_never_crowd_or_line_up_at_the_patchs_edges() {
        // Any number from the start keeps about the room that many evenly spread points would have.
        for count in [100, 600, 1800] {
            let points = &scatter()[..count];
            let even = (1.0 / count as f32).sqrt();
            for (i, a) in points.iter().enumerate() {
                for b in &points[..i] {
                    let gap = |i: usize| {
                        let d = (a[i] - b[i]).abs();
                        d.min(1.0 - d)
                    };
                    assert!(gap(0).hypot(gap(1)) > even * 0.3, "{count}: {a:?} {b:?}");
                }
            }
        }
    }
}
