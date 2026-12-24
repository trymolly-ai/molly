//! Fixture chats that show an agent's work in every state (`--scene trail-…`); never default
//! state. `trail-play` replays a whole turn against the clock, for films of how it moves.

use std::cell::Cell;
use std::time::Duration;

use rune::{Tx, WakeKey};

use crate::state::Molly;
use crate::thread::{
    ApprovalOption, ApprovalState, FileDiff, Item, OptionKind, PlanEntry, PlanStatus, ShownKind, Thread, ThreadStatus,
    ToolState, ToolStep,
};

fn user(text: &str) -> Item {
    Item::User { text: text.into(), attachments: Vec::new(), context: Vec::new(), checkpoint: None }
}

fn says(text: &str) -> Item {
    Item::Assistant { text: text.into() }
}

fn thought(text: &str) -> Item {
    Item::Thought { text: text.into() }
}

fn tool(id: &str, name: &str, summary: &str, state: ToolState, output: &str) -> Item {
    Item::Tool {
        id: id.into(),
        name: name.into(),
        summary: summary.into(),
        state,
        output: output.into(),
        diffs: Vec::new(),
        steps: Vec::new(),
    }
}

fn done(id: &str, name: &str, summary: &str) -> Item {
    tool(id, name, summary, ToolState::Done, "")
}

fn edit(id: &str, path: &str, added: usize, removed: usize) -> Item {
    let mut patch = String::from(" fn retry(times: u32) {\n");
    for n in 0..removed {
        patch.push_str(&format!("-    let old_{n} = get(url)?;\n"));
    }
    for n in 0..added {
        patch.push_str(&format!("+    let new_{n} = retry(3, || get(url))?;\n"));
    }
    patch.push_str(" }");
    Item::Tool {
        id: id.into(),
        name: "Edit".into(),
        summary: path.into(),
        state: ToolState::Done,
        output: String::new(),
        diffs: vec![FileDiff { path: path.into(), patch }],
        steps: Vec::new(),
    }
}

fn step(id: &str, name: &str, summary: &str, state: ToolState) -> ToolStep {
    ToolStep { id: id.into(), name: name.into(), summary: summary.into(), state }
}

fn agent(id: &str, summary: &str, state: ToolState, output: &str, steps: Vec<ToolStep>) -> Item {
    Item::Tool {
        id: id.into(),
        name: "Task".into(),
        summary: summary.into(),
        state,
        output: output.into(),
        diffs: Vec::new(),
        steps,
    }
}

fn plan(done: usize, now: bool, entries: &[&str]) -> Item {
    Item::Plan {
        entries: entries
            .iter()
            .enumerate()
            .map(|(i, e)| PlanEntry {
                content: (*e).into(),
                status: if i < done {
                    PlanStatus::Completed
                } else if i == done && now {
                    PlanStatus::InProgress
                } else {
                    PlanStatus::Pending
                },
            })
            .collect(),
    }
}

const PLAN: [&str; 7] = [
    "Read the fetch helper and its callers",
    "Add a retry with backoff",
    "Cover it with tests",
    "Run the net tests",
    "Update the callers that already retry",
    "Write the changelog entry",
    "Check the docs still match",
];

/// What Claude Code's web search reports: the links it read, then its own summary.
const SEARCH: &str = r#"Web search results for query: "rust exponential backoff jitter"

Links: [{"title":"Exponential Backoff And Jitter","url":"https://aws.amazon.com/blogs/architecture/exponential-backoff-and-jitter/"},{"title":"backoff - crates.io","url":"https://crates.io/crates/backoff"},{"title":"tokio-retry - docs.rs","url":"https://docs.rs/tokio-retry/latest/tokio_retry/"},{"title":"Retry pattern - Azure Architecture Center","url":"https://learn.microsoft.com/en-us/azure/architecture/patterns/retry"}]

Full jitter spreads the retries best."#;

fn open(s: &mut Molly, chat: Thread) {
    s.next_thread_id = chat.id + 1;
    s.active_thread = Some(chat.id);
    s.threads.push(chat);
}

pub(crate) fn chat(title: &str, provider: &str) -> Thread {
    let mut t = Thread::new(1, title.into(), None);
    t.provider = provider.into();
    t.cwd = Some("/Projects/net".into());
    t
}

fn working(t: &mut Thread, secs: i64) {
    t.status = ThreadStatus::Working;
    t.turn_since = Some(crate::clock::now() - secs);
}

/// Three quick turns: only an answer, only thinking before one, and an agent without reasoning.
pub(crate) fn short(s: &mut Molly) {
    let mut t = chat("What the fetch helper returns", "claude");
    t.push(user("What does `fetch_json` return?"));
    t.push(says("A `Result<Value>`: the parsed body, or the first error from the request or the parser."));
    t.push(user("Does it retry?"));
    t.push(thought("**Checking the retry path**\n\nThe helper calls `get` once and passes any error straight up, so nothing retries. The caller in `pull.rs` loops, but only on timeouts."));
    t.push(says("No. It makes one request and passes the error up. `pull.rs` retries timeouts itself."));
    t.push(user("Where is it called?"));
    t.push(done("g", "Grep", "fetch_json"));
    t.push(done("r1", "Read", "src/sync/pull.rs"));
    t.push(done("r2", "Read", "src/net/client.rs"));
    t.push(says("In two places: `src/sync/pull.rs` and `src/net/client.rs`."));
    open(s, t);
}

/// Messages with code in them: a name in a sentence, and a block.
pub(crate) fn own_code(s: &mut Molly) {
    let mut t = chat("Why the total is wrong", "claude");
    t.push(user("What does `fetch_json` return when `retry` is **off**?"));
    t.push(says("The first error it meets."));
    t.push(user("This rounds down on every line:\n\n```rust\nfn total(lines: &[Line]) -> u64 {\n    // Cents, one line at a time.\n    lines.iter().map(|l| l.price * l.count / 100).sum()\n}\n```\n\nCan `total` round once, at the end?"));
    t.push(says("Yes. Add the lines up in cents and divide the sum."));
    open(s, t);
}

/// An answer with a to-do list: to do, being done and done, next to plain bullets.
pub(crate) fn to_do(s: &mut Molly) {
    let mut t = chat("What's left for the release", "claude");
    t.push(user("What's left before the release?"));
    t.push(says("Two things, and one that's under way:\n\n- [x] Name the plants\n- [~] Write the care guide\n- [ ] Fill in the other ten months\n  - [ ] January and February\n- [ ] Ask Maya about the pictures\n\nOnce those are in:\n\n- Tag the release\n- Tell the shop"));
    open(s, t);
}

/// Molly's own tools, as OpenCode reports them.
pub(crate) fn own_tools(s: &mut Molly) {
    let mut t = chat("Plan my week on the board", "opencode");
    t.push(user("Plan my week on the board"));
    for (n, tool) in [
        "board_read",
        "board_edit",
        "board_look",
        "board_edit",
        "browser_navigate",
        "browser_snapshot",
        "terminal_read",
    ]
    .iter()
    .enumerate()
    {
        t.push(done(&format!("o{n}"), "Tool", &format!("molly_{tool}")));
    }
    t.push(says("Your week is on the board: three days and the market."));
    s.expanded_tools.insert("1:run:1".into());
    open(s, t);
}

/// What an agent put in front of the person: a folder, a file and a link, and a clip in its answer.
pub(crate) fn shown(s: &mut Molly) {
    let mut t = chat("The street party's flyer", "claude");
    t.push(user("Where did you put the flyer?"));
    for (what, target, name, detail) in [
        (ShownKind::Folder, "/w/party", "party", "4 items"),
        (ShownKind::File, "/w/party/flyer.pdf", "flyer.pdf", "PDF · 240 KB"),
        (
            ShownKind::Link,
            "https://example.com/street-parties",
            "How to close a street for a day, and who to ask",
            "example.com",
        ),
    ] {
        t.push(Item::Shown {
            what,
            target: target.into(),
            name: name.into(),
            caption: String::new(),
            detail: detail.into(),
            size: None,
        });
    }
    t.push(says("It's in the party folder, with the council's page on closing the street.\n\n[The band, last year](https://example.com/band.mp3)"));
    open(s, t);
}

/// Pages an agent made: one it wrote whole and one it published.
pub(crate) fn pages(s: &mut Molly) {
    let mut t = chat("A page for the tide table", "claude");
    t.push(user("Make a page for the tide table."));
    let page = "+<!doctype html>\n+<title>Tides</title>\n+<h1>The beach is yours until 2:40</h1>".to_owned();
    t.push(Item::Tool {
        id: "w".into(),
        name: "Write".into(),
        summary: "tides.html".into(),
        state: ToolState::Done,
        output: String::new(),
        diffs: vec![FileDiff { path: "tides.html".into(), patch: page }],
        steps: Vec::new(),
    });
    t.push(done("a", "Artifact", "tides.html"));
    t.push(says("The page is ready."));
    open(s, t);
}

/// A finished run of 60 steps with the agent's own notes between them.
pub(crate) fn long(s: &mut Molly) {
    let mut t = chat("Move the sync engine to async", "claude");
    t.push(user("Move the sync engine to async and keep the tests passing."));
    let notes = [
        "I'll map out the engine first.",
        "The transport is the piece to change first.",
        "Now the callers.",
        "The queue needs the same treatment.",
        "Tests next.",
        "One more pass over the docs.",
    ];
    for (n, note) in notes.iter().enumerate() {
        if n == 1 {
            t.push(plan(6, false, &PLAN[..6]));
        }
        t.push(thought(&format!(
            "**Looking at part {}**\n\nThe module holds a lock across the request, which would block the executor.",
            n + 1
        )));
        t.push(says(note));
        for k in 0..4 {
            t.push(done(
                &format!("r{n}{k}"),
                "Read",
                &format!("src/sync/{}.rs", ["pull", "push", "queue", "state"][k]),
            ));
        }
        t.push(done(&format!("g{n}"), "Grep", "block_on"));
        t.push(edit(
            &format!("e{n}"),
            &format!("src/sync/{}.rs", ["pull", "push", "queue", "state", "tests", "docs"][n]),
            6 + n * 3,
            2 + n,
        ));
        t.push(edit(&format!("f{n}"), "src/net/client.rs", 3, 1));
        t.push(tool(
            &format!("b{n}"),
            "Bash",
            "cargo check -p sync",
            ToolState::Done,
            "    Finished `dev` profile in 2.1s",
        ));
        t.push(tool(
            &format!("t{n}"),
            "Bash",
            "cargo test -p sync",
            ToolState::Done,
            "test result: ok. 84 passed; 0 failed",
        ));
        t.push(done(&format!("s{n}"), "Bash", "git status --short"));
    }
    t.push(says("The sync engine is async now. The transport, queue and state store no longer block, and all **84 tests** pass.\n\n- `pull.rs` and `push.rs` await their requests\n- The queue holds its lock only while it changes"));
    t.worked.insert(1, 742);
    open(s, t);
}

/// A finished turn with failures the agent did not get past.
pub(crate) fn failed(s: &mut Molly) {
    let mut t = chat("Check the release notes", "claude");
    t.push(user("Check the links in the release notes."));
    t.push(done("notes", "Read", "docs/release.md"));
    t.push(tool(
        "links",
        "Bash",
        "cargo run --bin check-links",
        ToolState::Failed,
        "**error**: docs/release.md:1: setup.md does not exist\n\n```\nexit code 1\n```",
    ));
    t.push(tool("search", "Grep", "setup.md", ToolState::Stopped, ""));
    t.push(says("The installation link points to a missing file, `setup.md`."));
    t.worked.insert(1, 8);
    open(s, t);
}

/// Several steps failed in one turn, and the turn itself ended with an error.
pub(crate) fn many_failed(s: &mut Molly) {
    let mut t = chat("Fix the flaky suite", "codex");
    t.push(user("Get the suite green."));
    for n in 0..5 {
        t.push(tool(
            &format!("c{n}"),
            "Shell",
            &format!("cargo test -p part-{n}"),
            if n % 2 == 0 { ToolState::Failed } else { ToolState::Done },
            "error[E0425]: cannot find value `delay` in this scope",
        ));
    }
    t.push(edit("e", "src/part.rs", 4, 2));
    t.push(tool("last", "Shell", "cargo test --workspace", ToolState::Failed, "3 tests failed"));
    t.push(Item::Notice {
        text: "Codex stopped unexpectedly (exit 1).".into(),
        error: true,
        action: Some(crate::thread::NoticeAction::SendAgain),
    });
    open(s, t);
}

/// Subagents: two finished, one still at work, over a plan.
pub(crate) fn agents(s: &mut Molly) {
    let mut t = chat("Find every caller of fetch_json", "claude");
    t.push(user("Use subagents to find every caller, then list them."));
    t.push(thought("**Splitting the search**\n\nEach crate can be searched on its own."));
    t.push(agent(
        "a1",
        "Search the net crate",
        ToolState::Done,
        "Two callers: `client.rs` and `probe.rs`.",
        vec![
            step("a11", "Grep", "fetch_json", ToolState::Done),
            step("a12", "Read", "src/net/client.rs", ToolState::Done),
            step("a13", "Read", "src/net/probe.rs", ToolState::Done),
        ],
    ));
    t.push(agent(
        "a2",
        "Search the sync crate",
        ToolState::Failed,
        "The search index was locked.",
        vec![step("a21", "Grep", "fetch_json", ToolState::Failed)],
    ));
    t.push(agent(
        "a3",
        "Search the app crate",
        ToolState::Running,
        "",
        vec![
            step("a31", "Grep", "fetch_json", ToolState::Done),
            step("a32", "Task", "Check the generated bindings", ToolState::Done),
            step("a33", "Read", "src/app/boot.rs", ToolState::Running),
        ],
    ));
    working(&mut t, 47);
    open(s, t);
}

/// A plan part way through, in a turn still going.
pub(crate) fn planned(s: &mut Molly) {
    let mut t = chat("Add a retry to the fetch helper", "claude");
    t.push(user("Add a retry with backoff to `fetch_json` and run the tests."));
    t.push(plan(2, true, &PLAN));
    t.push(done("r1", "Read", "src/net/fetch.rs"));
    t.push(done("r2", "Read", "src/net/client.rs"));
    t.push(edit("e1", "src/net/fetch.rs", 12, 3));
    t.push(tool("b1", "Bash", "cargo test -p net", ToolState::Running, ""));
    working(&mut t, 83);
    open(s, t);
}

/// The same turn finished, with its plan part done.
pub(crate) fn planned_done(s: &mut Molly) {
    let mut t = chat("Add a retry to the fetch helper", "claude");
    t.push(user("Add a retry with backoff to `fetch_json` and run the tests."));
    t.push(plan(3, false, &PLAN));
    t.push(done("r1", "Read", "src/net/fetch.rs"));
    t.push(done("r2", "Read", "src/net/client.rs"));
    t.push(edit("e1", "src/net/fetch.rs", 12, 3));
    t.push(tool("b1", "Bash", "cargo test -p net", ToolState::Done, "test result: ok. 31 passed"));
    t.push(says(
        "`fetch_json` now retries three times, waiting 200 ms and then twice as long each time. The net tests pass.",
    ));
    open(s, t);
}

/// Web searches and a page read, with an answer that names its sources.
pub(crate) fn web(s: &mut Molly) {
    let mut t = chat("How others back off", "claude");
    t.push(user("How do other projects space out their retries?"));
    t.push(thought("**Looking for the usual approach**\n\nMost write-ups compare plain exponential backoff with jitter. AWS measured both."));
    t.push(tool("w1", "WebSearch", "rust exponential backoff jitter", ToolState::Done, SEARCH));
    t.push(tool(
        "w2",
        "WebFetch",
        "https://aws.amazon.com/blogs/architecture/exponential-backoff-and-jitter/",
        ToolState::Done,
        "Full jitter finishes with the least work.",
    ));
    t.push(tool(
        "w3",
        "WebFetch",
        "https://docs.rs/tokio-retry/latest/tokio_retry/",
        ToolState::Done,
        "A retry strategy is an iterator of delays.",
    ));
    t.push(says("Most wait twice as long after each try and add a random part, so clients don't all return at once. [AWS](https://aws.amazon.com/blogs/architecture/exponential-backoff-and-jitter/) measured it and found that **full jitter** finishes with the least work. [tokio-retry](https://docs.rs/tokio-retry/latest/tokio_retry/) ships it."));
    t.worked.insert(1, 13);
    open(s, t);
}

/// An answer that links only one of the pages it read, with its list of sources open.
pub(crate) fn sources(s: &mut Molly) {
    web(s);
    if let Some(Item::Assistant { text }) = s.threads.last_mut().and_then(|t| t.items.last_mut()) {
        *text = text.replace(" [tokio-retry](https://docs.rs/tokio-retry/latest/tokio_retry/) ships it.", "");
    }
    s.expanded_tools.insert("sources-1-5".into());
}

/// A plan with agents at work on its step: two of the agent's own, and two chats it started.
pub(crate) fn team(s: &mut Molly) {
    let mut t = chat("Launch the pricing page", "claude");
    t.push(user("Get the pricing page ready to launch. Split up what you can."));
    t.push(plan(2, true, &TEAM));
    t.push(done("r1", "Read", "site/pricing.html"));
    t.push(edit("e1", "site/pricing.html", 41, 12));
    t.push(says("The page has its new prices. I'm having the rest checked side by side."));
    t.push(agent(
        "a1",
        "Compare the plan names with the docs",
        ToolState::Done,
        "They match.",
        vec![step("a11", "Grep", "Pro plan", ToolState::Done)],
    ));
    t.push(agent(
        "a2",
        "Check the page on a phone",
        ToolState::Running,
        "",
        vec![step("a21", "Read", "site/pricing.css", ToolState::Running)],
    ));
    working(&mut t, 134);
    let now = crate::clock::now();
    t.id = 1;
    s.threads.clear();
    open(s, t);
    for (id, provider, title, secs) in
        [(2, "codex", "Test the yearly switch", 48), (3, "opencode", "Translate the page to German", 31)]
    {
        let mut c = Thread::new(id, title.into(), None);
        c.provider = provider.into();
        c.delegated_from = Some(1);
        c.created_at = (now - secs) as u64;
        c.push(user(title));
        c.push(if id == 2 {
            tool("t", "Bash", "npm test", ToolState::Running, "")
        } else {
            tool("t", "Read", "site/de.json", ToolState::Running, "")
        });
        working(&mut c, secs);
        s.delegated.insert(id, Vec::new());
        s.threads.push(c);
    }
    s.next_thread_id = 4;
}

const TEAM: [&str; 5] = [
    "Read the old page and the new prices",
    "Update the prices",
    "Check the page from every side",
    "Write the release note",
    "Open a pull request",
];

/// The same with its strip open.
pub(crate) fn team_open(s: &mut Molly) {
    team(s);
    s.threads[0].panel = Some(crate::thread::RunPanel::Progress);
}

/// The harder spots, open: long names, agents that failed and agents that were stopped.
pub(crate) fn team_trouble(s: &mut Molly) {
    team_open(s);
    let long = "Check that every price, discount and yearly total on the page matches the finance team's spreadsheet";
    let t = &mut s.threads[0];
    t.push(agent(
        "a3",
        "Run the visual comparison",
        ToolState::Failed,
        "The browser didn't start.",
        vec![step("a31", "Bash", "npm run compare", ToolState::Failed)],
    ));
    t.push(agent(
        "a4",
        "Rewrite the comparison table",
        ToolState::Stopped,
        "",
        vec![step("a41", "Read", "site/table.html", ToolState::Done)],
    ));
    s.threads[1].title = long.into();
    for (id, title, why) in [
        (4, "Compare with last quarter's page", "Sign in to Codex first."),
        (5, "Draft the announcement", crate::delegation::STOPPED),
    ] {
        let mut c = Thread::new(id, title.into(), None);
        c.provider = "codex".into();
        c.delegated_from = Some(1);
        c.created_at = crate::clock::now() as u64;
        c.push(user(title));
        c.delegate_result = Some(Err(why.into()));
        s.threads.push(c);
    }
    s.next_thread_id = 6;
}

/// The same with one of the chats waiting for an answer.
pub(crate) fn team_asks(s: &mut Molly) {
    team(s);
    let c = &mut s.threads[1];
    c.push(Item::Approval {
        request_id: "r".into(),
        tool: "Bash".into(),
        summary: "npm test".into(),
        detail: "npm test".into(),
        state: ApprovalState::Pending,
        options: vec![
            ApprovalOption::new("allow", "", OptionKind::AllowOnce),
            ApprovalOption::new("deny", "", OptionKind::RejectOnce),
        ],
        diffs: Vec::new(),
        choice: None,
    });
    c.status = ThreadStatus::Waiting;
}

/// The same with a question.
pub(crate) fn team_question(s: &mut Molly) {
    team(s);
    let c = &mut s.threads[1];
    c.push(super::ask_scenes::form("q", vec![super::ask_scenes::queue(0)]));
    c.status = ThreadStatus::Waiting;
}

/// Agents at work without a plan.
pub(crate) fn team_only(s: &mut Molly) {
    team_open(s);
    s.threads[0].items.retain(|i| !matches!(i, Item::Plan { .. }));
}

/// The same as narrow as a pane gets, beside another chat at work.
pub(crate) fn team_split(s: &mut Molly) {
    team(s);
    let mut t = chat("Move the sync engine to async", "claude");
    t.id = 4;
    t.push(user("Move the sync engine to async."));
    t.push(plan(2, true, &PLAN));
    t.push(agent(
        "a",
        "Search the sync crate",
        ToolState::Running,
        "",
        vec![step("s", "Grep", "block_on", ToolState::Running)],
    ));
    working(&mut t, 41);
    s.threads.push(t);
    s.next_thread_id = 5;
    s.dock_chats(&[4, 2], crate::panes::Edge::Right);
}

/// The whole of it played against the clock: a plan, its steps, and agents that come and go.
pub(crate) fn team_play(s: &mut Molly) {
    let mut t = chat("Launch the pricing page", "claude");
    t.push(user("Get the pricing page ready to launch. Split up what you can."));
    working(&mut t, 1);
    open(s, t);
    PLAY.set(Some(Play::Team { at: 0 }));
}

/// A team's turn once everything came back, with the answer written or on its way.
fn team_back(s: &mut Molly, answered: bool) {
    team(s);
    for c in &mut s.threads[1..] {
        c.items.pop();
        c.push(says(if c.id == 2 {
            "The yearly switch works, and its tests pass."
        } else {
            "The German page is in `site/de.json`."
        }));
        c.status = ThreadStatus::Idle;
        c.delegate_result = Some(Ok(1));
    }
    s.delegated.clear();
    let t = &mut s.threads[0];
    t.items.retain(|i| !matches!(i, Item::Tool { id, .. } if id == "a2") && !matches!(i, Item::Plan { .. }));
    t.push(agent(
        "a2",
        "Check the page on a phone",
        ToolState::Done,
        "It fits, down to 320 points.",
        vec![
            step("a21", "Read", "site/pricing.css", ToolState::Done),
            step("a22", "Read", "site/pricing.html", ToolState::Done),
        ],
    ));
    for id in [2, 3] {
        t.push(tool(
            &format!("d{id}"),
            "mcp__molly__delegate_task",
            "",
            ToolState::Done,
            &format!(r#"{{"taskId":{id},"status":"accepted"}}"#),
        ));
    }
    t.push(done("r2", "Read", "docs/release.md"));
    for id in [2, 3] {
        t.push(tool(
            &format!("w{id}"),
            "mcp__molly__task_wait",
            "",
            ToolState::Done,
            &format!(r#"{{"taskId": {id},"text":"Done."}}"#),
        ));
    }
    t.push(plan(5, false, &TEAM));
    if answered {
        t.push(says("The pricing page is ready, and the pull request is open."));
        t.status = ThreadStatus::Idle;
        t.turn_since = None;
        t.worked.insert(1, 312);
    } else {
        t.streaming = "The pricing page is ready, and".into();
    }
}

pub(crate) fn team_done(s: &mut Molly) {
    team_back(s, true)
}
pub(crate) fn team_answers(s: &mut Molly) {
    team_back(s, false)
}

fn team_script() -> Vec<(f64, Beat)> {
    let sub = |id: &str, title: &str| {
        agent(
            id,
            title,
            ToolState::Running,
            "",
            vec![step(&format!("{id}1"), "Read", "site/pricing.css", ToolState::Running)],
        )
    };
    vec![
        (1.0, Beat::Plan(0)),
        (1.4, Beat::Start(tool("r1", "Read", "site/pricing.html", ToolState::Running, ""))),
        (2.6, Beat::Finish("r1", "")),
        (2.8, Beat::Plan(1)),
        (3.0, Beat::Start(edit("e1", "site/pricing.html", 41, 12))),
        (4.4, Beat::Plan(2)),
        (4.8, Beat::Start(sub("a1", "Compare the plan names with the docs"))),
        (5.3, Beat::Start(sub("a2", "Check the page on a phone"))),
        (5.8, Beat::Start(sub("a3", "Test the yearly switch"))),
        (7.6, Beat::Finish("a1", "They match.")),
        (8.6, Beat::Finish("a3", "It works.")),
        (9.6, Beat::Finish("a2", "It fits.")),
        (10.4, Beat::Plan(3)),
        (12.0, Beat::Plan(4)),
        (13.4, Beat::Plan(5)),
        (14.0, Beat::Say("The pricing page is ready, and the pull request is open.")),
        (14.6, Beat::End),
    ]
}

/// The same without a plan: one agent, a second that fails, words in between, and the answer.
pub(crate) fn helpers_play(s: &mut Molly) {
    team_play(s);
    PLAY.set(Some(Play::Helpers { at: 0 }));
}

fn helpers_script() -> Vec<(f64, Beat)> {
    let sub = |id: &str, title: &str| {
        agent(
            id,
            title,
            ToolState::Running,
            "",
            vec![
                step(&format!("{id}1"), "Read", "site/pricing.css", ToolState::Done),
                step(&format!("{id}2"), "Bash", "npm test", ToolState::Running),
            ],
        )
    };
    vec![
        (1.0, Beat::Start(sub("a1", "Check the page on a phone"))),
        (4.0, Beat::Start(sub("a2", "Test the yearly switch"))),
        (6.0, Beat::Fail("a2")),
        (7.0, Beat::Finish("a1", "It fits.")),
        (7.6, Beat::Start(tool("r1", "Read", "site/pricing.html", ToolState::Running, ""))),
        (8.6, Beat::Finish("r1", "")),
        (9.0, Beat::Say("It fits a phone. The yearly switch still shows the monthly price.")),
        (10.4, Beat::End),
    ]
}

/// Everything awkward at once: long paths and commands, Markdown in output, calls that never
/// finished, a stopped turn, a compaction and a request waiting for an answer.
pub(crate) fn edges(s: &mut Molly) {
    let mut t = chat("Rename the localization service", "codex");
    t.push(user("Rename the localization service everywhere."));
    let path = "packages/internationalization-accessibility-and-localization-services/src/generated/bindings/unicode/normalization-tables.generated.ts";
    t.push(done("p1", "Read", path));
    t.push(tool("p2", "Bash", &format!("rg --files-with-matches --hidden --glob '!node_modules' 'LocalizationService' packages apps tools | xargs sed -i '' -e 's/LocalizationService/LanguageService/g' && git diff --stat -- {path}"), ToolState::Done, "# Result\n\n- **12** files changed\n- `index.ts` left as is\n\n```diff\n+ LanguageService\n```"));
    t.push(tool("p3", "docs · search_pages", "", ToolState::Done, "[Guide](https://docs.example.com/guide)"));
    t.push(edit("p4", path, 214, 187));
    t.push(tool("p5", "Shell", "pnpm install", ToolState::Stopped, ""));
    t.push(Item::Notice { text: "Stopped".into(), error: false, action: None });
    t.push(user("Carry on, but skip the generated files."));
    t.push(Item::Notice {
        text: "Codex compacted the conversation to free up context.".into(),
        error: false,
        action: None,
    });
    t.push(thought("The generated files come from a template, so only the template should change and the rest follows from the next build without touching them by hand at all"));
    t.push(tool("q1", "Bash", "pnpm test --filter language-service", ToolState::Running, ""));
    t.push(Item::Approval {
        request_id: "r1".into(),
        tool: "Bash".into(),
        summary: "pnpm publish --filter language-service".into(),
        detail: "pnpm publish --filter language-service --no-git-checks".into(),
        state: ApprovalState::Pending,
        options: vec![
            ApprovalOption::new("allow", "", OptionKind::AllowOnce),
            ApprovalOption::new("allow_always", "", OptionKind::AllowAlways),
            ApprovalOption::new("deny", "", OptionKind::RejectOnce),
        ],
        diffs: Vec::new(),
        choice: None,
    });
    working(&mut t, 192);
    t.status = ThreadStatus::Waiting;
    open(s, t);
}

/// A turn under way: a thought still arriving after a few steps.
pub(crate) fn live(s: &mut Molly) {
    let mut t = chat("Add a retry to the fetch helper", "claude");
    t.push(user("Add a retry with backoff to `fetch_json` and run the tests."));
    t.push(thought(
        "**Reading the helper first**\n\nThe helper has no retry. A loop with a doubling delay keeps it small.",
    ));
    t.push(done("g1", "Grep", "fetch_json"));
    t.push(done("r1", "Read", "src/net/fetch.rs"));
    t.push(done("r2", "Read", "src/net/client.rs"));
    t.push(done("r3", "Read", "src/sync/pull.rs"));
    t.push(edit("e1", "src/net/fetch.rs", 12, 3));
    t.push(tool("b1", "Bash", "cargo test -p net", ToolState::Failed, "error[E0425]: cannot find value `delay`"));
    t.thinking = "**Fixing the missing delay**\n\nThe loop uses `delay` before it is set. Starting it at 200 ms and doubling it after each try".into();
    working(&mut t, 38);
    open(s, t);
}

/// The agent is waiting to try a request again.
pub(crate) fn retrying(s: &mut Molly) {
    live(s);
    s.threads[0].thinking.clear();
    s.threads[0].agent_status = Some("Claude Code is busy. Trying again".into());
}

/// A long run still going, its answer arriving: what each frame costs.
pub(crate) fn streaming(s: &mut Molly) {
    long(s);
    let t = &mut s.threads[0];
    t.items.pop();
    working(t, 412);
    PLAY.set(Some(Play::Words { from: 0.5, sent: 0 }));
}

/// A long stretch without a word from the agent: only the latest steps show, with the plan and
/// what failed before them.
pub(crate) fn busy(s: &mut Molly) {
    let mut t = chat("Move the sync engine to async", "claude");
    t.push(user("Move the sync engine to async and keep the tests passing."));
    t.push(plan(2, true, &PLAN[..4]));
    for n in 0..5 {
        let file = ["pull", "push", "queue", "state", "clock"][n];
        t.push(thought(&format!(
            "**Moving the {file} module**\n\nIt holds its lock across the request, so the lock has to go first."
        )));
        t.push(done(&format!("r{n}"), "Read", &format!("src/sync/{file}.rs")));
        t.push(edit(&format!("e{n}"), &format!("src/sync/{file}.rs"), 14 + n, 6));
        t.push(tool(
            &format!("b{n}"),
            "Bash",
            &format!("cargo test -p sync {file}"),
            if n == 1 { ToolState::Failed } else { ToolState::Done },
            "1 test failed",
        ));
    }
    t.push(tool("w", "Edit", "src/sync/engine.rs", ToolState::Running, ""));
    working(&mut t, 254);
    open(s, t);
}

/// Three chats side by side, each at work or just done, as narrow as a pane gets.
pub(crate) fn split(s: &mut Molly) {
    for (i, scene) in [busy, edges, failed].into_iter().enumerate() {
        scene(s);
        s.threads[i].id = i + 1;
    }
    s.next_thread_id = 4;
    s.active_thread = Some(1);
    s.dock_chats(&[2, 3], crate::panes::Edge::Right);
}

/// The same replay under a long history, whose rows are only built near the view.
pub(crate) fn play_long(s: &mut Molly) {
    play(s);
    let t = &mut s.threads[0];
    let tail = std::mem::take(&mut t.items);
    for n in 0..40 {
        t.push(user(&format!("What does part {n} do?")));
        t.push(done(&format!("h{n}"), "Read", &format!("src/part_{n}.rs")));
        t.push(says("It passes the request on and returns what it gets."));
    }
    for item in tail {
        t.push(item);
    }
}

/// A turn replayed from its first thought to its answer.
pub(crate) fn play(s: &mut Molly) {
    let mut t = chat("How others back off", "claude");
    t.push(user("What does the helper do now?"));
    t.push(says(
        "It makes one request and passes any error straight up, so a short network drop fails the whole sync.",
    ));
    t.push(user("How do other projects space out their retries? Add the usual one to `fetch_json`."));
    working(&mut t, 1);
    open(s, t);
    PLAY.set(Some(Play::Turn { at: 0 }));
}

/// The same turn from an agent that says what it found between its steps.
pub(crate) fn play_talk(s: &mut Molly) {
    play(s);
    PLAY.set(Some(Play::Talk { at: 0 }));
}

/// A turn cut off by a crash, and what it does once someone presses Continue.
pub(crate) fn trouble(s: &mut Molly) {
    let mut t = chat("Tidy the recipe cards", "claude");
    t.push(user("Tidy the recipe cards so they all read the same."));
    working(&mut t, 1);
    open(s, t);
    PLAY.set(Some(Play::Trouble { at: 0 }));
}

/// A turn whose connection drops and comes back. Nobody presses anything.
pub(crate) fn offline(s: &mut Molly) {
    trouble(s);
    PLAY.set(Some(Play::Offline { at: 0 }));
}

/// Waiting for the connection under half an answer too long to see past.
pub(crate) fn offline_long(s: &mut Molly) {
    trouble_long(s);
    lose(&mut s.threads[0]);
}

const OFFLINE: &str = "Cannot connect to API: read ECONNRESET";

/// The connection drops, and Molly waits for it.
fn lose(t: &mut Thread) {
    t.settle_turn();
    t.items.pop_if(|i| matches!(i, Item::Notice { .. }));
    t.connection_lost(OFFLINE, false, crate::clock::now());
    t.push(Item::Notice { text: OFFLINE.into(), error: true, action: Some(crate::thread::NoticeAction::SendAgain) });
    working(t, 0);
}

/// Cut off near the end of an answer too long to see past.
pub(crate) fn trouble_long(s: &mut Molly) {
    let mut t = chat("Tidy the recipe cards", "claude");
    t.push(user("Tidy the recipe cards so they all read the same."));
    t.push(done("r1", "Read", "cards/cakes.md"));
    t.push(edit("e1", "cards/cakes.md", 9, 7));
    t.push(says("The cakes are done. Every list starts with the flour, and the oven temperatures are in both units.\n\nFor the breads I kept your order and only changed the amounts, so the sourdough card still opens with the starter. The rye card had two baking times, and I kept the longer one because the shorter one leaves the middle wet.\n\nNext come the biscuits, where"));
    t.push(Item::Notice {
        text: "Claude Code stopped unexpectedly. Error: read EIO at TTY.onStreamRead (exit 1)".into(),
        error: true,
        action: Some(crate::thread::NoticeAction::SendAgain),
    });
    open(s, t);
}

fn trouble_script(offline: bool) -> Vec<(f64, Beat)> {
    let running = |id, name, summary| tool(id, name, summary, ToolState::Running, "");
    let mut beats = vec![
        (0.8, Beat::Start(running("r1", "Read", "cards/cakes.md"))),
        (1.5, Beat::Finish("r1", "")),
        (1.7, Beat::Start(edit("e1", "cards/cakes.md", 9, 7))),
    ];
    let mut say = |mut at: f64, words: &'static str| {
        for word in words.split_inclusive(' ') {
            beats.push((at, Beat::Say(word)));
            at += 0.045;
        }
    };
    say(2.4, "The cakes are done: every list starts with the flour, and the oven temperatures are in both units.");
    say(8.6, "The breads read the same way now, so all 24 cards match.");
    beats.extend([
        (4.0, Beat::Start(running("e2", "Edit", "cards/breads.md"))),
        (
            5.0,
            if offline {
                Beat::Lose
            } else {
                Beat::Cut("Claude Code stopped unexpectedly. Error: read EIO at TTY.onStreamRead (exit 1)")
            },
        ),
        (7.0, Beat::Again),
        (7.4, Beat::Start(running("e3", "Edit", "cards/breads.md"))),
        (8.3, Beat::Finish("e3", "")),
        (9.6, Beat::End),
    ]);
    beats.sort_by(|a, b| a.0.total_cmp(&b.0));
    beats
}

#[derive(Clone, Copy)]
enum Play {
    Trouble { at: usize },
    Offline { at: usize },
    Turn { at: usize },
    Talk { at: usize },
    Team { at: usize },
    Helpers { at: usize },
    Words { from: f64, sent: usize },
}

thread_local! {
    static PLAY: Cell<Option<Play>> = const { Cell::new(None) };
}

const WAKE: WakeKey = WakeKey::new(0x5c4e_d051);
const ANSWER: &str = "Most projects wait twice as long after each try and add a random part, so clients don't all come back at once. AWS measured it and found that **full jitter** finishes with the least work.\n\n`fetch_json` now does the same: three tries, starting at 200 ms. A dropped connection no longer fails the sync, and an error the server means to send still comes straight up.\n\n- The delay lives in `src/net/fetch.rs`\n- The net tests cover a failed first try";

/// The next moment of a replayed turn. Only fixture scenes start one, so this is a no-op in use.
pub(crate) fn tick(s: &mut Molly, t: f64, tx: &mut Tx) -> bool {
    let Some(play) = PLAY.get() else { return false };
    let Some(chat) = s.threads.first_mut() else { return false };
    match play {
        Play::Words { from, sent } => {
            let words: Vec<&str> = ANSWER.split_inclusive(' ').collect();
            let due = (((t - from).max(0.0) / 0.033) as usize).min(words.len() * 6);
            for n in sent..due {
                chat.streaming.push_str(words[n % words.len()]);
            }
            PLAY.set(Some(Play::Words { from, sent: due }));
            tx.wake_after_key(WAKE, Duration::from_millis(16));
            due > sent
        }
        Play::Turn { at }
        | Play::Talk { at }
        | Play::Team { at }
        | Play::Helpers { at }
        | Play::Trouble { at }
        | Play::Offline { at } => {
            let script = match play {
                Play::Trouble { .. } => trouble_script(false),
                Play::Offline { .. } => trouble_script(true),
                Play::Team { .. } => team_script(),
                Play::Helpers { .. } => helpers_script(),
                Play::Talk { .. } => talk_script(),
                _ => script(),
            };
            let mut next = at;
            while let Some((when, beat)) = script.get(next).filter(|(when, _)| *when <= t) {
                let _ = when;
                beat_on(chat, beat);
                next += 1;
            }
            PLAY.set((next < script.len()).then_some(match play {
                Play::Trouble { .. } => Play::Trouble { at: next },
                Play::Offline { .. } => Play::Offline { at: next },
                Play::Team { .. } => Play::Team { at: next },
                Play::Helpers { .. } => Play::Helpers { at: next },
                Play::Talk { .. } => Play::Talk { at: next },
                _ => Play::Turn { at: next },
            }));
            if let Some((when, _)) = script.get(next) {
                tx.wake_after_key(WAKE, Duration::from_secs_f64((when - t).max(0.001)));
            }
            next > at
        }
    }
}

enum Beat {
    Think(&'static str),
    Start(Item),
    Finish(&'static str, &'static str),
    Fail(&'static str),
    Say(&'static str),
    /// The team's plan, with this many steps done.
    Plan(usize),
    /// The agent went away in the middle of it.
    Cut(&'static str),
    /// The connection went away in the middle of it.
    Lose,
    /// It goes on: someone pressed Continue, or the connection is back.
    Again,
    End,
}

fn beat_on(t: &mut Thread, beat: &Beat) {
    match beat {
        Beat::Think(words) => t.thinking.push_str(words),
        Beat::Start(item) => {
            t.flush_streams();
            t.push(item.clone());
        }
        Beat::Finish(of, said) => {
            for item in &mut t.items {
                if let Item::Tool { id, state, output, .. } = item
                    && id == of
                {
                    *state = ToolState::Done;
                    *output = (*said).into();
                }
            }
            t.touch();
        }
        Beat::Fail(of) => {
            for item in &mut t.items {
                if let Item::Tool { id, state, .. } = item
                    && id == of
                {
                    *state = ToolState::Failed;
                }
            }
        }
        Beat::Say(words) => {
            if !t.thinking.is_empty() {
                t.flush_streams();
            }
            t.streaming.push_str(words);
        }
        Beat::Plan(done) => {
            let next = plan(*done, true, &TEAM);
            match t.items.iter_mut().find(|i| matches!(i, Item::Plan { .. })) {
                Some(item) => {
                    *item = next;
                    t.touch();
                }
                None => t.push(next),
            }
        }
        Beat::Cut(why) => {
            t.settle_turn();
            t.push(Item::Notice {
                text: (*why).into(),
                error: true,
                action: Some(crate::thread::NoticeAction::SendAgain),
            });
            t.status = ThreadStatus::Idle;
            t.turn_since = None;
        }
        Beat::Lose => lose(t),
        Beat::Again => {
            t.reconnect = None;
            if let Some(Item::Notice { action, .. }) = t.items.last_mut() {
                *action = None;
            }
            t.touch();
            working(t, 0);
        }
        Beat::End => {
            t.settle_turn();
            t.status = ThreadStatus::Idle;
            t.turn_since = None;
        }
    }
}

fn talk_script() -> Vec<(f64, Beat)> {
    let mut beats: Vec<(f64, Beat)> = Vec::new();
    let mut late = 0.0;
    // It speaks before it thinks or does anything.
    for (n, word) in "I'll see how others do it first.".split_inclusive(' ').enumerate() {
        beats.push((0.4 + 0.05 * n as f64, Beat::Say(word)));
    }
    for (when, beat) in script() {
        if matches!(beat, Beat::Think(_)) {
            continue;
        }
        let words = match &beat {
            Beat::Start(Item::Tool { id, .. }) if id == "r1" => {
                "Full jitter is the usual one. Next, what the helper does now."
            }
            Beat::Start(Item::Tool { id, .. }) if id == "e1" => "One place to change, and `pull.rs` needs nothing.",
            _ => "",
        };
        for word in words.split_inclusive(' ') {
            beats.push((when + late, Beat::Say(word)));
            late += 0.05;
        }
        // The second time it is quiet for a while before its next step.
        if !words.is_empty() {
            late += if words.starts_with("One") { 2.6 } else { 0.3 };
        }
        beats.push((when + late, beat));
    }
    beats
}

fn script() -> Vec<(f64, Beat)> {
    let running = |id, name, summary| tool(id, name, summary, ToolState::Running, "");
    let mut beats = Vec::new();
    let mut at = 0.6;
    for words in "**Looking for the usual approach**\n\nMost write-ups compare plain exponential backoff with jitter. AWS measured both, so that is a good place to start.".split_inclusive(' ') {
        beats.push((at, Beat::Think(words)));
        at += 0.05;
    }
    beats.push((2.2, Beat::Start(running("w1", "WebSearch", "rust exponential backoff jitter"))));
    beats.push((3.4, Beat::Finish("w1", SEARCH)));
    beats.push((
        3.5,
        Beat::Start(running(
            "w2",
            "WebFetch",
            "https://aws.amazon.com/blogs/architecture/exponential-backoff-and-jitter/",
        )),
    ));
    beats.push((4.4, Beat::Finish("w2", "Full jitter finishes with the least work.")));
    beats.push((4.6, Beat::Start(running("r1", "Read", "src/net/fetch.rs"))));
    beats.push((5.0, Beat::Finish("r1", "pub fn fetch_json(url: &str)")));
    beats.push((5.1, Beat::Start(running("r2", "Read", "src/net/client.rs"))));
    beats.push((5.6, Beat::Finish("r2", "use crate::net::fetch_json;")));
    beats.push((5.8, Beat::Start(edit("e1", "src/net/fetch.rs", 12, 3))));
    beats.push((6.6, Beat::Start(running("b1", "Bash", "cargo test -p net"))));
    beats.push((8.2, Beat::Finish("b1", "test result: ok. 31 passed")));
    let mut at = 9.0;
    for words in ANSWER.split_inclusive(' ') {
        beats.push((at, Beat::Say(words)));
        at += 0.045;
    }
    beats.push((at + 0.2, Beat::End));
    beats
}
