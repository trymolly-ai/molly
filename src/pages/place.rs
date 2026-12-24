//! Your place in a long chat: a line down its left side for each of your messages, with the one
//! the page is under brighter. Pointing at a line says which message it is, and pressing it goes there.

use std::cell::{Cell, RefCell};
use std::ops::Range;
use std::rc::Rc;

use rune::{El, Key, KeyEvent, Mods, Tx, col, el, row};
use rune_kit::Kit;

use super::chat::{scroll_to_latest, timeline_key};
use super::trail;
use crate::browser_pick::snippet;
use crate::state::{Molly, Route};
use crate::streamer::{self, text};
use crate::theme::{self, MollyColors};
use crate::thread::{Item, Thread, ThreadStatus};

/// How far under the top of the page a message lands.
pub(super) const LAND: f32 = 2.0 * theme::GUTTER;
/// The most of a message its line can say.
const SAYS: usize = 160;
const SAYS_W: f32 = 320.0;
/// The most the lines and the air around them take of the chat's side. In a narrow pane the words
/// stand closer to its edge, and the lines are as much smaller, so they never touch them.
const EDGE: f32 = 3.0 * theme::GUTTER;
const INSET: f32 = theme::GUTTER - 2.0;
/// From one line to the next, closer as there are more.
const APART: [f32; 2] = [6.0, 12.0];
/// How long a line is: the one the page is under, and any other.
const HERE: f32 = 12.0;
const LINE: f32 = 8.0;
/// Around the pointer the lines swell, the one it's on the most.
const SWELL: [f32; 3] = [18.0, 14.0, 10.0];

/// The messages of yours that are laid out, by their place among them. The first message above
/// the page is the one before these, so an empty range still says where the page is.
fn laid_out(s: &Molly, t: &Thread) -> Range<usize> {
    let history = t.history();
    let said = &history.said;
    let rows = history.rows(&t.items, trail::tail(t, s.settings.assistant_streaming));
    // A short chat is all there. A long one only lays out what's near the page.
    if !rows.is_long() {
        return 0..said.len();
    }
    let Some((_, seen)) = s.rows_seen.as_ref().filter(|(chat, _)| *chat == t.id) else { return said.len()..said.len() };
    let from = rows.starts[seen.start.min(rows.starts.len() - 1)];
    let to = rows.starts.get(seen.end).copied().unwrap_or(t.items.len()).max(from);
    said.partition_point(|&at| at < from)..said.partition_point(|&at| at < to)
}

/// Where message `n` of yours is drawn.
pub(super) fn message_key(s: &Molly, t: &Thread, n: usize) -> String {
    let at = t.history().said[n];
    let long = t.history().rows(&t.items, trail::tail(t, s.settings.assistant_streaming)).is_long();
    if long { trail::item_key(t, at, s.settings.assistant_streaming) } else { format!("item-{}-{at}", t.id) }
}

/// The message the page is under: at the end of a chat the last one, however short its answer.
fn here(s: &Molly, t: &Thread) -> Option<usize> {
    if s.timeline_scrolled_up != Some(t.id) {
        return t.history().said.len().checked_sub(1);
    }
    let top = rune::memo::window_layout_with(&timeline_key(t.id), |r| r[1])?;
    let near = laid_out(s, t);
    let mut at = near.start.saturating_sub(1);
    for n in near {
        let Some(above) = rune::memo::window_layout_with(&message_key(s, t, n), move |r| r[1] <= top + LAND + 1.0)
        else {
            continue;
        };
        if !above {
            break;
        }
        at = n;
    }
    Some(at)
}

/// Whether an answer was finished below the page and nobody has been there yet.
pub(super) fn new_answer(s: &Molly, t: &Thread) -> bool {
    let (chat, read) = s.timeline_read.get();
    if chat != t.id
        || t.status != ThreadStatus::Idle
        || t.items.len() <= read
        || !matches!(t.items.last(), Some(Item::Assistant { .. }))
    {
        return false;
    }
    // Under your last message the page is on the answer itself, however it got there.
    let there = here(s, t).is_some_and(|n| n + 1 == t.history().said.len());
    if there {
        s.timeline_read.set((t.id, t.items.len()));
    }
    !there
}

/// To the start of the last answer, with your message over it. A short one brings the chat's end along.
pub(super) fn to_answer(s: &mut Molly, chat: usize, tx: &mut Tx) {
    let Some(t) = s.threads.iter().find(|t| t.id == chat) else { return };
    let (last, there) = (t.history().said.len().checked_sub(1), t.items.len());
    s.timeline_read.set((chat, there));
    match last {
        Some(n) => go(s, chat, n, tx),
        None => scroll_to_latest(s, chat, tx),
    }
}

/// Brings message `n` of yours to the top of the page.
fn go(s: &mut Molly, chat: usize, n: usize, tx: &mut Tx) {
    let Some(t) = s.threads.iter().find(|t| t.id == chat).filter(|t| n < t.history().said.len()) else { return };
    let key = message_key(s, t, n);
    tx.release_stick_bottom(timeline_key(chat));
    tx.scroll_key_to(key, LAND);
}

/// What takes the keyboard for message `n` of yours, so Tab goes on into its answer.
fn focus_key(t: &Thread, n: usize) -> String {
    format!("item-{}-{}", t.id, t.history().said[n])
}

/// Brings the page and the keyboard to message `n` of yours.
fn meet(s: &mut Molly, chat: usize, n: usize, tx: &mut Tx) {
    go(s, chat, n, tx);
    if let Some(t) = s.threads.iter().find(|t| t.id == chat).filter(|t| n < t.history().said.len()) {
        tx.focus_when_shown(focus_key(t, n), false);
    }
}

/// Reads where the messages near the page are, each with how far it is under where one lands, and
/// hands them to `then` with the range of them that's laid out.
fn read(
    s: &Molly,
    chat: usize,
    tx: &mut Tx,
    then: impl FnOnce(&mut Molly, &[(usize, f32)], Range<usize>, &mut Tx) + 'static,
) {
    let Some(t) = s.threads.iter().find(|t| t.id == chat) else { return };
    let near = laid_out(s, t);
    let tops = Rc::new(RefCell::new(Vec::new()));
    for n in near.clone() {
        let tops = tops.clone();
        tx.read_layout(message_key(s, t, n), move |_: &mut Molly, rect, _| {
            tops.borrow_mut().extend(rect.map(|r| (n, r[1])))
        });
    }
    tx.read_layout(timeline_key(chat), move |s: &mut Molly, page, tx| {
        let Some(land) = page.map(|r| r[1] + LAND) else { return };
        let tops: Vec<_> = tops.borrow().iter().map(|(n, y)| (*n, y - land)).collect();
        then(s, &tops, near, tx);
    });
}

/// Hands `then` the item of the message the page is under.
pub(super) fn at_top(s: &Molly, chat: usize, tx: &mut Tx, then: impl FnOnce(&mut Molly, usize, &mut Tx) + 'static) {
    read(s, chat, tx, move |s, tops, near, tx| {
        let at = tops.iter().rev().find(|(_, y)| *y <= 1.0).map_or(near.start.saturating_sub(1), |(n, _)| *n);
        let item = s.threads.iter().find(|t| t.id == chat).and_then(|t| t.history().said.get(at).copied());
        then(s, item.unwrap_or(0), tx);
    });
}

/// Runs `change`, which gives the top of the chat more room or less, and keeps what's on the
/// page where it is.
pub(super) fn keeping(s: &Molly, chat: usize, tx: &mut Tx, change: impl FnOnce(&mut Molly, &mut Tx) + 'static) {
    let Some(t) = s.threads.iter().find(|t| t.id == chat) else { return };
    // At its end a chat stays there by itself.
    let kept = (s.timeline_scrolled_up == Some(chat))
        .then(|| {
            let first = s.rows_seen.as_ref().filter(|(of, _)| *of == chat).map_or(0, |(_, seen)| seen.start);
            let start = t
                .history()
                .rows(&t.items, trail::tail(t, s.settings.assistant_streaming))
                .starts
                .get(first)
                .copied()
                .unwrap_or(0);
            trail::row_key(t, start, s.settings.assistant_streaming)
                .or_else(|| (!t.history().said.is_empty()).then(|| message_key(s, t, 0)))
        })
        .flatten();
    let page = Rc::new(Cell::new(None));
    let top = page.clone();
    tx.read_layout(timeline_key(chat), move |_: &mut Molly, page, _| top.set(page.map(|r| r[1])));
    tx.read_layout(kept.clone().unwrap_or_default(), move |s: &mut Molly, rect, tx| {
        change(s, tx);
        if let (Some(key), Some(rect), Some(top)) = (kept, rect, page.get()) {
            tx.scroll_key_to(key, rect[1] - top);
        }
    });
}

/// To the message before the one the keyboard is on, or the one after it, and past the last to the
/// end and the chat box. With the keyboard elsewhere it goes from where the page is.
fn step(s: &mut Molly, chat: usize, back: bool, tx: &mut Tx) {
    let Some(t) = s.threads.iter().find(|t| t.id == chat) else { return };
    let (count, near) = (t.history().said.len(), laid_out(s, t));
    let on = near.clone().find(|&n| tx.focused() == Some(&focus_key(t, n)));
    // At the end there's nothing after it.
    if !back && on.is_none() && s.timeline_scrolled_up != Some(chat) {
        return;
    }
    let page = Rc::new(Cell::new(0.0));
    let tall = page.clone();
    tx.read_layout(timeline_key(chat), move |_: &mut Molly, page, _| tall.set(page.map_or(0.0, |r| r[3])));
    read(s, chat, tx, move |s, tops, near, tx| {
        let on_page = |y: f32| y > -LAND && y < page.get() - LAND;
        let on = on.filter(|on| tops.iter().any(|(n, y)| n == on && on_page(*y)));
        if back {
            let to = if let Some(on) = on {
                on.checked_sub(1)
            } else {
                tops.iter()
                    .rev()
                    .find(|(_, y)| *y < -1.0)
                    .map(|(n, _)| *n)
                    .or_else(|| near.start.checked_sub(1))
                    // They are all on the page, so only the keyboard goes.
                    .or_else(|| tops.iter().rev().find(|(_, y)| on_page(*y)).map(|(n, _)| *n))
            };
            if let Some(n) = to {
                meet(s, chat, n, tx);
            }
        } else {
            let to = on
                .map(|on| on + 1)
                .or_else(|| tops.iter().find(|(_, y)| *y > 1.0).map(|(n, _)| *n))
                .unwrap_or(near.end);
            if to < count {
                return meet(s, chat, to, tx);
            }
            scroll_to_latest(s, chat, tx);
            tx.focus(crate::browser::COMPOSER_KEY, false);
        }
    });
}

impl Molly {
    /// The rows of a long chat on the page changed. Only the messages among them are shown.
    pub(super) fn see_rows(&mut self, chat: usize, seen: Range<usize>) -> bool {
        let was = self.rows_seen.replace((chat, seen));
        if self.timeline_scrolled_up != Some(chat) {
            return false;
        }
        let now = |s: &Molly| s.threads.iter().find(|t| t.id == chat).map(|t| laid_out(s, t));
        let after = now(self);
        let seen = std::mem::replace(&mut self.rows_seen, was);
        let before = now(self);
        self.rows_seen = seen;
        before != after
    }
}

/// ⌥↑ and ⌥↓. In a message being written they belong to the caret.
pub(crate) fn on_key(s: &mut Molly, ev: &KeyEvent, tx: &mut Tx) -> bool {
    if ev.mods != (Mods { alt: true, ..Mods::default() })
        || !matches!(ev.key, Key::Up | Key::Down)
        || s.route != Route::Chat
        || s.board_showing()
        || s.overlay.is_some()
        || tx.focus_within("rail-sheet")
        || tx.window_key().is_some_and(|key| s.detached.contains_key(key))
        || (tx.text_focused() && !(tx.focus_within(crate::browser::COMPOSER_KEY) && s.composer.text.is_empty()))
    {
        return false;
    }
    let Some(chat) = s.active_thread else { return false };
    step(s, chat, ev.key == Key::Up, tx);
    true
}

/// A message in a few words, or what went along with it when it has none.
fn says(item: Option<&Item>) -> String {
    let Some(Item::User { text, attachments, context, .. }) = item else { return String::new() };
    let words = snippet(text, SAYS);
    if !words.is_empty() {
        return words;
    }
    match (attachments.first(), context.first()) {
        (Some(file), _) => file.name.clone(),
        (None, Some(context)) => context.title.clone(),
        _ => "Your message".into(),
    }
}

/// The lines, down the middle of the chat's left side. With more messages than there's `room`
/// for, each line stands for a few of them. `width`: the chat's own.
pub(super) fn lines(s: &Molly, t: &Thread, room: f32, width: f32, k: &Kit, mc: &MollyColors) -> Option<El> {
    let edge = ((width - super::chat::COMPOSER_W) / 2.0).clamp(super::timeline::SIDE_INSET, EDGE);
    let fits = edge / EDGE;
    let id = t.id;
    let history = t.history();
    let count = history.said.len();
    if count < 2 {
        return None;
    }
    let here = here(s, t)?;
    let shown = count.min((room / APART[0]) as usize);
    if shown < 2 {
        return None;
    }
    let apart = (room / shown as f32).clamp(APART[0], APART[1]);
    let first = move |line: usize| (line * count).div_ceil(shown);
    let on = (0..shown).rev().find(|&line| first(line) <= here).unwrap_or(0);
    let pointed = s.line_pointed.filter(|(chat, line)| *chat == id && *line < shown).map(|(_, line)| line);
    // Where the bright line is drawn: it sets off for `on` a frame after the page is there.
    let drawn = s.line_here.filter(|(chat, line)| *chat == id && *line < shown).map_or(on, |(_, line)| line);
    let long = move |line: usize| {
        let swell = pointed.and_then(|at| SWELL.get(at.abs_diff(line)).copied()).unwrap_or(LINE);
        fits * if line == drawn { swell.max(HERE) } else { swell }
    };
    let stroke = |line: usize| crate::motion::follows(el().size(long(line), 2.0).radius(theme::RADIUS_FULL));
    let line = |line: usize| {
        let n = first(line);
        row()
            .key(format!("your-line-{line}"))
            .role("button")
            .focusable(false)
            .a11y_selected(line == on)
            .label(streamer::plain(&format!("Go to your message: {}", says(t.items.get(history.said[n])))))
            .w_full()
            .h(apart)
            .pl(fits * INSET)
            .center_y()
            .on_hover_change(move |s: &mut Molly, inside, _| {
                if inside {
                    s.line_pointed = Some((id, line))
                } else if s.line_pointed == Some((id, line)) {
                    s.line_pointed = None
                }
            })
            .on_press_tx(move |s: &mut Molly, tx| go(s, id, n, tx))
            .child(stroke(line).key("your-line").fill(if pointed == Some(line) { mc.text } else { mc.text_dim }))
    };
    let down = move |line: usize| (line as f32 + 0.5) * apart;
    // One bright line for the whole side, which slides to where the page is.
    let here = stroke(drawn)
        .key("your-line-here")
        .pin(Some(fits * INSET), Some(0.0), None, None)
        .offset(0.0, down(drawn) - 1.0)
        .fill(mc.text)
        .a11y_hidden();
    // A page that moved redraws at once, with nothing sliding. Hearing of it from here instead
    // is what lets the bright line glide there.
    let there = el()
        .key(format!("your-line-there-{id}"))
        .pin(Some(0.0), Some(down(on)), None, None)
        .size(0.0, 0.0)
        .a11y_hidden()
        .on_layout_tx(move |s: &mut Molly, _, tx| match s.line_here.replace((id, on)) {
            Some((chat, line)) if chat == id && line != on => tx.animated(),
            _ => tx.live_only(),
        });
    let says = pointed.map(|line| {
        let words = says(t.items.get(history.said[first(line)]));
        crate::motion::piece(crate::motion::follows(row()))
            .key("your-line-says")
            .pin(Some(edge + 4.0), Some(0.0), None, None)
            .offset(0.0, down(line) - 14.0)
            .a11y_hidden()
            .h(28.0)
            .max_w(SAYS_W)
            .px(theme::GUTTER + 2.0)
            .center_y()
            .radius(theme::RADIUS_ROW)
            .fill(mc.popover_bg)
            .border(1.0, mc.card_edge)
            .box_shadow(mc.elevation.modal_contact)
            .child(streamer::fade(text(words.clone()), &words).font(k.ty.ui).color(mc.text).min_w(0.0).shrink())
    });
    Some(
        col()
            .key("your-lines")
            .role("group")
            .label("Your messages")
            .pin(Some(0.0), Some(0.0), None, Some(0.0))
            .w(edge)
            .justify_center()
            .child(col().w_full().children((0..shown).map(line)).child(there).child(here).children(says)),
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use rune::{Env, Runtime};

    /// Molly with a chat of `turns` messages, each with an answer longer than the page every
    /// third time.
    fn molly(turns: usize) -> Runtime<Molly> {
        let mut s = crate::tests::hermetic();
        let mut t = Thread::new(1, "Long".into(), None);
        for n in 0..turns {
            t.push(Item::User {
                text: format!("Question {n}"),
                attachments: Vec::new(),
                context: Vec::new(),
                checkpoint: None,
            });
            t.push(Item::Assistant { text: "A line of the answer.\n\n".repeat(if n % 3 == 0 { 40 } else { 2 }) });
        }
        s.threads.push(t);
        s.active_thread = Some(1);
        let mut rt = Runtime::new(s, crate::shell::view, (1240.0, 780.0), Env::new(true, 1.0));
        rt.set_system_reduced_motion(true);
        rest(&mut rt);
        rt
    }

    fn rest(rt: &mut Runtime<Molly>) {
        for _ in 0..6 {
            rt.frame(0.05);
        }
    }

    fn press(rt: &mut Runtime<Molly>, key: Key) {
        let key = KeyEvent { key, mods: Mods { alt: true, ..Mods::default() } };
        rt.update(move |s, tx| {
            crate::shell::on_key_capture(s, &key, tx);
        });
        rest(rt);
    }

    /// `Runtime::click` settles first, which takes a page that follows its end back there.
    fn click(rt: &mut Runtime<Molly>, key: &str) {
        let (x, y) = rt.find(key).unwrap_or_else(|| panic!("{key} is on the page"));
        rt.pointer_down(x, y);
        rt.pointer_up(x, y);
        rest(rt);
    }

    /// How far under the top of the page a question is, when it's laid out.
    fn under_top(rt: &Runtime<Molly>, n: usize) -> Option<f32> {
        let key = message_key(&rt.state, &rt.state.threads[0], n);
        let key = key.rsplit('/').next().unwrap();
        let y = |key: &str| rt.elements().into_iter().find(|e| e.key.as_deref() == Some(key)).map(|e| e.rect[1]);
        Some(y(key)? - y(&timeline_key(1))?)
    }

    /// The line that's brighter than the rest.
    fn on(rt: &Runtime<Molly>) -> usize {
        let (_, y) = rt.find("your-line-here").expect("the lines show");
        (0..400).find(|n| rt.find(&format!("your-line-{n}")).is_some_and(|(_, at)| (at - y).abs() < 1.0)).unwrap()
    }

    fn says(rt: &Runtime<Molly>, words: &str) -> bool {
        rt.elements().iter().any(|e| e.text.as_deref() == Some(words))
    }

    /// Where a line is and how long, as it's drawn.
    fn drawn(rt: &Runtime<Molly>, key: &str) -> [f32; 4] {
        rt.elements().into_iter().find(|e| e.key.as_deref() == Some(key)).unwrap_or_else(|| panic!("{key} shows")).rect
    }

    #[test]
    fn the_bright_line_slides_to_where_the_page_is_and_then_rests() {
        for turns in [12, 80] {
            let mut rt = molly(turns);
            rt.set_system_reduced_motion(false);
            rest(&mut rt);
            let mut was = drawn(&rt, "your-line-here")[1];
            let (x, y) = rt.find("your-line-2").unwrap();
            rt.pointer_down(x, y);
            rt.pointer_up(x, y);
            let (mut frames, mut between) = (0, 0);
            while rt.frame(1.0 / 60.0) {
                let now = drawn(&rt, "your-line-here")[1];
                assert!(now <= was + 0.1, "it only goes up: {was} then {now}");
                between += usize::from(was - now > 0.5);
                (was, frames) = (now, frames + 1);
                assert!(frames < 60, "still drawing after a second");
            }
            assert!(between > 4, "it slides rather than jumps, over {between} frames");
            assert_eq!(on(&rt), 2, "of {turns}");
        }
    }

    #[test]
    fn the_lines_swell_around_the_pointer_and_settle_when_it_goes() {
        let mut rt = molly(12);
        rt.set_system_reduced_motion(false);
        rest(&mut rt);
        let long = |rt: &Runtime<Molly>| {
            let mut lines: Vec<_> =
                rt.elements().into_iter().filter(|e| e.key.as_deref() == Some("your-line")).map(|e| e.rect).collect();
            lines.sort_by(|a, b| a[1].total_cmp(&b[1]));
            lines.into_iter().map(|r| r[2].round()).collect::<Vec<_>>()
        };
        let (x, y) = rt.find("your-line-4").unwrap();
        rt.pointer_move(x, y);
        rt.frame(1.0 / 60.0);
        rt.frame(1.0 / 60.0);
        assert!((LINE..SWELL[0]).contains(&long(&rt)[4]), "on its way: {:?}", long(&rt));
        while rt.frame(1.0 / 60.0) {}
        let [most, near, far] = SWELL;
        assert_eq!(long(&rt)[1..8], [LINE, far, near, most, near, far, LINE]);
        rt.pointer_move(900.0, 300.0);
        while rt.frame(1.0 / 60.0) {}
        assert_eq!(long(&rt)[..11], [LINE; 11]);
    }

    // A short chat lays out every row, and a long one only those near the page.
    #[test]
    fn the_keys_go_through_every_message_and_back_to_the_end() {
        for turns in [12, 80] {
            let mut rt = molly(turns);
            assert_eq!(on(&rt), turns - 1, "the end of a chat is its last message's");
            // The last few are already on the page, so the first press can pass some of them.
            press(&mut rt, Key::Up);
            let first = (0..turns)
                .find(|&n| under_top(&rt, n).is_some_and(|y| (y - LAND).abs() < 1.5))
                .expect("a message landed");
            assert!(first + 4 > turns, "{first} of {turns}");
            for n in (0..first).rev() {
                press(&mut rt, Key::Up);
                assert!(
                    under_top(&rt, n).is_some_and(|y| (y - LAND).abs() < 1.5 || n == 0),
                    "{n} of {turns}: {:?}",
                    under_top(&rt, n)
                );
                assert_eq!(on(&rt), n, "of {turns}");
            }
            press(&mut rt, Key::Up);
            assert_eq!(on(&rt), 0);
            for n in 1..=first {
                press(&mut rt, Key::Down);
                assert_eq!(on(&rt), n, "of {turns}, going down");
            }
            for _ in 0..4 {
                press(&mut rt, Key::Down);
            }
            assert_eq!(rt.state.timeline_scrolled_up, None, "past the last is the end of the chat");
        }
    }

    #[test]
    fn inside_an_answer_its_question_is_the_bright_one_and_up_goes_back_to_it() {
        for turns in [12, 80] {
            let mut rt = molly(turns);
            rt.update(move |s, tx| go(s, 1, 6, tx));
            rest(&mut rt);
            rt.wheel(740.0, 300.0, -700.0);
            rest(&mut rt);
            assert_eq!(on(&rt), 6, "of {turns}");
            press(&mut rt, Key::Up);
            assert!(under_top(&rt, 6).is_some_and(|y| (y - LAND).abs() < 1.5), "{turns}: {:?}", under_top(&rt, 6));
        }
    }

    #[test]
    fn a_line_says_its_message_and_goes_there() {
        for turns in [12, 80] {
            let mut rt = molly(turns);
            let (x, y) = rt.find("your-line-4").expect("a line for each message");
            assert!(!says(&rt, "Question 4") || turns == 12);
            rt.pointer_move(x, y);
            rest(&mut rt);
            let said = rt
                .elements()
                .into_iter()
                .find(|e| e.key.as_deref() == Some("your-line-says"))
                .expect("its words show at once")
                .rect;
            assert!((said[1] + said[3] / 2.0 - y).abs() < 1.0 && said[0] > x, "beside the line: {said:?}");
            click(&mut rt, "your-line-4");
            assert!(under_top(&rt, 4).is_some_and(|y| (y - LAND).abs() < 1.5), "{turns}: {:?}", under_top(&rt, 4));
            rt.pointer_move(900.0, 300.0);
            rest(&mut rt);
            assert!(rt.find("your-line-says").is_none());
        }
    }

    #[test]
    fn more_messages_than_there_is_room_for_share_lines_and_all_still_count() {
        let mut rt = molly(400);
        let lines = (0..400).filter(|n| rt.find(&format!("your-line-{n}")).is_some()).count();
        assert!((60..100).contains(&lines), "{lines}");
        for n in [0, 200, 398] {
            rt.update(move |s, tx| go(s, 1, n, tx));
            rest(&mut rt);
            assert_eq!(on(&rt), n * lines / 400, "{n}");
        }
    }

    #[test]
    fn a_message_being_written_keeps_its_arrow_keys() {
        let mut rt = molly(12);
        rt.update(|s, tx| {
            s.composer = rune::TextEdit::new("Two\nlines");
            tx.focus(crate::browser::COMPOSER_KEY, false);
        });
        rest(&mut rt);
        press(&mut rt, Key::Up);
        assert_eq!(rt.state.timeline_scrolled_up, None);
        rt.update(|s, _| s.composer = rune::TextEdit::new(""));
        rest(&mut rt);
        press(&mut rt, Key::Up);
        assert_eq!(rt.state.timeline_scrolled_up, Some(1));
    }

    #[test]
    fn the_keyboard_goes_with_the_page_and_typing_comes_back_to_the_box() {
        for turns in [2, 12, 80] {
            let mut rt = molly(turns);
            rt.update(|_, tx| tx.focus(crate::browser::COMPOSER_KEY, false));
            rest(&mut rt);
            press(&mut rt, Key::Up);
            let at = |rt: &mut Runtime<Molly>| {
                let on = Rc::new(RefCell::new(None));
                let seen = on.clone();
                rt.update(move |_, tx| *seen.borrow_mut() = tx.focused().map(str::to_owned));
                (0..turns).find(|&n| *on.borrow() == Some(focus_key(&rt.state.threads[0], n)))
            };
            let first = at(&mut rt).expect("a message has the keyboard");
            press(&mut rt, Key::Up);
            let up = first.saturating_sub(1);
            assert_eq!(at(&mut rt), Some(up), "of {turns}");
            press(&mut rt, Key::Down);
            assert_eq!(at(&mut rt), Some(up + 1), "of {turns}");
            for _ in up + 1..turns {
                press(&mut rt, Key::Down);
            }
            assert!(rt.state.composer.focused, "past the last is the box, of {turns}");
            // A letter has nowhere else to go from a message, and Space isn't one.
            press(&mut rt, Key::Up);
            for (text, now) in [(" ", ""), ("H", "H")] {
                let key = KeyEvent { key: Key::Text(text.into()), mods: Mods::default() };
                rt.update(move |s, tx| {
                    crate::shell::on_key(s, &key, tx);
                });
                rest(&mut rt);
                assert_eq!(rt.state.composer.text, now);
            }
            assert!(rt.state.composer.focused);
        }
    }

    #[test]
    fn what_is_pasted_goes_to_the_box_unless_something_is_over_it() {
        let mut rt = molly(2);
        rt.paste("tea");
        rest(&mut rt);
        assert_eq!((rt.state.composer.text.as_str(), rt.state.composer.focused), ("tea", true));
        rt.update(|s, tx| {
            tx.blur();
            s.open_palette();
        });
        rest(&mut rt);
        rt.update(|_, tx| tx.blur());
        rt.paste("cake");
        rest(&mut rt);
        assert_eq!(rt.state.composer.text, "tea");
    }
}
