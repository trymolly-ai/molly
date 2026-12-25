//! Codex's own chats: `sessions/<year>/<month>/<day>/rollout-<time>-<id>.jsonl` in its home folder,
//! and `archived_sessions/`. What a line looks like has changed a few times. Newer files say what
//! happened as finished items, older ones as events, and all of them hold what the model was sent;
//! the first of those that a file has is the one to believe.

use std::collections::HashMap;
use std::ops::RangeInclusive;
use std::path::{Path, PathBuf};

use serde::Deserialize;
use serde_json::{Value, value::RawValue};

use super::lines::{Lines, parse, tail};
use super::timeline::Timeline;
use super::{Chat, Glance};
use crate::agent::{codex::clean_command, diff, first_line, relative};
use crate::pull_requests::parse_time;
use crate::thread::{FileDiff, Item, PlanEntry, PlanStatus};

const HEAD: u64 = 4 << 20;
const TAIL: u64 = 64 << 10;
/// How many chats a chat can have been continued from, one after another.
const FORKS: usize = 32;

#[derive(Deserialize)]
struct Line<'a> {
    timestamp: Option<String>,
    #[serde(rename = "type")]
    kind: Option<String>,
    #[serde(borrow)]
    payload: Option<&'a RawValue>,
}

/// One line, whichever way it's written: what kind it is, and what it holds. The largest kinds only
/// matter to Codex, and aren't unpacked.
fn record(line: &[u8]) -> Option<(String, Value, Option<i64>)> {
    let r: Line = parse(line)?;
    let at = r.timestamp.as_deref().and_then(parse_time);
    match (r.kind, r.payload) {
        (Some(kind), Some(payload)) => {
            let wanted = matches!(kind.as_str(), "session_meta" | "response_item" | "event_msg");
            let payload = if wanted { serde_json::from_str(payload.get()).ok()? } else { Value::Null };
            Some((kind, payload, at))
        }
        // The first Codex wrote what the model was sent and nothing around it.
        (Some(_), None) => Some(("response_item".into(), parse(line)?, at)),
        (None, _) => {
            let v: Value = parse(line)?;
            v["id"].is_string().then(|| ("session_meta".into(), v, at))
        }
    }
}

fn text_of(content: &Value) -> String {
    match content {
        Value::String(s) => s.clone(),
        Value::Array(parts) => parts.iter().filter_map(|p| p["text"].as_str()).collect::<Vec<_>>().join("\n"),
        _ => String::new(),
    }
}

/// Said to the model in the person's name by Codex itself.
fn set_up(text: &str) -> bool {
    let start = text.trim_start();
    [
        "<environment_context>",
        "<user_instructions>",
        "<turn_aborted>",
        "<skill>",
        "<user_shell_command>",
        "<subagent_notification>",
        "<permissions instructions>",
        "# AGENTS.md instructions",
    ]
    .iter()
    .any(|tag| start.starts_with(tag))
}

/// The person's own words in a message. Codex's editor extensions put what's open there first.
fn own_words(text: &str) -> &str {
    let text = text.trim();
    let from_editor = text.starts_with("# ").then(|| text.split_once("\n## My request for Codex:")).flatten();
    from_editor.map_or(text, |(_, words)| words.trim())
}

/// What the person asked, in a finished item or an event.
fn asked(payload: &Value) -> Option<String> {
    let (text, picture) = match payload["type"].as_str()? {
        "user_message" => (
            payload["message"].as_str().unwrap_or("").to_owned(),
            ["images", "local_images"].iter().any(|k| payload[k].as_array().is_some_and(|a| !a.is_empty())),
        ),
        "item_completed" if payload["item"]["type"] == "UserMessage" => {
            let content = &payload["item"]["content"];
            (
                text_of(content),
                content
                    .as_array()
                    .is_some_and(|parts| parts.iter().any(|p| p["type"].as_str().is_some_and(|t| t.contains("image")))),
            )
        }
        _ => return None,
    };
    if set_up(&text) {
        return None;
    }
    let text = own_words(&text);
    if text.is_empty() {
        return picture.then(|| "(A picture)".to_owned());
    }
    Some(text.to_owned())
}

/// What the person asked, as the model was sent it.
fn sent(payload: &Value) -> Option<String> {
    if payload["type"] != "message" || payload["role"] != "user" {
        return None;
    }
    let text = text_of(&payload["content"]);
    if set_up(&text) {
        return None;
    }
    let text = own_words(&text);
    (!text.is_empty()).then(|| text.to_owned())
}

pub fn files(home: &Path) -> Vec<PathBuf> {
    fn walk(folder: &Path, deep: usize, out: &mut Vec<PathBuf>) {
        for entry in std::fs::read_dir(folder).into_iter().flatten().flatten() {
            let path = entry.path();
            if entry.file_type().is_ok_and(|t| t.is_dir()) {
                if deep > 0 {
                    walk(&path, deep - 1, out);
                }
            } else if path
                .file_name()
                .and_then(|n| n.to_str())
                .is_some_and(|n| n.starts_with("rollout-") && (n.ends_with(".jsonl") || n.ends_with(".jsonl.zst")))
            {
                out.push(path);
            }
        }
    }
    let mut out = Vec::new();
    walk(&home.join("sessions"), 3, &mut out);
    walk(&home.join("archived_sessions"), 3, &mut out);
    // While Codex packs a chat both files can be there: the plain one is whole.
    let plain: std::collections::HashSet<PathBuf> =
        out.iter().filter(|p| p.extension().is_some_and(|e| e == "jsonl")).cloned().collect();
    out.retain(|p| p.extension().is_none_or(|e| e != "zst") || !plain.contains(&p.with_extension("")));
    out
}

/// The names people gave their chats. A chat named twice goes by the later one.
pub fn names(home: &Path) -> HashMap<String, String> {
    let mut names = HashMap::new();
    let Ok(mut lines) = Lines::open(&home.join("session_index.jsonl")) else { return names };
    while let Some(line) = lines.next() {
        let Ok(v) = serde_json::from_slice::<Value>(line) else { continue };
        if let (Some(id), Some(name)) = (v["id"].as_str(), v["thread_name"].as_str().filter(|n| !n.trim().is_empty())) {
            names.insert(id.to_owned(), name.to_owned());
        }
    }
    names
}

pub fn glance(path: &Path, names: &HashMap<String, String>) -> Glance {
    let Ok(lines) = Lines::open(path) else { return Glance::Unreadable };
    let mut lines = lines.up_to(HEAD);
    let mut meta = None;
    let mut any = false;
    let mut cwd = None;
    let mut first = None;
    let mut last = None;
    // The model is sent a message a moment before the event about it, so either names the chat.
    while let Some(line) = lines.next() {
        any = true;
        let Some((kind, payload, at)) = record(line) else { continue };
        last = at.or(last);
        if kind == "session_meta" {
            // One continued from another used to hold the other's records, its first line too.
            if meta.is_none() {
                // `codex exec`, run by a script, and the helpers Codex starts for itself.
                let own = payload["source"].as_str().is_none_or(|s| s != "exec")
                    && payload["source"].get("subagent").is_none()
                    && payload["thread_source"] != "subagent";
                if !own {
                    return Glance::Nothing;
                }
                cwd = payload["cwd"].as_str().map(str::to_owned);
                meta = payload["id"].as_str().map(str::to_owned);
            }
            continue;
        }
        if cwd.is_none() && payload["role"] == "user" {
            let text = text_of(&payload["content"]);
            cwd = text
                .split_once("<cwd>")
                .and_then(|(_, rest)| rest.split_once("</cwd>"))
                .map(|(dir, _)| dir.trim().to_owned());
        }
        first = asked(&payload).or_else(|| sent(&payload));
        if first.is_some() {
            break;
        }
    }
    let Some(id) = meta else { return if any { Glance::Unreadable } else { Glance::Nothing } };
    let Some(first) = first else { return Glance::Nothing };
    let mut named = names.get(&id).cloned();
    if path.extension().is_some_and(|e| e == "jsonl") {
        for line in tail(path, TAIL).unwrap_or_default().split(|b| *b == b'\n') {
            let Some((_, payload, at)) = record(line) else { continue };
            last = at.or(last);
            if payload["type"] == "thread_name_updated" {
                named = payload["thread_name"].as_str().filter(|n| !n.trim().is_empty()).map(str::to_owned).or(named);
            }
        }
    } else {
        last = None;
    }
    Glance::Chat { id, title: named.unwrap_or(first), cwd: cwd.unwrap_or_default(), last }
}

pub fn read(chat: &Chat) -> Option<Timeline> {
    let t = read_without(chat, &[])?;
    // A long chat may have made room for what the person then went back from.
    if t.trimmed && !t.gone.is_empty() { read_without(chat, &t.gone) } else { Some(t) }
}

fn read_without(chat: &Chat, gone: &[RangeInclusive<usize>]) -> Option<Timeline> {
    let mut t = Timeline::default();
    let mut n = 0;
    // A chat continued from another can hold only what came after, and say where the rest is.
    let mut parts = vec![(chat.file.clone(), u64::MAX)];
    while parts.len() < FORKS {
        let Some((id, bytes)) = base(&parts.last()?.0) else { break };
        let Some(file) = files(&chat.home)
            .into_iter()
            .find(|p| p.file_name().is_some_and(|name| name.to_string_lossy().contains(&id)))
        else {
            t.cut = true;
            break;
        };
        if parts.iter().any(|(seen, _)| *seen == file) {
            break;
        }
        parts.push((file, bytes));
    }
    let mut read = false;
    for (file, bytes) in parts.iter().rev() {
        let told = tells(file, *bytes);
        let Ok(lines) = Lines::open(file) else {
            t.cut = true;
            continue;
        };
        let mut lines = lines.up_to(*bytes);
        let mut line_no = 0;
        while let Some(line) = lines.next() {
            line_no += 1;
            let Some((kind, payload, at)) = record(line) else { continue };
            let told = told.is_some_and(|from| line_no >= from);
            read = true;
            n += 1;
            if gone.iter().any(|records| records.contains(&n)) {
                continue;
            }
            match kind.as_str() {
                "event_msg" => event(&mut t, n, &payload, at, &chat.cwd),
                "response_item" => response(&mut t, n, &payload, at, told, &chat.cwd),
                _ => {}
            }
        }
    }
    read.then(|| t.finish())
}

/// The chat this file carries on from without repeating it, and how much of that one it has.
fn base(file: &Path) -> Option<(String, u64)> {
    let mut lines = Lines::open(file).ok()?;
    let (kind, meta, _) = record(lines.next()?)?;
    let base = &meta["history_base"];
    let id = base["thread_id"].as_str().filter(|id| !id.is_empty() && kind == "session_meta")?;
    // Packing a file keeps what's in it, so the length still fits.
    Some((id.to_owned(), base["end_byte_offset"].as_u64().unwrap_or(u64::MAX)))
}

/// The line from which a file says what the person asked in events, if it does. From there on, what
/// the model was sent repeats it. A chat that an older Codex began has only what was sent before.
fn tells(file: &Path, bytes: u64) -> Option<usize> {
    let mut lines = Lines::open(file).ok()?.up_to(bytes);
    let mut line_no = 0;
    let mut before = None;
    while let Some(line) = lines.next() {
        line_no += 1;
        let has = |what: &[u8]| memchr::memmem::find(line, what).is_some();
        if !has(b"\"event_msg\"") && !has(b"\"user\"") && !has(b"\"assistant\"") {
            continue;
        }
        let Some((kind, payload, _)) = record(line) else { continue };
        if kind == "event_msg" && asked(&payload).is_some() {
            // The model is sent a message a moment before the event about it.
            return before.or(Some(line_no));
        }
        if payload["role"] == "assistant" {
            before = None;
        } else if sent(&payload).is_some() {
            before = Some(line_no);
        }
    }
    None
}

/// What the model was sent and what it answered.
fn response(t: &mut Timeline, n: usize, p: &Value, at: Option<i64>, told: bool, cwd: &str) {
    let id = p["call_id"].as_str().or(p["id"].as_str()).unwrap_or("");
    match p["type"].as_str().unwrap_or("") {
        "message" if p["role"] == "assistant" => {
            t.at(at);
            t.assistant(n, &text_of(&p["content"]));
        }
        "message" if !told => {
            if let Some(text) = sent(p) {
                t.at(at);
                t.user(n, text);
            }
        }
        "reasoning" => t.thought(n, &text_of(&p["summary"])),
        "function_call" => {
            let input: Value = p["arguments"].as_str().and_then(|a| serde_json::from_str(a).ok()).unwrap_or_default();
            match p["name"].as_str().unwrap_or("Tool") {
                "update_plan" => t.plan(n, plan(&input)),
                // More keys for a command that's already shown.
                "write_stdin" => {}
                "exec_command" | "shell" | "shell_command" | "container.exec" => {
                    let command = shell(if input["cmd"].is_null() { &input["command"] } else { &input["cmd"] });
                    match command.split_once("*** Begin Patch") {
                        // Patches once went through the shell.
                        Some((_, patch)) => changed(t, n, id, patched(patch, cwd)),
                        None => t.tool(n, id, "Shell".into(), first_line(&command), Vec::new()),
                    }
                }
                name => {
                    let about = input
                        .as_object()
                        .and_then(|o| o.values().find_map(Value::as_str))
                        .map(first_line)
                        .unwrap_or_default();
                    // An MCP server's tool: `mcp__server__tool`.
                    let name = match name.strip_prefix("mcp__").and_then(|n| n.split_once("__")) {
                        Some((server, tool)) => format!("{server} · {tool}"),
                        None => name.to_owned(),
                    };
                    t.tool(n, id, name, about, Vec::new());
                }
            }
        }
        "local_shell_call" => t.tool(n, id, "Shell".into(), first_line(&shell(&p["action"]["command"])), Vec::new()),
        "custom_tool_call" => {
            let input = p["input"].as_str().unwrap_or("");
            match p["name"].as_str().unwrap_or("Tool") {
                "apply_patch" => changed(t, n, id, patched(input, cwd)),
                // A script of several calls, each of which is told on its own.
                "exec" if told => {}
                name => t.tool(n, id, name.to_owned(), first_line(input), Vec::new()),
            }
        }
        "web_search_call" => {
            let query = p["action"]["query"].as_str().unwrap_or("");
            if !query.is_empty() {
                t.tool(n, id, "Web search".into(), query.to_owned(), Vec::new());
                t.tool_done(id, true, None);
            }
        }
        "function_call_output" | "custom_tool_call_output" => {
            let (ok, text) = printed(&p["output"]);
            t.tool_done(id, ok, Some(text));
        }
        _ => {}
    }
}

/// What Codex told the person's screen, which knows more about what a tool did.
fn event(t: &mut Timeline, n: usize, p: &Value, at: Option<i64>, cwd: &str) {
    if let Some(text) = asked(p) {
        t.at(at);
        return t.user(n, text);
    }
    let item = &p["item"];
    let kind = if p["type"] == "item_completed" { item["type"].as_str() } else { p["type"].as_str() };
    let p = if p["type"] == "item_completed" { item } else { p };
    let id = p["call_id"].as_str().or(p["id"].as_str()).unwrap_or("");
    let ok = p["status"].as_str().is_none_or(|s| s == "completed")
        && p["success"] != false
        && p["exit_code"].as_i64().unwrap_or(0) == 0;
    match kind.unwrap_or("") {
        "CommandExecution" | "exec_command_end" => {
            let command = first_line(&shell(&p["command"]));
            if t.has_tool(id) {
                t.retell(id, "Shell", command, Vec::new());
            } else {
                t.tool(n, id, "Shell".into(), command, Vec::new());
            }
            t.tool_done(id, ok, p["aggregated_output"].as_str().map(str::to_owned));
        }
        "FileChange" | "patch_apply_end" => {
            let diffs = changes(&p["changes"], cwd);
            if diffs.is_empty() {
                return;
            }
            changed(t, n, id, diffs);
            t.tool_done(id, ok, None);
        }
        "McpToolCall" | "mcp_tool_call_end" => {
            let call = if p["invocation"].is_object() { &p["invocation"] } else { p };
            let name =
                format!("{} · {}", call["server"].as_str().unwrap_or("MCP"), call["tool"].as_str().unwrap_or("tool"));
            let about = call["arguments"]
                .as_object()
                .and_then(|o| o.values().find_map(Value::as_str))
                .map(first_line)
                .unwrap_or_default();
            if t.has_tool(id) {
                t.retell(id, &name, about, Vec::new());
            } else {
                t.tool(n, id, name, about, Vec::new());
            }
            let result = if p["result"]["Ok"].is_object() { &p["result"]["Ok"] } else { &p["result"] };
            let failed = !ok || !p["error"].is_null() || !p["result"]["Err"].is_null() || result["isError"] == true;
            t.tool_done(id, !failed, Some(text_of(&result["content"])).filter(|s| !s.is_empty()));
        }
        // The person went back and asked something else.
        "thread_rolled_back" => t.go_back(n, p["num_turns"].as_u64().unwrap_or(0) as usize),
        "turn_aborted" => t.push(n, Item::Notice { text: "Stopped".into(), error: false, action: None }),
        _ => {}
    }
}

fn changed(t: &mut Timeline, n: usize, id: &str, diffs: Vec<FileDiff>) {
    let about = diffs.iter().map(|d| d.path.as_str()).collect::<Vec<_>>().join(", ");
    if t.has_tool(id) {
        t.retell(id, "Edit", about, diffs);
    } else {
        t.tool(n, id, "Edit".into(), about, diffs);
    }
}

/// A command as typed: Codex runs it as `["bash", "-lc", "<command>"]`.
fn shell(command: &Value) -> String {
    match command {
        Value::String(s) => clean_command(s),
        Value::Array(parts) => {
            let parts: Vec<&str> = parts.iter().filter_map(Value::as_str).collect();
            match parts.as_slice() {
                [_, flag, command]
                    if matches!(flag.to_ascii_lowercase().as_str(), "-lc" | "-c" | "-command" | "/c") =>
                {
                    (*command).to_owned()
                }
                _ => parts.join(" "),
            }
        }
        _ => String::new(),
    }
}

/// A tool's answer, without what Codex put before it for the model.
fn printed(output: &Value) -> (bool, String) {
    let text = if output["content"].is_null() { text_of(output) } else { text_of(&output["content"]) };
    if let Some(v) = text
        .starts_with('{')
        .then(|| serde_json::from_str::<Value>(&text).ok())
        .flatten()
        .filter(|v| v["output"].is_string())
    {
        return (v["metadata"]["exit_code"].as_i64().unwrap_or(0) == 0, v["output"].as_str().unwrap_or("").to_owned());
    }
    let head = ["Chunk ID:", "Exit code:", "Wall time:", "Script "].iter().any(|h| text.starts_with(h));
    let Some((about, rest)) = head.then(|| text.split_once("\nOutput:\n")).flatten() else {
        return (output["success"] != false && !text.starts_with("patch rejected"), text);
    };
    let code = about
        .lines()
        .find_map(|l| l.strip_prefix("Exit code: ").or_else(|| l.strip_prefix("Process exited with code ")));
    (code.is_none_or(|c| c.trim() == "0"), rest.to_owned())
}

fn plan(input: &Value) -> Vec<PlanEntry> {
    input["plan"]
        .as_array()
        .into_iter()
        .flatten()
        .map(|step| PlanEntry {
            content: step["step"].as_str().unwrap_or("").to_owned(),
            status: match step["status"].as_str() {
                Some("completed") => PlanStatus::Completed,
                Some("in_progress") => PlanStatus::InProgress,
                _ => PlanStatus::Pending,
            },
        })
        .collect()
}

/// What changed in each file, as Codex recorded it once it was done.
fn changes(files: &Value, cwd: &str) -> Vec<FileDiff> {
    files
        .as_object()
        .into_iter()
        .flatten()
        .map(|(path, change)| {
            // Older ones are named by what happened: `{"add": {"content": …}}`.
            let (kind, change) = match change["type"].as_str() {
                Some(kind) => (kind, change),
                None => change
                    .as_object()
                    .and_then(|o| o.iter().next())
                    .map_or(("", change), |(kind, change)| (kind.as_str(), change)),
            };
            let path = relative(path, cwd);
            let content = change["content"].as_str().unwrap_or("");
            match kind {
                "add" => diff::file_diff(&path, "", content),
                "delete" => diff::file_diff(&path, content, ""),
                _ => diff::from_unified(&path, change["unified_diff"].as_str().unwrap_or("")),
            }
        })
        .collect()
}

/// What changed in each file, from the patch Codex wrote.
fn patched(patch: &str, cwd: &str) -> Vec<FileDiff> {
    let mut files: Vec<(String, String)> = Vec::new();
    for line in patch.lines() {
        let path = ["*** Add File: ", "*** Update File: ", "*** Delete File: "]
            .iter()
            .find_map(|head| line.strip_prefix(head));
        if let Some(path) = path {
            files.push((relative(path.trim(), cwd), String::new()));
        } else if line.starts_with("*** End Patch") {
            break;
        } else if let Some((_, body)) = files.last_mut().filter(|_| !line.starts_with("*** ")) {
            body.push_str(line);
            body.push('\n');
        }
    }
    files.iter().map(|(path, body)| diff::from_unified(path, body)).collect()
}
