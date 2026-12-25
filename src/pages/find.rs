//! Finding words in the chat on screen (⌘F): a small field over its corner, every match marked
//! where it's said, and the one being looked at brought into view, opening the steps it's in.

use std::collections::HashMap;

use rune::{El, Key, KeyEvent, Mods, TextEdit, TextHighlight, Tx, col, row};
use rune_kit::markdown::Rendered;
use rune_kit::search::Fold;
use rune_kit::{Case, Kit, Markdown};

use super::chat::{COLUMN_W, timeline_key};
use super::{timeline, trail};
use crate::draft_markdown::{Part, parts};
use crate::find_bar::{self, Found};
use crate::state::{Molly, Route};
use crate::theme::{self, MollyColors};
use crate::thread::{Item, Thread};

pub(crate) const FIELD: &str = "chat-find";
/// The match being looked at, to scroll to.
pub(crate) const NOW: &str = "chat-find-now";
const WIDTH: f32 = 320.0;
/// What the field takes at the top of the chat, so that the first message can scroll clear of it.
const ROOM: f32 = 2.0 * theme::GUTTER + 38.0;
/// The most words picked in the chat that fill the field by themselves.
const PICKED: usize = 80;

pub struct Find {
    pub chat: usize,
    pub field: TextEdit,
    /// The items that say it, in order, and how often each does.
    hits: Vec<(usize, usize)>,
    /// How long each item was and how often it said the words, so a chat that goes on, or words
    /// that grow by a letter, aren't looked for everywhere again.
    told: Vec<(usize, usize)>,
    /// What the answers show, read once: one more letter only looks through the words.
    read: HashMap<usize, Read>,
    total: usize,
    /// The match being looked at, among all of them.
    at: usize,
    /// The item the page was at when this opened, so looking starts from there.
    from: usize,
    /// What `hits` were found in.
    rev: u64,
    query: String,
}

/// An answer as it was written and as it's drawn: another can take its place at the same length.
struct Read {
    text: String,
    drawn: String,
    shows: Rendered,
}

/// What to mark in one item: the words, and which match in it is being looked at.
#[derive(Clone, Copy, Hash)]
pub(super) struct Marks<'a> {
    query: &'a str,
    now: Option<usize>,
}

impl Marks<'_> {
    /// An answer's Markdown, marked where what it shows says the words.
    pub fn on(self, words: Markdown) -> Markdown {
        words.mark_matches(self.query, Case::Folded(Fold::default()), self.now, NOW)
    }

    /// A message of the person's, which shows its words as they were written.
    pub fn over(self, message: El, k: &Kit) -> El {
        let mut n = 0;
        message.highlight_texts(|said| {
            Fold::default()
                .find(said, self.query)
                .into_iter()
                .map(|range| {
                    let now = self.now == Some(n);
                    n += 1;
                    let mark: TextHighlight = k.find_highlight(range, now);
                    if now { mark.key(NOW) } else { mark }
                })
                .collect::<Vec<_>>()
        })
    }
}

/// The words of a message, the person's or the agent's.
fn said(item: &Item) -> &str {
    match item {
        Item::User { text, .. } | Item::Assistant { text } => text,
        _ => "",
    }
}

/// How often what `item`, the chat's `i`th, shows says `query`.
fn count(i: usize, item: &Item, query: &str, read: &mut HashMap<usize, Read>) -> usize {
    match item {
        Item::User { text, .. } => parts(text)
            .into_iter()
            .map(|part| {
                Fold::default()
                    .find(
                        match part {
                            Part::Words(said) | Part::Code(said, _) => said,
                        },
                        query,
                    )
                    .len()
            })
            .sum(),
        Item::Assistant { text } => {
            // A formula's words are looked through only until it's drawn, so these are read each time.
            if read.get(&i).is_none_or(|r| r.text != *text) || rune_kit::math::may_have_math(text) {
                let drawn = crate::md_prep::prepare(text);
                let shows = Rendered::new(&drawn);
                read.insert(i, Read { text: text.clone(), drawn, shows });
            }
            let Read { drawn, shows, .. } = &read[&i];
            shows.find(drawn, query, Case::Folded(Fold::default())).len()
        }
        _ => 0,
    }
}

impl Find {
    /// Looks through the chat again. What's being looked at stays, or is the first from where the
    /// page was when the words are new.
    fn look(&mut self, t: &Thread) {
        let query = self.field.text.trim().to_owned();
        let new = query != self.query;
        if !new && self.rev == t.rev {
            return;
        }
        let was = self.now();
        // What didn't say the start of a word doesn't say more of it.
        let more = new && !self.query.is_empty() && query.starts_with(&self.query);
        (self.query, self.rev) = (query, t.rev);
        let told = std::mem::take(&mut self.told);
        self.told = if self.query.is_empty() {
            Vec::new()
        } else {
            t.items
                .iter()
                .enumerate()
                .map(|(i, item)| {
                    let long = said(item).len();
                    let known = told.get(i).filter(|(was, n)| *was == long && (!new || (more && *n == 0)));
                    (long, known.map_or_else(|| count(i, item, &self.query, &mut self.read), |(_, n)| *n))
                })
                .collect()
        };
        self.hits = self.told.iter().enumerate().filter(|(_, (_, n))| *n > 0).map(|(i, (_, n))| (i, *n)).collect();
        self.total = self.hits.iter().map(|(_, n)| n).sum();
        let before = |item: usize| self.hits.iter().take_while(|(i, _)| *i < item).map(|(_, n)| n).sum::<usize>();
        self.at = match was.filter(|_| !new) {
            Some((item, n)) => before(item) + n,
            None => before(self.from),
        }
        .min(self.total.saturating_sub(1));
    }

    /// The item that has the match being looked at, and which of its matches that is.
    fn now(&self) -> Option<(usize, usize)> {
        let mut left = self.at;
        for &(item, n) in &self.hits {
            if left < n {
                return Some((item, left));
            }
            left -= n;
        }
        None
    }
}

impl Molly {
    /// Finding in chat `id`, while that's the chat on screen.
    fn finding(&self, id: usize) -> Option<&Find> {
        self.find.as_ref().filter(|f| {
            f.chat == id && self.active_thread == Some(id) && self.route == Route::Chat && !self.board_showing()
        })
    }

    /// The room to leave over chat `id` for the field.
    pub(super) fn find_room(&self, id: usize) -> f32 {
        if self.finding(id).is_some() { ROOM } else { 0.0 }
    }

    /// The item a search brought into view, which opens the steps around it.
    pub(super) fn item_found(&self, id: usize) -> Option<usize> {
        self.message_match()
            .filter(|hit| hit.chat == id)
            .map(|hit| hit.item)
            .or_else(|| self.finding(id)?.now().map(|(item, _)| item))
    }

    pub(super) fn marks(&self, id: usize, item: usize) -> Option<Marks<'_>> {
        // What a search over every chat opened, marked the same way.
        if self.message_match().is_some_and(|hit| (hit.chat, hit.item) == (id, item)) {
            return Some(Marks { query: &self.search.query, now: Some(0) });
        }
        let find = self.finding(id).filter(|f| f.hits.binary_search_by_key(&item, |(i, _)| *i).is_ok())?;
        Some(Marks { query: &find.query, now: find.now().filter(|(i, _)| *i == item).map(|(_, n)| n) })
    }

    /// Opens the field over the chat on screen, or takes the caret back to it. `false` when there's
    /// no chat to look through.
    pub(crate) fn find_in_chat(&mut self, tx: &mut Tx) -> bool {
        let Some(t) =
            self.current_thread().filter(|t| self.route == Route::Chat && !self.board_showing() && !t.items.is_empty())
        else {
            return false;
        };
        let id = t.id;
        let picked = tx
            .text_selection()
            .map(|words| words.text().trim().to_owned())
            .filter(|words| !words.is_empty() && !words.contains('\n') && words.chars().count() <= PICKED);
        self.search = Default::default();
        if self.finding(id).is_some() {
            if let (Some(find), Some(words)) = (&mut self.find, picked) {
                find.field = TextEdit::new(&words);
            }
            tx.focus(FIELD, false);
            tx.select_all_text(FIELD);
            self.found(tx);
            return true;
        }
        // At the end of the chat, the latest match is the one to start from.
        let end = self.timeline_scrolled_up != Some(id);
        super::place::at_top(self, id, tx, move |s, item, tx| {
            super::place::keeping(s, id, tx, move |s, tx| {
                let from = if end { usize::MAX } else { item };
                s.find = Some(Find {
                    chat: id,
                    field: TextEdit::new(picked.unwrap_or_default()),
                    hits: Vec::new(),
                    told: Vec::new(),
                    read: HashMap::new(),
                    total: 0,
                    at: 0,
                    from,
                    rev: 0,
                    query: String::new(),
                });
                tx.focus_when_shown(FIELD, false);
                s.found(tx);
            });
        });
        true
    }

    fn close_find(&mut self, tx: &mut Tx) {
        let Some(chat) = self.find.as_ref().map(|f| f.chat) else { return };
        if tx.focus_within("chat-find-bar") {
            tx.focus(crate::browser::COMPOSER_KEY, false);
        }
        super::place::keeping(self, chat, tx, |s, _| s.find = None);
    }

    /// The words to find changed.
    fn found(&mut self, tx: &mut Tx) {
        let Some(find) = &mut self.find else { return };
        let Some(t) = self.threads.iter().find(|t| t.id == find.chat) else { return };
        find.look(t);
        self.show_found(tx);
    }

    /// Goes to the next match, or the one before, and round again from the end.
    pub(crate) fn step_find(&mut self, back: bool, tx: &mut Tx) -> bool {
        let Some(id) = self.active_thread.filter(|&id| self.finding(id).is_some()) else { return false };
        let (Some(find), Some(t)) = (&mut self.find, self.threads.iter().find(|t| t.id == id)) else { return false };
        find.look(t);
        if find.total > 0 {
            find.at = (find.at + if back { find.total - 1 } else { 1 }) % find.total;
        }
        self.show_found(tx);
        true
    }

    fn show_found(&mut self, tx: &mut Tx) {
        let Some((find, (item, _))) = self.find.as_ref().and_then(|f| Some((f, f.now()?))) else { return };
        let Some(t) = self.threads.iter().find(|t| t.id == find.chat) else { return };
        let page = timeline_key(find.chat);
        tx.release_stick_bottom(page.clone());
        match trail::row_key(t, item, self.settings.assistant_streaming) {
            // A long chat only builds the rows near the ones on screen: name the row first.
            Some(row) => tx.scroll_center_highlight_unless_visible_in(page, row, NOW),
            None => tx.scroll_center_unless_visible_in(page, NOW),
        }
    }

    /// Each poll: the chat's menu asked for the field, or more was said in the chat, or it's gone.
    pub fn sync_find(&mut self, tx: &mut Tx) -> bool {
        if std::mem::take(&mut self.find_asked) {
            return self.find_in_chat(tx);
        }
        let Some(find) = &mut self.find else { return false };
        let Some(t) = self.threads.iter().find(|t| t.id == find.chat) else {
            self.find = None;
            return true;
        };
        if find.rev == t.rev {
            return false;
        }
        find.look(t);
        true
    }
}

/// Before the field sees it: Esc puts it away, and ⇧ turns Enter round.
pub(crate) fn on_key(s: &mut Molly, ev: &KeyEvent, tx: &mut Tx) -> bool {
    if s.find.is_none() || s.overlay.is_some() || !tx.focus_within("chat-find-bar") {
        return false;
    }
    match ev.key {
        Key::Escape if ev.mods == Mods::default() => {
            s.close_find(tx);
            true
        }
        Key::Enter if ev.mods == (Mods { shift: true, ..Mods::default() }) => s.step_find(true, tx),
        _ => false,
    }
}

/// Esc from anywhere else in the chat.
pub(crate) fn escape(s: &mut Molly, tx: &mut Tx) -> bool {
    let open = s.active_thread.is_some_and(|id| s.finding(id).is_some());
    if open {
        s.close_find(tx);
    }
    open
}

pub(super) fn bar(s: &Molly, t: &Thread, k: &Kit, mc: &MollyColors) -> Option<El> {
    let find = s.finding(t.id)?;
    let found = (!find.query.is_empty()).then_some(Found { at: Some(find.at), total: find.total });
    let field = crate::rail::search_input(&find.field)
        .label("Find in this chat")
        .placeholder("Find in this chat")
        .on_edit(|s: &mut Molly| &mut s.find.as_mut().expect("the field shows while finding").field)
        .on_change(|s: &mut Molly, tx| s.found(tx))
        .on_submit(|s: &mut Molly, tx| {
            s.step_find(false, tx);
        })
        .build(k)
        .key(FIELD);
    // Over the chat it is a small card, so the bar itself is the field.
    let bar = find_bar::bar(
        "chat-find",
        field,
        found,
        k,
        mc,
        |s, on, tx| {
            s.step_find(!on, tx);
        },
        Molly::close_find,
    );
    let bar = crate::motion::piece(find_bar::floating(bar, mc)).key("chat-find-card").max_w(WIDTH);
    Some(
        col()
            .key("chat-find-dock")
            .pin(Some(0.0), Some(theme::GUTTER), Some(0.0), None)
            .items_center()
            .child(row().w_full().max_w(COLUMN_W).px(timeline::SIDE_INSET).justify_end().child(bar)),
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use rune::{Env, Runtime};

    const CMD: Mods = Mods { cmd: true, shift: false, alt: false, ctrl: false, logo: false };

    /// Molly with a chat of `turns` questions about apples, each with an answer about pears.
    fn molly(turns: usize) -> Runtime<Molly> {
        let mut s = crate::tests::hermetic();
        crate::tests::agents_on(&mut s);
        let mut t = Thread::new(1, "Fruit".into(), None);
        for n in 0..turns {
            t.push(Item::User {
                text: format!("Is apple {n} ripe?"),
                attachments: Vec::new(),
                context: Vec::new(),
                checkpoint: None,
            });
            t.push(Item::Assistant {
                text: format!(
                    "It is. The **pear** beside `pear_{n}` isn't:\n\n- one\n- two\n\n```rust\nlet pear = {n};\n```"
                ),
            });
        }
        s.threads.push(t);
        s.active_thread = Some(1);
        let mut rt = Runtime::new(s, crate::shell::view, (1240.0, 780.0), Env::new(true, 1.0));
        rt.on_key = Some(crate::shell::on_key);
        rt.set_system_reduced_motion(true);
        rest(&mut rt);
        rt
    }

    fn rest(rt: &mut Runtime<Molly>) {
        for _ in 0..8 {
            rt.frame(0.05);
        }
    }

    /// As the window hands Molly a key: before the field, then to it.
    fn press(rt: &mut Runtime<Molly>, key: Key, mods: Mods) {
        let ev = KeyEvent { key, mods };
        let taken = std::rc::Rc::new(std::cell::Cell::new(false));
        let (took, first) = (taken.clone(), ev.clone());
        rt.update(move |s, tx| took.set(crate::shell::on_key_capture(s, &first, tx)));
        if !taken.get() {
            rt.key(ev);
        }
        rest(rt);
    }

    fn write(rt: &mut Runtime<Molly>, words: &str) {
        press(rt, Key::Text(words.into()), Mods::default());
    }

    fn count(rt: &Runtime<Molly>) -> String {
        rt.elements()
            .into_iter()
            .find(|e| e.key.as_deref() == Some("chat-find-count"))
            .and_then(|e| e.text.clone())
            .unwrap_or_default()
    }

    fn at(rt: &Runtime<Molly>) -> (usize, usize) {
        rt.state.find.as_ref().unwrap().now().unwrap()
    }

    /// Whether item `i` is on the page and clear of the field.
    fn seen(rt: &Runtime<Molly>, i: usize) -> bool {
        let page = rt.elements().into_iter().find(|e| e.key.as_deref() == Some(timeline_key(1).as_str())).unwrap().rect;
        let key = [format!("item-1-{i}"), format!("history-1-{i}")];
        rt.elements()
            .into_iter()
            .filter(|e| key.iter().any(|key| e.path.contains(key)))
            .any(|e| e.rect[1] >= page[1] + ROOM - theme::GUTTER && e.rect[1] < page[1] + page[3])
    }

    #[test]
    fn it_goes_through_every_match_in_questions_and_answers_and_round_again() {
        for turns in [3, 80] {
            let mut rt = molly(turns);
            press(&mut rt, Key::Command('f'), CMD);
            assert!(rt.state.find.as_ref().unwrap().field.focused, "ready to type in");
            write(&mut rt, "PEAR");
            assert_eq!(count(&rt), format!("{} of {}", turns * 3, turns * 3), "from the end of a chat, its last match");
            assert_eq!(at(&rt), (turns * 2 - 1, 2));
            press(&mut rt, Key::Enter, Mods::default());
            assert_eq!((count(&rt), at(&rt)), (format!("1 of {}", turns * 3), (1, 0)), "and round to the first");
            assert!(seen(&rt, 1), "of {turns}");
            press(&mut rt, Key::Enter, Mods { shift: true, ..Mods::default() });
            assert_eq!(at(&rt), (turns * 2 - 1, 2));
            assert!(seen(&rt, turns * 2 - 1), "of {turns}");
            press(&mut rt, Key::Command('g'), CMD);
            assert_eq!(at(&rt), (1, 0));
        }
    }

    #[test]
    fn the_first_message_is_clear_of_the_field() {
        for turns in [3, 80] {
            let mut rt = molly(turns);
            press(&mut rt, Key::Command('f'), CMD);
            write(&mut rt, "apple 0");
            assert_eq!(count(&rt), "1 of 1");
            assert!(seen(&rt, 0), "of {turns}");
        }
    }

    #[test]
    fn it_says_when_there_is_nothing_and_escape_gives_back_the_box() {
        let mut rt = molly(3);
        press(&mut rt, Key::Command('f'), CMD);
        write(&mut rt, "plum");
        assert_eq!(count(&rt), "No matches");
        press(&mut rt, Key::Enter, Mods::default());
        press(&mut rt, Key::Escape, Mods::default());
        assert!(rt.state.find.is_none() && rt.find("chat-find-bar").is_none());
        assert!(rt.state.composer.focused);
    }

    #[test]
    fn what_is_being_looked_at_stays_as_the_chat_goes_on() {
        let mut rt = molly(3);
        press(&mut rt, Key::Command('f'), CMD);
        write(&mut rt, "pear");
        press(&mut rt, Key::Enter, Mods::default());
        press(&mut rt, Key::Enter, Mods::default());
        rt.update(|s, tx| {
            s.threads[0].push(Item::Assistant { text: "One more pear.".into() });
            s.sync_find(tx);
        });
        rest(&mut rt);
        assert_eq!((count(&rt), at(&rt)), ("2 of 10".into(), (1, 1)));
    }

    #[test]
    fn a_chat_with_nothing_said_and_another_chat_have_no_field() {
        let mut rt = molly(3);
        rt.update(|s, _| s.threads.push(Thread::new(2, "New".into(), None)));
        press(&mut rt, Key::Command('f'), CMD);
        assert!(rt.find("chat-find-bar").is_some());
        rt.update(|s, _| s.open_chat(2));
        rest(&mut rt);
        assert!(rt.find("chat-find-bar").is_none());
        press(&mut rt, Key::Command('f'), CMD);
        assert_eq!(rt.state.overlay, Some(crate::state::Overlay::CommandPalette), "search looks everywhere instead");
    }

    #[test]
    fn the_chats_menu_opens_it_too() {
        let mut rt = molly(3);
        rt.update(|s, tx| {
            s.find_asked = true;
            assert!(s.sync_find(tx));
        });
        rest(&mut rt);
        write(&mut rt, "apple 1");
        assert_eq!(count(&rt), "1 of 1");
    }

    #[test]
    fn opening_it_moves_nothing_being_read() {
        for turns in [30, 80] {
            let mut rt = molly(turns);
            rt.wheel(740.0, 300.0, 900.0);
            rest(&mut rt);
            let place = |rt: &Runtime<Molly>| {
                let mut on: Vec<_> = rt
                    .elements()
                    .into_iter()
                    .filter(|e| e.text.as_deref().is_some_and(|t| t.starts_with("Is apple")))
                    .map(|e| (e.text.clone(), e.rect[1]))
                    .collect();
                on.sort_by(|a, b| a.1.total_cmp(&b.1));
                on.into_iter().find(|(_, y)| *y > 200.0)
            };
            let was = place(&rt);
            press(&mut rt, Key::Command('f'), CMD);
            assert_eq!(place(&rt), was, "of {turns}");
            press(&mut rt, Key::Escape, Mods::default());
            assert_eq!(place(&rt), was, "of {turns}, put away");
        }
    }

    #[test]
    fn another_answer_as_long_as_the_last_is_read_again() {
        let answer = |t: &mut Thread, text: &str| {
            t.items = vec![Item::Assistant { text: text.into() }];
            t.touch();
        };
        let mut t = Thread::new(1, "Clock".into(), None);
        let mut find = Find {
            chat: 1,
            field: TextEdit::new("done"),
            hits: Vec::new(),
            told: Vec::new(),
            read: HashMap::new(),
            total: 0,
            at: 0,
            from: 0,
            rev: 0,
            query: String::new(),
        };
        answer(&mut t, "It is done.");
        find.look(&t);
        assert_eq!(find.total, 1);
        // The person goes back and asks again, with the field still open.
        t.items.clear();
        t.touch();
        find.look(&t);
        answer(&mut t, "It has bugs");
        find.look(&t);
        assert_eq!(find.total, 0, "the words of the answer that's gone");
        find.field = TextEdit::new("bugs");
        find.look(&t);
        assert_eq!(find.total, 1, "the words of the one that's there");
    }
}
