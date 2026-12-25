//! A still background worked out once, for a window drawn without a graphics card. The live shader
//! (`backdrop.wgsl`) would have the processor draw every pixel of the card again for each letter
//! typed. This draws the same picture, pixel for pixel as the shader does, and only when the card,
//! the picture or the theme changes.

use std::sync::{Arc, Mutex};

use image::{Rgba, RgbaImage, imageops};
use rune::Pixels;

type Rgb = [f32; 3];

/// Everything the picture depends on besides the prepared one it's made from. Colours are sRGB.
#[derive(Clone, Debug, PartialEq)]
pub struct Look {
    /// The prepared picture (`Prepared::stamp`).
    pub stamp: u64,
    /// The card, in points, and how many pixels a point has.
    pub size: [f32; 2],
    pub scale: f32,
    pub dark: bool,
    pub card: Rgb,
    /// How much of the card's colour lies over the picture.
    pub edge: f32,
    /// The reading column's half-width with its feather, as a share of the card.
    pub column: f32,
    /// 0 without dots, 1 behind a chat, 2 on a new chat, 3 in a small preview.
    pub dots: u8,
    /// From one dot to the next, in points.
    pub pitch: f32,
    pub tint: f32,
    pub shadow: Rgb,
    pub light: Rgb,
    pub vignette: f32,
}

/// The picture on screen, and the look it's being drawn for.
#[derive(Default)]
pub struct Still {
    shown: Pixels,
    asked: Option<Look>,
    desk: Arc<Mutex<Desk>>,
}

#[derive(Default)]
struct Desk {
    next: Option<(Look, Pixels)>,
    busy: bool,
}

impl Still {
    /// The picture, as it was last drawn. The window is woken once a newer one is there.
    pub fn shown(&self) -> &Pixels {
        &self.shown
    }

    /// Whether `look` is drawn, or being drawn.
    pub fn has(&self, look: Option<&Look>) -> bool {
        self.asked.as_ref() == look
    }

    /// Whether it shows the prepared picture `stamp`, at whatever size.
    pub fn of_picture(&self, stamp: u64) -> bool {
        self.shown.size().0 > 0 && self.asked.as_ref().is_some_and(|look| look.stamp == stamp)
    }

    /// Draws `picture` with `look`, unless it's drawn already.
    pub fn ask(&mut self, look: Look, picture: &Pixels) {
        if self.has(Some(&look)) || picture.size().0 == 0 {
            return;
        }
        self.asked = Some(look.clone());
        let mut desk = self.desk.lock().unwrap_or_else(|e| e.into_inner());
        // While a window is being resized only the newest size is worth drawing.
        desk.next = Some((look, picture.clone()));
        if !desk.busy {
            let (work, out) = (self.desk.clone(), self.shown.clone());
            desk.busy =
                std::thread::Builder::new().name("backdrop".into()).spawn(move || draw_all(&work, &out)).is_ok();
            if !desk.busy {
                self.asked = None;
            }
        }
    }
}

fn draw_all(desk: &Mutex<Desk>, out: &Pixels) {
    loop {
        let (look, picture) = {
            let mut desk = desk.lock().unwrap_or_else(|e| e.into_inner());
            let Some(next) = desk.next.take() else {
                desk.busy = false;
                return;
            };
            next
        };
        let drawn = picture.to_rgba().and_then(|(w, h, rgba)| RgbaImage::from_raw(w, h, rgba));
        if let Some(drawn) = drawn.and_then(|picture| draw(&look, &picture)) {
            out.set(drawn.width(), drawn.height(), drawn.into_raw());
        }
    }
}

/// `picture` filling the card, finished as `look` says.
pub fn draw(look: &Look, picture: &RgbaImage) -> Option<RgbaImage> {
    let [w, h] = look.size.map(|side| (side * look.scale).round().max(1.0) as u32);
    let (pw, ph) = picture.dimensions();
    if pw == 0 || ph == 0 {
        return None;
    }
    // Filled as `SurfaceFit::Fill` does: covered, and cut evenly on both sides.
    let by = (w as f32 / pw as f32).max(h as f32 / ph as f32);
    let (cw, ch) = ((w as f32 / by).min(pw as f32), (h as f32 / by).min(ph as f32));
    let part = imageops::crop_imm(
        picture,
        ((pw as f32 - cw) / 2.0) as u32,
        ((ph as f32 - ch) / 2.0) as u32,
        (cw as u32).max(1),
        (ch as u32).max(1),
    );
    // Someone's own picture may be clear in places. A pixel counts for as much as it's there while
    // sizes change, so what's under the clear parts never shows, and `pixel` lets the card through.
    let mut part = part.to_image();
    let clear = part.pixels().any(|px| px[3] < 255);
    if clear {
        part.pixels_mut().for_each(|px| *px = weigh(*px, |c, there| c * there));
    }
    let mut seen = imageops::resize(&part, w, h, imageops::FilterType::Triangle);
    if clear {
        seen.pixels_mut().for_each(|px| *px = weigh(*px, |c, there| c / there.max(1.0 / 255.0)));
    }
    let cell = if look.dots > 0 { (look.pitch * look.scale).round().max(2.0) as u32 } else { 16 };
    let mut out = RgbaImage::new(w, h);
    let hands = std::thread::available_parallelism().map_or(1, usize::from).min(4) as u32;
    // Whole rows of dots to each core.
    let rows = h.div_ceil(cell).div_ceil(hands).max(1) * cell;
    std::thread::scope(|scope| {
        for (band, pixels) in out.chunks_mut((rows * w * 4) as usize).enumerate() {
            let seen = &seen;
            scope.spawn(move || {
                let top = band as u32 * rows;
                let tall = pixels.len() as u32 / (w * 4);
                for y in (0..tall).step_by(cell as usize) {
                    for x in (0..w).step_by(cell as usize) {
                        let dot = (look.dots > 0).then(|| look.dot(seen, [x, top + y], cell));
                        for py in y..(y + cell).min(tall) {
                            for px in x..(x + cell).min(w) {
                                let c = look.pixel(seen, [px, top + py], cell, dot.as_ref());
                                let at = ((py * w + px) * 4) as usize;
                                pixels[at..at + 4].copy_from_slice(&c);
                            }
                        }
                    }
                }
            });
        }
    });
    Some(out)
}

/// One cell of the grid.
struct Dot {
    level: f32,
    threshold: f32,
    /// The picture's own light in the cell, as a dot has it.
    tone: Rgb,
}

impl Look {
    fn dot(&self, seen: &RgbaImage, [x, y]: [u32; 2], cell: u32) -> Dot {
        let id = [(x / cell) as f32, (y / cell) as f32];
        let mid = id.map(|n| (n + 0.5) * cell as f32 / self.scale);
        let field = self.field(mid);
        let threshold = bayer8(id) * 0.94 + 0.03;
        // Bare, so the light in it is never seen.
        if field <= 0.0 {
            return Dot { level: 0.0, threshold, tone: self.card };
        }
        let (mut sum, mut count) = ([0.0; 3], 0.0);
        for py in y..(y + cell).min(seen.height()) {
            for px in x..(x + cell).min(seen.width()) {
                let px = seen.get_pixel(px, py);
                let (c, there) = (rgb(px), f32::from(px[3]) / 255.0);
                sum = [0, 1, 2].map(|i| sum[i] + c[i] * there);
                count += there;
            }
        }
        let tone = if count > 0.0 { sum.map(|c| c / count) } else { self.card };
        let form = ((luma(tone) - luma(self.card)).abs() * 1.7).clamp(0.0, 1.0);
        let level = (field * (0.5 + 1.15 * form) + field * field * 0.4).clamp(0.0, 1.0);
        Dot { level, threshold, tone }
    }

    fn pixel(&self, seen: &RgbaImage, [x, y]: [u32; 2], cell: u32, dot: Option<&Dot>) -> [u8; 4] {
        let mut c = rgb(seen.get_pixel(x, y));
        if let Some(Dot { level, threshold, tone }) = dot {
            let half = cell as f32 * 0.5;
            let from_mid = [x, y].map(|n| ((n % cell) as f32 + 0.5 - half).abs()).into_iter().fold(0.0, f32::max);
            let shown = if level > threshold {
                from_mid <= dot_size(*level, *threshold, half)
            } else {
                *level > 0.5 && from_mid > (half * ((threshold - level) * 3.0).clamp(0.0, 1.0) + 0.5).floor()
            };
            if !shown {
                return solid(self.card);
            }
            let lit = if self.dark && self.dots > 1 { 1.28 } else { 1.0 };
            c = mix(tone.map(|t| t * lit), c, smooth(0.55, 0.95, *level));
        }
        if self.tint > 0.0 {
            c = mix(c, mix(self.shadow, self.light, smooth(0.0, 1.0, luma(c).clamp(0.0, 1.0))), self.tint);
        }
        if self.vignette > 0.0 {
            let [w, h] = [seen.width() as f32, seen.height() as f32];
            let [u, v] = [(x as f32 + 0.5) / w - 0.5, ((y as f32 + 0.5) / h - 0.5) * h / w];
            let paper = if self.dark { [0.0; 3] } else { [1.0; 3] };
            c = mix(c, paper, smooth(0.35, 1.05, (u * 1.6).hypot(v * 1.6)) * self.vignette);
        }
        let there = f32::from(seen.get_pixel(x, y)[3]) / 255.0;
        solid(mix(self.card, c, (1.0 - self.edge) * there))
    }

    /// How much of the picture is there at `pt` (`dots_field` in the shader).
    fn field(&self, pt: [f32; 2]) -> f32 {
        let [w, h] = self.size;
        let uv = [pt[0] / w, pt[1] / h];
        if self.dots == 3 {
            return smooth(0.15, 1.25, uv[0] * 0.75 + uv[1] * 0.75);
        }
        if self.dots == 1 {
            return smooth(self.column * 0.72, self.column * 0.72 + 0.34, (uv[0] - 0.5).abs());
        }
        let centre = [w * 0.5, h * 0.27 + 128.0];
        let reach = [(w * 0.56).min(400.0), 156.0];
        let e = ((pt[0] - centre[0]) / reach[0]).hypot((pt[1] - centre[1]) / reach[1]);
        let ground = smooth(0.68, 0.94, uv[1]);
        let mut away = smooth(0.95, 3.0, e).max(ground);
        if e > 1.0 && e < 3.7 && ground < 1.0 {
            let bend = (noise(pt.map(|p| p / 190.0 + 3.7)) - 0.5) * 0.9 + (noise(pt.map(|p| p / 71.0)) - 0.5) * 0.4;
            away = smooth(0.95, 3.0, e + bend * smooth(1.0, 1.9, e) * (1.0 - ground)).max(ground);
        }
        let lean = smooth(0.0, 1.25, uv[0] * 0.72 + uv[1] * 0.82);
        away * (0.2 + 1.2 * lean)
    }
}

fn dot_size(level: f32, threshold: f32, half: f32) -> f32 {
    // The shader rounds halves to even.
    let size = half * (0.2 + 1.15 * smooth(0.02, 0.62, level) + 0.5 * (level - threshold));
    size.round_ties_even().clamp(1.0, half)
}

fn fract(x: f32) -> f32 {
    x - x.floor()
}

fn hash([x, y]: [f32; 2]) -> f32 {
    let p = [x, y, x].map(|n| fract(n * 0.1031));
    let d = p[0] * (p[1] + 33.33) + p[1] * (p[2] + 33.33) + p[2] * (p[0] + 33.33);
    let p = p.map(|n| n + d);
    fract((p[0] + p[1]) * p[2])
}

fn noise(p: [f32; 2]) -> f32 {
    let [x, y] = p.map(f32::floor);
    let [u, v] = p.map(|n| fract(n) * fract(n) * (3.0 - 2.0 * fract(n)));
    let across = |y: f32| hash([x, y]) * (1.0 - u) + hash([x + 1.0, y]) * u;
    across(y) * (1.0 - v) + across(y + 1.0) * v
}

fn bayer2([x, y]: [f32; 2]) -> f32 {
    let (x, y) = (x.floor(), y.floor());
    fract(x / 2.0 + y * y * 0.75)
}

fn bayer8(a: [f32; 2]) -> f32 {
    (bayer2(a.map(|n| n * 0.25)) * 0.25 + bayer2(a.map(|n| n * 0.5))) * 0.25 + bayer2(a)
}

fn smooth(from: f32, to: f32, x: f32) -> f32 {
    let t = ((x - from) / (to - from)).clamp(0.0, 1.0);
    t * t * (3.0 - 2.0 * t)
}

fn mix(a: Rgb, b: Rgb, t: f32) -> Rgb {
    [0, 1, 2].map(|i| a[i] + (b[i] - a[i]) * t)
}

fn luma(c: Rgb) -> f32 {
    c[0] * 0.2126 + c[1] * 0.7152 + c[2] * 0.0722
}

/// `px` with its colours changed by `by`, which is given each and how much of the pixel is there.
fn weigh(px: Rgba<u8>, by: impl Fn(f32, f32) -> f32) -> Rgba<u8> {
    let there = f32::from(px[3]) / 255.0;
    let [r, g, b, _] = solid(rgb(&px).map(|c| by(c, there)));
    Rgba([r, g, b, px[3]])
}

fn rgb(px: &Rgba<u8>) -> Rgb {
    [px[0], px[1], px[2]].map(|c| f32::from(c) / 255.0)
}

fn solid(c: Rgb) -> [u8; 4] {
    let [r, g, b] = c.map(|c| (c.clamp(0.0, 1.0) * 255.0).round() as u8);
    [r, g, b, 255]
}

#[cfg(test)]
mod tests {
    use rune::render::cpu_boot::{NeedsGpu, Scene};
    use rune::{Env, RendererKind, Runtime};

    use super::*;
    use crate::backdrop::{Effect, Motion, Pointer, Settings};
    use crate::state::Molly;

    type Window = Runtime<Molly>;

    /// A new chat over the background `settings`, in a window drawn by `kind`.
    fn window(kind: RendererKind, settings: Settings) -> Window {
        let mut s = crate::tests::hermetic();
        s.ui_scale = 1.0;
        s.settings.backdrop = settings;
        // A folder of its own, as tests run side by side.
        static NEXT: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
        let n = NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        let dir = std::env::temp_dir().join(format!("molly-test-still-{}-{n}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        for dark in [false, true] {
            let i = usize::from(dark);
            s.backdrop_stamps[i] = Some(crate::backdrop::fingerprint(&s.settings.backdrop, dark, None));
            s.settings.backdrop_prepared[i] = crate::backdrop::prepare(&s.settings.backdrop, dark, &dir).unwrap();
        }
        let mut rt = Runtime::new(s, crate::shell::view, (1240.0, 780.0), Env::new(true, 1.0));
        rt.set_renderer_kind(kind);
        rt.set_system_reduced_motion(true);
        rt.poll = Some(crate::poll);
        until(&mut rt, |rt| has(rt, "backdrop-lit"));
        rt
    }

    fn until(rt: &mut Window, done: impl Fn(&Window) -> bool) {
        for _ in 0..2_000 {
            rt.frame(1.0 / 60.0);
            if done(rt) {
                return;
            }
            std::thread::sleep(std::time::Duration::from_millis(5));
        }
        panic!("the background never came");
    }

    fn has(rt: &Window, key: &str) -> bool {
        rt.elements().iter().any(|e| !e.exiting && e.key.as_deref().is_some_and(|k| k.starts_with(key)))
    }

    /// How large the picture drawn once is, in pixels.
    fn drawn(rt: &Window) -> (u32, u32) {
        rt.state.backdrop_job.still[1].borrow().shown.size()
    }

    #[test]
    fn without_a_graphics_card_the_background_is_drawn_once() {
        let mut rt = window(RendererKind::Cpu, Settings::default());
        until(&mut rt, |rt| drawn(rt).0 > 0);
        assert!(has(&rt, "backdrop-still") && !has(&rt, "backdrop-picture"), "the shader isn't asked for");
        let [_, _, w, h] = crate::tests::rect_of(&rt, "backdrop-lit");
        assert_eq!(drawn(&rt), (w.round() as u32, h.round() as u32), "a pixel for each of the card's");

        // Writing leaves it as it is, and a window of another size has it drawn again.
        let first = rt.state.backdrop_job.still[1].borrow().shown.signature();
        rt.update(|s, _| s.composer.insert_user("a letter"));
        for _ in 0..20 {
            rt.frame(1.0 / 60.0);
        }
        assert_eq!(rt.state.backdrop_job.still[1].borrow().shown.signature(), first);
        rt.set_viewport((1000.0, 700.0), 1.0);
        until(&mut rt, |rt| drawn(rt).0 < w as u32 - 100);
    }

    /// Nothing a new chat shows may ask for a graphics card: with only software for one, each frame
    /// after that costs ten times as much.
    #[test]
    fn a_new_chat_over_its_picture_needs_no_graphics_card() {
        let mut rt = window(RendererKind::Cpu, Settings::default());
        until(&mut rt, |rt| drawn(rt).0 > 0);
        for n in 0..60 {
            rt.frame(1.0 / 60.0);
            let scene = Scene::new(&rt.instances, &rt.text.atlas, &rt.images, (1240, 780), rt.clear_color())
                .srgb_blend(rt.srgb_blend());
            assert_eq!(scene.needs_gpu(), None::<NeedsGpu>, "frame {n}");
        }
    }

    /// Asked for without being on screen, the whole picture would be decoded again at every letter.
    #[test]
    fn once_drawn_the_whole_picture_is_let_go() {
        let mut rt = window(RendererKind::Cpu, Settings::default());
        until(&mut rt, |rt| drawn(rt).0 > 0);
        rt.poll = None;
        rt.update(|s, _| {
            for prepared in s.settings.backdrop_prepared.iter_mut().flatten() {
                prepared.path = "/nowhere/background.png".into();
            }
            s.composer.insert_user("a letter");
        });
        rt.frame(1.0 / 60.0);
        assert!(has(&rt, "backdrop-still") && rt.state.pictures_landed());
    }

    /// Someone changing the background, or going from dark to light, never sees it blink away or the
    /// other theme's under their words.
    #[test]
    fn the_picture_stays_until_the_next_one_is_there() {
        let mut rt = window(RendererKind::Cpu, Settings::default());
        until(&mut rt, |rt| drawn(rt).0 > 0);
        let dark = rt.state.backdrop_job.still[1].borrow().shown.signature();
        rt.poll = None;
        rt.update(|s, _| {
            s.backdrop_shown_last[1] = s.settings.backdrop_prepared[1].take();
            let next = s.settings.backdrop_prepared[0].clone().unwrap();
            s.settings.backdrop_prepared[1] =
                Some(crate::backdrop::Prepared { path: "/later.png".into(), stamp: 9, ..next });
        });
        rt.frame(1.0 / 60.0);
        assert!(has(&rt, "backdrop-still"));
        assert_eq!(rt.state.backdrop_job.still[1].borrow().shown.signature(), dark);

        rt.update(|s, _| s.settings.color_mode = crate::state::ColorMode::Light);
        rt.frame(1.0 / 60.0);
        assert_eq!(rt.state.backdrop_job.still[1].borrow().shown.signature(), dark);
        assert_ne!(rt.state.backdrop_job.still[0].borrow().shown.signature(), dark, "light has its own");
    }

    /// A computer with a graphics card starts drawing without it. As the card takes over, there's a
    /// background on every frame, and it isn't faded in again.
    #[test]
    fn a_graphics_card_takes_over_without_a_blink() {
        let mut rt = window(RendererKind::Cpu, Settings::default());
        rt.set_system_reduced_motion(false);
        until(&mut rt, |rt| drawn(rt).0 > 0);
        // Long enough for the whole picture to be let go.
        for _ in 0..200 {
            rt.frame(1.0 / 60.0);
        }
        rt.set_renderer_kind(RendererKind::Gpu);
        until(&mut rt, |rt| {
            let all = rt.elements();
            let seen = |key: &str| {
                all.iter()
                    .find(|e| !e.exiting && e.key.as_deref().is_some_and(|k| k.starts_with(key)))
                    .map(|e| e.opacity)
            };
            let there = seen("backdrop-still").or(seen("backdrop-picture-"));
            assert!(
                there.is_some_and(|opacity| opacity > 0.99),
                "{:?} {:?}",
                seen("backdrop-still"),
                seen("backdrop-picture-")
            );
            seen("backdrop-picture-").is_some()
        });
        rt.update(|_, tx| tx.request_poll());
        rt.frame(1.0 / 60.0);
        assert_eq!(drawn(&rt), (0, 0), "what isn't shown isn't kept");
    }

    #[test]
    fn a_graphics_card_or_something_that_moves_keeps_the_shader() {
        let plain = Settings::default;
        for (kind, settings) in [
            (RendererKind::Gpu, plain()),
            (RendererKind::Cpu, Settings { motion: Motion::Mist, ..plain() }),
            (RendererKind::Cpu, Settings { pointer: Pointer::Spotlight, ..plain() }),
            (RendererKind::Cpu, Settings { ripple: true, ..plain() }),
        ] {
            let rt = window(kind, settings.clone());
            assert!(has(&rt, "backdrop-picture") && !has(&rt, "backdrop-still"), "{kind:?} {settings:?}");
        }
        // No shader, so nothing to draw ahead of time.
        let rt = window(RendererKind::Cpu, Settings { effect: Effect::Stipple, ..plain() });
        assert!(has(&rt, "backdrop-picture") && !has(&rt, "backdrop-still"));
    }

    #[test]
    fn dots_leave_the_heading_bare_and_the_shore_whole() {
        let picture = RgbaImage::from_pixel(200, 100, Rgba([200, 120, 40, 255]));
        let look = Look {
            stamp: 0,
            size: [1000.0, 760.0],
            scale: 1.0,
            dark: true,
            card: [0.1; 3],
            edge: 0.0,
            column: 0.6,
            dots: 2,
            pitch: 4.0,
            tint: 0.0,
            shadow: [0.0; 3],
            light: [1.0; 3],
            vignette: 0.0,
        };
        let out = draw(&look, &picture).unwrap();
        assert_eq!(out.dimensions(), (1000, 760));
        assert!((400..600).all(|x| out.get_pixel(x, 330).0 == solid([0.1; 3])), "bare card behind the heading");
        assert!((900..1000).all(|x| out.get_pixel(x, 750).0 == [200, 120, 40, 255]), "the picture itself at the foot");
        // Half under the card's colour, as Visibility asks.
        let quiet = draw(&Look { edge: 0.5, ..look.clone() }, &picture).unwrap();
        assert_eq!(quiet.get_pixel(950, 750).0, [113, 73, 33, 255]);
        // The same for a picture that's half clear all over.
        let half = draw(&look, &RgbaImage::from_pixel(200, 100, Rgba([200, 120, 40, 128]))).unwrap();
        let [r, g, b, a] = half.get_pixel(950, 750).0;
        assert!(r.abs_diff(113) < 3 && g.abs_diff(73) < 3 && b.abs_diff(33) < 3 && a == 255, "{r} {g} {b}");
        let clear = RgbaImage::from_pixel(200, 100, Rgba([0; 4]));
        let through = draw(&look, &clear).unwrap();
        assert!(through.pixels().all(|px| px.0 == solid([0.1; 3])), "the card shows where a picture is clear");
    }
}
