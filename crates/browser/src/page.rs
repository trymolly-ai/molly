//! The page as an element: its picture, the list it opened, and everything a person does on it.

use browser_shared::message::{self, Button, Pointer};
use rune::{Cursor, Drag, El, KeyEvent, MagnifyEvent, Phase, PointerButton, PointerEvent, Tx, WheelEvent, el};

use crate::TabId;
use crate::input::Took;
use crate::pages::Pages;

impl Pages {
    /// The page in `tab`, all over the room there is, with `scale` pixels to a point. `own` finds
    /// the pages in the app; `pressed` runs before each press.
    pub fn page<S: 'static>(
        &self,
        key: &'static str,
        tab: TabId,
        scale: f32,
        own: fn(&mut S) -> &mut Pages,
        pressed: fn(&mut S),
    ) -> El {
        let surface = el().key(key).w_full().h_full().focusable(true).no_focus_ring().clip_x().clip_y();
        let Some(it) = self.tab(tab) else { return surface };
        // One pixel of the picture to one of the screen: while the room changes it stands still,
        // and doesn't stretch.
        let drawn = it.drawn().and_then(|(w, h)| self.draw(tab, w as f32 / scale, h as f32 / scale));
        // Where the window puts what an input method offers, and a sign that there's text to type.
        let caret = (self.focused() == Some(tab) && !it.asks()).then(|| {
            let at = it.caret;
            el().key("browser-caret")
                .absolute(at.x as f32, at.y as f32)
                .size(at.w.max(1.0) as f32, at.h.max(1.0) as f32)
                .a11y_hidden()
                .inert()
                .ime_cursor()
        });
        surface
            .children(drawn)
            .children(caret)
            .cursor(self.cursor(tab))
            .on_layout_tx(move |s: &mut S, [_, _, w, h], _| own(s).fit(tab, w, h, scale))
            .on_focus_change(move |s: &mut S, focused, _| {
                let pages = own(s);
                pages.keyboard = focused;
                // Another page may have it by now.
                if focused {
                    pages.focus(Some(tab));
                } else if pages.focused() == Some(tab) {
                    pages.focus(None);
                }
            })
            .pointer_buttons([PointerButton::Middle])
            .on_pointer_move_local(move |s: &mut S, p: PointerEvent, tx| {
                own(s).pointer(tab, p.x, p.y, Pointer::Move, tx.mods());
                tx.live_only();
            })
            .on_hover_change(move |s: &mut S, over, tx| {
                if !over {
                    own(s).pointer(tab, 0.0, 0.0, Pointer::Leave, tx.mods());
                }
                tx.live_only();
            })
            .on_drag(move |s: &mut S, d: &mut Drag, tx| {
                let button = if tx.button() == PointerButton::Middle { Button::Middle } else { Button::Left };
                let clicks = d.clicks.clamp(1, 3) as u8;
                let what = match d.phase {
                    Phase::Move => Pointer::Move,
                    Phase::Down => Pointer::Down { button, clicks },
                    Phase::Up => Pointer::Up { button, clicks },
                };
                if d.phase == Phase::Down {
                    pressed(s);
                    tx.focus(key, false);
                } else {
                    tx.live_only();
                }
                own(s).pointer(tab, d.x, d.y, what, tx.mods());
            })
            .on_secondary_press_local(move |s: &mut S, p: PointerEvent, tx| {
                pressed(s);
                tx.focus(key, false);
                for what in [
                    Pointer::Down { button: Button::Right, clicks: 1 },
                    Pointer::Up { button: Button::Right, clicks: 1 },
                ] {
                    own(s).pointer(tab, p.x, p.y, what, tx.mods());
                }
            })
            .on_wheel(move |s: &mut S, e: WheelEvent, tx| {
                if e.mods.cmd {
                    own(s).pinch(tab, e.dy / 200.0);
                    return true;
                }
                own(s).pointer(tab, e.x, e.y, Pointer::Wheel { dx: e.dx.into(), dy: e.dy.into() }, e.mods);
                tx.live_only();
                true
            })
            .on_magnify(move |s: &mut S, e: MagnifyEvent, _| {
                // On a Mac a pinch is the window's.
                if !e.wheel && cfg!(target_os = "macos") {
                    return false;
                }
                own(s).pinch(tab, e.delta);
                true
            })
            .on_key(move |s: &mut S, ev, tx| key_in(s, own, tab, ev, true, tx))
            .on_key_up(move |s: &mut S, ev, tx| key_in(s, own, tab, ev, false, tx))
    }

    /// The page's picture `w` by `h` points large, with the list it opened. None before there's one.
    pub fn draw(&self, tab: TabId, w: f32, h: f32) -> Option<El> {
        let it = self.tab(tab)?;
        let (across, down) = it.drawn()?;
        // A picture of the app that's drawn without a window has only what's in memory.
        let software = self.software.get() || rune::is_headless();
        let page =
            it.picture.draw(el().key("page-picture").absolute(0.0, 0.0).size(w, h).inert(), software, &self.wake);
        let list = it.list_at.zip(it.list.size()).map(|(at, size)| {
            let [x, y, list_w, list_h] = place(at, size, it.told_size.scale, [across as f32 / w, down as f32 / h]);
            it.list.draw(el().key("page-list").absolute(x, y).size(list_w, list_h).inert(), software, &self.wake)
        });
        Some(el().key("page").absolute(0.0, 0.0).size(w, h).clip_x().clip_y().inert().child(page).children(list))
    }

    /// How the pointer looks over a page.
    pub fn cursor(&self, tab: TabId) -> Cursor {
        match self.tab(tab).map(|it| it.cursor).unwrap_or_default() {
            message::Cursor::Arrow => Cursor::Default,
            message::Cursor::Hand => Cursor::Pointer,
            message::Cursor::Text => Cursor::Text,
            message::Cursor::Cross => Cursor::Crosshair,
            message::Cursor::Column => Cursor::ResizeColumn,
            message::Cursor::Row => Cursor::ResizeRow,
            message::Cursor::Grab => Cursor::Grab,
            message::Cursor::Grabbing => Cursor::Grabbing,
            message::Cursor::Move => Cursor::Move,
            message::Cursor::No => Cursor::NotAllowed,
        }
    }
}

/// Where a list stands in a page that has `per_point` pixels to a point: on a whole pixel, as
/// Chromium puts it.
fn place(at: message::Rect, (w, h): (u32, u32), scale: f64, per_point: [f32; 2]) -> [f32; 4] {
    let pixel = |points: f64| (points * scale).floor() as f32;
    [pixel(at.x) / per_point[0], pixel(at.y) / per_point[1], w as f32 / per_point[0], h as f32 / per_point[1]]
}

fn key_in<S: 'static>(
    s: &mut S,
    own: fn(&mut S) -> &mut Pages,
    tab: TabId,
    ev: &KeyEvent,
    down: bool,
    tx: &mut Tx,
) -> bool {
    match own(s).key(tab, ev, tx.key_base(), down, tx.key_repeat()) {
        Took::No => return false,
        Took::Yes => tx.live_only(),
        Took::Paste => tx.read_clipboard(move |s: &mut S, content, _| own(s).paste(tab, content.text())),
    }
    true
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_list_stands_on_a_whole_pixel() {
        for scale in [1.0, 1.25, 1.5, 2.0] {
            let at = message::Rect { x: 10.3, y: 20.7, w: 80.0, h: 100.0 };
            let size = ((80.0 * scale) as u32, (100.0 * scale) as u32);
            let [x, y, w, h] = place(at, size, scale, [scale as f32; 2]);
            assert_eq!(
                [x * scale as f32, y * scale as f32],
                [(10.3 * scale).floor() as f32, (20.7 * scale).floor() as f32]
            );
            assert_eq!([w, h], [80.0, 100.0]);
        }
        // A design that's drawn at half its size has its list so, too.
        assert_eq!(
            place(message::Rect { x: 10.0, y: 20.0, w: 80.0, h: 100.0 }, (160, 200), 2.0, [4.0, 4.0]),
            [5.0, 10.0, 40.0, 50.0]
        );
    }
}
