//! Molly's own tools in a trail, by what they did. An agent knows them by their code names, and
//! says those in its own way: `mcp__molly__board_edit`, `molly · board_edit`, `molly_board_edit`.

use super::Call;

/// What a tool works on. Calls on one of these in a row are one step.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Area {
    Board,
    Browser,
    Terminal,
    Chats,
    Agents,
    /// Where the person is, and the chat itself.
    Here,
}

/// What a call did, then what it did it to: "Changed" and "the board".
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Ours {
    pub area: Area,
    pub did: &'static str,
    pub doing: &'static str,
    pub what: &'static str,
}

const TOOLS: &[(&str, Area, &str, &str, &str)] = &[
    ("board_read", Area::Board, "Read", "Reading", "the board"),
    ("board_look", Area::Board, "Looked at", "Looking at", "the board"),
    ("board_edit", Area::Board, "Changed", "Changing", "the board"),
    ("browser_navigate", Area::Browser, "Opened", "Opening", "a page"),
    ("browser_snapshot", Area::Browser, "Read", "Reading", "the page"),
    ("browser_elements", Area::Browser, "Read", "Reading", "the page"),
    ("browser_click", Area::Browser, "Clicked on", "Clicking on", "the page"),
    ("browser_type", Area::Browser, "Typed on", "Typing on", "the page"),
    ("browser_eval", Area::Browser, "Ran a script on", "Running a script on", "the page"),
    ("browser_screenshot", Area::Browser, "Took a picture of", "Taking a picture of", "the page"),
    ("browser_logs", Area::Browser, "Read", "Reading", "the page's messages"),
    ("browser_network", Area::Browser, "Checked", "Checking", "what the page loaded"),
    ("terminal_list", Area::Terminal, "Checked", "Checking", "the terminal"),
    ("terminal_read", Area::Terminal, "Read", "Reading", "the terminal"),
    ("terminal_send", Area::Terminal, "Typed in", "Typing in", "the terminal"),
    ("chats", Area::Chats, "Checked", "Checking", "your other chats"),
    ("chat_send", Area::Chats, "Wrote to", "Writing to", "another chat"),
    ("list_agents", Area::Agents, "Checked", "Checking", "the other agents"),
    ("delegate_task", Area::Agents, "Gave a task to", "Giving a task to", "another agent"),
    ("task_status", Area::Agents, "Checked on", "Checking on", "another agent"),
    ("task_wait", Area::Agents, "Waited for", "Waiting for", "another agent"),
    ("task_cancel", Area::Agents, "Stopped", "Stopping", "another agent"),
    ("molly_context", Area::Here, "Checked", "Checking", "what's open"),
    ("chat_set", Area::Here, "Checked", "Checking", "this chat's model"),
    ("show", Area::Here, "Showed", "Showing", "it in the chat"),
    ("changes", Area::Here, "Checked", "Checking", "the changes"),
];

pub fn of(call: &Call<'_>) -> Option<Ours> {
    // An agent that has no name for a tool reports it in the call's own words.
    let tool = named(call.name).or_else(|| named(call.summary))?;
    let &(_, area, did, doing, what) = TOOLS.iter().find(|t| t.0 == tool)?;
    Some(Ours { area, did, doing, what })
}

/// Of the tools one script ran, as `(server, tool)`, the one that says what it was for: the last that
/// did something, before those that only looked.
pub fn news<'a>(ran: &[(&'a str, &'a str)]) -> Option<(&'a str, &'a str)> {
    let looked = |tool: &str| {
        TOOLS.iter().any(|t| {
            t.0 == tool && matches!(t.2, "Read" | "Looked at" | "Checked" | "Checked on" | "Took a picture of")
        })
    };
    ran.iter().rev().find(|(server, tool)| *server != "molly" || !looked(tool)).or(ran.last()).copied()
}

fn named(said: &str) -> Option<&str> {
    ["mcp__molly__", "molly · ", "molly__", "molly_"].iter().find_map(|with| said.strip_prefix(with))
}

/// Calls on one thing, as a step: what the only one did, or what they came to.
pub fn title(calls: &[Ours], now: bool, times: impl Fn(usize) -> String) -> (String, String) {
    let first = calls[0];
    let verb = |o: Ours| if now { o.doing } else { o.did };
    // Changing the board takes reading it, so only the changes are news.
    let told: Vec<Ours> = calls.iter().copied().filter(|o| o.area == Area::Board && o.did == "Changed").collect();
    let told = if told.is_empty() { calls } else { &told };
    if told.iter().all(|o| *o == told[0]) {
        let o = told[0];
        return match told.len() {
            1 => (verb(o).to_owned(), o.what.to_owned()),
            n => (format!("{} {} {}", verb(o), o.what, times(n)), String::new()),
        };
    }
    let thing = match first.area {
        Area::Board => return (if now { "Reading" } else { "Read" }.to_owned(), "the board".to_owned()),
        Area::Browser => "the browser",
        Area::Terminal => "the terminal",
        Area::Chats => "your other chats",
        Area::Agents => "other agents",
        Area::Here => "Molly",
    };
    (format!("{} {thing} {}", if now { "Using" } else { "Used" }, times(calls.len())), String::new())
}
