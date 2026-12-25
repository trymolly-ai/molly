//! Molly's tooltips: one look and one timing for every `.help(…)`, on every system.
//!
//! - The first waits until the pointer rests ([`REST`]); passing over a control shows nothing.
//! - While one shows, and for [`WARM`] after it goes, the next control's is there at once.
//! - Leaving, pressing, scrolling and typing put it away. A press keeps it away until the pointer
//!   has left the control. (Rune does this.)
//! - The keyboard reaching a control shows its tooltip at once.
//!
//! A tooltip says what a control can't: the name of an icon, a shortcut, words cut short. When the
//! words on a control already say it, it gets no tooltip, or one only [`when_cut`].

use rune::{Cx, El, HelpLook};

use crate::state::Molly;
use crate::theme;

/// Seconds the pointer rests on a control before the first tooltip: Windows' own wait.
const REST: f64 = 0.5;
/// Seconds after a tooltip goes in which the next one doesn't wait.
const WARM: f64 = 0.3;
/// Long lines wrap here.
const MAX_W: f32 = 280.0;

/// Draws and times this window's tooltips. Every window's view calls it. Without it a Mac shows
/// the system's tooltips, which leave out the shortcuts.
pub(crate) fn dress(cx: &mut Cx<Molly>, dark: bool) {
    // Every window's view starts here, so what's drawn after knows how it will be drawn.
    crate::backdrop::BY_PROCESSOR.set(cx.renderer_kind().is_cpu());
    let mc = theme::colors(dark);
    let ty = theme::kit(dark, true).ty;
    let [fade_in, fade_out] = crate::motion::TIP;
    cx.help_look(
        HelpLook::system(dark)
            .fill(mc.popover_bg)
            .ring(1.0, mc.card_edge)
            .ink(mc.text)
            .radius(theme::RADIUS_ROW)
            .shadows([mc.elevation.modal_ambient, mc.elevation.modal_contact])
            .font(ty.small)
            .padding(theme::GUTTER, 5.0)
            .max_width(Some(MAX_W))
            .keycaps(mc.hover, mc.text_muted, ty.small, false)
            .keycap_shape(16.0, 4.0, theme::RADIUS_BADGE, 2.0, theme::GUTTER)
            .gap(6.0)
            .margin(theme::GUTTER)
            .delay(REST)
            .skip_delay(WARM)
            .on_focus(true)
            .fade(fade_in, fade_out, 1.0),
    );
}

/// A tooltip with a control's `whole` words, only while they are cut short. `words` is the key of
/// the text inside it, or the path to it: `"line/title"`, with a key on each element on the way.
pub(crate) fn when_cut(control: El, words: &str, whole: impl Into<String>) -> El {
    cut_and(control, words, whole, "")
}

/// [`when_cut`], and always `more`, when there is any: what the control doesn't say.
pub(crate) fn cut_and(control: El, words: &str, whole: impl Into<String>, more: &str) -> El {
    control.help_when_descendant_truncated(words, whole, Some(more))
}

/// `whole` as a tooltip, unless `shown`, the control's words, has it already and isn't cut.
pub(crate) fn unless_shown(control: El, shown: &str, words: &str, whole: impl Into<String>) -> El {
    let whole = whole.into();
    if shown.contains(&whole) { when_cut(control, words, whole) } else { control.help(whole) }
}

#[cfg(test)]
mod tests {
    use super::*;
    use rune::{Env, Runtime};

    type Window = Runtime<Molly>;

    /// A project's chats in a window at rest, with its sidebar's icon keys in view.
    fn window() -> Window {
        let mut s = crate::tests::hermetic();
        crate::chat_org::sidebar_scene(&mut s);
        let mut rt = Runtime::new(s, crate::shell::view, (1240.0, 780.0), Env::new(true, 1.0));
        pass(&mut rt, 1.0);
        rt
    }

    fn pass(rt: &mut Window, secs: f64) {
        for _ in 0..(secs * 100.0).round() as usize {
            rt.frame(0.01);
        }
    }

    fn point_at(rt: &mut Window, key: &str) {
        let [x, y, w, h] = rt
            .elements()
            .into_iter()
            .find(|e| e.key.as_deref() == Some(key))
            .unwrap_or_else(|| panic!("no {key}"))
            .rect;
        rt.pointer_move(x + w / 2.0, y + h / 2.0);
        rt.frame(0.0);
    }

    fn tip(rt: &Window) -> Option<String> {
        rt.help_tooltip().map(|(said, _)| said.to_owned())
    }

    const SORT: &str = "sidebar-chats-sort";
    const ADD: &str = "sidebar-add-project";

    #[test]
    fn the_first_waits_and_the_next_is_there_at_once() {
        let mut rt = window();
        point_at(&mut rt, SORT);
        pass(&mut rt, REST - 0.05);
        assert_eq!(tip(&rt), None, "not while the pointer may be passing");
        pass(&mut rt, 0.1);
        assert_eq!(tip(&rt).as_deref(), Some("Sort and filter chats"));
        point_at(&mut rt, ADD);
        assert_eq!(tip(&rt).as_deref(), Some("Add project"));

        // Across a gap, as long as it's short.
        point_at(&mut rt, "nav-new-chat");
        assert_eq!(tip(&rt), None, "it goes as the pointer leaves, and a row that says its name has none");
        pass(&mut rt, WARM - 0.05);
        point_at(&mut rt, SORT);
        assert!(tip(&rt).is_some());
        point_at(&mut rt, "nav-new-chat");
        pass(&mut rt, WARM + 0.05);
        point_at(&mut rt, SORT);
        assert_eq!(tip(&rt), None, "after a while the next waits again");
    }

    #[test]
    fn passing_over_a_control_shows_nothing() {
        let mut rt = window();
        for _ in 0..4 {
            for key in [SORT, ADD] {
                point_at(&mut rt, key);
                pass(&mut rt, 0.2);
                assert_eq!(tip(&rt), None);
            }
        }
    }

    #[test]
    fn a_press_puts_it_away_until_the_pointer_comes_back() {
        let mut rt = window();
        point_at(&mut rt, "sidebar-toggle");
        pass(&mut rt, 0.6);
        assert!(tip(&rt).is_some_and(|said| said.starts_with("Hide sidebar")));
        rt.try_click("sidebar-toggle").unwrap();
        pass(&mut rt, 1.0);
        assert_eq!(tip(&rt), None, "what it did is there to see");
    }

    #[test]
    fn opening_the_tools_leaves_what_opened_in_sight() {
        let mut rt = window();
        for (pressed, comes) in [("rail-toggle", "rail-close"), ("rail-close", "rail-toggle")] {
            point_at(&mut rt, pressed);
            rt.try_click(pressed).unwrap();
            pass(&mut rt, 2.0);
            let [x, y, w, h] = crate::tests::rect_of(&rt, comes);
            rt.pointer_move(x + w / 2.0 + 1.0, y + h / 2.0);
            pass(&mut rt, 2.0);
            assert_eq!(tip(&rt), None, "{comes} is where {pressed} was");
            rt.pointer_move(620.0, 500.0);
            pass(&mut rt, 1.0);
            point_at(&mut rt, comes);
            pass(&mut rt, 1.0);
            assert!(
                tip(&rt).is_some_and(|said| said.contains("Changes, Files, Browser and Terminal")),
                "{comes} says what it is once you come back"
            );
            rt.pointer_move(620.0, 500.0);
            pass(&mut rt, 1.0);
        }
    }

    #[test]
    fn the_keyboard_shows_one_at_once() {
        let mut rt = window();
        rt.update(|_, tx| tx.focus(SORT, true));
        pass(&mut rt, 0.05);
        assert_eq!(tip(&rt).as_deref(), Some("Sort and filter chats"));
        rt.update(|_, tx| tx.focus("nav-new-chat", true));
        pass(&mut rt, 0.05);
        assert_eq!(tip(&rt), None);
    }

    /// A chat's name shows whole beside the list, and only when the list cuts it.
    #[test]
    fn words_cut_short_are_told_whole() {
        for (title, told) in [
            ("Tidy up", None),
            (
                "Keep the width of the sidebar when the window gets very small",
                Some("Keep the width of the sidebar when the window gets very small"),
            ),
        ] {
            let mut s = crate::tests::hermetic();
            s.threads.push(crate::thread::Thread::new(1, title.into(), None));
            let mut rt = Runtime::new(s, crate::shell::view, (1240.0, 780.0), Env::new(true, 1.0));
            pass(&mut rt, 1.0);
            point_at(&mut rt, "thread-1");
            pass(&mut rt, 0.6);
            assert_eq!(tip(&rt).as_deref(), told);
            let row = rt.elements().into_iter().find(|e| e.key.as_deref() == Some("thread-1")).unwrap().rect;
            assert!(rt.help_tooltip().is_none_or(|(_, at)| at[0] >= row[0] + row[2]), "over the next chat");
        }
    }
}
