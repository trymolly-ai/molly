//! Molly, a desktop app for working with coding agents.
// A release build on Windows is a windowed app: no console window opens beside it.
#![cfg_attr(all(windows, not(debug_assertions)), windows_subsystem = "windows")]

mod accounts;
mod activity;
mod agent;
mod agent_watch;
mod alerts;
mod ask_words;
mod asks;
mod attachment_image;
mod avatar;
mod backdrop;
mod board;
mod bring_in;
mod browser;
mod browser_agent;
mod browser_annotate;
mod browser_document;
mod browser_notes;
mod browser_notes_scene;
mod browser_notes_view;
mod browser_pick;
mod browser_view;
mod chat_numbers;
mod chat_org;
mod checkpoints;
mod checkpoints_view;
mod clock;
mod commit_words;
mod context_card;
mod copy_back;
mod crash;
mod delegation;
mod design;
#[cfg(test)]
mod design_tests;
mod desktop;
mod dev_servers;
mod diff_find;
mod draft_markdown;
mod drafts;
#[cfg(test)]
mod drafts_tests;
mod effort_glyph;
mod effort_shapes;
mod effort_sheet;
mod file_kinds;
mod files;
mod files_note;
#[cfg(test)]
mod files_tests;
mod files_view;
mod find_bar;
mod fuzzy;
mod git_actions;
mod git_process;
mod github_clone;
mod github_sign_in;
mod glass;
mod grip;
mod half_written;
mod handoff;
mod host;
mod hosts;
mod icon_morph;
mod icons;
mod installer;
mod jobs;
mod just_now;
mod keymap;
mod keys;
mod licences;
mod limits;
mod links;
mod local_link;
mod mcp;
mod md_prep;
mod media;
mod motion;
#[cfg(test)]
mod motion_tests;
mod navigation;
mod onboarding;
mod other_computers;
mod overlays;
mod pages;
mod panes;
mod patch_preview;
mod percent;
mod pictures;
mod pr_create;
mod pr_detail;
mod pr_fix;
mod profile_picture;
mod project_folders;
mod project_icon;
mod pull_requests;
mod put_on_github;
mod rail;
mod rail_jobs;
mod reasoning;
mod reconnect;
mod reply_links;
mod review_scene;
mod reviewed;
mod row_actions;
mod second_press;
mod segmented;
mod shell;
mod shortcuts;
mod shown;
mod sidebar;
#[cfg(unix)]
mod signals;
mod skills;
#[cfg(test)]
mod speed_tests;
mod state;
mod store;
mod streamer;
mod streamer_said;
mod tabs;
mod terminal;
mod terminal_control;
#[cfg(test)]
mod tests;
mod theme;
mod theme_reveal;
mod thread;
mod tips;
mod titles;
mod trail;
mod transcript;
mod trouble;
mod trust;
mod update_install;
mod updates;
mod vsx_themes;
mod whole_file;
mod window_buttons;
mod wordmark;
mod workflow;
#[cfg(all(test, unix))]
mod workflow_tests;
mod workspace_agent;
mod worktrees;

use rune::{App, AppSpec, Tx, Waker};

fn setup(s: &mut state::Molly, waker: Waker) {
    s.agents.set_waker(waker.clone());
    if let Some(store) = s.store.as_mut() {
        store.set_waker(waker.clone());
    }
    s.browser.setup(waker.clone());
    s.images = rune::ImageCache::new(waker.clone());
    s.math.set_waker(waker.clone());
    s.jobs.set_waker(waker);
    if !rune::is_headless() {
        // Before any message goes out: an agent waits until its files are whole.
        s.finish_restore();
        s.recover_held();
        s.reopen_beside();
        alerts::start(s);
        // Agents installed only on the login `PATH` (npm under nvm) show once it's read.
        let (tx, waker) = s.jobs.sender();
        s.agent_watch.launching = true;
        let look = s.launch_look();
        agent::warm_login_path(move || {
            let found = look();
            jobs::deliver(
                &tx,
                &waker,
                Box::new(move |s: &mut state::Molly| {
                    s.agents_at_launch(found);
                    s.resume_unsent();
                }),
            );
        });
        s.prune_worktrees();
        // Another Molly that has these chats open may be cloning.
        let clones = (!s.store.as_ref().is_some_and(store::Store::write_protected))
            .then(|| github_clone::effective_clone_dir(&s.settings.clone_dir));
        s.spawn_job(move || {
            design::store::sweep();
            if let Some(clones) = clones {
                github_clone::sweep(&clones);
            }
            Box::new(|s: &mut state::Molly| s.designs.store.forget_pictures())
        });
    } else {
        // A named light or dark scene supplies a default. An explicit Rune --theme wins.
        if rune::tooling::Args::parse().theme.is_some() {
            s.settings.color_mode = state::ColorMode::System;
        }
        s.resume_held();
    }
    s.check_agents();
    s.start_update_checks();
    // Molly opens ready to type when it opens on a chat.
    if s.route == state::Route::Chat && !s.onboarding.is_open() {
        s.focus_composer_soon();
    }
    if crash::take_pending() {
        s.crash_toast(crash::logs_dir().and_then(|dir| crash::newest_log(&dir)));
    }
}

/// Claude Code and Codex ready, with Codex's listed models (fixture scenes only).
fn scene_models(s: &mut state::Molly) {
    for p in s.providers.iter_mut().filter(|p| p.id == "claude" || p.id == "codex") {
        p.path.get_or_insert_with(|| std::path::PathBuf::from(format!("/usr/local/bin/{}", p.binary)));
        p.installed = true;
        p.enabled = true;
    }
    if s.models.iter().any(|m| m.provider == "codex" && !m.auto) {
        return;
    }
    for (id, name) in [("gpt-6.2-sol", "GPT-6.2 Sol"), ("gpt-6.2-mini", "GPT-6.2 Mini")] {
        s.models.insert(
            s.models.len() - agent::PROVIDERS.len(),
            agent::models::ModelOption {
                id: id.into(),
                name: name.into(),
                provider: "codex",
                context_max: Some(872_000),
                ..Default::default()
            },
        );
    }
}

/// A returning workspace on New chat for the render matrix.
fn scene_new_chat(s: &mut state::Molly, light: bool) {
    scene_models(s);
    s.settings.color_mode = if light { state::ColorMode::Light } else { state::ColorMode::Dark };
    panes::scenes::chats(s);
    let providers = ["claude", "codex", "opencode", "pi"];
    for (t, provider) in s.threads.iter_mut().zip(providers) {
        t.provider = provider.into();
    }
    s.threads[0].status = thread::ThreadStatus::Waiting;
    s.threads[0].push(thread::Item::Approval {
        request_id: "review".into(),
        tool: "Edit".into(),
        summary: "src/redirect.rs".into(),
        detail: "Keep the query string when building the return URL.".into(),
        state: thread::ApprovalState::Pending,
        options: vec![
            thread::ApprovalOption::new("allow", "", thread::OptionKind::AllowOnce),
            thread::ApprovalOption::new("deny", "", thread::OptionKind::RejectOnce),
        ],
        diffs: Vec::new(),
        choice: None,
    });
    s.restore_drafts(vec![drafts::Draft {
        thread: Some(2),
        text: "Use the system colours for new windows".into(),
        ..Default::default()
    }]);
    s.dock_chats(&[2], panes::Edge::Right);
    s.start_new_chat();
    s.sync_draft();
    scene_pictures(s);
}

/// New chat before there are any others: the heading, the box and the picture alone.
fn scene_first_chat(s: &mut state::Molly, light: bool) {
    scene_models(s);
    s.settings.color_mode = if light { state::ColorMode::Light } else { state::ColorMode::Dark };
    scene_pictures(s);
}

/// A downloaded theme for each mode (`--theme light|dark` says which shows).
fn scene_themes(s: &mut state::Molly) {
    s.vsx_themes.installed = vsx_themes::scene_themes();
    for theme in &s.vsx_themes.installed {
        s.settings.themes[usize::from(theme.dark)] = Some(theme.id.clone());
    }
    s.settings.color_mode = state::ColorMode::System;
}

/// Prepares the background for both themes before the first frame, as a later launch finds it.
fn scene_pictures(s: &mut state::Molly) {
    let dir = std::env::temp_dir().join("molly-scene-backgrounds");
    for dark in [false, true] {
        if let Ok(p) = backdrop::prepare(&s.settings.backdrop, dark, &dir) {
            s.backdrop_stamps[usize::from(dark)] = Some(backdrop::fingerprint(&s.settings.backdrop, dark, None));
            s.settings.backdrop_prepared[usize::from(dark)] = p;
        }
    }
}

fn scene_subagents(s: &mut state::Molly, light: bool) {
    panes::scenes::chats(s);
    s.settings.color_mode = if light { state::ColorMode::Light } else { state::ColorMode::Dark };
    s.sidebar.set_width(theme::SIDEBAR_MIN_W);
    s.threads[1].delegated_from = Some(1);
    s.threads[2].delegated_from = Some(1);
    s.expanded_chats.insert(1);
}

fn scene_large_project(s: &mut state::Molly) {
    scene_models(s);
    let name = "internationalization-accessibility-and-localization-services";
    s.projects.push(state::Project { id: 1, name: name.into(), path: format!("/Projects/platform/{name}") });
    s.active_project = Some(1);
    s.next_project_id = 2;
    let now = thread::now_secs();
    for id in 1..=1000 {
        let title = format!("Check issue #{id} in the Unicode search index for the Japanese translation");
        let mut chat = thread::Thread::new(id, title, Some(1));
        chat.provider = "codex".into();
        chat.updated_at = now.saturating_sub(id as u64 * 60);
        s.threads.push(chat);
    }
    s.threads[0].push(thread::Item::User {
        text: format!("Review `{name}/src/index/normalize.rs` and compare the results for か and カ."),
        attachments: Vec::new(),
        context: Vec::new(),
        checkpoint: None,
    });
    s.threads[0].push(thread::Item::Assistant {
        text: "The index keeps hiragana and katakana distinct. Should I include both in search results?".into(),
    });
    s.active_thread = Some(1);
    s.next_thread_id = s.threads.len() + 1;
}

/// A representative timeline for headless snapshots (`--scene timeline`); never default state.
fn scene_timeline(s: &mut state::Molly) {
    use thread::{
        ApprovalOption, ApprovalState, Attachment, ContextKind, ContextRef, FileDiff, Item, OptionKind, PlanEntry,
        PlanStatus, Thread, ToolState, ToolStep,
    };
    let mut t = Thread::new(1, "Add a retry to the fetch helper".into(), None);
    t.provider = "claude".into();
    t.push(Item::User {
        text: "Add a retry with backoff to `fetch_json` and run the tests.".into(),
        attachments: vec![Attachment {
            path: "/tmp/trace.png".into(),
            name: "trace.png".into(),
            image: Some("image/png".into()),
        }],
        context: vec![ContextRef {
            note: "Make it retry quietly".into(),
            ..ContextRef::new(
                ContextKind::Element,
                "button \"Retry\"",
                "localhost:5173",
                "Browser element on My app (http://localhost:5173/): button \"Retry\"",
            )
        }],
        checkpoint: None,
    });
    t.push(Item::Thought { text: "The helper has no retry. A loop with doubling delay keeps it small.".into() });
    t.push(Item::Assistant {
        text: "I'll read the helper first, then add an **exponential backoff** retry:\n\n- 3 attempts\n- 200 ms base delay\n\n```rust\nlet body = retry(3, || get(url))?;\n```".into(),
    });
    t.push(Item::Plan {
        entries: vec![
            PlanEntry { content: "Read the fetch helper".into(), status: PlanStatus::Completed },
            PlanEntry { content: "Add the retry loop".into(), status: PlanStatus::InProgress },
            PlanEntry { content: "Run the net tests".into(), status: PlanStatus::Pending },
        ],
    });
    t.push(Item::Tool { id: "a".into(), name: "Read".into(), summary: "src/net/fetch.rs".into(), state: ToolState::Done, output: "pub fn fetch_json(url: &str) -> Result<Value> {\n    let body = get(url)?;\n    Ok(serde_json::from_str(&body)?)\n}".into(), diffs: Vec::new(), steps: Vec::new() });
    t.push(Item::Tool {
        id: "b".into(),
        name: "Edit".into(),
        summary: "src/net/fetch.rs".into(),
        state: ToolState::Done,
        output: String::new(),
        diffs: vec![FileDiff { path: "src/net/fetch.rs".into(), patch: " pub fn fetch_json(url: &str) -> Result<Value> {\n-    let body = get(url)?;\n+    let body = retry(3, || get(url))?;\n     Ok(serde_json::from_str(&body)?)".into() }],
        steps: Vec::new(),
    });
    t.push(Item::Tool {
        id: "d".into(),
        name: "Task".into(),
        summary: "Find every caller of fetch_json".into(),
        state: ToolState::Running,
        output: String::new(),
        diffs: Vec::new(),
        steps: vec![
            ToolStep { id: "d1".into(), name: "Grep".into(), summary: "fetch_json".into(), state: ToolState::Done },
            ToolStep {
                id: "d2".into(),
                name: "Read".into(),
                summary: "src/net/client.rs".into(),
                state: ToolState::Done,
            },
            ToolStep {
                id: "d3".into(),
                name: "Read".into(),
                summary: "src/sync/pull.rs".into(),
                state: ToolState::Running,
            },
        ],
    });
    t.push(Item::Tool {
        id: "c".into(),
        name: "Bash".into(),
        summary: "cargo test -p net".into(),
        state: ToolState::Failed,
        output: "error[E0425]: cannot find value `delay`".into(),
        diffs: Vec::new(),
        steps: Vec::new(),
    });
    t.push(Item::Approval {
        request_id: "r1".into(),
        tool: "Bash".into(),
        summary: "cargo test -p net".into(),
        detail: "cargo test -p net -- --nocapture".into(),
        state: ApprovalState::Pending,
        options: vec![
            ApprovalOption::new("allow", "", OptionKind::AllowOnce),
            ApprovalOption::new("allow_always", "", OptionKind::AllowAlways),
            ApprovalOption::new("deny", "", OptionKind::RejectOnce),
        ],
        diffs: Vec::new(),
        choice: None,
    });
    s.expanded_tools.insert("1:run:3".into());
    s.expanded_tools.insert("1:4:a".into());
    s.expanded_tools.insert("1:5:b".into());
    s.expanded_tools.insert("1:6:d".into());
    s.threads.push(t);
    s.next_thread_id = 2;
    s.active_thread = Some(1);
}

/// The timeline with its context ring filled in (`--scene context-*`); rest on the ring to open its card.
fn scene_context(s: &mut state::Molly, light: bool, fill: fn(&mut thread::Thread)) {
    scene_models(s);
    scene_timeline(s);
    s.settings.color_mode = if light { state::ColorMode::Light } else { state::ColorMode::Dark };
    fill(&mut s.threads[0]);
}

fn scene_activity(s: &mut state::Molly, show_output: bool) {
    use thread::{Item, Thread, ToolState};
    let mut chat = Thread::new(1, "Check the release notes".into(), None);
    chat.provider = "claude".into();
    chat.push(Item::User {
        text: "Check the links in the release notes.".into(),
        attachments: Vec::new(),
        context: Vec::new(),
        checkpoint: None,
    });
    for (id, name, summary, state, output) in [
        ("notes", "Read", "docs/release.md", ToolState::Done, "See [Installation](setup.md)."),
        (
            "links",
            "Bash",
            "cargo run --bin check-links",
            ToolState::Failed,
            "docs/release.md:1: setup.md does not exist",
        ),
        ("search", "Grep", "setup.md", ToolState::Stopped, ""),
    ] {
        chat.push(Item::Tool {
            id: id.into(),
            name: name.into(),
            summary: summary.into(),
            state,
            output: output.into(),
            diffs: Vec::new(),
            steps: Vec::new(),
        });
    }
    chat.push(Item::Assistant { text: "The installation link points to a missing file, `setup.md`.".into() });
    s.threads.push(chat);
    s.next_thread_id = 2;
    s.active_thread = Some(1);
    s.expanded_tools.insert("1:run:1".into());
    if show_output {
        s.expanded_tools.insert("1:2:links".into());
    }
}

/// A command with a lasting rule on offer.
fn scene_review(s: &mut state::Molly) {
    scene_timeline(s);
    if let Some(thread::Item::Approval { options, .. }) = s.threads[0].items.last_mut() {
        options[1].rule = Some("commands that start with “cargo test -p net”, in the network folder, for you".into());
    }
}

/// Molly's own question, the first time an agent uses its tools in a chat.
fn scene_permission_molly(s: &mut state::Molly, light: bool) {
    scene_timeline(s);
    if light {
        s.settings.color_mode = state::ColorMode::Light;
    }
    s.threads[0].items.pop();
    browser_agent::ask_once(&mut s.threads, 1);
}

/// As Codex asks: a second way to say no, and a file to change.
fn scene_permission_many(s: &mut state::Molly, light: bool) {
    use thread::{ApprovalOption, OptionKind};
    scene_timeline(s);
    if light {
        s.settings.color_mode = state::ColorMode::Light;
    }
    let Some(thread::Item::Approval { options, .. }) = s.threads[0].items.last_mut() else { return };
    let mut always = ApprovalOption::new("acceptForSession", "", OptionKind::AllowAlways);
    always.rule = Some("this exact command, in this chat".into());
    *options = vec![
        ApprovalOption::new("accept", "", OptionKind::AllowOnce),
        always,
        ApprovalOption::new("decline", "", OptionKind::RejectOnce),
        ApprovalOption::new("cancel", "Stop the agent", OptionKind::RejectOnce),
    ];
}

fn scene_update(s: &mut state::Molly) {
    s.update = Some(updates::Update {
        version: "0.2.1".into(),
        url: "https://github.com/trymolly-ai/molly/releases/tag/v0.2.1".into(),
        installer: None,
    });
}

fn scene_mentions(s: &mut state::Molly, query: &str) {
    scene_review(s);
    s.projects.push(state::Project { id: 1, name: "Network".into(), path: "/Projects/network".into() });
    s.active_project = Some(1);
    s.threads[0].project = s.active_project;
    s.rail_tree_root = s.workspace_root();
    s.draft_thread = s.active_thread;
    s.files_index = ["fetch", "client", "routes", "response", "request", "backoff", "retry", "auth", "config", "error"]
        .into_iter()
        .map(|name| format!("src/net/{name}.rs"))
        .collect();
    s.composer = rune::TextEdit::new(query);
    s.composer.focused = true;
}

/// ⌘K over a project with files, searching for `query` (fixture scenes only).
fn scene_palette(s: &mut state::Molly, query: &str) {
    chat_org::sidebar_scene(s);
    s.projects.push(state::Project { id: 2, name: "Website".into(), path: "/Projects/website".into() });
    s.threads[4].project = Some(2);
    s.active_project = Some(1);
    s.new_board.add(
        board::model::Kind::note("Ask Ana about the login page"),
        [0.0, 0.0, 240.0, 44.0],
        board::model::Author::You,
    );
    s.rail_tree_root = s.workspace_root();
    s.files_index = [
        "src/auth/login.rs",
        "src/auth/session.rs",
        "src/pages/login_form.rs",
        "src/settings/notifications.rs",
        "docs/login.md",
        "README.md",
    ]
    .map(String::from)
    .into_iter()
    .collect();
    s.open_palette();
    s.palette_query = rune::TextEdit::new(query);
    s.search_messages();
}

fn scene_newer_workspace(s: &mut state::Molly) {
    scene_recovery(s, &[("workspace.json", r#"{"version":4294967295}"#)]);
}

fn scene_recovery(s: &mut state::Molly, files: &[(&str, &str)]) {
    let root = std::env::temp_dir().join(format!("molly-recovery-{}", uuid::Uuid::now_v7()));
    for (path, contents) in files {
        store::write_atomic(&root.join(path), contents.as_bytes()).expect("write recovery scene");
    }
    let (store, loaded) = store::Store::open_at(root.clone());
    std::fs::remove_dir_all(root).expect("remove recovery scene");
    s.apply_workspace(loaded);
    s.settings.color_mode = state::ColorMode::System;
    s.store = Some(store);
    scene_models(s);
}

/// The chat the recovery scenes open on, and one beside it.
const RECOVERED: &[(&str, &str)] = &[
    ("threads/7.json", include_str!("../fixtures/workspace-v1/threads/7.json")),
    ("threads/8.json", include_str!("../fixtures/workspace-v1/threads/8.json")),
];

/// Molly's list of chats and its backup both cut short, with the chats still there.
fn scene_damaged_workspace(s: &mut state::Molly) {
    let cut = r#"{"profile_name":"River","threads":[{"id":7,"title":"Review the import","provider":"claude"}],"active_thread":7,"settings":{"#;
    scene_recovery(s, &[&[("workspace.json", cut), ("workspace.json.bak", cut)], RECOVERED].concat());
    s.active_thread = Some(7);
}

/// A chat whose file was cut short in the middle of a reply.
fn scene_damaged_chat(s: &mut state::Molly) {
    scene_recovery(
        s,
        &[
            (
                "workspace.json",
                r#"{"threads":[{"id":7,"title":"Review the import","provider":"claude"}],"active_thread":7}"#,
            ),
            (
                "threads/7.json",
                r#"[{"kind":"user","text":"Review the import."},{"kind":"assistant","text":"The import preserves every project."},{"kind":"user","text":"And the archived chats?"},{"kind":"assistant","text":"They are"#,
            ),
        ],
    );
}

/// Another Molly has these chats open.
fn scene_workspace_in_use(s: &mut state::Molly) {
    scene_recovery(
        s,
        &[
            &[(
                "workspace.json",
                r#"{"threads":[{"id":7,"title":"Review the import","provider":"claude"}],"active_thread":7}"#,
            )],
            RECOVERED,
        ]
        .concat(),
    );
    s.store.as_mut().expect("the scene's store").scene_in_use();
}

/// Closing Molly while the disk is full.
fn scene_quit_unsaved(s: &mut state::Molly) {
    scene_timeline(s);
    s.overlay = Some(state::Overlay::ConfirmQuit);
}

/// A chat (or a new chat) over a background, prepared for the scene's theme before the frame.
fn scene_backdrop(s: &mut state::Molly, source: backdrop::Source, light: bool, chat: bool) {
    if chat {
        scene_timeline(s)
    } else {
        scene_new_chat(s, light)
    }
    if light {
        s.settings.color_mode = state::ColorMode::Light;
    }
    s.settings.backdrop.source = source;
    // These scenes show a picture behind a chat too, whatever new chats start with.
    s.settings.backdrop.scope = backdrop::Scope::All;
    scene_pictures(s);
}

/// A chat Molly closed on while its agent asked to make a file (`--scene closed-while-asking`).
fn scene_closed_while_asking(s: &mut state::Molly, light: bool) {
    use thread::{ApprovalState, FileDiff, Item, NoticeAction, Thread, ToolState};
    if light {
        s.settings.color_mode = state::ColorMode::Light;
    }
    let diffs =
        || vec![FileDiff { path: "shopping.md".into(), patch: "+# Shopping\n+- Flour\n+- Butter\n+- Cinnamon".into() }];
    let mut t = Thread::new(1, "Write a shopping list".into(), None);
    t.provider = "opencode".into();
    t.push(Item::User {
        text: "Write a shopping list for the bakery".into(),
        attachments: Vec::new(),
        context: Vec::new(),
        checkpoint: None,
    });
    t.push(Item::Tool {
        id: "a".into(),
        name: "Edit".into(),
        summary: "shopping.md".into(),
        state: ToolState::Stopped,
        output: String::new(),
        diffs: diffs(),
        steps: Vec::new(),
    });
    t.push(Item::Approval {
        request_id: "r".into(),
        tool: "Edit".into(),
        summary: "shopping.md".into(),
        detail: String::new(),
        state: ApprovalState::Expired,
        options: Vec::new(),
        diffs: diffs(),
        choice: None,
    });
    t.push(Item::Notice {
        text: "Molly closed before you answered.".into(),
        error: false,
        action: Some(NoticeAction::SendAgain),
    });
    s.active_thread = Some(1);
    s.next_thread_id = 2;
    s.threads.push(t);
}

/// A chat the watchdog stopped after its agent went quiet (`--scene agent-silent`).
fn scene_agent_silent(s: &mut state::Molly, light: bool) {
    use thread::{Item, NoticeAction, Thread, ToolState};
    if light {
        s.settings.color_mode = state::ColorMode::Light;
    }
    let mut t = Thread::new(1, "Run the integration tests".into(), None);
    t.provider = "claude".into();
    t.push(Item::User {
        text: "Run the integration tests and fix what fails.".into(),
        attachments: Vec::new(),
        context: Vec::new(),
        checkpoint: None,
    });
    t.push(Item::Tool {
        id: "a".into(),
        name: "Bash".into(),
        summary: "cargo test --test integration".into(),
        state: ToolState::Stopped,
        output: String::new(),
        diffs: Vec::new(),
        steps: Vec::new(),
    });
    t.push(Item::Notice {
        text: "Claude Code stopped responding.".into(),
        error: true,
        action: Some(NoticeAction::SendAgain),
    });
    s.threads.push(t);
    s.next_thread_id = 2;
    s.active_thread = Some(1);
}

/// Chats whose service was busy, whose agent stopped and that lost the connection (`--scene
/// trouble-…`). The middle one shows its details.
fn scene_trouble(s: &mut state::Molly, light: bool, at: usize) {
    use thread::{Item, NoticeAction, Thread, ToolState};
    if light {
        s.settings.color_mode = state::ColorMode::Light;
    }
    let chats = [
        (
            "Plan the autumn menu",
            "Plan an autumn menu for the bakery",
            None,
            r#"API Error: 529 {"type":"error","error":{"type":"overloaded_error","message":"Overloaded"}}"#,
        ),
        (
            "Tidy the recipe cards",
            "Tidy the recipe cards so they all read the same",
            Some(
                "I’ve gone through the cakes and the breads. The oven temperatures are in both units now, and every list starts with the flour.",
            ),
            "Claude Code stopped unexpectedly. Error: read EIO at TTY.onStreamRead (exit 1)",
        ),
        (
            "Write the opening hours",
            "Write the opening hours for the holidays",
            Some("Here’s a first version, with the two short days marked."),
            "API Error: Connection error.",
        ),
    ];
    for (n, (title, asked, said, why)) in chats.into_iter().enumerate() {
        let mut t = Thread::new(n + 1, title.into(), None);
        t.provider = "claude".into();
        t.push(Item::User { text: asked.into(), attachments: Vec::new(), context: Vec::new(), checkpoint: None });
        if let Some(said) = said {
            t.push(Item::Tool {
                id: "a".into(),
                name: "Edit".into(),
                summary: "cards.md".into(),
                state: ToolState::Done,
                output: String::new(),
                diffs: Vec::new(),
                steps: Vec::new(),
            });
            t.push(Item::Assistant { text: said.into() });
        }
        t.push(Item::Notice { text: why.into(), error: true, action: Some(NoticeAction::SendAgain) });
        s.threads.push(t);
    }
    s.next_thread_id = 4;
    s.active_thread = Some(at);
}

/// A chat waiting on Antigravity's own browser sign-in, with Cancel (`--scene agent-sign-in`;
/// fixture only).
fn scene_agent_sign_in(s: &mut state::Molly, light: bool) {
    use thread::{AuthMethod, Item, Thread};
    if light {
        s.settings.color_mode = state::ColorMode::Light;
    }
    let method = |id: &str, name: &str, description: &str| AuthMethod {
        id: id.into(),
        name: name.into(),
        description: description.into(),
        terminal: None,
    };
    let mut t = Thread::new(1, "hello".into(), None);
    t.provider = "antigravity".into();
    t.push(Item::User { text: "hello".into(), attachments: Vec::new(), context: Vec::new(), checkpoint: None });
    t.push(Item::SignIn {
        provider: "antigravity".into(),
        methods: vec![
            method("oauth-personal", "Log in with Google", "Log in with your Google account"),
            method("gemini-api-key", "Gemini API key", "Use an API key with Gemini Developer API"),
        ],
        done: false,
    });
    t.signing_in = Some("Log in with Google".into());
    s.threads.push(t);
    s.next_thread_id = 2;
    s.active_thread = Some(1);
}

/// A chat whose agent is retrying an overloaded request (`--scene agent-retrying`; fixture
/// only).
fn scene_agent_retrying(s: &mut state::Molly, light: bool) {
    use thread::{Item, Thread, ThreadStatus};
    if light {
        s.settings.color_mode = state::ColorMode::Light;
    }
    let mut t = Thread::new(1, "Run the integration tests".into(), None);
    t.provider = "claude".into();
    t.push(Item::User {
        text: "Run the integration tests and fix what fails.".into(),
        attachments: Vec::new(),
        context: Vec::new(),
        checkpoint: None,
    });
    t.status = ThreadStatus::Working;
    trouble::status(
        &mut t,
        "Claude Code",
        Some("Claude Code is retrying (attempt 3 of 10): the API is overloaded".into()),
    );
    s.threads.push(t);
    s.next_thread_id = 2;
    s.active_thread = Some(1);
}

/// A chat whose folder is gone, its message waiting for a choice (`--scene folder-missing`;
/// fixture only).
fn scene_folder_missing(s: &mut state::Molly, light: bool) {
    use thread::{Item, NoticeAction, Prompt, Thread};
    if light {
        s.settings.color_mode = state::ColorMode::Light;
    }
    let here = std::env::current_dir().map(|d| d.to_string_lossy().into_owned()).unwrap_or_default();
    s.projects.push(state::Project { id: 900, name: "molly".into(), path: here });
    let mut t = Thread::new(1, "Fix the login redirect".into(), Some(900));
    t.provider = "claude".into();
    let gone = "~/code/login-redirect".to_owned();
    t.cwd = Some(gone.clone());
    let text = "Send people back to the page they came from after they sign in.";
    t.push(Item::User { text: text.into(), attachments: Vec::new(), context: Vec::new(), checkpoint: None });
    t.held.push(Prompt::new(text, Vec::new()));
    t.push(Item::Notice { text: format!("{gone} is gone."), error: true, action: Some(NoticeAction::FolderMissing) });
    s.threads.push(t);
    s.next_thread_id = 2;
    s.active_thread = Some(1);
}

/// A chat whose first turn waits for its checkpoint, with Stop in the composer (fixture
/// scenes only).
fn scene_preparing(s: &mut state::Molly, light: bool) {
    use thread::{Item, Thread, ThreadStatus};
    if light {
        s.settings.color_mode = state::ColorMode::Light;
    }
    let mut t = Thread::new(1, "Fix the login redirect".into(), None);
    t.provider = "claude".into();
    t.push(Item::User {
        text: "Fix the login redirect.".into(),
        attachments: Vec::new(),
        context: Vec::new(),
        checkpoint: None,
    });
    t.preparing = Some("Saving your files as they are".into());
    t.status = ThreadStatus::Working;
    s.threads.push(t);
    s.next_thread_id = 2;
    s.active_thread = Some(1);
}

/// The timeline with an MCP server's form pending and files waiting in the composer.
fn scene_form(s: &mut state::Molly) {
    use thread::{Attachment, FieldKind, FieldOption, FieldValue, FormField, FormState, Item};
    scene_timeline(s);
    let t = &mut s.threads[0];
    t.items.pop();
    t.push(Item::Form {
        request_id: "f1".into(),
        source: "github".into(),
        message: "Which repository should the issue go to?".into(),
        fields: vec![
            FormField {
                key: "repo".into(),
                title: "Repository".into(),
                description: String::new(),
                kind: FieldKind::Text { format: None, min_len: None, max_len: None },
                required: true,
                default: Some(FieldValue::Text("acme/fetch".into())),
                secret: false,
                open: false,
            },
            FormField {
                key: "label".into(),
                title: "Label".into(),
                description: String::new(),
                kind: FieldKind::Choice {
                    options: vec![
                        FieldOption { value: "bug".into(), label: "Bug".into(), ..FieldOption::default() },
                        FieldOption { value: "feature".into(), label: "Feature".into(), ..FieldOption::default() },
                    ],
                },
                required: true,
                default: Some(FieldValue::Text("bug".into())),
                secret: false,
                open: false,
            },
            FormField {
                key: "private".into(),
                title: "Private".into(),
                description: String::new(),
                kind: FieldKind::Bool,
                required: false,
                default: Some(FieldValue::Bool(false)),
                secret: false,
                open: false,
            },
        ],
        url: None,
        state: FormState::Pending,
        answers: Vec::new(),
    });
    s.composer_files = vec![
        Attachment {
            path: "/tmp/screenshot.png".into(),
            name: "screenshot.png".into(),
            image: Some("image/png".into()),
        },
        Attachment { path: "/tmp/notes.md".into(), name: "notes.md".into(), image: None },
    ];
    // They are this chat's draft, so the first draft swap keeps them.
    s.draft_thread = s.active_thread;
}

/// MCP settings with servers of each kind (`--scene settings-mcp`).
fn scene_mcp(s: &mut state::Molly) {
    use mcp::{McpServer, McpTransport};
    s.mcp_servers = vec![
        McpServer {
            name: "memory".into(),
            enabled: true,
            transport: McpTransport::Stdio {
                command: "npx".into(),
                args: vec!["-y".into(), "@modelcontextprotocol/server-memory".into()],
                env: Vec::new(),
            },
        },
        McpServer {
            name: "docs".into(),
            enabled: false,
            transport: McpTransport::Http { url: "https://docs.example.com/mcp".into(), headers: Vec::new() },
        },
    ];
    s.open_settings(state::SettingsSection::Mcp);
}

fn on_quit(s: &mut state::Molly, _tx: &mut Tx) {
    agent::conn::shutdown_probes();
    // A note half written is saved with the rest.
    board::cards::finish_all(s);
    s.shutdown();
    // What ending the agents left to do, for all of them together.
    #[cfg(windows)]
    agent::conn::jobs::settle(agent::conn::jobs::SETTLES);
}

fn poll(s: &mut state::Molly, t: f64, tx: &mut Tx) -> bool {
    s.ui_scale = tx.scale();
    let rail = s.keep_rail_beside();
    let browser = s.poll_browser(tx);
    let jobs = s.drain_jobs();
    let math = s.math.changed();
    s.reveal_pairing_failure(tx);
    let update = s.sync_update(tx);
    // After the jobs land: a scan that just finished schedules the next one here.
    s.sync_dev_servers(tx);
    if !matches!(s.overlay, Some(state::Overlay::AddAccount(_))) && s.account_form.open {
        s.account_form = Default::default();
    }
    let picture = s.sync_picture(tx);
    let agents = s.drain_agent_events()
        | clock::watch_agents(s, tx)
        | clock::tick(s, tx)
        | pages::trail_scenes::tick(s, t, tx)
        | pages::trail::tick(s, t, tx)
        | pages::ask::tick(s, t, tx);
    pages::progress::tick(s, t, tx);
    let left = s.settle_begun(t);
    let terminal = s.sync_terminal();
    let control = s.poll_terminal_control();
    let files = s.sync_files() | s.sync_pull_requests() | s.sync_worktrees() | s.sync_turn_diff();
    glass::sync(s, tx);
    // Both themes' backgrounds are ready, so switching theme never waits on one.
    // Leaving the preview some other way (another page, a chat) keeps what was chosen.
    if s.backdrop_preview.is_some() && s.route != state::Route::Chat {
        s.backdrop_preview = None;
    }
    s.sync_backdrop(false);
    s.sync_backdrop(true);
    s.tick_backdrop(tx);
    if s.route == state::Route::Settings(state::SettingsSection::Appearance) || s.backdrop_preview.is_some() {
        s.sync_backdrop_thumbs(false);
        s.sync_backdrop_thumbs(true);
    }
    if s.backdrop_preview.is_some() {
        s.sync_backdrop_textures(false);
        s.sync_backdrop_textures(true);
    }
    let grips = s.tick_grips(t, tx);
    let theme = s.tick_theme_reveal(t, tx) | pages::send_button::tick(s, tx) | s.tick_onboarding(t, tx);
    let numbers = chat_numbers::tick(s, tx);
    let context = s.poll_context_card(t, tx);
    s.effort_glyphs.tick(t, tx);
    // A menu that copied something closes once its check has been seen.
    let (menu, answered) = s.morphs.tick(t, s.reduced_motion_seen.get(), tx);
    let answered = answered | menu.is_some_and(|menu| s.overlay == Some(menu) && s.overlay.take().is_some());
    pages::attachments::sync(s, tx);
    let icons = s.sync_project_icons() | s.sync_pictures();
    let commands = s.sync_command_probes();
    let buttons = window_buttons::poll(s, t, tx) | second_press::tick(s, tx);
    s.reveal_active_tab(tx);
    s.reveal_rail_line(tx);
    if let Some(key) = s.pending_focus.take() {
        tx.focus(key, false);
    }
    if let Some(key) = s.next_focus.take() {
        tx.scroll_into_view(key.clone());
        if tx.focus_visible() {
            tx.focus_when_shown(key, true);
        }
    }
    s.poll_auto_refresh(t, tx);
    s.note_place(tx);
    s.sync_copy_back();
    let trust = s.ask_for_trust();
    let found = s.tick_agent_watch(t, tx);
    let folders = s.poll_project_folders(t, tx) | s.poll_board_files(t, tx);
    // After whatever can bring models, so none show before it has seen them.
    let picker = s.tick_model_picker(tx) | board::view::tick(s, tx);
    let toast = s.tick_alerts() | s.sync_toast(t, tx) | s.sync_find(tx);
    if let Some(text) = s.term_clipboard.take() {
        tx.copy(text);
    }
    s.tell_place();
    if let Some(words) = s.said.take() {
        tx.announce(streamer::plain(&words).into_owned(), rune::LiveRegion::Polite);
    }
    if let Some(text) = s.pending_copy.take() {
        row_actions::put_on_clipboard(text, tx);
    }
    if let Some(picture) = s.pending_picture.take() {
        row_actions::put_picture_on_clipboard(picture, tx);
    }
    let draft = s.sync_draft();
    s.ask_for_folder(tx);
    s.open_pending_links(tx);
    s.persist();
    let storage = s.check_storage();
    rail || left
        || storage
        || folders
        || trust
        || found
        || jobs
        || picture
        || math
        || agents
        || terminal
        || control
        || browser
        || files
        || draft
        || toast
        || icons
        || commands
        || update
        || theme
        || numbers
        || grips
        || context
        || buttons
        || answered
        || picker
}

/// The Files tab on this checkout (fixture scenes only): the tree, or a file open beside it.
fn scene_files(s: &mut state::Molly, open: bool) {
    let here = std::env::current_dir().map(|d| d.to_string_lossy().into_owned()).unwrap_or_default();
    s.projects.push(state::Project { id: 900, name: "molly".into(), path: here.clone() });
    s.select_project(Some(900));
    s.expanded_dirs.insert(format!("{here}/src"));
    s.rail.toggle();
    s.rail_tab = state::RailTab::Files;
    s.rebuild_rail_tree();
    if open {
        s.open_rail_file(&format!("{here}/src/files.rs"));
    }
}

/// Archiving a chat whose agent is mid-turn asks first (fixture scenes only).
fn scene_archive_confirm(s: &mut state::Molly, light: bool) {
    if light {
        s.settings.color_mode = state::ColorMode::Light;
    }
    let mut t = thread::Thread::new(1, "Port the settings page".into(), None);
    t.status = thread::ThreadStatus::Working;
    s.threads.push(t);
    s.active_thread = Some(1);
    s.request_archive(vec![1]);
}

/// The Browser tab with the engine in `status` (fixture scenes only), light or dark.
fn scene_browser_engine(s: &mut state::Molly, status: browser_pane::EngineStatus, light: bool) {
    if light {
        s.settings.color_mode = state::ColorMode::Light;
    }
    s.rail.toggle();
    s.rail_tab = state::RailTab::Browser;
    s.browser.host.set_mock_status(status);
}

/// Mid-download, as the first run shows it.
fn engine_downloading() -> browser_pane::EngineStatus {
    browser_pane::EngineStatus::Downloading { downloaded_bytes: 52_400_000, total_bytes: Some(124_800_000) }
}

/// Offline when the download began.
fn engine_failed() -> browser_pane::EngineStatus {
    let fault = browser_pane::Fault::Unreachable { host: "github.com".into(), why: browser_pane::Net::NotFound };
    browser_pane::EngineStatus::Failed(browser_pane::Failure { fault, retry_at: None })
}

/// The Changes tab with a modified and an added file (fixture scenes only).
fn scene_changes(s: &mut state::Molly) {
    use rune_kit::diff::{FileDiff, FileStatus};
    let here = std::env::current_dir().map(|d| d.to_string_lossy().into_owned()).unwrap_or_default();
    s.projects.push(state::Project { id: 900, name: "molly".into(), path: here.clone() });
    // A scene owns its Git status and diff; selecting a real folder would read the checkout.
    s.active_project = Some(900);
    s.auto_refresh.root = Some(here.clone());
    git_actions::scene_status(s);
    s.rail.toggle();
    s.rail_tab = state::RailTab::Changes;
    let old = "fn greet(name: &str) -> String {\n    format!(\"Hello {name}\")\n}\n\nfn main() {\n    println!(\"{}\", greet(\"world\"));\n}\n";
    let new = "/// Greets someone by name, falling back to a friendly default.\nfn greet(name: &str) -> String {\n    let name = if name.is_empty() { \"there\" } else { name };\n    format!(\"Hello, {name}!\")\n}\n\nfn main() {\n    println!(\"{}\", greet(\"world\"));\n}\n";
    let mut added =
        FileDiff::from_texts("src/farewell.rs", "", "pub fn farewell() -> &'static str {\n    \"Goodbye\"\n}\n");
    added.status = FileStatus::Added;
    added.old_path = None;
    let files = vec![FileDiff::from_texts("src/main.rs", old, new), added];
    s.land_changes(s.rail_req, &here, "main".into(), files, 2, Vec::new());
}

/// Changes with a comment open under the added `format!` line.
fn scene_diff_note(s: &mut state::Molly) {
    use rune_kit::diff::{LineRange, LineRef, Side};
    scene_changes(s);
    rail::open_diff_note(s, LineRange::line(0, LineRef::new(Side::New, 4)), &mut Tx::default());
}

fn on_ime(s: &mut state::Molly, ime: &rune::Ime, _: &mut Tx) -> bool {
    if s.terminal_shown() && s.term_focused {
        s.terminal_ime(ime)
    } else {
        crate::design::live::ime(s, ime) || s.browser.ime(ime)
    }
}

/// Variables a parent Claude Code session scopes to itself (its message socket and token, its
/// session and task ids). A Molly started from one would hand them to every agent and shell it
/// opens, and its own agents would read them back in `env`.
const INHERITED_SESSION_VARS: &[&str] = &[
    "CLAUDE_CODE_MESSAGING_SOCKET",
    "CLAUDE_CODE_MESSAGING_TOKEN",
    "CLAUDE_CODE_SESSION_ID",
    "CLAUDE_CODE_SESSION_ATTENDED",
    "CLAUDE_CODE_CHILD_NOTES_DIR",
    "CLAUDE_CODE_CHILD_SESSION",
    "CLAUDE_CODE_TASK_LIST_ID",
    "CLAUDE_PID",
];

/// The face code and terminals are set in, the same on every system. Rune brings Inter itself.
const MONO: &str = "Geist Mono, ui-monospace";
static MONO_FACES: [&[u8]; 2] = [
    include_bytes!("../packaging/fonts/GeistMono-Regular.ttf"),
    include_bytes!("../packaging/fonts/GeistMono-Medium.ttf"),
];

/// How big the window opens, without what the system puts around it.
const WINDOW: (f32, f32) = (1240.0, 780.0);

/// Whether the window, with the system's title bar over it, fits a screen with this many pixels free.
fn fits_screen((w, h): (u32, u32), scale: f64) -> bool {
    f64::from(w) >= f64::from(WINDOW.0) * scale && f64::from(h) >= f64::from(WINDOW.1 + 40.0) * scale
}

/// Opens the window inside a small screen: the bottom of a chat, where you write, would be under its
/// edge or the taskbar. macOS does this by itself.
fn keep_on_screen(window: &rune::WindowHandle) {
    if window.display().is_some_and(|d| !fits_screen(d.work_area().1, d.scale)) {
        window.resize_instant(WINDOW);
        window.center();
    }
}

fn molly_app(spec: AppSpec<state::Molly>) -> App<state::Molly> {
    for face in MONO_FACES {
        rune::text::add_font(face);
    }
    // The system's own names for these end in dots, which Molly's never do.
    rune::set_labels(|label| match label {
        rune::Label::SaveImageAs => Some("Save Image".into()),
        rune::Label::StartDictation => Some("Start Dictation".into()),
        _ => None,
    });
    // A picture drawn with `--settle` waits for the pictures in it.
    let app = App::new(spec).settle_ready(std::time::Duration::from_secs(5), state::Molly::pictures_landed);
    #[cfg(target_os = "linux")]
    let app = app.on_popup_menu(overlays::open_native_popup);
    // Elsewhere a titlebar of the app's own would replace the system's.
    #[cfg(target_os = "macos")]
    let app = app.titlebar(window_buttons::titlebar(true, 1.0));
    let mut opened = false;
    app.on_window(move |window| {
        // Made again later it has the size you gave it.
        if !std::mem::replace(&mut opened, true) {
            keep_on_screen(window);
        }
        #[cfg(target_os = "macos")]
        window_buttons::attach(window);
        alerts::attach(window);
    })
}

fn main() {
    for name in INHERITED_SESSION_VARS {
        // SAFETY: this is the first thing `main` does, before any thread exists.
        unsafe { std::env::remove_var(name) };
    }
    // Waits for the Molly that started it to be gone, to end the agents that one left.
    #[cfg(windows)]
    if std::env::args().nth(1).as_deref() == Some(agent::guard::FLAG) {
        return agent::guard::watch();
    }
    // The MCP server an agent starts for browser tools: no window, no single-instance check.
    if std::env::args().skip(1).any(|a| a == "--mcp-browser") {
        std::process::exit(browser_agent::serve());
    }
    // A board's picture for its agent, drawn off screen.
    if std::env::args().skip(1).any(|a| a == board::look::FLAG) {
        std::process::exit(board::look::draw());
    }
    // `molly terminal ...` drives the running app's terminal from the shell.
    let args: Vec<String> = std::env::args().skip(1).collect();
    if let [flag, port] = args.as_slice()
        && flag == "--verify-bundled-browser"
    {
        match port.parse::<u16>().map_err(|e| e.to_string()).and_then(browser::verify_bundled_browser) {
            Ok(()) => println!("bundled browser loaded the offline smoke page"),
            Err(e) => {
                eprintln!("bundled browser: {e}");
                std::process::exit(1);
            }
        }
        return;
    }
    if matches!(args.first().map(String::as_str), Some("terminal" | "host")) {
        desktop::attach_console();
    }
    if args.first().map(String::as_str) == Some("terminal") {
        std::process::exit(terminal_control::cli(&args[1..]));
    }
    // `molly host` runs paired chats' turns for another Mac.
    if args.first().map(String::as_str) == Some("host") {
        let mut address = None;
        let mut provider = None;
        let mut code = std::env::var(host::CODE_ENV).unwrap_or_default();
        let mut rest = args[1..].iter();
        while let Some(arg) = rest.next() {
            match arg.as_str() {
                "--provider" => provider = rest.next().map(String::as_str),
                "--address" => address = rest.next().cloned(),
                "--code" => code = rest.next().cloned().unwrap_or_default(),
                _ => {}
            }
        }
        let Some(address) = address else {
            eprintln!("usage: molly host --address <path> --provider <agent> --code <code>");
            return;
        };
        if let Err(why) = host::serve(std::path::Path::new(&address), &code, provider) {
            eprintln!("molly host: {why}");
            std::process::exit(1);
        }
        return;
    }
    // Rune draws off screen in shipped builds for `board::look` alone: its own flags (`--snap`,
    // `--script`) aren't Molly's, and one would leave this Molly half off screen. Nor does it time
    // what the person does because some other program's tracing is set up.
    if cfg!(not(debug_assertions)) {
        let rune_flag = |arg: &&String| {
            rune::tooling::flags()
                .iter()
                .any(|flag| arg.split('=').next() == Some(flag.name) || flag.short == Some(arg.as_str()))
        };
        if let Some(arg) = args.iter().find(rune_flag) {
            desktop::attach_console();
            eprintln!("molly: {arg} isn't an option");
            std::process::exit(2);
        }
        if std::env::var_os("RUNE_PERF").is_none() {
            // SAFETY: no thread exists yet.
            unsafe { std::env::set_var("RUNE_PERF", "0") };
        }
    }
    // One Molly at a time: a second launch brings the first one's window forward instead.
    // A run on its own data folder (`RUNE_DIRS_ROOT`) is a separate Molly and may run beside it.
    if !rune::is_headless() && std::env::var_os("RUNE_DIRS_ROOT").is_none() && !rune::single_instance(store::APP_ID) {
        return;
    }
    crash::install();
    // Linux matches the window to its app menu entry (`com.chloevpin.molly.desktop`) by this id.
    rune::set_app_id(store::APP_ID);
    // macOS shows the bundle's icon; elsewhere the window and taskbar take this one.
    #[cfg(not(target_os = "macos"))]
    if let Err(e) = rune::set_app_icon(include_bytes!("../packaging/Molly-256.png").as_slice()) {
        eprintln!("molly: {e}");
    }
    let init = state::Molly::start_loading();
    let display_hz = std::rc::Rc::new(std::cell::Cell::new(None::<f64>));
    let app = molly_app(AppSpec {
        size: WINDOW,
        // Room for the sidebar at its narrowest beside one chat at its minimum; the rail floats
        // over the chat below that (`shell::Extents`).
        min_size: Some((560.0, 480.0)),
        scenes: &[
            ("default", |_| {}),
            ("new-chat", |s| scene_new_chat(s, false)),
            ("first-chat", |s| scene_first_chat(s, false)),
            ("light-first-chat", |s| scene_first_chat(s, true)),
            ("large-project", scene_large_project),
            ("large-project-search", |s| {
                scene_large_project(s);
                s.open_palette();
                s.palette_query.text = "Unicode".into();
            }),
            ("light-new-chat", |s| scene_new_chat(s, true)),
            ("light-split-rail", |s: &mut state::Molly| {
                s.settings.color_mode = state::ColorMode::Light;
                panes::scenes::grid(s);
                s.rail.toggle();
                s.rail_tab = state::RailTab::Terminal;
            }),
            ("update", scene_update),
            ("light-update", |s: &mut state::Molly| {
                s.settings.color_mode = state::ColorMode::Light;
                scene_update(s);
            }),
            ("timeline", scene_timeline),
            ("context-parts", |s| scene_context(s, false, context_card::scenes::with_parts)),
            ("light-context-parts", |s| scene_context(s, true, context_card::scenes::with_parts)),
            ("context-total", |s| scene_context(s, false, context_card::scenes::total_only)),
            ("light-context-total", |s| scene_context(s, true, context_card::scenes::total_only)),
            ("context-limit", |s| scene_context(s, false, context_card::scenes::near_limit)),
            ("light-context-limit", |s| scene_context(s, true, context_card::scenes::near_limit)),
            ("context-new", |s| scene_context(s, false, context_card::scenes::just_started)),
            ("context-codex", |s| scene_context(s, false, context_card::scenes::codex_split)),
            ("light-context-codex", |s| scene_context(s, true, context_card::scenes::codex_split)),
            ("context-split", |s| {
                panes::scenes::grid(s);
                let fills = [context_card::scenes::with_parts, context_card::scenes::codex_split, context_card::scenes::total_only];
                for (t, fill) in s.threads.iter_mut().zip(fills) { fill(t) }
            }),
            ("answer", pages::reading_scenes::answer),
            ("answer-tables", pages::reading_scenes::wide_tables),
            ("chat-long", pages::reading_scenes::long),
            ("trail-short", pages::trail_scenes::short),
            ("own-code", pages::trail_scenes::own_code),
            ("trail-own-tools", pages::trail_scenes::own_tools),
            ("to-do-answer", pages::trail_scenes::to_do),
            ("trail-long", pages::trail_scenes::long),
            ("trail-pages", pages::trail_scenes::pages),
            ("shown-cards", pages::trail_scenes::shown),
            ("trail-failed", pages::trail_scenes::failed),
            ("trail-many-failed", pages::trail_scenes::many_failed),
            ("trail-agents", pages::trail_scenes::agents),
            ("trail-plan", pages::trail_scenes::planned),
            ("team", pages::trail_scenes::team),
            ("team-open", pages::trail_scenes::team_open),
            ("team-trouble", pages::trail_scenes::team_trouble),
            ("team-asks", pages::trail_scenes::team_asks),
            ("team-question", pages::trail_scenes::team_question),
            ("team-only", pages::trail_scenes::team_only),
            ("team-split", pages::trail_scenes::team_split),
            ("team-play", pages::trail_scenes::team_play),
            ("team-done", pages::trail_scenes::team_done),
            ("team-answers", pages::trail_scenes::team_answers),
            ("helpers-play", pages::trail_scenes::helpers_play),
            ("trail-plan-done", pages::trail_scenes::planned_done),
            ("trail-web", pages::trail_scenes::web),
            ("trail-sources", pages::trail_scenes::sources),
            ("trail-edges", pages::trail_scenes::edges),
            ("trail-live", pages::trail_scenes::live),
            ("trail-retrying", pages::trail_scenes::retrying),
            ("trail-streaming", pages::trail_scenes::streaming),
            ("trail-play", pages::trail_scenes::play),
            ("trail-play-talk", pages::trail_scenes::play_talk),
            ("trail-play-long", pages::trail_scenes::play_long),
            ("trouble-play", pages::trail_scenes::trouble),
            ("offline-play", pages::trail_scenes::offline),
            ("offline-long", pages::trail_scenes::offline_long),
            ("light-offline-long", |s: &mut state::Molly| { pages::trail_scenes::offline_long(s); s.settings.color_mode = state::ColorMode::Light; }),
            ("trouble-long", pages::trail_scenes::trouble_long),
            ("light-trouble-play", |s: &mut state::Molly| { pages::trail_scenes::trouble(s); s.settings.color_mode = state::ColorMode::Light; }),
            ("trail-busy", pages::trail_scenes::busy),
            ("trail-split", pages::trail_scenes::split),
            ("activity-steps", |s| scene_activity(s, false)),
            ("activity-output", |s| scene_activity(s, true)),
            ("ask", pages::ask_scenes::one),
            ("light-ask", |s: &mut state::Molly| { pages::ask_scenes::one(s); pages::ask_scenes::light(s); }),
            ("ask-three", pages::ask_scenes::first_of_three),
            ("light-ask-three", |s: &mut state::Molly| { pages::ask_scenes::first_of_three(s); pages::ask_scenes::light(s); }),
            ("ask-pictures", pages::ask_scenes::pictures),
            ("light-ask-pictures", |s: &mut state::Molly| { pages::ask_scenes::pictures(s); pages::ask_scenes::light(s); }),
            ("ask-several", pages::ask_scenes::several),
            ("light-ask-several", |s: &mut state::Molly| { pages::ask_scenes::several(s); pages::ask_scenes::light(s); }),
            ("ask-typed", pages::ask_scenes::typed),
            ("light-ask-typed", |s: &mut state::Molly| { pages::ask_scenes::typed(s); pages::ask_scenes::light(s); }),
            ("ask-command", pages::ask_scenes::command),
            ("light-ask-command", |s: &mut state::Molly| { pages::ask_scenes::command(s); pages::ask_scenes::light(s); }),
            ("ask-long-change", pages::ask_scenes::long_change),
            ("ask-long-file", pages::ask_scenes::long_file),
            ("ask-new-file", pages::ask_scenes::new_file),
            ("ask-new-file-beside", pages::ask_scenes::new_file_beside),
            ("ask-long-command", pages::ask_scenes::long_command),
            ("ask-folder", pages::ask_scenes::folder),
            ("ask-command-elsewhere", pages::ask_scenes::command_elsewhere),
            ("light-ask-command-elsewhere", |s: &mut state::Molly| { pages::ask_scenes::command_elsewhere(s); pages::ask_scenes::light(s); }),
            ("light-ask-folder", |s: &mut state::Molly| { pages::ask_scenes::folder(s); pages::ask_scenes::light(s); }),
            ("ask-plan", pages::ask_scenes::plan),
            ("light-ask-plan", |s: &mut state::Molly| { pages::ask_scenes::plan(s); pages::ask_scenes::light(s); }),
            ("ask-answered", pages::ask_scenes::answered),
            ("light-ask-answered", |s: &mut state::Molly| { pages::ask_scenes::answered(s); pages::ask_scenes::light(s); }),
            ("ask-later", pages::ask_scenes::later),
            ("light-ask-later", |s: &mut state::Molly| { pages::ask_scenes::later(s); pages::ask_scenes::light(s); }),
            ("permission-review", scene_review),
            ("permission-molly", |s| scene_permission_molly(s, false)),
            ("light-permission-molly", |s| scene_permission_molly(s, true)),
            ("permission-many", |s| scene_permission_many(s, false)),
            ("light-permission-many", |s| scene_permission_many(s, true)),
            ("workspace-newer", scene_newer_workspace),
            ("workspace-rollback", |s| scene_recovery(s, &[
                ("workspace.json", include_str!("../fixtures/workspace-v1/workspace.json")),
                ("threads/7.json", include_str!("../fixtures/workspace-v1/threads/7.json")),
                ("threads/8.json", include_str!("../fixtures/workspace-v1/threads/8.json")),
                ("workspace.json.bak", r#"{"version":2,"settings":{"color_mode":"FutureMode"}}"#),
            ])),
            ("workspace-checking", |s| {
                scene_newer_workspace(s);
                s.update_checking = true;
            }),
            ("workspace-update", |s| {
                scene_newer_workspace(s);
                scene_update(s);
            }),
            ("workspace-draft", |s| {
                scene_newer_workspace(s);
                s.composer = rune::TextEdit::new("Review the new project settings before release.");
            }),
            ("workspace-toast", |s| {
                scene_newer_workspace(s);
                s.composer = rune::TextEdit::new("Please review the workspace settings.");
                s.submit_composer();
            }),
            ("workspace-conflict", |s| scene_recovery(s, &[("workspace.json",
                r#"{"projects":[{"id":1,"name":"Notebook","path":"/Notebook"},{"id":1,"name":"Notes","path":"/Notes"}]}"#)])),
            ("workspace-chat-conflict", |s| scene_recovery(s, &[("workspace.json",
                r#"{"threads":[{"id":3,"title":"Check the migrations for the internationalization service"},{"id":3,"title":"Review the Japanese and French translations in the settings window"}]}"#)])),
            ("workspace-unreadable", |s| scene_recovery(s, &[("workspace.json", "{")])),
            ("workspace-damaged", scene_damaged_workspace),
            ("light-workspace-damaged", |s| {
                scene_damaged_workspace(s);
                s.settings.color_mode = state::ColorMode::Light;
            }),
            ("workspace-damaged-chat", scene_damaged_chat),
            ("light-workspace-damaged-chat", |s| {
                scene_damaged_chat(s);
                s.settings.color_mode = state::ColorMode::Light;
            }),
            ("workspace-in-use", scene_workspace_in_use),
            ("workspace-in-use-settings", |s| {
                scene_workspace_in_use(s);
                s.route = state::Route::Settings(state::SettingsSection::Appearance);
            }),
            ("workspace-in-use-prs", |s| {
                scene_workspace_in_use(s);
                s.route = state::Route::PullRequests;
            }),
            ("workspace-in-use-board", |s| {
                scene_workspace_in_use(s);
                s.active_thread = Some(7);
                if let Some(t) = s.threads.iter_mut().find(|t| t.id == 7) { t.board.open = true; }
            }),
            ("light-workspace-in-use", |s| {
                scene_workspace_in_use(s);
                s.settings.color_mode = state::ColorMode::Light;
            }),
            ("quit-unsaved", scene_quit_unsaved),
            ("light-quit-unsaved", |s| {
                scene_quit_unsaved(s);
                s.settings.color_mode = state::ColorMode::Light;
            }),
            ("workspace-pending-prior", |s| scene_recovery(s, &[
                ("workspace.json", r#"{"threads":[{"id":7,"title":"Review the import"}],"active_thread":7}"#),
                ("threads/7.json", include_str!("../fixtures/workspace-v1/threads/7.json")),
                ("pending-save/workspace.json", "{"),
            ])),
            ("workspace-pending", |s| scene_recovery(s, &[
                ("workspace.json", "{}"),
                ("pending-save/workspace.json", r#"{"threads":[{"id":7,"title":"Review the import"}]}"#),
                ("pending-save/threads/7.json", "["),
            ])),
            ("workspace-backup", |s| scene_recovery(s, &[("workspace.json", "{"), ("workspace.json.bak", "{}")])),
            ("light-timeline", |s: &mut state::Molly| {
                s.settings.color_mode = state::ColorMode::Light;
                scene_timeline(s);
            }),
            ("form", scene_form),
            ("preparing", |s: &mut state::Molly| scene_preparing(s, false)),
            ("light-preparing", |s: &mut state::Molly| scene_preparing(s, true)),
            ("preparing-copy", |s: &mut state::Molly| {
                scene_preparing(s, false);
                s.threads[0].preparing = Some(thread::Preparing::from("Making its own copy").been_going());
            }),
            ("preparing-typed", |s: &mut state::Molly| {
                scene_preparing(s, false);
                s.draft_thread = Some(1);
                s.composer = rune::TextEdit::new("Also check the logout page");
            }),
            ("light-preparing-typed", |s: &mut state::Molly| {
                scene_preparing(s, true);
                s.draft_thread = Some(1);
                s.composer = rune::TextEdit::new("Also check the logout page");
            }),
            ("chat-env", |s: &mut state::Molly| {
                scene_preparing(s, false);
                s.threads[0].preparing = None;
                s.threads[0].status = thread::ThreadStatus::Idle;
                s.threads[0].worktree_branch = Some("molly/fix-the-login-1".into());
                s.threads[0].cwd = Some("/Users/molly/.molly/worktrees/fix-the-login-1".into());
                s.overlay = Some(state::Overlay::ComposerMenu(state::ComposerMenuKind::Environment));
            }),
            ("closed-while-asking", |s: &mut state::Molly| scene_closed_while_asking(s, false)),
            ("light-closed-while-asking", |s: &mut state::Molly| scene_closed_while_asking(s, true)),
            ("trouble-busy", |s: &mut state::Molly| scene_trouble(s, false, 1)),
            ("light-trouble-busy", |s: &mut state::Molly| scene_trouble(s, true, 1)),
            ("trouble-opened", |s| { scene_trouble(s, false, 2); s.expanded_tools.insert("2:run:1".into()); }),
            ("trouble-stopped", |s: &mut state::Molly| scene_trouble(s, false, 2)),
            ("light-trouble-stopped", |s: &mut state::Molly| scene_trouble(s, true, 2)),
            ("trouble-offline", |s: &mut state::Molly| scene_trouble(s, false, 3)),
            ("light-trouble-offline", |s: &mut state::Molly| scene_trouble(s, true, 3)),
            ("agent-silent", |s: &mut state::Molly| scene_agent_silent(s, false)),
            ("light-agent-silent", |s: &mut state::Molly| scene_agent_silent(s, true)),
            ("agent-sign-in", |s: &mut state::Molly| scene_agent_sign_in(s, false)),
            ("agent-sign-in-opened", |s: &mut state::Molly| { scene_agent_sign_in(s, false); s.expanded_tools.insert("1:sign-in:1".into()); }),
            ("agent-sign-in-ask", |s: &mut state::Molly| { scene_agent_sign_in(s, false); s.threads[0].signing_in = None; }),
            ("light-agent-sign-in-ask", |s: &mut state::Molly| { scene_agent_sign_in(s, true); s.threads[0].signing_in = None; s.expanded_tools.insert("1:sign-in:1".into()); }),
            ("light-agent-sign-in", |s: &mut state::Molly| scene_agent_sign_in(s, true)),
            ("agent-retrying", |s: &mut state::Molly| scene_agent_retrying(s, false)),
            ("light-agent-retrying", |s: &mut state::Molly| scene_agent_retrying(s, true)),
            ("folder-missing", |s: &mut state::Molly| scene_folder_missing(s, false)),
            ("light-folder-missing", |s: &mut state::Molly| scene_folder_missing(s, true)),
            ("settings-about", |s| {
                s.open_settings(state::SettingsSection::General);
                s.pending_focus = Some("advanced-show-logs");
            }),
            ("settings-theme-add", |s| {
                s.open_settings(state::SettingsSection::Appearance);
                s.settings_rest = true;
            }),
            ("settings-mcp", scene_mcp),
            ("settings-mcp-empty", |s| s.open_settings(state::SettingsSection::Mcp)),
            ("settings-mcp-add", |s| {
                s.open_settings(state::SettingsSection::Mcp);
                s.mcp_adding = true;
            }),
            ("settings-models-empty", |s| s.open_settings(state::SettingsSection::Models)),
            ("settings-models-no-results", |s| {
                scene_models(s);
                s.open_settings(state::SettingsSection::Models);
                s.settings_models_query = rune::TextEdit::new("embedding");
            }),
            ("settings-worktrees-empty", |s| s.open_settings(state::SettingsSection::Worktrees)),
            ("bring-in", bring_in::scenes::list),
            ("bring-in-opened", bring_in::scenes::opened),
            ("bring-in-running", bring_in::scenes::running),
            ("bring-in-ended", bring_in::scenes::ended),
            ("bring-in-none", bring_in::scenes::none),
            ("bring-in-chat", bring_in::scenes::brought),
            ("settings-archived-empty", |s| s.open_settings(state::SettingsSection::Archived)),
            ("settings-archived-no-results", |s| {
                panes::scenes::chats(s);
                s.threads[0].archived = true;
                s.active_thread = None;
                s.open_settings(state::SettingsSection::Archived);
                s.settings_archive_query = rune::TextEdit::new("export audit");
            }),
            ("settings-archived-large", |s| {
                scene_large_project(s);
                for chat in &mut s.threads {
                    chat.archived = true;
                }
                s.active_thread = None;
                s.open_settings(state::SettingsSection::Archived);
            }),
            ("settings-archived-read", |s| {
                pages::reading_scenes::answer(s);
                let id = s.active_thread.take().unwrap();
                s.threads.iter_mut().find(|t| t.id == id).unwrap().archived = true;
                s.open_settings(state::SettingsSection::Archived);
                s.read_archived(id);
            }),
            ("settings-worktrees", |s: &mut state::Molly| worktrees::scene(s, false)),
            ("light-settings-worktrees", |s: &mut state::Molly| worktrees::scene(s, true)),
            ("worktree-failed", |s: &mut state::Molly| worktrees::failed_scene(s, false)),
            ("light-worktree-failed", |s: &mut state::Molly| worktrees::failed_scene(s, true)),
            ("closed-chat", |s: &mut state::Molly| {
                s.composer.text = "testtest".into();
                s.send_composer();
                s.sidebar.toggle();
            }),
            ("open-chat", |s: &mut state::Molly| {
                s.composer.text = "testtest".into();
                s.send_composer();
            }),
            ("rail", |s: &mut state::Molly| s.rail.toggle()),
            ("window-buttons-hidden", |s: &mut state::Molly| {
                panes::scenes::chats(s);
                s.settings.window_buttons = false;
            }),
            ("settings-general", |s: &mut state::Molly| {
                s.open_settings(state::SettingsSection::General)
            }),
            ("settings-appearance", |s: &mut state::Molly| {
                s.open_settings(state::SettingsSection::Appearance)
            }),
            ("settings-advanced", |s: &mut state::Molly| {
                s.notices = Some(licences::FILE.into());
                s.open_settings(state::SettingsSection::General)
            }),
            ("light-settings-advanced", |s: &mut state::Molly| {
                s.settings.color_mode = state::ColorMode::Light;
                s.notices = Some(licences::FILE.into());
                s.open_settings(state::SettingsSection::General)
            }),
            ("pull-requests", |s: &mut state::Molly| {
                s.route = state::Route::PullRequests
            }),
            ("prs", |s: &mut state::Molly| pull_requests::scene(s, false)),
            ("prs-empty", pull_requests::empty_scene),
            ("pr-detail", |s: &mut state::Molly| pr_detail::scene(s)),
            ("chat-org", chat_org::scene),
            ("sidebar", chat_org::sidebar_scene),
            ("sidebar-numbers", |s| {
                chat_org::sidebar_scene(s);
                s.chat_numbers = chat_numbers::Numbers::held();
            }),
            ("chat-answer", |s: &mut state::Molly| { scene_pictures(s); sidebar::chats_scene(s, 12); pages::reading_scenes::fixed(s); }),
            ("chat-answer-review", |s: &mut state::Molly| { scene_pictures(s); sidebar::chats_scene(s, 12); pages::reading_scenes::fixed(s); git_actions::after_answer_scene(s); }),
            ("sidebar-chats", |s: &mut state::Molly| sidebar::chats_scene(s, 12)),
            ("sidebar-chats-failed", sidebar::failed_scene),
            ("sidebar-chats-few", |s: &mut state::Molly| sidebar::chats_scene(s, 3)),
            ("sidebar-chats-many", |s: &mut state::Molly| sidebar::chats_scene(s, 40)),
            ("sidebar-chats-narrow", |s: &mut state::Molly| {
                sidebar::chats_scene(s, 12);
                s.sidebar.set_width(theme::SIDEBAR_MIN_W);
            }),
            ("project-away", project_folders::scenes::chat),
            ("project-away-new", project_folders::scenes::new_chat),
            ("project-away-refused", project_folders::scenes::refused),
            ("row-menu", chat_org::row_menu_scene),
            ("board", board::scenes::board),
            ("board-empty", board::scenes::empty),
            ("board-design", board::scenes::designs),
            ("board-design-picked", board::scenes::design_picked),
            ("board-design-adjust", board::scenes::design_adjust),
            ("board-design-menu", board::scenes::design_menu),
            ("board-design-versions", board::scenes::design_versions),
            ("board-design-wish", board::scenes::design_wish),
            ("board-selected", board::scenes::selected),
            ("board-new-chat", board::scenes::new_chat),
            ("board-note-page", board::scenes::note_page),
            ("board-working", board::scenes::working),
            ("board-question", board::scenes::question),
            ("board-many", board::scenes::many),
            ("board-far", board::scenes::far),
            ("board-agent", board::scenes::agent),
            ("board-sketch", board::scenes::sketched),
            ("board-chats", board::scenes::chat_cards),
            ("board-chat-list", board::scenes::chat_list),
            ("board-pen", board::scenes::sketch_pen),
            ("board-next", board::scenes::sketch_next),
            ("board-style", board::scenes::sketch_picked),
            ("board-attached", board::scenes::attached),
            ("board-agent-asks", board::scenes::agent_asks),
            ("board-news", board::scenes::news),
            ("board-asks", board::scenes::asks_here),
            ("board-asks-first", board::scenes::asks_first),
            ("split-grid", panes::scenes::grid),
            ("split-trio", panes::scenes::trio),
            ("split-errors", panes::scenes::errors),
            ("above-box", panes::scenes::above_box),
            ("above-box-edit", panes::scenes::above_box_edit),
            ("above-box-edit-mark", panes::scenes::above_box_edit_mark),
            ("above-box-edit-file", panes::scenes::above_box_edit_file),
            ("box-attachments", pages::composer_scenes::attachments),
            ("box-context", pages::composer_scenes::page_context),
            ("box-one-attachment", pages::composer_scenes::one_attachment),
            ("box-twenty-attachments", pages::composer_scenes::twenty_attachments),
            ("box-sent", pages::composer_scenes::sent),
            ("box-pills", pages::composer_scenes::pills),
            ("box-new-chat-pills", pages::composer_scenes::new_chat_pills),
            ("box-new-chat-company", pages::composer_scenes::new_chat_company),
            ("box-running", pages::composer_scenes::running),
            ("box-running-empty", pages::composer_scenes::running_empty),
            ("box-asks-next", pages::composer_scenes::asks_next),
            ("box-worktree", pages::composer_scenes::worktree),
            ("trust-folder", |s| trust::scene(s, true)),
            ("trust-waits", |s| trust::scene(s, false)),
            ("copy-add", |s| copy_back::scene(s, false)),
            ("copy-clash", |s| copy_back::scene(s, true)),
            ("box-long-model", pages::composer_scenes::long_model),
            ("box-long-text", pages::composer_scenes::long_text),
            ("box-long-paste", pages::composer_scenes::long_paste),
            ("box-long-paste-sent", pages::composer_scenes::long_paste_sent),
            ("box-full", pages::composer_scenes::full),
            ("box-full-pane", pages::composer_scenes::full_pane),
            ("box-dropping", pages::composer_scenes::dropping),
            ("box-signed-out", pages::composer_scenes::signed_out),
            ("box-no-agent", pages::composer_scenes::no_agent),
            ("box-menu", pages::composer_scenes::menu),
            ("box-panes", pages::composer_scenes::panes),
            ("box-contrast", pages::composer_scenes::more_contrast),
            ("box-keep", pages::composer_scenes::keep),
            ("box-drafts", pages::composer_scenes::drafts),
            ("box-drafts-worktree", pages::composer_scenes::drafts_worktree),
            ("box-drafts-new-chat", pages::composer_scenes::drafts_new_chat),
            ("box-drafts-menu", pages::composer_scenes::drafts_menu),
            ("markdown", panes::scenes::markdown),
            ("markdown-top", panes::scenes::markdown_top),
            ("markdown-lists", panes::scenes::markdown_lists),
            ("markdown-code", panes::scenes::markdown_code),
            ("markdown-end", panes::scenes::markdown_end),
            ("split-rail", |s: &mut state::Molly| {
                panes::scenes::grid(s);
                s.rail.toggle();
                s.rail_tab = state::RailTab::Terminal;
            }),
            ("split-drag-right", panes::scenes::drag_right),
            ("split-drag-top", panes::scenes::drag_top),
            ("split-drag-full", panes::scenes::drag_over_full),
            ("split-drag-idle", panes::scenes::drag_idle),
            ("light-split-grid", |s: &mut state::Molly| {
                s.settings.color_mode = state::ColorMode::Light;
                panes::scenes::grid(s)
            }),
            ("light-split-drag-right", |s: &mut state::Molly| {
                s.settings.color_mode = state::ColorMode::Light;
                panes::scenes::drag_right(s)
            }),
            // A name too long for one line shows whole.
            ("delete-confirm", |s: &mut state::Molly| {
                chat_org::sidebar_scene(s);
                s.threads[0].title = "Find out why the login redirect loses the address that was asked for".into();
                s.overlay = Some(state::Overlay::ConfirmDelete(s.threads[0].id));
            }),
            ("archive-confirm", |s: &mut state::Molly| scene_archive_confirm(s, false)),
            ("light-archive-confirm", |s: &mut state::Molly| scene_archive_confirm(s, true)),
            ("settings-chats", |s: &mut state::Molly| s.open_settings(state::SettingsSection::Chats)),
            ("settings-when-agents-ask", |s: &mut state::Molly| {
                s.open_settings(state::SettingsSection::Chats);
                s.overlay = Some(state::Overlay::WhenAgentsAskMenu);
            }),
            ("settings-shortcuts", |s: &mut state::Molly| s.open_settings(state::SettingsSection::Shortcuts)),
            ("settings-shortcut-mode", |s| {
                s.open_settings(state::SettingsSection::Shortcuts);
                s.settings_shortcuts_query.text = "Switch mode".into();
            }),
            ("settings-shortcuts-changed", |s| {
                s.open_settings(state::SettingsSection::Shortcuts);
                for (id, now) in [("⌘N", "⌘P"), ("⇧⌘B", "⌘B")] { s.settings.keys.set(id, now); }
            }),
            ("settings-shortcuts-press", |s| {
                s.open_settings(state::SettingsSection::Shortcuts);
                s.changing_keys = Some(keymap::Changing::new(0, "⌘N"));
            }),
            ("settings-shortcuts-taken", |s| {
                s.open_settings(state::SettingsSection::Shortcuts);
                let mut changing = keymap::Changing::new(0, "⌘N");
                changing.trouble = Some(keymap::Trouble::Taken { by: "⌘K", chord: "⌘K".into() });
                s.changing_keys = Some(changing);
            }),
            ("settings-shortcuts-empty", |s| {
                s.open_settings(state::SettingsSection::Shortcuts);
                s.settings_shortcuts_query.text = "Split terminal".into();
            }),
            ("settings-no-results", |s| {
                s.open_settings(state::SettingsSection::General);
                s.settings_search.text = "Mouse gestures".into();
            }),
            // Chat backgrounds over a chat and a new chat (`backdrop.rs`); the picture is
            // prepared synchronously here so a snapshot shows it.
            ("backdrop", |s: &mut state::Molly| scene_backdrop(s, backdrop::Source::Preset(backdrop::Preset::Shore), false, true)),
            ("light-backdrop", |s: &mut state::Molly| scene_backdrop(s, backdrop::Source::Preset(backdrop::Preset::Shore), true, true)),
            ("backdrop-new-chat", |s: &mut state::Molly| scene_backdrop(s, backdrop::Source::Preset(backdrop::Preset::Shore), false, false)),
            ("themes", |s: &mut state::Molly| { scene_themes(s); s.open_settings(state::SettingsSection::Appearance); }),
            ("themes-chat", |s: &mut state::Molly| { scene_timeline(s); scene_themes(s); }),
            ("themes-changes", |s: &mut state::Molly| { scene_changes(s); scene_themes(s); }),
            ("backdrop-settings", |s: &mut state::Molly| {
                scene_backdrop(s, backdrop::Source::Preset(backdrop::Preset::Shore), false, true);
                s.open_settings(state::SettingsSection::Appearance);
            }),
            // Each texture drawn into the picture (`backdrop/textures.rs`), on a new chat.
            ("backdrop-stipple", |s: &mut state::Molly| {
                s.settings.backdrop.effect = backdrop::Effect::Stipple;
                scene_backdrop(s, backdrop::Source::Preset(backdrop::Preset::Shore), false, false);
            }),
            ("light-backdrop-stipple", |s: &mut state::Molly| {
                s.settings.backdrop.effect = backdrop::Effect::Stipple;
                scene_backdrop(s, backdrop::Source::Preset(backdrop::Preset::Shore), true, false);
            }),
            ("backdrop-engraving", |s: &mut state::Molly| {
                s.settings.backdrop.effect = backdrop::Effect::Engraving;
                scene_backdrop(s, backdrop::Source::Preset(backdrop::Preset::Shore), false, false);
            }),
            ("light-backdrop-engraving", |s: &mut state::Molly| {
                s.settings.backdrop.effect = backdrop::Effect::Engraving;
                scene_backdrop(s, backdrop::Source::Preset(backdrop::Preset::Shore), true, false);
            }),
            ("backdrop-mosaic", |s: &mut state::Molly| {
                s.settings.backdrop.effect = backdrop::Effect::Mosaic;
                scene_backdrop(s, backdrop::Source::Preset(backdrop::Preset::Shore), false, false);
            }),
            ("light-backdrop-mosaic", |s: &mut state::Molly| {
                s.settings.backdrop.effect = backdrop::Effect::Mosaic;
                scene_backdrop(s, backdrop::Source::Preset(backdrop::Preset::Shore), true, false);
            }),
            ("backdrop-stitch", |s: &mut state::Molly| {
                s.settings.backdrop.effect = backdrop::Effect::Stitch;
                scene_backdrop(s, backdrop::Source::Preset(backdrop::Preset::Shore), false, false);
            }),
            ("light-backdrop-stitch", |s: &mut state::Molly| {
                s.settings.backdrop.effect = backdrop::Effect::Stitch;
                scene_backdrop(s, backdrop::Source::Preset(backdrop::Preset::Shore), true, false);
            }),
            // Live finishes, each alone, for checking the shader draws them (fixture only).
            ("backdrop-fx-tint", |s: &mut state::Molly| { s.settings.backdrop.tint = backdrop::Tint::Ember; scene_backdrop(s, backdrop::Source::Preset(backdrop::Preset::Shore), false, true) }),
            ("backdrop-fx-vignette", |s: &mut state::Molly| { s.settings.backdrop.vignette = 1.0; scene_backdrop(s, backdrop::Source::Preset(backdrop::Preset::Shore), false, true) }),
            ("backdrop-fx-grain", |s: &mut state::Molly| { s.settings.backdrop.grain = 1.0; scene_backdrop(s, backdrop::Source::Preset(backdrop::Preset::Shore), false, true) }),
            ("backdrop-fx-spotlight", |s: &mut state::Molly| {
                s.settings.backdrop.pointer = backdrop::Pointer::Spotlight;
                scene_backdrop(s, backdrop::Source::Preset(backdrop::Preset::Shore), false, true);
                s.backdrop_live.pointer.set([0.12, 0.45]);
                s.backdrop_live.presence.set(1.0);
                s.backdrop_live.inside = true;
                s.backdrop_live.target = [0.12, 0.45];
            }),
            ("backdrop-fx-reveal", |s: &mut state::Molly| {
                s.settings.backdrop.pointer = backdrop::Pointer::Reveal;
                scene_backdrop(s, backdrop::Source::Preset(backdrop::Preset::Shore), false, true);
                s.backdrop_live.pointer.set([0.12, 0.45]);
                s.backdrop_live.presence.set(1.0);
                s.backdrop_live.inside = true;
                s.backdrop_live.target = [0.12, 0.45];
            }),
            ("backdrop-fx-mist", |s: &mut state::Molly| {
                s.settings.backdrop.motion = backdrop::Motion::Mist;
                s.settings.backdrop.effect = backdrop::Effect::None;
                scene_backdrop(s, backdrop::Source::Preset(backdrop::Preset::Shore), false, false);
                s.backdrop_live.started -= std::time::Duration::from_secs_f32(20.0);
            }),
            ("backdrop-fx-ripple", |s: &mut state::Molly| {
                s.settings.backdrop.ripple = true;
                s.settings.backdrop.effect = backdrop::Effect::None;
                scene_backdrop(s, backdrop::Source::Preset(backdrop::Preset::Shore), false, false);
                s.backdrop_live.ripple.set([0.3, 0.12, 0.45, 0.0]);
            }),
            // Customize background as it opens (kept for new chats), then with a chat behind it.
            ("backdrop-preview", |s: &mut state::Molly| {
                scene_first_chat(s, false);
                s.open_backdrop_preview();
            }),
            ("light-backdrop-preview", |s: &mut state::Molly| {
                scene_first_chat(s, true);
                s.open_backdrop_preview();
            }),
            // The same with a picture of your own.
            ("backdrop-preview-yours", |s: &mut state::Molly| {
                let path = std::env::temp_dir().join("molly-backdrop-yours.png");
                let _ = backdrop::preset_pixels(backdrop::Preset::Shore, false).save(&path);
                s.settings.backdrop.source = backdrop::Source::Custom(path.to_string_lossy().into_owned());
                s.settings.backdrop.motion = backdrop::Motion::Mist;
                s.settings.backdrop.pointer = backdrop::Pointer::Spotlight;
                scene_first_chat(s, false);
                s.open_backdrop_preview();
            }),
            ("backdrop-preview-chats", |s: &mut state::Molly| {
                scene_backdrop(s, backdrop::Source::Preset(backdrop::Preset::Shore), false, false);
                s.active_thread = None;
                s.open_backdrop_preview();
            }),
            ("backdrop-vis-0", |s: &mut state::Molly| { s.settings.backdrop.visibility = 0.0; scene_backdrop(s, backdrop::Source::Preset(backdrop::Preset::Shore), false, true) }),
            ("backdrop-vis-55", |s: &mut state::Molly| { s.settings.backdrop.visibility = 0.55; scene_backdrop(s, backdrop::Source::Preset(backdrop::Preset::Shore), false, true) }),
            ("backdrop-vis-100", |s: &mut state::Molly| { s.settings.backdrop.visibility = 1.0; scene_backdrop(s, backdrop::Source::Preset(backdrop::Preset::Shore), false, true) }),
            ("light-backdrop-vis-100", |s: &mut state::Molly| { s.settings.backdrop.visibility = 1.0; scene_backdrop(s, backdrop::Source::Preset(backdrop::Preset::Shore), true, true) }),
            ("backdrop-white-100", |s: &mut state::Molly| {
                let path = std::env::temp_dir().join("molly-backdrop-white.png");
                let _ = image::RgbaImage::from_pixel(64, 64, image::Rgba([255, 255, 255, 255])).save(&path);
                s.settings.backdrop.visibility = 1.0;
                scene_backdrop(s, backdrop::Source::Custom(path.to_string_lossy().into_owned()), false, true);
            }),
            ("backdrop-preview-vivid", |s: &mut state::Molly| {
                s.settings.backdrop.visibility = 0.92;
                scene_backdrop(s, backdrop::Source::Preset(backdrop::Preset::Shore), false, false);
                s.active_thread = None;
                s.open_backdrop_preview();
            }),
            // The preview with a finish already chosen, then the same with it changed in place
            // (`backdrop-preview-then-*` changes it after the first frame, as a click would).
            ("backdrop-preview-tint", |s: &mut state::Molly| {
                scene_backdrop(s, backdrop::Source::Preset(backdrop::Preset::Shore), false, false);
                s.open_backdrop_preview();
                s.settings.backdrop.tint = backdrop::Tint::Ember;
            }),
            ("backdrop-preview-pointer", |s: &mut state::Molly| {
                s.settings.backdrop.pointer = backdrop::Pointer::Spotlight;
                scene_backdrop(s, backdrop::Source::Preset(backdrop::Preset::Shore), false, false);
                s.open_backdrop_preview();
            }),
            ("backdrop-white", |s: &mut state::Molly| {
                let path = std::env::temp_dir().join("molly-backdrop-white.png");
                let _ = image::RgbaImage::from_pixel(64, 64, image::Rgba([255, 255, 255, 255])).save(&path);
                scene_backdrop(s, backdrop::Source::Custom(path.to_string_lossy().into_owned()), false, true);
            }),
            ("mention-review", |s| scene_mentions(s, "Compare @net")),
            ("mention-one", |s| scene_mentions(s, "Compare @auth")),
            ("mention-many", |s| {
                scene_mentions(s, "Compare @retry");
                s.files_index = (0..1_000).map(|i| format!(
                    "services/payments/{}/request-{i:04}/retry_policy_for_unavailable_payment_gateways_{i:04}.rs",
                    "integration/".repeat(8)
                )).collect();
            }),
            ("mention-no-files", |s| {
                scene_mentions(s, "Compare @");
                s.files_index.clear();
            }),
            ("mention-no-project", |s| {
                scene_timeline(s);
                s.draft_thread = s.active_thread;
                s.composer = rune::TextEdit::new("Compare @");
                s.composer.focused = true;
            }),
            ("mention-empty", |s| scene_mentions(s, "Compare @not-found")),
            ("mention-indexing", |s| {
                scene_mentions(s, "Compare @");
                s.files_index.clear();
                s.files_indexing = true;
            }),
            ("mention-unavailable", |s| {
                scene_mentions(s, "Compare @");
                s.files_index.clear();
                s.files_index_issue = Some("Can’t read this folder. Check its location and permissions.");
            }),
            ("slash", |s: &mut state::Molly| {
                scene_timeline(s);
                let cmd = |n: &str, d: &str| thread::SlashCommand { name: n.into(), description: d.into(), hint: String::new() };
                s.threads[0].commands = vec![cmd("review", "Review the current branch"), cmd("compact", "Summarise the chat so far"),
                    cmd("init", "Write an AGENTS.md for this project"), cmd("loop", "Repeat a prompt on an interval"), cmd("goal", "Set a goal for the session"),
                    cmd("clear", "Start the conversation over"), cmd("cost", "Show what this session has cost"), cmd("doctor", "Check the agent's setup"),
                    cmd("memory", "Edit what the agent remembers"), cmd("model", "Switch the model"), cmd("status", "Show the session's status")];
                s.draft_thread = Some(1);
                s.composer = rune::TextEdit::new("/");
                s.composer.focused = true;
            }),
            ("slash-new-chat", |s: &mut state::Molly| {
                scene_new_chat(s, false);
                s.settings.color_mode = state::ColorMode::System;
                s.skills.commands.push(skills::Command {
                    name: "review".into(),
                    description: "Review the current branch".into(),
                    body: "Review the changes on the current branch.".into(),
                });
                s.composer = rune::TextEdit::new("/");
                s.composer.focused = true;
            }),
            ("slash-many", |s| {
                s.skills.commands = (0..1_000).map(|i| skills::Command {
                    name: format!("review-changes-to-the-payment-gateway-integration-{i:04}"),
                    description: "Check the retry policy and report any changes to the payment flow.".into(),
                    body: format!("Review the changes for payment gateway {i}."),
                }).collect();
                s.composer = rune::TextEdit::new("/review");
                s.composer.focused = true;
            }),
            ("slash-loading", |s| {
                scene_timeline(s);
                s.command_probes.insert("claude");
                s.draft_thread = s.active_thread;
                s.composer = rune::TextEdit::new("/");
                s.composer.focused = true;
            }),
            ("slash-empty", |s| {
                scene_timeline(s);
                s.draft_thread = s.active_thread;
                s.composer = rune::TextEdit::new("/unknown");
                s.composer.focused = true;
            }),
            // The mode menu: Molly's Chat and Plan on a chat, and an agent's own modes.
            ("mode-menu", |s: &mut state::Molly| {
                scene_timeline(s);
                s.mode = state::InteractionMode::Plan;
                s.overlay = Some(state::Overlay::ComposerMenu(state::ComposerMenuKind::Mode));
            }),
            ("mode-menu-agent", |s: &mut state::Molly| {
                scene_timeline(s);
                let choice = |v: &str, d: &str| thread::Choice { value: v.into(), name: format!("{}{}", v[..1].to_uppercase(), &v[1..]), description: d.into() };
                s.threads[0].provider = "copilot".into();
                s.threads[0].controls = vec![thread::Control {
                    id: "mode".into(), kind: thread::ControlKind::Mode, name: "Mode".into(), boolean: false, current: "build".into(),
                    choices: vec![
                        choice("build", "Makes changes, running tools as allowed."),
                        choice("plan", "Researches and writes a plan; no edits."),
                        choice("orchestrate", "Splits the task across sub-agents and merges their work."),
                    ],
                }];
                s.overlay = Some(state::Overlay::ComposerMenu(state::ComposerMenuKind::Mode));
            }),
            ("permission-menu", |s: &mut state::Molly| {
                s.overlay = Some(state::Overlay::ComposerMenu(state::ComposerMenuKind::Permission));
            }),
            ("github-sign-in", |s: &mut state::Molly| github_sign_in::scene(s, github_sign_in::sample(false))),
            ("light-github-sign-in", |s: &mut state::Molly| {
                github_sign_in::scene(s, github_sign_in::sample(false));
                s.settings.color_mode = state::ColorMode::Light;
            }),
            ("github-sign-in-waiting", |s: &mut state::Molly| github_sign_in::scene(s, github_sign_in::sample(true))),
            ("put-on-github", put_on_github::scene),
            ("prs-not-on-github", |s: &mut state::Molly| {
                put_on_github::scene(s);
                s.overlay = None;
            }),
            ("pr-create", |s: &mut state::Molly| pr_create::scene(s, None)),
            ("light-pr-create", |s: &mut state::Molly| {
                pr_create::scene(s, None);
                s.settings.color_mode = state::ColorMode::Light;
            }),
            ("pr-create-signed-out", |s: &mut state::Molly| pr_create::scene(s, Some(pr_create::Found::Refused(pull_requests::PrError::SignedOut)))),
            ("pr-create-nothing", |s: &mut state::Molly| pr_create::scene(s, Some(pr_create::Found::Nothing))),
            ("pr-checks-failing", |s: &mut state::Molly| pr_detail::trouble_scene(s, pr_fix::PrFix::Checks)),
            ("light-pr-checks-failing", |s: &mut state::Molly| {
                pr_detail::trouble_scene(s, pr_fix::PrFix::Checks);
                s.settings.color_mode = state::ColorMode::Light;
            }),
            // The card that carries a pull request to its merge, step by step.
            ("pr-running", |s: &mut state::Molly| pr_detail::journey_scene(s, "running")),
            ("pr-fixing", |s: &mut state::Molly| pr_detail::journey_scene(s, "fixing")),
            ("pr-confirm", |s: &mut state::Molly| pr_detail::journey_scene(s, "confirm")),
            ("pr-merging", |s: &mut state::Molly| pr_detail::journey_scene(s, "merging")),
            ("pr-merged", |s: &mut state::Molly| pr_detail::journey_scene(s, "merged")),
            ("pr-actions", |s: &mut state::Molly| {
                pr_detail::scene(s);
                s.overlay = Some(state::Overlay::PrActions);
            }),
            ("pr-merge-method", |s: &mut state::Molly| {
                pr_detail::journey_scene(s, "confirm");
                s.overlay = Some(state::Overlay::MergeMethod);
            }),
            // What an agent is handed, waiting to be sent.
            ("pr-fix-chat", |s: &mut state::Molly| {
                pr_detail::trouble_scene(s, pr_fix::PrFix::Checks);
                s.fix_pr(pr_fix::PrFix::Checks);
            }),
            ("pr-changes-requested", |s: &mut state::Molly| pr_detail::trouble_scene(s, pr_fix::PrFix::Review)),
            ("pr-detail-files", |s: &mut state::Molly| {
                pr_detail::scene(s);
                s.pr_detail.files = true;
                s.pr_detail.expanded.insert("src/net/fetch.rs".into());
            }),
            ("prs-light", |s: &mut state::Molly| {
                s.settings.color_mode = state::ColorMode::Light;
                pull_requests::scene(s, false);
            }),
            ("prs-signed-out", |s: &mut state::Molly| pull_requests::scene(s, true)),
            ("settings-notifications", |s: &mut state::Molly| {
                s.open_settings(state::SettingsSection::General)
            }),
            ("palette", |s: &mut state::Molly| s.open_palette()),
            ("palette-chats", |s: &mut state::Molly| {
                chat_org::sidebar_scene(s);
                s.open_palette();
            }),
            ("palette-search", |s| scene_palette(s, "login")),
            ("palette-typo", |s| scene_palette(s, "notifcations")),
            ("palette-setting", |s| scene_palette(s, "size")),
            ("shortcuts", |s: &mut state::Molly| s.open_shortcuts()),
            ("palette-empty", |s| {
                s.open_palette();
                s.palette_query.text = "Upgrade framework".into();
            }),
            ("models-many", pages::model_scenes::many),
            ("models-accounts", pages::model_scenes::accounts),
            ("models-accounts-settings", pages::model_scenes::account_settings),
            ("models-few", pages::model_scenes::few),
            ("streamer-chat", pages::model_scenes::streamer_chat),
            ("streamer-shapes", pages::model_scenes::streamer_shapes),
            ("streamer-heard", pages::model_scenes::streamer_heard),
            ("streamer-changes", pages::model_scenes::streamer_changes),
            ("streamer-paths", pages::model_scenes::streamer_paths),
            ("streamer-files", pages::model_scenes::streamer_files),
            ("models-hundred", pages::model_scenes::hundred),
            ("models-card", pages::model_scenes::card),
            ("models-pinned", pages::model_scenes::pinned),
            ("models-chat", pages::model_scenes::in_chat),
            ("models-search", pages::model_scenes::searching),
            ("models-no-match", pages::model_scenes::no_match),
            ("model-picker", |s: &mut state::Molly| {
                scene_models(s);
                s.toggle_model_menu(false);
            }),
            ("model-picker-long", |s: &mut state::Molly| {
                scene_models(s);
                for n in 1..=24 {
                    s.models.push(agent::models::ModelOption {
                        provider: "claude", id: format!("research-{n}"),
                        name: format!("Research workspace {n:02} / Claude Sonnet · extended context · international development"),
                        ..Default::default()
                    });
                }
                s.toggle_model_menu(false);
            }),
            // The model menu browsing Codex, with a model that takes six reasoning levels.
            ("model-picker-codex", |s: &mut state::Molly| {
                scene_models(s);
                if let Some(m) = s.models.iter().find(|m| m.provider == "codex" && !m.auto).map(|m| m.id.clone()) {
                    s.choose_model(&m);
                }
                s.toggle_model_menu(false);
            }),
            // The model menu on Opus with its options in use.
            ("model-picker-opus", |s: &mut state::Molly| {
                scene_models(s);
                s.choose_model("claude-opus-5-5");
                s.fast = true;
                s.set_context_limit(Some(400_000));
                s.ultracode = true;
                s.toggle_model_menu(false);
            }),
            // The reasoning menu beside the model, on Opus's levels.
            ("reasoning-picker", |s: &mut state::Molly| {
                scene_models(s);
                s.choose_model("claude-opus-5-5");
                s.overlay = Some(state::Overlay::ComposerMenu(state::ComposerMenuKind::Reasoning));
            }),
            // Codex's longest list: levels with a line of their own, and a mode after the top one.
            ("reasoning-picker-codex", |s: &mut state::Molly| {
                scene_models(s);
                if let Some(m) = s.models.iter_mut().find(|m| m.provider == "codex" && !m.auto) {
                    m.efforts = ["low", "medium", "high", "xhigh", "max", "ultra", "persistent"].map(String::from).to_vec();
                    let id = m.id.clone();
                    s.choose_model(&id);
                }
                s.set_effort("ultra".into());
                s.overlay = Some(state::Overlay::ComposerMenu(state::ComposerMenuKind::Reasoning));
            }),
            // Every agent's reasoning icons at every level, large and at their real size.
            // Keys answering for themselves (`icon_morph.rs`), in the moment after the press.
            ("answer-commit", |s: &mut state::Molly| {
                scene_changes(s);
                git_actions::done_scene(s);
            }),
            ("review-discarded", checkpoints::discard::scene),
            ("git-committed", |s: &mut state::Molly| { review_scene::scene(s); git_actions::scene_status(s); git_actions::committed_scene(s); }),
            ("git-failed", |s: &mut state::Molly| { review_scene::scene(s); git_actions::scene_status(s); git_actions::failed_scene(s); }),
            ("answer-approve", |s: &mut state::Molly| pr_detail::done_scene(s)),
            ("answer-updates", |s: &mut state::Molly| {
                s.open_settings(state::SettingsSection::General);
                s.morphs.answer(updates::CHECK_KEY);
            }),
            // Stop turning into Reload as a page finishes.
            ("answer-reload", |s: &mut state::Molly| {
                browser_notes_scene::list(s);
                let _ = s.morphs.switching("browser-reload", [&icons::REFRESH, &icons::CLOSE], true, theme::ICON_TOOL, rune::Color::WHITE);
            }),
            ("reasoning-icons", |s: &mut state::Molly| s.effort_glyphs.sheet = true),
            ("settings-providers", |s: &mut state::Molly| {
                scene_models(s);
                s.open_settings(state::SettingsSection::Providers);
            }),
            ("settings-providers-arriving", agent_watch::scenes::providers),
            ("no-agent-arriving", agent_watch::scenes::sheet),
            ("models-arriving", agent_watch::scenes::picker),
            ("settings-models", |s: &mut state::Molly| {
                scene_models(s);
                s.open_settings(state::SettingsSection::Models);
            }),
            ("light-settings-models", |s: &mut state::Molly| {
                scene_models(s);
                s.settings.color_mode = state::ColorMode::Light;
                s.open_settings(state::SettingsSection::Models);
            }),
            ("settings-profile", |s: &mut state::Molly| s.open_settings(state::SettingsSection::General)),
            ("subagents", |s| scene_subagents(s, false)),
            ("light-subagents", |s| scene_subagents(s, true)),
            ("light-settings-notifications", |s: &mut state::Molly| {
                s.settings.color_mode = state::ColorMode::Light;
                s.open_settings(state::SettingsSection::General)
            }),
            // Chat 2 holds a draft with a file; the composer shows it once the chat is open.
            ("toast-chat", |s: &mut state::Molly| {
                s.threads.push(thread::Thread::new(1, "Tidy the settings page".into(), None));
                s.active_thread = Some(1);
                s.rail.toggle();
                s.rail_tab = state::RailTab::Terminal;
                s.toast = Some(state::Toast { message: "Pushed to origin/molly/tidy-settings".into(), undo: false, open_chat: None, offer: None });
            }),
            // Another chat needs an answer, with no sidebar to say so.
            ("chat-news", |s: &mut state::Molly| {
                sidebar::chats_scene(s, 5);
                s.active_thread = Some(1);
                s.sidebar.toggle();
                s.toast = Some(state::Toast { message: "“Sign in keeps failing” needs your answer".into(), undo: false, open_chat: Some(2), offer: None });
            }),
            // Molly quit unexpectedly last time (fixture only).
            ("crash-toast", |s: &mut state::Molly| s.crash_toast(Some("/tmp/molly/logs/crash-1.log".into()))),
            ("light-crash-toast", |s: &mut state::Molly| {
                s.settings.color_mode = state::ColorMode::Light;
                s.crash_toast(Some("/tmp/molly/logs/crash-1.log".into()));
            }),
            ("drafts", |s: &mut state::Molly| {
                let file = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("Cargo.toml");
                s.threads.push(thread::Thread::new(1, "Fix the login redirect".into(), None));
                s.threads.push(thread::Thread::new(2, "Tidy the settings page".into(), None));
                s.restore_drafts(vec![drafts::Draft {
                    thread: Some(2),
                    text: "Group the toggles under one heading and".into(),
                    attachments: thread::Attachment::from_path(&file).into_iter().collect(),
                    context: vec![thread::ContextRef {
                        note: "Move this under the logo".into(),
                        ..thread::ContextRef::new(
                            thread::ContextKind::Element,
                            "div \"Copy Wordmark\"",
                            "vercel.com",
                            "Browser page: Agentic Infrastructure - Vercel (https://vercel.com/)\nElement: div \"Copy Wordmark\"",
                        )
                    }],
                    ..Default::default()
                }]);
                s.active_thread = Some(2);
                s.sync_draft();
            }),
            ("rail-terminal", |s: &mut state::Molly| {
                s.rail.toggle();
                s.rail_tab = state::RailTab::Terminal;
            }),
            ("rail-browser", |s: &mut state::Molly| {
                s.rail.toggle();
                s.rail_tab = state::RailTab::Browser;
            }),
            ("browser-comment", |s: &mut state::Molly| browser_notes_scene::card(s)),
            ("browser-comments", |s: &mut state::Molly| browser_notes_scene::list(s)),
            ("browser-comments-gone", |s: &mut state::Molly| browser_notes_scene::gone(s)),
            ("browser-comments-waiting", |s: &mut state::Molly| browser_notes_scene::waiting(s)),
            ("browser-downloading", |s: &mut state::Molly| scene_browser_engine(s, engine_downloading(), false)),
            ("light-browser-downloading", |s: &mut state::Molly| scene_browser_engine(s, engine_downloading(), true)),
            ("browser-failed", |s: &mut state::Molly| scene_browser_engine(s, engine_failed(), false)),
            ("light-browser-failed", |s: &mut state::Molly| scene_browser_engine(s, engine_failed(), true)),
            ("browser-not-installed", |s: &mut state::Molly| {
                scene_browser_engine(s, browser_pane::EngineStatus::NotInstalled, false)
            }),
            ("light-browser-not-installed", |s: &mut state::Molly| {
                scene_browser_engine(s, browser_pane::EngineStatus::NotInstalled, true)
            }),
            ("rail-files", |s: &mut state::Molly| {
                s.rail.toggle();
                s.rail_tab = state::RailTab::Files;
            }),
            ("files-tree", |s: &mut state::Molly| scene_files(s, false)),
            ("changes", scene_changes),
            ("changes-none", |s: &mut state::Molly| {
                scene_changes(s);
                let here = s.projects[0].path.clone();
                s.land_changes(s.rail_req, &here, "main".into(), Vec::new(), 0, Vec::new());
            }),
            ("changes-blue-orange", |s: &mut state::Molly| { scene_changes(s); s.settings.changed_lines = state::ChangedLines::BlueOrange; }),
            ("timeline-blue-orange", |s: &mut state::Molly| { scene_timeline(s); s.settings.changed_lines = state::ChangedLines::BlueOrange; }),
            ("diff-note", scene_diff_note),
            // A change across several files, as an agent leaves one.
            ("review", review_scene::scene),
            ("review-files", review_scene::files),
            ("review-large", review_scene::large),
            ("review-large-files", |s: &mut state::Molly| { review_scene::large(s); s.open_changed_files(); }),
            ("review-file", review_scene::file),
            ("review-around", review_scene::around),
            ("review-commit-start", |s: &mut state::Molly| { review_scene::scene(s); git_actions::some_scene(s); git_actions::whole_scene(s); }),
            ("review-find", review_scene::find),
            ("review-commit-empty", |s: &mut state::Molly| { review_scene::scene(s); git_actions::empty_scene(s); }),
            ("review-commit-asking", |s: &mut state::Molly| { review_scene::scene(s); git_actions::empty_scene(s); git_actions::asking_scene(s); }),
            ("review-commit", |s: &mut state::Molly| { review_scene::scene(s); git_actions::some_scene(s); }),
            ("diff-split", |s: &mut state::Molly| {
                scene_changes(s);
                s.rail.set_width(theme::RAIL_SPLIT_W + 100.0);
                s.sync_diff_mode(s.rail.width());
            }),
            // The Changes tab showing the last message's changes beside the Git button.
            ("changes-turn", |s: &mut state::Molly| {
                scene_changes(s);
                checkpoints::scene(s);
                git_actions::scene_status(s);
            }),
            ("light-changes-turn", |s: &mut state::Molly| {
                s.settings.color_mode = state::ColorMode::Light;
                scene_changes(s);
                checkpoints::scene(s);
                git_actions::scene_status(s);
            }),
            // A commit being written in the head of Changes.
            ("git-commit", |s: &mut state::Molly| {
                scene_changes(s);
                git_actions::scene(s);
            }),
            ("light-git-commit", |s: &mut state::Molly| {
                s.settings.color_mode = state::ColorMode::Light;
                scene_changes(s);
                git_actions::scene(s);
            }),
            ("light-files-tree", |s: &mut state::Molly| {
                s.settings.color_mode = state::ColorMode::Light;
                scene_files(s, false);
            }),
            ("files-open", |s: &mut state::Molly| scene_files(s, true)),
            ("light-files-open", |s: &mut state::Molly| {
                s.settings.color_mode = state::ColorMode::Light;
                scene_files(s, true);
            }),
            ("light-model", |s: &mut state::Molly| {
                scene_models(s);
                s.settings.color_mode = state::ColorMode::Light;
                s.toggle_model_menu(false);
            }),
            ("files-search", |s: &mut state::Molly| {
                scene_files(s, false);
                s.files_filter = rune::TextEdit::new("view");
            }),
            // ⌘ held over the dev server's address in the fixture screen.
            ("terminal-link", |s: &mut state::Molly| {
                s.rail.toggle();
                s.rail_tab = state::RailTab::Terminal;
                s.new_terminal();
                let shell = s.visible_shell().map_or(0, |sh| sh.id);
                s.term_link = Some(terminal::TermLink { shell, url: "http://localhost:5173/".into(), spans: vec![(6, 14, 36)] });
            }),
            ("terminal-tabs", |s: &mut state::Molly| {
                s.rail.toggle();
                s.rail_tab = state::RailTab::Terminal;
                s.new_terminal();
                s.new_terminal();
                s.new_terminal();
            }),
            ("light-terminal", |s: &mut state::Molly| {
                s.settings.color_mode = state::ColorMode::Light;
                s.rail.toggle();
                s.rail_tab = state::RailTab::Terminal;
            }),
            ("usage-limit", |s: &mut state::Molly| limits::scene(s, false, false)),
            ("light-usage-limit", |s: &mut state::Molly| limits::scene(s, false, true)),
            ("usage-limit-free", |s: &mut state::Molly| limits::free_scene(s, false)),
            ("light-usage-limit-free", |s: &mut state::Molly| limits::free_scene(s, true)),
            ("usage-limit-waiting", |s: &mut state::Molly| limits::scene(s, true, false)),
            ("light-usage-limit-waiting", |s: &mut state::Molly| limits::scene(s, true, true)),
            ("usage-limit-other-model", |s: &mut state::Molly| { limits::scene(s, false, false); s.threads[0].model = Some("claude-opus-5-5".into()); }),
            ("usage-limit-trying", |s: &mut state::Molly| {
                limits::free_scene(s, false);
                s.set_resume_after_limit(true);
            }),
            ("usage-limit-board", |s: &mut state::Molly| {
                limits::scene(s, false, false);
                s.threads[0].board.open = true;
            }),
            ("usage-limit-panes", |s: &mut state::Molly| {
                limits::free_scene(s, false);
                let mut other = thread::Thread::new(2, "Port the settings page".into(), None);
                other.provider = "claude".into();
                other.push(thread::Item::User { text: "Move the remaining settings sections into their own files.".into(), attachments: Vec::new(), context: Vec::new(), checkpoint: None });
                other.push(thread::Item::Assistant { text: "I split **General** and **Appearance** out. Next is Providers.".into() });
                let now = clock::now();
                limits::on_limit(&mut other, Some((now + 7200) as u64), None, true, now, false, &clock::Local);
                s.threads.push(other);
                s.next_thread_id = 3;
                s.panes.tree = Some(panes::Node::Split(panes::Axis::Row, vec![panes::Node::Pane(1), panes::Node::Pane(2)], Vec::new()));
            }),
            ("onboarding", onboarding::scenes::first),
            ("onboarding-welcome", |s: &mut state::Molly| onboarding::scenes::at(s, onboarding::Step::Welcome)),
            ("onboarding-agents", |s: &mut state::Molly| onboarding::scenes::at(s, onboarding::Step::Agents)),
            ("onboarding-agents-none", |s: &mut state::Molly| onboarding::scenes::empty(s, onboarding::Step::Agents)),
            ("onboarding-agents-arriving", agent_watch::scenes::setup),
            ("onboarding-agents-first", agent_watch::scenes::setup_first),
            ("onboarding-sign-in", onboarding::scenes::signing_in),
            ("no-agent", onboarding::scenes::nobody),
            ("no-agent-sheet", |s: &mut state::Molly| { onboarding::scenes::nobody(s); onboarding::scenes::sheet(s); }),
            ("no-agent-sheet-installing", onboarding::scenes::sheet_installing),
            ("signed-out-sheet", |s: &mut state::Molly| { onboarding::scenes::signed_out(s); onboarding::scenes::sheet(s); }),
            ("onboarding-installing", onboarding::scenes::installing),
            ("onboarding-lead-installing", |s: &mut state::Molly| onboarding::scenes::leading(s, false)),
            ("onboarding-lead-failed", |s: &mut state::Molly| onboarding::scenes::leading(s, true)),
            ("onboarding-agents-others", onboarding::scenes::others),
            ("onboarding-projects", |s: &mut state::Molly| onboarding::scenes::at(s, onboarding::Step::Projects)),
            ("onboarding-projects-none", |s: &mut state::Molly| onboarding::scenes::empty(s, onboarding::Step::Projects)),
            ("onboarding-projects-chats", onboarding::scenes::with_chats),
            ("onboarding-again", onboarding::scenes::again),
            ("onboarding-finish", |s: &mut state::Molly| { scene_models(s); scene_pictures(s); onboarding::scenes::finish(s); }),
            ("onboarding-finish-first", |s: &mut state::Molly| { scene_models(s); scene_pictures(s); onboarding::scenes::at(s, onboarding::Step::Projects); }),
            ("onboarding-finish-again", |s: &mut state::Molly| { scene_models(s); scene_pictures(s); onboarding::scenes::finish_again(s); }),
            ("picture", profile_picture::scenes::open),
            ("picture-set", profile_picture::scenes::set),
            ("picture-set-open", profile_picture::scenes::set_open),
            ("picture-crop", profile_picture::scenes::crop),
            ("picture-crop-wide", profile_picture::scenes::crop_wide),
            ("picture-opening", profile_picture::scenes::opening),
            ("picture-error", profile_picture::scenes::error),
            ("signed-out", onboarding::scenes::signed_out),
        ],
        on_key: Some(shell::on_key),
        setup: Some(setup),
        poll: Some(poll),
        families: ("Inter", MONO),
        ..AppSpec::new("Molly", (1240.0, 780.0), state::Molly::default, shell::view)
    })
    .init(init)
    .chrome(window_buttons::CHROME)
    .on_key_capture(shell::on_key_capture)
    .on_quit(on_quit)
    .on_close_request(|s: &mut state::Molly, _| if s.may_quit() { rune::CloseResponse::Close } else { rune::CloseResponse::Defer })
    // ⌘Q and the Dock. The system ending the session waits for nobody.
    .on_quit_request_with_reason(|s: &mut state::Molly, why, _| {
        if why.is_session_end() || s.may_quit() { rune::QuitResponse::Quit } else { rune::QuitResponse::Defer }
    })
    // Coming back to Molly looks for agents installed or signed in meanwhile, and rereads git
    // for work done outside it.
    .on_focus(|s: &mut state::Molly, focused, tx| {
        s.window_focused(tx.window_key(), focused);
        if focused && !rune::is_headless() {
            s.check_agents();
            s.look_at_folders();
            s.window_activated();
        }
    })
    .on_ime(on_ime)
    // ⌘ pressed or let go over the terminal lights or clears the link under the pointer.
    // Held over the chat box they show what Enter would do with them.
    .on_modifiers(|s: &mut state::Molly, mods, tx| {
        pages::send_button::modifiers(s, mods, tx);
        chat_numbers::modifiers(s, mods, tx);
        // The hover below may say that nothing changed.
        if s.held_for_keys(mods, tx) { return; }
        let at = s.term_hover_at;
        s.terminal_hover(at, mods.cmd, tx);
    })
    // Pages render at the display's own rate (120 Hz on ProMotion), read from each frame.
    .on_frame_encoded({
        let hz = display_hz.clone();
        move |f| hz.set(f.refresh_hz())
    })
    .on_frame_drawn(move |rt| {
        if let Some(hz) = display_hz.get() {
            rt.state.browser.host.set_display_hz(hz);
        }
        window_buttons::drawn(rt);
    });
    #[cfg(unix)]
    if !rune::is_headless() {
        let handle = app.handle();
        if let Err(e) = signals::on_stop(move || handle.quit()) {
            eprintln!("molly: {e}");
        }
    }
    app.run();
}
