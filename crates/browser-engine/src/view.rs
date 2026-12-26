//! What a tab looks like: its size, its pictures, and the list a page opens above it.

use std::cell::{Cell, RefCell};
use std::time::Duration;

use browser_shared::message::{Carried, Cursor, Layer, Rect as Place, Size, ToMolly};
use browser_shared::wire::MOST_BYTES;
use cef::*;

use crate::channel::{self, say};
use crate::tabs::{self, SETTINGS, Tab};
use crate::{input, pump, text};

#[cfg(target_os = "linux")]
#[path = "frames_linux.rs"]
pub mod frames;
#[cfg(target_os = "macos")]
#[path = "frames_mac.rs"]
pub mod frames;
#[cfg(windows)]
#[path = "frames_windows.rs"]
pub mod frames;

/// The longest side of a view or a picture. Direct3D 11 has no longer ones
/// (`D3D11_REQ_TEXTURE2D_U_OR_V_DIMENSION`).
const LONGEST_SIDE: u32 = 16384;

/// Right after a new size, Chromium can hand out a picture of the old one. It has at most this many on
/// their way at a time, says `frame_sink_video_capturer_impl.h`. With fewer passed over the page jumps,
/// and one that comes after them is no leftover: it's shown, since a wrong picture beats none.
#[cfg_attr(target_os = "linux", allow(dead_code))]
const MOST_WRONG: u32 = 3;

pub struct View {
    size: Cell<Size>,
    shown: Cell<bool>,
    /// The number of the last picture.
    n: Cell<u64>,
    /// Pictures of a wrong size in a row.
    wrong: Cell<u32>,
    /// Where the page's list is, and whether it's open.
    list: Cell<Option<Corner>>,
    list_open: Cell<bool>,
    cursor: Cell<Cursor>,
    /// What the page has selected.
    pub selection: RefCell<String>,
    pub frames: frames::Frames,
}

type Corner = (f64, f64, f64, f64);

impl View {
    pub fn new(size: Size, shown: bool) -> Self {
        Self {
            size: Cell::new(within_reason(size)),
            shown: Cell::new(shown),
            n: Cell::default(),
            wrong: Cell::default(),
            list: Cell::default(),
            list_open: Cell::default(),
            cursor: Cell::default(),
            selection: RefCell::default(),
            frames: frames::Frames::default(),
        }
    }

    pub fn size(&self) -> Size {
        self.size.get()
    }

    pub fn shown(&self) -> bool {
        self.shown.get()
    }

    pub fn set_shown(&self, shown: bool) {
        self.shown.set(shown);
    }

    /// How big its picture is.
    #[cfg_attr(target_os = "linux", allow(dead_code))]
    fn pixels(&self) -> (f64, f64) {
        let Size { w, h, scale } = self.size.get();
        (f64::from(w) * scale, f64::from(h) * scale)
    }

    fn next(&self) -> u64 {
        self.n.set(self.n.get() + 1);
        self.n.get()
    }
}

/// A view without a side stops Chromium from drawing for good, and one that's too big can't be sent.
fn within_reason(size: Size) -> Size {
    // Windows makes things up to five times as big, the others less.
    let scale = if size.scale.is_finite() { size.scale.clamp(1.0, 8.0) } else { 1.0 };
    let longest = (f64::from(LONGEST_SIDE) / scale) as u32;
    let (w, h) = (size.w.clamp(1, longest), size.h.clamp(1, longest));
    let bytes = f64::from(w) * f64::from(h) * scale * scale * 4.0;
    let h = if bytes > MOST_BYTES as f64 { ((f64::from(h) * MOST_BYTES as f64 / bytes) as u32).max(1) } else { h };
    Size { w, h, scale }
}

/// The tab's browser, without a window and still without a page.
pub fn browser(tab: &Tab, context: Option<&mut RequestContext>) -> Option<Browser> {
    let window = WindowInfo {
        windowless_rendering_enabled: 1,
        shared_texture_enabled: SETTINGS.with(|s| frames::shared(&s.frames.borrow())).into(),
        runtime_style: RuntimeStyle::ALLOY,
        ..Default::default()
    };
    // A preview's scripts leave the clipboard alone. The person's own copying is no script.
    let clipboard = if tab.preview.is_some() { State::DISABLED } else { State::DEFAULT };
    let settings = BrowserSettings {
        windowless_frame_rate: rate(tab),
        background_color: 0xffff_ffff,
        javascript_access_clipboard: clipboard,
        javascript_dom_paste: clipboard,
        ..Default::default()
    };
    browser_host_create_browser_sync(
        Some(&window),
        Some(&mut crate::client::of(tab)),
        None,
        Some(&settings),
        crate::app::told(tab.preview.is_none()).as_mut(),
        context,
    )
}

/// Pictures a second. A hidden tab draws hardly any.
fn rate(tab: &Tab) -> i32 {
    if tab.view.shown() { SETTINGS.with(|s| s.rate.get()) as i32 } else { 1 }
}

pub fn set_rate(tab: &Tab) {
    if let Some(host) = tab.host() {
        host.set_windowless_frame_rate(rate(tab));
    }
}

/// Shows or hides it, as Molly last said.
pub fn show(tab: &Tab) {
    let Some(host) = tab.host() else { return };
    host.set_windowless_frame_rate(rate(tab));
    host.was_hidden((!tab.awake()).into());
    if tab.view.shown() {
        tab.view.frames.start_again();
        // Chromium ignores a new size while it's hidden.
        host.notify_screen_info_changed();
        host.was_resized();
        host.invalidate(PaintElementType::VIEW);
    } else {
        channel::forget_pictures(tab.number, None);
        close_list(tab);
    }
    input::refocus(tab);
}

pub fn resize(tab: &Tab, size: Size) {
    let (old, new) = (tab.view.size(), within_reason(size));
    if old == new {
        return;
    }
    tab.view.size.set(new);
    tab.view.wrong.set(0);
    let Some(host) = tab.host() else { return };
    host.notify_screen_info_changed();
    host.was_resized();
}

/// The list went with its page, or the page closed it.
pub fn close_list(tab: &Tab) {
    tab.view.list.set(None);
    if !tab.view.list_open.replace(false) {
        return;
    }
    channel::forget_pictures(tab.number, Some(Layer::List));
    say(ToMolly::List { tab: tab.number, at: None });
}

/// Chromium puts a list's picture on a whole pixel, left and up.
fn on_pixels((x, y, w, h): Corner, scale: f64) -> Place {
    let down = |n: f64| (n * scale).floor() / scale;
    Place { x: down(x), y: down(y), w, h }
}

fn layer(kind: PaintElementType) -> Layer {
    if kind == PaintElementType::POPUP { Layer::List } else { Layer::Page }
}

/// Whether a picture's content has the size it should. Chromium's pool can still hold smaller and
/// bigger ones, with the page shrunk into them or black around it.
#[cfg_attr(target_os = "linux", allow(dead_code))]
pub fn fits(content: (i32, i32), wanted: (f64, f64)) -> bool {
    let near = |got: i32, wanted: f64| (f64::from(got) - wanted).abs() <= 2.0;
    content.0 <= 0 || content.1 <= 0 || (near(content.0, wanted.0) && near(content.1, wanted.1))
}

/// Whether to pass over a shared picture that's of the wrong size, and ask for another. `size` is the
/// part of it that would be shown.
#[cfg_attr(target_os = "linux", allow(dead_code))]
pub fn wrong(tab: &Tab, layer: Layer, size: (i32, i32)) -> bool {
    if layer == Layer::List {
        return false;
    }
    if fits(size, tab.view.pixels()) || tab.view.wrong.get() >= MOST_WRONG {
        tab.view.wrong.set(0);
        return false;
    }
    tab.view.wrong.set(tab.view.wrong.get() + 1);
    // A picture's time at 60 a second. Sooner there's no other yet, and later the page stands still.
    paint_again(tab.number, layer, Duration::from_millis(16));
    true
}

pub fn paint_again(tab: u64, layer: Layer, after: Duration) {
    let kind = if layer == Layer::List { PaintElementType::POPUP } else { PaintElementType::VIEW };
    pump::after(after, move || {
        if let Some(host) = tabs::get(tab).and_then(|t| t.host()) {
            host.invalidate(kind);
        }
    });
}

wrap_render_handler! {
    pub struct Drawing { tab: u64 }

    impl RenderHandler {
        fn view_rect(&self, _browser: Option<&mut Browser>, rect: Option<&mut Rect>) {
            let (Some(tab), Some(rect)) = (tabs::get(self.tab), rect) else { return };
            *rect = whole(tab.view.size());
        }

        fn screen_info(&self, _browser: Option<&mut Browser>, info: Option<&mut ScreenInfo>) -> i32 {
            let (Some(tab), Some(info)) = (tabs::get(self.tab), info) else { return 0 };
            let size = tab.view.size();
            info.device_scale_factor = size.scale as f32;
            info.depth = 32;
            info.depth_per_component = 8;
            info.rect = whole(size);
            info.available_rect = whole(size);
            1
        }

        fn on_popup_show(&self, _browser: Option<&mut Browser>, show: i32) {
            let Some(tab) = tabs::get(self.tab) else { return };
            // It's told with its place, which comes next.
            if show == 0 { close_list(&tab); }
        }

        fn on_popup_size(&self, _browser: Option<&mut Browser>, rect: Option<&Rect>) {
            let (Some(tab), Some(rect)) = (tabs::get(self.tab), rect) else { return };
            tab.view.list.set(Some((rect.x.into(), rect.y.into(), rect.width.into(), rect.height.into())));
            tab.view.list_open.set(true);
            let at = tab.view.list.get().map(|r| on_pixels(r, tab.view.size().scale));
            say(ToMolly::List { tab: self.tab, at });
        }

        fn on_paint(
            &self,
            _browser: Option<&mut Browser>,
            kind: PaintElementType,
            _dirty: Option<&[Rect]>,
            buffer: *const u8,
            width: i32,
            height: i32,
        ) {
            let Some(tab) = tabs::get(self.tab) else { return };
            let (Ok(w), Ok(h)) = (u32::try_from(width), u32::try_from(height)) else { return };
            let length = w as usize * h as usize * 4;
            if tab.empty() || !tab.view.shown() || buffer.is_null() || length == 0 || length > MOST_BYTES { return; }
            // SAFETY: Chromium gives four bytes for each pixel, which are there during this call.
            let bytes = unsafe { std::slice::from_raw_parts(buffer, length) }.to_vec();
            channel::show(self.tab, layer(kind), tab.view.next(), (w, h), Carried::Bytes, bytes);
        }

        fn on_accelerated_paint(&self, _browser: Option<&mut Browser>, kind: PaintElementType, _dirty: Option<&[Rect]>, info: Option<&AcceleratedPaintInfo>) {
            let (Some(tab), Some(info)) = (tabs::get(self.tab), info) else { return };
            if tab.view.shown() && !tab.empty() { frames::pass_on(&tab, layer(kind), info, || tab.view.next()); }
        }

        fn on_ime_composition_range_changed(&self, _browser: Option<&mut Browser>, _range: Option<&Range>, boxes: Option<&[Rect]>) {
            let Some(last) = boxes.unwrap_or_default().iter().rev().find(|b| b.height > 0) else { return };
            say(ToMolly::Caret { tab: self.tab, at: Place { x: (last.x + last.width).into(), y: last.y.into(), w: 1.0, h: last.height.into() } });
        }

        fn on_text_selection_changed(&self, _browser: Option<&mut Browser>, selected: Option<&CefString>, _range: Option<&Range>) {
            if let Some(tab) = tabs::get(self.tab) { tab.view.selection.replace(text::given(selected)); }
        }

        fn start_dragging(
            &self,
            _browser: Option<&mut Browser>,
            _data: Option<&mut DragData>,
            _allowed: DragOperationsMask,
            _x: i32,
            _y: i32,
        ) -> i32 {
            // Molly has no dragging out of a page. Any other answer has Chromium wait for its end.
            0
        }
    }
}

fn whole(size: Size) -> Rect {
    Rect { x: 0, y: 0, width: size.w as i32, height: size.h as i32 }
}

pub fn set_cursor(tab: &Tab, kind: CursorType) {
    let cursor = match kind {
        CursorType::HAND => Cursor::Hand,
        CursorType::IBEAM | CursorType::VERTICALTEXT => Cursor::Text,
        CursorType::CROSS => Cursor::Cross,
        CursorType::COLUMNRESIZE | CursorType::EASTWESTRESIZE | CursorType::EASTRESIZE | CursorType::WESTRESIZE => {
            Cursor::Column
        }
        CursorType::ROWRESIZE | CursorType::NORTHSOUTHRESIZE | CursorType::NORTHRESIZE | CursorType::SOUTHRESIZE => {
            Cursor::Row
        }
        CursorType::GRAB => Cursor::Grab,
        CursorType::GRABBING => Cursor::Grabbing,
        CursorType::MOVE => Cursor::Move,
        CursorType::NOTALLOWED | CursorType::NODROP => Cursor::No,
        _ => Cursor::Arrow,
    };
    if tab.view.cursor.replace(cursor) != cursor {
        say(ToMolly::Cursor { tab: tab.number, cursor });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_view_always_has_sides_and_fits_in_a_message() {
        let size = |w, h, scale| within_reason(Size { w, h, scale });
        assert_eq!(size(0, 0, 0.5), Size { w: 1, h: 1, scale: 1.0 });
        assert_eq!(size(800, 600, 1.25), Size { w: 800, h: 600, scale: 1.25 });
        assert_eq!(size(10, 10, f64::NAN).scale, 1.0);
        for (w, h, scale) in [(u32::MAX, u32::MAX, 1.0), (8000, 8000, 3.0), (1, u32::MAX, 8.0)] {
            let s = size(w, h, scale);
            assert!(f64::from(s.w) * f64::from(s.h) * s.scale * s.scale * 4.0 <= MOST_BYTES as f64, "{s:?}");
            assert!(f64::from(s.w.max(s.h)) * s.scale <= f64::from(LONGEST_SIDE), "{s:?}");
        }
    }

    #[test]
    fn a_list_is_put_on_a_whole_pixel() {
        for (scale, x) in [(1.0, 11.0), (1.25, 13.0 / 1.25), (1.5, 16.0 / 1.5), (2.0, 11.0)] {
            assert_eq!(on_pixels((11.0, 0.0, 50.0, 20.0), scale), Place { x, y: 0.0, w: 50.0, h: 20.0 });
        }
    }

    #[test]
    fn a_picture_left_from_another_size_doesnt_fit() {
        assert!(fits((1600, 1200), (1600.0, 1200.0)));
        assert!(fits((1601, 1199), (1600.0, 1200.4)));
        assert!(!fits((1500, 1200), (1600.0, 1200.0)));
        assert!(!fits((1700, 1300), (1600.0, 1200.0)));
        // Nothing sensible is said about it, so it's taken as it is.
        assert!(fits((0, 0), (1600.0, 1200.0)));
    }
}
