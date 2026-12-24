//! What was just done to a row in one of Settings' lists. The row keeps its place until the page is
//! left, to say so and offer what comes next, and no notice says it elsewhere.
use crate::accounts::Unlinked;
use crate::hosts::PairedHost;
use crate::keymap::Keymap;
use crate::mcp::McpServer;
use crate::state::Molly;

#[derive(Clone, PartialEq)]
pub enum JustNow {
    /// The copy made for this chat was removed, and can come back.
    CopyRemoved(usize),
    ChatRestored(usize),
    /// Every shortcut went back to its original keys. These were the changed ones.
    KeysReset(Keymap),
    /// This left its list. The number is its place there, counting everything the list shows.
    Gone(usize, Gone),
}

/// Something taken out of a list, with all it takes to put it back.
#[derive(Clone, PartialEq)]
pub enum Gone {
    Server(McpServer),
    Account(Unlinked),
    /// An agent's environment variable: its name and value.
    Variable(&'static str, (String, String)),
    Machine(PairedHost),
}

impl Gone {
    fn shares_a_list_with(&self, other: &Gone) -> bool {
        match (self, other) {
            (Gone::Server(_), Gone::Server(_)) | (Gone::Machine(_), Gone::Machine(_)) => true,
            (Gone::Account(a), Gone::Account(b)) => a.provider == b.provider,
            (Gone::Variable(a, _), Gone::Variable(b, _)) => a == b,
            _ => false,
        }
    }
}

impl Molly {
    /// `kept` as its page shows it: what was just taken out is still in its place, and marked.
    pub fn with_gone<'a, T>(&'a self, kept: &'a [T], of: impl Fn(&'a Gone) -> Option<&'a T>) -> Vec<(&'a T, bool)> {
        let mut gone: Vec<(usize, &T)> = self
            .just_now
            .iter()
            .filter_map(|now| match now {
                JustNow::Gone(at, gone) => Some((*at, of(gone)?)),
                _ => None,
            })
            .collect();
        gone.sort_by_key(|(at, _)| *at);
        let mut all: Vec<(&T, bool)> = kept.iter().map(|one| (one, false)).collect();
        for (at, one) in gone {
            all.insert(at.min(all.len()), (one, true));
        }
        all
    }

    fn pull_gone(&mut self, is: impl Fn(&Gone) -> bool) -> Option<(usize, Gone)> {
        let i = self.just_now.iter().position(|now| matches!(now, JustNow::Gone(_, gone) if is(gone)))?;
        match self.just_now.remove(i) {
            JustNow::Gone(at, gone) => Some((at, gone)),
            _ => None,
        }
    }

    /// Takes back what was taken out, to be put where the number says among those its list has.
    pub fn take_gone(&mut self, is: impl Fn(&Gone) -> bool) -> Option<(usize, Gone)> {
        let (at, gone) = self.pull_gone(is)?;
        let before = self
            .just_now
            .iter()
            .filter(|now| matches!(now, JustNow::Gone(other, one) if *other < at && one.shares_a_list_with(&gone)))
            .count();
        Some((at.saturating_sub(before), gone))
    }

    /// The same thing was added anew, at the end of its list, so there's nothing left to put back.
    pub fn forget_gone(&mut self, is: impl Fn(&Gone) -> bool) {
        let Some((at, gone)) = self.pull_gone(is) else { return };
        for now in &mut self.just_now {
            if let JustNow::Gone(other, one) = now
                && *other > at
                && one.shares_a_list_with(&gone)
            {
                *other -= 1;
            }
        }
    }
}
