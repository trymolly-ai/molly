//! Light to dark and back as one move: the new theme opens out of the control that chose it until
//! it fills the window.
//!
//! The window as it was is kept as one picture and laid over the new theme, which is already
//! there, whole and still. The graphics chip then cuts a growing hole in the picture
//! (`theme_reveal.wgsl`). A frame moves one number: nothing is laid out, rebuilt or redrawn on the
//! CPU while it runs, and the picture is dropped the moment the hole has covered the window.
use std::cell::Cell;
use std::time::Duration;

use rune::{Color, El, ElementShader, Live, Pixels, ShaderSpec, Tx, el};

use crate::state::{ColorMode, Molly};

/// From the first frame that moves to the one that covers the window.
const SECONDS: f64 = 0.46;
/// How sharply it gathers speed: the hole leaves the tile gently and is quickest at the edges.
const GATHER: f64 = 4.0;
/// A frame that came late moves the hole no further than this, so a hitch is a pause, not a jump.
const LONGEST_STEP: f64 = 1.0 / 30.0;
/// Past this the theme just switches: a choice never waits on its animation.
const PATIENCE: Duration = Duration::from_millis(250);
const CLOCK: rune::WakeKey = rune::WakeKey::new(0x6d6f_6c6c_7974_6872);

/// What the last build knew that a press or a poll can't ask for.
#[derive(Clone, Copy)]
pub struct Seen {
    pub system_dark: bool,
    /// Reduce motion, or no graphics chip to cut the picture with.
    pub still: bool,
    /// The window's solid ground. It backs the picture, since glass can only show one theme.
    pub ground: Color,
    pub zoom: f32,
}

/// The control the new theme opens out of: its key, and its corner radius.
#[derive(Clone, Copy)]
pub struct Origin {
    pub key: &'static str,
    pub radius: f32,
}

#[derive(Clone, Copy)]
struct Choice {
    mode: ColorMode,
    from: Origin,
    /// The menu it was chosen in goes with the old theme.
    closes_overlay: bool,
}

/// A choice waiting for the picture of the window as it is.
struct Taking {
    ticket: u64,
    since: f64,
    choice: Choice,
    origin: Option<[f32; 4]>,
    window: Option<[f32; 4]>,
}

/// The old theme, still covering the window outside the hole.
struct Showing {
    picture: Pixels,
    ground: Color,
    /// The control's rect as shares of the window, and its radius as a share of the width.
    origin: [f32; 4],
    radius: f32,
    /// The mode it came from, for the one frame the picker still names it.
    named: Option<ColorMode>,
    progress: f64,
    last: f64,
}

pub struct ThemeReveal {
    pub seen: Cell<Option<Seen>>,
    asked: Option<Choice>,
    taking: Option<Taking>,
    showing: Option<Showing>,
    front: Live<f32>,
    ticket: u64,
    /// The app's poll has run, so there is something to move the hole.
    driven: bool,
}

impl Default for ThemeReveal {
    fn default() -> Self {
        ThemeReveal {
            seen: Cell::new(None),
            asked: None,
            taking: None,
            showing: None,
            front: Live::new(0.0),
            ticket: 0,
            driven: false,
        }
    }
}

impl ThemeReveal {
    /// The old theme over the new one, while the hole grows. It takes no clicks.
    pub fn layer(&self) -> Option<El> {
        let showing = self.showing.as_ref()?;
        let shader = ElementShader::new(SPEC.with(Clone::clone))
            .with_clock()
            .uniform_vec4(showing.origin)
            .uniform_f32(showing.radius)
            .live_f32(&self.front);
        Some(
            el().key("theme-reveal")
                .pin(Some(0.0), Some(0.0), Some(0.0), Some(0.0))
                .a11y_hidden()
                .fill(showing.ground)
                .child(el().pin(Some(0.0), Some(0.0), Some(0.0), Some(0.0)).pixels(&showing.picture))
                .shader(shader),
        )
    }
}

impl Molly {
    /// Switches the color mode. When light and dark change places the next poll does it, so the new
    /// theme can open out of `from`; when they don't, there is nothing to open and it switches here.
    pub fn reveal_color_mode(&mut self, mode: ColorMode, from: Origin, closes_overlay: bool) {
        let reveal = &mut self.theme_reveal;
        if reveal.asked.or(reveal.taking.as_ref().map(|t| t.choice)).is_some_and(|c| c.mode == mode) {
            return;
        }
        (reveal.asked, reveal.taking) = (None, None);
        let choice = Choice { mode, from, closes_overlay };
        match reveal.seen.get() {
            Some(seen)
                if reveal.driven && self.is_dark(seen.system_dark) != self.mode_is_dark(mode, seen.system_dark) =>
            {
                self.theme_reveal.asked = Some(choice);
            }
            _ => self.apply_color_mode(choice),
        }
    }

    /// The mode the picker names: the one chosen, once the new theme is on its way.
    pub fn named_color_mode(&self) -> ColorMode {
        self.theme_reveal.showing.as_ref().and_then(|s| s.named).unwrap_or(self.settings.color_mode)
    }

    fn apply_color_mode(&mut self, choice: Choice) {
        self.set_color_mode(choice.mode);
        if choice.closes_overlay {
            self.overlay = None;
        }
    }

    /// The picture arrived (or never will): switch under it, all at once.
    fn land_color_mode(&mut self, ticket: u64, picture: Option<Pixels>, tx: &mut Tx) {
        let Some(taken) = self.theme_reveal.taking.take_if(|t| t.ticket == ticket) else { return };
        let was = self.settings.color_mode;
        self.apply_color_mode(taken.choice);
        tx.instant();
        let seen = self.theme_reveal.seen.get();
        let placed = picture.zip(seen).zip(taken.origin.zip(taken.window).filter(|(_, w)| w[2] > 0.0 && w[3] > 0.0));
        self.theme_reveal.front.set(0.0);
        self.theme_reveal.showing = placed.map(|((picture, seen), ([x, y, w, h], [wx, wy, ww, wh]))| Showing {
            picture,
            ground: seen.ground,
            origin: [(x - wx) / ww, (y - wy) / wh, (x - wx + w) / ww, (y - wy + h) / wh],
            radius: taken.choice.from.radius * seen.zoom / ww,
            named: Some(was),
            progress: 0.0,
            last: f64::INFINITY,
        });
    }

    /// Tests have no window to copy a frame from: hands over a plain picture once the positions are in.
    #[cfg(test)]
    pub fn land_test_picture(&mut self, tx: &mut Tx) {
        let ready =
            self.theme_reveal.taking.as_ref().filter(|t| t.origin.is_some() && t.window.is_some()).map(|t| t.ticket);
        if let Some(ticket) = ready {
            self.land_color_mode(ticket, Some(Pixels::from_rgba(1, 1, vec![0, 0, 0, 255])), tx);
        }
    }

    /// Run on every poll: takes the picture a choice asked for, then moves the hole. `true` when
    /// the view must build again, which is when the hole starts and when the picture goes.
    pub fn tick_theme_reveal(&mut self, t: f64, tx: &mut Tx) -> bool {
        // A chat in its own window has no picker, and its theme just switches.
        if tx.window_key().is_some_and(|key| self.detached.contains_key(key)) {
            return false;
        }
        let reveal = &mut self.theme_reveal;
        reveal.driven = true;
        if let Some(choice) = reveal.asked.take() {
            if reveal.seen.get().is_none_or(|seen| seen.still) {
                // Everything in one frame: left alone, the sidebar would fade after the page.
                self.apply_color_mode(choice);
                tx.instant();
                return true;
            }
            reveal.ticket += 1;
            let ticket = reveal.ticket;
            reveal.taking = Some(Taking { ticket, since: t, choice, origin: None, window: None });
            let taking = move |s: &mut Molly, f: fn(&mut Taking, Option<[f32; 4]>), rect| {
                if let Some(taking) = s.theme_reveal.taking.as_mut().filter(|t| t.ticket == ticket) {
                    f(taking, rect);
                }
            };
            tx.read_layout(choice.from.key, move |s: &mut Molly, rect, _| taking(s, |t, rect| t.origin = rect, rect));
            tx.read_layout(crate::shell::ROOT, move |s: &mut Molly, rect, _| {
                taking(s, |t, rect| t.window = rect, rect)
            });
            // The frame the window shows anyway, copied: drawing the window again for its picture
            // would start a second renderer the first time, and hold the click for half a second.
            tx.capture_frame(move |s: &mut Molly, frame, tx| {
                let picture = frame.ok().map(|f| Pixels::from_shared(f.width, f.height, f.rgba));
                s.land_color_mode(ticket, picture, tx);
            });
            tx.wake_after_key(CLOCK, PATIENCE);
        }
        if let Some(late) =
            self.theme_reveal.taking.as_ref().filter(|k| t - k.since >= PATIENCE.as_secs_f64()).map(|k| k.ticket)
        {
            self.land_color_mode(late, None, tx);
            return true;
        }
        let Some(showing) = &mut self.theme_reveal.showing else { return false };
        // Two frames build the view while everything holds still: one switches the theme, the next
        // starts the picker's name on its way. Then the hole grows, and nothing builds until it's done.
        if showing.last == f64::INFINITY {
            showing.last = t;
            tx.wake_after_key(CLOCK, Duration::ZERO);
            return false;
        }
        if t <= showing.last {
            return false;
        }
        if showing.named.take().is_some() {
            showing.last = t;
            tx.wake_after_key(CLOCK, Duration::ZERO);
            tx.animated();
            return true;
        }
        showing.progress += (t - showing.last).min(LONGEST_STEP) / SECONDS;
        showing.last = t;
        if showing.progress >= 1.0 {
            self.theme_reveal.showing = None;
            tx.cancel_wake(CLOCK);
            return true;
        }
        self.theme_reveal.front.set(front(showing.progress));
        // The shader asks for every frame the display has; this only covers a window that is
        // hidden halfway, so the picture isn't kept until it's shown again.
        tx.wake_after_key(CLOCK, Duration::from_millis(100));
        false
    }
}

/// How far the hole has grown at `progress`: 0 is the control itself, 1 the furthest corner.
fn front(progress: f64) -> f32 {
    ((GATHER * progress.clamp(0.0, 1.0)).exp_m1() / GATHER.exp_m1()) as f32
}

thread_local! {
    static SPEC: ShaderSpec = ShaderSpec::new(include_str!("theme_reveal.wgsl"));
}

#[cfg(test)]
mod tests {
    use super::front;

    #[test]
    fn the_hole_starts_on_the_control_only_grows_and_ends_past_the_window() {
        assert_eq!(front(0.0), 0.0);
        assert!((front(1.0) - 1.0).abs() < 1e-6);
        let steps: Vec<f32> = (0..=56).map(|i| front(f64::from(i) / 56.0)).collect();
        assert!(steps.windows(2).all(|w| w[1] > w[0]));
    }
}
