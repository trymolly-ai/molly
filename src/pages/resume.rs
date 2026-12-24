//! Coming back to a chat: it's where it was left, or at the message whose answer came meanwhile.

use std::cell::{Cell, RefCell};
use std::rc::Rc;

use rune::{ScrollPos, Tx};

use super::chat::timeline_key;
use super::place::{LAND, message_key};
use super::trail;
use crate::state::Molly;
use crate::thread::ThreadStatus;

#[derive(Default)]
pub struct Resume {
    /// Where each chat was left, when that isn't its end: what was at the top, and how far under
    /// the top of the page.
    left: std::collections::HashMap<usize, (String, f32)>,
    /// The page moved since that was written down.
    moved: Rc<Cell<bool>>,
    /// The chat that was opened with an answer nobody had read.
    pub answered: Option<usize>,
}

impl Resume {
    pub(super) fn follow(&self) -> impl Fn(ScrollPos) + 'static {
        let moved = self.moved.clone();
        move |_| moved.set(true)
    }
}

impl Molly {
    /// Each poll: writes down where the page is, once it has moved.
    pub fn note_place(&mut self, tx: &mut Tx) {
        if !self.resume.moved.take() {
            return;
        }
        let Some(t) = self.current_thread() else { return };
        let id = t.id;
        if self.timeline_scrolled_up != Some(id) {
            self.resume.left.remove(&id);
            return;
        }
        let streams = self.settings.assistant_streaming;
        let history = t.history();
        let rows = history.rows(&t.items, trail::tail(t, streams));
        // A long chat only lays out what's near the page, so its first row there is the one to hold.
        let keys: Vec<_> = if rows.is_long() {
            self.rows_seen
                .as_ref()
                .filter(|(chat, _)| *chat == id)
                .and_then(|(_, seen)| rows.starts.get(seen.start))
                .map(|&at| trail::item_key(t, at, streams))
                .into_iter()
                .collect()
        } else {
            (0..history.said.len()).map(|n| message_key(self, t, n)).collect()
        };
        let tops = Rc::new(RefCell::new(Vec::new()));
        for key in keys {
            let tops = tops.clone();
            tx.read_layout(key.clone(), move |_: &mut Molly, rect, tx| {
                tx.live_only();
                tops.borrow_mut().extend(rect.map(|r| (key, r[1])));
            });
        }
        tx.read_layout(timeline_key(id), move |s: &mut Molly, page, tx| {
            tx.live_only();
            let Some(page) = page else { return };
            let mut tops = tops.take();
            let last = tops.iter().rposition(|(_, y)| *y <= page[1]).unwrap_or(0);
            if last < tops.len() {
                let (key, y) = tops.swap_remove(last);
                s.resume.left.insert(id, (key, y - page[1]));
            }
        });
    }
}

/// Chat `id` came on the page, at its end.
pub(super) fn arrive(s: &mut Molly, id: usize, tx: &mut Tx) {
    tx.live_only();
    let opened = s.resume.answered.take() == Some(id);
    let left = s.resume.left.get(&id).cloned();
    // A search says itself what to show.
    if s.message_match().is_some() {
        return;
    }
    let Some(t) = s.threads.iter().find(|t| t.id == id) else { return };
    // Back from a page over the chat, such as Settings, nothing opened it.
    let answered = opened || t.unread;
    let to = if !answered {
        left
    }
    // What the agent needs is at the end of the chat.
    else if t.status != ThreadStatus::Idle {
        None
    }
    // A short answer shows whole there too: the page can't go past the chat's end.
    else {
        t.history().said.len().checked_sub(1).map(|n| (message_key(s, t, n), LAND))
    };
    if let Some((key, at)) = to {
        tx.scroll_key_to(key, at);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::thread::{Item, Thread};
    use rune::{Env, Runtime};

    fn chat(id: usize, turns: usize) -> Thread {
        let mut t = Thread::new(id, format!("Chat {id}"), None);
        for n in 0..turns {
            turn(&mut t, n, 4);
        }
        t
    }

    fn turn(t: &mut Thread, n: usize, lines: usize) {
        t.push(Item::User {
            text: format!("Question {n}"),
            attachments: Vec::new(),
            context: Vec::new(),
            checkpoint: None,
        });
        t.push(Item::Assistant { text: "A line of the answer.\n\n".repeat(lines) });
    }

    /// Molly as `main` runs it, with chat 1 of `turns` messages on the page and a short chat 2.
    fn molly(turns: usize) -> Runtime<Molly> {
        let mut s = crate::tests::hermetic();
        crate::tests::agents_on(&mut s);
        s.threads.extend([chat(1, turns), chat(2, 2)]);
        s.active_thread = Some(1);
        let mut rt = Runtime::new(s, crate::shell::view, (1240.0, 780.0), Env::new(true, 1.0));
        rt.set_system_reduced_motion(true);
        rest(&mut rt);
        rt
    }

    fn rest(rt: &mut Runtime<Molly>) {
        for _ in 0..6 {
            rt.update(|s, tx| s.note_place(tx));
            rt.frame(0.05);
        }
    }

    fn open(rt: &mut Runtime<Molly>, id: usize) {
        rt.update(move |s, _| s.open_chat(id));
        rest(rt);
    }

    /// The questions on the page, and where.
    fn page(rt: &Runtime<Molly>) -> Vec<(String, i32)> {
        let page = rt.elements().into_iter().find(|e| e.key.as_deref() == Some(timeline_key(1).as_str())).unwrap().rect;
        let mut on: Vec<_> = rt
            .elements()
            .into_iter()
            .filter_map(|e| {
                Some((e.text.filter(|t| t.starts_with("Question "))?.to_string(), (e.rect[1] - page[1]).round() as i32))
            })
            .filter(|(_, y)| (0..page[3] as i32).contains(y))
            .collect();
        on.sort_by_key(|(_, y)| *y);
        on.dedup();
        on
    }

    // A short chat lays out every row, and a long one only those near the page.
    #[test]
    fn a_chat_left_halfway_is_still_there() {
        for turns in [12, 80] {
            let mut rt = molly(turns);
            rt.wheel(740.0, 300.0, 1230.0);
            rest(&mut rt);
            let was = page(&rt);
            assert!(!was.is_empty() && was.iter().all(|(q, _)| *q != format!("Question {}", turns - 1)));
            open(&mut rt, 2);
            open(&mut rt, 1);
            assert_eq!(page(&rt), was, "of {turns}, back from another chat");
            rt.update(|s, _| s.open_settings(crate::state::SettingsSection::General));
            rest(&mut rt);
            rt.update(|s, _| s.route = crate::state::Route::Chat);
            rest(&mut rt);
            assert_eq!(page(&rt), was, "of {turns}, back from Settings");
        }
    }

    #[test]
    fn a_chat_left_at_its_end_is_at_its_end_and_follows_what_comes() {
        for turns in [12, 80] {
            let mut rt = molly(turns);
            let was = page(&rt);
            open(&mut rt, 2);
            open(&mut rt, 1);
            assert_eq!(page(&rt), was, "of {turns}");
            rt.update(move |s, _| turn(&mut s.threads[0], 900, 1));
            rest(&mut rt);
            assert_eq!((page(&rt).last().unwrap().0.as_str(), rt.state.timeline_scrolled_up), ("Question 900", None));
        }
    }

    #[test]
    fn an_answer_that_came_meanwhile_is_read_from_its_start() {
        for turns in [12, 80] {
            let mut rt = molly(turns);
            open(&mut rt, 2);
            rt.update(|s, _| {
                turn(&mut s.threads[0], 900, 60);
                s.threads[0].unread = true;
            });
            open(&mut rt, 1);
            let on = page(&rt);
            assert_eq!(on.first().map(|(q, _)| q.as_str()), Some("Question 900"), "of {turns}: {on:?}");
            assert!(on[0].1 < 60, "{on:?}");
            assert_eq!(rt.state.timeline_scrolled_up, Some(1));
        }
    }

    #[test]
    fn a_short_answer_or_a_question_for_the_person_shows_the_end() {
        for turns in [12, 80] {
            let mut rt = molly(turns);
            for (lines, status) in [(1, ThreadStatus::Idle), (60, ThreadStatus::Working)] {
                open(&mut rt, 2);
                rt.update(move |s, _| {
                    turn(&mut s.threads[0], 900, lines);
                    s.threads[0].unread = true;
                    s.threads[0].status = status;
                });
                open(&mut rt, 1);
                assert_eq!(rt.state.timeline_scrolled_up, None, "of {turns}, {lines} lines");
            }
        }
    }
}
