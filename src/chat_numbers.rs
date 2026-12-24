//! ⌘1 to ⌘9 open the first nine chats in the sidebar. Holding ⌘ shows each one's number in place of
//! its agent's logo, so nothing in the row moves and nobody has to count.

use std::time::Duration;

use rune::{Key, KeyEvent, Mods, PhysicalKeyCode, Tx, WakeKey};

use crate::state::Molly;

/// How long ⌘ is held before the numbers show, so ⌘C or a quick ⌘1 never flashes them.
const PATIENCE: f64 = 0.4;
const WAKE: WakeKey = WakeKey::new(0x6d6f_6c6c_795f_6e75);
const DIGITS: [PhysicalKeyCode; 9] = {
    use PhysicalKeyCode::*;
    [Digit1, Digit2, Digit3, Digit4, Digit5, Digit6, Digit7, Digit8, Digit9]
};

#[derive(Default)]
pub struct Numbers {
    /// When ⌘ will have been down long enough.
    due: Option<f64>,
    shown: bool,
}

impl Numbers {
    /// ⌘ held long enough already (fixture scenes and tests only).
    pub(crate) fn held() -> Self {
        Numbers { due: Some(0.0), shown: true }
    }
}

/// ⌘ alone: Ctrl on Windows and Linux.
fn command(mods: Mods) -> bool {
    let held = if cfg!(target_os = "macos") { mods.cmd && !mods.ctrl } else { mods.ctrl && !mods.logo };
    held && !mods.alt && !mods.shift
}

/// The modifiers held changed.
pub(crate) fn modifiers(s: &mut Molly, mods: Mods, tx: &mut Tx) {
    let here = !tx.window_key().is_some_and(|key| s.detached.contains_key(key));
    if command(mods) && here {
        s.chat_numbers.due = Some(tx.clock() + PATIENCE);
        tx.wake_after_key(WAKE, Duration::from_secs_f64(PATIENCE));
    } else {
        put_away(s, tx);
    }
}

/// Another key went down with ⌘, so it's that shortcut now. The numbers stay through ⌘1 to ⌘9, to go
/// on to another chat.
pub(crate) fn key_down(s: &mut Molly, ev: &KeyEvent, tx: &mut Tx) {
    if digit(ev, tx).is_none() {
        put_away(s, tx);
    }
}

fn put_away(s: &mut Molly, tx: &mut Tx) {
    if s.chat_numbers.due.take().is_none() {
        return;
    }
    if s.chat_numbers.shown { tx.wake_after_key(WAKE, Duration::ZERO) } else { tx.cancel_wake(WAKE) }
}

/// Shows or hides the numbers when it's time. Whether they changed.
pub(crate) fn tick(s: &mut Molly, tx: &Tx) -> bool {
    // A wake can land a hair before the time it was asked for.
    let shown = s.overlay.is_none() && s.chat_numbers.due.is_some_and(|due| tx.clock() >= due - 0.005);
    std::mem::replace(&mut s.chat_numbers.shown, shown) != shown
}

/// The first nine chats' numbers, while they show.
pub(crate) fn shown(s: &Molly) -> std::collections::HashMap<usize, usize> {
    if !s.chat_numbers.shown {
        return Default::default();
    }
    s.sidebar_order().into_iter().take(DIGITS.len()).enumerate().map(|(i, id)| (id, i + 1)).collect()
}

/// Which chat `ev` asks for, from 0. Where digits need Shift (AZERTY), the key they're on does.
fn digit(ev: &KeyEvent, tx: &Tx) -> Option<usize> {
    let Key::Command(c) = ev.key else { return None };
    if !command(ev.mods) {
        return None;
    }
    c.to_digit(10)
        .map(|n| n as usize)
        .or_else(|| tx.physical_key().and_then(|key| DIGITS.iter().position(|&d| d == key)).map(|at| at + 1))
        .and_then(|n| n.checked_sub(1))
}

/// ⌘1 to ⌘9.
pub(crate) fn on_key(s: &mut Molly, ev: &KeyEvent, tx: &mut Tx) -> bool {
    let Some(at) = digit(ev, tx).filter(|_| s.overlay.is_none()) else { return false };
    let Some(&id) = s.sidebar_order().get(at) else { return false };
    s.open_chat(id);
    s.reveal_chat(id, tx);
    true
}

#[cfg(test)]
mod tests {
    use rune::{Env, Runtime};

    use super::*;
    use crate::state::Overlay;

    fn held() -> Mods {
        Mods { cmd: true, ctrl: !cfg!(target_os = "macos"), ..Mods::default() }
    }

    fn app() -> Runtime<Molly> {
        let mut s = crate::tests::hermetic();
        crate::chat_org::sidebar_scene(&mut s);
        s.active_thread = None;
        let mut rt = Runtime::new(s, crate::shell::view, (1240.0, 780.0), Env::new(false, 1.0));
        rt.set_system_reduced_motion(true);
        rt.on_key = Some(crate::shell::on_key);
        rt.frame(0.0);
        rt
    }

    fn press(rt: &mut Runtime<Molly>, c: char, mods: Mods) {
        rt.key(KeyEvent { key: Key::Command(c), mods });
        rt.frame(0.0);
    }

    #[test]
    fn a_number_opens_that_chat_in_sidebar_order() {
        let mut rt = app();
        let order = rt.state.sidebar_order();
        for (c, id) in [('1', order[0]), ('3', order[2]), ('2', order[1])] {
            press(&mut rt, c, held());
            assert_eq!(rt.state.active_thread, Some(id), "{c}");
        }
        for (c, mods) in
            [('9', held()), ('0', held()), ('1', Mods { shift: true, ..held() }), ('1', Mods { alt: true, ..held() })]
        {
            press(&mut rt, c, mods);
            assert_eq!(rt.state.active_thread, Some(order[1]), "nothing is there for {c} {mods:?}");
        }
        rt.state.overlay = Some(Overlay::ConfirmArchive);
        press(&mut rt, '1', held());
        assert_eq!(rt.state.active_thread, Some(order[1]), "a dialog keeps its keys");
    }

    #[test]
    fn holding_the_key_shows_the_numbers_and_another_shortcut_puts_them_away() {
        let mut s = crate::tests::hermetic();
        crate::chat_org::sidebar_scene(&mut s);
        let mut tx = Tx::default();
        modifiers(&mut s, held(), &mut tx);
        assert!(!tick(&mut s, &tx) && shown(&s).is_empty(), "not before it's been held a moment");
        s.chat_numbers = Numbers::held();
        let order = s.sidebar_order();
        assert_eq!((shown(&s).len(), shown(&s)[&order[0]]), (order.len(), 1));
        let key = |c| KeyEvent { key: Key::Command(c), mods: held() };
        key_down(&mut s, &key('2'), &mut tx);
        assert!(!tick(&mut s, &tx) && !shown(&s).is_empty(), "they stay to go on to another chat");
        key_down(&mut s, &key('k'), &mut tx);
        assert!(tick(&mut s, &tx) && shown(&s).is_empty());
        s.chat_numbers = Numbers::held();
        modifiers(&mut s, Mods::default(), &mut tx);
        assert!(tick(&mut s, &tx) && shown(&s).is_empty(), "let go");
    }

    #[test]
    fn numbers_move_nothing_in_the_row() {
        let mut rt = app();
        let rects = |rt: &Runtime<Molly>| {
            rt.elements()
                .iter()
                .filter(|e| e.text.is_some() && e.path.contains("/thread-") && !e.path.contains("chat-number"))
                .map(|e| (e.text.clone(), e.rect))
                .collect::<Vec<_>>()
        };
        let before = rects(&rt);
        rt.update(|s, _| s.chat_numbers = Numbers::held());
        rt.frame(0.0);
        assert!(!before.is_empty() && rt.find("chat-number-1").is_some());
        assert_eq!(rects(&rt), before);
    }
}
