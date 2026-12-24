//! Boards for the render matrix (`main.rs`): one chat getting a small app out the door.

use super::model::{Author, Board, CardId, End, Form, Heads, Kind, TextSize, Tone, View};
use super::{input, widget};
use crate::state::Molly;
use crate::thread::{ApprovalOption, ApprovalState, Item, OptionKind, Thread, ThreadStatus, ToolState};

const POSITIONING: &str = "# What Fathom is\nTide tables for people with small boats. Not a weather app, not a chart plotter.\n\nYou open it, you see when to leave, you close it.";
const HEADLINES: &str = "**Headlines**\n- Know when to leave\n- The tide, and nothing else\n- Every harbour, offline";
const PRICE: &str = "Two people asked for a yearly price. Nobody asked for a trial.";
const DAY: &str = "**Thursday, 9:00**\n- [x] Pick the hero picture\n- [x] Freeze the build\n- [ ] Send the mail to the beta list\n- [ ] Answer every reply until noon";
const PLAN: &str = "# How we launch\nThe app goes out on **Thursday**, to the beta list first. Everyone else hears about it once the first questions are answered.\n\n## Before\n- [x] Pick the hero picture\n- [x] Freeze the build\n- [ ] Ask the harbour office about their list\n- [ ] Read the mail out loud once\n\n## On the day\n1. Send the mail at nine\n2. Answer every reply until noon\n3. Post in the sailing forum\n\n> Know when to leave. The tide, and nothing else.\n\nThe list is one file, `harbour.json`, so anyone can check it:\n```json\n{ \"name\": \"Whitby\", \"high\": \"06:42\" }\n```\nWhat we learn goes in [the log](https://example.com/log).";
const LATER: &str = "Later: a lock screen view, and `harbour.json` as a public file.";

/// A chat with a few others beside it, each doing something else.
fn chats(s: &mut Molly) {
    let now = crate::thread::now_secs();
    let rows: [(&str, &str, &str, &str, u64); 4] = [
        (
            "Launch Fathom 1.0",
            "claude",
            "Get the launch ready for Thursday",
            "The board has the plan for the week. The one thing still open is the price.",
            240,
        ),
        (
            "Write the release notes",
            "codex",
            "Draft the release notes from the merged changes",
            "Drafting the notes from the merged changes.",
            90,
        ),
        ("Sign the Mac build", "claude", "Sign and notarize the build", "Ready to upload it.", 30),
        (
            "Shorten the first run",
            "claude",
            "Cut the first run to two steps",
            "The first run is down to two steps.",
            7_400,
        ),
    ];
    for (i, (title, agent, asked, answer, ago)) in rows.into_iter().enumerate() {
        let mut t = Thread::new(i + 1, title.into(), None);
        t.provider = agent.into();
        t.push(Item::User { text: asked.into(), attachments: Vec::new(), context: Vec::new(), checkpoint: None });
        t.push(Item::Assistant { text: answer.into() });
        t.updated_at = now.saturating_sub(ago);
        s.threads.push(t);
    }
    s.next_thread_id = rows.len() + 1;
    works(&mut s.threads[1], "changelog.md");
    asks(&mut s.threads[2], "xcrun notarytool submit Fathom.zip --wait");
    s.open_chat(1);
}

fn works(t: &mut Thread, on: &str) {
    t.status = ThreadStatus::Working;
    t.turn_since = Some(crate::clock::now() - 74);
    t.push(Item::Tool {
        id: "read".into(),
        name: "Read".into(),
        summary: on.into(),
        state: ToolState::Running,
        output: String::new(),
        diffs: Vec::new(),
        steps: Vec::new(),
    });
}

fn asks(t: &mut Thread, command: &str) {
    t.status = ThreadStatus::Waiting;
    t.push(Item::Approval {
        request_id: "run".into(),
        tool: "Bash".into(),
        summary: command.into(),
        detail: String::new(),
        state: ApprovalState::Pending,
        options: vec![
            ApprovalOption::new("allow", "", OptionKind::AllowOnce),
            ApprovalOption::new("always", "", OptionKind::AllowAlways),
            ApprovalOption::new("deny", "", OptionKind::RejectOnce),
        ],
        diffs: Vec::new(),
        choice: None,
    });
}

/// Puts `kinds` one under another from `[x, y]`, each `w` wide.
fn stack(b: &mut Board, [x, mut y]: [f32; 2], w: f32, kinds: Vec<Kind>) {
    for kind in kinds {
        let h = match &kind {
            Kind::Chat { .. } => 64.0,
            Kind::File { path } if input::is_picture(path) => (w * 0.64).round(),
            _ => super::cards::natural_height(&kind, w).unwrap_or(super::model::MIN_H),
        };
        b.add(kind, [x, y, w, h], Author::You);
        y += h + super::model::GAP;
    }
}

fn picture() -> Kind {
    let path = std::env::current_dir().unwrap_or_default().join("packaging/backgrounds/bradford-coast-of-labrador.jpg");
    Kind::File { path: path.to_string_lossy().into_owned() }
}

fn launch(b: &mut Board) {
    b.open = true;
    stack(b, [0.0, 0.0], 264.0, vec![Kind::note(POSITIONING), Kind::note(HEADLINES), Kind::note(PRICE)]);
    stack(b, [288.0, 0.0], 320.0, vec![picture(), Kind::Widget(widget::sample_pricing())]);
    let before = b.last;
    stack(
        b,
        [648.0, 40.0],
        272.0,
        vec![Kind::note(DAY), Kind::Chat { chat: 2 }, Kind::Chat { chat: 3 }, Kind::Chat { chat: 4 }],
    );
    stack(b, [936.0, 40.0], 280.0, vec![Kind::Widget(widget::sample_launch())]);
    let week = b.cards.iter().map(|c| c.id).filter(|&id| id > before).collect();
    b.group("Launch week".into(), &week, Author::You);
    stack(b, [632.0, 448.0], 304.0, vec![Kind::note(LATER)]);
    b.tidy();
}

pub(crate) fn board(s: &mut Molly) {
    chats(s);
    launch(&mut s.threads[0].board);
}

/// A plan drawn out: words on the page, shapes, arrows, a pen's line and a drawing.
fn sketch(b: &mut Board) {
    b.open = true;
    let mut put = |kind: Kind, [x, y, w, h]: [f32; 4], tone| -> CardId {
        let w =
            if let Kind::Text { text, size } = &kind { super::cards::page::text_width(text, *size, 640.0) } else { w };
        let id = b.add(kind, [x, y, w, h], Author::Agent).unwrap_or_default();
        if let Some(c) = b.get_mut(id) {
            c.tone = tone;
        }
        id
    };
    let words = |text: &str, size| Kind::Text { text: text.into(), size };
    let shape = |form, text: &str| Kind::Shape { form, text: text.into() };
    let arrow = |from, to, text: &str, heads| Kind::Arrow {
        from: End::Card(from),
        to: End::Card(to),
        text: text.into(),
        heads,
    };
    put(words("From idea to harbour", TextSize::Huge), [0.0, 0.0, 0.0, 0.0], Tone::Plain);
    put(words("What has to be true before Fathom ships", TextSize::Medium), [4.0, 92.0, 0.0, 0.0], Tone::Plain);
    let idea = put(shape(Form::Oval, "Idea"), [0.0, 168.0, 152.0, 96.0], Tone::Yellow);
    let build = put(shape(Form::Box, "Build the app"), [240.0, 168.0, 176.0, 96.0], Tone::Blue);
    let ready = put(shape(Form::Diamond, "Ready?"), [512.0, 144.0, 168.0, 144.0], Tone::Purple);
    let ship = put(shape(Form::Box, "Ship on Thursday"), [784.0, 168.0, 176.0, 96.0], Tone::Green);
    let why = put(
        Kind::note("**Why it waits**\nThe price is still open. Two people asked for a yearly one."),
        [240.0, 368.0, 264.0, 0.0],
        Tone::Pink,
    );
    let chat = put(Kind::Chat { chat: 3 }, [640.0, 360.0, 320.0, 216.0], Tone::Plain);
    put(arrow(idea, build, "", Heads::End), [0.0; 4], Tone::Plain);
    put(arrow(build, ready, "", Heads::End), [0.0; 4], Tone::Plain);
    put(arrow(ready, ship, "yes", Heads::End), [0.0; 4], Tone::Green);
    put(arrow(ready, why, "not yet", Heads::End), [0.0; 4], Tone::Pink);
    put(arrow(ship, chat, "", Heads::Both), [0.0; 4], Tone::Plain);
    let wave: Vec<[f32; 2]> = (0..60)
        .map(|i| {
            let t = i as f32 / 59.0;
            [328.0 + 196.0 * t, 72.0 + 3.5 * (t * 17.0).sin()]
        })
        .collect();
    if let Some((path, r)) = super::cards::page::ink_from(&wave) {
        put(Kind::Ink { path }, r, Tone::Green);
    }
    put(
        Kind::Drawing { svg: TIDE.into(), title: "The tide on Thursday".into() },
        [0.0, 336.0, 208.0, 130.0],
        Tone::Plain,
    );
    b.tidy();
}

const TIDE: &str = r#"<svg viewBox="0 0 320 200" xmlns="http://www.w3.org/2000/svg">
<path d="M0 130 C40 60 80 60 120 120 S200 190 240 120 S300 60 320 80 V200 H0 Z" fill="var(--blue)" opacity=".18"/>
<path d="M0 130 C40 60 80 60 120 120 S200 190 240 120 S300 60 320 80" fill="none" stroke="var(--blue)" stroke-width="4" stroke-linecap="round"/>
<circle cx="66" cy="79" r="7" fill="var(--yellow)"/>
<path d="M0 176 H320" stroke="var(--muted)" stroke-width="1.500" stroke-dasharray="4 6"/></svg>"#;

pub(crate) fn sketched(s: &mut Molly) {
    chats(s);
    sketch(&mut s.threads[0].board);
}

/// Chats in every state they can be in on a board.
pub(crate) fn chat_cards(s: &mut Molly) {
    chats(s);
    s.threads[3].push(Item::User {
        text: "What did you cut?".into(),
        attachments: Vec::new(),
        context: Vec::new(),
        checkpoint: None,
    });
    s.threads[3].push(Item::Assistant { text: "The first run is down to **two steps**:\n\n- Choose a folder\n- Connect an agent\n\nEverything else moved to Settings, where it can be changed at any time. The tour is gone too: nobody finished it, and the empty screens already say what to do.\n\nI kept the old flow behind `--long-setup` until the release.".into() });
    let b = &mut s.threads[0].board;
    b.open = true;
    for (chat, at) in [
        (4, [0.0, 0.0, 320.0, 248.0]),
        (3, [344.0, 0.0, 320.0, 248.0]),
        (2, [688.0, 0.0, 320.0, 248.0]),
        (super::cards::chat::NEW, [0.0, 272.0, 320.0, 160.0]),
        (3, [344.0, 272.0, 320.0, 64.0]),
        (99, [344.0, 360.0, 320.0, 64.0]),
        (4, [688.0, 272.0, 320.0, 152.0]),
    ] {
        b.add(Kind::Chat { chat }, at, Author::You);
    }
    b.tidy();
}

pub(crate) fn chat_list(s: &mut Molly) {
    chat_cards(s);
    input::find_chat(s, Some(1));
}

/// The sketch with one thing after another being done to it.
pub(crate) fn sketch_pen(s: &mut Molly) {
    sketched(s);
    s.boards.entry(Some(1)).or_default().tool = input::Tool::Pen;
}

/// One thing in the sketch picked, with a plus where the next one can go.
pub(crate) fn sketch_next(s: &mut Molly) {
    sketched(s);
    let ship = s.threads[0].board.cards.iter().filter(|c| matches!(c.kind, Kind::Shape { .. })).map(|c| c.id).max();
    s.boards.entry(Some(1)).or_default().selected = ship.into_iter().collect();
}

pub(crate) fn sketch_picked(s: &mut Molly) {
    sketched(s);
    let ids = s.threads[0].board.cards.iter().filter(|c| matches!(c.kind, Kind::Shape { .. })).map(|c| c.id).collect();
    s.boards.entry(Some(1)).or_default().selected = ids;
    s.overlay = Some(crate::state::Overlay::BoardStyle);
}

/// A sample page as a design, with the picture of it in place: scenes start no browser.
fn page(s: &Molly, name: &str, size: [f32; 2]) -> Option<crate::design::PageId> {
    let from = std::env::current_dir().ok()?.join("src/design/samples");
    let page = s.designs.store.keep(&std::fs::read_to_string(from.join(format!("{name}.html"))).ok()?).ok()?;
    if let Ok(png) = std::fs::read(from.join(format!("{name}.png"))) {
        s.designs.store.keep_picture(&page, size, &png);
    }
    Some(page)
}

/// A page being designed: the desktop one, the phone's, and what someone thinks of them.
pub(crate) fn designs(s: &mut Molly) {
    chats(s);
    s.settings.design = true;
    let (desktop, phone) = (page(s, "fathom", crate::design::DESKTOP), page(s, "fathom-phone", crate::design::PHONE));
    let b = &mut s.threads[0].board;
    b.open = true;
    let mut put = |kind: Kind, r: [f32; 4], by| b.add(kind, r, by).unwrap_or_default();
    let design = |page, title: &str| Kind::Design { page, title: title.into(), was: Vec::new() };
    let large = put(design(desktop, "Fathom, first page"), [0.0, 0.0, 1280.0, 800.0], Author::Agent);
    put(design(phone, "Fathom on a phone"), [1360.0, 0.0, 390.0, 844.0], Author::Agent);
    let words = Kind::note(
        "**The tide first**\nThe next high water is what people open this for. Make it the largest thing here.",
    );
    let note = put(words, [1840.0, 40.0, 320.0, 120.0], Author::You);
    put(
        Kind::Arrow { from: End::Card(note), to: End::Card(large + 1), text: String::new(), heads: Heads::End },
        [0.0; 4],
        Author::You,
    );
    b.tidy();
    b.view = Some(View { scale: 0.4, x: 1_080.0, y: 440.0 });
}

pub(crate) fn design_picked(s: &mut Molly) {
    designs(s);
    s.boards.entry(Some(1)).or_default().selected = [1].into();
}

pub(crate) fn design_adjust(s: &mut Molly) {
    design_picked(s);
    s.overlay = Some(crate::state::Overlay::BoardAdjust);
}

pub(crate) fn design_menu(s: &mut Molly) {
    design_picked(s);
    if let Some(Kind::Design { page: Some(page), was, .. }) = s.threads[0].board.get_mut(1).map(|c| &mut c.kind) {
        was.push(page.clone());
    }
    s.overlay = Some(crate::state::Overlay::BoardMore);
}

pub(crate) fn design_versions(s: &mut Molly) {
    design_menu(s);
    s.overlay = Some(crate::state::Overlay::BoardVersions);
}

/// A design nobody has made yet, and one the agent is at.
pub(crate) fn design_wish(s: &mut Molly) {
    chats(s);
    s.settings.design = true;
    works(&mut s.threads[0], "docs/launch.md");
    let b = &mut s.threads[0].board;
    b.open = true;
    let none = || Kind::Design { page: None, title: String::new(), was: Vec::new() };
    b.add(none(), [0.0, 0.0, 820.0, 640.0], Author::You);
    let asked = b.add(none(), [880.0, 0.0, 390.0, 640.0], Author::You).unwrap_or_default();
    b.view = Some(View { scale: 0.75, x: 640.0, y: 320.0 });
    s.boards.entry(Some(1)).or_default().asked.insert(asked);
}

pub(crate) fn empty(s: &mut Molly) {
    chats(s);
    s.threads[0].board.open = true;
}

pub(crate) fn selected(s: &mut Molly) {
    board(s);
    let ids = s.threads[0].board.cards.iter().take(2).map(|c| c.id).collect();
    s.boards.entry(Some(1)).or_default().selected = ids;
}

/// A longer note, on a page of its own.
pub(crate) fn note_page(s: &mut Molly) {
    board(s);
    let b = &mut s.threads[0].board;
    let kind = Kind::note(PLAN);
    let id = b.add(kind, [0.0, 700.0, 264.0, 40.0], Author::You);
    b.tidy();
    if let Some(id) = id {
        super::paper::open(s, Some(1), id);
    }
}

/// All of a plan attached to the message being written.
pub(crate) fn attached(s: &mut Molly) {
    sketched(s);
    // Attached before a first frame has said what the system's colours are.
    s.settings.color_mode = crate::state::ColorMode::Dark;
    let key = Some(1);
    s.sync_draft();
    super::input::select_all(s, key);
    super::input::use_in_chat(s, key);
    s.composer = rune::TextEdit::new("Build the first screen from this.");
}

pub(crate) fn new_chat(s: &mut Molly) {
    chats(s);
    s.start_new_chat();
    s.new_board.open = true;
    stack(
        &mut s.new_board,
        [0.0, 0.0],
        264.0,
        vec![Kind::note("Ask about the harbour list before anything else"), Kind::note(HEADLINES)],
    );
    stack(&mut s.new_board, [280.0, 0.0], 304.0, vec![picture()]);
}

pub(crate) fn working(s: &mut Molly) {
    board(s);
    works(&mut s.threads[0], "docs/launch.md");
}

pub(crate) fn question(s: &mut Molly) {
    board(s);
    asks(&mut s.threads[0], "bun run release --dry-run");
}

/// As many as anybody would, from close enough to read.
pub(crate) fn many(s: &mut Molly) {
    chats(s);
    crowd(&mut s.threads[0].board);
}

pub(crate) fn crowd(b: &mut Board) {
    b.open = true;
    let notes = [POSITIONING, HEADLINES, PRICE, DAY, LATER];
    for column in 0..20 {
        let kinds = (0..15).map(|row| {
            if (column + row) % 7 == 3 {
                Kind::Chat { chat: 2 + row % 3 }
            } else {
                Kind::note(notes[(column * 3 + row) % notes.len()])
            }
        });
        stack(b, [column as f32 * 256.0, (column % 3) as f32 * 24.0], 240.0, kinds.collect());
    }
    b.tidy();
    b.view = Some(View { scale: 1.0, x: 1_200.0, y: 700.0 });
}

/// A hundred things in groups, all of them in sight.
pub(crate) fn far(s: &mut Molly) {
    chats(s);
    let b = &mut s.threads[0].board;
    b.open = true;
    let groups: [(&str, [&str; 5]); 8] = [
        (
            "Harbours",
            [
                "Whitby: ask the harbour office for next year's list",
                "Falmouth sends theirs in March",
                "**Missing**\n- Lerwick\n- Oban\n- Fishguard",
                "Every name as the harbour writes it",
                "Who checks the French ones?",
            ],
        ),
        (
            "First run",
            [
                "# Two steps\nChoose a harbour, see the tide. Everything else is in Settings.",
                "No account",
                "Ask for the place only when it's needed",
                "The tour is gone: nobody finished it",
                "What does it say with no signal?",
            ],
        ),
        (
            "Price",
            [
                PRICE,
                "**Yearly, 24**\nNo trial, and a refund for a month.",
                "What do sailing clubs pay?",
                "The shop takes 15%",
                "Ask Mara about the tax",
            ],
        ),
        (
            "The page",
            [
                POSITIONING,
                HEADLINES,
                "The hero picture is too dark on a phone",
                "A film of the tide coming in, ten seconds, no sound",
                "Say what it isn't",
            ],
        ),
        (
            "Launch week",
            [
                DAY,
                "9:00 Upload the build\n9:30 Send the mail\n10:00 Answer every reply",
                "The sailing forum allows one post a week",
                "Who watches the crash reports?",
                "Cake",
            ],
        ),
        (
            "What people said",
            [
                "\u{201c}I only want to know when to leave.\u{201d}",
                "\u{201c}The numbers are too small in the sun.\u{201d}",
                "\u{201c}Does it work in the Solent?\u{201d}",
                "Four of eleven looked for a map first",
                "Two asked for a watch app",
            ],
        ),
        (
            "Later",
            [LATER, "Wind, but only as one word", "Tides on a watch", "Share a day with the crew", "Moon and springs"],
        ),
        (
            "Not doing",
            [
                "A weather app",
                "A chart plotter",
                "Ads",
                "Anything that needs an account",
                "A second colour for low water, it reads as a warning",
            ],
        ),
    ];
    for (n, (title, notes)) in groups.into_iter().enumerate() {
        let (x, y) = ((n % 4) as f32 * 872.0, (n / 4) as f32 * 760.0);
        let before = b.last;
        for column in 0..3 {
            let mut kinds: Vec<Kind> =
                (0..4).map(|row| Kind::note(notes[(column * 4 + row + column) % notes.len()])).collect();
            match (title, column) {
                ("The page", 1) => kinds = vec![picture(), Kind::Widget(widget::sample_pricing())],
                ("Launch week", 2) => {
                    kinds = vec![Kind::Chat { chat: 2 }, Kind::Chat { chat: 3 }, Kind::Chat { chat: 4 }]
                }
                _ => {}
            }
            stack(b, [x + column as f32 * 264.0, y], 240.0, kinds);
        }
        let all: std::collections::BTreeSet<CardId> = b.cards.iter().map(|c| c.id).filter(|&id| id > before).collect();
        if title == "What people said" {
            for c in b.cards.iter_mut().filter(|c| all.contains(&c.id)) {
                c.tone = Tone::Yellow;
            }
        }
        b.group(title.into(), &all, Author::You);
    }
    b.tidy();
    b.view = Some(View { scale: 0.26, x: 1_700.0, y: 760.0 });
}

/// What an agent lays out in one call, beside a note the person had there.
pub(crate) fn agent(s: &mut Molly) {
    chats(s);
    let b = &mut s.threads[0].board;
    b.open = true;
    stack(b, [-132.0, -60.0], 264.0, vec![Kind::note(PRICE)]);
    b.tidy();
    asked_of_the_agent(
        s,
        serde_json::json!([
            { "do": "group", "title": "Before Thursday", "as": "now" },
            { "do": "note", "text": "**Price**\nYearly, 24. No trial.", "into": "now" },
            { "do": "note", "text": "- [ ] Send the mail to the beta list\n- [ ] Freeze the build", "into": "now" },
            { "do": "chat", "chat": 3, "into": "now" },
            { "do": "group", "title": "The day itself", "as": "day" },
            { "do": "note", "text": "9:00 Upload the build\n9:30 Send the mail\n10:00 Answer every reply", "into": "day" },
            { "do": "chat", "chat": 2, "into": "day" },
            { "do": "group", "title": "After", "as": "later" },
            { "do": "note", "text": LATER, "into": "later" },
        ]),
    );
}

/// The agent adds notes past the edge of a board that's open somewhere else.
pub(crate) fn news(s: &mut Molly) {
    board(s);
    s.threads[0].board.view = Some(View { scale: 1.0, x: 200.0, y: 280.0 });
    let mut x = 2_136;
    asked_of_the_agent(
        s,
        serde_json::json!([PRICE, LATER, DAY].map(|text| {
            x += 264;
            serde_json::json!({ "do": "note", "text": text, "x": x, "y": 0 })
        })),
    );
}

/// The agent waits to be allowed to take notes the person made.
pub(crate) fn agent_asks(s: &mut Molly) {
    board(s);
    s.threads[0].board.open = false;
    asked_of_the_agent(
        s,
        serde_json::json!([{ "do": "remove", "ids": [2, 3] }, { "do": "set", "id": 1, "text": "# What Fathom is\nTide tables for small boats." }]),
    );
}

/// The same, asked on the open board beside those notes.
pub(crate) fn asks_here(s: &mut Molly) {
    agent_asks(s);
    s.threads[0].board.open = true;
}

/// Molly's own question on a board: it's about nothing there, so it stands on the chat box.
pub(crate) fn asks_first(s: &mut Molly) {
    board(s);
    crate::browser_agent::ask_once(&mut s.threads, 1);
}

fn asked_of_the_agent(s: &mut Molly, edits: serde_json::Value) {
    let (call, _) = crate::browser_agent::Call::new(1, "board_edit", serde_json::json!({ "edits": edits }));
    s.agent_board_edit(call, None);
}
