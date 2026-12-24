//! The chat box in its harder states, for `--scene box-…`.

use crate::state::{InteractionMode, Molly, Overlay};
use crate::thread::{Attachment, ContextKind, ContextRef, Item, Thread, ThreadStatus};

/// A short chat with `provider`, open and with the keyboard in its box.
fn chat(s: &mut Molly, provider: &str, model: &str) {
    crate::scene_models(s);
    s.settings.backdrop.source = crate::backdrop::Source::Off;
    let mut t = Thread::new(1, "Tidy the checkout page".into(), None);
    t.provider = provider.into();
    t.push(Item::User {
        text: "The total jumps when a code is applied. Can you steady it?".into(),
        attachments: Vec::new(),
        context: Vec::new(),
        checkpoint: None,
    });
    t.push(Item::Assistant { text: "The total is laid out after the discount row, so it moves when the row arrives. I'll give the row its height from the start.".into() });
    s.threads.push(t);
    s.next_thread_id = 2;
    s.open_chat(1);
    s.draft_thread = Some(1);
    s.choose_model(model);
    write(s, "");
}

fn write(s: &mut Molly, words: &str) {
    s.composer = rune::TextEdit::new(words);
    s.composer.focused = true;
}

/// A turn in progress, for a harness that takes a message mid-turn when it's Codex.
fn work(s: &mut Molly) {
    s.threads[0].status = ThreadStatus::Working;
    let provider = s.threads[0].provider.clone();
    let access = (s.permission_for(s.asks(Some(s.threads[0].id)), s.composer_model()), s.mode == InteractionMode::Plan);
    s.threads[0].turn_access = Some(access);
    s.agents.scene_turn(1, &provider);
}

fn file(name: &str) -> Attachment {
    let picture = [".png", ".jpg"].iter().any(|end| name.ends_with(end));
    Attachment { path: format!("/tmp/{name}"), name: name.into(), image: picture.then(|| "image/png".into()) }
}

fn painting(name: &str) -> Attachment {
    let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("packaging/backgrounds").join(name);
    Attachment { path: path.to_string_lossy().into_owned(), name: name.into(), image: Some("image/jpeg".into()) }
}

/// A picture `w` by `h`, blue to orange, to see what a square keeps of it.
fn drawn(name: &str, w: u32, h: u32) -> Attachment {
    let path = std::env::temp_dir().join(name);
    let rgba: Vec<u8> = (0..h)
        .flat_map(|y| {
            (0..w).flat_map(move |x| {
                let at = ((x * 255 / w) as u8, (y * 255 / h) as u8);
                [60 + at.0 / 2, 110, 220 - at.1 / 2, 255]
            })
        })
        .collect();
    if let Some(png) = (rune::FramePixels { width: w, height: h, scale: 1.0, rgba: rgba.into() }).to_png() {
        let _ = std::fs::write(&path, png);
    }
    Attachment { path: path.to_string_lossy().into_owned(), name: name.into(), image: Some("image/png".into()) }
}

/// Part of a board, with its picture.
fn plan() -> ContextRef {
    ContextRef {
        picture: Some(drawn("plan.png", 640, 400).path),
        ..ContextRef::new(ContextKind::Board, "Checkout plan", "Board", "the plan")
    }
}

fn context() -> Vec<ContextRef> {
    let mut pick = ContextRef::new(
        ContextKind::Element,
        "button \"Apply code\"",
        "localhost:5173",
        "Element: button \"Apply code\"",
    );
    pick.note = "Keep it on one line".into();
    vec![
        pick,
        ContextRef::new(ContextKind::Selection, "Selected text", "docs.rs", "the selection"),
        ContextRef::new(ContextKind::Page, "Checkout", "localhost:5173", "the page"),
        ContextRef::new(ContextKind::PullRequest, "#482 Steady the checkout total", "acme/shop", "the pull request"),
        ContextRef::new(ContextKind::Annotation, "2 drawings", "localhost:5173", "drawings"),
        ContextRef::new(ContextKind::Terminal, "cargo test -p checkout", "zsh", "test output"),
        ContextRef::new(ContextKind::Diff, "total.rs:14-22", "src/checkout/total.rs", "+ let row = discount();"),
        ContextRef::new(ContextKind::File, "total.rs:14", "src/checkout/total.rs", "let row = discount();"),
    ]
}

/// One of everything a message can carry.
pub fn attachments(s: &mut Molly) {
    chat(s, "claude", "claude-opus-5-5");
    s.composer_files = vec![
        painting("heade-point-judith.jpg"),
        Attachment { path: "/tmp/checkout/".into(), ..file("checkout") },
        drawn("very-wide.png", 1600, 90),
        drawn("very-tall.png", 90, 1600),
        file("gone.png"),
        file("Checkout redesign - final.pdf"),
        file("quarterly-totals-2026-export-eu.csv"),
        file("quarterly-totals-2026-export-us.csv"),
        file("total.rs"),
        file("demo.mp4"),
        file("fonts.zip"),
        file("README"),
    ];
    write(s, "Match these, and keep the total where it is.");
}

fn log() -> String {
    (1..=212)
        .map(|n| format!("2026-12-24T09:{:02}:{:02}Z checkout[41]: retry {n} of 212, total 84.20\n", n / 60, n % 60))
        .collect()
}

/// A log pasted into the box, on its tile and opened.
pub fn long_paste(s: &mut Molly) {
    chat(s, "claude", "claude-opus-5-5");
    s.paste_into_composer(&rune::ClipboardContent::new(log()));
    write(s, "Why does this keep retrying?");
    s.open_chip(crate::state::ChipRef::Context(0));
}

/// The same log once it's sent, opened from the message.
pub fn long_paste_sent(s: &mut Molly) {
    long_paste(s);
    let context = std::mem::take(&mut s.composer_context);
    write(s, "");
    s.threads[0].push(Item::User {
        text: "Why does this keep retrying?".into(),
        attachments: Vec::new(),
        context,
        checkpoint: None,
    });
    s.threads[0].push(Item::Assistant {
        text: "The total never settles, so the check that ends the loop never passes.".into(),
    });
    s.open_chip(crate::state::ChipRef::Sent { item: 2, n: 0 });
}

/// The page, code and terminal context a message can carry.
pub fn page_context(s: &mut Molly) {
    chat(s, "claude", "claude-opus-5-5");
    s.composer_context = context();
    s.composer_context.insert(0, plan());
}

pub fn one_attachment(s: &mut Molly) {
    chat(s, "claude", "claude-opus-5-5");
    s.composer_files = vec![painting("heade-point-judith.jpg")];
    write(s, "Use these colours.");
}

pub fn twenty_attachments(s: &mut Molly) {
    chat(s, "claude", "claude-opus-5-5");
    s.composer_files = (1..=20)
        .map(|n| {
            if n % 4 == 1 {
                painting("bradford-coast-of-labrador.jpg")
            } else {
                file(&format!("receipt-2026-{n:02}.pdf"))
            }
        })
        .collect();
    // Each picture is a file of its own.
    for (n, f) in s.composer_files.iter_mut().enumerate().filter(|(n, _)| n % 4 == 0) {
        f.name = format!("scan-{n:02}.jpg");
    }
    s.composer_files.dedup_by(|a, b| a.path == b.path);
}

/// The same tiles once sent, and on messages that wait.
pub fn sent(s: &mut Molly) {
    chat(s, "claude", "claude-opus-5-5");
    let t = &mut s.threads[0];
    t.push(Item::User {
        text: "Match these, and keep the total where it is.".into(),
        context: std::iter::once(plan()).chain(context().into_iter().take(2)).collect(),
        checkpoint: None,
        attachments: vec![
            painting("heade-point-judith.jpg"),
            drawn("very-tall.png", 90, 1600),
            file("Checkout redesign - final.pdf"),
        ],
    });
    t.push(Item::Assistant { text: "The total holds still now, and the colours come from the picture.".into() });
    t.push(Item::User {
        text: String::new(),
        attachments: vec![file("quarterly-totals-2026-export-eu.csv")],
        context: Vec::new(),
        checkpoint: None,
    });
    t.followups.push(crate::drafts::Draft {
        thread: Some(1),
        text: "Then use this one on the receipt".into(),
        attachments: vec![painting("bradford-coast-of-labrador.jpg"), file("receipt.pdf")],
        context: context().into_iter().take(3).collect(),
        ..Default::default()
    });
    work(s);
}

/// Everything that can be switched on at once.
pub fn pills(s: &mut Molly) {
    chat(s, "claude", "claude-opus-5-5");
    everything_on(s);
}

/// The same on New chat, over the picture.
pub fn new_chat_pills(s: &mut Molly) {
    crate::scene_first_chat(s, false);
    s.choose_model("claude-opus-5-5");
    everything_on(s);
}

/// New chat while two agents work in the same folder, with the next message written.
pub fn new_chat_company(s: &mut Molly) {
    crate::scene_first_chat(s, false);
    s.env_mode = crate::state::EnvMode::Local;
    // A real folder: one that's gone couldn't start a chat.
    let folder = env!("CARGO_MANIFEST_DIR").to_owned();
    s.projects = vec![crate::state::Project { id: 1, name: "website".into(), path: folder.clone() }];
    s.active_project = Some(1);
    for title in ["Speed up the test suite", "Add a dark mode"] {
        let id = s.allocate_chat_id();
        let mut t = crate::thread::Thread::new(id, title.into(), Some(1));
        t.cwd = Some(folder.clone());
        t.preparing = Some("Starting".into());
        s.threads.insert(0, t);
    }
    write(s, "Fix the login redirect");
}

fn everything_on(s: &mut Molly) {
    s.mode = InteractionMode::Plan;
    s.fast = true;
    s.ultracode = true;
}

/// Codex mid-turn, with the next message written: Enter queues and ⌘Enter steers.
pub fn running(s: &mut Molly) {
    chat(s, "codex", "gpt-6.2-sol");
    work(s);
    write(s, "Use the same height on mobile");
}

/// A turn that began without asking, in a chat that's to ask from the next one on.
pub fn asks_next(s: &mut Molly) {
    s.permission = crate::state::Permission::FullAccess;
    running_empty(s);
    s.permission = crate::state::Permission::Supervised;
}

/// Claude mid-turn, which can only queue, with nothing written.
pub fn running_empty(s: &mut Molly) {
    chat(s, "claude", "claude-opus-5-5");
    work(s);
}

pub fn worktree(s: &mut Molly) {
    chat(s, "claude", "claude-opus-5-5");
    s.threads[0].worktree_branch = Some("molly/steady-the-checkout-total-when-a-discount-code-arrives".into());
    s.threads[0].cwd = Some("/tmp/worktrees/steady-the-checkout-total".into());
}

pub fn long_model(s: &mut Molly) {
    chat(s, "claude", "claude-opus-5-5");
    s.models.push(crate::agent::models::ModelOption {
        provider: "claude",
        id: "research".into(),
        name: "Research workspace / Claude Sonnet · extended context · international development".into(),
        efforts: ["low", "medium", "high"].map(str::to_owned).to_vec(),
        ..Default::default()
    });
    s.choose_model("research");
    s.mode = InteractionMode::Plan;
}

pub fn long_text(s: &mut Molly) {
    chat(s, "claude", "claude-opus-5-5");
    let words = (1..=60)
        .map(|n| {
            format!(
                "{n}. The total should hold still while the discount row, the tax row and the shipping row load in."
            )
        })
        .collect::<Vec<_>>()
        .join("\n");
    write(s, &words);
}

/// Everything at once: a long message with files, and three more waiting, while the agent works.
pub fn full(s: &mut Molly) {
    twenty_attachments(s);
    let long = "Then do the same on the receipt page, where the total also jumps when the discount row, the tax row and the shipping row load in one after the other. Leave the printed receipt as it is.";
    for (text, attachments) in [
        (long, Vec::new()),
        ("Use this one for the header", vec![painting("heade-point-judith.jpg"), file("receipt.pdf")]),
        ("Write the changelog entry", Vec::new()),
    ] {
        s.threads[0].followups.push(crate::drafts::Draft {
            thread: Some(1),
            text: text.into(),
            attachments,
            ..Default::default()
        });
    }
    work(s);
    let words = (1..=20)
        .map(|n| format!("{n}. The total should hold still while the discount row and the tax row load in."))
        .collect::<Vec<_>>()
        .join("\n");
    write(s, &words);
}

pub fn dropping(s: &mut Molly) {
    one_attachment(s);
    s.composer_drop_hover = true;
}

pub fn signed_out(s: &mut Molly) {
    chat(s, "claude", "claude-opus-5-5");
    s.agent_auth.insert("claude", crate::pages::welcome::AgentAuth { signed_in: Some(false), checking: false });
}

pub fn no_agent(s: &mut Molly) {
    for p in &mut s.providers {
        p.enabled = false;
    }
}

pub fn menu(s: &mut Molly) {
    pills(s);
    s.overlay = Some(Overlay::ComposerMenu(crate::state::ComposerMenuKind::Add));
}

/// Several drafts, the second in the box.
pub fn drafts(s: &mut Molly) {
    chat(s, "claude", "claude-opus-5-5");
    three_drafts(s);
}

/// The same where the strip already says the chat's worktree.
pub fn drafts_worktree(s: &mut Molly) {
    worktree(s);
    three_drafts(s);
}

/// The same on New chat, over the picture.
pub fn drafts_new_chat(s: &mut Molly) {
    crate::scene_first_chat(s, false);
    s.choose_model("claude-opus-5-5");
    three_drafts(s);
}

fn three_drafts(s: &mut Molly) {
    write(s, "Then check the receipt page for the same jump");
    for next in ["Steady the discount row first, before anything else", "Write the changelog entry"] {
        s.add_draft(crate::drafts::Draft { text: next.into(), ..Default::default() });
    }
    s.open_draft(1);
    s.composer.focused = true;
}

/// Behind the count: a dozen drafts, long, marked up, of files alone, and an empty box among them.
pub fn drafts_menu(s: &mut Molly) {
    chat(s, "claude", "claude-opus-5-5");
    let lines = [
        "Steady the discount row first, before anything else",
        "## Receipt page\n\nIt has the same jump",
        "",
        "Can the total count up instead of snapping when a code is applied, and still be right if someone applies two of them quickly?",
        "Ask maya@example.com which currencies ship first",
        "- [ ] empty basket\n- [ ] one item",
        "Look at how the old checkout did it",
        "Dark theme for the receipt",
        "Write the changelog entry",
        "What would it take to drop the polyfill?",
        "Rename `total.rs`",
        "Tidy the test names",
    ];
    for line in lines {
        let attachments = if line.is_empty() { vec![file("Checkout redesign - final.pdf")] } else { Vec::new() };
        s.add_draft(crate::drafts::Draft { text: line.into(), attachments, ..Default::default() });
    }
    s.open_draft(3);
    s.new_draft();
    s.overlay = Some(Overlay::ComposerMenu(crate::state::ComposerMenuKind::Drafts));
}

/// One draft with something written: the way to put it aside.
pub fn keep(s: &mut Molly) {
    chat(s, "claude", "claude-opus-5-5");
    write(s, "Then check the receipt page for the same jump");
}

/// Docked chats: one with files waiting in its box, one working with a message typed.
pub fn panes(s: &mut Molly) {
    crate::scene_models(s);
    crate::panes::scenes::grid(s);
    s.restore_drafts(vec![crate::drafts::Draft {
        thread: Some(2),
        text: "Use these colours".into(),
        attachments: vec![
            painting("heade-point-judith.jpg"),
            file("Checkout redesign - final.pdf"),
            file("total.rs"),
            file("fonts.zip"),
            file("demo.mp4"),
            file("notes.md"),
        ],
        context: context().into_iter().take(1).collect(),
        ..Default::default()
    }]);
    s.window_text.insert(crate::panes::text_key(2), rune::TextEdit::new("Use these colours"));
    s.agents.scene_turn(3, "claude");
    s.window_text.insert(crate::panes::text_key(3), rune::TextEdit::new("And the receipt page"));
}

/// A long message with files in a chat beside three others.
pub fn full_pane(s: &mut Molly) {
    panes(s);
    s.composer_files = vec![painting("heade-point-judith.jpg"), file("receipt.pdf"), file("notes.md")];
    let words = (1..=20)
        .map(|n| format!("{n}. The total should hold still while the rows load in."))
        .collect::<Vec<_>>()
        .join("\n");
    write(s, &words);
}

/// The open chat's box and the docked ones, with Contrast all the way up.
pub fn more_contrast(s: &mut Molly) {
    panes(s);
    s.settings.contrast = crate::state::Contrast::Maximum;
}
