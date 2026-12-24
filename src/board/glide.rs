//! How what changed gets to its place. What an agent, Tidy up or Undo moves glides there, and the
//! arrows that hold on to it go along. What an agent adds comes one thing after another, an arrow
//! once there's something at both its ends, so a flow is seen being drawn.

use std::collections::{BTreeMap, BTreeSet, VecDeque};
use std::time::Duration;

use rune::Tx;

use super::BoardKey;
use super::model::{Board, Card, CardId, Kind};
use crate::state::Molly;

const WAKE: rune::WakeKey = rune::WakeKey::new(0x5c4e_d0b9);
/// How long things take to their place, how long after one thing the next comes, and how long
/// all of them take at most, in seconds.
const TAKES: f64 = 0.28;
const PACE: f64 = 0.07;
const ALL: f64 = 0.8;

#[derive(Default)]
pub struct Glide {
    /// How far from its place each thing began, how much of that is left, and since when.
    from: BTreeMap<CardId, [f32; 2]>,
    left: f32,
    since: Option<f64>,
    /// What hasn't come yet, when the next does, and how long after it the one after that.
    waiting: VecDeque<CardId>,
    next: Option<f64>,
    pace: f64,
}

impl Glide {
    /// `board` was just changed from what `was` on it: what's in another place now goes there from
    /// where it was seen last.
    pub fn moved(&mut self, was: &[Card], board: &Board) {
        let was: BTreeMap<CardId, &Card> = was.iter().map(|c| (c.id, c)).collect();
        self.from = board
            .cards
            .iter()
            .filter(|c| c.kind.takes_room())
            .filter_map(|c| {
                let (old, off) = (was.get(&c.id)?, self.off(c.id));
                Some((c.id, [old.x + off[0] - c.x, old.y + off[1] - c.y])).filter(|(_, by)| *by != [0.0; 2])
            })
            .collect();
        (self.left, self.since) = (1.0, None);
    }

    /// Someone has `ids` in hand: they're where the pointer is.
    pub fn leave(&mut self, ids: &BTreeSet<CardId>) {
        self.from.retain(|id, _| !ids.contains(id));
    }

    /// What's new on `board` since `was` waits for its turn, in the order it was made.
    pub fn added(&mut self, was: &[Card], board: &Board) {
        let mut there: BTreeSet<CardId> = was.iter().map(|c| c.id).collect();
        let (mut arrows, things): (Vec<&Card>, Vec<&Card>) =
            board.cards.iter().filter(|c| !there.contains(&c.id)).partition(|c| matches!(c.kind, Kind::Arrow { .. }));
        let mut order: Vec<CardId> = Vec::new();
        for thing in things.iter().map(|c| Some(c.id)).chain([None]) {
            there.extend(thing);
            order.extend(thing);
            arrows.retain(|c| {
                let Kind::Arrow { from, to, .. } = c.kind else { return true };
                let ready = thing.is_none()
                    || [from, to].into_iter().filter_map(super::model::End::card).all(|end| there.contains(&end));
                if ready {
                    order.push(c.id);
                }
                !ready
            });
        }
        self.waiting.extend(order);
        self.waiting.retain(|id| board.get(*id).is_some());
        self.pace = PACE.min(ALL / self.waiting.len().max(1) as f64);
    }

    /// How far from its place something is.
    pub fn off(&self, id: CardId) -> [f32; 2] {
        self.from.get(&id).map_or([0.0; 2], |by| by.map(|by| by * self.left))
    }

    pub fn moves(&self) -> bool {
        !self.from.is_empty()
    }

    /// Whether something is still to come.
    pub fn hides(&self, id: CardId) -> bool {
        self.waiting.contains(&id)
    }
}

/// Called from `view::tick`. True when something moved or came.
pub(super) fn tick(s: &mut Molly, key: BoardKey, tx: &mut Tx) -> bool {
    let (still, now) = (s.reduced_motion_seen.get(), tx.clock());
    let Some(ui) = s.boards.get_mut(&key) else { return false };
    let far = ui.arrive.far(now);
    let glide = &mut ui.glide;
    if glide.from.is_empty() && glide.waiting.is_empty() {
        return false;
    }
    if still {
        *glide = Glide::default();
        return true;
    }
    let mut changed = false;
    if glide.moves() {
        let t = ((now - *glide.since.get_or_insert(now)) / TAKES).clamp(0.0, 1.0) as f32;
        glide.left = (1.0 - t).powi(3);
        if t >= 1.0 {
            glide.from.clear();
        }
        changed = true;
    }
    // They come where the page is going, not where it still is.
    if !glide.waiting.is_empty() && !far {
        let mut next = glide.next.unwrap_or(now);
        while next <= now && glide.waiting.pop_front().is_some() {
            next += glide.pace;
            changed = true;
            tx.animated();
        }
        glide.next = (!glide.waiting.is_empty()).then_some(next);
    }
    if glide.moves() || !glide.waiting.is_empty() {
        tx.wake_after_key(WAKE, Duration::ZERO);
    }
    changed
}

#[cfg(test)]
#[path = "glide_tests.rs"]
mod tests;
