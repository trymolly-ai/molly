//! Shared chat status and plain-text previews for the sidebar, Resume and search.
use std::path::Path;

use crate::thread::{ApprovalState, FileDiff, FormState, Item, Thread, ThreadStatus};
use crate::workflow::Phase;

#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Debug)]
pub enum Attention {
    Input,
    Running,
    Unread,
}

impl Attention {
    pub fn label(self) -> &'static str {
        match self {
            Self::Input => "Needs input",
            Self::Running => "In progress",
            Self::Unread => "Unread",
        }
    }
}

impl Thread {
    pub fn attention(&self) -> Option<Attention> {
        if self.archived {
            return None;
        }
        match self.status {
            ThreadStatus::Waiting => Some(Attention::Input),
            // Molly's own requests for the agent (its board, a terminal) leave its turn running.
            ThreadStatus::Working if self.has_pending_approval() => Some(Attention::Input),
            ThreadStatus::Working => Some(Attention::Running),
            ThreadStatus::Idle
                if self.signing_in.is_some() || matches!(self.items.last(), Some(Item::SignIn { done: false, .. })) =>
            {
                Some(Attention::Input)
            }
            ThreadStatus::Idle => match self.workflow.as_ref().filter(|w| !w.waiting).map(|w| w.phase) {
                Some(Phase::Review | Phase::Interrupted) => Some(Attention::Input),
                Some(Phase::Joining) => Some(Attention::Running),
                _ if !self.held.is_empty() && self.waiting_for_folder() => Some(Attention::Input),
                _ if self.unread && self.snoozed_until.is_none() => Some(Attention::Unread),
                _ => None,
            },
        }
    }

    /// What the newest unanswered request in the chat asks for, in a few words.
    pub fn open_question(&self) -> Option<String> {
        self.items.iter().rev().find_map(|item| match item {
            Item::Approval { tool, summary, diffs, state: ApprovalState::Pending, .. } => {
                Some(wants(tool, summary, diffs))
            }
            Item::Form { state: FormState::Pending, .. } if item.questions().is_some() => {
                item.first_question().map(|q| preview(&plain_line(q)))
            }
            Item::Form { source, url, state: FormState::Pending, .. } => {
                let what = if url.is_some() { "Open the page for" } else { "Provide details for" };
                Some(format!("{what} {}", preview(source)))
            }
            Item::SignIn { done: false, provider, .. } => {
                Some(format!("Sign in to {}", crate::agent::provider_name(provider)))
            }
            _ => None,
        })
    }

    /// Only describe the current request. Never copy a form value, tool output or reasoning.
    pub fn activity_detail(&self, use_24h: bool) -> String {
        if self.status == ThreadStatus::Idle {
            if let Some(w) = self
                .workflow
                .as_ref()
                .filter(|w| matches!(w.phase, Phase::Joining | Phase::Review | Phase::Interrupted))
            {
                return w.status(use_24h);
            }
            if crate::project_folders::keeps_message(self) {
                return "The message waits for its project’s folder".into();
            }
            if !self.held.is_empty() && self.waiting_for_folder() {
                return self.folder_trouble().into();
            }
        }
        if self.attention() == Some(Attention::Input) {
            if let Some(question) = self.open_question() {
                return question;
            }
            return "Waiting for your answer".into();
        }
        if self.status == ThreadStatus::Working {
            if self.stopping {
                return crate::pages::trail::STOPPING.into();
            }
            if self.reconnecting() {
                return crate::trouble::WAITING.into();
            }
            if let Some(status) = self.agent_status.as_deref().or_else(|| self.starting()) {
                return preview(&plain(status));
            }
            if !self.streaming.is_empty() {
                return "Writing a reply".into();
            }
            let calls = self.items.iter().rposition(|i| !matches!(i, Item::Tool { .. })).map_or(0, |at| at + 1);
            let steps = crate::trail::steps(&self.items, calls, self.items.len());
            return crate::trail::now(&steps, None).map_or("Working".into(), |doing| preview(&doing));
        }
        self.items
            .iter()
            .rev()
            .find_map(|item| match item {
                Item::Assistant { text } if !text.is_empty() => Some(preview(&plain(text))),
                Item::Notice { text, error, action } if !text.is_empty() => {
                    Some(preview(&plain(crate::trouble::plainly(text, *error, *action))))
                }
                Item::User { .. } => Some(String::new()),
                _ => None,
            })
            .unwrap_or_default()
    }
}

impl Thread {
    /// What came of the last turn, in the answer's own first sentence. A word such as "Done."
    /// says nothing alone, so the sentence after it comes along.
    pub fn result(&self) -> Option<String> {
        const SHORT: usize = 16;
        let said =
            self.items.iter().rev().take_while(|i| !matches!(i, Item::User { .. })).find_map(|item| match item {
                Item::Assistant { text } if !text.trim().is_empty() => Some(plain(text)),
                Item::Notice { text, error, action } if !text.is_empty() => {
                    Some(plain(crate::trouble::plainly(text, *error, *action)))
                }
                _ => None,
            })?;
        let said = said.trim();
        let ends = said
            .char_indices()
            .filter(|&(i, c)| matches!(c, '.' | '!' | '?' | ':') && said[i + c.len_utf8()..].starts_with(' '))
            .map(|(i, _)| i);
        let end = ends.into_iter().find(|&i| i > SHORT).unwrap_or(said.len());
        let first = said[..end].trim_end_matches(['.', ':']);
        (!first.is_empty()).then(|| preview(first))
    }

    /// The last turn ended on an error, rather than an answer or a stop.
    pub fn ended_in_error(&self) -> bool {
        matches!(self.items.last(), Some(Item::Notice { error: true, .. }))
    }
}

/// Markdown an agent wrote, read as one line of words: emphasis, code ticks, links, headings
/// and list marks go, so a preview never shows `**` or `#`. Only the opening lines are read,
/// whole, so a span is never cut open.
pub(crate) fn plain(src: &str) -> String {
    use pulldown_cmark::Parser;
    let mut end = 0;
    for line in src.split_inclusive('\n') {
        end += line.len();
        if end >= 600 {
            break;
        }
    }
    let mut out = String::new();
    for event in Parser::new_ext(&src[..end], PLAIN_MARKDOWN_OPTIONS) {
        push_plain_event(&mut out, event);
    }
    out.split_whitespace().collect::<Vec<_>>().join(" ")
}

pub(crate) const PLAIN_MARKDOWN_OPTIONS: pulldown_cmark::Options = pulldown_cmark::Options::ENABLE_STRIKETHROUGH
    .union(pulldown_cmark::Options::ENABLE_TABLES)
    .union(pulldown_cmark::Options::ENABLE_TASKLISTS);

pub(crate) fn push_plain_event(out: &mut String, event: pulldown_cmark::Event<'_>) {
    use pulldown_cmark::{Event, TagEnd};
    match event {
        Event::Text(t) | Event::Code(t) => out.push_str(&t),
        Event::SoftBreak | Event::HardBreak => out.push(' '),
        // A block's end parts words; an inline span's end (`**bold**:`) must not.
        Event::End(tag)
            if !matches!(
                tag,
                TagEnd::Emphasis | TagEnd::Strong | TagEnd::Strikethrough | TagEnd::Link | TagEnd::Image
            ) =>
        {
            out.push(' ')
        }
        _ => {}
    }
}

/// The first line of Markdown an agent wrote, without its marks (a reasoning summary's
/// `**Planning**` title reads as Planning). A span still streaming in loses its open mark too.
pub(crate) fn plain_line(src: &str) -> String {
    let line = plain(src.lines().find(|l| !l.trim().is_empty()).unwrap_or(""));
    crate::agent::first_line(line.trim_matches(['*', '_', '`']))
}

/// What a permission asks, in its card's own words, for a line that may be narrow: a file goes by
/// its name alone.
pub(crate) fn wants(tool: &str, summary: &str, diffs: &[FileDiff]) -> String {
    if tool == "Folder" {
        return preview(&format!(
            "Work in {}?",
            Path::new(summary).file_name().map_or(summary.into(), |name| name.to_string_lossy())
        ));
    }
    let short = match tool {
        "Read" | "Edit" | "Write" | "MultiEdit" | "NotebookEdit" | crate::agent::acp::OUTSIDE_COMMAND => {
            Path::new(summary).file_name().map_or(summary.into(), |name| name.to_string_lossy())
        }
        // The agent's own words, which may hold Markdown.
        "AskUserQuestion" => plain_line(summary).into(),
        _ => summary.into(),
    };
    preview(&crate::pages::choices::asks(tool, &short, diffs).0)
}

pub(crate) fn preview(text: &str) -> String {
    let mut chars = text.chars();
    let mut out: String = chars.by_ref().take(128).map(|c| if c.is_whitespace() { ' ' } else { c }).collect();
    if chars.next().is_some() {
        out.push('…');
    }
    out
}

/// How long a turn has run: `12s`, `3m`, `1h 5m`.
pub fn running_for(since: i64, now: i64) -> String {
    let s = (now - since).max(0);
    if s < 60 {
        format!("{s}s")
    } else if s < 3600 {
        format!("{}m", s / 60)
    } else {
        format!("{}h {}m", s / 3600, (s % 3600) / 60)
    }
}

#[cfg(test)]
mod tests {
    use super::{plain, plain_line, wants};
    use crate::thread::{FieldKind, FieldOption, FormState, Item, Thread};

    #[test]
    fn markdown_in_a_reply_reads_as_words_in_a_preview() {
        assert_eq!(
            plain("Done: **greet** falls back to `there`, see [the docs](https://example.com)."),
            "Done: greet falls back to there, see the docs."
        );
        assert_eq!(plain("**Note**: keep the _query_ string ~~always~~"), "Note: keep the query string always");
        assert_eq!(
            plain("## Plan\n\n- Read the file\n- Add *retry*\n\n> Quoted"),
            "Plan Read the file Add retry Quoted"
        );
        assert_eq!(
            plain("snake_case_name and src/*.rs stay as written"),
            "snake_case_name and src/*.rs stay as written"
        );
        assert_eq!(plain_line("**Planning the fix**\n\nI will read the module."), "Planning the fix");
        assert_eq!(plain_line("**Reading the auth"), "Reading the auth", "a span still streaming in");
    }

    #[test]
    fn a_narrow_line_asks_what_the_card_asks() {
        assert_eq!(wants("Bash", "cargo check", &[]), "Run this command?");
        assert_eq!(wants("Edit", "src/pages/settings/__init__.py", &[]), "Edit __init__.py?");
        assert_eq!(wants("Folder", "~/Projects/garden-app", &[]), "Work in garden-app?");
        assert_eq!(wants("Read", "/srv/notes/plan.md", &[]), "Read plan.md?");
        assert_eq!(wants(crate::agent::acp::OUTSIDE_COMMAND, "/srv/notes", &[]), "Run this command in notes?");
        assert_eq!(wants("AskUserQuestion", "**Which** database?", &[]), "Which database?");
        assert_eq!(wants("mcp__notes__search", "", &[]), "Allow mcp__notes__search?");
    }

    #[test]
    fn a_waiting_chat_says_the_question_its_box_asks() {
        let field = |title: &str| crate::thread::FormField {
            key: title.into(),
            title: title.into(),
            description: String::new(),
            required: true,
            default: None,
            secret: false,
            open: false,
            kind: FieldKind::Choice {
                options: vec![FieldOption { value: "yes".into(), label: "Yes".into(), ..Default::default() }],
            },
        };
        let asks = |message: &str, fields: Vec<crate::thread::FormField>| {
            let mut t = Thread::new(1, "Plan".into(), None);
            t.push(Item::Form {
                request_id: "1".into(),
                source: "OpenCode".into(),
                message: message.into(),
                fields,
                url: None,
                state: FormState::Pending,
                answers: Vec::new(),
            });
            t.open_question()
        };
        // OpenCode calls the one field of its own questions "Choice".
        assert_eq!(asks("Search the **web**?", vec![field("Choice")]).as_deref(), Some("Search the web?"));
        assert_eq!(asks("", vec![field("Which city?")]).as_deref(), Some("Which city?"));
        assert_eq!(asks("2 questions", vec![field("Which city?"), field("When?")]).as_deref(), Some("Which city?"));
    }

    #[test]
    fn resume_never_shows_markdown_marks() {
        let mut t = Thread::new(1, "Fix".into(), None);
        t.push(Item::Assistant { text: "I updated **two** files:\n\n1. `src/a.rs`\n2. `src/b.rs`".into() });
        let detail = t.activity_detail(false);
        assert_eq!(detail, "I updated two files: src/a.rs src/b.rs");
        assert!(!detail.contains(['*', '`', '#']));
    }

    #[test]
    fn a_result_is_the_first_sentence_that_says_something() {
        let after = |items: &[Item]| {
            let mut t = Thread::new(1, "Fix".into(), None);
            for item in items {
                t.push(item.clone());
            }
            t.result()
        };
        let says = |text: &str| Item::Assistant { text: text.into() };
        let asked = Item::User { text: "Go".into(), attachments: Vec::new(), context: Vec::new(), checkpoint: None };
        assert_eq!(
            after(&[says("Fixed. All **48 tests** pass. The cause was `a.b`.")]).as_deref(),
            Some("Fixed. All 48 tests pass")
        );
        assert_eq!(
            after(&[says("The redirect works in 2.5 seconds")]).as_deref(),
            Some("The redirect works in 2.5 seconds")
        );
        assert_eq!(after(&[says("Here is what changed:\n\n- One")]).as_deref(), Some("Here is what changed"));
        assert_eq!(after(&[says("Old news."), asked]), None, "only the last turn's");
    }

    #[test]
    fn preparation_is_named_only_when_it_takes_longer_than_a_moment() {
        let mut t = Thread::new(1, "Chat".into(), None);
        t.push(Item::User { text: "Fix it".into(), attachments: Vec::new(), context: Vec::new(), checkpoint: None });
        t.status = crate::thread::ThreadStatus::Working;
        t.turn_since = Some(crate::clock::now());
        t.preparing = Some("Making its own copy".into());
        assert_eq!(t.activity_detail(false), "Starting");
        t.preparing = t.preparing.map(crate::thread::Preparing::been_going);
        assert_eq!(t.activity_detail(false), "Making its own copy");
        // The agent has the message, and says nothing yet.
        t.preparing = None;
        assert_eq!(t.activity_detail(false), "Starting");
        t.turn_since = Some(crate::clock::now() - 60);
        assert_eq!(t.activity_detail(false), "Working", "a long silence is work");
    }

    #[test]
    fn a_request_of_mollys_own_makes_a_working_chat_wait() {
        use super::Attention;
        use crate::thread::{ApprovalState, ThreadStatus, ToolState};
        let mut t = Thread::new(1, "Launch".into(), None);
        t.status = ThreadStatus::Working;
        assert_eq!(t.attention(), Some(Attention::Running));
        let request = |state| Item::Approval {
            request_id: "send-1".into(),
            tool: "Board".into(),
            summary: "Delete 2 of your notes".into(),
            detail: String::new(),
            state,
            options: Vec::new(),
            diffs: Vec::new(),
            choice: None,
        };
        t.items.push(request(ApprovalState::Pending));
        assert_eq!(t.attention(), Some(Attention::Input));
        assert_eq!(t.activity_detail(false), "Delete 2 of your notes?");
        t.items[0] = request(ApprovalState::Allowed);
        assert_eq!(t.attention(), Some(Attention::Running));
        assert_eq!(t.activity_detail(false), "Working");
        t.items.push(Item::Tool {
            id: "1".into(),
            name: "Read".into(),
            summary: "docs/changelog.md".into(),
            state: ToolState::Running,
            output: String::new(),
            diffs: Vec::new(),
            steps: Vec::new(),
        });
        assert_eq!(t.activity_detail(false), "Reading changelog.md");
    }
}
