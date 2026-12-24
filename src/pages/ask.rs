//! What an agent waits for, asked on the chat box: a question with its answers under it, or a
//! permission with all of what it's for. The conversation leaves both to it, so the next thing to
//! do is always in one place, and the box under it takes an answer in the person's own words.
//!
//! One thing is asked at a time. A chat that waits for several says "1 of 3", and the arrows go
//! between them. "Answer later" folds it to a line.

use std::collections::HashSet;

use rune::{El, Icon, ScrollSpec, TextStyle, col, el, icon, row};
use rune_kit::Kit;

use super::choices;
use crate::agent::forms::draft_key;
use crate::icons;
use crate::overlays::dialogs::quiet_labeled;
use crate::state::Molly;
use crate::streamer::{self, one_line, text};
use crate::theme::{self, MollyColors};
use crate::thread::{
    ApprovalState, FieldKind, FieldOption, FieldValue, FormField, FormState, Item, Thread, ThreadStatus,
};

/// Where a chat's person is in what's asked.
#[derive(Default)]
pub struct View {
    request: String,
    /// The question of the request they went to, when it isn't the next one without an answer.
    page: Option<usize>,
    /// The questions of the request that have their answer.
    done: HashSet<usize>,
    later: bool,
    gone: Option<Gone>,
}

/// The last answer, while it stays to show what was pressed. The agent has it already.
struct Gone {
    page: usize,
    picks: Vec<String>,
    /// When it was pressed. A press doesn't have the time, so the next poll sets it.
    since: Option<f64>,
    /// How much the chat held then.
    items: usize,
}

/// What a chat asks now, for a person whose hands are already busy.
pub struct Now {
    request: String,
    page: usize,
    /// Its chat is on screen.
    seen: bool,
    /// It has just come into sight, so a press was meant for what was there before, until then.
    fresh: Option<f64>,
    /// When the menu of its other answers was opened.
    menu: Option<f64>,
}

/// Longer than a second click takes, and shorter than reading a question.
const FRESH: f64 = 0.3;

/// Longer than two presses of Return in a hurry take.
const SECOND_KEY: f64 = 0.5;

/// Long enough to see what the press did, and no longer.
const STAYS: f64 = 0.45;
/// How little of that is enough once the agent goes on.
const SEEN: f64 = 0.2;
const WAKE: rune::WakeKey = rune::WakeKey::new(0x6d6f_6c6c_7961_736b);

/// Called from `poll`: lets what was answered make way for the work, and what an agent asks grow
/// out of the box. What an agent sends lands at once by default.
pub(crate) fn tick(s: &mut Molly, now: f64, tx: &mut rune::Tx) -> bool {
    let (mut left, mut next) = (false, f64::INFINITY);
    let threads = &s.threads;
    s.asks.retain(|id, v| {
        let Some(gone) = v.gone.as_mut() else { return true };
        let since = *gone.since.get_or_insert(now);
        // The agent went on already, so what it asked is old news.
        let moved = threads.iter().find(|t| t.id == *id).is_none_or(|t| t.items.len() > gone.items);
        let until = since + if moved { SEEN } else { STAYS };
        if now + 0.005 >= until {
            left = true;
            return false;
        }
        next = next.min(until - now);
        true
    });
    // What takes the place of an answer that leaves may be another chat's question, asked long ago.
    if left {
        for one in s.asked_now.values_mut() {
            one.fresh = Some(now + FRESH);
        }
    }
    // Molly's own questions for an agent don't come with its events, so its chat waits from here.
    let waits: Vec<usize> = s
        .threads
        .iter()
        .filter(|t| t.status == ThreadStatus::Working && t.has_pending_approval())
        .map(|t| t.id)
        .collect();
    for id in waits {
        s.refresh_thread_status(id);
        left = true;
    }
    let on_screen = if s.route != crate::state::Route::Chat {
        Vec::new()
    } else {
        s.split_chats().unwrap_or_else(|| s.active_thread.into_iter().collect())
    };
    let now_asked: Vec<(usize, Option<(String, usize)>)> = s
        .threads
        .iter()
        .map(|t| {
            (
                t.id,
                (t.status == ThreadStatus::Waiting && !t.archived)
                    .then(|| current(s, t))
                    .flatten()
                    .map(|a| (a.request.to_owned(), a.page)),
            )
        })
        .collect();
    for (id, asked) in now_asked {
        // What's being written is about what was asked as it was begun, and about nothing that comes after.
        if s.writes(id) {
            s.written_for.entry(id).or_insert_with(|| asked.clone());
        } else {
            s.written_for.remove(&id);
        }
        let Some((request, page)) = asked else {
            s.asked_now.remove(&id);
            continue;
        };
        let one = s.asked_now.entry(id).or_insert_with(|| Now {
            request: String::new(),
            page: 0,
            seen: false,
            fresh: None,
            menu: None,
        });
        let from = s.threads.iter().find(|t| t.id == id).and_then(|t| t.delegated_from);
        let seen = on_screen.contains(&id) || from.is_some_and(|from| on_screen.contains(&from));
        if one.request != request || one.page != page || seen && !one.seen {
            *one = Now { request, page, seen, fresh: Some(now + FRESH), menu: None };
        }
        one.seen = seen;
        match one.fresh {
            Some(until) if now + 0.005 >= until => one.fresh = None,
            Some(until) => next = next.min(until - now),
            None => {}
        }
    }
    if next.is_finite() {
        tx.wake_after_key(WAKE, std::time::Duration::from_secs_f64(next));
    }
    // What the open menu answers can be answered elsewhere, or taken back.
    if let Some(crate::state::Overlay::Answers(at)) = s.overlay
        && at.asked(s).is_none()
    {
        (s.overlay, left) = (None, true);
    }
    // In the order they came, so what's shown on another chat's box never changes under a press.
    let mut asking: Vec<_> = s
        .threads
        .iter()
        .filter(|t| t.status == ThreadStatus::Waiting && !t.archived)
        .filter_map(|t| Some((t.id, open(t).first()?.request.to_owned())))
        .collect();
    asking.sort_by_key(|(id, _)| s.asking.iter().position(|(was, _)| was == id).unwrap_or(usize::MAX));
    let news = asking != s.asking;
    if news {
        s.asking = asking;
    }
    if (left || news) && !s.reduced_motion_seen.get() {
        tx.animated();
    }
    left
}

/// One thing asked: a permission, or question `page` of a form.
#[derive(Clone, Copy)]
struct Asked<'a> {
    item: &'a Item,
    request: &'a str,
    page: usize,
}

impl<'a> Asked<'a> {
    fn question(&self) -> Option<&'a FormField> {
        self.item.questions()?.get(self.page)
    }
}

/// Everything a chat waits for, in the order it came.
fn open(t: &Thread) -> Vec<Asked<'_>> {
    let from = t.items.iter().rposition(|i| matches!(i, Item::User { .. })).unwrap_or(0);
    t.items[from..]
        .iter()
        .filter(|i| i.asked_on_box())
        .flat_map(|item| {
            let request = match item {
                Item::Approval { request_id, .. } | Item::Form { request_id, .. } => request_id.as_str(),
                _ => "",
            };
            (0..item.questions().map_or(1, <[_]>::len)).map(move |page| Asked { item, request, page })
        })
        .collect()
}

/// The permission the chat's box asks for now.
pub(super) fn permission<'a>(s: &Molly, t: &'a Thread) -> Option<&'a Item> {
    let open = open(t);
    open.get(showing(s, t.id, &open)).map(|a| a.item).filter(|i| matches!(i, Item::Approval { .. }))
}

/// Whether the chat's box has something to ask, or shows what was just answered.
pub(super) fn asks(s: &Molly, t: &Thread) -> bool {
    asks_itself(s, t) || (!t.archived && from_agent(s, t).is_some())
}

fn asks_itself(s: &Molly, t: &Thread) -> bool {
    !t.archived && (!open(t).is_empty() || gone(s, t).is_some())
}

/// The chat of an agent `t` started, when what it asks can be answered from `t`'s own box with a
/// press. What takes words or several answers is asked in its own chat, and so is all it asks
/// while that chat is on screen beside this one, or after it was put off.
fn from_agent<'a>(s: &'a Molly, t: &Thread) -> Option<&'a Thread> {
    if s.board_showing() {
        return None;
    }
    s.threads
        .iter()
        .filter(|c| c.delegated_from == Some(t.id) && asks_itself(s, c) && answers_from_afar(s, c))
        .min_by_key(|c| {
            (gone(s, c).is_none(), s.asking.iter().position(|(id, _)| *id == c.id).unwrap_or(usize::MAX), c.id)
        })
}

fn answers_from_afar(s: &Molly, c: &Thread) -> bool {
    let pressed = |a: &Asked| match (a.item, a.question()) {
        // A plan is read in the conversation it's in.
        (Item::Approval { tool, .. }, _) => tool != "ExitPlanMode",
        (_, Some(field)) => matches!(field.kind, FieldKind::Choice { .. }),
        _ => false,
    };
    !s.asks.get(&c.id).is_some_and(|v| v.later)
        && s.split_chats().is_none_or(|open| !open.contains(&c.id))
        && !s.remote_blocked(c.id)
        && open(c).iter().all(pressed)
        && gone(s, c).is_none_or(|(a, _)| pressed(&a))
}

/// Brings back what agent chat `id` asks where it was put off, or opens the chat to answer there.
pub(super) fn answer_agent(s: &mut Molly, id: usize) {
    let put_off = s
        .threads
        .iter()
        .find(|c| c.id == id)
        .filter(|_| s.asks.get(&id).is_some_and(|v| v.later))
        .and_then(|c| open(c).first().map(|a| a.request.to_owned()));
    if let Some(request) = put_off {
        s.put_off(id, &request, false);
        if s.threads.iter().find(|c| c.id == id).is_some_and(|c| answers_from_afar(s, c)) {
            return;
        }
    }
    s.open_chat(id);
}

/// What was just answered, with nothing asked after it.
fn gone<'a>(s: &'a Molly, t: &'a Thread) -> Option<(Asked<'a>, &'a Gone)> {
    let view = s.asks.get(&t.id)?;
    let gone = view.gone.as_ref()?;
    let item = t.items.iter().rev().find(|i| match i {
        Item::Approval { request_id, state, .. } => *request_id == view.request && *state != ApprovalState::Expired,
        Item::Form { request_id, state, .. } => *request_id == view.request && *state != FormState::Expired,
        _ => false,
    })?;
    Some((Asked { item, request: &view.request, page: gone.page }, gone))
}

/// Which of them shows: where the person went, or the first without an answer.
fn showing(s: &Molly, thread: usize, open: &[Asked]) -> usize {
    let first = |request: &str, done: &HashSet<usize>| {
        open.iter().position(|a| a.request == request && !done.contains(&a.page))
    };
    s.asks
        .get(&thread)
        .and_then(|v| match v.page {
            Some(page) => open.iter().position(|a| a.request == v.request && a.page == page),
            None => first(&v.request, &v.done),
        })
        .unwrap_or(0)
}

/// What the box would answer now, unless it's put off.
fn current<'a>(s: &Molly, t: &'a Thread) -> Option<Asked<'a>> {
    if s.asks.get(&t.id).is_some_and(|v| v.later) {
        return None;
    }
    let open = open(t);
    open.get(showing(s, t.id, &open)).copied()
}

/// The answers a few numbers stand for: "2", or "1 3" where several go together.
fn numbered(field: &FormField, typed: &str) -> Vec<usize> {
    let (FieldKind::Choice { options } | FieldKind::Multi { options, .. }) = &field.kind else { return Vec::new() };
    let mut picks = Vec::new();
    for part in typed.split([' ', ',']).filter(|p| !p.is_empty()) {
        match part.parse::<usize>() {
            Ok(n) if (1..=options.len()).contains(&n) => {
                if !picks.contains(&(n - 1)) {
                    picks.push(n - 1)
                }
            }
            _ => return Vec::new(),
        }
    }
    if picks.len() > 1 && !matches!(field.kind, FieldKind::Multi { .. }) {
        picks.clear();
    }
    picks
}

/// Whether what's in chat `id`'s box is an answer. Files make it a message, since an answer can't
/// take them along, and so does having begun it before this was asked.
pub(crate) fn takes(s: &Molly, id: usize, typed: &str) -> bool {
    let Some(asked) = waiting(s, id) else { return false };
    let meant = s.written_for.get(&id).is_none_or(|about| {
        about.as_ref().is_some_and(|(request, page)| (request.as_str(), *page) == (asked.request, asked.page))
    });
    meant && asked.question().is_some_and(|field| field.open || !numbered(field, typed).is_empty())
}

/// The first answer the number in the open chat's box picks, by its row's key.
pub(super) fn reached(s: &Molly) -> Option<String> {
    if !takes(s, s.active_thread?, &s.composer.text) {
        return None;
    }
    let asked = waiting(s, s.active_thread?)?;
    let first = numbered(asked.question()?, &s.composer.text).into_iter().next()?;
    Some(answer_key(asked.request, asked.page, first))
}

fn answer_key(request: &str, page: usize, n: usize) -> String {
    format!("ask-{request}-{page}-{n}")
}

/// How much of a list of rows shows in `tall`, when it's longer: up to the middle of a row, so the
/// cut says there's more.
fn cut(rows: impl Iterator<Item = f32>, tall: f32) -> f32 {
    let (mut top, mut at) = (0.0, None);
    for h in rows {
        if top + h / 2.0 <= tall {
            at = Some(top + h / 2.0);
        }
        top += h + theme::ITEM_GAP;
    }
    if top - theme::ITEM_GAP <= tall { tall } else { at.unwrap_or(tall) }
}

/// Whether chat `id`'s send key has an answer to send with nothing written: the ones ticked.
pub(super) fn ticks(s: &Molly, id: usize) -> bool {
    waiting(s, id).is_some_and(|a| {
        a.question()
            .is_some_and(|f| matches!(f.kind, FieldKind::Multi { .. }) && !s.ticked(id, a.request, f).is_empty())
    })
}

/// What chat `id`'s box would answer if it were sent.
fn waiting(s: &Molly, id: usize) -> Option<Asked<'_>> {
    let bare = if s.active_thread == Some(id) {
        s.composer_files.is_empty() && s.composer_context.is_empty()
    } else {
        s.drafts.get(&Some(id)).is_none_or(|d| d.attachments.is_empty() && d.context.is_empty())
    };
    if !bare || s.remote_blocked(id) {
        return None;
    }
    current(s, s.threads.iter().find(|t| t.id == id)?)
}

/// What the box says it takes, while a question waits for the person's own words.
pub(super) fn placeholder(s: &Molly, id: usize) -> Option<&'static str> {
    let field = s.threads.iter().find(|t| t.id == id).and_then(|t| current(s, t))?.question()?;
    let chosen = !matches!(field.kind, FieldKind::Text { .. });
    (field.open && takes(s, id, "")).then_some(if chosen { "Or write your own answer" } else { "Write your answer" })
}

impl Molly {
    /// Whether something is being written in one of chat `id`'s boxes.
    fn writes(&self, id: usize) -> bool {
        let window = self.window_text.get(&format!("chat-{id}")).map(|edit| edit.text.as_str());
        self.box_draft(id).into_iter().chain(window).any(|text| !text.trim().is_empty())
    }

    /// Whether `request` came so lately that a press was meant for what it took the place of.
    pub(crate) fn too_soon(&self, thread: usize, request: &str) -> bool {
        self.asked_now.get(&thread).is_some_and(|now| now.request == request && now.fresh.is_some())
    }

    /// Opens or closes the other answers to what's asked `at`.
    pub(crate) fn toggle_answers(&mut self, at: super::choices::At, clock: f64) {
        self.toggle_overlay(crate::state::Overlay::Answers(at));
        if let Some(now) = self.asked_now.get_mut(&at.chat()) {
            now.menu = Some(clock);
        }
    }

    /// Whether that menu opened so lately that a press was still meant for what opened it.
    pub(crate) fn answers_just_opened(&self, at: super::choices::At, clock: f64) -> bool {
        self.asked_now.get(&at.chat()).and_then(|now| now.menu).is_some_and(|opened| clock < opened + SECOND_KEY)
    }

    fn ask_view(&mut self, thread: usize, request: &str) -> &mut View {
        let view = self.asks.entry(thread).or_default();
        if view.request != request {
            *view = View { request: request.to_owned(), ..View::default() };
        }
        view
    }

    /// Answers chat `id`'s question with what's typed in its box: a number for one of the answers
    /// offered, words of their own, or nothing when what's ticked is the answer. `false` when it's a message like any other.
    pub(crate) fn answer_typed(&mut self, id: usize, typed: &str) -> bool {
        let typed = typed.trim();
        if self.draft_protection(Some(id)).is_some()
            || !(if typed.is_empty() { ticks(self, id) } else { takes(self, id, typed) })
        {
            return false;
        }
        let Some(asked) = waiting(self, id) else { return false };
        let Some(field) = asked.question().cloned() else { return false };
        let (request, page) = (asked.request.to_owned(), asked.page);
        if typed.is_empty() {
            self.next_question(id, &request, page);
            return true;
        }
        let picks = numbered(&field, typed);
        let words = |options: &[FieldOption]| picks.iter().map(|&n| options[n].value.clone()).collect::<Vec<_>>();
        let value = match &field.kind {
            FieldKind::Choice { options } => FieldValue::Text(words(options).pop().unwrap_or_else(|| typed.to_owned())),
            // Words of their own go with what's ticked.
            FieldKind::Multi { options, .. } => FieldValue::List(if picks.is_empty() {
                let mut ticked = self.ticked(id, &request, &field);
                ticked.retain(|v| options.iter().any(|o| &o.value == v));
                ticked.push(typed.to_owned());
                ticked
            } else {
                words(options)
            }),
            _ => FieldValue::Text(typed.to_owned()),
        };
        self.answer_question(id, &request, page, &field.key, value);
        true
    }

    fn ticked(&self, thread: usize, request: &str, field: &FormField) -> Vec<String> {
        match self
            .form_drafts
            .get(&draft_key(thread, request))
            .and_then(|d| d.values.get(&field.key))
            .or(field.default.as_ref())
        {
            Some(FieldValue::List(list)) => list.clone(),
            Some(FieldValue::Text(one)) => vec![one.clone()],
            _ => Vec::new(),
        }
    }

    fn answer_question(&mut self, thread: usize, request: &str, page: usize, key: &str, value: FieldValue) {
        self.set_form_value(thread, request, key, value);
        self.next_question(thread, request, page);
    }

    /// Gives the keyboard back to the box chat `thread` was answered on, its own or that of the chat
    /// that started it, once what was pressed is going: the next request is a Shift+Tab away, and typing writes a message.
    fn back_to_box(&mut self, thread: usize) {
        let here = self.active_thread.is_some_and(|on| {
            on == thread || self.threads.iter().any(|t| t.id == thread && t.delegated_from == Some(on))
        });
        if here && self.route == crate::state::Route::Chat && !self.board_showing() {
            self.focus_composer_soon();
        }
    }

    /// Reads out the question that took another's place: it did so away from the keyboard.
    fn read_question(&mut self, thread: usize) {
        let asked = self.threads.iter().find(|t| t.id == thread).and_then(|t| current(self, t)?.question());
        if let Some(words) = asked.map(|field| crate::activity::plain(&field.title)) {
            self.say(words);
        }
    }

    /// Question `page` has its answer: on to the next one, or off with them all.
    fn next_question(&mut self, thread: usize, request: &str, page: usize) {
        self.back_to_box(thread);
        let Some(count) = self.pending_form(thread, request).and_then(Item::questions).map(<[_]>::len) else { return };
        let view = self.ask_view(thread, request);
        view.done.insert(page);
        view.page = None;
        if view.done.len() < count {
            return self.read_question(thread);
        }
        let field = self.pending_form(thread, request).and_then(Item::questions).and_then(|q| q.get(page)).cloned();
        let picks = field.map(|f| self.ticked(thread, request, &f)).unwrap_or_default();
        self.submit_form(thread, request);
        // An answer that can't go, such as too many of them, is asked for again.
        let wrong = self.form_drafts.get(&draft_key(thread, request)).map(|d| d.errors.clone()).unwrap_or_default();
        let bad: Vec<usize> = self
            .pending_form(thread, request)
            .and_then(Item::questions)
            .into_iter()
            .flatten()
            .enumerate()
            .filter(|(_, f)| wrong.contains_key(&f.key))
            .map(|(at, _)| at)
            .collect();
        if bad.is_empty() {
            self.stay(thread, request, page, picks);
        } else {
            self.ask_view(thread, request).done.retain(|at| !bad.contains(at));
        }
    }

    /// Keeps what was just answered on the box a moment, with what was pressed.
    fn stay(&mut self, thread: usize, request: &str, page: usize, picks: Vec<String>) {
        let items = self.threads.iter().find(|t| t.id == thread).map_or(0, |t| t.items.len());
        self.asks.insert(
            thread,
            View {
                request: request.to_owned(),
                gone: Some(Gone { page, picks, since: None, items }),
                ..View::default()
            },
        );
    }

    /// Answers a permission asked on the box.
    pub(super) fn permit(&mut self, thread: usize, request: &str, option: &str) {
        self.back_to_box(thread);
        self.answer_approval(thread, request, option);
        self.stay(thread, request, 0, vec![option.to_owned()]);
    }

    /// Puts off what chat `id` asks first (a scene's way to press "Answer later").
    pub(crate) fn put_off_first(&mut self, id: usize) {
        let Some(request) =
            self.threads.iter().find(|t| t.id == id).and_then(|t| open(t).first().map(|a| a.request.to_owned()))
        else {
            return;
        };
        self.put_off(id, &request, true);
    }

    fn put_off(&mut self, thread: usize, request: &str, later: bool) {
        self.back_to_box(thread);
        self.ask_view(thread, request).later = later;
    }
}

/// How much of the window what's asked may take before it scrolls.
const SHARE: f32 = 0.42;
/// The narrowest sketch worth putting beside another.
const SKETCH_W: f32 = 150.0;
const SKETCH_H: f32 = 132.0;
const NUMBER: f32 = 20.0;

/// How wide what's asked is over a box `width` points across.
fn inside(width: f32) -> f32 {
    (width - 2.0 * super::timeline::SIDE_INSET).min(super::chat::COMPOSER_W)
        - 2.0 * (theme::RADIUS_TRAY + theme::GUTTER + 4.0)
}

/// What chat `t` waits for, for the strip over its box, which is `width` points across at most and
/// holds `typed`. With nothing to ask itself, it passes on what an agent it started asks.
pub(crate) fn line(s: &Molly, t: &Thread, width: f32, typed: &str, k: &Kit, mc: &MollyColors) -> Option<El> {
    if t.archived {
        return None;
    }
    if asks_itself(s, t) {
        return draw(s, t, false, width, typed, k, mc);
    }
    from_agent(s, t).and_then(|c| draw(s, c, true, width, "", k, mc))
}

/// `afar`: drawn on the box of the chat that started `t`, which says who asks.
fn draw(s: &Molly, t: &Thread, afar: bool, width: f32, typed: &str, k: &Kit, mc: &MollyColors) -> Option<El> {
    let open = open(t);
    let at = showing(s, t.id, &open);
    // The next thing asked never waits for the last one to go.
    let gone = if open.is_empty() { gone(s, t) } else { None };
    let asked = gone.as_ref().map(|(asked, _)| *asked).or_else(|| open.get(at).copied())?;
    let picks = gone.map(|(_, gone)| gone.picks.as_slice());
    let (id, field) = (t.id, asked.question());
    let title = match (asked.item, field) {
        (Item::Form { message, fields, .. }, Some(_)) if fields.len() == 1 && !message.trim().is_empty() => {
            crate::activity::plain(message)
        }
        (_, Some(field)) => crate::activity::plain(&field.title),
        (Item::Approval { tool, summary, diffs, .. }, _) => choices::asks(tool, summary, diffs).0,
        _ => return None,
    };
    let key = match asked.item {
        Item::Approval { .. } => format!("approval-{}", asked.request),
        _ => format!("ask-{}-{}", asked.request, asked.page),
    };
    let request = asked.request.to_owned();
    if s.asks.get(&id).is_some_and(|v| v.later) {
        let (back, skip) = (request.clone(), request);
        let skip = field.map(|_| {
            quiet_labeled(format!("ask-skip-{id}"), "Skip", k, mc, move |s| s.decline_form(id, &skip))
                .preserve_focus_on_press(true)
                .shrink_by(0.0)
        });
        let dot = el().size(6.0, 6.0).radius(theme::RADIUS_FULL).fill(mc.attention).shrink_by(0.0).a11y_hidden();
        return Some(
            row()
                .key(format!("ask-later-{id}"))
                .role("group")
                .label(streamer::plain(&title))
                .w_full()
                .h(28.0)
                .pl(theme::GUTTER)
                .gap(theme::GUTTER)
                .center_y()
                .child(dot)
                .child(one_line(title).font(k.ty.ui).color(mc.text).min_w(0.0).grow(1.0))
                .children(skip)
                .child(
                    quiet_labeled(format!("ask-back-{id}"), "Answer", k, mc, move |s| s.put_off(id, &back, false))
                        .preserve_focus_on_press(true)
                        .shrink_by(0.0),
                ),
        );
    }

    // The keys show while the pointer is over what's asked, or as the keyboard reaches them.
    let small = |key: String, glyph: &'static Icon, name: &str| {
        row()
            .key(key)
            .role("button")
            .label(name)
            .help(name)
            .focusable(true)
            .preserve_focus_on_press(true)
            .size(28.0, 28.0)
            .shrink_by(0.0)
            .center()
            .radius(theme::RADIUS_ROW)
            .hover(mc.hover)
            .press(mc.press)
            .child(icon(glyph, theme::ICON_DETAIL).color(mc.text_muted))
            .group_opacity(0.0, 1.0)
    };
    let step = |key: &str, glyph, name: &str, to: Option<usize>| {
        let button = small(format!("ask-{key}-{id}"), glyph, name);
        match to.and_then(|to| open.get(to)) {
            Some(to) => {
                let (request, page) = (to.request.to_owned(), to.page);
                button.on_press(move |s: &mut Molly| {
                    s.ask_view(id, &request).page = Some(page);
                    s.read_question(id);
                })
            }
            None => button.inert().opacity(0.0),
        }
    };
    let arrows = (open.len() > 1).then(|| {
        [
            step("previous", &icons::CHEVRON_LEFT, "Previous question", at.checked_sub(1)),
            step("next", &icons::CHEVRON_RIGHT, "Next question", Some(at + 1)),
        ]
    });
    let (nth, of) = if picks.is_some() {
        (asked.page + 1, asked.item.questions().map_or(1, <[_]>::len))
    } else {
        (at + 1, open.len())
    };
    let count = (of > 1).then(|| {
        rune::text(format!("{nth} of {of}"))
            .key("ask-count")
            .font(k.ty.small)
            .font_features([(*b"tnum", 1)])
            .color(mc.text_muted)
            .pl(4.0)
            .pr(theme::GUTTER)
    });
    let later = small(format!("ask-later-{id}"), &icons::CHEVRON_DOWN, "Answer later");
    let head = row()
        .w_full()
        .pl(theme::GUTTER)
        .gap(theme::GUTTER)
        .child(
            text(title.clone())
                .font(k.ty.ui_medium)
                .color(mc.text)
                .wrap_anywhere()
                .selectable(true)
                .min_w(0.0)
                .grow(1.0)
                .shrink()
                .py(4.0),
        )
        .child(
            row()
                .h(28.0)
                .center_y()
                .shrink_by(0.0)
                .children(arrows.into_iter().flatten())
                .child(if picks.is_some() {
                    later.inert().opacity(0.0)
                } else {
                    later.on_press(move |s: &mut Molly| s.put_off(id, &request, true))
                })
                .children(count)
                .children(choices::size(asked.item, k, mc).map(|size| size.pr(theme::GUTTER))),
        );

    let who = afar.then(|| {
        row().w_full().pl(theme::GUTTER).child(
            row()
                .key(format!("ask-from-{id}"))
                .role("button")
                .label(streamer::plain(&format!("{} asks. Open its chat", t.title)))
                .help("Open its chat")
                .focusable(true)
                .min_w(0.0)
                .shrink()
                .h(24.0)
                .my(-2.0)
                .px(4.0)
                .mx(-4.0)
                .center_y()
                .radius(theme::RADIUS_ROW)
                .hover(mc.hover)
                .press(mc.press)
                .child(one_line(t.title.clone()).font(k.ty.small).color(mc.text_muted).min_w(0.0).shrink())
                .on_press(move |s: &mut Molly| s.open_chat(id)),
        )
    });

    let tall = (s.viewport.get().1 * SHARE).max(120.0);
    let tall = match field.map(|f| &f.kind) {
        Some(FieldKind::Choice { options } | FieldKind::Multi { options, .. })
            if options.iter().all(|o| o.preview.trim().is_empty()) =>
        {
            // Each is asked for, known or not: only what's asked for is known the next time.
            let rows: Vec<_> = (0..options.len())
                .map(|n| rune::memo::layout_size(&answer_key(asked.request, asked.page, n)).map(|[_, h]| h))
                .collect();
            if rows.iter().all(Option::is_some) { cut(rows.into_iter().flatten(), tall) } else { tall }
        }
        _ => tall,
    };
    let scrolls = |body: El| {
        col()
            .key(format!("{key}-body"))
            .w_full()
            .max_h(tall)
            .child(body)
            .scroll(ScrollSpec::default())
            .scroll_edge_fade(2.0 * theme::GUTTER)
    };
    let parts: Vec<El> = match (asked.item, field) {
        (_, Some(field)) => question(s, id, &asked, field, picks, afar, width, typed, k, mc)
            .into_iter()
            .enumerate()
            .map(|(n, part)| if n == 0 { scrolls(part) } else { part })
            .collect(),
        (item @ Item::Approval { tool, summary, options, diffs, .. }, _) => {
            // A plan is read in the conversation, right above.
            let body = (tool != "ExitPlanMode")
                .then(|| choices::body(id, item, &s.expanded_tools, &s.morphs, k, mc))
                .flatten();
            let mut answers = choices::of(tool, summary, diffs, options);
            if let Some([pressed]) = picks {
                choices::press(tool, diffs, &mut answers, pressed);
            }
            let answers = choices::line(
                s,
                &key,
                id,
                asked.request,
                &answers,
                Some(choices::At::Chat(id)),
                inside(width),
                Molly::permit,
                k,
                mc,
            );
            body.into_iter()
                .map(|b| row().w_full().px(theme::GUTTER).child(scrolls(b).grow(1.0).min_w(0.0)))
                .chain([row().w_full().px(theme::GUTTER).pt(4.0).pb(theme::GUTTER).child(answers)])
                .collect()
        }
        _ => Vec::new(),
    };
    Some(
        crate::motion::turns(col()).key("ask").w_full().hover_group().child(
            crate::motion::turns(col())
                .key(key)
                .role("group")
                .label(streamer::plain(&title))
                .w_full()
                .gap(if field.is_some() { theme::GUTTER / 2.0 } else { theme::GUTTER })
                .children(who)
                .child(head)
                .children(parts),
        ),
    )
}

/// A question's answers, and what follows them.
fn question(
    s: &Molly,
    id: usize,
    asked: &Asked,
    field: &FormField,
    gone: Option<&[String]>,
    afar: bool,
    width: f32,
    typed: &str,
    k: &Kit,
    mc: &MollyColors,
) -> Vec<El> {
    let (options, several) = match &field.kind {
        FieldKind::Choice { options } => (options.as_slice(), false),
        FieldKind::Multi { options, .. } => (options.as_slice(), true),
        _ => return Vec::new(),
    };
    let ticked = gone.map_or_else(|| s.ticked(id, asked.request, field), <[_]>::to_vec);
    let typed = if takes(s, id, typed) { numbered(field, typed) } else { Vec::new() };
    let sketched = options.iter().any(|o| !o.preview.trim().is_empty());
    let room = inside(width);
    let across = if sketched {
        (((room + theme::GUTTER) / (SKETCH_W + theme::GUTTER)) as usize).clamp(1, options.len().min(3))
    } else {
        1
    };
    let cell = ((room - (across - 1) as f32 * theme::GUTTER) / across as f32).floor();
    let answers = options.iter().enumerate().map(|(n, o)| {
        let on = if typed.is_empty() { ticked.contains(&o.value) } else { typed.contains(&n) };
        let (label, best) = recommended(&o.label);
        let (request, page, key, value) = (asked.request.to_owned(), asked.page, field.key.clone(), o.value.clone());
        // The box under it writes to another chat, so no number typed there picks one.
        let number = (!afar).then(|| {
            row()
                .size(NUMBER, NUMBER)
                .shrink_by(0.0)
                .center()
                .radius(theme::RADIUS_MARK)
                // A box is something to tick. A number alone is the key that picks it.
                .fill(if on {
                    mc.primary_key
                } else if several {
                    mc.composer_pill
                } else {
                    mc.transparent
                })
                .a11y_hidden()
                .child(if several && on {
                    icon(&icons::CHECK, theme::ICON_DETAIL).color(mc.primary_key_fg)
                } else {
                    rune::text((n + 1).to_string()).font(k.ty.small).color(if on {
                        mc.primary_key_fg
                    } else {
                        mc.text_muted
                    })
                })
        });
        let best = best.then(|| rune::text("Recommended").font(k.ty.small).color(mc.text_muted).shrink_by(0.0));
        let name = text(label.to_owned()).font(k.ty.ui_medium).color(mc.text).wrap_anywhere().min_w(0.0).shrink();
        let means = (!o.description.trim().is_empty())
            .then(|| text(crate::activity::plain(&o.description)).font(k.ty.ui).color(mc.text_muted).wrap_anywhere());
        let answer = col()
            .key(answer_key(asked.request, asked.page, n))
            .role(if several { "checkbox" } else { "radio" })
            .checked(on)
            .label(streamer::plain(label))
            .description(streamer::plain(&o.description))
            .focusable(true)
            .focus_ring(2.0, -2.0, k.c.border_focus)
            .press_on_return()
            .preserve_focus_on_press(true)
            .radius(theme::RADIUS_ROW)
            .px(theme::GUTTER)
            .py(if sketched { theme::GUTTER } else { 6.0 })
            .fill(if on { mc.selected } else { mc.transparent })
            .hover(mc.hover)
            .press(mc.press)
            .on_press(move |s: &mut Molly| {
                if s.too_soon(id, &request) {
                } else if several {
                    s.toggle_form_option(id, &request, &key, &value)
                } else {
                    s.answer_question(id, &request, page, &key, FieldValue::Text(value.clone()))
                }
            });
        let answer = if gone.is_some() { answer.inert().opacity(if on { 1.0 } else { 0.4 }) } else { answer };
        if sketched {
            answer
                .w(cell)
                .gap(theme::GUTTER)
                .border(1.0, mc.card_edge)
                .child(sketch(&o.preview, cell - 2.0 * theme::GUTTER, k, mc))
                .child(
                    row()
                        .w_full()
                        .gap(theme::GUTTER)
                        .children(number)
                        .child(col().min_w(0.0).grow(1.0).shrink().child(name).children(best).children(means)),
                )
        } else {
            answer.w_full().child(
                row().w_full().gap(10.0).children(number).child(
                    col()
                        .min_w(0.0)
                        .grow(1.0)
                        .shrink()
                        .child(row().w_full().gap(theme::GUTTER).child(name).children(best.map(|b| b.mt(2.0))))
                        .children(means),
                ),
            )
        }
    });
    let answers = if sketched {
        row().w_full().px(theme::GUTTER).pb(theme::GUTTER).gap(theme::GUTTER).flex_wrap().children(answers)
    } else {
        col().w_full().gap(theme::ITEM_GAP).children(answers)
    };
    let wrong = s
        .form_drafts
        .get(&draft_key(id, asked.request))
        .and_then(|d| d.errors.get(&field.key))
        .map(|why| text(why.clone()).font(k.ty.ui).color(mc.danger_text).role("alert").grow(1.0));
    let foot = wrong.map(|why| row().w_full().px(theme::GUTTER).pb(theme::GUTTER).child(why));
    // One answer goes as it's pressed. Several go with the box's send key, once they're ticked.
    [Some(answers), foot].into_iter().flatten().collect()
}

/// An answer's name without the mark agents put on the one they'd choose, and whether it has it.
fn recommended(label: &str) -> (&str, bool) {
    let mark = "(recommended)";
    match label.trim_end().len().checked_sub(mark.len()).filter(|&at| label.is_char_boundary(at)) {
        Some(at) if at > 0 && label[at..].trim_end().eq_ignore_ascii_case(mark) => (label[..at].trim_end(), true),
        _ => (label, false),
    }
}

/// What an answer would look like, as the agent drew it in characters: made small enough to see
/// whole, down to a size that still reads as a picture.
fn sketch(preview: &str, width: f32, k: &Kit, mc: &MollyColors) -> El {
    let lines: Vec<&str> = preview.lines().filter(|l| !l.trim_start().starts_with("```")).collect();
    let drawn = lines.join("\n");
    let inner = [width - 2.0 * theme::GUTTER, SKETCH_H - 2.0 * theme::GUTTER];
    let mono = k.ty.mono;
    let wide = lines.iter().map(|l| rune::text::advance(l, mono)).fold(1.0, f32::max);
    // Closer lines than words have, so the sides of a box join up.
    let line = mono.size * 1.2;
    let tall = lines.len().max(1) as f32 * line;
    let fit = (inner[0] / wide).min(inner[1] / tall).clamp(0.42, 1.0);
    let font = TextStyle { size: mono.size * fit, line_height: line * fit, ..mono };
    row()
        .w_full()
        .h(SKETCH_H)
        .center()
        .radius(theme::RADIUS_MARK)
        .fill(mc.page_card)
        .clip_rounded(theme::RADIUS_MARK)
        .a11y_hidden()
        .child(text(drawn).font(font).color(mc.text_muted).nowrap())
}

/// A question and what was answered, as the conversation keeps it.
pub(super) fn settled(request: &str, asked: &[(String, String)], k: &Kit, mc: &MollyColors) -> El {
    col().key(format!("form-{request}")).w_full().gap(theme::GUTTER / 2.0).children(asked.iter().map(
        |(question, answer)| {
            row()
                .w_full()
                .gap(theme::GUTTER)
                .child(icon(&icons::CHECK, theme::ICON_ROW).color(mc.text_muted).shrink_by(0.0).mt(3.0).a11y_hidden())
                .child(
                    col()
                        .min_w(0.0)
                        .grow(1.0)
                        .shrink()
                        .child(
                            text(crate::activity::plain(question)).font(k.ty.ui).color(mc.text_muted).wrap_anywhere(),
                        )
                        .child(
                            text(recommended(answer).0.to_owned())
                                .font(k.ty.ui)
                                .color(mc.text)
                                .wrap_anywhere()
                                .selectable(true),
                        ),
                )
        },
    ))
}

#[cfg(test)]
#[path = "ask_tests.rs"]
mod tests;
