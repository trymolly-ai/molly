//! A connection that drops while an agent works. The turn isn't over: Molly waits and has the
//! agent go on by itself, first within seconds, then every minute. The chat counts as at work all
//! that time, so what is written meanwhile queues and Stop ends the wait. The failure's notice
//! stays in the conversation, and takes over with its button when Molly gives up, when the wait is
//! stopped or when Molly quits.

use crate::state::{Molly, Permission};
use crate::thread::{Item, NoticeAction, Thread};
use crate::workflow::Phase;

/// Seconds before each try. The last one repeats.
const PAUSES: [i64; 5] = [5, 10, 20, 40, 60];
/// Tries in a row that never got through, about two hours of them.
const MAX_TRIES: u8 = 120;
/// Tries that got through and broke off again. Each of them can cost its person something, and Claude
/// Code has itself asked about 12 times in each. Neither sleep nor waking starts their count again.
const MAX_CUTS: u8 = 3;

/// A failure in these words came after the request was on its way, also when Molly saw nothing of a
/// reply. Waking starts the count of tries again, so one that slept has to count as cut off.
const BROKE_OFF: [&str; 4] =
    ["mid-response", "before the response finished", "socket connection was closed", "computer was asleep"];

/// How a chat waits for its connection. Never saved: after a quit, the notice has a button.
#[derive(Clone, Debug, Default)]
pub struct Wait {
    /// When to try next; nothing while a try is under way.
    at: Option<i64>,
    tries: u8,
    cuts: u8,
    /// Where the notice of the last failure stands.
    from: usize,
    /// The try under way got through: its reply has begun, or the agent has said or done something.
    heard: bool,
    /// What the turn was allowed to do. A try, with nobody watching, gets no more.
    access: Option<(Permission, bool)>,
    /// A workflow's step was cut short: that step goes on, or runs again if it hadn't begun.
    step: bool,
    /// The conversation was being compacted: that goes again, and nothing else does.
    compact: bool,
}

impl Wait {
    pub fn waits(&self) -> bool {
        self.at.is_some()
    }
}

impl Thread {
    /// Whether the chat waits for its connection, or tries it and has heard nothing yet.
    pub fn reconnecting(&self) -> bool {
        self.reconnect.as_ref().is_some_and(|w| w.at.is_some() || !w.heard)
    }

    /// The turn ended with `said`. Whether a dropped connection did that, and Molly tries again;
    /// `step`: it was a workflow's.
    pub(crate) fn connection_lost(&mut self, said: &str, step: bool, now: i64) -> bool {
        let before = self.reconnect.take();
        if self.archived || self.host.is_some() || !crate::trouble::is_offline(said) || crate::trouble::signed_out(said)
        {
            return false;
        }
        let mut wait = before.clone().unwrap_or(Wait {
            access: self.turn_access,
            step,
            compact: crate::limits::compacting(self),
            ..Wait::default()
        });
        let said = said.to_lowercase();
        if wait.heard || before.is_some() && BROKE_OFF.iter().any(|words| said.contains(words)) {
            (wait.tries, wait.cuts, wait.heard) = (0, wait.cuts + 1, false);
        }
        // However many tries got nowhere, and however often each says so, it stands there once.
        let same = |i: &Item| matches!(i, Item::Notice { text, error: true, action: None } if crate::trouble::is_offline(text));
        if before.is_some() && self.items.get(wait.from..).is_some_and(|since| since.iter().all(same)) {
            self.items.truncate(wait.from);
        }
        wait.from = self.items.len();
        if wait.tries >= MAX_TRIES || wait.cuts >= MAX_CUTS {
            return false;
        }
        wait.at = Some(now + PAUSES[usize::from(wait.tries.max(wait.cuts)).min(PAUSES.len() - 1)]);
        self.reconnect = Some(wait);
        true
    }

    /// The agent is at work again.
    pub(crate) fn connection_back(&mut self) {
        if let Some(wait) = self.reconnect.as_mut().filter(|w| w.at.is_none()) {
            wait.heard = true;
        }
    }
}

impl Molly {
    /// Tries every chat whose pause has passed. `woke`: the computer slept or Molly just opened,
    /// so the network needs a moment, and earlier tries say nothing about now.
    pub fn reconnect_due(&mut self, now: i64, woke: bool) -> bool {
        if woke {
            for wait in self.threads.iter_mut().filter_map(|t| t.reconnect.as_mut()).filter(|w| w.at.is_some()) {
                (wait.at, wait.tries) = (Some(now + PAUSES[0]), 0);
            }
        }
        // A clock set back doesn't make anyone wait longer.
        let soon = |at: i64| at <= now || at > now + PAUSES[PAUSES.len() - 1];
        let due: Vec<usize> = self
            .threads
            .iter()
            .filter(|t| !self.agents.is_running(t.id) && t.reconnect.as_ref().and_then(|w| w.at).is_some_and(soon))
            .map(|t| t.id)
            .collect();
        for &id in &due {
            self.reconnect_now(id, now);
        }
        !due.is_empty()
    }

    pub fn next_reconnect(&self) -> Option<i64> {
        self.threads.iter().filter_map(|t| t.reconnect.as_ref()?.at).min()
    }

    /// Has the agent go on from where the connection dropped, or sends the message it never answered.
    pub(crate) fn reconnect_now(&mut self, thread_id: usize, now: i64) {
        let Some(t) = self.threads.iter_mut().find(|t| t.id == thread_id) else { return };
        let Some(mut wait) = t.reconnect.take_if(|w| w.waits()) else { return };
        let again = |i: &Item| matches!(i, Item::Notice { action: Some(NoticeAction::SendAgain), .. });
        let Some(notice) = t.items.iter().rposition(again) else { return };
        let Some(t) = self.threads.iter().find(|t| t.id == thread_id) else { return };
        let saved = !self.store.as_ref().is_some_and(|store| store.timeline_write_protected(thread_id));
        if !saved || !self.can_send_again(t, NoticeAction::SendAgain) {
            wait.at = Some(now + PAUSES[PAUSES.len() - 1]);
            wait.tries = wait.tries.saturating_add(1);
            if wait.tries < MAX_TRIES {
                self.threads.iter_mut().find(|t| t.id == thread_id).unwrap().reconnect = Some(wait);
            }
            return self.refresh_thread_status(thread_id);
        }
        let active = t.updated_at;
        let step = wait.step && t.workflow.as_ref().is_some_and(|w| w.phase == Phase::Interrupted);
        if step || wait.compact {
            if let Item::Notice { action, .. } =
                &mut self.threads.iter_mut().find(|t| t.id == thread_id).unwrap().items[notice]
            {
                *action = None;
            }
            if step {
                self.resume_step(thread_id);
            } else {
                wait.compact = self.compact_again(thread_id);
            }
        } else if crate::trouble::cut_short(t, notice) {
            self.carry_on(thread_id, notice, wait.access);
        } else {
            self.send_again_as(thread_id, notice, wait.access);
        }
        (wait.at, wait.tries) = (None, wait.tries.saturating_add(1));
        if self.turn_running(thread_id) {
            let t = self.threads.iter_mut().find(|t| t.id == thread_id).unwrap();
            (t.reconnect, t.updated_at) = (Some(wait), active);
        }
        self.refresh_thread_status(thread_id);
    }

    /// Ends the wait, and the notice offers its button. Whether there was one.
    pub(crate) fn stop_reconnecting(&mut self, thread_id: usize) -> bool {
        self.threads
            .iter_mut()
            .find(|t| t.id == thread_id)
            .is_some_and(|t| t.reconnect.take_if(|w| w.at.is_some()).is_some())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const LOST: &str = "API Error: Connection error.";

    /// Codex says each failure twice, as news and as the end of its turn.
    #[test]
    fn an_agent_that_says_each_failure_twice_leaves_no_more_notices_with_every_try() {
        let mut t = Thread::new(1, "Tea".into(), None);
        t.push(Item::Assistant { text: "Half".into() });
        let fail = |t: &mut Thread, now: i64| {
            t.notice(LOST, true);
            assert!(t.connection_lost(LOST, false, now));
            t.push(Item::Notice { text: LOST.into(), error: true, action: Some(NoticeAction::SendAgain) });
        };
        fail(&mut t, 0);
        let first = t.items.len();
        for now in 1..5 {
            // As `reconnect_now` leaves it for the try.
            let Some(Item::Notice { action, .. }) = t.items.last_mut() else { panic!() };
            *action = None;
            t.reconnect.as_mut().unwrap().at = None;
            fail(&mut t, now);
            assert!(t.items.len() <= first, "{:?}", t.items);
        }
    }
}
