//! Claude Code's own chats: `projects/<folder>/<session id>.jsonl` in its config folder, one record
//! a line. Records point at the one they follow, so going back and asking something else leaves
//! both answers in the file; only the ones the chat ended with are shown.

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};

use serde::Deserialize;
use serde_json::{Value, value::RawValue};

use super::lines::{Lines, tail};
use super::timeline::Timeline;
use super::{Chat, Glance};
use crate::agent::claude::{edit_diffs, todos, tool_result_text};
use crate::agent::summarize_tool;
use crate::pull_requests::parse_time;
use crate::thread::Item;

/// How far into a chat its first message is looked for.
const HEAD: u64 = 4 << 20;
/// Where its latest title and time are: Claude Code writes both again as a chat goes on.
const TAIL: u64 = 64 << 10;

#[derive(Default, Deserialize)]
#[serde(rename_all = "camelCase", default)]
struct Record<'a> {
    #[serde(rename = "type")]
    kind: String,
    subtype: Option<String>,
    uuid: Option<String>,
    parent_uuid: Option<String>,
    /// What a record after a compaction really follows.
    logical_parent_uuid: Option<String>,
    is_sidechain: Option<bool>,
    is_meta: Option<bool>,
    is_compact_summary: Option<bool>,
    is_visible_in_transcript_only: Option<bool>,
    is_api_error_message: Option<bool>,
    timestamp: Option<String>,
    cwd: Option<String>,
    entrypoint: Option<String>,
    custom_title: Option<String>,
    ai_title: Option<String>,
    summary: Option<String>,
    origin: Option<Value>,
    #[serde(borrow)]
    message: Option<&'a RawValue>,
    #[serde(borrow)]
    attachment: Option<&'a RawValue>,
}

impl Record<'_> {
    /// Written by Claude Code for the model, not said by anyone in this chat.
    fn hidden(&self) -> bool {
        let on = |flag: Option<bool>| flag == Some(true);
        on(self.is_sidechain)
            || on(self.is_meta)
            || on(self.is_compact_summary)
            || on(self.is_visible_in_transcript_only)
            || on(self.is_api_error_message)
            || self.origin.as_ref().and_then(|o| o["kind"].as_str()).is_some_and(|kind| kind != "human")
    }

    fn at(&self) -> Option<i64> {
        self.timestamp.as_deref().and_then(parse_time)
    }

    /// What the person said in this record.
    fn asked(&self) -> Option<String> {
        if self.hidden() {
            return None;
        }
        match self.kind.as_str() {
            "user" => {
                let message: Value = serde_json::from_str(self.message?.get()).ok()?;
                said(&message["content"])
            }
            // Written while Claude was still working.
            "attachment" => {
                let queued: Value = serde_json::from_str(self.attachment?.get()).ok()?;
                let theirs = queued["type"] == "queued_command"
                    && queued["commandMode"].as_str().is_none_or(|mode| mode == "prompt")
                    && queued["origin"]["kind"].as_str().is_none_or(|kind| kind == "human")
                    && queued["isMeta"] != true;
                if theirs { said(&queued["prompt"]) } else { None }
            }
            _ => None,
        }
    }
}

/// The person's words in a message, without what Claude Code wrapped around them.
fn said(content: &Value) -> Option<String> {
    let mut parts = Vec::new();
    let mut picture = false;
    match content {
        Value::String(text) => parts.extend(words(text)),
        Value::Array(blocks) => {
            for block in blocks {
                match block["type"].as_str() {
                    Some("text") => parts.extend(block["text"].as_str().and_then(words)),
                    Some("image") => picture = true,
                    // A tool's answer goes with the tool.
                    Some("tool_result") => return None,
                    _ => {}
                }
            }
        }
        _ => {}
    }
    if parts.is_empty() {
        return picture.then(|| "(A picture)".to_owned());
    }
    Some(parts.join("\n\n"))
}

/// The text between `<tag>` and `</tag>`.
fn inside<'a>(text: &'a str, tag: &str) -> Option<&'a str> {
    let (_, rest) = text.split_once(&format!("<{tag}>"))?;
    rest.split_once(&format!("</{tag}>")).map(|(inner, _)| inner.trim())
}

fn words(text: &str) -> Option<String> {
    let start = text.trim_start();
    // A slash command is kept as pieces.
    if let Some(name) = start.starts_with("<command-").then(|| inside(start, "command-name")).flatten() {
        let name = if name.starts_with('/') { name.to_owned() } else { format!("/{name}") };
        return Some(match inside(start, "command-args") {
            Some(args) if !args.is_empty() => format!("{name} {args}"),
            _ => name,
        });
    }
    if start.starts_with("<bash-input>") {
        return inside(start, "bash-input").map(|cmd| format!("!{cmd}"));
    }
    if ["<local-command-", "<bash-stdout>", "<bash-stderr>", "<task-notification>"]
        .iter()
        .any(|tag| start.starts_with(tag))
    {
        return None;
    }
    let mut out = text.to_owned();
    for tag in ["system-reminder", "ide_opened_file", "ide_selection", "ide_diagnostics"] {
        let (open, close) = (format!("<{tag}>"), format!("</{tag}>"));
        while let Some(from) = out.find(&open) {
            // Without its end it's only named, in the person's own words.
            let Some(to) = out[from..].find(&close).map(|n| from + n + close.len()) else { break };
            out.replace_range(from..to, "");
        }
    }
    let out = out.trim();
    (!out.is_empty()).then(|| out.to_owned())
}

fn stopped(text: &str) -> bool {
    text.starts_with("[Request interrupted by user")
}

/// Every chat file in Claude Code's folder. Its helpers' own files sit deeper.
pub fn files(home: &Path) -> Vec<PathBuf> {
    let folders = std::fs::read_dir(home.join("projects")).into_iter().flatten().flatten().map(|e| e.path());
    folders
        .flat_map(|folder| std::fs::read_dir(folder).into_iter().flatten().flatten().map(|e| e.path()))
        .filter(|p| p.extension().is_some_and(|e| e == "jsonl"))
        .collect()
}

/// What the list says about a chat, from its first and last few records.
pub fn glance(path: &Path) -> Glance {
    let Ok(lines) = Lines::open(path) else { return Glance::Unreadable };
    let mut lines = lines.up_to(HEAD);
    let (mut cwd, mut title, mut named, mut first) = (None, None, None, None);
    let mut read = false;
    let mut any = false;
    while let Some(line) = lines.next() {
        any = true;
        let Ok(r) = serde_json::from_slice::<Record>(line) else { continue };
        read |= !r.kind.is_empty();
        // `claude -p`, run by a script or another app. Claude Code leaves these out of its own list too.
        if r.entrypoint.as_deref() == Some("sdk-cli") {
            return Glance::Nothing;
        }
        named = r.custom_title.clone().or(named);
        title = r.ai_title.clone().or_else(|| r.summary.clone().filter(|_| r.kind == "summary")).or(title);
        if r.is_sidechain != Some(true) {
            cwd = cwd.or(r.cwd.clone());
        }
        first = r.asked().filter(|text| !stopped(text));
        if first.is_some() {
            break;
        }
    }
    if !read {
        return if any { Glance::Unreadable } else { Glance::Nothing };
    }
    let Some(first) = first else { return Glance::Nothing };
    let mut last = None;
    for line in tail(path, TAIL).unwrap_or_default().split(|b| *b == b'\n') {
        let Ok(r) = serde_json::from_slice::<Record>(line) else { continue };
        last = r.at().or(last);
        named = r.custom_title.clone().or(named);
        title = r.ai_title.clone().or(title);
    }
    let Some(id) = path.file_stem().and_then(|s| s.to_str()).map(str::to_owned) else { return Glance::Unreadable };
    let filled = |t: &String| !t.trim().is_empty();
    Glance::Chat {
        id,
        title: named.filter(filled).or(title.filter(filled)).unwrap_or(first),
        cwd: cwd.unwrap_or_default(),
        last,
    }
}

/// The whole chat, as Molly shows one.
pub fn read(chat: &Chat) -> Option<Timeline> {
    let (mut t, mut gone) = read_without(chat, &[])?;
    if gone.contains(&true) {
        if t.trimmed {
            // What the person went back from took room that belongs to the rest.
            (t, gone) = read_without(chat, &gone)?;
        }
        t.retain(|record| !gone[record]);
    }
    Some(t.finish())
}

/// The chat but for the records `without` marks, and which ones the person went back from.
fn read_without(chat: &Chat, without: &[bool]) -> Option<(Timeline, Vec<bool>)> {
    let mut lines = Lines::open(&chat.file).ok()?;
    let mut t = Timeline::default();
    // Which record each one follows, by their place in the file.
    let mut places: HashMap<String, usize> = HashMap::new();
    let mut follows: Vec<Option<usize>> = Vec::new();
    let mut asked: Vec<usize> = Vec::new();
    let mut end = None;
    let mut hidden: HashSet<String> = HashSet::new();
    while let Some(line) = lines.next() {
        let Ok(r) = serde_json::from_slice::<Record>(line) else { continue };
        // One written twice counts once.
        let Some(uuid) = r.uuid.clone().filter(|id| !places.contains_key(id)) else { continue };
        let n = follows.len();
        follows.push(r.parent_uuid.as_ref().or(r.logical_parent_uuid.as_ref()).and_then(|p| places.get(p)).copied());
        places.insert(uuid, n);
        if r.is_sidechain == Some(true) {
            continue;
        }
        if matches!(r.kind.as_str(), "user" | "assistant") {
            end = Some(n);
        }
        if without.get(n) == Some(&true) {
            if r.asked().is_some() {
                asked.push(n);
            }
            continue;
        }
        if let Some(text) = r.asked() {
            // One sent while Claude was working isn't a `user` record, and can be the last.
            end = Some(n);
            t.at(r.at());
            if stopped(&text) {
                t.push(n, Item::Notice { text: "Stopped".into(), error: false, action: None });
            } else {
                asked.push(n);
                t.user(n, text);
            }
            continue;
        }
        let Some(message) = r.message.filter(|_| r.is_api_error_message != Some(true)) else { continue };
        let Ok(message) = serde_json::from_str::<Value>(message.get()) else { continue };
        let blocks = message["content"].as_array().map(Vec::as_slice).unwrap_or_default();
        match r.kind.as_str() {
            "assistant" if message["model"] != "<synthetic>" => {
                t.at(r.at());
                if let Some(text) = message["content"].as_str() {
                    t.assistant(n, text);
                }
                for block in blocks {
                    match block["type"].as_str() {
                        Some("text") => t.assistant(n, block["text"].as_str().unwrap_or("")),
                        Some("thinking") => t.thought(n, block["thinking"].as_str().unwrap_or("")),
                        Some("tool_use") => {
                            let (id, name, input) = (
                                block["id"].as_str().unwrap_or(""),
                                block["name"].as_str().unwrap_or("Tool"),
                                &block["input"],
                            );
                            if name == "TodoWrite" {
                                hidden.insert(id.to_owned());
                                t.plan(n, todos(input));
                                continue;
                            }
                            let (summary, _) = summarize_tool(name, input, &chat.cwd);
                            t.tool(n, id, name.to_owned(), summary, edit_diffs(name, input, &chat.cwd));
                        }
                        _ => {}
                    }
                }
            }
            "user" => {
                for block in blocks.iter().filter(|b| b["type"] == "tool_result") {
                    let id = block["tool_use_id"].as_str().unwrap_or("");
                    if !hidden.contains(id) {
                        t.tool_done(id, block["is_error"] != true, Some(tool_result_text(&block["content"])));
                    }
                }
            }
            _ => {}
        }
    }
    let gone = left_behind(&follows, &asked, end);
    Some((t, gone))
}

/// The records of messages the person went back from: they aren't on the way to the chat's end.
/// Where that way can't be followed any further, everything before it counts as part of the chat.
fn left_behind(follows: &[Option<usize>], asked: &[usize], end: Option<usize>) -> Vec<bool> {
    let mut gone = vec![false; follows.len()];
    let Some(end) = end else { return gone };
    let mut way = HashSet::new();
    let mut first = end;
    let mut at = Some(end);
    while let Some(n) = at {
        way.insert(n);
        first = n;
        // Records only follow earlier ones, so this ends.
        at = follows[n].filter(|&before| before < n);
    }
    for &n in asked {
        gone[n] = n > first && !way.contains(&n);
    }
    for n in 0..follows.len() {
        if let Some(before) = follows[n].filter(|&before| before < n) {
            gone[n] |= gone[before] && !way.contains(&n);
        }
    }
    gone
}
