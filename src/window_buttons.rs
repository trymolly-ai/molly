//! The macOS window buttons (close, minimise, zoom): shown or not, and what takes their place.
//!
//! One thing moves: the first item of the window's top line, on the spring the chat card glides
//! on. Each button is only as opaque as the room that item leaves it, so nothing is ever drawn
//! over a button, a change of mind turns both back, and full screen, where macOS takes the
//! buttons away, is the same move.
use std::cell::{Cell, RefCell};
use std::collections::BTreeMap;
use std::time::Duration;

use rune::{Chrome, Cx, El, KeyEvent, Live, Titlebar, Tx, el};

use crate::state::Molly;
use crate::theme;

/// Only macOS draws its buttons over the app, so only there can they go.
pub const AVAILABLE: bool = cfg!(target_os = "macos");

/// Content under the buttons.
pub const CHROME: Chrome =
    Chrome { full_size_content: true, traffic_lights: Some(corner(1.0, 1.0)), drag_regions: true };

/// The gap a button keeps from what slides towards it. With less than this it isn't drawn.
const CLEAR: f32 = 6.0;
const MAIN: &str = "main";
const LANDING: rune::WakeKey = rune::WakeKey::new(0x6d6f_6c6c_7962_7574);
/// How often a slide is checked for its end, and the longest one is waited for.
const LOOK: Duration = Duration::from_millis(50);
const LONGEST: f64 = 1.0;

/// Where the first button is in a window whose view is zoomed by `zoom`, in window points: over
/// the sidebar's icons, its middle on the header line's. macOS has one size for its buttons, so
/// they move with the Interface size and don't grow. On whole device pixels, `scale` to a point.
const fn corner(zoom: f32, scale: f32) -> (f32, f32) {
    const EDGE: f32 = crate::sidebar::SIDE_PAD_L + theme::GUTTER + theme::MARK_INSET;
    const MIDDLE: f32 = theme::GUTTER + theme::PANE_HEADER_H / 2.0;
    ((EDGE * zoom * scale).round() / scale, ((MIDDLE * zoom - Chrome::TRAFFIC_LIGHT / 2.0) * scale).round() / scale)
}

/// The titlebar of a window zoomed by `zoom`, its first button at `at`. While `buttons` is off
/// Rune keeps them hidden through every resize, theme change and new title, and the window still
/// drags, closes and zooms.
const fn titlebar_at(buttons: bool, zoom: f32, at: (f32, f32)) -> Titlebar {
    Titlebar::new((theme::PANE_HEADER_H + theme::GUTTER) * zoom).traffic_lights(at.0, at.1).controls(buttons)
}

/// A new window's titlebar, until its first build says exactly.
#[cfg(target_os = "macos")]
pub const fn titlebar(buttons: bool, zoom: f32) -> Titlebar {
    titlebar_at(buttons, zoom, corner(zoom, 1.0))
}

/// The three buttons with the first at `at`, in window points.
fn places(at: (f32, f32)) -> [[f32; 4]; 3] {
    Chrome { traffic_lights: Some(at), ..CHROME }.traffic_light_rects().unwrap_or_default()
}

/// How far from the window's left edge the buttons reach, in the view's points.
pub fn reach(zoom: f32) -> f32 {
    // Only macOS's are on this side, so only they move with the zoom.
    let zoom = if AVAILABLE { zoom } else { 1.0 };
    let [.., [x, _, w, _]] = places(corner(zoom, 1.0));
    (x + w) / zoom
}

/// Each button's opacity while the top line's first item is drawn at `edge`, given that it
/// starts at `room` with all three there. The nearest goes first and comes back last.
fn opacity(at: (f32, f32), edge: f32, room: f32) -> [f32; 3] {
    places(at).map(|[x, _, w, _]| {
        let covered = x + w + CLEAR;
        ((edge - covered) / (room - covered).max(1.0)).clamp(0.0, 1.0)
    })
}

/// A window's top line: where its first item starts, and where each frame has drawn it.
pub struct Lead {
    pub start: f32,
    /// The window has room for the wordmark there.
    pub named: bool,
    pub drawn: Live<[f32; 4]>,
}

/// One window's buttons and top line, as its last build and its last frame left them.
struct Line {
    start: f32,
    room: f32,
    /// The buttons' place is taken, by choice or by full screen.
    away: bool,
    full_screen: bool,
    /// Full screen as the last build found it. The line follows from the next poll, which can
    /// ask for a slide.
    found_full_screen: bool,
    /// macOS has the buttons in the bar that comes down from the top of a full screen.
    in_bar: bool,
    /// The buttons have faded and the slide has landed: Rune keeps them hidden from here.
    gone: bool,
    zoom: f32,
    /// The Interface size it was built at, `None` for macOS's own text size.
    size: Option<u16>,
    /// The first button's corner, in window points.
    at: (f32, f32),
    drawn: Live<[f32; 4]>,
    /// Where the last frame drew the first item, and where the next one will have it at most.
    last: f32,
    ahead: f32,
    /// When the slide began; none until a poll has seen it.
    since: Option<f64>,
    shown: [Live<f32>; 3],
    /// What the window's own buttons were last told.
    told: Option<[f32; 3]>,
}

impl Line {
    fn new(start: f32, room: f32, zoom: f32, at: (f32, f32), gone: bool, full_screen: bool) -> Self {
        Line {
            start,
            room,
            zoom,
            at,
            gone,
            full_screen,
            found_full_screen: full_screen,
            in_bar: full_screen,
            away: gone || full_screen,
            since: None,
            drawn: Live::new([start, 0.0, 0.0, 0.0]),
            last: start * zoom,
            ahead: start * zoom,
            shown: opacity(at, start * zoom, room * zoom).map(Live::new),
            size: None,
            told: None,
        }
    }

    /// The line is where it's going, with nothing to glide.
    fn place(&mut self) {
        self.drawn.set([self.start, 0.0, 0.0, 0.0]);
        (self.last, self.ahead) = (self.start * self.zoom, self.start * self.zoom);
        for (live, opacity) in self.shown.iter().zip(opacity(self.at, self.ahead, self.room * self.zoom)) {
            live.set(opacity);
        }
    }

    fn landed(&self) -> bool {
        (self.drawn.get()[0] - self.start).abs() < 0.5
    }

    /// How opaque each button is now, over the app. A frame behind is a frame too late when
    /// something is coming at them, so on the way in they fade for where it will be next.
    fn buttons(&mut self) -> [f32; 3] {
        if self.gone {
            return [0.0; 3];
        }
        // At rest it is where it was put, not at the pixel that was rounded to: a button would stay
        // a shade short of whole.
        let edge = if self.landed() { self.start } else { self.drawn.get()[0] } * self.zoom;
        if edge != self.last {
            self.ahead = edge + (edge - self.last).min(0.0);
            self.last = edge;
        } else if self.landed() {
            self.ahead = edge;
        }
        opacity(self.at, self.ahead, self.room * self.zoom)
    }

    /// The same for the window's own buttons, which macOS also shows away from the app.
    fn native(&mut self) -> [f32; 3] {
        if self.in_bar && !self.gone { [1.0; 3] } else { self.buttons() }
    }

    /// Has the window's own buttons follow. At rest there is nothing to tell AppKit, so a frame of
    /// a window being resized costs it nothing.
    fn follow(&mut self, key: &str) {
        let now = self.native();
        // Rune shows all three at each of its own passes, so ones hidden part-way are told again.
        let rests = self.gone || now == [1.0; 3];
        if rests && self.told == Some(now) {
            return;
        }
        self.told = Some(now);
        native::show(key, now, self.at);
    }
}

/// Every window's top line, by window key.
#[derive(Default)]
pub struct WindowButtons {
    main: Cell<Option<Top>>,
    lines: RefCell<BTreeMap<String, Line>>,
}

/// The main window's top line, for what sits beside it.
#[derive(Clone, Copy)]
pub struct Top {
    pub start: f32,
    pub named: bool,
    pub zoom: f32,
}

impl WindowButtons {
    /// The main window's top line as last built.
    pub fn main(&self) -> Option<Top> {
        self.main.get()
    }

    /// The zoom the main window was last built at.
    pub fn zoom(&self) -> f32 {
        self.main.get().map_or(1.0, |top| top.zoom)
    }

    /// A closed window's line. The next one under its key starts in place.
    pub fn forget(&self, window: &str) {
        self.lines.borrow_mut().remove(window);
    }
}

impl Molly {
    /// Whether windows show their buttons: the setting, where there is one.
    pub fn shows_window_buttons(&self) -> bool {
        self.settings.window_buttons || !AVAILABLE
    }

    pub fn toggle_window_buttons(&mut self) {
        self.settings.window_buttons = !self.settings.window_buttons;
    }
}

/// Places this window's buttons and top line for the build: the line at `room`, past the buttons,
/// or at `place`, where they were. The caller glides its first item there and has it write where
/// it's drawn. `named` is whether that item is the wordmark.
pub fn lead(s: &Molly, cx: &mut Cx<Molly>, zoom: f32, room: f32, place: f32, named: bool) -> Lead {
    let shows = s.shows_window_buttons();
    let full_screen = AVAILABLE && cx.is_full_screen();
    let start = |full_screen| if !shows || full_screen { place } else { room };
    let key = cx.window_key().unwrap_or(MAIN).to_owned();
    let main = key == MAIN;
    let at = corner(zoom, cx.env().scale / zoom);
    let mut lines = s.window_buttons.lines.borrow_mut();
    let line = lines.entry(key).or_insert_with(|| Line::new(start(full_screen), room, zoom, at, !shows, full_screen));
    line.found_full_screen = full_screen;
    line.away = !shows || line.full_screen;
    let start = start(line.full_screen);
    if main {
        s.window_buttons.main.set(Some(Top { start, named, zoom }));
    }
    let (moves, resizes) = (line.start != start, line.zoom != zoom);
    (line.start, line.room, line.zoom, line.at) = (start, room, zoom, at);
    if moves || resizes {
        line.since = None;
    }
    // No slide to follow: the buttons change in the same frame as the line.
    line.size = s.settings.interface_scale;
    if resizes || (moves && cx.is_reduced_motion()) {
        line.place();
    }
    line.gone &= !shows;
    if AVAILABLE {
        cx.set_titlebar(titlebar_at(!line.gone, zoom, at));
    }
    Lead { start, named, drawn: line.drawn.clone() }
}

/// Run on every poll of every window. `true` when the view should build again: to follow full
/// screen, and once the buttons are out of sight for good, to have Rune keep them there.
pub fn poll(s: &mut Molly, t: f64, tx: &mut Tx) -> bool {
    let shows = s.shows_window_buttons();
    let key = tx.window_key().unwrap_or(MAIN).to_owned();
    let mut lines = s.window_buttons.lines.borrow_mut();
    let Some(line) = lines.get_mut(&key) else { return false };
    // A new Interface size is one step: nothing glides in from where the old one had it, and a
    // chat scrolled up stays there.
    if line.size != s.settings.interface_scale {
        tx.settle_keep_scroll();
    }
    if !AVAILABLE {
        return false;
    }
    let turned = line.full_screen != line.found_full_screen;
    line.full_screen = line.found_full_screen;
    line.in_bar &= line.full_screen;
    if turned {
        line.since = None;
    }
    // The press was in another window, or macOS did it. Rune lands what a window's own input
    // didn't cause, unless it's asked to move.
    if line.away != (!shows || line.full_screen) {
        tx.animated();
    }
    // The setting is ahead of the view until the next build. In full screen the buttons wait
    // out macOS's own move before they show in its bar.
    let sliding = !line.landed() || (!shows && !line.away) || line.in_bar != line.full_screen;
    // The next slide gets its own time: on this one's, it would be over before it began.
    if !sliding {
        line.since = None;
    }
    let waits = sliding && t - *line.since.get_or_insert(t) < LONGEST;
    let settled = !waits && !shows && !line.gone;
    if waits {
        tx.wake_after_key(LANDING, LOOK);
    } else {
        line.in_bar = line.full_screen;
    }
    line.gone |= settled;
    let buttons = line.buttons();
    for (live, opacity) in line.shown.iter().zip(buttons) {
        live.set(opacity);
    }
    line.follow(&key);
    turned || settled
}

/// ⌃⌘F, macOS's own key for full screen: the way in and out with the green button hidden. Where
/// macOS lists it in a menu, the menu takes the key first.
pub fn full_screen_key(ev: &KeyEvent, tx: &mut Tx) -> bool {
    let pressed = AVAILABLE && ev.is_command('f') && ev.mods.ctrl && !ev.mods.shift && !ev.mods.alt;
    if pressed {
        tx.toggle_full_screen();
    }
    pressed
}

/// Run after each frame a window draws: the real buttons follow it.
pub fn drawn(rt: &rune::Runtime<Molly>) {
    if !AVAILABLE {
        return;
    }
    let key = rt.window_key().unwrap_or(MAIN);
    if let Some(line) = rt.state.window_buttons.lines.borrow_mut().get_mut(key) {
        line.follow(key);
    }
}

/// What the window's root carries for its buttons, over everything else: nothing to see, except
/// in pictures of Molly. Those have no window, so stand-ins are drawn where macOS puts the buttons.
pub fn layer(s: &Molly, cx: &Cx<Molly>) -> Vec<El> {
    if !AVAILABLE {
        return Vec::new();
    }
    // Full screen changes the view and nothing else, so its arrival is what wakes the poll.
    let watch = el()
        .key(if cx.is_full_screen() { "window-full-screen" } else { "window-on-desktop" })
        .pin(Some(0.0), Some(0.0), None, None)
        .size(0.0, 0.0)
        .a11y_hidden()
        .on_mount(|s: &mut Molly, tx| {
            tx.live_only();
            let lines = s.window_buttons.lines.borrow();
            if lines.get(tx.window_key().unwrap_or(MAIN)).is_some_and(|line| line.found_full_screen != line.full_screen)
            {
                tx.wake_after_key(LANDING, Duration::ZERO);
            }
        });
    let lines = s.window_buttons.lines.borrow();
    let line = lines.get(cx.window_key().unwrap_or(MAIN)).filter(|_| cfg!(test) || rune::is_headless());
    std::iter::once(watch).chain(line.into_iter().flat_map(stand_ins)).collect()
}

fn stand_ins(line: &Line) -> impl Iterator<Item = El> {
    places(line.at).into_iter().zip(theme::window_lights()).zip(&line.shown).zip(["close", "minimise", "zoom"]).map(
        |((([x, y, w, h], color), shown), name)| {
            let [x, y, w, h] = [x, y, w, h].map(|v| v / line.zoom);
            el().key(format!("window-button-{name}"))
                .a11y_hidden()
                .pin(Some(x), Some(y), None, None)
                .size(w, h)
                .radius(w / 2.0)
                .fill(color)
                .live_opacity(shown)
        },
    )
}

#[cfg(not(target_os = "macos"))]
mod native {
    pub fn show(_: &str, _: [f32; 3], _: (f32, f32)) {}
}

#[cfg(target_os = "macos")]
pub use native::attach;

/// AppKit's own buttons, reached through the window that Rune made.
#[cfg(target_os = "macos")]
mod native {
    use std::cell::RefCell;
    use std::collections::BTreeMap;

    use objc2::MainThreadMarker;
    use objc2_app_kit::{NSView, NSWindow, NSWindowButton, NSWindowStyleMask};
    use rune::WindowHandle;
    use rune::raw_window_handle::RawWindowHandle;

    /// A button never fades further than this. At zero AppKit takes it for gone, and ⌘W and ⌘M
    /// stop working with it; hidden, or this faint, they don't.
    const FAINT: f32 = 0.01;

    thread_local! {
        /// Every open window. Only the main thread makes one or draws in it.
        static WINDOWS: RefCell<BTreeMap<String, WindowHandle>> = const { RefCell::new(BTreeMap::new()) };
    }

    /// A native window was made, or made again after it was closed.
    pub fn attach(window: &WindowHandle) {
        WINDOWS.with(|all| all.borrow_mut().insert(window.key().to_owned(), window.clone()));
    }

    /// Fades the three buttons of window `key`, the first at `at`. One with no opacity left is
    /// hidden, so it takes no clicks either.
    pub fn show(key: &str, opacity: [f32; 3], at: (f32, f32)) {
        let window = WINDOWS.with(|all| all.borrow().get(key).cloned());
        if let (Some(window), Some(_)) = (window, MainThreadMarker::new()) {
            // A window that has just closed has nothing left to fade.
            let _ = window.with_raw_handle(|raw| {
                let RawWindowHandle::AppKit(raw) = raw.as_raw() else { return };
                // SAFETY: the window's live content view, borrowed for this call on the main thread.
                let view: &NSView = unsafe { raw.ns_view.cast().as_ref() };
                if let Some(window) = view.window() {
                    fade(&window, opacity, at);
                }
            });
        }
    }

    fn fade(window: &NSWindow, opacity: [f32; 3], (x, y): (f32, f32)) {
        let all = [NSWindowButton::CloseButton, NSWindowButton::MiniaturizeButton, NSWindowButton::ZoomButton];
        let buttons: Vec<_> = all.into_iter().filter_map(|button| window.standardWindowButton(button)).collect();
        let mut changed = false;
        for (button, opacity) in buttons.iter().zip(opacity) {
            let (alpha, hidden) = (f64::from(opacity.max(FAINT)), opacity == 0.0);
            // Faint before it shows, so it never appears at full strength for a frame.
            if button.alphaValue() != alpha {
                button.setAlphaValue(alpha);
                changed = true;
            }
            if button.isHidden() != hidden {
                button.setHidden(hidden);
                changed = true;
            }
        }
        // In full screen they are macOS's to place.
        if !changed || window.styleMask().contains(NSWindowStyleMask::FullScreen) {
            return;
        }
        // A change to any of them makes AppKit lay the titlebar out its own way, with the buttons in
        // its corner, until Rune's next pass over it. Their place is worked out as Rune does, not
        // read back: what is there may be AppKit's, or from before the window changed its height.
        // SAFETY: AppKit's own live views, on the main thread.
        let Some(bar) = buttons.first().and_then(|button| unsafe { button.superview()?.superview() }) else { return };
        let mut frame = bar.frame();
        frame.size.height = buttons[0].frame().size.height + 2.0 * f64::from(y);
        frame.origin.y = window.frame().size.height - frame.size.height;
        if bar.frame() != frame {
            bar.setFrame(frame);
        }
        // Older systems have them closer together.
        let pitch = buttons.get(1).map_or(0.0, |next| (next.frame().origin.x - buttons[0].frame().origin.x).abs());
        for (nth, button) in buttons.iter().enumerate() {
            let mut frame = button.frame();
            (frame.origin.x, frame.origin.y) = (f64::from(x) + nth as f64 * pitch, f64::from(y));
            if button.frame() != frame {
                button.setFrame(frame);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use rune::{Env, Runtime};

    use super::*;
    use crate::thread::Thread;

    #[test]
    fn saves_from_before_the_setting_keep_the_buttons() {
        let old: crate::state::SettingsState = serde_json::from_str("{}").unwrap();
        assert!(old.window_buttons);
        let mut chosen = old;
        chosen.window_buttons = false;
        let saved = serde_json::to_string(&chosen).unwrap();
        assert!(!serde_json::from_str::<crate::state::SettingsState>(&saved).unwrap().window_buttons);
    }

    #[test]
    fn a_button_only_shows_with_its_place_clear() {
        for zoom in [1.0, 1.25, 1.5, 2.0] {
            let at = corner(zoom, 1.0);
            let room = (reach(zoom) + 14.0) * zoom;
            assert_eq!(opacity(at, room, room), [1.0; 3], "all three at rest, at {zoom}");
            for edge in 0..=room as i32 {
                let seen = opacity(at, edge as f32, room);
                for ([x, _, w, _], opacity) in places(at).into_iter().zip(seen) {
                    assert!(
                        opacity == 0.0 || edge as f32 >= x + w + CLEAR,
                        "a button under the line at {edge}, at {zoom}"
                    );
                }
                assert!(seen[0] >= seen[1] && seen[1] >= seen[2], "the nearest goes first: {seen:?}");
            }
        }
        assert_eq!(opacity(corner(1.0, 1.0), 19.0, 94.0), [0.0; 3]);
    }

    fn rect(rt: &Runtime<Molly>, key: &str) -> [f32; 4] {
        rt.elements()
            .into_iter()
            .find(|e| e.key.as_deref() == Some(key) && !e.exiting)
            .unwrap_or_else(|| panic!("{key} is drawn"))
            .rect
    }

    /// macOS's own text size isn't always a round one.
    #[test]
    fn the_buttons_stay_on_whole_pixels() {
        assert_eq!(corner(1.0, 2.0), (20.0, 25.0));
        for (zoom, scale) in [(1.176, 1.0), (1.176, 2.0), (1.353, 2.0), (1.823, 2.0)] {
            let (x, y) = corner(zoom, scale);
            assert_eq!(((x * scale).fract(), (y * scale).fract()), (0.0, 0.0), "at {zoom}");
            assert!((y + 7.0 - 32.0 * zoom).abs() <= 0.5 / scale + 0.001, "on the line at {zoom}: {y}");
        }
    }

    /// A chat with a title, in a window `size` points big.
    fn window(size: (f32, f32), buttons: bool) -> Runtime<Molly> {
        window_at(100, size, buttons)
    }

    /// The same at an Interface size.
    fn window_at(scale: u16, size: (f32, f32), buttons: bool) -> Runtime<Molly> {
        let mut s = crate::tests::hermetic();
        s.settings.interface_scale = Some(scale);
        s.threads.push(Thread::new(1, "Tidy the shell".into(), None));
        s.active_thread = Some(1);
        s.settings.window_buttons = buttons;
        let mut rt = Runtime::new(s, crate::shell::view, size, Env::new(false, 1.0));
        rt.set_window_key(Some(MAIN));
        rt.frame(0.0);
        rt
    }

    /// One frame as the app runs it: the poll, then the drawing.
    #[cfg(target_os = "macos")]
    fn frame(rt: &mut Runtime<Molly>, n: usize) {
        rt.update(move |s, tx| {
            poll(s, n as f64 / 60.0, tx);
        });
        rt.frame(1.0 / 60.0);
    }

    #[cfg(target_os = "macos")]
    fn settle(rt: &mut Runtime<Molly>) {
        for n in 0..90 {
            frame(rt, n);
        }
    }

    /// Settles, and says how many frames drew `key` between its two places.
    #[cfg(target_os = "macos")]
    fn glides(rt: &mut Runtime<Molly>, key: &str) -> usize {
        let from = rect(rt, key)[0];
        let seen: Vec<f32> = (0..90)
            .map(|n| {
                frame(rt, n);
                rect(rt, key)[0]
            })
            .collect();
        let to = seen[seen.len() - 1];
        seen.iter().filter(|x| (*x - from).abs() > 1.0 && (*x - to).abs() > 1.0).count()
    }

    #[cfg(target_os = "macos")]
    fn shown(rt: &Runtime<Molly>) -> [f32; 3] {
        rt.state.window_buttons.lines.borrow()[MAIN].shown.each_ref().map(Live::get)
    }

    /// `key`'s rect in window points, as the buttons' places are.
    #[cfg(target_os = "macos")]
    fn on_screen(rt: &Runtime<Molly>, key: &str) -> [f32; 4] {
        rect(rt, key).map(|v| v * rt.zoom())
    }

    /// The same place, give or take the pixel a layout rounds to.
    #[cfg(target_os = "macos")]
    fn same(a: f32, b: f32) -> bool {
        (a - b).abs() < 0.6
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn every_interface_size_keeps_the_buttons_on_the_line() {
        for (scale, closed) in [100, 125, 150, 200].into_iter().flat_map(|scale| [(scale, false), (scale, true)]) {
            let mut rt = window_at(scale, (1240.0, 780.0), true);
            if closed {
                rt.update(|s, _| s.sidebar.toggle());
            }
            settle(&mut rt);
            let zoom = f32::from(scale) / 100.0;
            let middle = |[_, y, _, h]: [f32; 4]| y + h / 2.0;
            let [close, .., last] =
                ["close", "minimise", "zoom"].map(|name| on_screen(&rt, &format!("window-button-{name}")));
            assert!(
                same(close[0], 20.0 * zoom) && same(close[2], 14.0) && same(close[3], 14.0),
                "their own size, on the content edge at {scale}%: {close:?}"
            );
            for key in ["sidebar-wordmark", "sidebar-toggle", "thread-menu-trigger"] {
                assert!(same(middle(on_screen(&rt, key)), middle(close)), "{key} is on their line at {scale}%");
            }
            let gap = on_screen(&rt, "sidebar-wordmark")[0] - (last[0] + last[2]);
            assert!(same(gap, 14.0 * zoom), "the gap after them at {scale}%: {gap}");
            let toggle = on_screen(&rt, "sidebar-toggle");
            assert!(
                on_screen(&rt, "thread-menu-trigger")[0] >= toggle[0] + toggle[2],
                "the title clears the line at {scale}%"
            );
        }
    }

    /// The buttons take less of the line in a larger size, so the wordmark stays a little longer.
    #[cfg(target_os = "macos")]
    #[test]
    fn the_wordmark_leaves_when_the_line_is_full() {
        for (scale, least) in [(100, 380.0), (125, 368.0), (150, 360.0), (200, 350.0)] {
            let zoom = f32::from(scale) / 100.0;
            for (width, buttons) in
                [(least + 1.0, true), (least - 1.0, true), (least + 1.0, false), (least - 1.0, false)]
            {
                let rt = window_at(scale, (width * zoom, 480.0 * zoom), buttons);
                assert_eq!(
                    rt.find("sidebar-wordmark").is_some(),
                    width > least,
                    "{width} points at {scale}%, buttons {buttons}"
                );
            }
        }
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn a_new_interface_size_is_one_step() {
        let mut rt = window((1240.0, 780.0), true);
        settle(&mut rt);
        let keys = ["sidebar-wordmark", "thread-menu-trigger", "main-sheet", "window-button-close"];
        for scale in [150, 200, 125, 100] {
            // The press and the poll share a frame in the app.
            rt.update(move |s, tx| {
                s.settings.interface_scale = Some(scale);
                poll(s, 2.0, tx);
            });
            rt.frame(1.0 / 60.0);
            let first = keys.map(|key| on_screen(&rt, key));
            assert!(same(first[3][0], 0.2 * f32::from(scale)), "the buttons are there at once at {scale}%");
            assert_eq!(shown(&rt), [1.0; 3]);
            settle(&mut rt);
            for (key, first) in keys.into_iter().zip(first) {
                assert!(
                    same(on_screen(&rt, key)[0], first[0]) && same(on_screen(&rt, key)[1], first[1]),
                    "{key} doesn't move after it at {scale}%"
                );
            }
        }
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn hidden_buttons_come_back_where_the_new_size_has_them() {
        let mut rt = window((1240.0, 780.0), true);
        rt.update(|s, _| s.toggle_window_buttons());
        settle(&mut rt);
        rt.update(|s, _| s.settings.interface_scale = Some(150));
        settle(&mut rt);
        assert_eq!(shown(&rt), [0.0; 3]);
        assert_eq!(rect(&rt, "sidebar-wordmark")[0], crate::sidebar::SIDE_PAD_L + theme::GUTTER);
        rt.update(|s, _| s.toggle_window_buttons());
        settle(&mut rt);
        assert_eq!(shown(&rt), [1.0; 3]);
        let [x, y, ..] = on_screen(&rt, "window-button-close");
        assert!(same(x, 30.0) && same(y, 41.0), "{x}, {y}");
        assert_eq!(rect(&rt, "sidebar-wordmark")[0], 74.0);
    }

    /// A window at rest leaves AppKit alone, however often it draws.
    #[cfg(target_os = "macos")]
    #[test]
    fn buttons_at_rest_are_told_nothing_new() {
        let mut rt = window((1240.0, 780.0), true);
        settle(&mut rt);
        let told = |rt: &Runtime<Molly>| rt.state.window_buttons.lines.borrow()[MAIN].told;
        assert_eq!(told(&rt), Some([1.0; 3]));
        rt.update(|s, _| s.toggle_window_buttons());
        settle(&mut rt);
        assert_eq!(told(&rt), Some([0.0; 3]));
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn the_top_line_takes_the_buttons_place_and_gives_it_back() {
        for closed in [false, true] {
            let mut rt = window((1240.0, 780.0), true);
            if closed {
                rt.update(|s, _| s.sidebar.toggle());
            }
            settle(&mut rt);
            let title_key = "thread-menu-trigger";
            let line =
                |rt: &Runtime<Molly>| ["sidebar-wordmark", "sidebar-toggle", title_key].map(|key| rect(rt, key)[0]);
            let there = line(&rt);
            assert_eq!(there[0], 94.0);

            rt.update(|s, _| s.toggle_window_buttons());
            let mut last = there;
            let mut between = 0;
            for n in 0..90 {
                frame(&mut rt, n);
                let at = line(&rt);
                assert!((at[1] - at[0] - (there[1] - there[0])).abs() < 0.1, "the line slides as one: {at:?}");
                assert!(at[0] <= last[0] + 0.1, "and never backs up: {last:?} {at:?}");
                if closed {
                    assert!(at[2] - at[1] >= 28.0, "the title keeps clear of the toggle: {at:?}");
                }
                for ([x, _, w, _], opacity) in places(corner(1.0, 1.0)).into_iter().zip(shown(&rt)) {
                    assert!(opacity == 0.0 || at[0] >= x + w, "drawn over a button at {}: {opacity}", at[0]);
                }
                between += usize::from(at[0] < 93.0 && at[0] > 20.0);
                last = at;
            }
            assert!(between >= 3, "it slides, it doesn't jump");
            assert_eq!(last[0], crate::sidebar::SIDE_PAD_L + theme::GUTTER, "on the sidebar's content edge");
            assert_eq!(there[2] - last[2] > 1.0, closed, "the title moves only when it stood beside them");
            assert_eq!(shown(&rt), [0.0; 3]);
            assert!(rt.state.window_buttons.lines.borrow()[MAIN].gone, "Rune keeps them hidden from here");

            rt.update(|s, _| s.toggle_window_buttons());
            settle(&mut rt);
            assert_eq!(line(&rt), there, "everything is back where it was");
            assert_eq!(shown(&rt), [1.0; 3]);
        }
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn a_change_of_mind_turns_the_slide_around() {
        let mut rt = window((1240.0, 780.0), true);
        settle(&mut rt);
        rt.update(|s, _| s.toggle_window_buttons());
        for n in 0..5 {
            frame(&mut rt, n);
        }
        let half = rect(&rt, "sidebar-wordmark")[0];
        assert!(half > 20.0 && half < 93.0, "on its way: {half}");
        rt.update(|s, _| s.toggle_window_buttons());
        frame(&mut rt, 5);
        assert!((rect(&rt, "sidebar-wordmark")[0] - half).abs() < 15.0, "it turns where it is");
        settle(&mut rt);
        assert_eq!(rect(&rt, "sidebar-wordmark")[0], 94.0);
        assert_eq!(shown(&rt), [1.0; 3]);
    }

    /// Each slide has its own time: the clock runs on between them here, as it does in the app.
    #[cfg(target_os = "macos")]
    #[test]
    fn the_buttons_fade_every_time() {
        let mut rt = window((1240.0, 780.0), true);
        for turn in 0..4 {
            rt.update(|s, _| s.toggle_window_buttons());
            let fading = (turn * 180..(turn + 1) * 180)
                .filter(|n| {
                    frame(&mut rt, *n);
                    shown(&rt)[0] > 0.05 && shown(&rt)[0] < 0.95
                })
                .count();
            assert!(fading >= 3, "turn {turn}: seen part-way on {fading} frames");
        }
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn a_window_without_buttons_starts_in_place() {
        let mut rt = window((1240.0, 780.0), false);
        assert!(rt.state.window_buttons.lines.borrow()[MAIN].gone, "never shown, not even once");
        let first = rect(&rt, "sidebar-wordmark");
        for n in 0..10 {
            frame(&mut rt, n);
            assert_eq!(rect(&rt, "sidebar-wordmark"), first);
            assert_eq!(shown(&rt), [0.0; 3]);
        }
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn full_screen_is_the_same_move() {
        let mut rt = window((1240.0, 780.0), true);
        settle(&mut rt);
        rt.set_full_screen(true);
        assert!(glides(&mut rt, "sidebar-wordmark") >= 3, "it slides, it doesn't jump");
        assert_eq!(rect(&rt, "sidebar-wordmark")[0], crate::sidebar::SIDE_PAD_L + theme::GUTTER);
        assert_eq!(shown(&rt), [0.0; 3], "none over the app");
        let in_bar = |rt: &Runtime<Molly>| rt.state.window_buttons.lines.borrow_mut().get_mut(MAIN).unwrap().native();
        assert_eq!(in_bar(&rt), [1.0; 3], "the bar macOS brings down still has them");
        rt.update(|s, _| s.toggle_window_buttons());
        settle(&mut rt);
        assert_eq!(in_bar(&rt), [0.0; 3], "unless they're hidden");
        rt.update(|s, _| s.toggle_window_buttons());
        settle(&mut rt);
        assert_eq!(in_bar(&rt), [1.0; 3]);
        rt.set_full_screen(false);
        assert!(glides(&mut rt, "sidebar-wordmark") >= 3, "and back");
        assert_eq!(rect(&rt, "sidebar-wordmark")[0], 94.0);
        assert_eq!(shown(&rt), [1.0; 3]);
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn reduce_motion_places_the_line_at_once() {
        let mut rt = window((1240.0, 780.0), true);
        rt.set_system_reduced_motion(true);
        settle(&mut rt);
        rt.update(|s, _| s.toggle_window_buttons());
        frame(&mut rt, 0);
        assert_eq!(rect(&rt, "sidebar-wordmark")[0], crate::sidebar::SIDE_PAD_L + theme::GUTTER);
        frame(&mut rt, 1);
        assert_eq!(shown(&rt), [0.0; 3]);
    }

    /// Too narrow for the wordmark, the toggle is what lines up: its glyph, not its box.
    #[cfg(target_os = "macos")]
    #[test]
    fn the_toggle_alone_lines_its_glyph_up() {
        let mut rt = window((360.0, 480.0), false);
        settle(&mut rt);
        assert!(rt.find("sidebar-wordmark").is_none());
        let [x, _, w, _] = rect(&rt, "sidebar-toggle");
        assert_eq!(x + (w - theme::ICON_TOOL) / 2.0, crate::sidebar::SIDE_PAD_L + theme::GUTTER);
        assert!(rect(&rt, "thread-menu-trigger")[0] >= x + w, "the title starts past it");
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn a_chat_window_gives_its_title_the_room() {
        let mut s = crate::tests::hermetic();
        s.threads.push(Thread::new(1, "Tidy the shell".into(), None));
        s.detached.insert("chat-1".into(), 1);
        let mut rt = Runtime::new(s, crate::pages::chat::detached_view, (820.0, 720.0), Env::new(false, 1.0));
        rt.set_window_key(Some("chat-1"));
        settle(&mut rt);
        assert_eq!(rect(&rt, "detached-chat-title")[0], 94.0);
        rt.update(|s, _| s.toggle_window_buttons());
        assert!(glides(&mut rt, "detached-chat-title") >= 3, "it slides, it doesn't jump");
        assert_eq!(rect(&rt, "detached-chat-title")[0], 16.0);
        assert!(rt.state.window_buttons.main().is_none(), "the main window answers for itself");
        rt.update(|s, _| {
            s.toggle_window_buttons();
            s.settings.interface_scale = Some(150);
        });
        settle(&mut rt);
        assert_eq!(rt.zoom(), 1.5, "it follows the Interface size");
        let [x, y, _, h] = rect(&rt, "detached-chat-title");
        assert!(same(x, 74.0) && same(y + h / 2.0, 32.0), "past the buttons, on their line: {x}, {y}");
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn full_screen_has_a_key_of_its_own() {
        let press = |ctrl| {
            let mods = rune::Mods { cmd: true, ctrl, ..Default::default() };
            full_screen_key(&KeyEvent { key: rune::Key::Command('f'), mods }, &mut Tx::default())
        };
        assert!(press(true));
        assert!(!press(false), "⌘F is Find's");
    }

    /// A Mac's saved choice opened on another system changes nothing there.
    #[cfg(not(target_os = "macos"))]
    #[test]
    fn other_systems_have_no_such_setting() {
        let place = |buttons| rect(&window((1240.0, 780.0), buttons), "sidebar-wordmark");
        assert_eq!(place(true), place(false));
        let mut rt = window((1240.0, 780.0), false);
        rt.update(|s, _| s.open_settings(crate::state::SettingsSection::Appearance));
        rt.frame(0.0);
        assert!(rt.find("window-buttons").is_none());
    }
}
