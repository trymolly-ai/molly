//! A chat on its way in: what was said and done, as Molly shows it, kept to a size that opens fast.

use std::collections::HashMap;
use std::ops::RangeInclusive;

use super::lines::clip;
use crate::thread::{FileDiff, Item, PlanEntry, ToolState};

/// What a tool printed, at most. A live chat keeps more, but hundreds of these arrive at once.
const OUTPUT: usize = 4_000;
/// The most one chat brings with it, in bytes. Its newest parts stay whole; older ones first lose
/// what their tools printed, and then go.
const WHOLE: usize = 400_000;

#[derive(Default)]
pub struct Timeline {
    pub items: Vec<Item>,
    /// Which record of the file each item came from.
    pub from: Vec<usize>,
    /// Tools by the agent's id for them.
    tools: HashMap<String, usize>,
    size: usize,
    /// What was left after the last trim.
    kept: usize,
    /// Items were dropped before the end was known, so what was gone back from may have cost others
    /// their place.
    pub trimmed: bool,
    /// The records of the person's messages, whether or not they're still here.
    asked: Vec<usize>,
    /// The records that `go_back` took away.
    pub gone: Vec<RangeInclusive<usize>>,
    /// When it began and was last used (seconds since the epoch).
    pub began: Option<i64>,
    pub last: Option<i64>,
    /// Older messages were left behind.
    pub cut: bool,
}

/// What an item's extras weigh: the parts that can go and leave the item readable.
fn extras(item: &Item) -> usize {
    match item {
        Item::Tool { output, diffs, .. } => output.len() + diffs.iter().map(|d| d.patch.len()).sum::<usize>(),
        Item::Thought { text } => text.len(),
        _ => 0,
    }
}

fn weight(item: &Item) -> usize {
    128 + extras(item)
        + match item {
            Item::User { text, .. } | Item::Assistant { text } => text.len(),
            _ => 0,
        }
}

impl Timeline {
    pub fn push(&mut self, record: usize, item: Item) {
        self.size += weight(&item);
        self.items.push(item);
        self.from.push(record);
        // A chat can run to gigabytes: never hold much more than will be kept.
        if self.size > self.kept + 8 * WHOLE {
            self.trimmed = true;
            self.trim();
        }
    }

    pub fn user(&mut self, record: usize, text: String) {
        self.asked.push(record);
        self.push(record, Item::User { text, attachments: Vec::new(), context: Vec::new(), checkpoint: None });
    }

    pub fn assistant(&mut self, record: usize, text: &str) {
        if !text.trim().is_empty() {
            self.push(record, Item::Assistant { text: text.to_owned() });
        }
    }

    pub fn thought(&mut self, record: usize, text: &str) {
        if !text.trim().is_empty() {
            self.push(record, Item::Thought { text: clip(text.trim().to_owned(), OUTPUT) });
        }
    }

    pub fn plan(&mut self, record: usize, entries: Vec<PlanEntry>) {
        if entries.is_empty() {
            return;
        }
        // Each update repeats the whole list. As in a live chat, a turn keeps one, brought up to date.
        let turn = self.items.iter().rposition(|i| matches!(i, Item::User { .. })).map_or(0, |n| n + 1);
        match self.items[turn..].iter_mut().find_map(|i| match i {
            Item::Plan { entries } => Some(entries),
            _ => None,
        }) {
            Some(old) => *old = entries,
            None => self.push(record, Item::Plan { entries }),
        }
    }

    pub fn tool(&mut self, record: usize, id: &str, name: String, summary: String, diffs: Vec<FileDiff>) {
        self.push(
            record,
            Item::Tool {
                id: id.to_owned(),
                name,
                summary,
                state: ToolState::Running,
                output: String::new(),
                diffs,
                steps: Vec::new(),
            },
        );
        // Pushing may have dropped older items, so this is where it is now.
        self.tools.insert(id.to_owned(), self.items.len() - 1);
    }

    pub fn has_tool(&self, id: &str) -> bool {
        self.tools.contains_key(id)
    }

    /// How a tool ended. One whose start was left behind is, too.
    pub fn tool_done(&mut self, id: &str, ok: bool, said: Option<String>) {
        let Some(Item::Tool { state, output, .. }) = self.tools.get(id).and_then(|&at| self.items.get_mut(at)) else {
            return;
        };
        *state = if ok { ToolState::Done } else { ToolState::Failed };
        if let Some(said) = said {
            let said = clip(said.trim_end().to_owned(), OUTPUT);
            self.size = (self.size + said.len()).saturating_sub(output.len());
            *output = said;
        }
    }

    /// Says better what a tool did, once the file does.
    pub fn retell(&mut self, id: &str, to: &str, about: String, changed: Vec<FileDiff>) {
        let Some(item) = self.tools.get(id).and_then(|&at| self.items.get_mut(at)) else { return };
        let before = weight(item);
        let Item::Tool { name, summary, diffs, .. } = item else { return };
        *name = to.to_owned();
        if !about.is_empty() {
            *summary = about;
        }
        if !changed.is_empty() {
            *diffs = changed;
        }
        self.size = (self.size + weight(item)).saturating_sub(before);
    }

    pub fn at(&mut self, when: Option<i64>) {
        if when.is_none() {
            return;
        }
        if self.began.is_none() {
            self.began = when;
        }
        self.last = self.last.max(when);
    }

    /// Takes away the last `turns` messages and everything after them: at `record`, the person went
    /// back.
    pub fn go_back(&mut self, record: usize, turns: usize) {
        let left = self.asked.len().saturating_sub(turns);
        let Some(&first) = self.asked.get(left) else { return };
        self.asked.truncate(left);
        self.gone.push(first..=record);
        let at = self.from.partition_point(|&r| r < first);
        self.items.truncate(at);
        self.from.truncate(at);
        self.reindex();
    }

    /// Keeps the items whose record `keep` says to.
    pub fn retain(&mut self, keep: impl Fn(usize) -> bool) {
        let from = std::mem::take(&mut self.from);
        let mut records = from.iter();
        self.items.retain(|_| records.next().is_some_and(|&r| keep(r)));
        self.from = from.into_iter().filter(|&r| keep(r)).collect();
        self.reindex();
    }

    fn reindex(&mut self) {
        self.size = self.items.iter().map(weight).sum();
        self.tools = self
            .items
            .iter()
            .enumerate()
            .filter_map(|(at, i)| match i {
                Item::Tool { id, .. } => Some((id.clone(), at)),
                _ => None,
            })
            .collect();
    }

    fn trim(&mut self) {
        let mut room = WHOLE;
        // Newest first: the size left once this item is in.
        let mut keep_from = 0;
        for (at, item) in self.items.iter_mut().enumerate().rev() {
            let (all, bare) = (weight(item), weight(item) - extras(item));
            if all <= room {
                room -= all;
                continue;
            }
            match item {
                Item::Tool { output, diffs, .. } => {
                    output.clear();
                    diffs.clear();
                }
                Item::Thought { text } => text.clear(),
                _ => {}
            }
            if bare > room {
                keep_from = at + 1;
                break;
            }
            room -= bare;
        }
        if keep_from > 0 {
            // Start at a message, so no answer is without its question. The newest item always stays.
            let asked = |i: &Item| matches!(i, Item::User { .. });
            let mut start = self.items[keep_from..]
                .iter()
                .position(asked)
                .map_or(keep_from, |n| keep_from + n)
                .min(self.items.len() - 1);
            // The newest answer alone fills it: its question comes along, however long.
            if !asked(&self.items[start])
                && let Some(question) = self.items[..start].iter().rposition(asked)
            {
                start -= 1;
                self.items.swap(question, start);
                self.from.swap(question, start);
            }
            self.cut |= start > 0;
            self.items.drain(..start);
            self.from.drain(..start);
        }
        let mut from = self.from.iter().copied();
        let emptied = |i: &Item| matches!(i, Item::Thought { text } if text.is_empty());
        self.from = self.items.iter().filter_map(|i| from.next().filter(|_| !emptied(i))).collect();
        self.items.retain(|i| !emptied(i));
        self.reindex();
        self.kept = self.size;
    }

    /// The chat at rest: nothing is running, and it's the size it will stay.
    pub fn finish(mut self) -> Timeline {
        if self.size > WHOLE {
            self.trim();
        }
        for item in &mut self.items {
            if let Item::Tool { state: state @ ToolState::Running, .. } = item {
                *state = ToolState::Stopped;
            }
        }
        self
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_long_chat_keeps_its_newest_part_and_starts_at_a_message() {
        let mut t = Timeline::default();
        for n in 0..4_000 {
            t.user(n, format!("question {n}"));
            t.tool(n, &format!("t{n}"), "Bash".into(), "ls".into(), Vec::new());
            t.tool_done(&format!("t{n}"), true, Some("line\n".repeat(2_000)));
            t.assistant(n, &format!("answer {n}: {}", "word ".repeat(40)));
        }
        let t = t.finish();
        assert!(t.cut);
        assert_eq!(t.items.len(), t.from.len());
        assert!(t.items.iter().map(weight).sum::<usize>() <= WHOLE);
        assert!(matches!(&t.items[0], Item::User { .. }), "{:?}", t.items[0]);
        assert!(matches!(t.items.last(), Some(Item::Assistant { text }) if text.starts_with("answer 3999")));
        let outputs: Vec<bool> = t
            .items
            .iter()
            .filter_map(|i| match i {
                Item::Tool { output, .. } => Some(!output.is_empty()),
                _ => None,
            })
            .collect();
        assert!(!outputs[0] && *outputs.last().unwrap(), "older tools lose what they printed before anything goes");
    }

    #[test]
    fn a_short_chat_is_whole_and_nothing_in_it_still_runs() {
        let mut t = Timeline::default();
        t.user(0, "hi".into());
        t.tool(1, "a", "Bash".into(), "sleep".into(), Vec::new());
        let t = t.finish();
        assert!(!t.cut);
        assert!(matches!(&t.items[1], Item::Tool { state: ToolState::Stopped, .. }));
    }

    #[test]
    fn one_huge_message_still_comes_in() {
        let mut t = Timeline::default();
        t.user(0, "hi".into());
        t.assistant(1, &"x".repeat(WHOLE * 9));
        let t = t.finish();
        assert!(matches!(&t.items[0], Item::User { text, .. } if text == "hi"), "with its question");
        assert!(matches!(&t.items[1..], [Item::Assistant { text }] if text.len() == WHOLE * 9));
    }
}
