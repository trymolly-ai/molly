//! What an agent's work amounts to: its thoughts, tool calls and plan as a few plain steps, and
//! the words that say what is happening now, what was done and what went wrong. Everything here
//! comes from what the agent reported. `pages::trail` draws it.

use std::cell::RefCell;
use std::collections::HashMap;
use std::hash::{DefaultHasher, Hash, Hasher};
use std::rc::Rc;

use crate::activity::{plain, plain_line};
use crate::thread::{ApprovalState, FileDiff, Item, PlanEntry, PlanStatus, ToolState, ToolStep};

pub mod ours;
use ours::Area;

/// What a run of calls does together. Calls of one kind in a row become one step.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Kind {
    /// Reading files and searching them.
    Look,
    Edit,
    Command,
    Web,
    /// A subagent: always a step of its own.
    Agent,
    Other,
}

/// One tool call, or one a subagent made.
#[derive(Clone, Copy, Debug)]
pub struct Call<'a> {
    /// Its item in the chat, or its place among a subagent's steps.
    pub at: usize,
    pub id: &'a str,
    pub name: &'a str,
    pub summary: &'a str,
    pub state: ToolState,
    pub output: &'a str,
    pub diffs: &'a [FileDiff],
    pub steps: &'a [ToolStep],
    /// The person didn't allow it. It then neither failed nor changed anything, whatever the agent says.
    pub refused: bool,
    /// Refused only because the turn ended before there was an answer.
    pub unanswered: bool,
}

impl<'a> Call<'a> {
    pub fn of(at: usize, item: &'a Item) -> Option<Self> {
        let Item::Tool { id, name, summary, state, output, diffs, steps } = item else { return None };
        Some(Call { at, id, name, summary, state: *state, output, diffs, steps, refused: false, unanswered: false })
    }

    pub fn failed(&self) -> bool {
        self.state == ToolState::Failed && !self.refused
    }

    /// The lines it added and removed.
    pub fn stats(&self) -> (usize, usize) {
        if self.refused {
            return (0, 0);
        }
        self.diffs.iter().map(FileDiff::stats).fold((0, 0), |a, b| (a.0 + b.0, a.1 + b.1))
    }

    pub fn kind(&self) -> Kind {
        if self.area().is_some() {
            return Kind::Other;
        }
        // A long turn asks this of every call on every frame.
        let any = |names: &[&str]| names.iter().any(|name| self.name.eq_ignore_ascii_case(name));
        if any(&["read", "view", "view image", "notebookread", "read_file", "grep", "glob", "search", "ls", "find"]) {
            Kind::Look
        } else if any(&["edit", "write", "multiedit", "notebookedit", "delete", "move", "apply_patch"]) {
            Kind::Edit
        } else if any(&["bash", "shell", "powershell"]) {
            Kind::Command
        } else if any(&["webfetch", "websearch", "web search", "fetch"]) {
            Kind::Web
        } else if any(&["task", "agent", "sub-agent"]) {
            Kind::Agent
        } else {
            Kind::Other
        }
    }

    /// What one of Molly's own tools worked on.
    pub fn area(&self) -> Option<Area> {
        ours::of(self).map(|o| o.area)
    }

    /// A script that hasn't said which tools it uses: OpenCode 2's `execute`, while its code is written
    /// or when it only worked something out.
    fn script(&self) -> bool {
        self.name == "Tool" && self.summary == "execute"
    }

    /// It gave an agent in a chat of its own a task, or asked after one.
    pub fn asks_agent(&self) -> bool {
        ours::of(self).is_some_and(|o| o.area == Area::Agents && o.what == "another agent")
    }

    /// Called by what it did, because its own name says nothing to a person.
    pub fn plain(&self) -> bool {
        self.area().is_some() || self.script()
    }

    /// The number of the chat it gave a task to or asked after, once it has its reply.
    pub fn asked_chat(&self) -> Option<usize> {
        if !self.asks_agent() || self.state != ToolState::Done {
            return None;
        }
        let (_, rest) = self.output.split_once("taskId")?;
        // Agents keep the reply as it came, or quoted once more.
        let rest = rest.trim_start_matches(['\\', '"', ':', ' ']);
        rest[..rest.find(|c: char| !c.is_ascii_digit()).unwrap_or(rest.len())].parse().ok()
    }

    /// It says only which tool it is (`bash`, `edit`), not yet what it works on.
    pub fn unnamed(&self) -> bool {
        let kind = self.kind();
        matches!(kind, Kind::Look | Kind::Edit | Kind::Command) && Call { name: self.summary, ..*self }.kind() == kind
    }

    /// The file it opened to read, whose text is then what it reported.
    pub fn reads(&self) -> Option<&'a str> {
        (self.kind() == Kind::Look && !self.searches()).then_some(self.summary)
    }

    /// Looking for something, in the files or on the web, rather than opening it.
    pub fn searches(&self) -> bool {
        ["grep", "glob", "search", "ls", "find", "websearch", "web search"]
            .iter()
            .any(|name| self.name.eq_ignore_ascii_case(name))
    }
}

/// One step of a trail, in the order it happened.
#[derive(Clone, Debug)]
pub enum Step<'a> {
    Thought {
        at: usize,
        part: usize,
        thought: Rc<Thought>,
    },
    Calls {
        kind: Kind,
        calls: Vec<Call<'a>>,
    },
    Plan {
        at: usize,
        entries: &'a [PlanEntry],
    },
    /// The conversation was compacted, or a request was answered.
    Note {
        at: usize,
    },
    /// Something went wrong, or was stopped (`trouble.rs`). Last, it is how the turn ended.
    Trouble {
        at: usize,
    },
    /// What the agent said between its steps.
    Words {
        at: usize,
    },
}

/// A thought's own heading, or its first words, and the rest of it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Thought {
    pub title: String,
    /// What follows the title, as plain words.
    pub rest: String,
    /// The agent's own text, without the heading.
    pub body: String,
    /// The title is the agent's own heading, not the first words of `body`.
    pub headed: bool,
}

impl Thought {
    /// Whether opening it shows more than its title.
    pub fn opens(&self) -> bool {
        !self.rest.is_empty() || (!self.headed && self.title.ends_with('…'))
    }
}

/// How long a thought's title gets when it has no heading of its own.
const TITLE_CHARS: usize = 72;

fn heading(line: &str) -> Option<&str> {
    let line = line.trim();
    if let Some(inner) = line.strip_prefix("**").and_then(|l| l.strip_suffix("**")) {
        return (!inner.trim().is_empty() && !inner.contains("**")).then(|| inner.trim());
    }
    let inner = line.trim_start_matches('#');
    (1..=6)
        .contains(&(line.len() - inner.len()))
        .then(|| inner.strip_prefix(' '))
        .flatten()
        .map(str::trim)
        .filter(|l| !l.is_empty())
}

/// How much reasoning is kept as it was read, in bytes, before it's all let go.
const KEPT: usize = 4 << 20;

/// The thoughts in what an agent finished thinking, and how long all of those texts are.
type Read = (HashMap<u64, Rc<[Rc<Thought>]>>, usize);

thread_local! {
    static READ: RefCell<Read> = RefCell::default();
}

/// [`thoughts`] of reasoning that won't change any more, read once however often it's drawn.
fn past_thoughts(text: &str) -> Rc<[Rc<Thought>]> {
    let mut h = DefaultHasher::new();
    text.hash(&mut h);
    let key = h.finish();
    READ.with_borrow_mut(|(read, long)| {
        if let Some(hit) = read.get(&key) {
            return hit.clone();
        }
        if *long > KEPT {
            (*read, *long) = Default::default();
        }
        let made: Rc<[Rc<Thought>]> = thoughts(text).into_iter().map(Rc::new).collect();
        *long += text.len();
        read.insert(key, made.clone());
        made
    })
}

/// Splits reasoning at its own headings; without any it is one thought titled by its first words.
pub fn thoughts(text: &str) -> Vec<Thought> {
    let mut parts: Vec<(Option<&str>, String)> = vec![(None, String::new())];
    for line in text.lines() {
        if let Some(h) = heading(line) {
            parts.push((Some(h), String::new()));
        } else {
            let body = &mut parts.last_mut().expect("starts with one part").1;
            body.push_str(line);
            body.push('\n');
        }
    }
    parts
        .into_iter()
        .filter_map(|(head, body)| {
            let body = body.trim().to_owned();
            let words = plain(&body);
            if let Some(h) = head {
                return Some(Thought { title: plain_line(h), rest: words, body, headed: true });
            }
            let (title, rest) = first_words(&words);
            (!title.is_empty()).then_some(Thought { title, rest, body, headed: false })
        })
        .collect()
}

/// A short first sentence and what follows it, or the start of a long one.
fn first_words(text: &str) -> (String, String) {
    let end = text
        .char_indices()
        .find(|&(i, c)| matches!(c, '.' | '!' | '?') && text[i + 1..].starts_with(' '))
        .map_or(text.len(), |(i, _)| i + 1);
    let first = &text[..end];
    if first.chars().count() <= TITLE_CHARS {
        return (first.trim_end_matches(['.', ':']).to_owned(), text[end..].trim().to_owned());
    }
    let mut title = String::new();
    for word in first.split_whitespace() {
        if title.chars().count() + word.chars().count() >= TITLE_CHARS - 1 {
            break;
        }
        if !title.is_empty() {
            title.push(' ');
        }
        title.push_str(word);
    }
    // One endless word still needs a title.
    if title.is_empty() {
        title = first.chars().take(TITLE_CHARS - 1).collect();
    }
    title.push('…');
    (title, String::new())
}

/// Whether Molly put this line in the chat when the agent compacted the conversation.
pub fn is_compaction(item: &Item) -> bool {
    matches!(item, Item::Notice { text, error: false, action: None } if text.ends_with(" compacted the conversation to free up context."))
}

/// A request that no longer waits for an answer.
fn is_answered(item: &Item) -> bool {
    matches!(item, Item::Approval { state, .. } if *state != ApprovalState::Pending)
}

/// Whether the person let one step go ahead, and nothing more.
fn allowed_once(item: &Item) -> bool {
    let Item::Approval { tool, options, state: state @ ApprovalState::Allowed, choice, .. } = item else {
        return false;
    };
    crate::pages::choices::answered(tool, options, *state, choice.as_deref()) == crate::pages::choices::ALLOWED_ONCE
}

/// Part of a trail, rather than something to show on its own.
pub fn is_work(item: &Item) -> bool {
    matches!(item, Item::Thought { .. } | Item::Tool { .. } | Item::Plan { .. })
        || is_compaction(item)
        || is_answered(item)
        || crate::trouble::is(item)
}

/// What a request asked for, when the answer was no, or never came. Keeping on planning and
/// skipping a question refuse nothing.
fn refusal(item: &Item) -> Option<(&str, &str)> {
    let Item::Approval { tool, summary, state: ApprovalState::Denied | ApprovalState::Expired, .. } = item else {
        return None;
    };
    (!matches!(tool.as_str(), "ExitPlanMode" | "AskUserQuestion")).then_some((tool, summary))
}

/// The calls in `items[from..to]` the person didn't allow, each with the request that says so.
/// Agents report such a call as one that failed or stopped.
fn refusals(items: &[Item], from: usize, to: usize) -> Vec<(usize, usize)> {
    let mut out: Vec<(usize, usize)> = Vec::new();
    for (asked, item) in items.iter().enumerate().take(to).skip(from) {
        let Some((tool, summary)) = refusal(item) else { continue };
        let of = Call {
            at: asked,
            id: "",
            name: tool,
            summary,
            state: ToolState::Failed,
            output: "",
            diffs: &[],
            steps: &[],
            refused: true,
            unanswered: false,
        };
        let ours = matches!(tool, "Molly" | "Board" | "Browser");
        let could: Vec<Call<'_>> = (from..asked)
            .rev()
            .filter_map(|at| Call::of(at, &items[at]))
            .filter(|c| {
                matches!(c.state, ToolState::Failed | ToolState::Stopped) && !out.iter().any(|(at, _)| *at == c.at)
            })
            .filter(|c| if ours { c.area().is_some() } else { c.kind() == of.kind() })
            .collect();
        out.extend(could.iter().find(|c| c.summary == summary).or(could.first()).map(|c| (c.at, asked)));
    }
    out
}

fn unanswered(item: &Item) -> bool {
    matches!(item, Item::Approval { state: ApprovalState::Expired, .. })
}

/// Whether what ends `items` is something the person didn't allow, with nothing said about it since.
pub fn ends_refused(items: &[Item]) -> bool {
    let from = items.iter().rposition(|i| matches!(i, Item::User { .. })).map_or(0, |at| at + 1);
    match steps(items, from, items.len()).last() {
        Some(Step::Calls { calls, .. }) => calls.last().is_some_and(|c| c.refused && !c.unanswered),
        Some(Step::Note { at }) => refusal(&items[*at]).is_some() && !unanswered(&items[*at]),
        _ => false,
    }
}

/// `items[from..to]` as steps: adjacent thoughts join, and so do calls of one kind. A call that
/// wasn't allowed says so itself, and one that ran was allowed, so neither request is a step of its
/// own. An answer that lasts is.
pub fn steps(items: &[Item], from: usize, to: usize) -> Vec<Step<'_>> {
    let mut out: Vec<Step<'_>> = Vec::new();
    let refused = refusals(items, from, to);
    let ran = items[from..to].iter().any(|item| matches!(item, Item::Tool { .. }));
    for (at, item) in items.iter().enumerate().take(to).skip(from) {
        match item {
            Item::Thought { text } => {
                out.extend(past_thoughts(text).iter().enumerate().map(|(part, thought)| Step::Thought {
                    at,
                    part,
                    thought: thought.clone(),
                }));
            }
            Item::Tool { .. } => {
                let call = Call::of(at, item).expect("a tool item");
                let asked = refused.iter().find(|(call, _)| *call == at).map(|(_, asked)| *asked);
                push_call(
                    &mut out,
                    Call {
                        refused: asked.is_some(),
                        unanswered: asked.is_some_and(|asked| unanswered(&items[asked])),
                        ..call
                    },
                );
            }
            Item::Plan { entries } if !entries.is_empty() => out.push(Step::Plan { at, entries }),
            Item::Assistant { text } if !text.trim().is_empty() => out.push(Step::Words { at }),
            _ if refused.iter().any(|(_, asked)| *asked == at) => {}
            _ if ran && allowed_once(item) => {}
            _ if is_compaction(item) || is_answered(item) => out.push(Step::Note { at }),
            _ if crate::trouble::is(item) => out.push(Step::Trouble { at }),
            _ => {}
        }
    }
    out
}

/// A subagent's own calls, grouped the same way.
pub fn nested(calls: &[ToolStep]) -> Vec<Step<'_>> {
    let mut out = Vec::new();
    for (at, s) in calls.iter().enumerate() {
        push_call(
            &mut out,
            Call {
                at,
                id: &s.id,
                name: &s.name,
                summary: &s.summary,
                state: s.state,
                output: "",
                diffs: &[],
                steps: &[],
                refused: false,
                unanswered: false,
            },
        );
    }
    out
}

fn push_call<'a>(out: &mut Vec<Step<'a>>, call: Call<'a>) {
    let kind = call.kind();
    if let Some(Step::Calls { kind: last, calls }) = out.last_mut()
        && *last == kind
        && kind != Kind::Agent
        && calls[0].area() == call.area()
        && (calls[0].refused, calls[0].unanswered) == (call.refused, call.unanswered)
        && (kind != Kind::Other || call.area().is_some() || server(calls[0].name).0 == server(call.name).0)
    {
        calls.push(call);
    } else {
        out.push(Step::Calls { kind, calls: vec![call] });
    }
}

/// An outside tool's server and tool name (`docs · search_pages`, `mcp__docs__search_pages`).
fn server(name: &str) -> (String, Option<String>) {
    let words = |s: &str| s.replace('_', " ").trim().to_owned();
    if let Some((server, tool)) = name.strip_prefix("mcp__").and_then(|n| n.split_once("__")) {
        return (words(server), Some(words(tool)));
    }
    match name.split_once(" · ") {
        Some((server, tool)) => (server.trim().to_owned(), Some(words(tool))),
        None => (name.to_owned(), None),
    }
}

/// `summary` without the chat's folder in front.
pub fn trim_cwd<'a>(summary: &'a str, cwd: Option<&str>) -> &'a str {
    let Some(dir) = cwd.map(|d| d.trim_end_matches('/')).filter(|d| !d.is_empty()) else {
        return summary;
    };
    let clean = summary.trim_end_matches('/');
    if clean == dir {
        return std::path::Path::new(clean).file_name().and_then(|n| n.to_str()).unwrap_or(".");
    }
    summary.strip_prefix(dir).and_then(|rest| rest.strip_prefix('/')).unwrap_or(summary)
}

pub fn file_name(path: &str) -> &str {
    path.trim_end_matches('/').rsplit(['/', '\\']).next().filter(|n| !n.is_empty()).unwrap_or(path)
}

/// The files a call read or changed. One edit can report several, by its diffs or its summary.
pub(crate) fn files<'a>(call: &Call<'a>) -> Vec<&'a str> {
    if !call.diffs.is_empty() {
        return call.diffs.iter().map(|d| d.path.as_str()).collect();
    }
    if call.kind() == Kind::Edit {
        call.summary.split(", ").filter(|p| !p.is_empty()).collect()
    } else {
        vec![call.summary]
    }
}

fn distinct<'a>(of: impl Iterator<Item = &'a str>) -> Vec<&'a str> {
    let mut seen = Vec::new();
    for s in of {
        if !seen.contains(&s) {
            seen.push(s);
        }
    }
    seen
}

/// Everyday commands by what they are for.
fn known_command(words: &[&str]) -> Option<&'static str> {
    let (a, b) = (words.first().copied().unwrap_or(""), words.get(1).copied().unwrap_or(""));
    let script = if matches!(a, "npm" | "pnpm" | "yarn" | "bun") && b == "run" {
        words.get(2).copied().unwrap_or("")
    } else {
        ""
    };
    let runner = matches!(a, "npm" | "pnpm" | "yarn" | "bun");
    Some(match (a, b) {
        ("cargo", "test" | "nextest")
        | ("go" | "swift" | "make" | "deno", "test")
        | ("pytest" | "vitest" | "jest" | "rspec", _) => "the tests",
        _ if runner && (b == "test" || script == "test") => "the tests",
        ("cargo", "build" | "check")
        | ("go" | "swift", "build")
        | ("tsc" | "xcodebuild", _)
        | ("make", "" | "build" | "all") => "the build",
        _ if runner && (script == "build" || (b == "build" && a != "bun")) => "the build",
        ("cargo", "clippy") | ("eslint" | "swiftlint", _) | ("ruff", "check") => "the linter",
        _ if runner && (b == "lint" || script == "lint") => "the linter",
        ("cargo", "fmt") | ("prettier" | "rustfmt" | "gofmt", _) | ("ruff", "format") => "the formatter",
        _ if runner && (b == "format" || script == "format") => "the formatter",
        _ => return None,
    })
}

/// A command's own words, past what only sets the scene (`cd app && FOO=1 npm test`).
fn command_words(command: &str) -> Vec<&str> {
    let line = command.trim().lines().next().unwrap_or("");
    let mut part = line;
    while let Some((first, rest)) = part.split_once("&&") {
        if !first.trim_start().starts_with("cd ") {
            break;
        }
        part = rest;
    }
    let part = part.split(['|', ';', '&', '>']).next().unwrap_or(part);
    let mut words: Vec<&str> = part.split_whitespace().collect();
    while words.first().is_some_and(|w| {
        matches!(*w, "sudo" | "time" | "nice" | "env" | "npx" | "bunx")
            || (w.contains('=') && !w.starts_with(['-', '"', '\'']))
    }) {
        words.remove(0);
    }
    words
}

/// Whether a line runs more than one command, past what only sets the scene. One that's piped into
/// others is a single piece of work.
pub fn chained(command: &str) -> bool {
    let (mut quote, mut last, mut start, mut parts) = (None, ' ', 0, 0);
    let count = |part: &str| usize::from(!part.trim().is_empty() && !part.trim_start().starts_with("cd "));
    for (at, c) in command.trim().char_indices() {
        match (quote, c) {
            (Some(q), _) if c == q && last != '\\' => quote = None,
            (Some(_), _) => {}
            (None, '"' | '\'') if last != '\\' => quote = Some(c),
            // `2>&1` and `&>` are where the words go, not another command.
            (None, ';' | '\n' | '&')
                if last != '\\' && !(c == '&' && (last == '>' || command.trim()[at + 1..].starts_with('>'))) =>
            {
                parts += count(&command.trim()[start..at]);
                start = at + 1;
            }
            (None, '|') if last == '|' => {
                parts += count(&command.trim()[start..at - 1]);
                start = at + 1;
            }
            _ => {}
        }
        last = c;
    }
    parts + count(&command.trim()[start..]) > 1
}

/// A command as a chip can hold it: the program, and what it was asked to do.
pub fn short_command(command: &str) -> String {
    let words = command_words(command);
    let Some(program) = words.first() else { return command.trim().to_owned() };
    let program = file_name(program);
    match words
        .get(1)
        .filter(|w| w.chars().all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | ':' | '_')) && !w.starts_with('-'))
    {
        Some(verb) => format!("{program} {verb}"),
        None => program.to_owned(),
    }
}

/// A web page's site, as people say it: `docs.rs`.
pub fn host(url: &str) -> Option<&str> {
    let rest = url.strip_prefix("https://").or_else(|| url.strip_prefix("http://"))?;
    let host = rest.split(['/', '?', '#']).next().unwrap_or(rest);
    let host = host.rsplit('@').next().unwrap_or(host);
    Some(host.strip_prefix("www.").unwrap_or(host)).filter(|h| !h.is_empty())
}

/// A page the agent opened or found.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Site {
    pub host: String,
    pub url: String,
    /// The page's title, when the agent reported one.
    pub title: String,
}

/// The sites behind web calls, each once: pages opened first, then what a search listed.
pub fn sites(calls: &[Call<'_>]) -> Vec<Site> {
    let mut out: Vec<Site> = Vec::new();
    let mut add = |url: &str, title: &str| {
        let Some(h) = host(url) else { return };
        match out.iter_mut().find(|s| s.host == h) {
            // The search that led to a page knows its title.
            Some(s) if s.url == url && s.title.is_empty() => s.title = title.to_owned(),
            Some(_) => {}
            None => out.push(Site { host: h.to_owned(), url: url.to_owned(), title: title.to_owned() }),
        }
    };
    for c in calls.iter().filter(|c| !c.searches()) {
        add(c.summary.trim(), "");
    }
    for c in calls.iter().filter(|c| c.searches()) {
        for (title, url) in links(c.output) {
            add(&url, &title);
        }
    }
    out
}

/// The links a web search listed: Claude Code's `Links: [{"title", "url"}]`, else its Markdown links.
pub(crate) fn links(output: &str) -> Vec<(String, String)> {
    if let Some(at) = output.find("Links: [") {
        let json = &output[at + "Links: ".len()..];
        let list = serde_json::Deserializer::from_str(json).into_iter::<serde_json::Value>().next();
        if let Some(Ok(serde_json::Value::Array(list))) = list {
            return list
                .iter()
                .filter_map(|l| Some((l["title"].as_str().unwrap_or("").to_owned(), l["url"].as_str()?.to_owned())))
                .collect();
        }
    }
    use pulldown_cmark::{Event, Parser, Tag, TagEnd};
    let (mut found, mut open): (Vec<(String, String)>, Option<(String, String)>) = (Vec::new(), None);
    for event in Parser::new(output) {
        match event {
            Event::Start(Tag::Link { dest_url, .. }) => open = Some((String::new(), dest_url.to_string())),
            Event::Text(t) | Event::Code(t) => {
                if let Some((title, _)) = &mut open {
                    title.push_str(&t)
                }
            }
            Event::End(TagEnd::Link) => found.extend(open.take()),
            _ => {}
        }
    }
    found
}

/// A step in words: what it did, then what it did that to.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Title {
    pub verb: String,
    pub what: String,
}

impl Title {
    fn new(verb: impl Into<String>, what: impl Into<String>) -> Self {
        Title { verb: verb.into(), what: what.into() }
    }

    pub fn line(&self) -> String {
        if self.what.is_empty() { self.verb.clone() } else { format!("{} {}", self.verb, self.what) }
    }
}

fn times(n: usize) -> String {
    if n == 2 { "twice".into() } else { format!("{n} times") }
}

/// Names a step from its calls. `now` says it in the present, for the line that follows the work.
pub fn title(kind: Kind, calls: &[Call<'_>], now: bool, cwd: Option<&str>) -> Title {
    let Some(first) = calls.first() else { return Title::default() };
    // What wasn't allowed was never done, and neither was an edit that failed.
    let now = now || calls.iter().all(|c| c.refused || kind == Kind::Edit && c.failed());
    let say = |past: &str, present: &str| if now { present.to_owned() } else { past.to_owned() };
    let one = calls.len() == 1;
    match kind {
        Kind::Look => {
            let read = distinct(calls.iter().filter(|c| !c.searches()).map(|c| c.summary));
            let looked: Vec<&Call<'_>> = calls.iter().filter(|c| c.searches()).collect();
            let search = |verb: String| match looked.as_slice() {
                [only] if !only.summary.is_empty() => Title::new(format!("{verb} for"), trim_cwd(only.summary, cwd)),
                [_] => Title::new(format!("{verb} the files"), ""),
                more => Title::new(format!("{verb} {}", times(more.len())), ""),
            };
            match (read.as_slice(), looked.is_empty()) {
                ([], _) => search(say("Searched", "Searching")),
                ([file], true) => Title::new(say("Read", "Reading"), file_name(file)),
                (files, true) => Title::new(say("Read", "Reading"), format!("{} files", files.len())),
                (files, false) => {
                    let n = files.len();
                    let read = format!(
                        "{} {}",
                        say("Read", "Reading"),
                        if n == 1 { file_name(files[0]).to_owned() } else { format!("{n} files") }
                    );
                    Title::new(
                        format!(
                            "{read}, {} {}",
                            say("searched", "searching"),
                            if looked.len() == 1 { "once".into() } else { times(looked.len()) }
                        ),
                        "",
                    )
                }
            }
        }
        Kind::Edit => {
            let changed = distinct(calls.iter().flat_map(files));
            let verb = match first.name.to_ascii_lowercase().as_str() {
                "delete" if one => say("Deleted", "Deleting"),
                "move" if one => say("Moved", "Moving"),
                _ => say("Edited", "Editing"),
            };
            match changed.as_slice() {
                [] => Title::new(verb, "a file"),
                [file] => Title::new(verb, file_name(file)),
                files => Title::new(verb, format!("{} files", files.len())),
            }
        }
        Kind::Command => {
            let verb = say("Ran", "Running");
            let mut named = calls.iter().map(|c| known_command(&command_words(c.summary)));
            let same = named.next().flatten().filter(|n| named.all(|other| other == Some(*n)));
            match same {
                Some(n) if one => Title::new(format!("{verb} {n}"), ""),
                Some(n) => Title::new(format!("{verb} {n} {}", times(calls.len())), ""),
                None if one => Title::new(
                    verb,
                    if first.summary.is_empty() || chained(first.summary) {
                        "a command".to_owned()
                    } else {
                        short_command(first.summary)
                    },
                ),
                None => Title::new(verb, format!("{} commands", calls.len())),
            }
        }
        Kind::Web => {
            let looked = calls.iter().filter(|c| c.searches()).count();
            let pages = distinct(calls.iter().filter(|c| !c.searches()).map(|c| c.summary));
            let opened = match pages.as_slice() {
                [] => None,
                [page] => Some(host(page).unwrap_or("a page").to_owned()),
                pages => Some(format!("{} pages", pages.len())),
            };
            match (looked, opened) {
                (0, Some(what)) => Title::new(say("Read", "Reading"), what),
                (0 | 1, None) => Title::new(say("Searched the web", "Searching the web"), ""),
                (n, None) => Title::new(format!("{} the web {}", say("Searched", "Searching"), times(n)), ""),
                (_, Some(what)) => Title::new(
                    format!("{} the web, {} {what}", say("Searched", "Searching"), say("read", "reading")),
                    "",
                ),
            }
        }
        Kind::Agent => match plain_line(first.summary) {
            _ if !one => Title::new(say("Ran", "Running"), format!("{} subagents", calls.len())),
            line if line.is_empty() => Title::new(say("Ran", "Running"), "a subagent"),
            line => Title::new(line, ""),
        },
        Kind::Other if calls.iter().all(|c| c.area().is_some()) => {
            // What failed changed nothing: only the rest is said to be done.
            let mut told: Vec<_> =
                calls.iter().filter(|c| c.state != ToolState::Failed && !c.refused).filter_map(ours::of).collect();
            let failed = told.is_empty();
            if failed {
                told = calls.iter().filter_map(ours::of).collect();
            }
            let (verb, what) = ours::title(&told, now || failed, times);
            Title::new(verb, what)
        }
        Kind::Other if calls.iter().all(Call::script) => Title::new(say("Worked on it", "Working"), ""),
        Kind::Other => {
            let (from, tool) = server(first.name);
            match tool {
                Some(tool) if one => Title::new(format!("{} {from}", say("Used", "Using")), tool),
                Some(_) => Title::new(format!("{} {from} {}", say("Used", "Using"), times(calls.len())), ""),
                None if from == "Artifact" && one && !first.summary.is_empty() => {
                    Title::new(say("Published", "Publishing"), file_name(first.summary))
                }
                None if from == "Think" => Title::new(say("Thought", "Thinking"), ""),
                None if one => Title::new(
                    from.clone(),
                    if first.summary.eq_ignore_ascii_case(&from) { "" } else { trim_cwd(first.summary, cwd) },
                ),
                None if from == "Tool" => {
                    Title::new(format!("{} tools {}", say("Used", "Using"), times(calls.len())), "")
                }
                None if calls.iter().all(|c| c.name == first.name) => {
                    Title::new(format!("{} {from} {}", say("Used", "Using"), times(calls.len())), "")
                }
                None => Title::new(say("Used", "Using"), format!("{} tools", calls.len())),
            }
        }
    }
}

/// How a call reads as a chip or a row in its step: the file, pattern, command or tool.
pub fn call_label(call: &Call<'_>, cwd: Option<&str>) -> String {
    if let Some(o) = ours::of(call) {
        return format!("{} {}", o.did, o.what);
    }
    match call.kind() {
        Kind::Look if !call.searches() => file_name(call.summary).to_owned(),
        Kind::Edit => match files(call).as_slice() {
            [file] => file_name(file).to_owned(),
            files => format!("{} files", files.len()),
        },
        Kind::Command => short_command(call.summary),
        Kind::Web if !call.searches() => host(call.summary).unwrap_or(call.summary).to_owned(),
        Kind::Other if call.script() => "Worked on it".to_owned(),
        Kind::Other => server(call.name).1.unwrap_or_else(|| {
            if call.summary.is_empty() { call.name.to_owned() } else { trim_cwd(call.summary, cwd).to_owned() }
        }),
        _ => plain_line(trim_cwd(call.summary, cwd)),
    }
}

/// What the agent is doing now, from the call that started last. Several at once count together.
pub fn now(steps: &[Step<'_>], cwd: Option<&str>) -> Option<String> {
    let mut busy: Vec<Call<'_>> = Vec::new();
    for step in steps {
        if let Step::Calls { calls, .. } = step {
            // Until its file or command arrives, a call has only its own name to give.
            busy.extend(calls.iter().filter(|c| c.state == ToolState::Running && !c.unnamed()));
        }
    }
    let (kind, area) = busy.last().map(|c| (c.kind(), c.area()))?;
    busy.retain(|c| (c.kind(), c.area()) == (kind, area));
    // Their steps say which: this only says who is at work.
    if kind == Kind::Agent {
        return Some(if busy.len() == 1 {
            "Running a subagent".to_owned()
        } else {
            format!("Running {} subagents", busy.len())
        });
    }
    Some(title(kind, &busy, true, cwd).line())
}

/// What a stretch of work came to.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Outcome {
    /// Files changed, each once, with the lines added and removed over all of them.
    pub files: Vec<String>,
    pub added: usize,
    pub removed: usize,
    /// Failed calls. A subagent's failed step counts with the subagent.
    pub failed: usize,
    /// Every failed call was tried again and went through.
    pub recovered: bool,
    /// What the one failed call was, when there is one.
    pub failure: String,
    /// What the person didn't allow.
    pub refused: Vec<String>,
    /// What still waited for an answer when the turn ended.
    pub unanswered: Vec<(Kind, String)>,
    /// Steps done and in all, while the plan isn't finished.
    pub plan: Option<(usize, usize)>,
}

pub fn outcome(steps: &[Step<'_>], cwd: Option<&str>) -> Outcome {
    let mut out = Outcome { recovered: true, ..Outcome::default() };
    let calls: Vec<&Call<'_>> = steps
        .iter()
        .filter_map(|s| match s {
            Step::Calls { calls, .. } => Some(calls),
            _ => None,
        })
        .flatten()
        .collect();
    for (n, c) in calls.iter().enumerate() {
        if c.refused {
            if c.unanswered {
                out.unanswered.push((c.kind(), call_label(c, cwd)))
            } else {
                out.refused.push(call_label(c, cwd))
            }
            continue;
        }
        let (added, removed) = c.stats();
        out.added += added;
        out.removed += removed;
        for d in c.diffs {
            if !out.files.contains(&d.path) {
                out.files.push(d.path.clone());
            }
        }
        if c.failed() {
            out.recovered &= calls[n + 1..]
                .iter()
                .any(|later| later.state == ToolState::Done && (later.name, later.summary) == (c.name, c.summary));
            // It reads "Changing the board failed", and a script has no name to say it with.
            out.failure = match ours::of(c) {
                Some(o) => format!("{} {}", o.doing, o.what),
                None if c.script() => String::new(),
                None => call_label(c, cwd),
            };
            out.failed += 1;
        }
    }
    out.plan = steps
        .iter()
        .rev()
        .find_map(|s| match s {
            Step::Plan { entries, .. } => Some(progress(entries)),
            _ => None,
        })
        .filter(|(done, all)| done < all);
    out
}

/// A plan's finished steps and all of them.
pub fn progress(entries: &[PlanEntry]) -> (usize, usize) {
    (entries.iter().filter(|e| e.status == PlanStatus::Completed).count(), entries.len())
}

/// A stretch of work in a line: "Read 6 files, edited timeline.rs, ran the tests".
pub fn summary(steps: &[Step<'_>], cwd: Option<&str>) -> String {
    let mut kinds: Vec<((Kind, Option<Area>), Vec<Call<'_>>)> = Vec::new();
    let mut thought = None;
    for step in steps {
        match step {
            // What wasn't allowed is told apart from the work that was done.
            Step::Calls { calls, .. } if calls[0].refused => {}
            Step::Calls { kind, calls } => {
                let kind = (*kind, calls[0].area());
                match kinds.iter_mut().find(|(k, _)| *k == kind) {
                    Some((_, all)) => all.extend(calls),
                    None => kinds.push((kind, calls.clone())),
                }
            }
            Step::Thought { thought: t, .. } => thought = thought.or(Some(&t.title)),
            _ => {}
        }
    }
    if kinds.is_empty() {
        let noted = steps.iter().any(|s| matches!(s, Step::Plan { .. }));
        return thought.cloned().unwrap_or_else(|| if noted { "Made a plan" } else { "Worked" }.to_owned());
    }
    // A file it changed was read first: that goes without saying.
    let edited: Vec<_> = kinds
        .iter()
        .filter(|((kind, _), _)| *kind == Kind::Edit)
        .flat_map(|(_, calls)| calls)
        .flat_map(|c| c.diffs.iter().map(|d| d.path.as_str()).chain([c.summary]))
        .map(|path| crate::shown::resolve(path, cwd))
        .collect();
    if !edited.is_empty() {
        for ((kind, _), calls) in &mut kinds {
            if *kind == Kind::Look {
                calls.retain(|c| !edited.contains(&crate::shown::resolve(c.summary, cwd)));
            }
        }
        kinds.retain(|(_, calls)| !calls.is_empty());
    }
    let mut line = String::new();
    for ((kind, _), calls) in &kinds {
        // A subagent's own description names it well alone, but not in the middle of a list.
        let part = if *kind == Kind::Agent && kinds.len() > 1 {
            format!(
                "Ran {}",
                if calls.len() == 1 { "a subagent".to_owned() } else { format!("{} subagents", calls.len()) }
            )
        } else {
            title(*kind, calls, false, cwd).line()
        };
        if line.is_empty() {
            line = part;
        } else {
            line.push_str(", ");
            let mut chars = part.chars();
            line.extend(chars.next().map(|c| c.to_ascii_lowercase()));
            line.push_str(chars.as_str());
        }
    }
    line
}

/// How long something took: "13s", "2m 10s", "1h 5m".
pub fn took(secs: u32) -> String {
    match secs {
        0..60 => format!("{}s", secs.max(1)),
        60..3600 if secs.is_multiple_of(60) => format!("{}m", secs / 60),
        60..3600 => format!("{}m {}s", secs / 60, secs % 60),
        _ if secs % 3600 / 60 == 0 => format!("{}h", secs / 3600),
        _ => format!("{}h {}m", secs / 3600, secs % 3600 / 60),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn call(id: &str, name: &str, summary: &str, state: ToolState) -> Item {
        Item::Tool {
            id: id.into(),
            name: name.into(),
            summary: summary.into(),
            state,
            output: String::new(),
            diffs: Vec::new(),
            steps: Vec::new(),
        }
    }

    fn done(name: &str, summary: &str) -> Item {
        call(summary, name, summary, ToolState::Done)
    }

    fn edit(path: &str, added: usize) -> Item {
        let diff = FileDiff { path: path.into(), patch: "+line\n".repeat(added) };
        Item::Tool {
            id: path.into(),
            name: "Edit".into(),
            summary: path.into(),
            state: ToolState::Done,
            output: String::new(),
            diffs: vec![diff],
            steps: Vec::new(),
        }
    }

    fn titles(items: &[Item]) -> Vec<String> {
        steps(items, 0, items.len())
            .iter()
            .map(|s| match s {
                Step::Thought { thought, .. } => thought.title.clone(),
                Step::Calls { kind, calls } => title(*kind, calls, false, Some("/w")).line(),
                Step::Plan { .. } => "Plan".into(),
                Step::Note { .. } => "Note".into(),
                Step::Trouble { .. } => "Trouble".into(),
                Step::Words { .. } => "Words".into(),
            })
            .collect()
    }

    #[test]
    fn a_chain_is_more_than_one_command() {
        for one in [
            "",
            "ls",
            "cd app && ls -a",
            "cat a | grep b",
            "echo 'a && b; c'",
            "make 2>&1",
            "make &> log",
            "find . -exec rm {} \\;",
        ] {
            assert!(!chained(one), "{one}");
        }
        for many in ["rm -rf dist && ls", "cd app && rm a; ls", "a || b", "a\nb"] {
            assert!(chained(many), "{many}");
        }
    }

    #[test]
    fn calls_of_one_kind_in_a_row_are_one_step() {
        let items = [
            done("Read", "/w/src/a.rs"),
            done("Read", "/w/src/b.rs"),
            done("Read", "/w/src/a.rs"),
            done("Grep", "fetch"),
            done("Edit", "/w/src/a.rs"),
            done("Bash", "cargo test -p net"),
            done("Read", "/w/src/c.rs"),
            Item::Assistant { text: "Now the callers.".into() },
            done("Read", "/w/src/d.rs"),
        ];
        assert_eq!(
            titles(&items),
            ["Read 2 files, searched once", "Edited a.rs", "Ran the tests", "Read c.rs", "Words", "Read d.rs"]
        );
        let all = steps(&items, 0, items.len());
        assert_eq!(summary(&all, Some("/w")), "Read 3 files, searched once, edited a.rs, ran the tests");
    }

    #[test]
    fn mollys_own_tools_say_what_they_did() {
        let opencode = |tool: &str| done("Tool", tool);
        assert_eq!(titles(&[opencode("molly_board_edit")]), ["Changed the board"]);
        assert_eq!(titles(&[done("mcp__molly__board_read", "")]), ["Read the board"]);
        assert_eq!(titles(&[done("molly · terminal_read", "")]), ["Read the terminal"]);
        // Reading the board and looking at it are how it's changed.
        let items = [
            opencode("molly_board_read"),
            opencode("molly_board_edit"),
            opencode("molly_board_look"),
            opencode("molly_board_edit"),
            opencode("molly_browser_navigate"),
            opencode("molly_browser_snapshot"),
            opencode("somewhere_else"),
        ];
        assert_eq!(titles(&items), ["Changed the board twice", "Used the browser twice", "Tool somewhere_else"]);
        let all = steps(&items, 0, items.len());
        assert_eq!(summary(&all, None), "Changed the board twice, used the browser twice, tool somewhere_else");
        let busy = call("b", "Tool", "molly_board_edit", ToolState::Running);
        assert_eq!(
            now(&steps(&[opencode("molly_board_read"), busy], 0, 2), None).as_deref(),
            Some("Changing the board")
        );
        // A change that failed changed nothing, and says so where the turn is summed up.
        let failed = call("f", "molly · board_edit", "execute", ToolState::Failed);
        let tried = [failed.clone(), done("molly · board_edit", "execute")];
        assert_eq!(titles(&tried), ["Changed the board"]);
        assert_eq!(titles(&tried[..1]), ["Changing the board"]);
        let sum = outcome(&steps(&tried, 0, 2), None);
        assert_eq!((sum.failed, sum.failure.as_str(), sum.recovered), (1, "Changing the board", true));
        assert!(!outcome(&steps(&[failed], 0, 1), None).recovered);
        // No tool goes by its code name, whatever is added.
        for tool in crate::browser_agent::tools().as_array().unwrap() {
            let name = format!("mcp__molly__{}", tool["name"].as_str().unwrap());
            assert!(
                Call::of(0, &done(&name, "")).unwrap().area().is_some(),
                "{name} has no plain words in trail/ours.rs"
            );
        }
    }

    #[test]
    fn a_script_without_known_tools_says_it_worked() {
        let script = |id: &str, state| call(id, "Tool", "execute", state);
        let items = [
            script("a", ToolState::Done),
            script("b", ToolState::Done),
            done("molly · board_read", "execute"),
            script("c", ToolState::Running),
        ];
        let all = steps(&items, 0, items.len());
        assert_eq!(titles(&items), ["Worked on it", "Read the board", "Worked on it"]);
        assert_eq!(summary(&all, None), "Worked on it, read the board");
        assert_eq!(now(&all, None).as_deref(), Some("Working"));
        assert_eq!(titles(&[script("a", ToolState::Done), done("Tool", "somewhere_else")]), ["Used tools twice"]);
        assert_eq!(outcome(&steps(&[script("a", ToolState::Failed)], 0, 1), None).failure, "");
    }

    #[test]
    fn what_was_not_allowed_is_told_apart_from_what_failed() {
        let asked = |tool: &str, summary: &str, state| Item::Approval {
            request_id: summary.into(),
            tool: tool.into(),
            summary: summary.into(),
            detail: String::new(),
            state,
            options: Vec::new(),
            diffs: Vec::new(),
            choice: None,
        };
        let refused = |mut item: Item| {
            if let Item::Tool { state, .. } = &mut item {
                *state = ToolState::Failed;
            }
            item
        };
        let items = [
            edit("/w/a.rs", 2),
            asked("Edit", "/w/a.rs", ApprovalState::Allowed),
            refused(edit("/w/b.rs", 5)),
            asked("Edit", "/w/b.rs", ApprovalState::Denied),
            call("t", "Bash", "cargo test", ToolState::Failed),
        ];
        assert_eq!(
            titles(&items),
            ["Edited a.rs", "Editing b.rs", "Ran the tests"],
            "a no is told by the step it was about"
        );
        let steps = steps(&items, 0, items.len());
        let sum = outcome(&steps, None);
        assert_eq!(
            (sum.files.as_slice(), sum.added, sum.refused.as_slice()),
            (&["/w/a.rs".to_owned()][..], 2, &["b.rs".to_owned()][..])
        );
        assert_eq!((sum.failed, sum.failure.as_str()), (1, "cargo test"));
        assert_eq!(summary(&steps, None), "Edited a.rs, ran the tests");

        // One the turn ended on before there was an answer changed nothing either, but nobody said no.
        let mut waiting = edit("/w/c.rs", 4);
        if let Item::Tool { state, .. } = &mut waiting {
            *state = ToolState::Stopped;
        }
        let waiting = [waiting, asked("Edit", "/w/c.rs", ApprovalState::Expired)];
        assert_eq!(titles(&waiting), ["Editing c.rs"]);
        let sum = outcome(&super::steps(&waiting, 0, 2), None);
        assert_eq!(
            (sum.added, sum.unanswered.as_slice(), sum.refused.len()),
            (0, &[(Kind::Edit, "c.rs".to_owned())][..], 0)
        );
        assert!(!ends_refused(&waiting));

        assert!(!ends_refused(&items), "it went on after the no");
        assert!(ends_refused(&items[..4]) && !ends_refused(&items[..2]));
        // The agent asked before it began, or never began.
        assert!(ends_refused(&[asked("Bash", "rm -r old", ApprovalState::Denied)]));
        assert!(!ends_refused(&[asked("ExitPlanMode", "", ApprovalState::Denied)]), "planning goes on");
        assert!(!ends_refused(&[
            asked("Bash", "ls", ApprovalState::Denied),
            Item::Assistant { text: "All right.".into() }
        ]));
    }

    #[test]
    fn a_subagent_is_always_a_step_of_its_own() {
        let items = [
            done("Task", "Search the net crate"),
            done("Task", "Search the app crate"),
            done("docs · search_pages", ""),
            done("tickets · find", ""),
        ];
        assert_eq!(
            titles(&items),
            ["Search the net crate", "Search the app crate", "Used docs search pages", "Used tickets find"]
        );
        assert_eq!(summary(&steps(&items, 0, 2), None), "Ran 2 subagents".to_owned());
    }

    #[test]
    fn commands_are_named_only_when_their_purpose_is_known() {
        let one = |c: &str| title(Kind::Command, &[Call::of(0, &done("Bash", c)).unwrap()], false, None).line();
        assert_eq!(one("cd app && CI=1 pnpm run test --watch=false"), "Ran the tests");
        assert_eq!(one("cargo build --release | tail -3"), "Ran the build");
        assert_eq!(one("cargo clippy"), "Ran the linter");
        assert_eq!(one("git status --short"), "Ran git status");
        assert_eq!(one("/usr/local/bin/deploy --now"), "Ran deploy");
        assert_eq!(one(""), "Ran a command");
        assert_eq!(
            titles(&[done("Bash", "cargo test -p a"), done("Bash", "cargo test -p b")]),
            ["Ran the tests twice"]
        );
        assert_eq!(titles(&[done("Bash", "cargo test"), done("Bash", "git diff")]), ["Ran 2 commands"]);
    }

    #[test]
    fn the_line_says_what_runs_now() {
        let running = |name: &str, summary: &str| call(summary, name, summary, ToolState::Running);
        let line = |items: &[Item]| now(&steps(items, 0, items.len()), None);
        assert_eq!(line(&[done("Read", "a.rs")]), None);
        assert_eq!(line(&[done("Read", "a.rs"), running("Read", "src/b.rs")]).as_deref(), Some("Reading b.rs"));
        assert_eq!(line(&[running("Read", "a.rs"), running("Read", "b.rs")]).as_deref(), Some("Reading 2 files"));
        assert_eq!(line(&[running("WebSearch", "backoff")]).as_deref(), Some("Searching the web"));
        assert_eq!(line(&[running("WebFetch", "https://www.docs.rs/tokio")]).as_deref(), Some("Reading docs.rs"));
        assert_eq!(line(&[running("Bash", "cargo test")]).as_deref(), Some("Running the tests"));
        assert_eq!(
            line(&[running("Bash", "rm -rf dist && npm run build && rsync -a dist/ web:/srv")]).as_deref(),
            Some("Running a command")
        );
        assert_eq!(line(&[running("Task", "One"), running("Task", "Two")]).as_deref(), Some("Running 2 subagents"));
        // A tool's own name says nothing yet.
        for (name, summary) in [("Shell", "bash"), ("Edit", "write"), ("Read", "read")] {
            assert_eq!(line(&[running(name, summary)]), None, "{name} {summary}");
        }
    }

    #[test]
    fn thought_titles_are_the_agents_own_words() {
        let found =
            thoughts("**Checking the `retry` path**\n\nThe helper calls `get` once.\n\n## Next\nRead the callers.");
        assert_eq!(
            found.iter().map(|t| (t.title.as_str(), t.rest.as_str())).collect::<Vec<_>>(),
            [("Checking the retry path", "The helper calls get once."), ("Next", "Read the callers.")]
        );
        assert!(found.iter().all(|t| t.headed));

        let [plain] = &thoughts("I should look first. Then change it.")[..] else { panic!("one thought") };
        assert_eq!(
            (plain.title.as_str(), plain.rest.as_str(), plain.headed),
            ("I should look first", "Then change it.", false)
        );

        let long = "word ".repeat(60);
        let [cut] = &thoughts(&long)[..] else { panic!("one thought") };
        assert!(cut.title.ends_with('…') && cut.title.chars().count() <= TITLE_CHARS && cut.opens(), "{cut:?}");
        assert!(thoughts(" \n ").is_empty());
    }

    #[test]
    fn the_outcome_counts_files_once_and_forgives_a_step_that_went_through() {
        let broken = call("t1", "Bash", "cargo test", ToolState::Failed);
        let items = [edit("a.rs", 2), edit("a.rs", 1), edit("b.rs", 4), broken.clone()];
        let sum = outcome(&steps(&items, 0, items.len()), None);
        assert_eq!((sum.files.len(), sum.added, sum.removed), (2, 7, 0));
        assert_eq!((sum.failed, sum.failure.as_str(), sum.recovered), (1, "cargo test", false));

        let again = [broken, edit("a.rs", 1), call("t2", "Bash", "cargo test", ToolState::Done)];
        let sum = outcome(&steps(&again, 0, again.len()), None);
        assert!(sum.failed == 1 && sum.recovered, "still told, but no longer a problem");
    }

    #[test]
    fn a_plan_shows_its_progress_until_it_is_done() {
        let entry = |status| PlanEntry { content: "Step".into(), status };
        let plan = |entries| [Item::Plan { entries }];
        let open = plan(vec![entry(PlanStatus::Completed), entry(PlanStatus::InProgress), entry(PlanStatus::Pending)]);
        assert_eq!(outcome(&steps(&open, 0, 1), None).plan, Some((1, 3)));
        let done = plan(vec![entry(PlanStatus::Completed)]);
        assert_eq!(outcome(&steps(&done, 0, 1), None).plan, None);
    }

    #[test]
    fn sites_come_from_pages_and_search_results_once_each() {
        let search = Item::Tool {
            id: "s".into(), name: "WebSearch".into(), summary: "backoff".into(), state: ToolState::Done, diffs: Vec::new(), steps: Vec::new(),
            output: r#"Web search results. Links: [{"title":"Backoff","url":"https://aws.amazon.com/a"},{"title":"Tokio","url":"https://docs.rs/tokio"}] More."#.into(),
        };
        let page = done("WebFetch", "https://aws.amazon.com/a");
        let calls = [Call::of(0, &search).unwrap(), Call::of(1, &page).unwrap()];
        let found = sites(&calls);
        assert_eq!(
            found.iter().map(|s| (s.host.as_str(), s.title.as_str())).collect::<Vec<_>>(),
            [("aws.amazon.com", "Backoff"), ("docs.rs", "Tokio")]
        );
        assert_eq!(host("file:///etc/hosts"), None);
        assert_eq!(
            links("See [the **docs**](https://docs.rs/x)."),
            [("the docs".to_owned(), "https://docs.rs/x".to_owned())]
        );
    }

    #[test]
    fn a_step_that_was_allowed_is_said_once() {
        let asked = |choice: &str| Item::Approval {
            request_id: "a".into(),
            tool: "Edit".into(),
            summary: "a.rs".into(),
            detail: String::new(),
            diffs: Vec::new(),
            state: ApprovalState::Allowed,
            choice: Some(choice.into()),
            options: vec![
                crate::thread::ApprovalOption {
                    id: "1".into(),
                    label: "Allow once".into(),
                    kind: crate::thread::OptionKind::AllowOnce,
                    rule: None,
                },
                crate::thread::ApprovalOption {
                    id: "2".into(),
                    label: "Always allow".into(),
                    kind: crate::thread::OptionKind::AllowAlways,
                    rule: None,
                },
            ],
        };
        let ran = |id: &str| Item::Tool {
            id: id.into(),
            name: "Edit".into(),
            summary: format!("{id}.rs"),
            state: ToolState::Done,
            output: String::new(),
            diffs: Vec::new(),
            steps: Vec::new(),
        };
        let items = [asked("Allow once"), ran("a"), asked("Allow once"), ran("b")];
        assert!(
            matches!(steps(&items, 0, 4).as_slice(), [Step::Calls { calls, .. }] if calls.len() == 2),
            "the two edits are one step"
        );
        assert!(
            matches!(steps(&items, 0, 1).as_slice(), [Step::Note { .. }]),
            "with no step to say it, the answer does"
        );
        let items = [asked("Always allow"), ran("a")];
        assert!(
            matches!(steps(&items, 0, 2).as_slice(), [Step::Note { at: 0 }, Step::Calls { .. }]),
            "an answer that lasts stays in sight"
        );
    }

    #[test]
    fn time_reads_short() {
        assert_eq!([0, 13, 60, 130, 3600, 3900].map(took), ["1s", "13s", "1m", "2m 10s", "1h", "1h 5m"]);
    }

    #[test]
    fn a_task_names_the_chat_it_went_to() {
        let mut item = done("mcp__molly__delegate_task", "");
        let mut chat = |reply: &str| {
            if let Item::Tool { output, .. } = &mut item {
                *output = reply.into();
            }
            Call::of(0, &item).unwrap().asked_chat()
        };
        assert_eq!(chat(r#"{"taskId":12,"status":"accepted"}"#), Some(12));
        assert_eq!(chat("{\n  \"taskId\": 7\n}"), Some(7));
        assert_eq!(chat(r#"[{"text":"{\"taskId\":3}"}]"#), Some(3));
        assert_eq!(chat("The task was not accepted."), None);
    }
}
