//! How far a chat's work has come: one line on its box while the agent works, with the step it is
//! on and the agents it has at work. Pressed, it opens to the plan, each agent under the step it
//! was started for. Everything here is what the agents reported. While the line has them the trail
//! (`trail.rs`) leaves the plan and the agents to it; it leaves once nothing is left to do and the
//! answer comes, and then the trail has them all.

use std::collections::{HashMap, HashSet};
use std::f32::consts::PI;

use rune::{Curve, Easing, Edge, El, ScrollSpec, Spring, Transition, Tx, WakeKey, col, el, icon, row};
use rune_kit::{Kit, Loader};

use crate::icons;
use crate::state::Molly;
use crate::streamer::{self, one_line, text};
use crate::theme::{self, MollyColors};
use crate::thread::{Item, PlanEntry, PlanStatus, RunPanel, Thread, ThreadStatus, ToolState, ToolStep};
use crate::trail::{self, Kind, Step};

const LINE_H: f32 = 28.0;
/// A step of an agent's own.
const DID_H: f32 = 24.0;
/// The marks' column, and the room between it and the words.
const MARK: f32 = theme::ICON_ROW;
const GAP: f32 = theme::GUTTER;
/// The narrowest chat with room for those marks, and for what each agent is doing.
const WIDE: f32 = 476.0;
/// A step longer than this may not fit its line.
const LONG: f32 = 300.0;
/// Long enough for the page to come to rest.
const GLIDE_SECS: f64 = 0.5;
const GLIDE_WAKE: WakeKey = WakeKey::new(0x7072_6f67_7265_7373);

/// What the strips on screen last showed, so a change knows how to arrive.
#[derive(Default)]
pub struct Shown {
    chats: HashMap<usize, Seen>,
    glide: Glide,
    /// Agents whose own steps are unfolded in the list, by chat and the agent's key.
    unfolded: HashSet<(usize, String)>,
}

/// Whether the page over the box follows its strip opening, shutting or changing height.
#[derive(Clone, Copy, Default, PartialEq)]
enum Glide {
    #[default]
    No,
    /// From a press, which doesn't have the time.
    Asked,
    Until(f64),
}

impl Shown {
    fn glide(&mut self, now: f64, tx: &mut Tx) {
        self.glide = Glide::Until(now + GLIDE_SECS);
        tx.wake_after_key(GLIDE_WAKE, std::time::Duration::from_secs_f64(GLIDE_SECS));
    }

    pub(super) fn rests(&self, chat: usize) -> bool {
        self.chats.get(&chat).is_some_and(|c| c.rests)
    }

    pub(super) fn gliding(&self) -> bool {
        self.glide != Glide::No
    }
}

#[derive(Default)]
struct Seen {
    /// The step each agent was started for, by the agent's key.
    started: HashMap<String, String>,
    /// The parts whose change is worth a motion.
    was: Option<Vec<(String, u8)>>,
    /// Nothing is left to do, so the line went.
    rests: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum State {
    Working,
    NeedsYou,
    Done,
    Failed,
    Stopped,
}

/// Where an agent's own work is.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Place {
    /// A chat of its own.
    Chat(usize),
    /// A step of this chat's trail.
    Step(usize),
}

/// An agent this chat's agent started in this turn.
#[derive(Clone, Debug)]
struct Helper<'a> {
    key: String,
    provider: String,
    title: String,
    state: State,
    /// What it is at work on, or why it failed.
    doing: String,
    place: Place,
    /// What it did so far, for one whose work is in this chat's trail.
    steps: &'a [ToolStep],
}

impl Helper<'_> {
    fn live(&self) -> bool {
        matches!(self.state, State::Working | State::NeedsYou)
    }
}

struct Progress<'a> {
    plan: &'a [PlanEntry],
    helpers: Vec<Helper<'a>>,
}

impl<'a> Progress<'a> {
    /// Steps finished and in all, or without a plan the agents.
    fn count(&self) -> (usize, usize) {
        if self.plan.is_empty() {
            (
                self.helpers.iter().filter(|h| !matches!(h.state, State::Working | State::NeedsYou)).count(),
                self.helpers.len(),
            )
        } else {
            trail::progress(self.plan)
        }
    }

    /// The step under way, else the next one.
    fn current(&self) -> Option<usize> {
        let at = |status| self.plan.iter().position(|e| e.status == status);
        at(PlanStatus::InProgress).or_else(|| at(PlanStatus::Pending))
    }

    fn working(&self) -> impl Iterator<Item = &Helper<'a>> {
        self.helpers.iter().filter(|h| h.state == State::Working)
    }

    fn waiting(&self) -> Option<&Helper<'a>> {
        self.helpers.iter().find(|h| h.state == State::NeedsYou)
    }

    /// Whether the open list has more to say than the line does.
    fn opens(&self) -> bool {
        self.plan.len() + self.helpers.len() > 1 || self.alone().is_some_and(|h| !h.steps.is_empty())
    }

    fn alike(&self) -> bool {
        let mut kinds = self.working().map(|h| &h.provider);
        kinds.next().is_none_or(|first| kinds.all(|kind| kind == first))
    }

    /// The one agent at work, without a plan.
    fn alone(&self) -> Option<&Helper<'a>> {
        match self.helpers.as_slice() {
            [only] if self.plan.is_empty() => Some(only),
            _ => None,
        }
    }

    /// Whether any of it is still to be done.
    fn unfinished(&self) -> bool {
        self.plan.iter().any(|e| e.status != PlanStatus::Completed) || self.helpers.iter().any(Helper::live)
    }
}

/// Where this turn's items start.
fn turn_start(t: &Thread) -> usize {
    t.items.iter().rposition(|i| matches!(i, Item::User { .. })).map_or(0, |i| i + 1)
}

/// What there is to show for `t`: nothing once its turn is over and no agent it started works on,
/// or once all of it is done.
fn gather<'a>(s: &Molly, t: &'a Thread) -> Option<Progress<'a>> {
    if s.progress.rests(t.id) {
        return None;
    }
    read(s, t)
}

fn read<'a>(s: &Molly, t: &'a Thread) -> Option<Progress<'a>> {
    if t.archived {
        return None;
    }
    let turn = t.status != ThreadStatus::Idle;
    let (mut plan, mut helpers): (&[PlanEntry], Vec<Helper<'a>>) = (&[], Vec::new());
    if turn {
        for (at, item) in t.items.iter().enumerate().skip(turn_start(t)) {
            match item {
                Item::Plan { entries } => plan = entries,
                Item::Tool { id, state, summary, steps, output, .. }
                    if trail::Call::of(at, item).is_some_and(|c| c.kind() == Kind::Agent) =>
                {
                    let title = crate::activity::plain_line(summary);
                    let (state, doing) = match state {
                        ToolState::Running => {
                            (State::Working, trail::now(&trail::nested(steps), t.cwd.as_deref()).unwrap_or_default())
                        }
                        ToolState::Failed => (State::Failed, crate::activity::plain_line(output)),
                        ToolState::Stopped => (State::Stopped, String::new()),
                        _ => (State::Done, String::new()),
                    };
                    helpers.push(Helper {
                        key: format!("step-{at}-{id}"),
                        provider: t.provider.clone(),
                        state,
                        doing,
                        place: Place::Step(at),
                        steps,
                        title: if title.is_empty() { "Subagent".into() } else { title },
                    });
                }
                _ => {}
            }
        }
    }
    let started = t.turn_since.filter(|_| turn).and_then(|at| u64::try_from(at).ok());
    let mut chats: Vec<&Thread> = s
        .threads
        .iter()
        .filter(|c| {
            c.delegated_from == Some(t.id)
                && !c.archived
                && (s.delegated.contains_key(&c.id) || started.is_some_and(|at| c.created_at >= at))
        })
        .collect();
    chats.sort_by_key(|c| c.id);
    for c in chats {
        let live = s.delegated.contains_key(&c.id) || c.status != ThreadStatus::Idle;
        let state = match (&c.delegate_result, live) {
            (_, true) if c.attention() == Some(crate::activity::Attention::Input) => State::NeedsYou,
            (_, true) => State::Working,
            (Some(Err(why)), _) if why == crate::delegation::STOPPED => State::Stopped,
            (Some(Err(_)), _) => State::Failed,
            _ => State::Done,
        };
        let doing = match state {
            State::NeedsYou => c.open_question().unwrap_or_default(),
            State::Failed => c
                .delegate_result
                .as_ref()
                .and_then(|r| r.as_ref().err())
                .map(|why| crate::activity::plain_line(why))
                .unwrap_or_default(),
            State::Working => {
                s.trail.doing(c.id).map(str::to_owned).or_else(|| c.starting().map(str::to_owned)).unwrap_or_default()
            }
            _ => String::new(),
        };
        helpers.push(Helper {
            key: format!("chat-{}", c.id),
            provider: c.provider.clone(),
            title: c.title.clone(),
            state,
            doing,
            place: Place::Chat(c.id),
            steps: &[],
        });
    }
    (!plan.is_empty() || !helpers.is_empty()).then_some(Progress { plan, helpers })
}

/// Whether the line has this step of `t`'s turn, so its trail needn't say it as well: the plan and
/// the agents. A task that couldn't be given to an agent is only in the trail.
pub(super) fn has(shown: &Shown, t: &Thread, step: &Step<'_>) -> bool {
    let at = match step {
        Step::Plan { at, .. } => *at,
        Step::Calls { kind: Kind::Agent, calls } => calls[0].at,
        Step::Calls { calls, .. } if calls.iter().all(|c| c.asks_agent() && !c.failed()) => calls[0].at,
        _ => return false,
    };
    t.status != ThreadStatus::Idle && !t.archived && at >= turn_start(t) && !shown.rests(t.id)
}

/// Whether agents are at work for `t`, so all its own agent may have to do is wait.
pub(super) fn waits(s: &Molly, t: &Thread) -> bool {
    gather(s, t).is_some_and(|p| p.helpers.iter().any(Helper::live))
}

/// Called from `poll`: remembers which step each agent was started for, and asks for motion when a
/// step or an agent on screen comes to something. What an agent sends lands at once by default.
pub(crate) fn tick(s: &mut Molly, t: f64, tx: &mut Tx) {
    match s.progress.glide {
        Glide::Asked => s.progress.glide(t, tx),
        Glide::Until(end) if t >= end => s.progress.glide = Glide::No,
        _ => {}
    }
    let now = t;
    let busy = |t: &Thread| t.status != ThreadStatus::Idle;
    if s.progress.chats.is_empty() && s.delegated.is_empty() && !s.threads.iter().any(busy) {
        return;
    }
    let mut chats = std::mem::take(&mut s.progress.chats);
    let split = s.split_chats();
    let (mut moved, mut kept, mut gone) = (false, HashMap::new(), Vec::new());
    for t in &s.threads {
        let Some(p) = read(s, t) else {
            if chats.contains_key(&t.id) {
                gone.push(t.id);
                moved |= on_screen(s, split.as_deref(), t.id);
            }
            continue;
        };
        let before = chats.remove(&t.id);
        let arrived = before.is_none();
        let mut seen = before.unwrap_or_default();
        if let Some(step) = p.current() {
            for h in &p.helpers {
                seen.started.entry(h.key.clone()).or_insert_with(|| p.plan[step].content.clone());
            }
        }
        let is: Vec<(String, u8)> = p
            .plan
            .iter()
            .map(|e| (e.content.clone(), e.status as u8))
            .chain(p.helpers.iter().map(|h| (h.key.clone(), h.state as u8)))
            // What's asked takes the strip, and gives it back.
            .chain(std::iter::once((String::new(), super::ask::asks(s, t) as u8)))
            .collect();
        // A chat just opened shows its strip as it stands; a turn that makes a plan slides it in.
        // With nothing left to do, the chat's own line is the only one to say where the agent is.
        let rests = !p.unfinished();
        if rests && !seen.rests {
            gone.push(t.id);
        }
        let news =
            rests != seen.rests || seen.was.as_ref().is_some_and(|was| *was != is) || arrived && t.turn_since.is_some();
        if news && on_screen(s, split.as_deref(), t.id) {
            moved = true;
            // A list too long to show whole follows the work.
            if let Some(at) = p.current().filter(|_| shows_all(s, t, &p)) {
                tx.scroll_into_view(step_key(t.id, at));
            }
        }
        (seen.was, seen.rests) = (Some(is), rests);
        kept.insert(t.id, seen);
    }
    s.progress.chats = kept;
    // The next turn's list starts shut, however this one was left.
    s.progress.unfolded.retain(|(id, _)| !gone.contains(id));
    for t in s.threads.iter_mut().filter(|t| gone.contains(&t.id) && t.panel == Some(RunPanel::Progress)) {
        t.panel = None;
    }
    if moved && !s.reduced_motion_seen.get() {
        tx.animated();
        s.progress.glide(now, tx);
    }
}

fn on_screen(s: &Molly, split: Option<&[usize]>, id: usize) -> bool {
    s.route == crate::state::Route::Chat && (s.active_thread == Some(id) || split.is_some_and(|ids| ids.contains(&id)))
}

/// The strip's line for `t`: where its work is. `width`: the chat's own.
pub(super) fn line(s: &Molly, t: &Thread, width: f32, k: &Kit, mc: &MollyColors) -> Option<El> {
    let p = gather(s, t)?;
    Some(
        crate::motion::turns(Look { s, t, k, mc, wide: width >= WIDE, alike: p.alike() }.line(&p, shows_all(s, t, &p)))
            .key(format!("progress-{}", t.id)),
    )
}

/// Escape in the open list, or on its line, shuts it and goes back to the line.
pub(crate) fn escape(s: &mut Molly, tx: &mut Tx) -> bool {
    let split = s.split_chats();
    let Some(id) = s
        .threads
        .iter()
        .filter(|t| t.panel == Some(RunPanel::Progress) && on_screen(s, split.as_deref(), t.id))
        .map(|t| t.id)
        .find(|id| tx.focus_within(&format!("progress-open-{id}")) || tx.focus_within(&format!("progress-line-{id}")))
    else {
        return false;
    };
    fold(s, id);
    tx.focus(format!("progress-line-{id}"), true);
    true
}

/// Shuts the open list, and leaves it to the agents for the next time.
fn fold(s: &mut Molly, id: usize) {
    if let Some(t) = s.threads.iter_mut().find(|t| t.id == id) {
        t.panel = None;
    }
    s.progress.unfolded.remove(&(id, REST.to_owned()));
    s.progress.glide = Glide::Asked;
}

/// The page over the box, kept clear of the open list.
pub(super) fn clear(s: &Molly, t: &Thread, page: El, k: &Kit) -> El {
    page.mb(room(s, t)).motion(follow(s, k))
}

/// How the page follows the box: at once as it types, and gliding as the list opens on it.
pub(super) fn follow(s: &Molly, k: &Kit) -> Spring {
    if s.progress.gliding() { super::trail::fold(k) } else { Spring::NONE }
}

/// How much of the page the open list covers.
fn room(s: &Molly, t: &Thread) -> f32 {
    // A question takes the line's place, and the list with it.
    if t.panel != Some(RunPanel::Progress) || super::ask::asks(s, t) {
        return 0.0;
    }
    gather(s, t).filter(|p| shows_all(s, t, p)).map_or(0.0, |p| list_h(s, t, &p) + 4.0)
}

fn list_h(s: &Molly, t: &Thread, p: &Progress<'_>) -> f32 {
    // A short window keeps half of itself for the page and the box, and so does a pane.
    let share = if s.split_chats().is_some() { 0.25 } else { 0.5 };
    let all: f32 = rows(s, t, p).iter().map(|l| if matches!(l, Line::Did { .. }) { DID_H } else { LINE_H }).sum();
    all.min(theme::PROGRESS_H).min(s.viewport.get().1 * share)
}

/// Its list, while that is open. It comes out from behind the line and lies over the page, so
/// neither the line nor the box moves.
pub(super) fn drawer(s: &Molly, t: &Thread, width: f32, k: &Kit, mc: &MollyColors) -> Option<El> {
    let p = gather(s, t)?;
    let open = shows_all(s, t, &p);
    if !open && !s.progress.gliding() {
        return None;
    }
    let (r, fold) = (theme::RADIUS_OVERLAY, super::trail::fold(k));
    let panel = open.then(|| {
        col()
            .key("progress-panel")
            .pin(Some(0.0), None, Some(0.0), Some(0.0))
            .h(list_h(s, t, &p) + 4.0 + r)
            .px(4.0)
            .pt(4.0)
            .pb(r)
            .corners([r, r, 0.0, 0.0])
            .fill(mc.card_panel)
            .motion(fold)
            .transition(Transition::move_edge(Edge::Bottom).fade_last(0.01))
            .transition_motion(fold, fold)
            .child(Look { s, t, k, mc, wide: width >= WIDE, alike: p.alike() }.list(&p))
    });
    // It ends where the line begins, but for the line's round corners.
    let window = crate::motion::leaves(el())
        .key("progress-window")
        .pin(Some(0.0), None, Some(0.0), Some(-r))
        .h(theme::PROGRESS_H + 4.0 + r)
        .clip_rounded(0.0)
        .children(panel);
    Some(el().key(format!("progress-open-{}", t.id)).w_full().h(0.0).child(window))
}

/// A row of the open list.
enum Line {
    /// What isn't under way, in a few words. It folds away until asked for.
    Rest {
        says: String,
        done: bool,
    },
    Step(usize),
    Helper {
        at: usize,
        under: bool,
    },
    /// One of the steps of agent `at`, by its place among them.
    Did {
        at: usize,
        n: usize,
        under: bool,
    },
}

/// What `Shown::unfolded` calls the rest.
const REST: &str = "rest";

/// Whether the open list shows the plan: with agents in the turn, only once it is asked for.
fn shows_plan(s: &Molly, t: &Thread, p: &Progress<'_>) -> bool {
    !p.plan.is_empty() && (p.helpers.is_empty() || s.progress.unfolded.contains(&(t.id, REST.to_owned())))
}

/// The agents at work, and those that stopped short. The rest is one row that unfolds to the plan
/// with each agent under the step it was started for. A turn without agents has only the plan.
fn rows(s: &Molly, t: &Thread, p: &Progress<'_>) -> Vec<Line> {
    let unfolded = |key: &str| s.progress.unfolded.contains(&(t.id, key.to_owned()));
    // An agent, then what it did when that is unfolded. Alone, the line has already named it.
    let push = |rows: &mut Vec<Line>, at: usize, under: bool| {
        let h = &p.helpers[at];
        let alone = p.alone().is_some();
        if !alone {
            rows.push(Line::Helper { at, under });
        }
        if alone || unfolded(&h.key) {
            rows.extend((0..trail::nested(h.steps).len()).map(|n| Line::Did { at, n, under }));
        }
    };
    let mut rows = Vec::new();
    let (done, of) = p.count();
    // Open, the line under the list has the count.
    if !p.plan.is_empty() && !p.helpers.is_empty() {
        rows.push(Line::Rest {
            says: if unfolded(REST) { "Plan".into() } else { format!("{done} of {of} done") },
            done: done > 0,
        });
    }
    if !shows_plan(s, t, p) {
        let ended: Vec<usize> = (0..p.helpers.len()).filter(|&at| p.helpers[at].state == State::Done).collect();
        // One says itself in the room a count would take.
        let folds = p.plan.is_empty() && ended.len() > 1;
        if folds {
            rows.push(Line::Rest { says: format!("{} agents done", ended.len()), done: true });
        }
        let all = p.plan.is_empty() && (!folds || unfolded(REST));
        for at in 0..p.helpers.len() {
            if all || !ended.contains(&at) {
                push(&mut rows, at, false);
            }
        }
        return rows;
    }
    let (current, seen) = (p.current(), s.progress.chats.get(&t.id));
    let home = |h: &Helper<'_>| {
        let step =
            seen.and_then(|s| s.started.get(&h.key)).and_then(|step| p.plan.iter().position(|e| e.content == *step));
        step.or(current).unwrap_or(p.plan.len() - 1)
    };
    // A finished step folds its agents away, but for one still at work or one that failed.
    let under = |n: usize| -> Vec<usize> {
        p.helpers
            .iter()
            .enumerate()
            .filter(|(_, h)| home(h) == n)
            .filter(|(_, h)| {
                p.plan[n].status != PlanStatus::Completed
                    || matches!(h.state, State::Working | State::NeedsYou | State::Failed)
            })
            .map(|(at, _)| at)
            .collect()
    };
    for n in 0..p.plan.len() {
        rows.push(Line::Step(n));
        for at in under(n) {
            push(&mut rows, at, true);
        }
    }
    rows
}

/// Whether there is more to show than the line, and height to show it in.
fn opens(s: &Molly, p: &Progress<'_>) -> bool {
    p.opens() && s.viewport.get().1 >= super::composer::TINY
}

fn shows_all(s: &Molly, t: &Thread, p: &Progress<'_>) -> bool {
    opens(s, p) && t.panel == Some(RunPanel::Progress)
}

#[derive(Clone, Copy)]
struct Look<'a> {
    s: &'a Molly,
    t: &'a Thread,
    k: &'a Kit,
    mc: &'a MollyColors,
    wide: bool,
    /// The agents at work are all of one kind.
    alike: bool,
}

impl Look<'_> {
    /// The line that stays: where the work is.
    fn line(&self, p: &Progress<'_>, open: bool) -> El {
        let Look { t, k, mc, wide, .. } = *self;
        let id = t.id;
        let (done, of) = p.count();
        let plan = shows_plan(self.s, t, p);
        let waiting = p.waiting();
        let working = p.working().count();
        let agents = |n: usize| if n == 1 { "1 agent".to_owned() } else { format!("{n} agents") };
        let says = if let Some(h) = waiting {
            format!("{} needs you", h.title)
        } else if open && plan {
            // The list above has the step.
            format!("{done} of {of} done")
        } else if let Some(step) = p.current() {
            crate::activity::plain_line(&p.plan[step].content)
        } else if let Some(only) = p.alone() {
            only.title.clone()
        } else if open {
            agents(working)
        } else {
            p.working().next().map(|h| h.title.clone()).unwrap_or_default()
        };
        let mut label = says.clone();
        if of > 1 {
            label.push_str(&format!(", {done} of {of} finished"));
        }
        if working > 0 && p.alone().is_none() {
            label.push_str(&format!(", {} at work", agents(working)));
        }

        let mark = if waiting.is_some() {
            el().size(6.0, 6.0).radius(theme::RADIUS_FULL).fill(mc.attention)
        } else {
            Loader::new().size(MARK).color(mc.text).fps(30.0).build(k)
        };
        // The ring says it works, and pointing at the line turns it into the way in. The same
        // line is the way out.
        let folds = opens(self.s, p);
        let mark = row().size(MARK, MARK).center().child(mark);
        let mark = if folds && !open { mark.group_opacity(1.0, 0.0) } else { mark };
        let turned = |deg: f32| crate::shell::turned(&icons::CHEVRON_DOWN, deg, k, mc.text_muted);
        let chevron = (folds && !open).then(|| {
            turned(PI).pin(Some((MARK - 12.0) / 2.0), Some((MARK - 12.0) / 2.0), None, None).group_opacity(0.0, 1.0)
        });
        let shuts = (folds && open).then(|| {
            row().key("progress-shuts").size(MARK, MARK).center().shrink_by(0.0).a11y_hidden().child(turned(0.0))
        });
        let words = row()
            .key(format!("progress-says-{says}"))
            .min_w(0.0)
            .shrink()
            .transition(Transition::opacity())
            .transition_motion(Curve::tween(0.2, Easing::EASE_IN_OUT), Curve::tween(0.06, Easing::EASE_OUT))
            .child(one_line(says).font(k.ty.ui).color(mc.text).shrink().min_w(0.0));
        // What the only agent is doing. Open, its steps say it.
        let doing = p.alone().filter(|h| wide && !open && !h.doing.is_empty()).map(|h| {
            one_line(h.doing.clone()).key("progress-doing").font(k.ty.small).color(mc.text_dim).shrink().min_w(0.0)
        });
        let many = (wide && !open && waiting.is_none() && working > 1)
            .then(|| text(agents(working)).key("progress-agents").font(k.ty.small).color(mc.text_dim).shrink_by(0.0));
        let mut line = row()
            .key(format!("progress-line-{id}"))
            .label(streamer::plain(&label))
            .grow(1.0)
            .min_w(0.0)
            .h(LINE_H)
            .px(GAP)
            .gap(GAP)
            .center_y()
            .radius(theme::RADIUS_ROW)
            .child(
                row().key("mark").size(MARK, MARK).center().shrink_by(0.0).a11y_hidden().child(mark).children(chevron),
            )
            .child(
                row()
                    .key("progress-says")
                    .grow(1.0)
                    .min_w(0.0)
                    .gap(GAP)
                    .center_y()
                    .clip_rounded(0.0)
                    .child(words)
                    .children(doing),
            )
            .children(many)
            .children(shuts);
        if folds {
            let (at, solo) = (p.current(), p.helpers.is_empty());
            line = line
                .hover_group()
                .role("button")
                .expanded(open)
                .focusable(true)
                .hover(mc.hover)
                .press(mc.press)
                .on_press_tx(move |s: &mut Molly, tx| {
                    if open {
                        return fold(s, id);
                    }
                    let Some(t) = s.threads.iter_mut().find(|t| t.id == id) else { return };
                    t.panel = Some(RunPanel::Progress);
                    // Opened to the plan, it stays the plan when agents start.
                    if solo {
                        s.progress.unfolded.insert((id, REST.to_owned()));
                    }
                    s.progress.glide = Glide::Asked;
                    if let Some(at) = at {
                        tx.scroll_into_view(step_key(id, at));
                    }
                });
        } else if let Some(only) = p.alone() {
            line = self.goes(line, only);
        }
        let answer = waiting
            .and_then(|h| match h.place {
                Place::Chat(chat) => Some(chat),
                Place::Step(_) => None,
            })
            .map(|chat| {
                crate::overlays::dialogs::quiet_labeled(
                    format!("progress-answer-{id}"),
                    "Answer",
                    k,
                    mc,
                    move |s: &mut Molly| super::ask::answer_agent(s, chat),
                )
                .shrink_by(0.0)
            });
        row().w_full().center_y().gap(4.0).child(line).children(answer)
    }

    fn list(&self, p: &Progress<'_>) -> El {
        let mut list = col().key("progress-list").role("list").w_full();
        for line in rows(self.s, self.t, p) {
            // An agent stands in under its step.
            let (under, line) = match line {
                Line::Rest { says, done } => (false, self.rest(says, done)),
                Line::Step(n) => (false, self.step(n, &p.plan[n])),
                Line::Helper { at, under } => (under, self.helper(&p.helpers[at])),
                Line::Did { at, n, under } => (under, self.did(&p.helpers[at], n, p.alone().is_some())),
            };
            list = list.child(
                (if under { line.pl(MARK + GAP) } else { line })
                    .transition(Transition::opacity())
                    .transition_motion(Curve::tween(0.2, Easing::EASE_OUT), Curve::tween(0.06, Easing::EASE_OUT)),
            );
        }
        col()
            .key("progress-scroll")
            .w_full()
            .h_full()
            .child(list)
            .scroll(ScrollSpec::default())
            .scroll_edge_fade(2.0 * theme::GUTTER)
    }

    /// What isn't under way, in one row. Pressing it shows it.
    fn rest(&self, says: String, done: bool) -> El {
        let Look { s, t, k, mc, .. } = *self;
        let key = (t.id, REST.to_owned());
        let open = s.progress.unfolded.contains(&key);
        let mark = if open {
            crate::shell::turned(&icons::CHEVRON_DOWN, 0.0, k, mc.text_muted)
        } else {
            icon(if done { &icons::CIRCLE_CHECK } else { &icons::CIRCLE }, MARK).color(mc.text_muted)
        };
        row()
            .key(format!("progress-rest-{}", t.id))
            .role("button")
            .expanded(open)
            .focusable(true)
            .label(says.clone())
            .w_full()
            .h(LINE_H)
            .px(GAP)
            .gap(GAP)
            .center_y()
            .radius(theme::RADIUS_ROW)
            .hover(mc.hover)
            .press(mc.press)
            .child(row().size(MARK, MARK).center().shrink_by(0.0).a11y_hidden().child(mark))
            .child(text(says).font(k.ty.ui).color(mc.text_muted))
            .on_press(move |s: &mut Molly| {
                s.progress.glide = Glide::Asked;
                if !s.progress.unfolded.remove(&key) {
                    s.progress.unfolded.insert(key.clone());
                }
            })
    }

    fn step(&self, n: usize, e: &PlanEntry) -> El {
        let Look { s, t, k, mc, .. } = *self;
        let done = e.status == PlanStatus::Completed;
        let mark = if e.status == PlanStatus::InProgress && t.status == ThreadStatus::Working {
            // The line under the list has the ring.
            el().size(6.0, 6.0).radius(theme::RADIUS_FULL).fill(mc.text)
        } else {
            let ink = if done { mc.text_muted } else { mc.text_dim };
            s.morphs.switching(
                format!("progress-{}-{n}", t.id),
                [&icons::CIRCLE, &icons::CIRCLE_CHECK],
                done,
                MARK,
                ink,
            )
        };
        let ink = if e.status == PlanStatus::InProgress {
            mc.text
        } else if done {
            mc.text_muted
        } else {
            mc.text_dim
        };
        let said = format!(
            "{}, {}",
            crate::activity::plain_line(&e.content),
            match e.status {
                PlanStatus::Completed => "done",
                PlanStatus::InProgress => "in progress",
                PlanStatus::Pending => "to do",
            }
        );
        // A step too long for its line says all of itself when pointed at.
        let long = rune::text::advance(&crate::activity::plain_line(&e.content), k.ty.ui) > LONG;
        let line = row().key(step_key(t.id, n));
        let line = if long { line.help(streamer::plain(&crate::activity::plain_line(&e.content))) } else { line };
        line.role("listitem")
            .label(streamer::plain(&said))
            .w_full()
            .h(LINE_H)
            .px(GAP)
            .gap(GAP)
            .center_y()
            .child(row().size(MARK, MARK).center().shrink_by(0.0).a11y_hidden().child(mark))
            .child(
                one_line(crate::activity::plain_line(&e.content))
                    .font(k.ty.ui)
                    .color(ink)
                    .grow(1.0)
                    .shrink()
                    .min_w(0.0),
            )
    }

    /// One of the steps an agent of this chat's own took. `alone`: under the line that names it.
    fn did(&self, h: &Helper<'_>, n: usize, alone: bool) -> El {
        let Look { t, k, mc, .. } = *self;
        let steps = trail::nested(h.steps);
        let Some(Step::Calls { kind, calls }) = steps.get(n) else { return row() };
        let running = h.state == State::Working && calls.iter().any(|c| c.state == ToolState::Running);
        let words = trail::title(*kind, calls, running, t.cwd.as_deref()).line();
        let failed = calls.iter().any(trail::Call::failed);
        row()
            .key(did_key(t.id, &h.key, n))
            .role("listitem")
            .w_full()
            .h(DID_H)
            .pl(if alone { GAP + MARK + GAP } else { 2.0 * GAP + MARK })
            .pr(GAP)
            .gap(GAP)
            .center_y()
            .label(streamer::plain(&if failed { format!("{words}, failed") } else { words.clone() }))
            .child(
                one_line(words)
                    .font(k.ty.small)
                    .color(if running { mc.text_muted } else { mc.text_dim })
                    .shrink()
                    .min_w(0.0),
            )
            .children(failed.then(|| text("Failed").font(k.ty.small).color(mc.danger_text).shrink_by(0.0)))
    }

    fn helper(&self, h: &Helper<'_>) -> El {
        let Look { s, t, k, mc, wide, .. } = *self;
        let unfolded = s.progress.unfolded.contains(&(t.id, h.key.clone()));
        let live = h.live();
        let stops = live && matches!(h.place, Place::Chat(_));
        let ended = match h.state {
            State::Failed => Some(("Failed", mc.danger_text)),
            State::Stopped => Some(("Stopped", mc.text_muted)),
            State::NeedsYou => Some(("Needs you", mc.text)),
            _ => None,
        };
        let mut said = h.title.clone();
        for part in
            [ended.map(|(e, _)| e.to_owned()), Some(h.doing.clone())].into_iter().flatten().filter(|p| !p.is_empty())
        {
            said.push_str(&format!(", {part}"));
        }
        let mark = match h.state {
            // Who does it says something only where they differ.
            State::Working if self.alike => el(),
            State::Working => crate::shell::provider_mark(&h.provider, MARK, mc.text, k, mc),
            State::NeedsYou => el().size(6.0, 6.0).radius(theme::RADIUS_FULL).fill(mc.attention),
            State::Done => icon(&icons::CIRCLE_CHECK, MARK).color(mc.text_muted),
            State::Failed => icon(&icons::CIRCLE_X, MARK).color(mc.danger_text),
            State::Stopped => icon(&icons::CIRCLE, MARK).color(mc.text_dim),
        };
        let line = row()
            .key(format!("progress-{}", h.key))
            .label(streamer::plain(&said))
            .grow(1.0)
            .min_w(0.0)
            .h(LINE_H)
            .px(GAP)
            .gap(GAP)
            .center_y()
            .radius(theme::RADIUS_ROW)
            .child(row().key("state").size(MARK, MARK).center().shrink_by(0.0).a11y_hidden().child(mark))
            .child(
                one_line(h.title.clone())
                    .key("title")
                    .font(k.ty.ui)
                    .color(if live { mc.text } else { mc.text_muted })
                    .shrink()
                    .min_w(0.0),
            )
            .children(ended.map(|(e, ink)| text(e).font(k.ty.small).color(ink).shrink_by(0.0)))
            // Its end leaves room for the key that stops it.
            .child(
                row().grow(1.0).shrink().min_w(0.0).pr(if stops { MARK + GAP } else { 0.0 }).children(
                    (wide && !unfolded && !h.doing.is_empty())
                        .then(|| one_line(h.doing.clone()).font(k.ty.small).color(mc.text_dim).shrink().min_w(0.0)),
                ),
            );
        // Pointing at one at work shows the key that stops it.
        let stop = match h.place {
            Place::Chat(id) if stops => Some(
                super::chat::tiny_key(
                    format!("progress-stop-{id}"),
                    &icons::STOP,
                    format!("Stop {}", h.title),
                    k,
                    mc,
                    move |s| s.stop_chat(id),
                )
                .pin(None, Some((LINE_H - 24.0) / 2.0), Some(GAP + MARK / 2.0 - 12.0), None)
                .group_opacity(0.0, 1.0),
            ),
            _ => None,
        };
        row()
            .key(format!("progress-row-{}", h.key))
            .w_full()
            .min_w(0.0)
            .center_y()
            .hover_group()
            .child(self.goes(line, h))
            .children(stop)
    }

    /// What its row has no room for: a long name, and what it does or why it failed.
    fn tip(&self, row: El, h: &Helper<'_>, more: &str) -> El {
        let room = self.wide && h.state != State::Failed && rune::text::advance(&h.title, self.k.ty.ui) <= LONG;
        let doing = if room { "" } else { h.doing.as_str() };
        let more = [doing, more].into_iter().filter(|l| !l.is_empty()).collect::<Vec<_>>().join("\n");
        crate::tips::cut_and(row, "title", streamer::plain(&h.title), &streamer::plain(&more))
    }

    /// Pressing an agent shows its work: its own chat, or its steps right under it.
    fn goes(&self, row: El, h: &Helper<'_>) -> El {
        let id = self.t.id;
        let line = |row: El| row.role("button").focusable(true).hover(self.mc.hover).press(self.mc.press);
        match h.place {
            Place::Chat(chat) => {
                line(self.tip(row, h, "Open its chat")).on_press(move |s: &mut Molly| s.open_chat(chat))
            }
            Place::Step(_) if h.steps.is_empty() => self.tip(row, h, ""),
            Place::Step(_) => {
                let (key, last) =
                    ((id, h.key.clone()), did_key(id, &h.key, trail::nested(h.steps).len().saturating_sub(1)));
                line(self.tip(row, h, "")).expanded(self.s.progress.unfolded.contains(&key)).on_press_tx(
                    move |s: &mut Molly, tx| {
                        s.progress.glide = Glide::Asked;
                        if !s.progress.unfolded.remove(&key) {
                            s.progress.unfolded.insert(key.clone());
                            tx.scroll_into_view(last.clone());
                        }
                    },
                )
            }
        }
    }
}

fn did_key(id: usize, agent: &str, n: usize) -> String {
    format!("progress-did-{id}-{agent}-{n}")
}
fn step_key(id: usize, n: usize) -> String {
    format!("progress-step-{id}-{n}")
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::pages::trail_scenes;
    use crate::tests::{rect_of, texts_in};
    use rune::motion_gate::{Run, check};
    use rune::{Env, Runtime};

    fn state(scene: fn(&mut Molly)) -> Molly {
        let mut s = crate::tests::hermetic();
        scene(&mut s);
        s
    }

    fn window(s: Molly, (w, h): (f32, f32)) -> Runtime<Molly> {
        let mut rt = Runtime::new(s, crate::shell::view, (w, h), Env::new(false, 1.0));
        poll(&mut rt, 0.0);
        rt
    }

    fn poll(rt: &mut Runtime<Molly>, t: f64) {
        rt.update(|s, tx| tick(s, t, tx));
        rt.frame(0.016);
        rt.settle_all();
        rt.frame(0.016);
    }

    #[test]
    fn the_last_row_of_a_long_list_scrolls_clear_of_the_line() {
        let mut s = state(trail_scenes::team_open);
        let steps = (0..20)
            .map(|n| PlanEntry {
                content: format!("Step {n}"),
                status: if n == 0 { PlanStatus::InProgress } else { PlanStatus::Pending },
            })
            .collect();
        s.threads[0].items.push(Item::Plan { entries: steps });
        s.progress.unfolded.insert((1, REST.to_owned()));
        let mut rt = window(s, (1240.0, 780.0));
        rt.update(|_, tx| tx.scroll_into_view(step_key(1, 19)));
        poll(&mut rt, 1.0);
        rt.frame(1.0);
        let [_, y, _, h] = rect_of(&rt, &step_key(1, 19));
        assert!(
            y + h <= rect_of(&rt, "progress-line-1")[1] + 0.5,
            "{} over {}",
            y + h,
            rect_of(&rt, "progress-line-1")[1]
        );
    }

    #[test]
    fn escape_shuts_the_open_list_and_goes_back_to_its_line() {
        let mut rt = window(state(trail_scenes::team_open), (1240.0, 780.0));
        let escape = |rt: &mut Runtime<Molly>| {
            crate::tests::press(rt, rune::Key::Escape, rune::Mods::default());
            poll(rt, 1.0);
        };
        rt.on_key = Some(crate::shell::on_key);
        rt.update(|_, tx| tx.focus("progress-chat-3", true));
        rt.frame(0.016);
        escape(&mut rt);
        assert!(rt.state.threads[0].panel.is_none());
        assert_eq!(rt.presented_focus_key(), Some("progress-line-1"));
        // From the box it does what it always did.
        rt.state.threads[0].panel = Some(RunPanel::Progress);
        rt.update(|_, tx| tx.focus("input", false));
        rt.frame(0.016);
        escape(&mut rt);
        assert!(rt.state.threads[0].panel.is_some());
    }

    #[test]
    fn an_agent_that_failed_says_why_and_a_long_name_is_whole_in_the_tooltip() {
        const LONG_NAME: &str =
            "Check that every price, discount and yearly total on the page matches the finance team's spreadsheet";
        let mut s = state(trail_scenes::team_open);
        s.delegated.remove(&3);
        s.threads[2].status = ThreadStatus::Idle;
        s.threads[2].created_at = crate::clock::now() as u64;
        s.threads[2].delegate_result = Some(Err("Sign in to OpenCode first.\nexit 1".into()));
        let mut rt = window(s, (1240.0, 780.0));
        let row = texts_in(&rt, "progress-chat-3").join("|");
        assert!(row.contains("Failed") && row.ends_with("Sign in to OpenCode first."), "{row}");
        rt.state.threads[2].title = LONG_NAME.into();
        rt.update(|_, tx| tx.focus("progress-chat-3", true));
        rt.frame(0.016);
        let said = rt.help_tooltip().map(|(said, _)| said.to_owned()).unwrap_or_default();
        assert!(
            said.starts_with(LONG_NAME)
                && said.contains("Sign in to OpenCode first.")
                && said.ends_with("Open its chat"),
            "{said}"
        );
    }

    fn press(rt: &mut Runtime<Molly>, key: &str) {
        rt.try_click(key).unwrap();
        rt.settle_all();
        rt.frame(0.016);
    }

    /// The titles in the order the open list has them, agents marked with `>`.
    fn order(s: &Molly) -> Vec<String> {
        let t = &s.threads[0];
        let p = gather(s, t).unwrap();
        rows(s, t, &p)
            .iter()
            .map(|l| match *l {
                Line::Rest { ref says, .. } => says.clone(),
                Line::Step(n) => p.plan[n].content.clone(),
                Line::Helper { at, .. } => format!("> {}", p.helpers[at].title),
                Line::Did { n, .. } => format!("- {n}"),
            })
            .collect()
    }

    fn set_plan(s: &mut Molly, done: usize) {
        for item in &mut s.threads[0].items {
            if let Item::Plan { entries } = item {
                for (n, e) in entries.iter_mut().enumerate() {
                    e.status = if n < done {
                        PlanStatus::Completed
                    } else if n == done {
                        PlanStatus::InProgress
                    } else {
                        PlanStatus::Pending
                    };
                }
            }
        }
    }

    #[test]
    fn agents_stay_under_the_step_they_were_started_for() {
        let mut rt = window(state(trail_scenes::team), (1240.0, 780.0));
        assert_eq!(
            order(&rt.state),
            [
                "2 of 5 done",
                "> Check the page on a phone",
                "> Test the yearly switch",
                "> Translate the page to German"
            ]
        );
        rt.update(|s, _| {
            s.progress.unfolded.insert((1, REST.into()));
        });
        assert_eq!(
            order(&rt.state),
            [
                "Plan",
                "Read the old page and the new prices",
                "Update the prices",
                "Check the page from every side",
                "> Compare the plan names with the docs",
                "> Check the page on a phone",
                "> Test the yearly switch",
                "> Translate the page to German",
                "Write the release note",
                "Open a pull request",
            ]
        );
        rt.update(|s, _| set_plan(s, 3));
        poll(&mut rt, 1.0);
        // The one that's done folds away with its step. The others are still at work there.
        assert_eq!(
            order(&rt.state)[3..],
            [
                "Check the page from every side",
                "> Check the page on a phone",
                "> Test the yearly switch",
                "> Translate the page to German",
                "Write the release note",
                "Open a pull request",
            ]
        );
    }

    #[test]
    fn the_strip_is_there_only_while_there_is_work() {
        let mut rt = window(state(trail_scenes::team), (1240.0, 780.0));
        assert!(rt.find("progress-line-1").is_some());
        // The turn is over, but two chats it started work on: they are all there is to show.
        rt.update(|s, _| {
            s.threads[0].settle_turn();
            s.threads[0].status = ThreadStatus::Idle;
        });
        poll(&mut rt, 1.0);
        assert_eq!(order(&rt.state), ["> Test the yearly switch", "> Translate the page to German"]);
        rt.update(|s, _| s.delegated.clear());
        poll(&mut rt, 2.0);
        assert!(rt.find("progress-line-1").is_none());
        assert!(
            rt.state.progress.chats.is_empty() || !rt.state.progress.chats.contains_key(&1),
            "and nothing is kept of it"
        );
    }

    #[test]
    fn the_list_opens_without_moving_the_box() {
        let mut rt = window(state(trail_scenes::team), (1240.0, 780.0));
        let (line, page) = (rect_of(&rt, "progress-line-1"), rect_of(&rt, "timeline-wrap-1"));
        press(&mut rt, "progress-line-1");
        assert_eq!(rect_of(&rt, "progress-line-1"), line);
        assert!(rect_of(&rt, "timeline-wrap-1")[3] < page[3] - 100.0, "the page ends above the list");
        let step = rect_of(&rt, "progress-chat-3");
        assert!(step[1] + step[3] <= line[1], "the last agent is over the line");
        press(&mut rt, "progress-line-1");
        assert_eq!(rect_of(&rt, "timeline-wrap-1"), page);
        poll(&mut rt, 1.0);
        poll(&mut rt, 2.0);
        assert!(rt.find("progress-step-1-0").is_none());
    }

    #[test]
    fn a_chat_in_its_own_window_has_the_list_too() {
        let mut s = state(trail_scenes::team);
        s.detached.insert("chat-1".into(), 1);
        let mut rt = Runtime::new(s, crate::pages::chat::detached_view, (820.0, 720.0), Env::new(false, 1.0));
        rt.set_window_key(Some("chat-1"));
        rt.state.viewport.set((1240.0, 780.0));
        poll(&mut rt, 0.0);
        let line = rect_of(&rt, "progress-line-1");
        press(&mut rt, "progress-line-1");
        assert_eq!(rect_of(&rt, "progress-line-1"), line);
        let step = rect_of(&rt, "progress-chat-3");
        assert!(step[1] + step[3] <= line[1]);
    }

    #[test]
    fn opening_and_shutting_the_list_never_jumps() {
        let mut run = Run::new(
            Runtime::new(state(trail_scenes::team), crate::shell::view, (1240.0, 780.0), Env::new(true, 1.0)),
            60.0,
        );
        run.idle(1.0);
        run.step();
        for _ in 0..2 {
            run.act("progress-line-1", |rt| Run::tap(rt, "progress-line-1"));
            run.play(0.45);
        }
        let bad: Vec<String> = check(&run.rec)
            .iter()
            .filter(|f| ["jump", "appear-then-jump", "reversal", "overshoot", "jiggle", "remount"].contains(&f.kind))
            .map(|f| format!("{} {} {}", f.kind, f.element, f.detail))
            .collect();
        assert!(bad.is_empty(), "{}", bad.join("\n"));
    }

    #[test]
    fn the_chat_leaves_the_agents_to_the_line() {
        let mut rt = window(state(trail_scenes::team), (1240.0, 780.0));
        let in_trail = |rt: &Runtime<Molly>| {
            rt.elements()
                .iter()
                .any(|e| !e.exiting && e.key.as_deref().is_some_and(|k| k.starts_with("tool-") && k.ends_with("-a2")))
        };
        assert!(!in_trail(&rt), "the line has them");
        press(&mut rt, "progress-line-1");
        let agent = rt
            .elements()
            .iter()
            .find_map(|e| e.key.clone().filter(|k| k.starts_with("progress-step-") && k.ends_with("-a2")))
            .unwrap();
        press(&mut rt, &agent);
        assert!(
            rt.elements()
                .iter()
                .any(|e| e.key.as_deref().is_some_and(|k| k.starts_with("progress-did-1-") && k.contains("-a2-"))),
            "its steps unfold in the list"
        );
        // Once the turn is over the trail has everything.
        rt.update(|s, _| {
            s.threads[0].settle_turn();
            s.threads[0].status = ThreadStatus::Idle;
            s.delegated.clear();
            for first in 0..s.threads[0].items.len() {
                s.expanded_tools.insert(format!("1:run:{first}"));
            }
        });
        poll(&mut rt, 1.0);
        assert!(in_trail(&rt));
        assert!(rt.state.threads[0].panel.is_none(), "the next list starts shut");
    }

    #[test]
    fn an_open_list_keeps_its_shape() {
        // Opened to the agents, the plan doesn't come back by itself when they finish.
        let mut rt = window(state(trail_scenes::team), (1240.0, 780.0));
        press(&mut rt, "progress-line-1");
        rt.update(|s, _| {
            set_plan(s, 3);
            s.delegated.clear();
            for t in &mut s.threads[1..] {
                t.status = ThreadStatus::Idle;
            }
            for item in &mut s.threads[0].items {
                if let Item::Tool { state, .. } = item {
                    *state = ToolState::Done;
                }
            }
        });
        poll(&mut rt, 1.0);
        assert_eq!(order(&rt.state), ["3 of 5 done"]);
        assert!(rt.find("progress-says-Write the release note").is_some());
        // Opened to the plan, it stays the plan when an agent starts.
        let mut rt = window(
            state(|s| {
                trail_scenes::team(s);
                s.delegated.clear();
                s.threads.truncate(1);
                s.threads[0].items.retain(|i| !matches!(i, Item::Tool { id, .. } if id.starts_with('a')));
            }),
            (1240.0, 780.0),
        );
        assert_eq!(order(&rt.state).len(), 5);
        press(&mut rt, "progress-line-1");
        rt.update(|s, _| {
            let mut from = crate::tests::hermetic();
            trail_scenes::team(&mut from);
            s.threads[0].items.extend(
                from.threads[0].items.iter().filter(|i| matches!(i, Item::Tool { id, .. } if id == "a2")).cloned(),
            );
        });
        poll(&mut rt, 1.0);
        assert_eq!(order(&rt.state).len(), 7, "the plan, a row to fold it and the agent");
    }

    #[test]
    fn an_open_list_names_the_step_once() {
        let mut rt = window(state(trail_scenes::team), (1240.0, 780.0));
        let says = |rt: &Runtime<Molly>, words: &str| rt.find(&format!("progress-says-{words}")).is_some();
        press(&mut rt, "progress-line-1");
        assert!(
            rt.find("progress-step-1-2").is_none() && says(&rt, "Check the page from every side"),
            "the line has it"
        );
        press(&mut rt, "progress-rest-1");
        assert!(rt.find("progress-step-1-2").is_some() && says(&rt, "2 of 5 done"), "the list has it");
        rt.update(|s, _| s.threads[0].items.retain(|i| !matches!(i, Item::Plan { .. })));
        poll(&mut rt, 1.0);
        assert!(says(&rt, "3 agents"));
        press(&mut rt, "progress-line-1");
        assert!(says(&rt, "Check the page on a phone"), "one of them by name");
    }

    #[test]
    fn the_chat_rests_while_agents_work_for_it() {
        let mut s = state(trail_scenes::team);
        assert!(waits(&s, &s.threads[0]));
        s.progress.chats.entry(1).or_default().rests = true;
        assert!(!waits(&s, &s.threads[0]));
        // Its line has no clock and no spinner then. It says what was done.
        let mut rt = window(state(trail_scenes::team), (1240.0, 780.0));
        assert!(rt.find("elapsed").is_none());
        // Something of its own brings the line to life.
        rt.update(|s, _| s.threads[0].thinking = "What is left".into());
        poll(&mut rt, 1.0);
        assert!(rt.find("elapsed").is_some());
    }

    #[test]
    fn a_chat_that_only_waits_for_its_agents_never_says_it_worked() {
        let mut s = state(trail_scenes::team);
        // Starting them is all it did.
        s.threads[0].items.retain(|i| {
            !matches!(i, Item::Assistant { .. }) && !matches!(i, Item::Tool { name, .. } if name != "Task")
        });
        s.threads[0].items.insert(1, Item::Thought { text: "Who can do what".into() });
        let rt = window(s, (1240.0, 780.0));
        let said = crate::tests::texts_in(&rt, &crate::pages::chat::timeline_key(1)).join("\n");
        assert!(said.contains("Working") && !said.contains("Worked"), "{said}");
    }

    #[test]
    fn the_line_leaves_once_nothing_is_left_to_do() {
        let mut rt = window(state(trail_scenes::team), (1240.0, 780.0));
        let finish = |s: &mut Molly| {
            set_plan(s, 5);
            s.delegated.clear();
            for t in &mut s.threads[1..] {
                t.status = ThreadStatus::Idle;
            }
            for item in &mut s.threads[0].items {
                if let Item::Tool { state, .. } = item {
                    *state = ToolState::Done;
                }
            }
        };
        rt.update(|s, _| finish(s));
        poll(&mut rt, 1.0);
        assert!(rt.find("progress-line-1").is_none(), "the agent still works, and only its own line says so");
        // More to do brings it back.
        rt.update(|s, _| set_plan(s, 4));
        poll(&mut rt, 4.0);
        assert!(rt.find("progress-line-1").is_some());
    }

    #[test]
    fn one_agent_opens_into_its_own_steps() {
        let mut rt = window(
            state(|s| {
                trail_scenes::team(s);
                s.delegated.clear();
                s.threads.truncate(1);
                s.threads[0]
                    .items
                    .retain(|i| !matches!(i, Item::Plan { .. }) && !matches!(i, Item::Tool { id, .. } if id == "a1"));
            }),
            (1240.0, 780.0),
        );
        let p = gather(&rt.state, &rt.state.threads[0]).unwrap();
        assert_eq!(p.alone().unwrap().title, "Check the page on a phone");
        press(&mut rt, "progress-line-1");
        assert!(rt.elements().iter().any(|e| e.key.as_deref().is_some_and(|k| k.starts_with("progress-did-1-"))));
        assert_eq!(order(&rt.state).first().map(String::as_str), Some("- 0"), "the line has named it already");
    }

    #[test]
    fn a_waiting_agent_is_one_press_away() {
        let mut rt = window(state(trail_scenes::team_asks), (1240.0, 780.0));
        // It asks right there. Put off, it's a press away.
        assert!(rt.find("approval-r-allow").is_some() && rt.find("progress-answer-1").is_none());
        press(&mut rt, "ask-later-2");
        assert!(rt.find("ask").is_none());
        press(&mut rt, "progress-answer-1");
        assert!(rt.find("approval-r-allow").is_some());
        assert_eq!(rt.state.active_thread, Some(1));
        press(&mut rt, "ask-from-2");
        assert_eq!(rt.state.active_thread, Some(2));
    }

    #[test]
    fn pressing_an_agent_shows_its_work() {
        let mut rt = window(state(trail_scenes::team_open), (1240.0, 780.0));
        press(&mut rt, "progress-chat-3");
        assert_eq!(rt.state.active_thread, Some(3));
    }

    #[test]
    fn the_trail_has_the_plan_once_the_box_does_not() {
        let mut rt = window(state(trail_scenes::planned), (1240.0, 780.0));
        assert!(rt.find("plan-1").is_none(), "the box has it");
        rt.update(|s, _| {
            s.expanded_tools.insert("1:run:1".into());
            s.threads[0].settle_turn();
            s.threads[0].status = ThreadStatus::Idle;
        });
        poll(&mut rt, 1.0);
        assert!(rt.find("plan-1").is_some());
        assert!(rt.find("progress-line-1").is_none());
    }

    #[test]
    fn a_tiny_window_keeps_the_line_alone() {
        let mut rt = window(state(trail_scenes::team_open), (720.0, 320.0));
        poll(&mut rt, 1.0);
        assert!(rt.find("progress-line-1").is_some());
        assert!(rt.find("progress-step-1-0").is_none());
    }

    #[test]
    fn a_finished_turn_says_what_its_agents_came_back_with() {
        let mut rt = window(state(trail_scenes::team_done), (1240.0, 780.0));
        let run = rt
            .elements()
            .into_iter()
            .filter_map(|e| e.key.clone())
            .find(|k| k.strip_prefix("run-").is_some_and(|n| n.parse::<usize>().is_ok()))
            .unwrap();
        press(&mut rt, &run);
        let all = |rt: &Runtime<Molly>| texts_in(rt, crate::pages::chat::timeline_key(1).as_str()).join("\n");
        assert!(all(&rt).contains("It fits, down to 320 points.") && !all(&rt).contains("2 steps"));
        // Agents in chats of their own read the same, once each.
        assert_eq!(all(&rt).matches("Test the yearly switch").count(), 1);
        assert!(
            all(&rt).contains("The yearly switch works, and its tests pass.") && !all(&rt).contains("another agent")
        );
        press(&mut rt, "agent-2");
        assert_eq!(all(&rt).matches("The yearly switch works").count(), 1, "read in place");
        // The plan is all behind, so it's a press away.
        let plan = rt.elements().into_iter().filter_map(|e| e.key.clone()).find(|k| k.starts_with("plan-")).unwrap();
        assert!(all(&rt).contains("5 of 5") && !all(&rt).contains("Write the release note"));
        press(&mut rt, &plan);
        assert!(all(&rt).contains("Write the release note"));
        press(&mut rt, &plan);
        assert!(!all(&rt).contains("Write the release note"));
        press(&mut rt, "agent-chat-2");
        assert_eq!(rt.state.active_thread, Some(2));
    }

    #[test]
    fn no_agent_passes_by_as_the_answer_starts() {
        let rt = window(state(trail_scenes::team_answers), (1240.0, 780.0));
        let all = texts_in(&rt, crate::pages::chat::timeline_key(1).as_str()).join("\n");
        assert!(all.contains("Working") && !all.contains("Check the page on a phone"), "{all}");
        assert!(!rt.elements().iter().any(|e| e.key.as_deref().is_some_and(|k| k.starts_with("open-page-run-"))));
    }
}
