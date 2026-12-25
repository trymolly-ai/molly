//! A double press counts once. What a press opens, closes or takes away can bring something else
//! under the pointer, and a hurried second press would choose that too: flip the switch below a
//! menu, remove the next file, confirm what was only asked for. For as long as a double press takes,
//! the spot rests when something else has come to it. The same button, Back on the next page too,
//! keeps every press. In a menu or dialog the first press opened, the second chooses nothing. It
//! leaves a dialog open too, but a menu closes: beside it, the press is on the button that opened
//! it, which opens and closes it as fast as it's pressed.

use std::time::Duration;

use rune::{Cx, El, Pick, Picked, PointerButton, PointerEvent, Tx, WakeKey, el};

use crate::board::input::CANVAS;
use crate::state::{Molly, Overlay};

/// The longest most double presses take.
const DOUBLE_PRESS: f64 = 0.4;
/// How often the spot is looked at meanwhile.
const LOOK: Duration = Duration::from_millis(30);
const WAKE: WakeKey = WakeKey::new(0x6d6f_6c6c_795f_7370);
/// How far the pointer drifts between two presses.
const DRIFT: f32 = 6.0;

#[derive(Default)]
pub struct Pressed {
    last: Option<Press>,
    /// The press now under way is the second half of one that opened what's in front.
    opened: bool,
    /// A key was pressed since the pointer last was.
    by_keys: bool,
}

struct Press {
    at: f64,
    window: Option<String>,
    x: f32,
    y: f32,
    /// What it landed on.
    on: Option<String>,
    /// What was in front.
    over: Option<Overlay>,
    /// Something else is there now.
    rests: bool,
}

impl Pressed {
    /// Whether the keyboard has been driving, so what it goes back to shows its ring.
    pub(crate) fn by_keys(&self) -> bool {
        self.by_keys
    }

    pub(crate) fn key_down(&mut self) {
        self.by_keys = true;
    }

    /// The button pressed asks or removes something else from now on, under the same key.
    pub(crate) fn asks_anew(&mut self) {
        if let Some(press) = &mut self.last {
            press.on = Some(String::new());
        }
    }
}

/// Closes a menu or dialog for Esc or a press beside it.
pub(crate) fn dismiss(s: &mut Molly) {
    if !s.pressed.opened {
        s.overlay = None;
    }
}

/// [`dismiss`] for a menu of the chat box.
pub(crate) fn dismiss_composer_menu(s: &mut Molly) {
    if !s.pressed.opened {
        s.close_composer_menu();
    }
}

/// A window, or what fills one, that hears its presses, with the spot that rests over all in it.
pub(crate) fn over(s: &Molly, window: El, cx: &Cx<Molly>) -> El {
    resting(s, window.on_any_press(note), cx)
}

/// [`over`] for a menu that fills a window. `beside` says whether a press this far down is on the
/// line of the button that opens it, where nothing of the menu ever is.
pub(crate) fn over_menu(s: &Molly, menu: El, beside: fn(&Molly, f32) -> bool, cx: &Cx<Molly>) -> El {
    let menu = menu.on_any_press(move |s: &mut Molly, button, p, tx: &mut Tx| {
        let beside = beside(s, p.window_y);
        hear(s, button, p, beside, tx);
    });
    if s.pressed.last.as_ref().is_some_and(|press| beside(s, press.y)) { menu } else { resting(s, menu, cx) }
}

fn resting(s: &Molly, window: El, cx: &Cx<Molly>) -> El {
    let rests = s.pressed.last.as_ref().filter(|press| press.rests && press.window.as_deref() == cx.window_key());
    window.children(rests.map(|press| {
        el().key("second-press")
            .paint_order(crate::shell::LIGHTS)
            .pin(Some(press.x - DRIFT), Some(press.y - DRIFT), None, None)
            .size(2.0 * DRIFT, 2.0 * DRIFT)
            .a11y_hidden()
            .on_background_press(|_: &mut Molly| {})
    }))
}

/// Lies over a menu that took another's place, for as long as a double press takes. Its rows are
/// where that press was, and a quick tap goes down and up before the second press can be let go.
pub(crate) fn cover(s: &Molly) -> Option<El> {
    replaced(s).then(|| {
        el().key("menu-rests")
            .pin(Some(0.0), Some(0.0), Some(0.0), Some(0.0))
            .a11y_hidden()
            .on_background_press(|_: &mut Molly| {})
    })
}

fn replaced(s: &Molly) -> bool {
    s.pressed.last.as_ref().is_some_and(|press| press.over.is_some() && s.overlay.is_some() && press.over != s.overlay)
}

/// Menus and dialogs hear their own: a window hears none behind them.
pub(crate) fn note(s: &mut Molly, button: PointerButton, p: PointerEvent, tx: &mut Tx) {
    hear(s, button, p, false, tx);
}

/// [`note`] for a menu, which also closes for the second press of the button that opened it.
pub(crate) fn note_in_menu(s: &mut Molly, button: PointerButton, p: PointerEvent, tx: &mut Tx) {
    let beside = p.x < 0.0 || p.y < 0.0 || p.x > p.w || p.y > p.h;
    hear(s, button, p, beside, tx);
}

/// `beside` a menu, a press closes it, however soon it comes after the one that opened it.
fn hear(s: &mut Molly, button: PointerButton, p: PointerEvent, beside: bool, tx: &mut Tx) {
    s.pressed.by_keys = false;
    if button != PointerButton::Primary {
        return;
    }
    let (at, window, x, y) = (tx.clock(), tx.window_key().map(str::to_owned), p.window_x, p.window_y);
    if let Some(first) = s.pressed.last.as_ref().filter(|last| {
        at < last.at + DOUBLE_PRESS
            && last.window == window
            && (x - last.x).abs() <= DRIFT
            && (y - last.y).abs() <= DRIFT
    }) {
        let closes = beside && first.over.is_none();
        s.pressed.opened = s.overlay.is_some() && first.over != s.overlay && !closes;
        // Nothing can lie over what's in a menu, so there the press itself ends.
        if s.pressed.opened || first.rests && !closes {
            return tx.cancel_pointer();
        }
    }
    s.pressed.last = Some(Press { at, window, x, y, on: None, over: s.overlay, rests: false });
    // The button that opened the menu is under this press again once it has closed.
    if beside {
        return;
    }
    // The board's own presses open and select as they come.
    look(x, y, tx, |press, now| press.on = now.filter(|on| !on.path().contains(CANVAS)).map(|on| name(&on).to_owned()));
    tx.wake_after_key(WAKE, LOOK);
}

fn look(x: f32, y: f32, tx: &mut Tx, then: impl FnOnce(&mut Press, Option<Picked>) + 'static) {
    tx.element_at_with(x, y, Pick::new().interactive(true), move |s: &mut Molly, found, _| {
        if let Some(press) = &mut s.pressed.last {
            then(press, found);
        }
    });
}

fn name(on: &Picked) -> &str {
    on.key().unwrap_or(on.path())
}

/// Rests the spot, or lets it go when it's time. Whether that changed.
pub(crate) fn tick(s: &mut Molly, tx: &mut Tx) -> bool {
    s.pressed.opened = false;
    let Some(press) = &s.pressed.last else { return false };
    // A wake can land a hair before the time it was asked for.
    let left = press.at + DOUBLE_PRESS - tx.clock();
    if left <= 0.005 {
        let covered = replaced(s);
        return s.pressed.last.take().is_some_and(|press| press.rests || covered);
    }
    if press.rests {
        tx.wake_after_key(WAKE, Duration::from_secs_f64(left));
    } else if press.on.is_some() {
        look(press.x, press.y, tx, |press, now| {
            press.rests = press.on.as_deref().zip(now.as_ref()).is_some_and(|(on, now)| on != name(now))
        });
        tx.wake_after_key(WAKE, LOOK);
    }
    false
}

#[cfg(test)]
mod tests {
    use rune::{Env, Runtime, col};

    use super::*;

    fn menu(s: &Molly) -> bool {
        s.overlay.is_some()
    }

    /// Two switches, one under the menu that covers it and one that stays in sight, and files that
    /// close up when one goes.
    fn view(s: &Molly, cx: &mut Cx<Molly>) -> El {
        let button = |key: String| el().key(key).size(100.0, 40.0).focusable(true);
        let asks = |key: &str| {
            button(key.into()).on_press(|s: &mut Molly| {
                if s.composer.text.is_empty() {
                    s.pressed.asks_anew();
                }
                let sign = if s.composer.text.is_empty() { "?" } else { "!" };
                s.composer.text.push_str(sign);
            })
        };
        over(
            s,
            col()
                .size(300.0, 300.0)
                .child(button("under".into()).on_press(|s: &mut Molly| s.settings.design = !s.settings.design))
                .child(button("stays".into()).on_press(|s: &mut Molly| s.ultracode = !s.ultracode))
                .child(button("opens".into()).on_press(|s: &mut Molly| s.overlay = Some(Overlay::CommandPalette)))
                .child(asks("asks"))
                .children(s.composer_files.iter().map(|f| {
                    let path = f.path.clone();
                    button(format!("remove-{path}")).on_press(move |s: &mut Molly| s.remove_attachment(&path))
                }))
                .children(menu(s).then(|| {
                    col()
                        .key("menu")
                        .absolute(0.0, 0.0)
                        .modal(true, dismiss)
                        .on_any_press(note)
                        .child(button("choice".into()).on_press(|s: &mut Molly| s.overlay = None))
                        .child(asks("asks-in-menu"))
                        .child(if s.overlay == Some(Overlay::MergeMethod) {
                            button("further-choice".into()).on_press(|s: &mut Molly| s.overlay = None)
                        } else {
                            button("further".into()).on_press(|s: &mut Molly| s.overlay = Some(Overlay::MergeMethod))
                        })
                })),
            cx,
        )
    }

    fn open() -> Runtime<Molly> {
        let file = |name: &str| crate::thread::Attachment { path: name.into(), name: name.into(), image: None };
        let mut s = crate::tests::hermetic();
        s.composer_files = vec![file("a"), file("b"), file("c")];
        s.overlay = Some(Overlay::CommandPalette);
        let mut rt = Runtime::new(s, view, (300.0, 300.0), Env::new(false, 1.0));
        rt.poll = Some(|s, _, tx| tick(s, tx));
        rt.frame(0.0);
        rt
    }

    /// A press as a hand makes it, and the time until the next one.
    fn press(rt: &mut Runtime<Molly>, (x, y): (f32, f32), wait: f64) {
        rt.pointer_down(x, y);
        pass(rt, 0.08);
        rt.pointer_up(x, y);
        rt.frame(0.0);
        pass(rt, wait);
    }

    fn pass(rt: &mut Runtime<Molly>, time: f64) {
        for _ in 0..(time * 60.0).round() as usize {
            rt.frame(1.0 / 60.0);
        }
    }

    #[test]
    fn a_second_press_doesnt_choose_what_a_closed_menu_leaves_there() {
        let mut rt = open();
        let (at, was) = (rt.find("choice").unwrap(), rt.state.settings.design);
        press(&mut rt, at, 0.08);
        assert!(!menu(&rt.state));
        press(&mut rt, at, 0.5);
        assert_eq!(rt.state.settings.design, was, "the same double press");
        press(&mut rt, at, 0.0);
        assert_eq!(rt.state.settings.design, !was, "a press of its own");
    }

    #[test]
    fn a_second_press_doesnt_remove_the_next_file() {
        let mut rt = open();
        rt.update(|s, _| s.overlay = None);
        rt.frame(0.5);
        let at = rt.find("remove-a").unwrap();
        press(&mut rt, at, 0.12);
        press(&mut rt, at, 0.5);
        assert_eq!(rt.state.composer_files.iter().map(|f| f.name.as_str()).collect::<Vec<_>>(), ["b", "c"]);
    }

    #[test]
    fn a_second_press_doesnt_confirm_what_the_first_asked_for() {
        for key in ["asks-in-menu", "asks"] {
            let mut rt = open();
            if key == "asks" {
                rt.update(|s, _| s.overlay = None);
            }
            rt.frame(0.5);
            let at = rt.find(key).unwrap();
            press(&mut rt, at, 0.08);
            press(&mut rt, at, 0.5);
            assert_eq!(rt.state.composer.text, "?", "{key} only asked");
            press(&mut rt, at, 0.0);
            assert_eq!(rt.state.composer.text, "?!", "{key}");
        }
    }

    #[test]
    fn a_second_press_doesnt_close_what_the_first_opened() {
        let mut rt = open();
        rt.update(|s, _| s.overlay = None);
        rt.frame(0.5);
        let at = rt.find("opens").unwrap();
        press(&mut rt, at, 0.08);
        press(&mut rt, at, 0.5);
        assert!(menu(&rt.state));
        let further = rt.find("further").unwrap();
        press(&mut rt, further, 0.08);
        press(&mut rt, further, 0.5);
        assert_eq!(rt.state.overlay, Some(Overlay::MergeMethod), "nor does it choose in the menu that took its place");
        press(&mut rt, at, 0.0);
        assert!(!menu(&rt.state), "a press beside it closes it");
        press(&mut rt, at, 0.0);
        rt.key(rune::KeyEvent { key: rune::Key::Escape, mods: rune::Mods::default() });
        rt.frame(0.0);
        assert!(!menu(&rt.state), "Esc closes it at once");
    }

    #[test]
    fn a_button_that_stays_takes_every_press_and_so_does_another_beside_it() {
        let mut rt = open();
        rt.update(|s, _| s.overlay = None);
        rt.frame(0.5);
        let [stays, remove, under] = ["stays", "remove-a", "under"].map(|key| rt.find(key).unwrap());
        for n in 1..=3 {
            press(&mut rt, stays, 0.05);
            assert_eq!(rt.state.ultracode, n % 2 == 1, "press {n}");
        }
        press(&mut rt, remove, 0.05);
        let was = rt.state.settings.design;
        press(&mut rt, under, 0.0);
        assert_eq!(rt.state.settings.design, !was, "somewhere else at once");
    }

    /// Every dropdown opens and closes with each press on its button, however fast they come.
    #[test]
    fn a_dropdown_answers_every_press_on_its_button() {
        use crate::state::SettingsSection;
        type Page = (fn(&mut Molly), &'static [&'static str]);
        let pages: [Page; 4] = [
            (
                |s| {
                    crate::pages::model_scenes::many(s);
                    s.overlay = None;
                },
                &["composer-model", "composer-effort", "composer-add", "sidebar-help"],
            ),
            (
                |s| {
                    crate::pages::model_scenes::in_chat(s);
                    s.overlay = None;
                },
                &[
                    "composer-model",
                    "composer-effort",
                    "composer-add",
                    "thread-menu-trigger",
                    "sidebar-chats-sort",
                    "sidebar-add-project",
                ],
            ),
            (|s| s.open_settings(SettingsSection::Chats), &["when-agents-ask"]),
            (|s| s.open_settings(SettingsSection::Appearance), &["interface-scale", "appearance-contrast"]),
        ];
        for (page, keys) in pages {
            let mut s = crate::tests::hermetic();
            page(&mut s);
            let mut rt = Runtime::new(s, crate::shell::view, (1240.0, 780.0), Env::new(false, 1.0));
            rt.poll = Some(crate::poll);
            pass(&mut rt, 1.0);
            for key in keys {
                let (x, y) = rt.find(key).unwrap_or_else(|| panic!("no {key}"));
                // Pressed a little to either side, as a hand does, about ten times a second.
                for n in 1..=9 {
                    let x = x + [0.0, 3.0, -4.0][n % 3];
                    rt.pointer_down(x, y);
                    pass(&mut rt, 0.04);
                    rt.pointer_up(x, y);
                    rt.frame(1.0 / 60.0);
                    assert_eq!(menu(&rt.state), n % 2 == 1, "{key}, press {n}");
                    pass(&mut rt, 0.05);
                }
                pass(&mut rt, 0.5);
                press(&mut rt, (x, y), 0.0);
                press(&mut rt, (x, y), 0.5);
                assert!(menu(&rt.state), "{key}, closed and opened again after a rest");
                press(&mut rt, (x, y), 0.5);
                assert!(!menu(&rt.state), "{key}");
            }
        }
    }
}
