//! Addresses into a transcript, shared by the main and detached views. No text
//! or Rune elements are retained here. Streaming changes the live tail without
//! changing row identities or the boundaries between completed replies.

use super::{Item, Thread, ThreadStatus};
use crate::reply_links::{Files, Pages};
use std::collections::HashMap;
use std::hash::{DefaultHasher, Hash, Hasher};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, OnceLock, PoisonError};

pub(crate) struct History {
    /// The rows of a chat at rest, of one still working, and of one whose answer is arriving.
    rows: [OnceLock<Rows>; 3],
    replies: Vec<(usize, usize)>,
    tail: Option<(usize, usize)>,
    pub sign_in: Option<usize>,
    /// Where the person's own messages are.
    pub said: Vec<usize>,
    stamp: u64,
    /// What the answers refer to, worked out for the ones that are drawn: the web pages of each
    /// turn, by its first item, and the files of the whole chat.
    pages: Mutex<HashMap<usize, Arc<Pages>>>,
    files: OnceLock<Files>,
}

/// Where the latest turn is, for how its work splits into rows.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub(crate) enum Tail {
    /// The turn is over: what led up to its answer folds into one row.
    Settled,
    /// More steps can still come, so the last row goes to the end of the chat.
    Working,
    /// The turn goes on, but nothing joins its last row (an answer arriving, a request waiting).
    Held,
}

/// One row of a chat.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub(crate) enum Row {
    /// One item, or a run of model switches.
    Item,
    /// A stretch of an agent's work, with what it said along the way. `answered`: an answer
    /// followed, so it can fold. `last`: the turn's last stretch, which says how long it took.
    Trail { answered: bool, last: bool },
}

pub(crate) struct Rows {
    pub starts: Vec<usize>,
    pub kinds: Vec<Row>,
    /// Which message each row follows, counted from 1.
    pub turns: Vec<usize>,
    /// The items no row draws, in order: usage limits and open questions, which the chat box says,
    /// and that the turn was stopped, which the line over its work says.
    left_out: Vec<usize>,
    pub keys: u64,
}

impl Thread {
    pub(crate) fn history(&self) -> Arc<History> {
        self.history.get_or_init(|| Arc::new(History::index(&self.items))).clone()
    }
}

impl History {
    fn index(items: &[Item]) -> Self {
        static NEXT: AtomicU64 = AtomicU64::new(1);
        let mut replies = Vec::new();
        let mut tail = None;
        let mut sign_in = None;
        let mut said = Vec::new();
        for (i, item) in items.iter().enumerate() {
            match item {
                Item::User { .. } => {
                    said.push(i);
                    if let Some(pair) = tail.take() {
                        replies.push(pair);
                    }
                }
                Item::Assistant { text } if !text.trim().is_empty() => {
                    tail = Some((i, tail.map_or(i, |(_, first)| first)));
                }
                Item::SignIn { done: false, .. } => sign_in = Some(i),
                _ => {}
            }
        }
        Self {
            rows: Default::default(),
            replies,
            tail,
            sign_in,
            said,
            stamp: NEXT.fetch_add(1, Ordering::Relaxed),
            pages: Default::default(),
            files: OnceLock::new(),
        }
    }

    /// Names this state of the items, so what is drawn from them knows when to be drawn again.
    pub fn stamp(&self) -> u64 {
        self.stamp
    }

    /// `items` are the ones this was made from.
    pub fn rows(&self, items: &[Item], tail: Tail) -> &Rows {
        self.rows[tail as usize].get_or_init(|| Rows::index(items, tail))
    }

    /// The web pages behind an answer at `i`. `items` are the ones this was made from.
    pub fn pages(&self, items: &[Item], i: usize) -> Arc<Pages> {
        let from = turn_start(items, i);
        self.pages
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .entry(from)
            .or_insert_with(|| {
                let to =
                    items[from..].iter().position(|i| matches!(i, Item::User { .. })).map_or(items.len(), |n| from + n);
                Arc::new(Pages::of(&items[from..to]))
            })
            .clone()
    }

    /// The files the agent opened or changed in this chat, which works in `cwd`.
    pub fn files(&self, items: &[Item], cwd: Option<&str>) -> &Files {
        self.files.get_or_init(|| Files::of(items, cwd))
    }

    /// The final block carries Copy for the whole reply. The latest action stays
    /// visible at rest, and the current turn only gets one once it settles.
    pub fn reply_end(&self, i: usize, status: ThreadStatus) -> Option<(usize, bool)> {
        let finished = self.tail.filter(|_| status == ThreadStatus::Idle);
        if let Some((_, first)) = finished.filter(|(last, _)| *last == i) {
            return Some((first, true));
        }
        let pos = self.replies.binary_search_by_key(&i, |&(last, _)| last).ok()?;
        Some((self.replies[pos].1, finished.is_none() && pos + 1 == self.replies.len()))
    }
}

/// The first item after the message that item `i` answers.
pub(crate) fn turn_start(items: &[Item], i: usize) -> usize {
    items[..i.min(items.len())].iter().rposition(|i| matches!(i, Item::User { .. })).map_or(0, |at| at + 1)
}

impl Rows {
    fn index(items: &[Item], tail: Tail) -> Self {
        let mut rows = Rows {
            starts: Vec::with_capacity(items.len()),
            kinds: Vec::with_capacity(items.len()),
            turns: Vec::with_capacity(items.len()),
            left_out: Vec::new(),
            keys: 0,
        };
        let mut from = 0;
        let mut turn = 0;
        while from < items.len() {
            if matches!(items[from], Item::User { .. }) {
                turn += 1;
                rows.push(from, Row::Item, turn);
                from += 1;
            }
            let to =
                items[from..].iter().position(|i| matches!(i, Item::User { .. })).map_or(items.len(), |n| from + n);
            rows.turn(items, from, to, turn, if to == items.len() { tail } else { Tail::Settled });
            from = to;
        }
        if items.is_empty() && tail == Tail::Working {
            rows.push(0, Row::Trail { answered: false, last: true }, turn);
        }
        let mut hash = DefaultHasher::new();
        rows.starts.hash(&mut hash);
        rows.kinds.hash(&mut hash);
        rows.keys = hash.finish();
        rows
    }

    fn push(&mut self, start: usize, kind: Row, turn: usize) {
        self.starts.push(start);
        self.kinds.push(kind);
        self.turns.push(turn);
    }

    /// The rows of `items[from..to]`, what followed one message.
    fn turn(&mut self, items: &[Item], from: usize, to: usize, turn: usize, tail: Tail) {
        let says = |i: usize| matches!(&items[i], Item::Assistant { text } if !text.trim().is_empty());
        let joins = |i: usize| matches!(items[i], Item::Assistant { .. }) || crate::trail::is_work(&items[i]);
        let answer = (from..to).rev().take_while(|&i| !crate::trail::is_work(&items[i])).any(says);
        let first_row = self.kinds.len();
        // An answer without steps has the line over it too.
        let line_over = from > 0 && matches!(items.get(from), Some(Item::Assistant { .. }));
        let mut at = from;
        while at < to {
            let plan = matches!(&items[at], Item::Approval { tool, .. } if tool == "ExitPlanMode");
            let told = items[at].says_stopped()
                && (line_over || self.kinds[first_row..].iter().any(|k| matches!(k, Row::Trail { .. })));
            if told || crate::limits::is_notice(&items[at]) || items[at].asked_on_box() && !plan {
                self.left_out.push(at);
                at += 1;
                continue;
            }
            if !joins(at) {
                let more = at > 0
                    && (matches!(items[at], Item::Switch { .. }) && matches!(items[at - 1], Item::Switch { .. })
                        || items[at].is_listed() && items[at - 1].is_listed());
                if !more {
                    self.push(at, Row::Item, turn);
                }
                at += 1;
                continue;
            }
            // Words lead up to the work after them. Those with none after them stand on their own.
            let end = (at..to).find(|&i| !joins(i)).unwrap_or(to);
            let work = (at..end).rev().find(|&i| crate::trail::is_work(&items[i])).map_or(at, |i| i + 1);
            let grows = tail == Tail::Working && end == to;
            if work > at || grows {
                self.push(at, Row::Trail { answered: answer && tail == Tail::Settled, last: false }, turn);
            }
            if !grows {
                for i in work..end {
                    self.push(i, Row::Item, turn);
                }
            }
            at = end;
        }
        // Work about to start gets its row now, so the line that follows it never moves.
        if tail == Tail::Working && (from == to || !joins(to - 1)) {
            self.push(to, Row::Trail { answered: false, last: false }, turn);
        }
        if let Some(Row::Trail { last, .. }) =
            self.kinds[first_row..].iter_mut().rev().find(|k| matches!(k, Row::Trail { .. }))
        {
            *last = true;
        }
    }

    /// Whether it's long enough to lay out only the rows near the page.
    pub fn is_long(&self) -> bool {
        self.starts.len() > 64
    }

    /// Where row `row` ends.
    pub fn end(&self, row: usize, items: usize) -> usize {
        let mut end = self.starts.get(row + 1).copied().unwrap_or(items);
        while end > self.starts[row] && self.left_out.binary_search(&(end - 1)).is_ok() {
            end -= 1;
        }
        end
    }

    /// The row item `i` is in.
    pub fn row_of(&self, i: usize) -> Option<usize> {
        self.starts.partition_point(|&s| s <= i).checked_sub(1)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_usage_limit_has_no_row_and_no_row_ends_with_it() {
        let limit = || Item::Notice { text: "Usage limit reached.".into(), error: true, action: None };
        let mut t = Thread::new(1, String::new(), None);
        t.push(Item::User { text: "ask".into(), attachments: vec![], context: vec![], checkpoint: None });
        t.push(Item::Thought { text: "plan".into() });
        t.push(limit());
        t.push(Item::Notice { text: "Compacted".into(), error: false, action: None });
        t.push(limit());
        let index = t.history();
        let rows = index.rows(&t.items, Tail::Settled);
        assert_eq!(rows.starts, [0, 1, 3]);
        assert_eq!([0, 1, 2].map(|row| rows.end(row, t.items.len())), [1, 2, 4]);
    }

    #[test]
    fn that_it_stopped_has_a_row_only_with_no_work_to_say_it_over() {
        let stopped = || Item::Notice { text: "Stopped".into(), error: false, action: None };
        let ask = || Item::User { text: "ask".into(), attachments: vec![], context: vec![], checkpoint: None };
        let mut t = Thread::new(1, String::new(), None);
        for item in [
            ask(),
            Item::Thought { text: "plan".into() },
            stopped(),
            ask(),
            stopped(),
            ask(),
            Item::Assistant { text: "It".into() },
            stopped(),
        ] {
            t.push(item);
        }
        assert_eq!(t.history().rows(&t.items, Tail::Settled).starts, [0, 1, 3, 4, 5, 6]);
    }

    proptest::proptest! {
        #[test]
        fn folded_rows_and_copy_targets_survive_edits(ops in proptest::collection::vec(0..6u8, 1..70)) {
            let mut t = Thread::new(1, String::new(), None);
            for op in ops {
                match op {
                    0 => { t.items.pop(); t.touch(); }
                    1 => t.push(Item::User { text: "ask".into(), attachments: vec![], context: vec![], checkpoint: None }),
                    2 => t.push(Item::Thought { text: "plan".into() }),
                    3 => t.push(Item::Assistant { text: "  ".into() }),
                    _ => t.push(Item::Assistant { text: "answer".into() }),
                }
                let index = t.history();
                let mut replies = Vec::new();
                let start = t.items.iter().rposition(|i| matches!(i, Item::User { .. })).map_or(0, |i| i + 1);
                for tail in [Tail::Settled, Tail::Held, Tail::Working] {
                    let rows = index.rows(&t.items, tail);
                    assert!(rows.starts.windows(2).all(|w| w[0] < w[1]), "{:?}", rows.starts);
                    assert!(t.items.is_empty() || rows.starts[0] == 0);
                    for (i, item) in t.items.iter().enumerate() {
                        let row = rows.row_of(i).expect("every item is in a row");
                        assert!(rows.starts[row] <= i && i < rows.end(row, t.items.len()));
                        match item {
                            Item::User { .. } => assert_eq!((rows.starts[row], rows.kinds[row]), (i, Row::Item)),
                            Item::Thought { .. } => assert!(matches!(rows.kinds[row], Row::Trail { .. })),
                            // The words after the last step are the answer, never part of the trail.
                            _ if tail != Tail::Working && t.items[i..].iter().take_while(|i| !matches!(i, Item::User { .. })).all(|i| matches!(i, Item::Assistant { .. })) => {
                                assert_eq!((rows.starts[row], rows.kinds[row]), (i, Row::Item));
                            }
                            _ => {}
                        }
                    }
                }
                for status in [ThreadStatus::Working, ThreadStatus::Idle] {
                    replies.clear();
                    let end = if status == ThreadStatus::Idle { t.items.len() } else { start };
                    let mut replies_at = t.items[..end].iter().enumerate().peekable();
                    while replies_at.peek().is_some() {
                        let mut blocks = replies_at.by_ref()
                            .take_while(|(_, item)| !matches!(item, Item::User { .. }))
                            .filter_map(|(i, item)| matches!(item, Item::Assistant { text } if !text.trim().is_empty()).then_some(i));
                        if let Some(first) = blocks.next() {
                            replies.push((blocks.last().unwrap_or(first), first));
                        }
                    }
                    for i in 0..t.items.len() {
                        let expected = replies.iter().find(|(last, _)| *last == i)
                            .map(|pair| (pair.1, replies.last() == Some(pair)));
                        assert_eq!(index.reply_end(i, status), expected);
                    }
                }
            }
        }
    }

    #[test]
    fn both_views_track_folded_rows_and_the_latest_complete_reply() {
        let mut t = Thread::new(7, "History".into(), None);
        t.push(Item::Assistant { text: "one".into() });
        t.push(Item::Thought { text: "thinking".into() });
        t.push(Item::Thought { text: "more".into() });
        t.push(Item::Assistant { text: "two".into() });
        let first = t.history();
        // The words before the work lead up to it; the ones after it are the answer.
        let rows = first.rows(&t.items, Tail::Settled);
        assert_eq!((&rows.starts[..], rows.kinds[0]), (&[0, 3][..], Row::Trail { answered: true, last: true }));
        // While it works, everything since the message is one trail.
        assert_eq!(first.rows(&t.items, Tail::Working).starts, [0]);
        assert_eq!(first.reply_end(3, ThreadStatus::Idle), Some((0, true)));
        t.push(Item::User { text: "next".into(), attachments: vec![], context: vec![], checkpoint: None });
        t.push(Item::Assistant { text: "partial".into() });
        let next = t.history();
        assert_eq!(next.reply_end(3, ThreadStatus::Working), Some((0, true)));
        assert_eq!(next.reply_end(5, ThreadStatus::Working), None);
        assert_eq!(next.reply_end(3, ThreadStatus::Idle), Some((0, false)));
        assert_eq!(next.reply_end(5, ThreadStatus::Idle), Some((5, true)));
        t.items.truncate(1);
        t.touch();
        assert_eq!(t.history().rows(&t.items, Tail::Settled).starts, [0]);
    }

    /// What waits for an answer is never part of a trail, so folding one can't hide it.
    #[test]
    fn a_pending_request_splits_the_trail_and_an_answered_one_joins_it() {
        use crate::thread::ApprovalState;
        let ask = |state| Item::Approval {
            request_id: "r".into(),
            tool: "Bash".into(),
            summary: "rm old".into(),
            detail: String::new(),
            state,
            options: vec![],
            diffs: vec![],
            choice: None,
        };
        let mut t = Thread::new(7, "Requests".into(), None);
        t.push(Item::User { text: "go".into(), attachments: vec![], context: vec![], checkpoint: None });
        t.push(Item::Thought { text: "first".into() });
        t.push(ask(ApprovalState::Pending));
        let rows = t.history();
        let rows = rows.rows(&t.items, Tail::Held);
        // The chat box asks it, so it has no row and the work before it ends without it.
        assert_eq!((&rows.starts[..], rows.end(1, t.items.len())), (&[0, 1][..], 2));

        // A plan is read here before it's agreed to.
        let Item::Approval { tool, .. } = &mut t.items[2] else { unreachable!() };
        *tool = "ExitPlanMode".into();
        t.touch();
        let rows = t.history();
        let rows = rows.rows(&t.items, Tail::Held);
        assert_eq!((&rows.starts[..], rows.kinds[2]), (&[0, 1, 2][..], Row::Item));

        t.items[2] = ask(ApprovalState::Allowed);
        t.touch();
        t.push(Item::Thought { text: "second".into() });
        let rows = t.history();
        assert_eq!(rows.rows(&t.items, Tail::Working).starts, [0, 1]);
    }

    /// Agents can report a turn's end twice; the second report must not wipe or double its time.
    #[test]
    fn a_turns_time_is_kept_once() {
        let mut t = Thread::new(7, "Time".into(), None);
        t.push(Item::User { text: "go".into(), attachments: vec![], context: vec![], checkpoint: None });
        t.turn_since = Some(100);
        t.answering = Some(113);
        t.settle_turn();
        t.settle_turn();
        assert_eq!(t.worked.get(&1), Some(&13));
        assert_eq!((t.turn_since, t.answering), (None, None));
    }

    #[test]
    fn a_turn_that_starts_working_has_its_line_at_once() {
        let mut t = Thread::new(7, "Start".into(), None);
        t.push(Item::User { text: "go".into(), attachments: vec![], context: vec![], checkpoint: None });
        let index = t.history();
        let rows = index.rows(&t.items, Tail::Working);
        assert_eq!((&rows.starts[..], rows.kinds[1]), (&[0, 1][..], Row::Trail { answered: false, last: true }));
        assert_eq!(index.rows(&t.items, Tail::Settled).starts, [0]);
    }
}
