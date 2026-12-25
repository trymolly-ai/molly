//! Made-up chats, written the way Claude Code 2.1 and Codex 0.180 (and older ones) write theirs.

use std::path::{Path, PathBuf};

use serde_json::{Value, json};

use super::*;
use crate::thread::ToolState;

struct Folder(PathBuf);

impl Folder {
    fn new(name: &str) -> Folder {
        // Not in the temporary folder, whose chats belong to no project.
        let at =
            std::env::current_dir().unwrap().join("target").join(format!("bring-in-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&at);
        std::fs::create_dir_all(at.join("project")).unwrap();
        Folder(at)
    }
    fn project(&self) -> String {
        self.0.join("project").to_string_lossy().into_owned()
    }
    fn write(&self, path: &str, lines: &[Value]) -> PathBuf {
        let path = self.0.join(path);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(&path, lines.iter().map(|l| format!("{l}\n")).collect::<String>()).unwrap();
        path
    }
    fn homes(&self) -> Vec<Home> {
        ["claude", "codex"].map(|agent| Home { agent, account: String::new(), path: self.0.join(agent) }).into()
    }
    fn look(&self) -> Found {
        look(&self.homes(), &HashSet::new(), true)
    }
    fn only(&self) -> Chat {
        let found = self.look();
        assert_eq!(found.places.iter().map(|p| p.chats.len()).sum::<usize>(), 1, "{found:?}");
        found.places[0].chats[0].clone()
    }
}

impl Drop for Folder {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn stamp(minute: usize) -> String {
    format!("2026-12-20T10:{minute:02}:00.000Z")
}

/// One record of a Claude Code chat that follows `after`.
fn rec(cwd: &str, id: &str, after: Option<&str>, role: &str, content: Value) -> Value {
    json!({ "parentUuid": after, "isSidechain": false, "type": role, "message": { "role": role, "content": content, "model": "claude-opus-5-6" },
        "uuid": id, "timestamp": stamp(id.len()), "entrypoint": "cli", "cwd": cwd, "sessionId": "s", "version": "2.1.357" })
}

fn with(mut v: Value, extra: Value) -> Value {
    for (k, x) in extra.as_object().unwrap() {
        v[k] = x.clone();
    }
    v
}

fn told(items: &[Item]) -> Vec<String> {
    items
        .iter()
        .map(|i| match i {
            Item::User { text, .. } => format!("user: {text}"),
            Item::Assistant { text } => format!("agent: {text}"),
            Item::Thought { text } => format!("thought: {text}"),
            Item::Tool { name, summary, state, output, .. } => format!("{name} {summary} {state:?}: {output}"),
            Item::Plan { entries } => format!("plan: {}", entries.len()),
            Item::Notice { text, .. } => format!("note: {text}"),
            other => format!("{other:?}"),
        })
        .collect()
}

#[test]
fn a_claude_code_chat_reads_as_it_was_on_screen() {
    let f = Folder::new("claude");
    let cwd = f.project();
    let r = |id: &str, after: &str, role: &str, content: Value| rec(&cwd, id, Some(after), role, content);
    f.write("claude/projects/-p/11111111-aaaa.jsonl", &[
        json!({ "type": "mode", "mode": "normal", "sessionId": "s" }),
        with(rec(&cwd, "a", None, "user", json!("<local-command-caveat>Caveat</local-command-caveat>")), json!({ "isMeta": true })),
        r("b", "a", "user", json!("<command-name>/model</command-name>\n<command-message>model</command-message>\n<command-args>opus</command-args>")),
        r("c", "b", "user", json!("<local-command-stdout>Set model</local-command-stdout>")),
        r("d", "c", "user", json!([{ "type": "text", "text": "<system-reminder>hidden</system-reminder>Fix the clock" }, { "type": "image", "source": { "data": "AAAA" } }])),
        r("e", "d", "assistant", json!([{ "type": "thinking", "thinking": "Where is it?" }])),
        r("f", "e", "assistant", json!([{ "type": "tool_use", "id": "t1", "name": "Bash", "input": { "command": "ls" } }])),
        r("g", "e", "assistant", json!([{ "type": "tool_use", "id": "t2", "name": "Write", "input": { "file_path": format!("{cwd}/clock.rs"), "content": "tick\n" } }])),
        // Answers to tools called together each follow their own call.
        r("h", "f", "user", json!([{ "type": "tool_result", "tool_use_id": "t1", "content": "no such folder", "is_error": true }])),
        r("i", "g", "user", json!([{ "type": "tool_result", "tool_use_id": "t2", "content": [{ "type": "text", "text": "Written" }] }])),
        with(r("side", "i", "user", json!("You are a helper")), json!({ "isSidechain": true })),
        json!({ "type": "attachment", "uuid": "j", "parentUuid": "i", "isSidechain": false, "attachment": { "type": "queued_command", "prompt": "and the date", "commandMode": "prompt" } }),
        with(r("k", "j", "assistant", json!([{ "type": "text", "text": "API Error: 529" }])), json!({ "isApiErrorMessage": true })),
        r("l", "k", "assistant", json!([{ "type": "text", "text": "Both are right now." }])),
        json!({ "type": "ai-title", "aiTitle": "Clock fix", "sessionId": "s" }),
        json!({ "type": "custom-title", "customTitle": "The clock", "sessionId": "s" }),
    ]);
    let chat = f.only();
    assert_eq!((chat.title.as_str(), chat.id.as_str(), chat.agent), ("The clock", "11111111-aaaa", "claude"));
    let t = read(&chat).unwrap();
    assert_eq!(
        told(&t.items),
        [
            "user: /model opus",
            "user: Fix the clock",
            "thought: Where is it?",
            "Bash ls Failed: no such folder",
            "Write clock.rs Done: Written",
            "user: and the date",
            "agent: Both are right now."
        ]
    );
    assert!(matches!(&t.items[4], Item::Tool { diffs, .. } if diffs[0].patch == "+tick"));
}

/// What came after the last question alone is more than a chat may bring with it.
#[test]
fn a_chat_whose_last_answer_is_very_long_still_comes_in() {
    let f = Folder::new("long-answer");
    let cwd = f.project();
    let step = |n: usize| {
        [
            rec(
                &cwd,
                &format!("a{n}"),
                Some(&if n == 0 { "u".to_owned() } else { format!("r{}", n - 1) }),
                "assistant",
                json!([
                    { "type": "text", "text": format!("Step {n}. {}", "Now the next file. ".repeat(10)) },
                    { "type": "tool_use", "id": format!("t{n}"), "name": "Bash", "input": { "command": "ls" } }
                ]),
            ),
            rec(
                &cwd,
                &format!("r{n}"),
                Some(&format!("a{n}")),
                "user",
                json!([{ "type": "tool_result", "tool_use_id": format!("t{n}"), "content": "ok" }]),
            ),
        ]
    };
    let mut lines = vec![rec(&cwd, "u", None, "user", json!("Work through the night"))];
    lines.extend((0..1_500).flat_map(step));
    f.write("claude/projects/-p/s.jsonl", &lines);
    let items = told(&read(&f.only()).expect("the chat can be read").items);
    assert!(items.contains(&"user: Work through the night".to_owned()), "the question stays with its answer");
    assert!(items.iter().any(|i| i.starts_with("agent: Step 1499.")), "and so does the newest step");
}

#[test]
fn a_chat_that_ends_in_a_huge_paste_still_comes_in() {
    let f = Folder::new("huge-paste");
    let cwd = f.project();
    f.write(
        "claude/projects/-p/s.jsonl",
        &[
            rec(&cwd, "a", None, "user", json!("hello")),
            rec(&cwd, "b", Some("a"), "assistant", json!("hi")),
            rec(&cwd, "c", Some("b"), "user", json!("a line of the log\n".repeat(30_000))),
            rec(&cwd, "d", Some("c"), "assistant", json!("It is the disk.")),
        ],
    );
    let items = told(&read(&f.only()).expect("the chat can be read").items);
    assert!(items.iter().any(|i| i.starts_with("user: a line of the log")));
    assert_eq!(items.last().unwrap(), "agent: It is the disk.");
}

#[test]
fn going_back_in_claude_code_leaves_the_other_answer_behind() {
    let f = Folder::new("rewind");
    let cwd = f.project();
    let r = |id: &str, after: &str, role: &str, text: &str| {
        rec(&cwd, id, Some(after), role, json!([{ "type": "text", "text": text }]))
    };
    f.write("claude/projects/-p/s.jsonl", &[
        rec(&cwd, "a", None, "user", json!("one")),
        r("b", "a", "assistant", "first"),
        r("c", "b", "user", "wrong turn"),
        r("d", "c", "assistant", "wrong answer"),
        r("e", "b", "user", "right turn"),
        r("f", "e", "assistant", "right answer"),
        // Compacting starts a new line that says what it really follows.
        json!({ "type": "system", "subtype": "compact_boundary", "uuid": "g", "parentUuid": null, "logicalParentUuid": "f", "isSidechain": false }),
        with(r("h", "g", "user", "This session is being continued…"), json!({ "isCompactSummary": true })),
        r("i", "h", "user", "after"),
        r("j", "i", "assistant", "done"),
    ]);
    assert_eq!(
        told(&read(&f.only()).unwrap().items),
        ["user: one", "agent: first", "user: right turn", "agent: right answer", "user: after", "agent: done"]
    );
}

#[test]
fn going_back_from_a_very_long_answer_keeps_what_came_before() {
    let f = Folder::new("long-rewind");
    let cwd = f.project();
    let long = "wrong ".repeat(4_000);
    let mut claude = vec![
        rec(&cwd, "a", None, "user", json!("Keep me")),
        rec(&cwd, "b", Some("a"), "assistant", json!("Kept answer")),
        rec(&cwd, "w0", Some("b"), "user", json!("Wrong turn")),
    ];
    let mut codex = vec![
        meta("x1", &cwd, json!({})),
        message("user", "Keep me"),
        message("assistant", "Kept answer"),
        message("user", "Wrong turn"),
    ];
    for n in 1..=150 {
        claude.push(rec(&cwd, &format!("w{n}"), Some(&format!("w{}", n - 1)), "assistant", json!(long)));
        codex.push(message("assistant", &long));
    }
    claude.push(rec(&cwd, "c", Some("b"), "user", json!("Right turn")));
    claude.push(rec(&cwd, "d", Some("c"), "assistant", json!("Right answer")));
    codex.push(ev(json!({ "type": "thread_rolled_back", "num_turns": 1 })));
    codex.push(message("user", "Right turn"));
    codex.push(message("assistant", "Right answer"));
    f.write("claude/projects/-p/s.jsonl", &claude);
    f.write("codex/sessions/2026/12/20/rollout-a-x1.jsonl", &codex);
    let mut wrong = Vec::new();
    for chat in f.look().places.iter().flat_map(|p| &p.chats) {
        let items: Vec<String> =
            told(&read(chat).unwrap().items).iter().map(|i| i.chars().take(24).collect()).collect();
        if items != ["user: Keep me", "agent: Kept answer", "user: Right turn", "agent: Right answer"] {
            wrong.push(format!("{}: {} items, first {:?}", chat.agent, items.len(), &items[..items.len().min(3)]));
        }
    }
    assert!(wrong.is_empty(), "{wrong:#?}");
}

fn meta(id: &str, cwd: &str, extra: Value) -> Value {
    with(
        json!({ "timestamp": stamp(1), "type": "session_meta", "payload": {} }),
        json!({ "payload": with(json!({ "id": id, "cwd": cwd, "source": "cli" }), extra) }),
    )
}
fn ev(payload: Value) -> Value {
    json!({ "timestamp": stamp(2), "type": "event_msg", "payload": payload })
}
fn sent(payload: Value) -> Value {
    json!({ "timestamp": stamp(2), "type": "response_item", "payload": payload })
}
fn message(role: &str, text: &str) -> Value {
    sent(json!({ "type": "message", "role": role, "content": [{ "type": "input_text", "text": text }] }))
}
fn done(item: Value) -> Value {
    ev(json!({ "type": "item_completed", "item": item }))
}

#[test]
fn a_new_codex_chat_reads_once_though_it_is_written_twice() {
    let f = Folder::new("codex");
    let cwd = f.project();
    f.write("codex/sessions/2026/12/20/rollout-2026-12-20T10-00-00-x1.jsonl", &[
        meta("x1", &cwd, json!({ "source": "vscode" })),
        message("developer", "<permissions instructions>"),
        message("user", "<environment_context>\n  <cwd>/p</cwd>\n</environment_context>"),
        message("user", "Add a file"),
        done(json!({ "type": "UserMessage", "content": [{ "type": "text", "text": "Add a file" }] })),
        sent(json!({ "type": "function_call", "name": "exec_command", "arguments": "{\"cmd\": \"echo hi\"}", "call_id": "c1" })),
        done(json!({ "type": "CommandExecution", "id": "c1", "command": ["/bin/bash", "-lc", "echo hi"], "status": "completed", "aggregated_output": "hi\n", "exit_code": 0 })),
        sent(json!({ "type": "function_call_output", "call_id": "c1", "output": "Chunk ID: 1\nProcess exited with code 0\nOutput:\nhi\n" })),
        sent(json!({ "type": "custom_tool_call", "name": "apply_patch", "call_id": "c2", "input": "*** Begin Patch\n*** Add File: b.txt\n+one\n*** End Patch\n" })),
        done(json!({ "type": "FileChange", "id": "c2", "changes": { format!("{cwd}/b.txt"): { "type": "add", "content": "one\n" } }, "status": "completed" })),
        sent(json!({ "type": "custom_tool_call_output", "call_id": "c2", "output": "Exit code: 0\nWall time: 0 seconds\nOutput:\nSuccess." })),
        done(json!({ "type": "AgentMessage", "content": [{ "type": "Text", "text": "Added." }] })),
        message("assistant", "Added."),
    ]);
    // Everything Codex keeps for itself beside its chats is left alone.
    f.write(
        "codex/session_index.jsonl",
        &[json!({ "id": "x1", "thread_name": "Old name" }), json!({ "id": "x1", "thread_name": "A new file" })],
    );
    let chat = f.only();
    assert_eq!((chat.title.as_str(), chat.cwd.as_str()), ("A new file", cwd.as_str()));
    let t = read(&chat).unwrap();
    assert_eq!(
        told(&t.items),
        ["user: Add a file", "Shell echo hi Done: hi", "Edit b.txt Done: Success.", "agent: Added."]
    );
}

#[test]
fn a_chat_that_starts_with_large_pictures_is_offered() {
    let f = Folder::new("pictures-first");
    let cwd = f.project();
    let data = "A".repeat(5 << 20);
    f.write(
        "claude/projects/-p/s.jsonl",
        &[
            rec(
                &cwd,
                "a",
                None,
                "user",
                json!([
                    { "type": "image", "source": { "type": "base64", "media_type": "image/png", "data": data } },
                    { "type": "text", "text": "Make it look like this" }
                ]),
            ),
            rec(&cwd, "b", Some("a"), "assistant", json!("Done.")),
        ],
    );
    f.write(
        "codex/sessions/2026/12/20/rollout-a-x1.jsonl",
        &[
            meta("x1", &cwd, json!({})),
            sent(json!({ "type": "message", "role": "user", "content": [
                { "type": "input_text", "text": "Make it look like this" },
                { "type": "input_image", "image_url": format!("data:image/png;base64,{data}") }
            ] })),
            message("assistant", "Done."),
        ],
    );
    let found = f.look();
    let mut agents: Vec<_> = found.places.iter().flat_map(|p| &p.chats).map(|c| c.agent).collect();
    agents.sort();
    assert_eq!((agents, found.unreadable), (vec!["claude", "codex"], 0));
}

#[test]
fn older_codex_chats_read_too_packed_or_without_events() {
    let f = Folder::new("codex-old");
    let cwd = f.project();
    let lines = [
        meta("y1", &cwd, json!({})),
        ev(json!({ "type": "user_message", "message": "First" })),
        message("user", "First"),
        sent(
            json!({ "type": "function_call", "name": "shell", "arguments": "{\"command\":[\"bash\",\"-lc\",\"false\"]}", "call_id": "c1" }),
        ),
        sent(
            json!({ "type": "function_call_output", "call_id": "c1", "output": "{\"output\":\"no\",\"metadata\":{\"exit_code\":1}}" }),
        ),
        message("assistant", "It failed."),
        ev(json!({ "type": "user_message", "message": "Take this back" })),
        message("assistant", "Never mind."),
        ev(json!({ "type": "thread_rolled_back", "num_turns": 1 })),
        ev(json!({ "type": "user_message", "message": "Second" })),
        message("assistant", "Done."),
    ];
    let packed = f.0.join("codex/archived_sessions/rollout-2026-01-01T00-00-00-y1.jsonl.zst");
    std::fs::create_dir_all(packed.parent().unwrap()).unwrap();
    std::fs::write(
        &packed,
        zstd::encode_all(lines.iter().map(|l| format!("{l}\n")).collect::<String>().as_bytes(), 0).unwrap(),
    )
    .unwrap();
    assert_eq!(
        told(&read(&f.only()).unwrap().items),
        ["user: First", "Shell false Failed: no", "agent: It failed.", "user: Second", "agent: Done."]
    );

    std::fs::remove_file(packed).unwrap();
    // The first Codex: no wrapping, and the folder only in what the model was told.
    f.write("codex/sessions/2025/06/01/rollout-2025-06-01-z1.jsonl", &[
        json!({ "id": "z1", "timestamp": "2025-06-01T00:00:00Z", "instructions": null }),
        json!({ "type": "message", "role": "user", "content": [{ "type": "input_text", "text": format!("<environment_context>\n<cwd>{cwd}</cwd></environment_context>") }] }),
        json!({ "type": "message", "role": "user", "content": [{ "type": "input_text", "text": "Hello" }] }),
        json!({ "type": "message", "role": "assistant", "content": [{ "type": "output_text", "text": "Hi." }] }),
    ]);
    let chat = f.only();
    assert_eq!(chat.cwd, cwd);
    assert_eq!(told(&read(&chat).unwrap().items), ["user: Hello", "agent: Hi."]);
}

/// Text cut in the middle of an emoji is written as half of one, and a disk can damage a byte.
#[test]
fn one_damaged_character_doesnt_lose_the_message() {
    let f = Folder::new("damaged-character");
    let cwd = f.project();
    let claude = f.write(
        "claude/projects/-p/s.jsonl",
        &[
            rec(&cwd, "a", None, "user", json!("Why HALF this?")),
            rec(&cwd, "b", Some("a"), "assistant", json!([{ "type": "text", "text": "Because of BYTE that." }])),
            rec(&cwd, "c", Some("b"), "user", json!("thanks")),
        ],
    );
    let codex = f.write(
        "codex/sessions/2026/12/20/rollout-a-x1.jsonl",
        &[
            meta("x1", &cwd, json!({})),
            message("user", "Why HALF this?"),
            message("assistant", "Because of BYTE that."),
            message("user", "thanks"),
        ],
    );
    for file in [claude, codex] {
        let text = std::fs::read_to_string(&file).unwrap().replace("HALF", "\\ud83d");
        let (before, after) = text.split_once("BYTE").unwrap();
        std::fs::write(&file, [before.as_bytes(), b"\xe9", after.as_bytes()].concat()).unwrap();
    }
    for chat in f.look().places.iter().flat_map(|p| &p.chats) {
        let items = told(&read(chat).unwrap().items);
        assert_eq!(items.len(), 3, "{}: {items:?}", chat.agent);
        assert!(items[0].starts_with("user: Why ") && items[0].ends_with(" this?"), "{items:?}");
        assert!(items[1].starts_with("agent: Because of ") && items[1].ends_with(" that."), "{items:?}");
    }
}

#[test]
fn a_codex_chat_carried_on_from_another_has_both_parts() {
    let f = Folder::new("codex-fork");
    let cwd = f.project();
    let first = f.write(
        "codex/sessions/2026/12/20/rollout-a-p1.jsonl",
        &[meta("p1", &cwd, json!({})), message("user", "Before"), message("assistant", "Yes.")],
    );
    let bytes = std::fs::metadata(&first).unwrap().len();
    // The first went on by itself after that.
    let mut text = std::fs::read_to_string(&first).unwrap();
    text.push_str(&format!("{}\n", message("user", "Elsewhere")));
    std::fs::write(&first, text).unwrap();
    f.write(
        "codex/sessions/2026/12/21/rollout-b-p2.jsonl",
        &[
            meta("p2", &cwd, json!({ "history_base": { "thread_id": "p1", "end_byte_offset": bytes } })),
            message("user", "After"),
            message("assistant", "Done."),
        ],
    );
    let found = f.look();
    let chat = found.places[0].chats.iter().find(|c| c.id == "p2").unwrap();
    assert_eq!(told(&read(chat).unwrap().items), ["user: Before", "agent: Yes.", "user: After", "agent: Done."]);
}

/// Older versions of Codex wrote only what the model was sent. Newer ones add to the same file.
#[test]
fn a_codex_chat_carried_on_after_an_update_keeps_its_first_questions() {
    let f = Folder::new("codex-updated");
    let cwd = f.project();
    f.write(
        "codex/sessions/2026/12/20/rollout-a-x1.jsonl",
        &[
            meta("x1", &cwd, json!({})),
            message("user", "Before the update"),
            message("assistant", "Yes."),
            message("user", "After it"),
            ev(json!({ "type": "user_message", "message": "After it" })),
            message("assistant", "Done."),
        ],
    );
    assert_eq!(
        told(&read(&f.only()).unwrap().items),
        ["user: Before the update", "agent: Yes.", "user: After it", "agent: Done."]
    );
    // What the model is sent for a picture isn't what the event says.
    f.write(
        "codex/sessions/2026/12/20/rollout-a-x1.jsonl",
        &[
            meta("x1", &cwd, json!({})),
            message("user", "Before the update"),
            message("assistant", "Yes."),
            message("user", "<image>\n</image>"),
            ev(json!({ "type": "user_message", "message": "", "images": ["data:image/png;base64,AAAA"] })),
            message("assistant", "A clock."),
        ],
    );
    assert_eq!(
        told(&read(&f.only()).unwrap().items),
        ["user: Before the update", "agent: Yes.", "user: (A picture)", "agent: A clock."]
    );
}

#[test]
fn only_real_chats_are_offered_and_a_bad_file_stops_nothing() {
    let f = Folder::new("odd");
    let cwd = f.project();
    let ask = |entry: &str| with(rec(&cwd, "a", None, "user", json!("hi")), json!({ "entrypoint": entry }));
    f.write("claude/projects/-p/good.jsonl", &[ask("cli")]);
    f.write("claude/projects/-p/script.jsonl", &[ask("sdk-cli")]);
    f.write("claude/projects/-p/empty.jsonl", &[]);
    f.write("claude/projects/-p/good/subagents/agent-1.jsonl", &[ask("cli")]);
    f.write(
        "codex/sessions/2026/1/1/rollout-e.jsonl",
        &[meta("e", &cwd, json!({ "source": "exec" })), message("user", "hi")],
    );
    f.write(
        "codex/sessions/2026/1/1/rollout-s.jsonl",
        &[meta("s", &cwd, json!({ "source": { "subagent": "review" } })), message("user", "hi")],
    );
    std::fs::write(f.0.join("claude/projects/-p/bad.jsonl"), b"\x00\xff not a chat\n{\"half\":").unwrap();
    std::fs::write(f.0.join("codex/sessions/2026/1/1/rollout-bad.jsonl.zst"), b"not packed").unwrap();
    // A chat cut off in the middle of a record keeps what came before.
    let mut half = std::fs::read(f.0.join("claude/projects/-p/good.jsonl")).unwrap();
    half.extend_from_slice(b"{\"type\":\"assist");
    std::fs::write(f.0.join("claude/projects/-p/good.jsonl"), half).unwrap();
    let found = f.look();
    assert_eq!(found.places.iter().flat_map(|p| &p.chats).map(|c| c.id.as_str()).collect::<Vec<_>>(), ["good"]);
    assert_eq!(found.unreadable, 1);
    assert_eq!(told(&read(&found.places[0].chats[0]).unwrap().items), ["user: hi"]);
}

#[test]
fn a_message_that_names_a_tag_stays_whole() {
    let f = Folder::new("names-a-tag");
    let cwd = f.project();
    let asked = "Why is there a <system-reminder> in my log? Please take it out of every file.";
    f.write("claude/projects/-p/s.jsonl", &[rec(&cwd, "a", None, "user", json!(asked))]);
    assert_eq!(told(&read(&f.only()).unwrap().items), [format!("user: {asked}")]);
}

#[test]
fn chats_group_by_project() {
    let home = Path::new("/home/ada");
    assert_eq!(project_of("/home/ada/work/site", Some(home)), "/home/ada/work/site");
    assert_eq!(project_of("/home/ada/work/site/.claude/worktrees/blue", Some(home)), "/home/ada/work/site");
    for none in ["", "/", "/home/ada", "/tmp/try"] {
        assert_eq!(project_of(none, Some(home)), "", "{none}");
    }
}

/// Codex writes each edit twice, first as asked for and then as done.
#[test]
fn a_codex_chat_with_many_edits_keeps_to_its_size() {
    let f = Folder::new("codex-edits");
    let cwd = f.project();
    let mut lines = vec![meta("x1", &cwd, json!({})), message("user", "Tidy every file")];
    for n in 0..300 {
        let (id, file) = (format!("c{n}"), format!("{cwd}/{n}.rs"));
        let patch = format!("*** Begin Patch\n*** Add File: {n}.rs\n+one\n*** End Patch\n");
        let content = format!("    let place = the_place_of(thing, {n});\n").repeat(400);
        lines.push(sent(json!({ "type": "custom_tool_call", "name": "apply_patch", "call_id": id, "input": patch })));
        lines.push(done(json!({ "type": "FileChange", "id": id, "status": "completed",
            "changes": { file: { "type": "add", "content": content } } })));
    }
    f.write("codex/sessions/2026/12/20/rollout-a-x1.jsonl", &lines);
    let kept: usize = read(&f.only())
        .unwrap()
        .items
        .iter()
        .map(|i| match i {
            Item::Tool { diffs, .. } => diffs.iter().map(|d| d.patch.len()).sum(),
            _ => 0,
        })
        .sum();
    assert!(kept <= 400_000, "a chat brings at most 400,000 bytes, this one brought {kept}");
}

fn everything(folder: &Path) -> Vec<(PathBuf, Vec<u8>, std::time::SystemTime)> {
    let mut out = Vec::new();
    for e in std::fs::read_dir(folder).unwrap().flatten() {
        if e.path().is_dir() {
            out.extend(everything(&e.path()));
        } else {
            out.push((e.path(), std::fs::read(e.path()).unwrap(), e.metadata().unwrap().modified().unwrap()));
        }
    }
    out.sort();
    out
}

#[test]
fn chats_come_in_once_and_the_originals_are_untouched() {
    let f = Folder::new("whole");
    let cwd = f.project();
    let now = crate::clock::now();
    let at = |ago: i64| {
        let (y, m, d) = crate::pull_requests::civil_from_days((now - ago).div_euclid(86_400));
        json!({ "timestamp": format!("{y}-{m:02}-{d:02}T00:00:00Z") })
    };
    f.write("claude/projects/-p/new.jsonl", &[with(rec(&cwd, "a", None, "user", json!("New one")), at(0))]);
    f.write("claude/projects/-p/old.jsonl", &[with(rec(&cwd, "a", None, "user", json!("Old one")), at(90 * 86_400))]);
    f.write(
        "claude/projects/-q/gone.jsonl",
        &[with(rec("/nowhere/at-all", "a", None, "user", json!("Lost one")), at(0))],
    );
    let before = [everything(&f.0.join("claude"))];

    let mut s = crate::tests::hermetic();
    s.bring_in.homes = Some(f.homes());
    s.open_settings(SettingsSection::BringIn);
    assert_eq!(
        s.bring_in.chosen.iter().map(|o| o.id.as_str()).collect::<Vec<_>>(),
        ["new"],
        "recent, and its folder is there"
    );
    s.choose_every_chat();
    assert_eq!(s.bring_in.chosen.len(), 3);
    s.choose_every_chat();
    assert!(s.bring_in.chosen.is_empty());
    s.choose_every_chat();
    s.bring_in_chats();
    assert!(s.bring_in.running.is_none());
    assert_eq!(s.bring_in.ended.as_ref().unwrap().brought, 3);
    assert_eq!([everything(&f.0.join("claude"))], before);

    let named = |s: &Molly, title: &str| s.threads.iter().position(|t| t.title == title).unwrap();
    let new = &s.threads[named(&s, "New one")];
    let project = s.projects.iter().find(|p| p.path == cwd).unwrap().id;
    assert_eq!(
        (new.project, new.settled, new.cwd.as_deref(), new.unread),
        (Some(project), false, Some(cwd.as_str()), false)
    );
    assert!(new.is_theirs(), "its first message goes to a copy");
    assert!(matches!(new.items.last(), Some(Item::Notice { text, .. }) if text.contains("in a copy")));
    assert!(s.threads[named(&s, "Old one")].settled);
    let lost = &s.threads[named(&s, "Lost one")];
    assert_eq!((lost.project, lost.cwd.as_deref()), (None, Some("/nowhere/at-all")));
    assert!(matches!(lost.items.last(), Some(Item::Notice { text, .. }) if text.contains("folder can’t be found")));

    // Carrying on gives the chat a session of its own. The original is still known.
    let at = named(&s, "New one");
    s.threads[at].session_id = Some("copy".into());
    assert!(!s.threads[at].is_theirs());
    s.look_for_chats();
    let found = s.bring_in.found.as_ref().unwrap();
    assert_eq!((found.places.len(), found.had), (0, 3));
    let count = s.threads.len();
    s.bring_in_chats();
    assert_eq!(s.threads.len(), count);
    // Saved with the chat, so a restart knows too.
    let saved: Thread = serde_json::from_str(&serde_json::to_string(&s.threads[at]).unwrap()).unwrap();
    assert_eq!(saved.brought_from, Some(Origin { agent: "claude".into(), id: "new".into() }));
}

#[test]
fn an_unfinished_tool_isnt_running() {
    let f = Folder::new("unfinished");
    let cwd = f.project();
    f.write(
        "claude/projects/-p/s.jsonl",
        &[
            rec(&cwd, "a", None, "user", json!("go")),
            rec(
                &cwd,
                "b",
                Some("a"),
                "assistant",
                json!([{ "type": "tool_use", "id": "t", "name": "Bash", "input": { "command": "sleep 9" } }]),
            ),
        ],
    );
    assert!(matches!(read(&f.only()).unwrap().items[1], Item::Tool { state: ToolState::Stopped, .. }));
}

#[test]
fn a_message_queued_just_before_quitting_comes_in() {
    let f = Folder::new("queued-last");
    let cwd = f.project();
    f.write(
        "claude/projects/-p/s.jsonl",
        &[
            rec(&cwd, "a", None, "user", json!("Fix the clock")),
            rec(&cwd, "b", Some("a"), "assistant", json!("Looking.")),
            json!({ "type": "attachment", "uuid": "c", "parentUuid": "b", "isSidechain": false,
                "attachment": { "type": "queued_command", "prompt": "and the date", "commandMode": "prompt" } }),
        ],
    );
    assert_eq!(told(&read(&f.only()).unwrap().items), ["user: Fix the clock", "agent: Looking.", "user: and the date"]);
}

#[test]
fn a_record_written_twice_shows_once() {
    let f = Folder::new("written-twice");
    let cwd = f.project();
    let asked = rec(&cwd, "a", None, "user", json!("one"));
    let answered = rec(&cwd, "b", Some("a"), "assistant", json!("first"));
    f.write(
        "claude/projects/-p/s.jsonl",
        &[asked.clone(), answered.clone(), asked, answered, rec(&cwd, "c", Some("b"), "user", json!("two"))],
    );
    assert_eq!(told(&read(&f.only()).unwrap().items), ["user: one", "agent: first", "user: two"]);
}

/// An agent that was killed while writing goes on right after the half it left.
#[test]
fn a_record_after_one_that_was_cut_off_still_reads() {
    let f = Folder::new("cut-off");
    let cwd = f.project();
    let half = |record: Value| {
        let text = record.to_string();
        let at = text.find("lost").unwrap();
        text[..at].to_owned()
    };
    let claude = [
        rec(&cwd, "a", None, "user", json!("one")),
        rec(
            &cwd,
            "b",
            Some("a"),
            "assistant",
            json!([{ "type": "text", "text": "kept" }, { "type": "text", "text": "lost" }]),
        ),
        rec(&cwd, "c", Some("a"), "user", json!([{ "type": "text", "text": "two" }])),
        rec(&cwd, "d", Some("c"), "assistant", json!("second")),
    ];
    let codex = [
        meta("x1", &cwd, json!({})),
        message("user", "one"),
        message("assistant", "lost"),
        message("user", "two"),
        message("assistant", "second"),
    ];
    for (path, records, cut) in [
        ("claude/projects/-p/s.jsonl", claude.as_slice(), 1),
        ("codex/sessions/2026/12/20/rollout-a-x1.jsonl", codex.as_slice(), 2),
    ] {
        let file = f.write(path, &[]);
        let text: String = records
            .iter()
            .enumerate()
            .map(|(n, r)| if n == cut { half(r.clone()) } else { format!("{r}\n") })
            .collect();
        std::fs::write(file, text).unwrap();
    }
    let found = f.look();
    let chats: Vec<_> = found.places.iter().flat_map(|p| &p.chats).collect();
    assert_eq!(chats.len(), 2);
    for chat in chats {
        assert_eq!(told(&read(chat).unwrap().items), ["user: one", "user: two", "agent: second"], "{}", chat.agent);
    }
}

/// Codex's editor extensions put what's open in the editor before what the person wrote.
#[test]
fn a_codex_chat_from_an_editor_has_only_the_persons_words() {
    let f = Folder::new("codex-editor");
    let cwd = f.project();
    let from_editor = "# Context from my IDE setup:\n\n## Active file: clock.rs\n\n## Open tabs:\n- clock.rs: src/clock.rs\n\n## My request for Codex:\nFix the clock\n";
    let own = "# Notes\n## My plan\nWrite it down";
    for (id, told_too) in [("x1", true), ("x2", false)] {
        let mut lines = vec![meta(id, &cwd, json!({ "source": "vscode" }))];
        for text in [from_editor, own] {
            lines.push(message("user", text));
            if told_too {
                lines.push(ev(json!({ "type": "user_message", "message": text })));
            }
            lines.push(message("assistant", "Done."));
        }
        f.write(&format!("codex/sessions/2026/12/20/rollout-a-{id}.jsonl"), &lines);
    }
    let found = f.look();
    let chats: Vec<_> = found.places.iter().flat_map(|p| &p.chats).collect();
    assert_eq!(chats.len(), 2);
    for chat in chats {
        assert_eq!(chat.title, "Fix the clock");
        let own = format!("user: {own}");
        assert_eq!(told(&read(chat).unwrap().items), ["user: Fix the clock", "agent: Done.", &own, "agent: Done."]);
    }
}
