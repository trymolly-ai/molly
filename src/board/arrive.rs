//! Taking the page somewhere so that the eye can follow: to what the person asks to see, and to what
//! the agent did, for someone who asked for it and has left the page alone since. Anyone who hasn't
//! gets told instead (`view::news`).

use std::collections::BTreeSet;
use std::time::Duration;

use rune::Tx;

use super::input::{self, Gesture, Tool};
use super::model::{self, Card, CardId, View};
use super::{BoardKey, BoardUi, view};
use crate::state::Molly;
use crate::thread::Item;

const WAKE: rune::WakeKey = rune::WakeKey::new(0x5c4e_d0b8);
const TRIP: rune::WakeKey = rune::WakeKey::new(0x5c4e_d0bb);
/// How long cards have to glide into place first, and the chat box to come to its height once it asks
/// nothing more, and how long the page then takes, in seconds.
const WAIT: f64 = 0.25;
const TAKES: f64 = 0.35;
/// All of what's done shows, unless that makes it smaller than this. Then the latest does.
const LEAST: f32 = 0.4;

#[derive(Default)]
pub struct Arrive {
    /// How many messages the person had sent when the board was last on the page.
    said: Option<usize>,
    /// Where the page has looked since they sent the last one. `None` once they've moved it.
    at: Option<View>,
    /// What the agent put, changed or asked about since then, and what of it hasn't been gone to.
    done: BTreeSet<CardId>,
    new: BTreeSet<CardId>,
    going: Option<Going>,
    /// The way to what the person asked to see.
    trip: Option<Trip>,
}

/// Until `since` where it goes can still change. It's there `at_once` when what it leaves had
/// nothing in it to follow.
struct Going {
    new: BTreeSet<CardId>,
    from: View,
    to: View,
    since: f64,
    at_once: bool,
}

/// `at` is where it has taken the page so far.
struct Trip {
    from: View,
    to: View,
    since: f64,
    at: View,
}

impl Arrive {
    pub fn add(&mut self, ids: impl Iterator<Item = CardId>) {
        self.new.extend(ids);
        self.done.extend(&self.new);
    }

    /// What the agent did since the person sent their last message.
    pub fn done(&self) -> &BTreeSet<CardId> {
        &self.done
    }

    /// The person is at work on the board: the page is theirs.
    pub fn stay(&mut self) {
        (self.at, self.going, self.trip) = (None, None, None);
    }

    /// Whether the page is about to show what's new.
    pub fn going(&self) -> bool {
        self.going.is_some()
    }

    /// Whether the page is still nearer to where it was than to what's new.
    pub fn far(&self, now: f64) -> bool {
        self.going.as_ref().is_some_and(|going| now < going.since + if going.at_once { 0.0 } else { TAKES / 4.0 })
    }
}

fn same(a: View, b: View) -> bool {
    (a.scale / b.scale - 1.0).abs() < 0.001 && (a.x - b.x).hypot(a.y - b.y) * a.scale < 1.0
}

/// Between two views, `t` of the way, slowing down. Coming closer everything goes straight away from
/// one point of the page, as it does when that point is zoomed at.
fn between(a: View, b: View, t: f32) -> View {
    let t = 1.0 - (1.0 - t).powi(3);
    let closer = b.scale / a.scale;
    let gone = if (closer - 1.0).abs() < 0.01 { t } else { (1.0 - closer.powf(-t)) / (1.0 - closer.recip()) };
    let mix = |a: f32, b: f32| a + (b - a) * gone;
    View { scale: a.scale * closer.powf(t), x: mix(a.x, b.x), y: mix(a.y, b.y) }
}

/// Takes the page to `to`, for someone who asked to see what's there.
pub(super) fn go(ui: &mut BoardUi, to: View, tx: &mut Tx) {
    ui.arrive.stay();
    let from = ui.view();
    // From nowhere there's nothing to follow.
    if !ui.placed.get() || same(from, to) {
        return ui.look(to, tx);
    }
    ui.arrive.trip = Some(Trip { from, to, since: tx.clock(), at: from });
    tx.wake_after_key(TRIP, Duration::ZERO);
}

/// The page's next step on that way. Whoever moves the page meanwhile has it from there.
fn travel(ui: &mut BoardUi, still: bool, tx: &mut Tx) -> bool {
    let Some(trip) = ui.arrive.trip.take().filter(|trip| ui.gesture == Gesture::Idle && same(trip.at, ui.view()))
    else {
        return false;
    };
    let t = if still { 1.0 } else { ((tx.clock() - trip.since) / TAKES).clamp(0.0, 1.0) as f32 };
    ui.look(if t < 1.0 { between(trip.from, trip.to, t) } else { trip.to }, tx);
    if t < 1.0 {
        ui.arrive.trip = Some(Trip { at: ui.view(), ..trip });
        tx.wake_after_key(TRIP, Duration::ZERO);
    }
    true
}

/// Called from `view::tick`. True when the page moved.
pub(super) fn tick(s: &mut Molly, key: BoardKey, tx: &mut Tx) -> bool {
    let chat = key.and_then(|id| s.threads.iter().find(|t| t.id == id));
    let said = chat.map_or(0, |t| t.items.iter().filter(|i| matches!(i, Item::User { .. })).count());
    let running = key.is_some_and(|id| s.turn_running(id));
    let (busy, still, now) = (s.overlay.is_some(), s.reduced_motion_seen.get(), tx.clock());
    let Some(cards) = s.board(key).map(|b| b.cards.clone()) else { return false };
    let Some(ui) = s.boards.get_mut(&key).filter(|ui| ui.placed.get()) else { return false };
    if travel(ui, still, tx) {
        return true;
    }
    let here = ui.view();
    let before = ui.arrive.said.replace(said).unwrap_or(if running { 0 } else { said });
    if said > before {
        ui.arrive.at = Some(here);
        ui.arrive.done.clear();
        ui.arrive.new.clear();
    }
    let new = std::mem::take(&mut ui.arrive.new);
    let working = busy
        || ui.gesture != Gesture::Idle
        || ui.tool != Tool::Select
        || ui.editing.is_some()
        || ui.inside.is_some()
        || ui.paper.is_some();
    if working || ui.arrive.at.is_none_or(|at| !same(at, here)) {
        ui.arrive.stay();
        return false;
    }
    // Where the page has to go to show what's new, unless `from` does already.
    let aim = |ui: &BoardUi, from: View, new: &BTreeSet<CardId>| {
        let fit = |ids: &BTreeSet<CardId>| {
            input::fitting_all(cards.iter().filter(|c| ids.contains(&c.id)), ui, from.scale.min(1.0))
        };
        let latest = model::bounds(cards.iter().filter(|c| new.contains(&c.id)).map(Card::rect))?;
        let to = fit(&ui.arrive.done).filter(|v| v.scale >= LEAST.min(from.scale)).or_else(|| fit(new))?;
        let clear = view::clear(ui, from);
        let hidden =
            |r: [f32; 4]| !model::contains(clear, [r[0], r[1]]) || !model::contains(clear, [r[0] + r[2], r[1] + r[3]]);
        (hidden(latest) && !same(to, from)).then_some(to)
    };
    if let Some(mut going) = ui.arrive.going.take_if(|going| now < going.since) {
        going.new.extend(new);
        going.to = aim(ui, going.from, &going.new).unwrap_or(going.from);
        ui.arrive.going = Some(going);
    } else if let Some(to) = aim(ui, here, &new) {
        let since = now + if ui.arrive.going() { 0.0 } else { WAIT };
        let seen = ui.seen();
        let at_once = !cards.iter().any(|c| !ui.arrive.done.contains(&c.id) && model::overlaps(seen, c.rect()));
        ui.arrive.going = Some(Going { new, from: here, to, since, at_once });
    }
    let Some(going) = &ui.arrive.going else { return false };
    let t = if still || going.at_once && now >= going.since {
        1.0
    } else {
        ((now - going.since) / TAKES).clamp(0.0, 1.0) as f32
    };
    let (to, wait) = (between(going.from, going.to, t), going.since - now);
    if t >= 1.0 && wait <= 0.0 {
        ui.arrive.going = None;
    } else {
        tx.wake_after_key(WAKE, Duration::from_secs_f64(wait.max(0.0)));
    }
    if t > 0.0 {
        ui.look(to, tx);
        ui.arrive.at = Some(ui.view());
    }
    true
}

#[cfg(test)]
#[path = "arrive_tests.rs"]
mod tests;
