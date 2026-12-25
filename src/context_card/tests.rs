use rune::{Env, Key, KeyEvent, Mods, Runtime};
use serde_json::json;

use super::*;
use crate::shell::view;
use crate::thread::{Item, Usage};

/// Trimmed from what Claude Code 2.1.354 answered in an empty folder.
fn claude_answer() -> serde_json::Value {
    json!({
        "categories": [
            { "id": "system_prompt", "name": "System prompt", "tokens": 2712, "kind": "used" },
            { "id": "system_tools", "name": "System tools", "tokens": 13494, "kind": "used" },
            { "id": "mcp_tools", "name": "MCP tools", "tokens": 646, "kind": "used" },
            { "id": "mcp_instructions", "name": "MCP instructions", "tokens": 1109, "kind": "used" },
            { "id": "mcp_tools_deferred", "name": "MCP tools (deferred)", "tokens": 9120, "kind": "deferred", "isDeferred": true },
            { "id": "custom_agents", "name": "Custom agents", "tokens": 282, "kind": "used" },
            { "id": "memory_files", "name": "Memory files", "tokens": 460, "kind": "used" },
            { "id": "skills", "name": "Skills", "tokens": 9966, "kind": "used" },
            { "id": "messages", "name": "Messages", "tokens": 6935, "kind": "used" },
            { "id": "autocompact_buffer", "name": "Autocompact buffer", "tokens": 33000, "kind": "buffer" },
            { "id": "free_space", "name": "Free space", "tokens": 931396, "kind": "free" },
        ],
        "totalTokens": 35604, "maxTokens": 1000000, "rawMaxTokens": 1000000, "percentage": 4,
        "autoCompactThreshold": 967000, "isAutoCompactEnabled": true,
        "memoryFiles": [{ "path": "/w/CLAUDE.md", "type": "Project", "tokens": 460 }],
        "mcpTools": [
            { "name": "a", "serverName": "docs", "tokens": 246, "isLoaded": true },
            { "name": "b", "serverName": "docs", "tokens": 400, "isLoaded": true },
            { "name": "c", "serverName": "github", "tokens": 9120, "isLoaded": false },
        ],
        "messageBreakdown": { "toolResultTokens": 4100, "userMessageTokens": 900, "assistantMessageTokens": 0 },
    })
}

fn names(b: &Breakdown) -> Vec<(&str, u64)> {
    b.parts.iter().map(|p| (p.name.as_str(), p.tokens)).collect()
}

#[test]
fn claude_parts_are_only_what_the_context_holds() {
    let b = claude(&claude_answer()).unwrap();
    assert_eq!(
        names(&b),
        [
            ("System prompt", 2712),
            ("Built-in tools", 13494),
            ("MCP servers", 1755),
            ("Agents", 282),
            ("Memory files", 460),
            ("Skills", 9966),
            ("Messages", 6935)
        ]
    );
    assert_eq!(b.parts.iter().map(|p| p.tokens).sum::<u64>(), b.used);
    assert_eq!((b.used, b.size, b.compacts_at), (35604, 1_000_000, Some(967_000)));
    assert_eq!(b.parts.iter().filter(|p| p.goes).map(|p| p.name.as_str()).collect::<Vec<_>>(), ["Messages"]);
    let note = |name: &str| b.parts.iter().find(|p| p.name == name).unwrap().note.as_deref();
    assert_eq!(note("Memory files"), Some("w/CLAUDE.md 460"));
    assert_eq!(note("MCP servers"), Some("docs 646"));
    assert_eq!(note("Messages"), Some("Tool results 4.1k, your messages 900"));
    assert_eq!(note("Skills"), None);
}

#[test]
fn claude_answers_without_kinds_new_parts_and_nonsense_are_safe() {
    let mut old = claude_answer();
    for c in old["categories"].as_array_mut().unwrap() {
        c.as_object_mut().unwrap().remove("kind");
    }
    assert_eq!(claude(&old), claude(&claude_answer()));

    let mut new = claude_answer();
    new["categories"][5] = json!({ "id": "plans", "name": "Plans", "tokens": 700, "kind": "used" });
    assert!(claude(&new).unwrap().parts.iter().any(|p| p.name == "Plans"));

    new["isAutoCompactEnabled"] = json!(false);
    assert_eq!(claude(&new).unwrap().compacts_at, None);
    for bad in [json!(null), json!({}), json!({ "categories": [], "totalTokens": 5 }), json!({ "categories": "?" })] {
        assert_eq!(claude(&bad), None);
    }
}

#[test]
fn codex_is_split_only_when_its_counts_add_up() {
    let split = |last| codex(&json!({ "last": last, "modelContextWindow": 272000 }));
    let b = split(json!({ "inputTokens": 118300, "cachedInputTokens": 104900, "outputTokens": 6100, "reasoningOutputTokens": 4400, "totalTokens": 124400 })).unwrap();
    assert_eq!(names(&b), [("Reused from cache", 104900), ("Read new", 13400), ("Reasoning", 4400), ("Reply", 1700)]);
    assert!(b.parts.iter().all(|p| !p.goes));
    // No row for what there was none of.
    let plain = split(json!({ "inputTokens": 900, "cachedInputTokens": 0, "outputTokens": 100, "reasoningOutputTokens": 0, "totalTokens": 1000 })).unwrap();
    assert_eq!(names(&plain), [("Read new", 900), ("Reply", 100)]);
    // After compacting it sends a total with nothing behind it.
    assert_eq!(
        split(
            json!({ "inputTokens": 0, "cachedInputTokens": 0, "outputTokens": 0, "reasoningOutputTokens": 0, "totalTokens": 21000 })
        ),
        None
    );
    assert_eq!(split(json!({ "totalTokens": 21000 })), None);
}

#[test]
fn pi_and_muse_say_nothing_until_they_know() {
    let stats = json!({ "cost": 0.31, "contextUsage": { "tokens": 60000, "contextWindow": 200000, "percent": 30 } });
    assert_eq!(pi(&stats), Some(Usage { used: 60000, size: 200000, cost: Some((0.31, "USD".into())) }));
    assert_eq!(pi(&json!({ "contextUsage": { "tokens": null, "contextWindow": 200000 } })), None);
    assert_eq!(pi(&json!({ "cost": 0.0 })), None);
    assert_eq!(
        muse(&json!({ "usedTokens": 5000, "pressure": "normal" })),
        Some(Usage { used: 5000, size: 0, cost: None })
    );
    assert_eq!(muse(&json!({ "usedTokens": 0, "windowTokens": 9 })), None);
}

fn read(used: u64, size: u64) -> Reading {
    Reading::new(&Usage { used, size, cost: None }, &Context::default())
}

#[test]
fn the_ring_says_a_share_and_never_rounds_to_empty_or_full() {
    for (used, size, said) in [
        (148_000, 200_000, "74%"),
        (300, 200_000, "1%"),
        (199_900, 200_000, "99%"),
        (200_000, 200_000, "100%"),
        (209_000, 200_000, "104%"),
        (51_200, 0, "51k"),
    ] {
        assert_eq!(read(used, size).label(), said);
    }
    assert!(!read(159_999, 200_000).near() && read(160_000, 200_000).near() && !read(160_000, 0).near());
    assert_eq!(read(209_000, 200_000).left(), 0);
}

#[test]
fn counts_and_money_read_at_a_glance() {
    for (n, said) in [
        (0, "0"),
        (640, "640"),
        (1_000, "1k"),
        (2_712, "2.7k"),
        (9_949, "9.9k"),
        (9_990, "10k"),
        (153_400, "153k"),
        (999_499, "999k"),
        (999_600, "1M"),
        (1_240_000, "1.2M"),
    ] {
        assert_eq!(amount(n), said);
    }
    assert_eq!(money(&(0.417, "USD".into())), "$0.42");
    assert_eq!(money(&(0.004, "USD".into())), "<$0.01");
    assert_eq!(money(&(1.5, "EUR".into())), "1.50 EUR");
    // An agent that counts nothing isn't one that's free.
    let free = Reading::new(&Usage { used: 5, size: 10, cost: Some((0.0, "USD".into())) }, &Context::default());
    assert_eq!(free.cost, None);
}

#[test]
fn messages_left_come_from_this_chats_own_turns_once_there_are_enough() {
    let mut c = Context::default();
    let at = |c: &Context, used| Reading::new(&Usage { used, size: 200_000, cost: None }, c).messages();
    // The first turn brings the instructions and tools along, so it doesn't count.
    for used in [40_000, 44_000, 46_000] {
        c.turn_ended(used);
        assert_eq!(at(&c, used), None);
    }
    c.turn_ended(52_000);
    assert_eq!(at(&c, 52_000), Some(35)); // 148k at 4k each
    assert_eq!(at(&c, 152_000), Some(12));
    // A turn that added nothing is no measure either.
    c.turn_ended(52_000);
    assert_eq!(at(&c, 52_000), Some(35));
    // Compacted: what one message adds to a summary is still to be seen.
    c.moved(18_000);
    assert_eq!(at(&c, 18_000), None);
}

#[test]
fn what_came_since_the_parts_were_read_is_drawn_apart_and_compacting_forgets_them() {
    let mut c = Context::default();
    c.landed(claude(&claude_answer()).unwrap(), 35_604);
    c.turn_ended(35_604);
    let usage = |used| Usage { used, size: 1_000_000, cost: None };
    let r = Reading::new(&usage(40_604), &c);
    assert_eq!((r.since, r.added), (5_000, 5_000));
    assert_eq!(r.lengths().len(), r.parts.len() + 1);
    assert!((r.lengths().iter().sum::<f64>() - 40_604.0).abs() < 1e-3);
    // Codex lets go of a turn's reasoning: a little less isn't a compaction.
    c.moved(33_000);
    assert!(!Reading::new(&usage(33_000), &c).parts.is_empty());
    c.moved(9_000);
    let after = Reading::new(&usage(9_000), &c);
    assert!(after.parts.is_empty() && after.compacts_at.is_none() && after.added == 0);
    assert_eq!(after.lengths(), [9_000.0]);
}

proptest::proptest! {
    #[test]
    fn pieces_keep_their_order_and_end_where_the_total_does(
        lengths in proptest::collection::vec(0u32..90_000, 1..9), size in 1u32..1_000_000, line in 60.0f32..400.0
    ) {
        let lengths: Vec<f64> = lengths.into_iter().map(f64::from).collect();
        let used: f64 = lengths.iter().sum();
        let out = pieces(&lengths, f64::from(size), line, GAP);
        proptest::prop_assert_eq!(out.is_empty(), used == 0.0);
        let mut at = (0, 0.0f32);
        for (i, p) in out.iter().enumerate() {
            proptest::prop_assert_eq!(p.parts.start, at.0);
            proptest::prop_assert!(p.from >= at.1 - 0.01 && p.to > p.from && p.to <= line + 0.01, "{:?}", out);
            if i > 0 { proptest::prop_assert!((p.from - at.1 - GAP).abs() < 0.01); }
            at = (p.parts.end, p.to);
        }
        if used > 0.0 {
            proptest::prop_assert_eq!(at.0, lengths.len());
            let end = (used / f64::from(size).max(used)) as f32 * line;
            proptest::prop_assert!((at.1 - end).abs() < 2.1, "ends at {} not {end}", at.1);
        }
    }
}

/// A Claude chat with its parts read, on screen.
fn chat(fill: fn(&mut Thread), reduced: bool) -> Runtime<Molly> {
    let mut s = crate::tests::hermetic();
    let mut t = Thread::new(1, "Add a retry".into(), None);
    t.push(Item::Assistant { text: "Done.".into() });
    fill(&mut t);
    s.threads.push(t);
    s.active_thread = Some(1);
    let mut rt = Runtime::new(s, view, (1240.0, 780.0), Env::new(true, 1.0));
    rt.poll = Some(crate::poll);
    rt.set_system_reduced_motion(reduced);
    run(&mut rt, 2);
    rt
}

fn run(rt: &mut Runtime<Molly>, frames: usize) {
    for _ in 0..frames {
        rt.frame(1.0 / 60.0);
    }
}

fn rest_on(rt: &mut Runtime<Molly>, key: &str, frames: usize) {
    let (x, y) = rt.find(key).unwrap_or_else(|| panic!("{key} is on screen"));
    rt.pointer_move(x, y);
    run(rt, frames);
}

fn press(rt: &mut Runtime<Molly>, key: Key) {
    rt.key(KeyEvent { key, mods: Mods::default() });
    run(rt, 1);
}

fn grown(rt: &Runtime<Molly>) -> bool {
    rt.state.context_card.card.as_ref().is_some_and(|c| c.shown)
}

#[test]
fn the_card_opens_on_a_rest_and_not_in_passing() {
    let mut rt = chat(scenes::with_parts, false);
    rest_on(&mut rt, "context-ring-1", 3);
    rest_on(&mut rt, "rail-toggle", 20);
    assert!(rt.state.context_card.card.is_none());

    rest_on(&mut rt, "context-ring-1", 30);
    assert!(grown(&rt));
    // Down into the card, over a part, and out: it stays while the pointer is on either.
    rest_on(&mut rt, "context-part-6", 30);
    assert!(grown(&rt));
    assert_eq!(rt.state.context_card.card.as_ref().unwrap().hot, Some(6));
    rt.pointer_move(300.0, 600.0);
    run(&mut rt, 6);
    assert!(grown(&rt), "a moment outside is forgiven");
    run(&mut rt, 50);
    assert!(rt.state.context_card.card.is_none());
}

#[test]
fn the_ring_waits_until_the_context_fills_up_and_its_card_never_does() {
    let number = |rt: &Runtime<Molly>| rt.elements().iter().any(|e| e.key.as_deref() == Some("context-share-1"));
    for (fill, ring, says) in [
        (scenes::just_started as fn(&mut Thread), false, false),
        (scenes::with_parts, true, false),
        (scenes::near_limit, true, true),
    ] {
        let rt = chat(fill, true);
        assert_eq!((rt.find("context-ring-1").is_some(), number(&rt)), (ring, says));
    }
    let mut rt = chat(scenes::just_started, true);
    rt.update(|s, _| {
        s.open_palette();
        s.palette_query = rune::TextEdit::new("how full");
    });
    run(&mut rt, 2);
    let (x, y) = rt.find("cmd-context").expect("it is in ⌘K");
    rt.pointer_down(x, y);
    rt.pointer_up(x, y);
    run(&mut rt, 4);
    assert!(grown(&rt) && rt.find("context-ring-1").is_some());
    press(&mut rt, Key::Escape);
    run(&mut rt, 2);
    assert!(rt.state.context_card.card.is_none() && rt.find("context-ring-1").is_none());
}

#[test]
fn a_click_pins_it_escape_and_a_click_outside_close_it_and_it_stays_closed() {
    let mut rt = chat(scenes::with_parts, false);
    let (x, y) = rt.find("context-ring-1").unwrap();
    let click = |rt: &mut Runtime<Molly>, x, y| {
        rt.pointer_move(x, y);
        rt.pointer_down(x, y);
        rt.pointer_up(x, y);
        run(rt, 30);
    };
    click(&mut rt, x, y);
    rt.pointer_move(300.0, 600.0);
    run(&mut rt, 60);
    assert!(grown(&rt), "pinned");
    press(&mut rt, Key::Down);
    assert_eq!(rt.state.context_card.card.as_ref().unwrap().hot, Some(0));
    rt.pointer_move(x, y);
    press(&mut rt, Key::Escape);
    run(&mut rt, 90);
    assert!(rt.state.context_card.card.is_none(), "the pointer still on the ring doesn't open it again");
    // Escape gave the keys back to the ring.
    press(&mut rt, Key::Enter);
    run(&mut rt, 10);
    assert!(grown(&rt));
    click(&mut rt, 300.0, 600.0);
    run(&mut rt, 30);
    assert!(rt.state.context_card.card.is_none());
}

#[test]
fn it_belongs_to_the_chat_it_was_opened_on() {
    let mut rt = chat(scenes::with_parts, false);
    rest_on(&mut rt, "context-ring-1", 30);
    assert!(grown(&rt));
    rt.update(|s, _| {
        s.threads.push(Thread::new(2, "Another".into(), None));
        s.active_thread = Some(2);
    });
    run(&mut rt, 2);
    assert!(rt.state.context_card.card.is_none());
}

#[test]
fn reduce_motion_opens_and_closes_it_at_once() {
    let mut rt = chat(scenes::total_only, true);
    rest_on(&mut rt, "context-ring-1", 12);
    assert!(grown(&rt));
    press(&mut rt, Key::Escape);
    assert!(rt.state.context_card.card.is_none());
}

#[test]
fn compact_is_offered_only_when_it_would_run_and_help() {
    let mut s = crate::tests::hermetic();
    let mut t = Thread::new(1, "Chat".into(), None);
    scenes::near_limit(&mut t);
    s.threads.push(t);
    let offered = |s: &Molly| s.offers_compact(&s.threads[0], &reading(&s.threads[0]).unwrap());
    assert!(offered(&s));
    s.agents.fake_busy(1, "claude");
    assert!(!offered(&s), "a turn is running");
    s.agents.close(1);
    s.threads[0].usage.as_mut().unwrap().used = 60_000;
    assert!(!offered(&s), "there's plenty of room");
    s.threads[0].usage.as_mut().unwrap().used = 161_000;
    s.threads[0].session_id = None;
    assert!(!offered(&s), "nothing to compact yet");
}

/// One frame out of focus moves a window drawn by the processor to a slower way of drawing for good.
#[test]
fn it_never_blurs_where_the_processor_draws() {
    let mut rt = chat(scenes::with_parts, false);
    rt.set_renderer_kind(rune::RendererKind::Cpu);
    let blurred = |rt: &Runtime<Molly>| rt.elements().into_iter().any(|e| e.blur > 0.0);
    rest_on(&mut rt, "context-ring-1", 1);
    for _ in 0..90 {
        run(&mut rt, 1);
        assert!(!blurred(&rt));
    }
    assert!(grown(&rt));
    rt.pointer_move(5.0, 5.0);
    for _ in 0..90 {
        run(&mut rt, 1);
        assert!(!blurred(&rt));
    }
    assert!(!grown(&rt));
}
