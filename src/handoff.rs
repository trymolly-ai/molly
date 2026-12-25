//! Continuing a chat with another agent mid-conversation. Each agent keeps its own session
//! (`Thread.sessions`), and the first message after a switch carries the conversation so far:
//! in full while it fits, else its shape (the request, the files touched, recent messages).
//! Nothing here runs an agent; the prompt is built and sent by `dispatch_turn`.

use crate::thread::{ContextRef, FormState, Item, NoticeAction, Thread, ToolState};
use std::fmt::Write;

/// Bytes a transcript may take before it becomes a summary (~4 characters per token).
const SEED_BUDGET: usize = 160_000;
/// Bytes of the newest messages and steps that go over when all of them don't fit, and the
/// characters each may take of it.
const RECENT_BUDGET: usize = 80_000;
const RECENT_CHARS: usize = 6_000;

fn cut(s: &str, n: usize) -> String {
    match s.char_indices().nth(n) {
        Some((at, _)) => format!("{}…", &s[..at]),
        None => s.to_owned(),
    }
}

fn tool_state(state: ToolState) -> &'static str {
    match state {
        ToolState::Running => "running",
        ToolState::Done => "done",
        ToolState::Failed => "failed",
        ToolState::Stopped => "stopped",
    }
}

/// A full transcript stops on overflow. A recent block keeps a UTF-8 prefix
/// long enough to cut at its character limit, even for four-byte characters.
struct Budget {
    text: String,
    limit: usize,
}

impl std::fmt::Write for Budget {
    fn write_str(&mut self, s: &str) -> std::fmt::Result {
        let room = self.limit - self.text.len();
        if s.len() > room {
            self.text.push_str(&s[..s.floor_char_boundary(room)]);
            return Err(std::fmt::Error);
        }
        self.text.push_str(s);
        Ok(())
    }
}

impl Budget {
    fn list<'a>(
        &mut self,
        prefix: &str,
        values: impl Iterator<Item = &'a str>,
        sep: &str,
        suffix: &str,
    ) -> std::fmt::Result {
        let mut values = values.peekable();
        if values.peek().is_none() {
            return Ok(());
        }
        self.write_str(prefix)?;
        for (i, value) in values.enumerate() {
            if i > 0 {
                self.write_str(sep)?;
            }
            self.write_str(value)?;
        }
        self.write_str(suffix)
    }

    /// False for private or empty blocks that never cross an agent boundary.
    fn block(&mut self, item: &Item) -> Result<bool, std::fmt::Error> {
        match item {
            Item::User { text, attachments, context, .. } => {
                write!(self, "User: {}", text.trim())?;
                // The pasted text, the lines and the words on them say as much as the message does.
                for piece in context {
                    let piece = ContextRef { picture: None, ..piece.clone() };
                    write!(self, "\n{}", piece.for_agent())?;
                }
                let files = crate::thread::with_pictures(attachments, context);
                self.list("\n  (with files: ", files.iter().map(|a| a.path.as_str()), ", ", ")")?;
            }
            Item::Assistant { text } => {
                let text = text.trim();
                if text.is_empty() {
                    return Ok(false);
                }
                write!(self, "Assistant: {text}")?;
            }
            Item::Tool { name, summary, state, diffs, .. } => {
                write!(self, "- {name} ({}): {}", tool_state(*state), cut(summary, 300))?;
                self.list(" [", diffs.iter().map(|d| d.path.as_str()), ", ", "]")?;
            }
            Item::Plan { entries } => {
                self.write_str("Plan: ")?;
                self.list("", entries.iter().map(|e| e.content.as_str()), "; ", "")?;
            }
            Item::Approval { tool, summary, state, .. } => {
                write!(self, "Approval for {tool}: {} ({state:?})", cut(summary, 200))?
            }
            Item::Notice { text, .. } => write!(self, "Note: {}", cut(text, 300))?,
            Item::Shown { what: crate::thread::ShownKind::Board, name, .. } => {
                write!(self, "Put on this chat's board: {}", cut(name, 200))?
            }
            Item::Shown { name, caption, target, .. } => {
                write!(self, "Shown to the user: {name} ({})", cut(target, 200))?;
                if !caption.is_empty() {
                    write!(self, " - {}", cut(caption, 200))?;
                }
            }
            Item::Form { state: FormState::Sent, answers, .. } if item.questions().is_some() => {
                self.write_str("Asked the user")?;
                for (question, answer) in answers {
                    write!(self, "\n  {question} {answer}")?;
                }
            }
            Item::Thought { .. } | Item::SignIn { .. } | Item::Form { .. } | Item::Switch { .. } => return Ok(false),
        }
        Ok(true)
    }
}

/// One item on its own, cut where it gets long. `None` for one that stays out.
fn said(item: &Item) -> Option<String> {
    let mut block = Budget { text: String::new(), limit: 4 * (RECENT_CHARS + 1) };
    block.block(item).unwrap_or(true).then(|| cut(&block.text, RECENT_CHARS))
}

/// The newest of `items` that fit, oldest first, and whether any had to stay out.
fn recent(items: &[Item]) -> (String, bool) {
    let (mut tail, mut room, mut left_out) = (Vec::new(), RECENT_BUDGET, false);
    for said in items.iter().rev().filter_map(said) {
        left_out = said.len() + 1 > room;
        if left_out {
            break;
        }
        room -= said.len() + 1;
        tail.push(said);
    }
    tail.reverse();
    (tail.join("\n"), left_out)
}

fn full(items: &[Item]) -> Option<String> {
    let mut out = Budget { text: String::new(), limit: SEED_BUDGET };
    for item in items {
        if out.block(item).ok()? {
            out.write_char('\n').ok()?;
        }
    }
    Some(out.text)
}

/// What the chat's agent hasn't seen: everything after the divider under which it was left.
/// `None` when that can't be told, as between two accounts of one agent, which read the same.
fn since<'a>(t: &'a Thread, from: &str) -> Option<&'a [Item]> {
    use crate::accounts::key_provider;
    let accounts = t.sessions.keys().map(String::as_str).chain([from]).filter(|key| key_provider(key) == t.provider);
    if accounts.count() > 0 {
        return None;
    }
    let name = crate::agent::provider_name(&t.provider);
    let left = t.items.iter().rposition(|i| {
        matches!(i, Item::Switch { from, handoff: true, .. }
        if from.strip_prefix(name).is_some_and(|model| model.is_empty() || model.starts_with(" · ")))
    })?;
    // A turn that broke off goes over again: agents save a reply only once it's whole.
    let broke_off = matches!(t.items[..left].last(), Some(Item::Notice { .. }));
    let asked = broke_off.then(|| t.items[..left].iter().rposition(|i| matches!(i, Item::User { .. }))).flatten();
    Some(&t.items[asked.unwrap_or(left)..])
}

/// Files the agent changed (or proposed changing), in order.
fn files(t: &Thread) -> Vec<&str> {
    let mut out: Vec<&str> = Vec::new();
    for item in &t.items {
        if let Item::Tool { diffs, .. } = item {
            for d in diffs {
                if !out.contains(&d.path.as_str()) {
                    out.push(&d.path);
                    if out.len() == 20 {
                        return out;
                    }
                }
            }
        }
    }
    out
}

/// The chat's shape when its whole history won't fit: what it was for, what it touched and
/// where it stopped.
fn summary(t: &Thread) -> String {
    let mut s = format!("Title: {}\n", cut(&t.title, 1024));
    if let Some(cwd) = &t.cwd {
        s.push_str(&format!("Folder: {}\n", cut(cwd, 1024)));
    }
    if let Some(first) = t.items.iter().find(|i| matches!(i, Item::User { .. })) {
        s.push_str(&format!("First request:\n{}\n", said(first).unwrap_or_default()));
    }
    let touched = files(t);
    if !touched.is_empty() {
        s.push_str(&format!("Files touched: {}\n", touched.iter().map(|p| cut(p, 512)).collect::<Vec<_>>().join(", ")));
    }
    s.push_str("\nMost recent messages:\n");
    s.push_str(&recent(&t.items).0);
    s.push('\n');
    s
}

/// What followed the message whose turn broke off, when the chat's last turn did.
pub(crate) fn broken_turn(t: &Thread) -> Option<&[Item]> {
    let mut before = match t.items.split_last()? {
        (Item::User { .. }, before) => before,
        _ => &t.items[..],
    };
    // The divider of a message that goes to another model or agent.
    while let Some((Item::Switch { .. }, rest)) = before.split_last() {
        before = rest;
    }
    let (Item::Notice { text, error, action }, turn) = before.split_last()? else { return None };
    // Sent again from the notice, only its words still tell that Molly quit in the middle.
    let quit = text.contains("Molly quit") || text.contains("Molly closed");
    if !error && !quit && *action != Some(NoticeAction::SendAgain) {
        return None;
    }
    let start = turn.iter().rposition(|i| matches!(i, Item::User { .. })).map_or(0, |at| at + 1);
    Some(&turn[start..])
}

/// Characters of an unfinished reply that go back to its agent: the end of it, where it was.
const HALF_CHARS: usize = 12_000;

/// What the chat's agent had said when its last turn broke off. Agents save a reply once it's
/// whole, so one that dies in the middle has forgotten what the chat still shows. The first
/// message after that carries it. `None` when the last turn ended well or had said nothing.
pub fn unfinished(t: &Thread) -> Option<String> {
    let turn = broken_turn(t)?;
    let mut said: Vec<&str> = turn
        .iter()
        .rev()
        .filter_map(|i| match i {
            Item::Assistant { text } => Some(text.trim()).filter(|text| !text.is_empty()),
            _ => None,
        })
        .collect();
    if said.is_empty() {
        return None;
    }
    said.reverse();
    let said = said.join("\n\n");
    let from = said.char_indices().rev().nth(HALF_CHARS - 1).map_or(0, |(at, _)| at);
    Some(format!(
        "[Your last reply broke off and may be missing from your session. The user can still see this much of it{}:]\n\n{}\n\n\
         [End of the unfinished reply. The message below follows it.]",
        if from > 0 { ", of which this is the end" } else { "" },
        &said[from..]
    ))
}

/// What the new agent reads before the user's message. `resumed` is true when this agent has
/// its own earlier session for the chat, so only what happened since goes over. `from` is the
/// session key of the one it leaves.
pub fn seed(t: &Thread, from: &str, resumed: bool) -> String {
    use crate::accounts::{key_provider, session_key};
    let target = crate::agent::provider_name(&t.provider);
    let agent = key_provider(from);
    let name = if agent == t.provider {
        if from == session_key(agent, t.account.as_deref()) {
            "an earlier session of yours that can’t be opened here".to_owned()
        } else {
            format!("another {target} account")
        }
    } else {
        crate::agent::provider_name(agent).to_owned()
    };
    if resumed {
        let since = since(t, from);
        let which = if since.is_some() {
            "what happened since, oldest first"
        } else {
            "the conversation, oldest first, with some you may know already"
        };
        let items = since.unwrap_or(&t.items);
        let (said, left_out) = full(items).map_or_else(|| recent(items), |all| (all, false));
        let left_out = if left_out {
            "[It was too long to repeat in full, so the first part of it is missing here. Ask the user if you need it.]\n\n"
        } else {
            ""
        };
        return format!(
            "[Context handoff: this chat comes back to you, {target}, after {name} used it meanwhile. \
             You have your own earlier session for it; {which}:]\n\n{left_out}{}\n\
             [End. Continue with the message below.]",
            said.trim_end()
        );
    }
    let elsewhere = t
        .copied_from
        .as_ref()
        .map(|(folder, branch)| {
            format!(
                "[This chat is a copy. The work so far was done in {folder}, a Git worktree on branch {branch}, \
         and this chat’s own folder may not have it. Look before you build on it, and leave that folder as it is.]\n"
            )
        })
        .unwrap_or_default();
    match full(&t.items) {
        Some(all) => format!(
            "[Context handoff: this chat is continuing with you, {target}, after {name}. The conversation \
             so far follows, so pick it up without asking the user to repeat anything.]\n\n{all}{elsewhere}\
             [End of the conversation so far. Continue it with the message below.]"
        ),
        None => format!(
            "[Context handoff: this chat is continuing with you, {target}, after {name}. It is too long to \
             repeat in full, so here is its shape.]\n\n{}\n{elsewhere}[End. Continue with the message below.]",
            summary(t)
        ),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn thread(items: Vec<Item>) -> Thread {
        let mut t = Thread::new(1, "Retry the upload".into(), None);
        t.provider = "antigravity".into();
        t.cwd = Some("/repo".into());
        t.items = items;
        t
    }

    fn user(text: &str) -> Item {
        Item::User { text: text.into(), attachments: Vec::new(), context: Vec::new(), checkpoint: None }
    }

    #[test]
    fn a_reply_that_broke_off_goes_back_once_with_the_next_message() {
        let says = |text: &str| Item::Assistant { text: text.into() };
        let notice = |text: &str, error, action| Item::Notice { text: text.into(), error, action };
        let died = || notice("OpenCode stopped unexpectedly (exit 137).", true, None);
        let mut t = thread(vec![
            user("Tell a story"),
            says("Once upon a time"),
            Item::Thought { text: "private".into() },
            says("there was a"),
            died(),
        ]);
        let half = unfinished(&t).expect("sent again from the notice");
        assert!(half.contains("Once upon a time\n\nthere was a\n\n[End") && !half.contains("private"), "{half}");
        t.push(user("Go on"));
        assert_eq!(unfinished(&t).as_deref(), Some(half.as_str()), "or with a message of its own");
        t.push(user("And hurry"));
        assert_eq!(unfinished(&t), None, "the message before took it along");
        t.items.pop();
        t.push(says("dragon."));
        assert_eq!(unfinished(&t), None, "it has gone on since");

        let mut t = thread(vec![user("Tell a story"), says("Once upon a time"), died()]);
        t.push(Item::Switch { from: "Opus 5.5".into(), to: "Sonnet 5.5".into(), handoff: false });
        t.push(user("Go on"));
        assert!(unfinished(&t).is_some_and(|half| half.contains("Once upon a time")), "another model picked since");

        for (last, goes) in [
            (notice("OpenCode was working when Molly quit.", false, Some(NoticeAction::SendAgain)), true),
            (notice("OpenCode was working when Molly quit.", false, None), true),
            (notice("Stopped", false, None), false),
        ] {
            let t = thread(vec![user("Tell a story"), says("Once"), last]);
            assert_eq!(unfinished(&t).is_some(), goes, "{:?}", t.items);
        }
        assert_eq!(unfinished(&thread(vec![user("Tell a story"), died()])), None, "nothing was said");

        let long = format!("start{}é the end", "x".repeat(HALF_CHARS));
        let half = unfinished(&thread(vec![user("Tell a story"), says(&long), died()])).unwrap();
        assert!(half.contains("this is the end") && half.contains("é the end") && !half.contains("start"));
    }

    #[test]
    fn a_short_chat_goes_over_in_full() {
        let t = thread(vec![user("Add a retry to the upload"), Item::Assistant { text: "Done, with backoff.".into() }]);
        let seed = seed(&t, "claude", false);
        assert!(seed.contains("continuing with you, Antigravity, after Claude Code"), "{seed}");
        assert!(seed.contains("User: Add a retry to the upload"), "{seed}");
        assert!(seed.contains("Assistant: Done, with backoff."), "{seed}");
        assert!(!seed.contains("Files touched"), "no summary while it fits");
    }

    #[test]
    fn what_a_message_and_an_answer_hold_goes_over_with_them() {
        use crate::thread::{Attachment, ContextKind, FieldKind, FormField};
        let mut line = ContextRef::new(ContextKind::Diff, "a.rs", "After · L2", "a.rs\nlet x = 1;");
        line.note = "Rename this".into();
        line.picture = Some("/pasted/page.png".into());
        let paste = ContextRef::new(ContextKind::Pasted, "The brief", "", "Never touch the invoices");
        let file = Attachment {
            path: "/pasted/sketch.png".into(),
            name: "Pasted image".into(),
            image: Some("image/png".into()),
        };
        let form = |open, secret| Item::Form {
            request_id: "q".into(),
            source: "Claude Code".into(),
            message: String::new(),
            url: None,
            state: FormState::Sent,
            fields: vec![FormField {
                key: "db".into(),
                title: "Which database?".into(),
                description: String::new(),
                kind: FieldKind::Text { format: None, min_len: None, max_len: None },
                required: true,
                default: None,
                secret,
                open,
            }],
            answers: vec![("Which database?".into(), "Postgres".into())],
        };
        let message = Item::User {
            text: "Do this".into(),
            attachments: vec![file],
            context: vec![line, paste],
            checkpoint: None,
        };
        let seed = seed(&thread(vec![message, form(true, false)]), "claude", false);
        for said in [
            "User: Do this",
            "let x = 1;",
            "Rename this",
            "Never touch the invoices",
            "/pasted/page.png, /pasted/sketch.png",
            "Which database? Postgres",
        ] {
            assert!(seed.contains(said), "{said} is missing from {seed}");
        }
        assert!(
            !super::seed(&thread(vec![form(false, true)]), "claude", false).contains("Postgres"),
            "a form is between the person and who asked"
        );
    }

    #[test]
    fn the_copy_of_a_chat_is_told_where_its_work_is() {
        let mut s = crate::tests::hermetic();
        let mut t = thread(vec![user("Add a retry"), Item::Assistant { text: "Done.".into() }]);
        (t.cwd, t.worktree_branch) = (Some("/trees/retry".into()), Some("molly/retry".into()));
        s.threads = vec![t];
        s.next_thread_id = 2;
        for _ in 0..2 {
            let (from, id) = (s.threads[0].id, s.fork_thread(s.threads[0].id, 1).unwrap());
            let copy = s.threads.iter().find(|t| t.id == id).unwrap();
            assert_ne!(copy.cwd.as_deref(), Some("/trees/retry"));
            let seed = seed(copy, copy.handoff_from.as_deref().unwrap(), false);
            assert!(
                seed.contains("The work so far was done in /trees/retry, a Git worktree on branch molly/retry"),
                "the copy of {from}: {seed}"
            );
        }
        let original = s.threads.iter().find(|t| t.id == 1).unwrap();
        assert!(!seed(original, "claude", false).contains("is a copy"));
    }

    #[test]
    fn a_long_chat_goes_over_as_its_shape() {
        let mut items = vec![user("Refactor the parser")];
        items.push(Item::Tool {
            id: "t1".into(),
            name: "Edit".into(),
            summary: "src/parser.rs".into(),
            state: ToolState::Done,
            output: String::new(),
            diffs: vec![crate::thread::FileDiff { path: "src/parser.rs".into(), patch: String::new() }],
            steps: Vec::new(),
        });
        items.push(Item::Assistant { text: "x".repeat(SEED_BUDGET + 1) });
        items.push(Item::Assistant { text: "Where I stopped.".into() });
        let seed = seed(&thread(items), "codex", false);
        assert!(seed.contains("too long to repeat in full"), "{}", &seed[..80]);
        assert!(seed.contains("First request:\nUser: Refactor the parser"), "{seed}");
        assert!(seed.contains("Files touched: src/parser.rs"), "{seed}");
        assert!(seed.contains("Where I stopped."), "the newest messages stay");
    }

    #[test]
    fn a_resumed_agent_gets_everything_when_nothing_says_where_it_left() {
        let items: Vec<Item> = (0..20).map(|i| user(&format!("message {i}"))).collect();
        let seed = seed(&thread(items), "codex", true);
        assert!(seed.contains("comes back to you"), "{seed}");
        assert!(
            seed.contains("message 0") && seed.contains("some you may know already"),
            "without a divider it gets everything: {seed}"
        );
    }

    #[test]
    fn an_agent_that_comes_back_hears_everything_since_it_left() {
        let switch = |from: &str, to: &str| Item::Switch { from: from.into(), to: to.into(), handoff: true };
        let step = |i: usize| Item::Tool {
            id: i.to_string(),
            name: "Read".into(),
            summary: format!("src/{i}.rs"),
            state: ToolState::Done,
            output: String::new(),
            diffs: Vec::new(),
            steps: Vec::new(),
        };
        let mut items = vec![
            user("Known to Antigravity"),
            switch("Antigravity · Pro", "Claude Code · Opus"),
            user(&format!("{} and never touch the invoices", "x".repeat(2_000))),
        ];
        items.extend((0..30).map(step));
        items.extend([
            Item::Switch { from: "Claude Code · Opus".into(), to: "Claude Code · Haiku".into(), handoff: false },
            user("Go on"),
            switch("Claude Code · Haiku", "Antigravity · Pro"),
            user("Your turn"),
        ]);
        let mut t = thread(items);
        let back = seed(&t, "claude", true);
        assert!(
            back.contains("never touch the invoices")
                && back.contains("src/0.rs")
                && back.contains("what happened since"),
            "{back}"
        );
        assert!(!back.contains("Known to Antigravity") && !back.contains("missing here"), "{back}");

        t.items.insert(1, Item::Notice { text: "Antigravity stopped unexpectedly.".into(), error: true, action: None });
        assert!(seed(&t, "claude", true).contains("Known to Antigravity"), "it may have lost the turn that broke off");
        t.items.remove(1);

        // Two accounts read the same on a divider, so it can't say where this one left.
        t.sessions.insert("antigravity@two".into(), "s".into());
        assert!(seed(&t, "claude", true).contains("Known to Antigravity"));
        t.sessions.clear();

        t.items.insert(3, Item::Assistant { text: "y".repeat(SEED_BUDGET) });
        t.items.splice(4..4, (0..40).map(|i| user(&format!("{i} {}", "z".repeat(4_000)))));
        let back = seed(&t, "claude", true);
        assert!(
            back.contains("the first part of it is missing here")
                && back.contains("src/0.rs")
                && back.contains("Your turn")
        );
        assert!(!back.contains("never touch the invoices") && back.len() < SEED_BUDGET);
    }

    #[test]
    #[ignore = "manual context handoff timing"]
    fn measure_handoff() {
        let t = thread((0..24_000).map(|i| user(&format!("message {i} {}", "context ".repeat(64)))).collect());
        for resumed in [false, true] {
            let mut samples = Vec::new();
            for _ in 0..21 {
                let now = std::time::Instant::now();
                let context = seed(&t, "codex", resumed);
                samples.push(now.elapsed().as_nanos());
                assert!(context.contains("message 23999"));
            }
            samples.sort_unstable();
            eprintln!("handoff resumed={resumed} ns median {} p95 {}", samples[10], samples[19]);
        }
    }
    proptest::proptest! {
        #[test]
        fn transcript_limits_count_bytes_and_keep_complete_characters(
            width in 0..4usize, extra in -6isize..7
        ) {
            let ch = ["x", "é", "字", "🦀"][width];
            let bytes = (SEED_BUDGET as isize - 7 + extra) as usize;
            let text = ch.repeat(bytes / ch.len()) + &"x".repeat(bytes % ch.len());
            let t = thread(vec![user(&text)]);
            let expected = format!("User: {text}");
            proptest::prop_assert_eq!(recent(&t.items), (cut(&expected, RECENT_CHARS), false));
            proptest::prop_assert_eq!(full(&t.items), (extra <= 0).then(|| expected + "\n"));
        }

        #[test]
        fn handoff_keeps_exactly_the_last_visible_blocks_that_fit(
            messages in proptest::collection::vec((proptest::bool::ANY, ".{0,80}", 0..3usize), 0..80)
        ) {
            let t = thread(messages.into_iter().map(|(visible, text, long)| (visible, text + &"x".repeat(long * 2_500))).map(|(visible, text)| if visible { user(&text) } else { Item::Thought { text } }).collect());
            let all: Vec<_> = t.items.iter().filter_map(|item| match item {
                Item::User { text, .. } => Some(format!("User: {}", text.trim())),
                _ => None,
            }).collect();
            let (said, left_out) = recent(&t.items);
            proptest::prop_assert!(all.join("\n").ends_with(&said));
            proptest::prop_assert!(said.len() <= RECENT_BUDGET);
            proptest::prop_assert_eq!(left_out, all.iter().map(|m| m.len() + 1).sum::<usize>() > RECENT_BUDGET);
            proptest::prop_assert!(summary(&t).len() <= SEED_BUDGET);
        }
    }
}
