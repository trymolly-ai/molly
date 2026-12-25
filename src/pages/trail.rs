//! How a chat shows an agent's work. Everything between a message and its answer (reasoning,
//! tool calls, the plan, subagents, a compaction, the agent's own notes) is one trail: a line
//! that says what is happening now, over the steps so far. Once the answer starts it folds to
//! how long the work took, what it changed and what failed. `crate::trail` finds the words.

use std::collections::{HashMap, HashSet};
use std::hash::{DefaultHasher, Hash, Hasher};
use std::time::Duration;

use crate::streamer::{self, one_line, text};
use rune::{Curve, Easing, El, GrowthSpec, Spring, Transition, Tx, WakeKey, col, icon, memo, row};
use rune_kit::{Kit, Spinner};

use rune_kit::syntax::lang_for_path;

use super::timeline::{diff_block, disclosure, output_block, quiet_prose, stats_label};
use crate::icons;
use crate::state::{Molly, Route};
use crate::theme::{self, MollyColors};
use crate::thread::{
    ApprovalState, Item, NoticeAction, PlanEntry, PlanStatus, Row, Rows, Tail, Thread, ThreadStatus, ToolState,
};
use crate::tips;
use crate::trail::{self, Call, Kind, Step};

/// A line and a step's title are this tall, so a press always has room.
pub(super) const LINE_H: f32 = 28.0;
/// The mark on a line that moves, and the room between it and the words.
pub(super) const GUTTER_W: f32 = 14.0;
pub(super) const GAP: f32 = 8.0;
/// How far what a step holds stands in from its title.
const INSIDE: f32 = 2.0 * theme::GUTTER;
/// Between a line of work and what the agent says.
const BETWEEN: f32 = 12.0;
/// How far a line's hover fill hangs past its words, which stay on the prose's edge.
pub(super) const HANG: f32 = 6.0;
/// A trail still growing shows its latest steps; the ones before them wait behind one line.
const LIVE_STEPS: usize = 5;
/// A trail this long scrolls in a window of its own once opened.
const FULL_STEPS: usize = 64;
/// A command longer than this is cut in its row, so opening the step shows it whole.
const COMMAND_CHARS: usize = 56;
/// The most a sentence between two steps has for the next one to take its place.
const BRIEF: usize = 160;
/// The line keeps a label at least this long, so quick steps don't flicker past.
const LABEL_SECS: f64 = 0.45;
/// The pause between two calls is not news: the last one's label stays through a short one.
const PAUSE_SECS: f64 = 1.2;

/// The fold: one quick spring for the whole trail.
const FOLD: Spring = Spring::new(0.24, 0.0);
const LABEL_WAKE: WakeKey = WakeKey::new(0x5c4e_d052);
const SECOND_WAKE: WakeKey = WakeKey::new(0x5c4e_d053);
const GO_WAKE: WakeKey = WakeKey::new(0x5c4e_d054);

/// What the trails on screen last showed, so a change knows how to arrive.
#[derive(Default)]
pub struct Shown {
    live: HashMap<usize, Live>,
    /// Chats whose latest turn stays as it was read, by the turn: it ended under a reader.
    held: HashMap<usize, usize>,
    /// How much of the sentence still arriving in a chat has, and since when nothing was added.
    said: HashMap<usize, Said>,
    second: i64,
    /// What the steps under way in a chat come to, worked out again only once something in it changed.
    work: HashMap<usize, Work>,
    /// The chat and the step the page is about to go to, and when that was asked (`go_to`).
    going: Option<(usize, String, f64)>,
}

#[derive(Clone, Copy)]
struct Said {
    len: usize,
    since: f64,
    /// Long enough that the agent is at something else.
    paused: bool,
}

#[derive(Clone, PartialEq)]
struct Live {
    /// The run of work under way, by its first item, or none while the answer arrives.
    run: Option<usize>,
    label: String,
    since: f64,
    steps: usize,
}

/// How many steps there are and what the last one says, for the items and all else they go by.
struct Work {
    of: (u64, usize, usize, ThreadStatus, bool, bool, Option<String>),
    steps: usize,
    now: Option<String>,
}

impl Shown {
    fn label(&self, chat: usize, run: usize) -> Option<&str> {
        self.live.get(&chat).filter(|l| l.run == Some(run)).map(|l| l.label.as_str())
    }

    /// Whether what `t`'s agent was saying stopped arriving while it works on.
    fn quiet(&self, t: &Thread) -> bool {
        t.status == ThreadStatus::Working && self.said.get(&t.id).is_some_and(|said| said.paused)
    }

    /// What the agent is at work on in `chat`, as its trail says it.
    pub(crate) fn doing(&self, chat: usize) -> Option<&str> {
        self.live.get(&chat).filter(|l| l.run.is_some() && !l.label.is_empty()).map(|l| l.label.as_str())
    }
}

/// What to do with the page this call made on this computer, or only `changed`: see it, or put a
/// new one on the board as a design.
fn page_keys(look: Look<'_>, c: &trail::Call<'_>, from: &str, changed: bool) -> Option<El> {
    let Look { t, cwd, k, mc, .. } = look;
    if c.state != ToolState::Done || t.host.is_some() {
        return None;
    }
    let made = crate::agent::page_made(c.name, c.summary, c.diffs);
    let mut edits = c.diffs.iter().rev().map(|d| d.path.as_str()).filter(|_| changed);
    let page = made.or_else(|| edits.find(|p| crate::board::design::is_page_file(p.as_ref())))?;
    let (id, path) = (t.id, crate::shown::resolve(page, cwd).to_string_lossy().into_owned());
    let key = |what: &str, label: &'static str| {
        row()
            .key(format!("{what}-page-{from}-{id}-{}-{}", c.at, c.id))
            .role("button")
            .label(label)
            .focusable(true)
            .h(24.0)
            .px(6.0)
            .mx(-6.0)
            .shrink_by(0.0)
            .center_y()
            .radius(theme::RADIUS_ROW)
            .hover(mc.hover)
            .press(mc.press)
            .child(text(label).font(k.ty.small_medium).color(mc.text))
    };
    let open = path.clone();
    Some(
        row()
            .gap(14.0)
            .shrink_by(0.0)
            .child(key("open", "Open").on_press_tx(move |s: &mut Molly, tx| s.open_file(&open, tx)))
            .children(made.map(|_| {
                key("board", "Add to board").on_press_tx(move |s: &mut Molly, tx| {
                    if let Err(why) = s.add_design_file(id, &path, tx) {
                        s.notify(why);
                    }
                })
            })),
    )
}

/// Where a chat's latest turn is. `streams`: replies show as they arrive.
pub(super) fn tail(t: &Thread, streams: bool) -> Tail {
    match t.status {
        ThreadStatus::Idle => Tail::Settled,
        ThreadStatus::Waiting => Tail::Held,
        ThreadStatus::Working if streams && !t.streaming.trim().is_empty() => Tail::Held,
        ThreadStatus::Working => Tail::Working,
    }
}

/// A row of work, split where the agent spoke.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Part {
    Words(usize),
    /// Items `from..to`.
    Run(usize, usize),
}

fn parts(items: &[Item], from: usize, to: usize) -> Vec<Part> {
    let mut out = Vec::new();
    for (i, item) in items.iter().enumerate().take(to).skip(from) {
        if matches!(item, Item::Assistant { .. }) {
            out.push(Part::Words(i));
        } else if let Some(Part::Run(_, end)) = out.last_mut() {
            *end = i + 1;
        } else {
            out.push(Part::Run(i, i + 1));
        }
    }
    out
}

/// The row and the run the agent is at work on: the last one, unless its answer is arriving.
fn live_run(t: &Thread, rows: &Rows, tail: Tail) -> Option<(usize, usize, usize)> {
    let n = t.items.len();
    let row = rows.kinds.iter().rposition(|k| matches!(k, Row::Trail { .. }))?;
    let (from, to) = (rows.starts[row], rows.end(row, n));
    match tail {
        Tail::Settled => None,
        Tail::Working => match parts(&t.items, from, to).last() {
            Some(&Part::Run(a, b)) => Some((row, a, b)),
            _ => Some((row, n, n)),
        },
        // A request waits right under the work that led to it.
        Tail::Held => (t.status == ThreadStatus::Waiting && to < n && t.items[to..].iter().all(waits))
            .then(|| match parts(&t.items, from, to).last() {
                Some(&Part::Run(a, b)) => Some((row, a, b)),
                _ => None,
            })
            .flatten(),
    }
}

fn waits(item: &Item) -> bool {
    matches!(item, Item::Approval { state: ApprovalState::Pending, .. } | Item::Form { .. } | Item::SignIn { .. })
}

/// Something is under way that another line names, such as an agent, or the answer arrives.
const WORKING: &str = "Working";
/// Nothing is under way: the agent is making up its mind.
const THINKING: &str = "Thinking";
/// Stop was pressed, and the agent is still putting its work down.
pub(crate) const STOPPING: &str = "Stopping";

/// What the agent is doing now, or nothing while it only waits for the agents it started
/// (`waits`): the line on the box says what they do.
/// `doing` is what the steps say (`trail::now`).
fn now(t: &Thread, doing: impl FnOnce() -> Option<String>, waits: bool) -> String {
    if t.stopping {
        return STOPPING.into();
    }
    if t.status == ThreadStatus::Waiting {
        return "Waiting for you".into();
    }
    if t.reconnecting() {
        return crate::trouble::WAITING.into();
    }
    if let Some(line) = &t.agent_status {
        return line.clone();
    }
    if let Some(starting) = t.starting() {
        return starting.into();
    }
    if !t.thinking.trim().is_empty() {
        // A thought with a heading says what it is about.
        return trail::thoughts(&t.thinking)
            .pop()
            .filter(|now| now.headed)
            .map_or_else(|| THINKING.into(), |now| now.title);
    }
    if !t.streaming.trim().is_empty() {
        return "Writing".into();
    }
    doing().unwrap_or_else(|| {
        if waits {
            return String::new();
        }
        let busy = t
            .items
            .iter()
            .rev()
            .take_while(|i| !matches!(i, Item::User { .. }))
            .any(|i| matches!(i, Item::Tool { state: ToolState::Running, .. }));
        if busy { WORKING } else { THINKING }.into()
    })
}

/// Without the plan and the agents, while the line on the box has them (`progress.rs`).
fn leave_to_box(shown: &super::progress::Shown, t: &Thread, steps: &mut Vec<Step<'_>>) {
    steps.retain(|step| !super::progress::has(shown, t, step));
}

/// The chats that a step's calls gave tasks to or asked after, when that is all they did.
fn asked<'a>(s: &'a Molly, t: &Thread, step: &Step<'_>) -> Vec<&'a Thread> {
    let Step::Calls { calls, .. } = step else { return Vec::new() };
    let mut chats: Vec<&Thread> = Vec::new();
    for c in calls {
        let Some(chat) =
            c.asked_chat().and_then(|id| s.threads.iter().find(|c| c.id == id && c.delegated_from == Some(t.id)))
        else {
            return Vec::new();
        };
        if !chats.iter().any(|c| c.id == chat.id) {
            chats.push(chat);
        }
    }
    chats
}

/// Each agent once, where it got its task: waiting for it later isn't a step to read.
fn agents_once(s: &Molly, t: &Thread, steps: &mut Vec<Step<'_>>) {
    let mut seen = HashSet::new();
    steps.retain(|step| {
        let chats = asked(s, t, step);
        let fresh = chats.iter().filter(|c| seen.insert(c.id)).count();
        chats.is_empty() || fresh > 0
    });
}

fn agent_key(chat: usize, agent: usize) -> String {
    format!("{chat}:agent:{agent}")
}

/// Whether the line on the box has every step of items `from..to`.
fn left_to_box(s: &Molly, t: &Thread, from: usize, to: usize) -> bool {
    let steps = trail::steps(&t.items, from, to);
    !steps.is_empty() && steps.iter().all(|step| super::progress::has(&s.progress, t, step))
}

/// Whether the turn that item `i` belongs to has its steps open.
pub(super) fn turn_open(s: &Molly, t: &Thread, i: usize) -> bool {
    (crate::thread::turn_start(&t.items, i)..t.items.len()).any(|at| s.expanded_tools.contains(&run_key(t.id, at)))
}

fn run_key(chat: usize, first: usize) -> String {
    format!("{chat}:run:{first}")
}
fn all_key(chat: usize, first: usize) -> String {
    format!("{chat}:run:{first}:all")
}
fn step_key(chat: usize, at: usize) -> String {
    format!("{chat}:step:{at}")
}
/// A plan shows its steps until it's all behind: `past`, it folds to how many there were.
fn plan_key(chat: usize, at: usize, past: bool) -> String {
    format!("{chat}:plan:{at}:{}", if past { "open" } else { "shut" })
}
/// The same agent can reuse a call ID in a later turn of the same chat.
fn tool_key(chat: usize, at: usize, id: &str) -> String {
    format!("{chat}:{at}:{id}")
}
/// The thought still arriving; it takes its own key when it is done.
fn thinking_key(chat: usize) -> String {
    format!("thinking-live-{chat}")
}

/// A thought's expansion key: by content, not position, since items before it can come and go
/// (a removed plan).
fn thought_key(chat: usize, thought: &trail::Thought) -> String {
    let mut h = DefaultHasher::new();
    (&thought.title, &thought.body).hash(&mut h);
    format!("thought-{chat}-{:x}", h.finish())
}

/// Called from `poll`: follows the turns under way. What an agent sends lands at once by
/// default, so a new step, a new label and the fold ask for their motion here. Someone reading
/// (scrolled up, or with a step open) keeps the trail as it is.
pub(crate) fn tick(s: &mut Molly, t: f64, tx: &mut Tx) -> bool {
    // Not in the frame that opened the steps.
    if let Some((chat, step, _)) = s.trail.going.take_if(|(.., asked)| tx.clock() > *asked) {
        tx.release_stick_bottom(super::chat::timeline_key(chat));
        tx.animated();
        tx.scroll_center(step.clone());
        tx.focus_when_shown(step, false);
    } else if s.trail.going.is_some() {
        tx.wake_after_key(GO_WAKE, Duration::ZERO);
    }
    let now_secs = crate::clock::now();
    let on_chat = s.route == Route::Chat;
    let (split, still) = (s.split_chats(), s.reduced_motion_seen.get());
    let streams = s.settings.assistant_streaming;
    let (mut changed, mut animated, mut on_screen, mut wake) = (false, false, false, None::<f64>);
    let waits: HashSet<usize> = s
        .threads
        .iter()
        .filter(|t| t.status == ThreadStatus::Working && super::progress::waits(s, t))
        .map(|t| t.id)
        .collect();
    let Molly { threads, trail: shown, expanded_tools: open, active_thread, progress, .. } = s;
    for chat in threads.iter_mut() {
        let id = chat.id;
        let before = shown.live.get(&id).cloned();
        if chat.status != ThreadStatus::Working || chat.streaming.trim().is_empty() {
            shown.said.remove(&id);
        }
        if chat.status == ThreadStatus::Idle && before.is_none() {
            continue;
        }
        // The answer starts where the work stops.
        let speaking = !chat.streaming.trim().is_empty() || matches!(chat.items.last(), Some(Item::Assistant { .. }));
        if chat.status == ThreadStatus::Idle || !speaking {
            chat.answering = None;
        } else {
            chat.answering.get_or_insert(now_secs);
        }
        if chat.status == ThreadStatus::Working && !chat.streaming.trim().is_empty() {
            let len = chat.streaming.len();
            let said = shown.said.entry(id).or_insert(Said { len, since: t, paused: false });
            if said.len != len {
                changed |= said.paused;
                *said = Said { len, since: t, paused: false };
            }
            let left = PAUSE_SECS - (t - said.since);
            if left > 0.0 {
                wake = Some(wake.map_or(left, |w| w.min(left)));
            } else if !said.paused {
                said.paused = true;
                animated |= on_chat;
                changed = true;
            }
        }
        let seen = on_chat && (*active_thread == Some(id) || split.as_ref().is_some_and(|ids| ids.contains(&id)));
        let history = chat.history();
        let tail = tail(chat, streams);
        let rows = history.rows(&chat.items, tail);
        let run = live_run(chat, rows, tail).map(|(row, from, to)| {
            let of = (history.stamp(), from, to, chat.status, chat.archived, progress.rests(id), chat.cwd.clone());
            if shown.work.get(&id).is_none_or(|work| work.of != of) {
                let mut steps = trail::steps(&chat.items, from, to);
                leave_to_box(progress, chat, &mut steps);
                let now = trail::now(&steps, chat.cwd.as_deref());
                shown.work.insert(id, Work { of, steps: steps.len(), now });
            }
            let work = &shown.work[&id];
            (rows.starts[row], work.steps, work.now.clone())
        });
        let mut folds = false;
        if tail == Tail::Settled {
            let row = rows.kinds.iter().rposition(|k| matches!(k, Row::Trail { answered: true, .. }));
            let held = row.filter(|&row| {
                let (from, to) = (rows.starts[row], rows.end(row, chat.items.len()));
                let parts = parts(&chat.items, from, to);
                folds = parts.len() > 1;
                // Folding what it said on the way would pull the answer up from under its reader, so
                // that waits for the next message.
                folds && (seen || open.contains(&run_key(id, from)))
            });
            match held {
                Some(row) => {
                    shown.held.insert(id, rows.turns[row]);
                }
                None => {
                    shown.held.remove(&id);
                }
            }
        }
        // A thought opened while it arrived stays open once it is done.
        if chat.thinking.is_empty() && open.contains(&thinking_key(id)) {
            open.remove(&thinking_key(id));
            if let Some(Item::Thought { text }) = chat.items.iter().rev().find(|i| matches!(i, Item::Thought { .. }))
                && let Some(last) = trail::thoughts(text).last()
            {
                open.insert(thought_key(id, last));
            }
        }
        if tail == Tail::Settled {
            shown.live.remove(&id);
            shown.work.remove(&id);
            // An answer already under its folded trail settles in place.
            animated |= seen && (before.as_ref().is_some_and(|b| b.run.is_some()) || folds);
            changed = true;
            continue;
        }
        let mut next = match &run {
            Some((first, steps, doing)) => Live {
                run: Some(*first),
                label: now(chat, || doing.clone(), waits.contains(&id)),
                since: t,
                steps: steps + trail::thoughts(&chat.thinking).len(),
            },
            None => Live { run: None, label: String::new(), since: t, steps: 0 },
        };
        if let Some(b) = &before
            && b.run == next.run
        {
            if b.label == next.label {
                next.since = b.since;
            } else if let held =
                if matches!(next.label.as_str(), "" | WORKING | THINKING) { PAUSE_SECS } else { LABEL_SECS }
                && t - b.since < held
            {
                let left = held - (t - b.since);
                wake = Some(wake.map_or(left, |w| w.min(left)));
                (next.label, next.since) = (b.label.clone(), b.since);
            }
        }
        on_screen |= seen && next.run.is_some() && chat.turn_since.is_some();
        if before.as_ref() != Some(&next) {
            // A chat just opened shows its trail as it stands.
            animated |= seen && before.is_some();
            changed = true;
            shown.live.insert(id, next);
        }
    }
    if animated && !still {
        tx.animated();
    }
    match wake {
        Some(left) => tx.wake_after_key(LABEL_WAKE, Duration::from_secs_f64(left.max(0.001))),
        None => tx.cancel_wake(LABEL_WAKE),
    }
    // The seconds beside the label. Tests and pictures don't wait on a clock.
    if on_screen && !cfg!(test) && !rune::is_headless() {
        changed |= shown.second != now_secs;
        shown.second = now_secs;
        tx.wake_after_key(SECOND_WAKE, Duration::from_secs(1));
    } else {
        tx.cancel_wake(SECOND_WAKE);
    }
    changed
}

/// The fold's spring, or none under Reduce Motion.
pub(super) fn fold(k: &Kit) -> Spring {
    if k.motion.control == Spring::NONE { Spring::NONE } else { FOLD }
}

/// What every part of a trail draws with.
#[derive(Clone, Copy)]
struct Look<'a> {
    s: &'a Molly,
    t: &'a Thread,
    cwd: Option<&'a str>,
    k: &'a Kit,
    mc: &'a MollyColors,
    narrow: bool,
}

impl Look<'_> {
    fn open(&self, key: &str) -> bool {
        self.s.expanded_tools.contains(key)
    }
    fn still(&self) -> bool {
        self.k.motion.control == Spring::NONE
    }
}

/// One row of work. `words` draws what the agent said, as the rest of the chat does.
pub(super) fn build(
    s: &Molly,
    t: &Thread,
    rows: &Rows,
    row: usize,
    tail: Tail,
    stamp: u64,
    cwd: Option<&str>,
    narrow: bool,
    k: &Kit,
    mc: &MollyColors,
    words: &dyn Fn(usize) -> El,
) -> El {
    let look = Look { s, t, cwd, k, mc, narrow };
    let (from, to) = (rows.starts[row], rows.end(row, t.items.len()));
    let Row::Trail { answered, last } = rows.kinds[row] else { return col() };
    let turn = rows.turns[row];
    let latest = turn == rows.turns[rows.turns.len() - 1];
    // What the agent asks says that it waits, so its work stands as what's done so far.
    let asked = latest && t.status == ThreadStatus::Waiting;
    let live = live_run(t, rows, tail).filter(|(at, ..)| *at == row && !asked).map(|(_, from, _)| from);
    let all = parts(&t.items, from, to);
    let found = s.item_found(t.id).is_some_and(|at| (from..to).contains(&at));
    let took = t.worked.get(&turn).copied().filter(|_| last && !(latest && tail != Tail::Settled));
    let stopped = last && t.items[from..to].iter().chain(tail_of(&t.items, to)).any(Item::says_stopped);
    let first = (live.is_some() || all.iter().any(|p| matches!(p, Part::Run(..)))).then_some(from);
    let folded = answered && s.trail.held.get(&t.id) != Some(&turn);
    let open = found || first.is_some_and(|first| look.open(&run_key(t.id, first)));
    // One line for all of it, which keeps its place. Words that stopped arriving leave the agent to its work.
    // Trouble after an answer too long to see past is said at its end, where the reading stopped.
    let cut = match all[..] {
        [.., Part::Words(i), Part::Run(at, _)]
            if tail == Tail::Settled
                && !folded
                && !stopped
                && first != Some(at)
                && crate::trouble::is(&t.items[to - 1])
                && !matches!(&t.items[i], Item::Assistant { text } if brief(text)) =>
        {
            Some(at)
        }
        _ => None,
    };
    // Only words come before it: with no time to tell, there is nothing to say over them.
    let bare = cut.is_some() && took.is_none() && all.iter().filter(|p| matches!(p, Part::Run(..))).count() == 1;
    let line = first
        .filter(|_| !bare)
        .filter(|_| live.is_some() || took.is_some() || stopped || !left_to_box(s, t, from, to))
        .map(|first| {
            Run {
                from,
                to: cut.unwrap_or(to),
                first,
                open,
                live: tail != Tail::Settled && (live.is_some() || latest && s.trail.quiet(t)),
                took,
                stopped,
                found,
                stamp,
                latest,
                answered,
                asked,
            }
            .draw(look, words)
        });
    // Under it is what the agent said last. The next thing it says takes that place, and only what
    // takes a while to read stays.
    let speaks = answered || tail == Tail::Held && !t.streaming.trim().is_empty();
    let newest = all
        .iter()
        .rev()
        .find_map(|p| match p {
            Part::Words(i) => Some(*i),
            Part::Run(..) => None,
        })
        .filter(|_| !speaks);
    // Half an answer, cut off where what comes next takes it up: it is as much of the answer as that is.
    let half = |i: usize| {
        t.items
            .get(i + 1)
            .is_some_and(|next| matches!(next, Item::Notice { error: true, .. }) && crate::trouble::is(next))
    };
    let stays = |i: usize| {
        !(open && first.is_some())
            && (half(i)
                || !folded && newest == Some(i)
                || !folded && !matches!(&t.items[i], Item::Assistant { text } if brief(text)))
    };
    let said = |i: usize| said(i, words(i));
    let mut body = col().w_full().gap(BETWEEN);
    // What it says while it works is there whole, not uncovered line by line, and stays so as the
    // turn ends.
    if tail == Tail::Settled && (folded || open) || !all.iter().any(|p| matches!(p, Part::Words(_))) {
        body = body.growth(GrowthSpec { spring: Spring::NONE, ..GrowthSpec::default() });
    }
    body = body.children(line);
    for part in &all {
        match *part {
            Part::Words(i) if stays(i) => body = body.child(said(i)),
            Part::Run(at, to) if cut == Some(at) => {
                body = body.child(
                    Run {
                        from: at,
                        to,
                        first: at,
                        open: found || look.open(&run_key(t.id, at)),
                        live: false,
                        took: None,
                        stopped: false,
                        found,
                        stamp,
                        latest,
                        answered,
                        asked,
                    }
                    .draw(look, words),
                )
            }
            Part::Words(_) | Part::Run(..) => {}
        }
    }
    col().key(format!("trail-{}-{from}", t.id)).w_full().child(body)
}

/// The rest of a turn, after its item `to`.
fn tail_of(items: &[Item], to: usize) -> impl Iterator<Item = &Item> {
    items[to..].iter().take_while(|i| !matches!(i, Item::User { .. }))
}

/// Whether `said` is read at a glance: a sentence on the way to the next step.
fn brief(said: &str) -> bool {
    let said = said.trim();
    !said.contains('\n') && said.chars().count() <= BRIEF
}

fn said(at: usize, words: El) -> El {
    col().key(format!("said-{at}")).w_full().child(words).transition(Transition::none())
}

/// The line over an answer the agent gave without any steps, which begins at `at`: it was there
/// before the first word, so it stays, and nothing moves under someone who reads. None when the
/// turn has steps, whose line it is, or when nobody knows how long it took.
pub(super) fn over_answer(
    s: &Molly,
    t: &Thread,
    rows: &Rows,
    at: usize,
    tail: Tail,
    k: &Kit,
    mc: &MollyColors,
) -> Option<impl Fn(El) -> El + use<>> {
    if !matches!(t.items.get(at), None | Some(Item::Assistant { .. }))
        || !at.checked_sub(1).is_none_or(|before| matches!(t.items[before], Item::User { .. }))
    {
        return None;
    }
    let row = rows.starts.partition_point(|&start| start < at);
    let turn = rows.turns.get(row).or(rows.turns.last()).copied().unwrap_or(0);
    let (same, latest) = (
        rows.turns.iter().skip(row).take_while(|&&of| of == turn).count(),
        rows.turns.last().is_none_or(|&last| last == turn),
    );
    if rows.kinds.iter().skip(row).take(same).any(|k| matches!(k, Row::Trail { .. })) {
        return None;
    }
    let took = t.worked.get(&turn).copied().filter(|_| !(latest && tail != Tail::Settled));
    let stopped = tail_of(&t.items, at).any(Item::says_stopped);
    if took.is_none() && !stopped && !(latest && t.status != ThreadStatus::Idle) {
        return None;
    }
    let look = Look { s, t, cwd: None, k, mc, narrow: false };
    let live = latest && (t.stopping || s.trail.quiet(t));
    let line = Run {
        from: at,
        to: at,
        first: at,
        open: false,
        live,
        took,
        stopped,
        found: false,
        stamp: 0,
        latest,
        answered: true,
        asked: latest && t.status == ThreadStatus::Waiting,
    }
    .draw(look, &|_| col());
    let key = format!("trail-{}-{at}", t.id);
    Some(move |words: El| {
        col().key(key.clone()).w_full().child(col().w_full().gap(BETWEEN).child(line.clone()).child(said(at, words)))
    })
}

/// What the line says once words stopped arriving.
fn quiet(t: &Thread) -> String {
    t.stopping
        .then(|| STOPPING.into())
        .or_else(|| t.agent_status.clone())
        .or_else(|| t.starting().map(Into::into))
        .unwrap_or_else(|| THINKING.into())
}

pub(super) fn working_mark(k: &Kit, mc: &MollyColors) -> El {
    row()
        .size(GUTTER_W, GUTTER_W)
        .center()
        .shrink_by(0.0)
        .a11y_hidden()
        .child(Spinner::new().size(12.0).color(mc.text_muted).build(k))
}

/// The key that brings item `at` into view, wherever its row is.
pub(crate) fn item_key(t: &Thread, at: usize, streams: bool) -> String {
    let history = t.history();
    let rows = history.rows(&t.items, tail(t, streams));
    match rows.row_of(at).map(|row| rows.starts[row]).filter(|&start| start != at && rows.is_long()) {
        // A long chat only builds the rows near the ones on screen: name the row first.
        Some(start) => format!("history-{0}-{start}/history-{0}-{at}", t.id),
        None => format!("history-{}-{at}", t.id),
    }
}

/// Whether a step only says that something was allowed.
fn allowed(t: &Thread, step: &Step<'_>) -> bool {
    matches!(step, Step::Note { at } if matches!(t.items[*at], Item::Approval { state: ApprovalState::Allowed | ApprovalState::Sending, .. }))
}

/// The key of the row item `at` is in, when the chat is long enough to only build some.
pub(super) fn row_key(t: &Thread, at: usize, streams: bool) -> Option<String> {
    let history = t.history();
    let rows = history.rows(&t.items, tail(t, streams));
    rows.row_of(at).filter(|_| rows.is_long()).map(|row| format!("history-{}-{}", t.id, rows.starts[row]))
}

/// A run of steps under one line.
struct Run {
    from: usize,
    to: usize,
    /// The first item of its row, which names it: the same from the first second to the last.
    first: usize,
    open: bool,
    /// A step in it is one a search is showing.
    found: bool,
    live: bool,
    /// How long the turn worked, when this line speaks for all of it.
    took: Option<u32>,
    /// The person stopped the turn, and this line says so.
    stopped: bool,
    /// The state of the chat's items this was built from.
    stamp: u64,
    /// In the chat's latest turn, whose failed steps can be tried again.
    latest: bool,
    /// An answer followed, and lists the files it changed (`changed.rs`), so the line doesn't.
    answered: bool,
    /// The agent waits for an answer, and does nothing until it has one.
    asked: bool,
}

impl Run {
    fn draw(&self, look: Look<'_>, words: &dyn Fn(usize) -> El) -> El {
        let Look { s, t, cwd, k, .. } = look;
        let id = t.id;
        // One key whichever way it is built, so a trail keeps its place as it ends.
        let key = format!("trail-run-{id}-{}", self.first);
        if self.live || self.speaking(t) {
            return self.lines(look, words).key(key);
        }
        let open = self.open;
        // The agent's words keep their own memo, and can hold pictures still loading.
        if open && t.items[self.from..self.to].iter().any(|i| matches!(i, Item::Assistant { .. })) {
            return self.lines(look, words).key(key);
        }
        let mut h = DefaultHasher::new();
        (
            self.stamp,
            self.from,
            self.to,
            self.took,
            (self.answered, open, self.stopped, self.asked),
            t.status == ThreadStatus::Idle,
            s.progress.rests(id),
            k.dark,
            look.narrow,
            look.still(),
            cwd,
            theme::stamp(),
        )
            .hash(&mut h);
        if let Some(at) = (self.from..self.to).rev().find(|&i| crate::trouble::is(&t.items[i])) {
            (super::trouble::version(s, t, at, self.latest), super::changed::version(s, t, at), self.reviews(s, t, at))
                .hash(&mut h);
        }
        if open {
            (s.can_send_again(t, NoticeAction::SendAgain) && self.latest).hash(&mut h);
            for step in trail::steps(&t.items, self.from, self.to) {
                match &step {
                    Step::Thought { thought, .. } => look.open(&thought_key(id, thought)).hash(&mut h),
                    Step::Calls { calls, .. } => {
                        for a in asked(s, t, &step) {
                            (a.id, &a.title, &a.delegate_result, look.open(&agent_key(id, a.id))).hash(&mut h);
                        }
                        look.open(&step_key(id, calls[0].at)).hash(&mut h);
                        for c in calls {
                            look.open(&tool_key(id, c.at, c.id)).hash(&mut h);
                        }
                    }
                    Step::Plan { at, entries } => {
                        look.open(&plan_key(id, *at, self.past(look.t, entries))).hash(&mut h)
                    }
                    _ => {}
                }
            }
        }
        memo(key, h.finish(), || self.lines(look, words))
    }

    fn lines(&self, look: Look<'_>, words: &dyn Fn(usize) -> El) -> El {
        let Look { t, cwd, .. } = look;
        let mut steps = trail::steps(&t.items, self.from, self.to);
        if self.asked {
            for step in &mut steps {
                if let Step::Calls { calls, .. } = step {
                    calls.retain(|c| c.state != ToolState::Running);
                }
            }
            steps.retain(|s| !matches!(s, Step::Calls { calls, .. } if calls.is_empty()) && !allowed(t, s));
        }
        // Folded, what the agent said is either in the answer's trail or on the page already.
        if !self.open {
            steps.retain(|s| !matches!(s, Step::Words { .. }));
        }
        // A step a search is showing is shown where it is.
        if !self.found {
            leave_to_box(&look.s.progress, t, &mut steps);
        }
        agents_once(look.s, t, &mut steps);
        let thinking = if self.live { trail::thoughts(&t.thinking) } else { Vec::new() };
        // Nothing to fold: an answered request is a line of its own.
        let trouble = self.trouble(&steps);
        if !self.live
            && self.took.is_none()
            && !self.stopped
            && !self.speaking(t)
            && !(steps.is_empty() && self.latest && t.status != ThreadStatus::Idle)
            && steps.iter().all(|s| matches!(s, Step::Note { .. }))
        {
            return col().w_full().children(steps.iter().map(|s| self.step(look, s, words)));
        }
        // It only waits for agents and did nothing itself yet. The line keeps its place.
        if self.live && steps.is_empty() && self.now(look, &steps).is_empty() {
            return col().w_full().h(LINE_H);
        }
        let open = self.open;
        let sum = trail::outcome(&steps, cwd);
        // How the turn ended is on the line. Only what the line leaves out is a step.
        if trouble.is_some_and(|at| !super::trouble::opens(look.s, t, at, self.latest)) {
            steps.pop();
        }
        let has_steps = self.live && crate::trouble::retry(t).is_some()
            || !thinking.is_empty()
            || steps.iter().any(|s| self.shows(look.t, s));
        // The steps say what changed and what failed while they are in view.
        let told = open
            && !self
                .behind(look, &steps, thinking.len())
                .iter()
                .any(|s| matches!(s, Step::Calls { calls, .. } if calls.iter().any(|c| c.failed() || c.refused)));
        let mut fold = col().w_full().fold_glide(self::fold(look.k)).child(self.line(
            look,
            &steps,
            &sum,
            trouble,
            open && has_steps,
            has_steps,
            told,
        ));
        if open && has_steps {
            fold = fold.child(self.list(look, &steps, &thinking, words));
        }
        // It ended with no answer to list what it changed under.
        let Some(at) = trouble.filter(|&at| super::changed::under_notice(t, at)) else { return fold };
        fold.children(super::changed::list(look.s, t, at, cwd, look.k, look.mc)).children(
            self.reviews(look.s, t, at).then(|| {
                row().ml(-theme::GUTTER).mt(theme::GUTTER).child(super::timeline::review_button(at, look.k, look.mc))
            }),
        )
    }

    /// Whether the work that ended at `at` has changes to look at.
    fn reviews(&self, s: &Molly, t: &Thread, at: usize) -> bool {
        at + 1 == t.items.len() && super::changed::to_review(s, t, at)
    }

    /// The trouble the turn ended in, unless it is going on or went on to its answer.
    fn trouble(&self, steps: &[Step<'_>]) -> Option<usize> {
        match steps.last() {
            Some(Step::Trouble { at }) if !self.live && !self.answered => Some(*at),
            _ => None,
        }
    }

    /// The line above a live trail already says what a quick call is doing; it joins the steps
    /// once it is done. A command or a subagent can take a while, so it shows from the start.
    fn shows(&self, t: &Thread, step: &Step<'_>) -> bool {
        match step {
            Step::Calls { kind: Kind::Look | Kind::Edit | Kind::Web, calls } if self.live => {
                calls.iter().any(|c| c.state != ToolState::Running)
            }
            // The work it allowed goes on, which says as much.
            _ => !(self.live && allowed(t, step)),
        }
    }

    /// The steps a live trail keeps behind its "earlier steps" line.
    fn behind<'a, 'b>(&self, look: Look<'_>, steps: &'b [Step<'a>], thinking: usize) -> Vec<&'b Step<'a>> {
        let mut steps: Vec<&Step<'_>> = steps.iter().filter(|s| self.shows(look.t, s)).collect();
        let total = steps.len() + thinking;
        let behind = if self.live && total > LIVE_STEPS + 1 && !look.open(&all_key(look.t.id, self.first)) {
            total - LIVE_STEPS
        } else {
            0
        };
        steps.truncate(behind);
        steps
    }

    /// The turn goes on while the agent says something, which may be its answer.
    fn speaking(&self, t: &Thread) -> bool {
        !self.live && self.latest && self.took.is_none() && t.status == ThreadStatus::Working
    }

    /// What the line says while the agent works.
    fn now(&self, look: Look<'_>, steps: &[Step<'_>]) -> String {
        let Look { s, t, cwd, .. } = look;
        if t.stopping || s.trail.quiet(t) {
            return quiet(t);
        }
        s.trail
            .label(t.id, self.first)
            .map_or_else(|| now(t, || trail::now(steps, cwd), super::progress::waits(s, t)), str::to_owned)
    }

    /// The line over the steps. `told`: the steps in view say how it went, so it only says what
    /// is happening.
    fn line(
        &self,
        look: Look<'_>,
        steps: &[Step<'_>],
        sum: &trail::Outcome,
        trouble: Option<usize>,
        open: bool,
        opens: bool,
        told: bool,
    ) -> El {
        let Look { s, t, cwd, k, mc, .. } = look;
        let (id, first) = (t.id, self.first);
        let what = trail::summary(steps, cwd);
        let only_thought = steps.iter().all(|s| matches!(s, Step::Thought { .. }));
        let doing = if self.live {
            self.now(look, steps)
        } else if self.speaking(t) {
            if t.stopping { STOPPING } else { WORKING }.into()
        } else {
            String::new()
        };
        // While agents work for it, the line on the box is the one that moves. This one rests on what was done.
        let live = !doing.is_empty();
        let label = if live {
            doing
        } else if let Some(at) = trouble.filter(|_| !self.stopped) {
            crate::trouble::line(&t.items[at]).to_owned()
        } else {
            match self.took {
                Some(secs) if self.stopped => format!("Stopped after {}", trail::took(secs.max(1))),
                None if self.stopped => "Stopped".into(),
                Some(secs) => format!("{} for {}", if only_thought { "Thought" } else { "Worked" }, trail::took(secs.max(1))),
                // Midway it rests on the last thing it did itself. Until there is one, it's still at it.
                None if self.latest && t.status != ThreadStatus::Idle => steps.iter()
                    .rposition(|s| matches!(s, Step::Calls { kind, calls } if *kind != Kind::Agent && !calls.iter().all(Call::asks_agent)))
                    .map_or_else(|| WORKING.to_owned(), |at| trail::summary(&steps[at..=at], cwd)),
                None => what.clone(),
            }
        };
        let elapsed = t
            .turn_since
            .filter(|_| live)
            .map(|since| crate::clock::now() - since)
            .filter(|secs| *secs > 0)
            .map(|secs| trail::took(u32::try_from(secs).unwrap_or(u32::MAX)));
        // A screen reader says this line again whenever it changes, so the seconds stay out of it.
        let mut said = label.clone();
        if !live && what != label && !what.is_empty() {
            said.push_str(&format!(" · {what}"));
        }

        let key = format!("run-{first}");
        // Pointing at the line says what the time went on, or all of a line too long to fit.
        let help = (!live && !open && trouble.is_none() && !what.is_empty()).then_some(what);
        let mut line = row()
            .key(key.clone())
            .label(streamer::plain(&said))
            .min_h(LINE_H)
            .min_w(0.0)
            .shrink()
            .gap(GAP)
            .center_y()
            .mx(-HANG)
            .px(HANG)
            .radius(theme::RADIUS_ROW);
        if let Some(help) = help {
            line = tips::unless_shown(line, &label, &format!("label-{label}"), streamer::plain(&help));
        }
        if live {
            let dot = if t.status == ThreadStatus::Waiting {
                // Waiting on a person is a mark, not work going on.
                super::trouble::dot(mc.attention)
            } else {
                working_mark(k, mc)
            };
            // The dot and the time go at once: fading, they would show through the words taking their place.
            line =
                line.role("status").child(dot.key("dot").transition(Transition::none()).a11y_hidden().shrink_by(0.0));
        }
        // Trouble stops the line where it was: a still mark, in the colour of something that waits for you.
        let act = trouble.filter(|_| self.latest).and_then(|at| super::trouble::main(s, t, at, k, mc));
        if trouble.is_some() {
            let ink = if act.is_some() { mc.attention } else { mc.text_dim };
            line = line.role("status").child(super::trouble::dot(ink).key("dot").transition(Transition::none()));
        }
        line = line.child(
            label_el(&label, act.is_some() || live && t.status == ThreadStatus::Working, trouble.is_some(), look)
                .a11y_hidden(),
        );
        // The chat's row in the sidebar counts too, so here the time waits for the pointer or the keyboard.
        let elapsed = elapsed.map(|e| {
            text(e)
                .key("elapsed")
                .live_region(rune::LiveRegion::Off)
                .transition(Transition::none())
                .font(k.ty.small)
                .color(mc.text_dim)
                .shrink_by(0.0)
                .group_opacity(0.0, 1.0)
        });
        if opens {
            let held = key.clone();
            line = line
                .role("button")
                .expanded(open)
                .focusable(true)
                .hover(mc.hover)
                .press(mc.press)
                .child(disclosure(open, k).key("chevron"))
                .on_press_tx(move |s: &mut Molly, tx| {
                    if open {
                        s.expanded_tools.remove(&run_key(id, first));
                    } else {
                        s.expanded_tools.insert(run_key(id, first));
                        tx.release_stick_bottom(super::chat::timeline_key(id));
                    }
                    tx.keep_on_screen(held.clone());
                });
        }
        line = line.children(elapsed).hover_group_focus();

        // How much changed waits for the pointer or the keyboard. What went wrong comes first and doesn't.
        let aside = |fact: El| fact.group_opacity(0.0, 1.0);
        // One that's no longer so goes at once, or it would show through what takes its place.
        let mut facts = row().gap(GAP).center_y().shrink_by(0.0).child_exit(Transition::none());
        let mut any = false;
        // While it works, a failure is the agent's to get past; the steps show it. Afterwards the line
        // says one that was never put right.
        let told = told || (self.latest && t.status != ThreadStatus::Idle && !open);
        if !told && sum.failed > 0 && (!sum.recovered || !self.answered) {
            facts = facts.child(self.failed(look, steps, sum));
            any = true;
        }
        let refused = match sum.refused.as_slice() {
            [] => None,
            [one] if one.chars().count() <= 28 => Some(format!("{one} not allowed")),
            [_] => Some("Not allowed".to_owned()),
            all => Some(format!("{} not allowed", all.len())),
        };
        // It ended before there was an answer. What matters then is that nothing came of it.
        let unanswered = match sum.unanswered.as_slice() {
            [] => None,
            [(trail::Kind::Edit, one)] if one.chars().count() <= 28 => Some(format!("{one} not changed")),
            [(trail::Kind::Command, one)] if one.chars().count() <= 28 => Some(format!("{one} not run")),
            [_] => Some("Not answered".to_owned()),
            all => Some(format!("{} not answered", all.len())),
        };
        for what in [refused, unanswered].into_iter().flatten().filter(|_| !told) {
            facts = facts.child(text(what).font(k.ty.small).color(mc.text_dim));
            any = true;
        }
        // While the answer arrives, its list is still to come.
        let lists = self.answered
            || (self.latest && t.status != ThreadStatus::Idle)
            || super::changed::under_notice(t, self.to);
        if !lists && sum.added + sum.removed > 0 {
            let of = match sum.files.as_slice() {
                // The words beside it already count the files.
                _ if self.took.is_none() => None,
                [file] => Some(text(trail::file_name(file).to_owned()).font(k.ty.small).color(mc.text_dim)),
                files => Some(text(format!("{} files", files.len())).font(k.ty.small).color(mc.text_dim)),
            };
            facts = facts.children(of.map(aside)).children(stats_label(sum.added, sum.removed, k, mc).map(aside));
            any = true;
        }
        if !open && let Some((done, of)) = sum.plan.filter(|_| t.status == ThreadStatus::Idle) {
            facts = facts.child(aside(text(format!("Plan {done} of {of}")).font(k.ty.small).color(mc.text_dim)));
            any = true;
        }
        // The last page the work made, or else changed, in reach without opening the steps.
        // The answer's own list has the ones changed here.
        let edited: Vec<_> = steps
            .iter()
            .filter(|_| self.answered)
            .filter_map(|s| match s {
                Step::Calls { calls, .. } => Some(calls),
                _ => None,
            })
            .flatten()
            .filter(|c| c.state == ToolState::Done)
            .flat_map(|c| c.diffs)
            .map(|d| crate::shown::resolve(&d.path, cwd))
            .collect();
        let listed = |c: &&Call<'_>| edited.iter().any(|path| *path == crate::shown::resolve(c.summary, cwd));
        let last = |changed| {
            steps.iter().rev().find_map(|step| match step {
                Step::Calls { calls, .. } => calls
                    .iter()
                    .rev()
                    .filter(|c| !self.answered || (c.diffs.is_empty() && !listed(c)))
                    .find_map(|c| page_keys(look, c, "run", changed)),
                _ => None,
            })
        };
        let page = (!live && !self.live && !open).then(|| last(false).or_else(|| last(true))).flatten();
        let acts = act.is_some();
        let whole = row()
            .w_full()
            .min_h(LINE_H)
            .gap(10.0)
            .center_y()
            .hover_group_focus()
            .child(line)
            .children((any && trouble.is_none()).then(|| facts.key("facts")))
            // Well apart from the arrow, which opens the steps and doesn't lead to it.
            .children(page.map(|keys| keys.ml(10.0)))
            .children(act);
        // In a narrow split the facts go under a line too long to sit beside them.
        if look.narrow || acts { whole.flex_wrap() } else { whole }
    }

    /// What failed, as a key that opens the trail there. Red until the same call goes
    /// through, or an answer comes: then only the step itself is red.
    fn failed(&self, look: Look<'_>, steps: &[Step<'_>], sum: &trail::Outcome) -> El {
        let Look { t, k, mc, .. } = look;
        let (id, first, n) = (t.id, self.first, sum.failed);
        let show = [run_key(id, first), all_key(id, first)];
        let label = match n {
            1 if self.took.is_none() && !self.live => "Failed".to_owned(),
            1 if !sum.failure.is_empty() && sum.failure.chars().count() <= 28 => format!("{} failed", sum.failure),
            _ => format!("{n} failed"),
        };
        let (keys, target) = failures(id, steps);
        let ink = if self.answered || sum.recovered { mc.text_dim } else { mc.danger_text };
        failure_button(format!("run-{first}-failed"), label, n, ink, k, mc, move |s, tx| {
            s.expanded_tools.extend(show.iter().cloned());
            s.expanded_tools.extend(keys.iter().cloned());
            go_to(s, id, target.clone(), tx);
        })
    }

    fn list(&self, look: Look<'_>, all: &[Step<'_>], thinking: &[trail::Thought], words: &dyn Fn(usize) -> El) -> El {
        let Look { t, k, mc, .. } = look;
        let (id, first) = (t.id, self.first);
        let steps: Vec<&Step<'_>> = all.iter().filter(|s| self.shows(look.t, s)).collect();
        let total = steps.len() + thinking.len();
        let earlier = self.behind(look, all, thinking.len()).len();
        let mut list = col().key(format!("run-rail-{first}")).w_full().growth(GrowthSpec::default());
        if earlier > 0 {
            // A plan still stands for the whole turn, however many steps came after it.
            let kept: Vec<&&Step<'_>> = steps[..earlier].iter().filter(|s| matches!(s, Step::Plan { .. })).collect();
            let n = earlier - kept.len();
            if n > 0 {
                let label = if n == 1 { "1 earlier step".to_owned() } else { format!("{n} earlier steps") };
                let more = title_line(format!("run-{first}-earlier"), look)
                    .role("button")
                    .label(format!("Show {label}"))
                    .focusable(true)
                    .hover(mc.hover)
                    .press(mc.press)
                    .on_press_tx(move |s: &mut Molly, tx| {
                        s.expanded_tools.insert(all_key(id, first));
                        tx.release_stick_bottom(super::chat::timeline_key(id));
                        tx.keep_on_screen(format!("run-{first}"));
                    })
                    .child(text(label).font(k.ty.ui).color(mc.text_dim));
                list = list.child(row().w_full().child(more).key("earlier"));
            }
            for s in kept {
                list = list.child(self.step(look, s, words));
            }
        }
        for s in &steps[earlier..] {
            list = list.child(self.step(look, s, words));
        }
        for (part, thought) in thinking.iter().enumerate() {
            list = list.child(self.thought(look, t.items.len(), part, thought, part + 1 == thinking.len()));
        }
        if let Some(own) = crate::trouble::retry(t).filter(|_| self.live) {
            list = list.child(super::trouble::words(own, k, mc).key("trying"));
        }
        let long = !self.live && total > FULL_STEPS;
        let feed = col().key(format!("run-feed-{first}")).w_full().child(list);
        if long { feed.max_h(480.0).min_h(0.0).scroll(rune::ScrollSpec::default()) } else { feed }
    }

    fn step(&self, look: Look<'_>, step: &Step<'_>, words: &dyn Fn(usize) -> El) -> El {
        let Look { t, .. } = look;
        match step {
            Step::Thought { at, part, thought } => self.thought(look, *at, *part, thought, false),
            Step::Calls { kind, calls } => match asked(look.s, t, step) {
                agents if agents.is_empty() => self.calls(look, *kind, calls),
                agents => col()
                    .key(format!("step-calls-{}", calls[0].at))
                    .w_full()
                    .children(agents.into_iter().map(|a| self.agent(look, a).key(format!("step-agent-{}", a.id)))),
            },
            Step::Plan { at, entries } => self.plan(look, *at, entries),
            Step::Note { at } => note(look, *at, &t.items[*at]),
            Step::Trouble { at } => {
                let past = self.live || *at + 1 < self.to;
                super::trouble::rest(look.s, t, *at, self.latest, past, look.k, look.mc)
                    .key(format!("step-trouble-{at}"))
            }
            // Nearer to the steps it leads to than to the ones before.
            Step::Words { at } => col().w_full().pt(14.0).pb(6.0).child(words(*at)).key(format!("words-{at}")),
        }
        .transition(Transition::opacity())
    }

    fn thought(&self, look: Look<'_>, at: usize, part: usize, thought: &trail::Thought, arriving: bool) -> El {
        let Look { t, k, mc, .. } = look;
        let name = if part == 0 { format!("thought-{at}") } else { format!("thought-{at}-{part}") };
        let toggle = if arriving { thinking_key(t.id) } else { thought_key(t.id, thought) };
        let opens = thought.opens();
        let open = opens && look.open(&toggle);
        let title = if open && !thought.headed { "Thought" } else { &thought.title };
        let head = pressable(
            title_line(name.clone(), look).label(streamer::plain(title)),
            name.clone(),
            t.id,
            open,
            opens,
            toggle,
            look,
        )
        .child(one_line(title.to_owned()).font(k.ty.ui).color(mc.text_muted).shrink().min_w(0.0))
        .children(opens.then(|| chevron(open, open, k)));
        let mut body = col().w_full().child(held(head));
        if open {
            body = body.child(col().key(format!("thought-body-{at}")).w_full().pl(INSIDE).pb(6.0).child(quiet_prose(
                &thought.body,
                &format!("{}/{name}", t.id),
                k,
                mc,
            )));
        }
        body.key(format!("step-{at}-{part}"))
    }

    /// Whether the turn is over and its plan was carried out.
    fn past(&self, t: &Thread, entries: &[PlanEntry]) -> bool {
        let (done, of) = trail::progress(entries);
        done == of && (!self.latest || t.status == ThreadStatus::Idle)
    }

    fn plan(&self, look: Look<'_>, at: usize, entries: &[PlanEntry]) -> El {
        let Look { t, k, mc, .. } = look;
        let past = self.past(t, entries);
        let toggle = plan_key(t.id, at, past);
        let open = look.open(&toggle) == past;
        let (done, of) = trail::progress(entries);
        let name = format!("plan-{at}");
        let head = pressable(
            title_line(name.clone(), look).label(format!("Plan, {done} of {of} done")),
            name,
            t.id,
            open,
            true,
            toggle,
            look,
        )
        .child(text("Plan").font(k.ty.ui).color(mc.text_muted))
        .child(text(format!("{done} of {of}")).font(k.ty.small).color(mc.text_dim))
        .child(chevron(open, open, k));
        let mut body = col().key(format!("history-{}-{at}", t.id)).w_full().child(held(head));
        if open {
            body = body.child(plan_steps(&format!("plan-{at}"), entries, k, mc).pl(INSIDE).pb(6.0));
        }
        col().w_full().child(body).key(format!("step-plan-{at}"))
    }

    /// An agent in a chat of its own: what it was asked, and what it came back with.
    fn agent(&self, look: Look<'_>, a: &Thread) -> El {
        let Look { t, k, mc, .. } = look;
        let answer = match &a.delegate_result {
            Some(Ok(at)) => match a.items.get(*at) {
                Some(Item::Assistant { text }) => text.as_str(),
                _ => "",
            },
            _ => "",
        };
        let ended = match &a.delegate_result {
            Some(Err(why)) if why == crate::delegation::STOPPED => Some(("Stopped", mc.text_dim)),
            Some(Err(_)) => Some(("Failed", mc.danger_text)),
            _ => None,
        };
        let (toggle, name, agent) = (agent_key(t.id, a.id), format!("agent-{}", a.id), a.id);
        let opens = !answer.trim().is_empty();
        let open = opens && look.open(&toggle);
        let back = (opens && !open).then(|| {
            one_line(crate::activity::plain_line(answer)).font(k.ty.small).color(mc.text_dim).shrink().min_w(0.0)
        });
        let head = pressable(
            title_line(name.clone(), look).label(streamer::plain(&a.title)),
            name,
            t.id,
            open,
            opens,
            toggle,
            look,
        )
        .child(title_words(&trail::Title { verb: a.title.clone(), what: String::new() }, k, mc))
        .children(back)
        .children(opens.then(|| chevron(open, open, k)));
        // Its whole chat is a press further, once someone looks closer or has nothing else to open.
        let chat = (open || !opens).then(|| {
            row()
                .key(format!("agent-chat-{}", a.id))
                .role("button")
                .label("Open chat")
                .focusable(true)
                .h(24.0)
                .px(6.0)
                .mx(-6.0)
                .shrink_by(0.0)
                .center_y()
                .radius(theme::RADIUS_ROW)
                .hover(mc.hover)
                .press(mc.press)
                .on_press(move |s: &mut Molly| s.open_chat(agent))
                .child(text("Open chat").font(k.ty.small_medium).color(mc.text))
        });
        let head = held(head)
            .children(ended.map(|(said, ink)| text(said).font(k.ty.small_medium).color(ink).shrink_by(0.0)))
            .children(chat);
        col().w_full().child(head).children(
            open.then(|| {
                col().w_full().pl(INSIDE).pb(6.0).child(quiet_prose(answer, &format!("agent/{}", a.id), k, mc))
            }),
        )
    }

    /// Calls of one kind: a lone one opens to what it did, several to a row each.
    fn calls(&self, look: Look<'_>, kind: Kind, calls: &[Call<'_>]) -> El {
        let Look { t, cwd, k, mc, .. } = look;
        let id = t.id;
        let Some(at) = calls.first().map(|c| c.at) else { return col() };
        // The line above names the calls under way, until they are done.
        let settled: Vec<Call<'_>>;
        let calls = if self.live && matches!(kind, Kind::Look | Kind::Edit | Kind::Web) {
            settled = calls.iter().filter(|c| c.state != ToolState::Running).copied().collect();
            &settled[..]
        } else {
            calls
        };
        if calls.is_empty() {
            return col();
        }
        let running = self.live && calls.iter().any(|c| c.state == ToolState::Running);
        // Agents at work each have a line that moves.
        let mark = (kind == Kind::Agent && running).then(|| row().h(LINE_H).center_y().child(working_mark(k, mc)));
        let body = if let [only] = calls {
            self.call(look, only, true)
        } else {
            let toggle = step_key(id, at);
            let open = look.open(&toggle);
            let mut title = trail::title(kind, calls, running, cwd);
            let names = names(kind, calls, cwd);
            // Two are as short to name as to count.
            if let [a, b] = names.as_slice()
                && matches!(kind, Kind::Look | Kind::Edit | Kind::Command)
                && !title.what.is_empty()
                && a.len() + b.len() <= COMMAND_CHARS
            {
                title.what = format!("{a} and {b}");
            }
            let name = format!("step-{at}");
            let (added, removed) = calls.iter().map(Call::stats).fold((0, 0), |a, b| (a.0 + b.0, a.1 + b.1));
            let failed = calls.iter().filter(|c| c.failed()).count();
            let mut head = pressable(
                title_line(name.clone(), look).label(streamer::plain(&title.line())),
                name,
                id,
                open,
                true,
                toggle,
                look,
            )
            .child(title_words(&title, k, mc))
            .child(chevron(open || failed > 0, open, k));
            // Pointing at it names what it counts.
            if !open {
                head = head.help(streamer::plain(&names.join("\n")).into_owned());
            }
            let head = held(head)
                .children(stats_label(added, removed, k, mc).map(|n| n.group_opacity(0.0, 1.0)))
                .children((failed > 0).then(|| {
                    let (keys, target) = failures(id, &[Step::Calls { kind, calls: calls.to_vec() }]);
                    let step = step_key(id, at);
                    failure_button(
                        format!("step-{at}-failed"),
                        format!("{failed} failed"),
                        failed,
                        mc.danger_text,
                        k,
                        mc,
                        move |s, tx| {
                            s.expanded_tools.insert(step.clone());
                            s.expanded_tools.extend(keys.iter().cloned());
                            go_to(s, id, target.clone(), tx);
                        },
                    )
                }));
            let body = col().w_full().child(head);
            if open {
                body.child(col().w_full().pl(INSIDE).pb(4.0).children(calls.iter().map(|c| self.call(look, c, false))))
            } else {
                body
            }
        };
        row().w_full().gap(GAP).children(mark).child(body.grow(1.0).shrink().min_w(0.0)).key(format!("step-calls-{at}"))
    }

    /// One call: what it did, how it ended, and everything it reported one press away.
    fn call(&self, look: Look<'_>, c: &Call<'_>, alone: bool) -> El {
        let Look { s, t, cwd, k, mc, .. } = look;
        let id = t.id;
        let kind = c.kind();
        let command = kind == Kind::Command && c.summary.chars().count() > COMMAND_CHARS;
        let sites = if kind == Kind::Web { sites(look, c) } else { None };
        let opens =
            command || sites.is_some() || !c.diffs.is_empty() || !c.steps.is_empty() || !c.output.trim().is_empty();
        let toggle = tool_key(id, c.at, c.id);
        let open = opens && look.open(&toggle);
        let running = self.live && c.state == ToolState::Running;
        let name = format!("tool-{}-{}", c.at, c.id);
        let help = if c.plain() {
            trail::call_label(c, cwd)
        } else if c.summary.is_empty() {
            c.name.to_owned()
        } else {
            format!("{} · {}", c.name, c.summary)
        };
        let mut head = pressable(
            title_line(name.clone(), look).label(streamer::plain(&help)),
            name,
            id,
            open,
            opens,
            toggle,
            look,
        );
        if let Some(url) = link(c).filter(|_| !opens) {
            head = head
                .role("link")
                .focusable(true)
                .hover(mc.hover)
                .press(mc.press)
                .on_press_tx(move |s: &mut Molly, tx| s.open_link(&url, tx));
        }
        // The words on the row already say what was done: its tooltip has the path or the command they leave out.
        let whole = if c.plain() || c.summary.is_empty() { &help } else { c.summary };
        let tip = |head: El, shown: &str, words: &str| {
            if open { head } else { tips::unless_shown(head, shown, words, streamer::plain(whole)) }
        };
        if alone {
            let title = trail::title(kind, std::slice::from_ref(c), running, cwd);
            // A command reads best whole: its plain name first when it has one.
            let raw = match kind {
                Kind::Command if title.what.is_empty() => Some(c.summary.to_owned()),
                Kind::Web => Some(c.summary.to_owned()).filter(|q| trail::host(q).is_none()),
                _ => None,
            };
            let title = if kind == Kind::Command && !title.what.is_empty() {
                trail::Title { what: c.summary.to_owned(), ..title }
            } else {
                title
            };
            // The line above says "Running the tests"; the step says which command that is.
            let title = if running && kind == Kind::Command {
                trail::Title { verb: String::new(), what: c.summary.to_owned() }
            } else {
                title
            };
            let raw = raw.filter(|_| !(running && kind == Kind::Command));
            // The plain name is short; the command after it gives way.
            let words = title_words(&title, k, mc).key("words");
            head = match &raw {
                Some(raw) => tip(head, raw, "raw"),
                None => tip(head, &title.line(), "words"),
            };
            head = head
                .child(if raw.is_some() { words.shrink_by(0.0) } else { words })
                .children(raw.map(|r| one_line(r).key("raw").font(k.ty.ui).color(mc.text_dim).shrink().min_w(0.0)));
            if kind == Kind::Agent {
                let doing = if running { trail::now(&trail::nested(c.steps), cwd) } else { None };
                // What it came back with says more than how much it did.
                let back = (c.state == ToolState::Done && !c.output.trim().is_empty())
                    .then(|| if open { String::new() } else { crate::activity::plain_line(c.output) });
                let doing = doing.or(back).or_else(|| match c.steps.len() {
                    0 => None,
                    1 => Some("1 step".into()),
                    n => Some(format!("{n} steps")),
                });
                head = head.children(
                    doing
                        .filter(|d| !d.is_empty())
                        .map(|d| one_line(d).font(k.ty.small).color(mc.text_dim).shrink().min_w(0.0)),
                );
            }
        } else {
            let label = if kind == Kind::Command { c.summary.to_owned() } else { trail::call_label(c, cwd) };
            head = tip(head, &label, "words").child(
                text(label).key("words").font(k.ty.ui).color(mc.text_muted).truncate_middle().shrink().min_w(0.0),
            );
        }
        let head = head.children(opens.then(|| chevron(open || c.failed(), open, k)));
        let (added, removed) = c.stats();
        let ended = match c.state {
            _ if c.unanswered => Some(("Not answered", mc.text_dim)),
            _ if c.refused => Some(("Not allowed", mc.text_dim)),
            ToolState::Failed => Some(("Failed", mc.danger_text)),
            ToolState::Stopped => Some(("Stopped", mc.text_dim)),
            ToolState::Running if !self.live => Some(("Not finished", mc.text_dim)),
            _ => None,
        };
        // Only on the latest turn, once it has ended: agents usually try again by themselves.
        let at = c.at;
        // The line under an answer that ended on a no has the key itself.
        let said_below = c.refused && s.not_allowed_step(t, t.items.len() - 1) == Some(at);
        let retry = (!self.live && c.state == ToolState::Failed && !said_below && s.can_retry_step(t, at)).then(|| {
            // Someone who pressed the wrong answer gets the question again.
            let again = if c.refused { "Ask me again" } else { "Retry step" };
            row()
                .key(format!("retry-step-{id}-{at}"))
                .role("button")
                .label(again)
                .focusable(true)
                .h(24.0)
                .px(6.0)
                .mx(-6.0)
                .shrink_by(0.0)
                .center_y()
                .radius(theme::RADIUS_ROW)
                .hover(mc.hover)
                .press(mc.press)
                .on_press(move |s: &mut Molly| s.retry_step(id, at))
                .child(text(again).font(k.ty.small_medium).color(mc.text))
        });
        let page = page_keys(look, c, "step", false);
        // Among other files each has its count; a lone step's waits for the pointer or the keyboard.
        let head = held(head)
            .children(stats_label(added, removed, k, mc).map(|n| if alone { n.group_opacity(0.0, 1.0) } else { n }))
            .children(ended.map(|(said, ink)| text(said).font(k.ty.small_medium).color(ink).shrink_by(0.0)))
            .children(retry)
            .children(page);
        let mut block = col().w_full().child(head);
        if open {
            let mut body = col().w_full().gap(GAP).pt(4.0).pb(GAP).children(sites);
            if !c.steps.is_empty() {
                body = body.child(nested(look, c));
            }
            for d in c.diffs {
                body = body.child(diff_block(d, false, k, mc));
            }
            let place = format!("{id}/{}-{}", c.at, c.id);
            if command {
                body = body.child(output_block(c.summary, Some("bash"), &place, false, k, mc));
            }
            if !c.output.trim().is_empty() {
                // A subagent reports back in prose; what went wrong with one reads as output.
                body = body.child(if kind == Kind::Agent && c.state == ToolState::Done {
                    quiet_prose(c.output, &place, k, mc)
                } else if let Some(lang) = c.reads().filter(|_| c.state == ToolState::Done).and_then(lang_for_path) {
                    output_block(&super::code::unnumbered(c.output), Some(lang), &place, false, k, mc)
                } else {
                    output_block(c.output, None, &place, false, k, mc)
                });
            }
            block = block.child(body);
        }
        block
    }
}

/// What has to be open to read every failed call in `steps`, and the first of those calls.
fn failures(chat: usize, steps: &[Step<'_>]) -> (Vec<String>, String) {
    let (mut keys, mut first) = (Vec::new(), None);
    for step in steps {
        let Step::Calls { calls, .. } = step else { continue };
        for c in calls.iter().filter(|c| c.failed()) {
            keys.push(step_key(chat, calls[0].at));
            keys.push(tool_key(chat, c.at, c.id));
            first.get_or_insert_with(|| format!("tool-{}-{}", c.at, c.id));
        }
    }
    (keys, first.unwrap_or_default())
}

/// Opens the trail at `step` in one movement: the steps are there at once, and the page glides over
/// them on the next frame. While they grow in, the page can't go past what has grown, and jumps
/// the rest of the way.
fn go_to(s: &mut Molly, chat: usize, step: String, tx: &mut Tx) {
    tx.release_stick_bottom(super::chat::timeline_key(chat));
    tx.instant();
    s.trail.going = Some((chat, step, tx.clock()));
    tx.wake_after_key(GO_WAKE, Duration::ZERO);
}

/// Says that something failed, and opens it.
fn failure_button(
    key: String,
    label: String,
    n: usize,
    ink: rune::Color,
    k: &Kit,
    mc: &MollyColors,
    on_press: impl Fn(&mut Molly, &mut Tx) + 'static,
) -> El {
    let help = if n == 1 { "Show failed step".to_owned() } else { format!("Show {n} failed steps") };
    row()
        .key(key)
        .role("button")
        .label(streamer::plain(&label))
        .help(help)
        .focusable(true)
        .h(24.0)
        .px(6.0)
        .mx(-6.0)
        .shrink_by(0.0)
        .center_y()
        .radius(theme::RADIUS_ROW)
        .hover(mc.hover)
        .press(mc.press)
        .on_press_tx(on_press)
        .child(text(label).font(k.ty.small_medium).color(ink))
}

/// The row a step's title is on: what it holds back shows while the pointer or the keyboard is there.
fn held(title: El) -> El {
    row().w_full().gap(10.0).center_y().hover_group_focus().child(title)
}

/// Says that a title opens. At rest the list is only words, but for what failed (`shows`).
fn chevron(shows: bool, open: bool, k: &Kit) -> El {
    let mark = disclosure(open, k);
    if shows { mark } else { mark.group_opacity(0.0, 1.0) }
}

/// A step's title: as wide as its words, with its hover fill hanging past them.
fn title_line(key: String, _look: Look<'_>) -> El {
    row().key(key).min_h(LINE_H).min_w(0.0).shrink().mx(-HANG).px(HANG).gap(6.0).center_y().radius(theme::RADIUS_ROW)
}

/// Makes a title open and close what it heads, holding it in place under the pointer.
fn pressable(line: El, key: String, chat: usize, open: bool, opens: bool, toggle: String, look: Look<'_>) -> El {
    if !opens {
        return line;
    }
    line.role("button").expanded(open).focusable(true).hover(look.mc.hover).press(look.mc.press).on_press_tx(
        move |s: &mut Molly, tx| {
            if !s.expanded_tools.remove(&toggle) {
                s.expanded_tools.insert(toggle.clone());
            }
            // Opening something to read never pulls the view to its end.
            if !open {
                tx.release_stick_bottom(super::chat::timeline_key(chat));
            }
            tx.keep_on_screen(key.clone());
        },
    )
}

/// What a step did and to what, a word space apart.
fn title_words(title: &trail::Title, k: &Kit, mc: &MollyColors) -> El {
    let named = !title.what.is_empty();
    let verb = (!title.verb.is_empty()).then(|| {
        one_line(title.verb.clone()).font(k.ty.ui).color(mc.text_dim).min_w(0.0).shrink_by(if named {
            0.0
        } else {
            1.0
        })
    });
    let what = named.then(|| one_line(title.what.clone()).font(k.ty.ui).color(mc.text_muted).shrink().min_w(0.0));
    row().gap(4.0).shrink().min_w(0.0).children(verb).children(what)
}

/// What a step of several calls worked on, each once.
fn names(kind: Kind, calls: &[Call<'_>], cwd: Option<&str>) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    let mut add = |name: String| {
        if !name.is_empty() && !out.contains(&name) {
            out.push(name)
        }
    };
    if kind == Kind::Web {
        trail::sites(calls).into_iter().for_each(|site| add(site.host));
    }
    calls.iter().for_each(|c| add(trail::call_label(c, cwd)));
    out
}

/// The page a call read, when that is all there is to it.
fn link(c: &Call<'_>) -> Option<String> {
    (c.kind() == Kind::Web && !c.searches() && c.output.trim().is_empty())
        .then(|| c.summary.trim())
        .filter(|url| trail::host(url).is_some())
        .map(str::to_owned)
}

/// The pages a search or a fetch reached, each one press away. A page with nothing else to show
/// opens from its own row (`link`).
fn sites(look: Look<'_>, c: &Call<'_>) -> Option<El> {
    let Look { k, mc, .. } = look;
    let sites = trail::sites(std::slice::from_ref(c));
    if sites.is_empty() || link(c).is_some() {
        return None;
    }
    Some(col().w_full().children(sites.into_iter().enumerate().map(|(n, site)| {
        let title = if site.title.is_empty() { site.url.clone() } else { site.title };
        let url = site.url;
        row().w_full().child(
            title_line(format!("site-{}-{}-{n}", c.at, c.id), look)
                .role("button")
                .label(format!("Open {title}"))
                .focusable(true)
                .hover(mc.hover)
                .press(mc.press)
                .on_press_tx(move |s: &mut Molly, tx| s.open_link(&url, tx))
                .child(one_line(title).font(k.ty.ui).color(mc.text_muted).shrink().min_w(0.0))
                .child(text(site.host).font(k.ty.small).color(mc.text_dim).shrink_by(0.0)),
        )
    })))
}

/// A subagent's own steps, told the same way. It reports no output for them.
fn nested(look: Look<'_>, c: &Call<'_>) -> El {
    let Look { cwd, k, mc, .. } = look;
    let steps = trail::nested(c.steps);
    col().w_full().pl(INSIDE).children(steps.iter().enumerate().map(|(i, step)| {
        let Step::Calls { kind, calls } = step else { return col() };
        let running = calls.iter().any(|c| c.state == ToolState::Running) && c.state == ToolState::Running;
        let title = trail::title(*kind, calls, running, cwd);
        let failed = calls.iter().any(|c| c.failed());
        let names = calls.iter().map(|c| c.summary).collect::<Vec<_>>().join("\n");
        tips::unless_shown(
            row().key(format!("tool-{}-{}-step-{i}", c.at, c.id)),
            &title.line(),
            "words",
            streamer::plain(&names),
        )
        .w_full()
        .min_h(24.0)
        .gap(6.0)
        .center_y()
        .child(title_words(&title, k, mc).key("words"))
        .children(failed.then(|| text("Failed").font(k.ty.small_medium).color(mc.danger_text)))
    }))
}

/// A compaction, or how a request was answered.
fn note(look: Look<'_>, at: usize, item: &Item) -> El {
    let Look { k, mc, .. } = look;
    let line = |what: String| text(what).font(k.ty.ui).color(mc.text_dim).min_w(0.0);
    let content = match item {
        Item::Approval { request_id, tool, summary, state, choice, options, .. } => {
            let what = super::choices::answered(tool, options, *state, choice.as_deref());
            let summary = if summary.is_empty() { tool } else { summary };
            row()
                .key(format!("approval-{request_id}"))
                .min_h(LINE_H)
                .gap(6.0)
                .center_y()
                .child(line(what).shrink_by(0.0))
                .child(one_line(summary.clone()).font(k.ty.ui).color(mc.text_muted).shrink().min_w(0.0))
        }
        Item::Notice { text: said, .. } => {
            row().min_h(LINE_H).center_y().role("status").child(line(said.clone()).wrap())
        }
        _ => return col(),
    };
    col().w_full().child(content).key(format!("step-note-{at}"))
}

/// A plan as a list: finished steps go quiet and the current one stands out.
fn plan_steps(prefix: &str, entries: &[PlanEntry], k: &Kit, mc: &MollyColors) -> El {
    let mut list = col().w_full().gap(2.0);
    for (j, e) in entries.iter().enumerate() {
        let (of, ink, words, font) = match e.status {
            PlanStatus::Completed => (&icons::CIRCLE_CHECK, mc.text_dim, mc.text_dim, k.ty.ui),
            PlanStatus::InProgress => (&icons::CIRCLE_HALF, mc.text, mc.text, k.ty.ui_medium),
            PlanStatus::Pending => (&icons::CIRCLE, mc.text_dim, mc.text_muted, k.ty.ui),
        };
        list = list.child(
            row()
                .key(format!("{prefix}-{j}"))
                .w_full()
                .gap(GAP)
                .child(
                    icon(of, theme::ICON_ROW)
                        .color(ink)
                        .mt(3.0)
                        .key(format!("{prefix}-{j}-status"))
                        .motion(k.motion.control),
                )
                .child(text(e.content.clone()).font(font).color(words).wrap().grow(1.0).shrink().min_w(0.0)),
        );
    }
    list
}

/// Words that others take the place of, on the same spot. They fade in and go at once: fading out,
/// they would show through what comes.
fn takes_over(e: El) -> El {
    e.transition(Transition::opacity()).transition_motion(Curve::tween(0.2, Easing::EASE_OUT), rune::Anim::INSTANT)
}

/// The words on a trail's line. What is going on is in the page's own ink, and quiet once it is over.
fn label_el(words: &str, now: bool, wraps: bool, look: Look<'_>) -> El {
    let Look { k, mc, .. } = look;
    // What went wrong is there to be read whole.
    let said = if wraps { text(words.to_owned()).wrap() } else { one_line(words.to_owned()) };
    let label = takes_over(row().key(format!("label-{words}")).min_w(0.0).shrink())
        .child(said.font(k.ty.ui).color(if now { mc.text } else { mc.text_dim }).shrink().min_w(0.0));
    row().key("label").min_w(0.0).shrink().clip_rounded(0.0).child(label)
}
