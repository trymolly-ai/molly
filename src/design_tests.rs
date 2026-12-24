//! What a screen says and shows at rest: names on buttons, states without hovering, and text
//! that stays readable and in reach.

use rune::{Env, Runtime, TextEdit};

use crate::drafts::Draft;
use crate::state::{ColorMode, Molly, SettingsSection};
use crate::tests::{hermetic, snap_window};
use crate::thread::{Item, Thread, ThreadStatus, ToolState};

fn window(s: Molly, size: (f32, f32)) -> Runtime<Molly> {
    let mut rt = Runtime::new(s, crate::shell::view, size, Env::new(false, 1.0));
    rt.set_system_reduced_motion(true);
    rt.on_key = Some(crate::shell::on_key);
    settle(&mut rt);
    rt
}

fn settle(rt: &mut Runtime<Molly>) {
    rt.invalidate();
    for _ in 0..4 {
        rt.frame(0.016);
    }
    rt.settle_all();
    rt.frame(0.016);
}

fn element(rt: &Runtime<Molly>, key: &str) -> rune::ElementInfo {
    rt.elements()
        .into_iter()
        .find(|e| e.key.as_deref() == Some(key) && !e.exiting)
        .unwrap_or_else(|| panic!("{key} is drawn"))
}

fn label(rt: &Runtime<Molly>, key: &str) -> String {
    element(rt, key).label.unwrap_or_default()
}

fn press(rt: &mut Runtime<Molly>, key: &str) {
    let (x, y) = rt.find(key).unwrap_or_else(|| panic!("{key} is on screen"));
    rt.pointer_down(x, y);
    rt.pointer_up(x, y);
    settle(rt);
}

/// [`snap_window`] as things stand, without settling first.
fn picture(rt: &mut Runtime<Molly>, name: &str) {
    let Ok(dir) = std::env::var("MOLLY_SNAP_DIR") else { return };
    let (width, height, rgba) = rt.capture_subtree_pixels("molly-root").unwrap().to_rgba().unwrap();
    let png = rune::FramePixels { width, height, scale: 1.0, rgba: rgba.into() }.to_png().unwrap();
    std::fs::write(std::path::Path::new(&dir).join(format!("{name}.png")), png).unwrap();
}

/// The words drawn on screen, one text element a line.
fn words(rt: &Runtime<Molly>) -> Vec<String> {
    rt.elements().into_iter().filter(|e| !e.exiting).filter_map(|e| e.text).collect()
}

fn said(rt: &Runtime<Molly>, part: &str) -> bool {
    words(rt).iter().any(|w| w.contains(part))
}

fn within(inner: [f32; 4], outer: [f32; 4]) -> bool {
    inner[1] >= outer[1] - 0.5 && inner[1] + inner[3] <= outer[1] + outer[3] + 0.5
}

fn user(text: &str) -> Item {
    Item::User { text: text.into(), attachments: Vec::new(), context: Vec::new(), checkpoint: None }
}

fn call(id: usize, state: ToolState) -> Item {
    Item::Tool {
        id: format!("c{id}"),
        name: "Shell".into(),
        summary: format!("step {id}"),
        state,
        output: format!("output of step {id}"),
        diffs: Vec::new(),
        steps: Vec::new(),
    }
}

/// A chat whose agent made `calls` tool calls, the ones in `failed` failing.
fn run_chat(calls: usize, failed: &[usize], status: ThreadStatus) -> Molly {
    let mut s = hermetic();
    let mut t = Thread::new(1, "Run the checks".into(), None);
    t.provider = "claude".into();
    t.push(user("Please run them all"));
    for id in 0..calls {
        t.push(call(id, if failed.contains(&id) { ToolState::Failed } else { ToolState::Done }));
    }
    if status == ThreadStatus::Idle {
        t.push(Item::Assistant { text: "Most of them pass.".into() });
    } else {
        t.turn_since = Some(crate::clock::now() - 12);
    }
    t.status = status;
    s.threads.push(t);
    s.next_thread_id = 2;
    s.active_thread = Some(1);
    if status != ThreadStatus::Idle {
        s.agents.fake_busy(1, "claude");
    }
    s
}

#[test]
fn a_failed_step_opens_from_the_run_header() {
    for (mode, calls) in [(ColorMode::Light, 30), (ColorMode::Dark, 90)] {
        let mut s = run_chat(calls, &[17], ThreadStatus::Idle);
        s.settings.color_mode = mode;
        let mut rt = window(s, (1100.0, 720.0));
        rt.poll = Some(crate::poll);
        assert_eq!(label(&rt, "run-1-failed"), "Failed");
        assert!(element(&rt, "run-1-failed").rect[3] >= 24.0);
        // Settling as `press` does also brings a chat back to its end.
        let show = |rt: &mut Runtime<Molly>| {
            let (x, y) = rt.find("run-1-failed").unwrap();
            rt.pointer_down(x, y);
            rt.pointer_up(x, y);
            for _ in 0..4 {
                rt.frame(0.016);
            }
        };
        show(&mut rt);
        let step = element(&rt, "tool-18-c17").rect;
        let view = element(&rt, &crate::pages::chat::timeline_key(1)).rect;
        assert!(within(step, view), "the failed step is in view: {step:?} in {view:?}");
        assert!(said(&rt, "output of step 17"), "and open");
        snap_window(&mut rt, &format!("design-failed-step-{calls}"));
        // The steps say what failed while they are in view, so the line over them doesn't.
        assert!(rt.find("run-1-failed").is_none());
    }
}

#[test]
fn a_finished_run_scrolls_with_the_chat() {
    let mut rt = window(run_chat(30, &[], ThreadStatus::Idle), (1100.0, 720.0));
    press(&mut rt, "run-1");
    press(&mut rt, "step-1");
    let feed = element(&rt, "run-feed-1").rect;
    assert!(feed[3] > 30.0 * 28.0 - 1.0, "no scroll area inside the chat's own: {feed:?}");
}

#[test]
fn a_working_run_says_when_a_step_has_failed() {
    let mut rt = window(run_chat(12, &[2, 3], ThreadStatus::Working), (1100.0, 720.0));
    rt.poll = Some(crate::poll);
    assert!(rt.find("step-1").is_none(), "its steps wait behind one line");
    assert!(rt.find("run-1-failed").is_none(), "which are the agent's to get past");
    press(&mut rt, "run-1");
    assert_eq!(label(&rt, "step-1-failed"), "2 failed");
    assert!(rt.find("run-1-failed").is_none());
    press(&mut rt, "step-1-failed");
    assert!(within(element(&rt, "tool-3-c2").rect, element(&rt, "run-feed-1").rect));
    press(&mut rt, "run-1");
    rt.update(|s, _| {
        s.threads[0].push(Item::Assistant { text: "Two of them fail.".into() });
        s.threads[0].status = ThreadStatus::Idle;
    });
    settle(&mut rt);
    assert_eq!(label(&rt, "run-1-failed"), "2 failed", "a failure nobody put right is told with the answer");
}

/// The answer turns the line of work into how long it took, and leaves it open for whoever opened it.
#[test]
fn an_answer_keeps_the_trail_as_it_was_read() {
    for reading in [false, true] {
        let mut rt = window(run_chat(3, &[], ThreadStatus::Working), (1100.0, 720.0));
        rt.update(|s, tx| {
            crate::pages::trail::tick(s, 0.0, tx);
        });
        settle(&mut rt);
        assert!(rt.find("step-1").is_none(), "one line while it works");
        if reading {
            press(&mut rt, "run-1");
        }
        rt.update(|s, tx| {
            s.threads[0].streaming = "Most of them pass.".into();
            crate::pages::trail::tick(s, 1.0, tx);
        });
        settle(&mut rt);
        assert!(!said(&rt, "Worked for "), "only once the turn is over: {:?}", words(&rt));
        assert_eq!(rt.find("step-1").is_some(), reading);
        press(&mut rt, "run-1");
        assert_eq!(rt.find("step-1").is_some(), !reading, "one press brings it back, or puts it away");
    }
}

#[test]
fn file_lines_are_read_as_lines_not_changes() {
    let dir = std::env::temp_dir().join(format!("molly-design-{}", uuid::Uuid::now_v7()));
    std::fs::create_dir_all(&dir).unwrap();
    let dir = dir.canonicalize().unwrap();
    std::fs::write(dir.join("notes.txt"), "first words\nsecond words\n").unwrap();
    let mut s = hermetic();
    s.projects.push(crate::state::Project { id: 1, name: "Notes".into(), path: dir.to_string_lossy().into_owned() });
    s.select_project(Some(1));
    s.rail_tab = crate::state::RailTab::Files;
    if !s.rail.is_open() {
        s.rail.toggle();
    }
    s.open_rail_file(&dir.join("notes.txt").to_string_lossy());
    let rt = window(s, (1240.0, 780.0));
    let read = rt.accessibility_json().to_string();
    let _ = std::fs::remove_dir_all(&dir);
    assert!(read.contains("line 1: first words"), "{read}");
    assert!(!read.contains("added line"), "nothing was added");
}

#[test]
fn archived_chat_buttons_name_their_chat() {
    let mut s = hermetic();
    for (id, title) in [(1, "Fix the login"), (2, "Write the notes")] {
        let mut t = Thread::new(id, title.into(), None);
        t.push(user("Hello"));
        t.archived = true;
        s.threads.push(t);
    }
    s.open_settings(SettingsSection::Archived);
    let rt = window(s, (1100.0, 720.0));
    assert_eq!(label(&rt, "restore-thread-1"), "Restore Fix the login");
    assert_eq!(label(&rt, "delete-archived-2"), "Delete Write the notes");
    assert!(said(&rt, "Restore chat"));
}

#[test]
fn an_empty_search_offers_one_clear_button_and_a_way_back() {
    let mut s = hermetic();
    let mut t = Thread::new(1, "Fix the login".into(), None);
    t.push(user("Hello"));
    t.archived = true;
    s.threads.push(t);
    s.open_settings(SettingsSection::Archived);
    s.settings_archive_query = TextEdit::new("zebra");
    s.settings_search = TextEdit::new("zebra");
    let rt = window(s, (1100.0, 720.0));
    assert_eq!(label(&rt, "archived-reset"), "Show all chats");
    assert_eq!(label(&rt, "settings-reset"), "Show all settings");
}

#[test]
fn read_only_chats_mention_a_draft_only_when_there_is_one() {
    let mut s = hermetic();
    crate::scene_newer_workspace(&mut s);
    assert!(!s.draft_protection(None).unwrap().contains("draft"), "{:?}", s.draft_protection(None));
    s.composer = TextEdit::new("Keep this");
    assert!(s.draft_protection(None).unwrap().contains("Copy your draft"));

    let mut s = hermetic();
    crate::scene_recovery(
        &mut s,
        &[
            ("workspace.json", r#"{"threads":[{"id":7,"title":"Review the import"}],"active_thread":7}"#),
            ("threads/7.json/not-a-file", ""),
        ],
    );
    assert!(!s.draft_protection(Some(7)).unwrap().contains("draft"));
}

#[test]
fn storage_alerts_name_what_could_not_be_read() {
    for (files, named) in [
        (&[("workspace.json", r#"{"version":4294967295}"#)][..], &["workspace.json"][..]),
        (&[("workspace.json", "{")], &["chat list was damaged", "No chats could be read"]),
        (
            &[
                ("workspace.json", r#"{"threads":[{"id":7,"title":"Review the import"}],"active_thread":7}"#),
                ("threads/7.json/not-a-file", ""),
            ],
            &["couldn’t read some chats", "Review the import"],
        ),
    ] {
        let mut s = hermetic();
        crate::scene_recovery(&mut s, files);
        let rt = window(s, (1100.0, 720.0));
        for name in named {
            assert!(said(&rt, name), "{name} in {:?}", words(&rt));
        }
    }
}

#[test]
fn a_turn_cut_short_names_the_folder_to_check() {
    let root = std::env::temp_dir().join(format!("molly-design-{}", uuid::Uuid::now_v7()));
    crate::store::write_atomic(
        &root.join("workspace.json"),
        br#"{"version":1,"projects":[{"id":1,"name":"Net","path":"/Projects/network"}],
        "threads":[{"id":7,"title":"Fix it","project":1}],"interrupted":{"7":[0,"Half a reply"]}}"#,
    )
    .unwrap();
    let mut s = hermetic();
    s.apply_workspace(crate::store::Store::open_at(root.clone()).1);
    let _ = std::fs::remove_dir_all(root);
    let notice = s.threads[0].items.iter().find_map(|i| match i {
        Item::Notice { text, .. } => Some(text.clone()),
        _ => None,
    });
    assert!(notice.as_ref().is_some_and(|n| n.contains("look in Net before")), "{notice:?} {:?}", s.threads[0].items);
}

#[test]
fn a_question_out_of_view_stays_one_press_away() {
    for (mode, name) in [(ColorMode::Light, "light"), (ColorMode::Dark, "dark")] {
        let mut s = hermetic();
        crate::scene_timeline(&mut s);
        s.settings.color_mode = mode;
        let mut rt = window(s, (1024.0, 640.0));
        let chat = crate::pages::chat::timeline_key(1);
        rt.update(|_, tx| tx.scroll_to_instant_f64(&chat, 0.0, 0.0));
        // `settle_all` would finish the transcript's own follow and take it back to the end.
        for _ in 0..120 {
            rt.frame(1.0 / 60.0);
        }
        // A permission is on the chat box, wherever the conversation is.
        let allow = element(&rt, "approval-r1-allow").rect;
        assert!(allow[1] + allow[3] <= element(&rt, "composer-surface").rect[1], "{allow:?}");
        assert_eq!(label(&rt, "jump-to-latest"), "Jump to latest message");
        picture(&mut rt, &format!("design-question-{name}"));
        // A form to fill in is in the conversation, so the way back says what it asks.
        rt.update(|s, _| {
            s.threads.clear();
            crate::scene_form(s);
        });
        rt.settle_all();
        rt.update(|_, tx| tx.scroll_to_instant_f64(&chat, 0.0, 0.0));
        for _ in 0..120 {
            rt.frame(1.0 / 60.0);
        }
        assert!(label(&rt, "jump-to-latest").contains("Provide details for github"));
        press(&mut rt, "jump-to-latest");
        assert!(within(element(&rt, "form-f1-send").rect, element(&rt, &chat).rect));
    }
}

#[test]
fn the_key_over_a_chat_never_covers_what_tab_reaches() {
    for scene in [crate::scene_form as fn(&mut Molly), crate::pages::reading_scenes::long] {
        let mut s = hermetic();
        scene(&mut s);
        let mut rt = window(s, (1240.0, 780.0));
        let mut beside = 0;
        for _ in 0..45 {
            rt.key(rune::KeyEvent { key: rune::Key::Tab, mods: Default::default() });
            // `settle_all` would take the transcript back to its end.
            for _ in 0..30 {
                rt.frame(1.0 / 60.0);
            }
            let (Some(at), Some(key)) = (
                rt.elements().into_iter().rfind(|e| e.focused),
                rt.elements().into_iter().find(|e| e.key.as_deref() == Some("jump-to-latest")),
            ) else {
                continue;
            };
            if at.key == key.key {
                continue;
            }
            let ([x, y, w, h], [kx, ky, kw, kh]) = (at.rect, key.rect);
            assert!(
                x + w <= kx || kx + kw <= x || y + h <= ky || ky + kh <= y,
                "{:?} at {:?} is behind {:?}",
                at.key,
                at.rect,
                key.rect
            );
            beside += 1;
        }
        assert!(beside > 5, "{beside}");
    }
}

#[test]
fn the_ring_around_a_row_is_whole_in_every_list_that_scrolls() {
    let scenes: [(&str, fn(&mut Molly), &str); 7] = [
        ("a chat's menu", crate::chat_org::row_menu_scene, "chat-menu-"),
        (
            "the merge menu",
            |s| {
                crate::pr_detail::journey_scene(s, "confirm");
                s.overlay = Some(crate::state::Overlay::MergeMethod);
            },
            "pr-method-",
        ),
        ("chats for the board", crate::board::scenes::chat_list, "board-chat-"),
        ("the board's shapes", crate::board::scenes::sketch_picked, "board-box"),
        ("changed files", crate::review_scene::files, "changes-file-"),
        ("connecting agents", crate::agent_watch::scenes::sheet, "onboarding-more-agents"),
        (
            "terminals",
            |s| {
                s.rail.toggle();
                s.rail_tab = crate::state::RailTab::Terminal;
                s.new_terminal();
                s.new_terminal();
            },
            "terminal-tab-",
        ),
    ];
    for (name, scene, rows) in scenes {
        let mut s = hermetic();
        scene(&mut s);
        let all = window(s, (1240.0, 780.0)).elements();
        let holds = |[x, y, w, h]: [f32; 4], ring: f32, [ox, oy, ow, oh]: [f32; 4]| {
            x - ring >= ox - 0.5
                && y - ring >= oy - 0.5
                && x + w + ring <= ox + ow + 0.5
                && y + h + ring <= oy + oh + 0.5
        };
        let mut seen = 0;
        for row in all.iter().filter(|e| e.focusable && e.key.as_deref().is_some_and(|key| key.starts_with(rows))) {
            let mut over = row.parent;
            while let Some(e) = over.map(|i| &all[i]) {
                // A row scrolled out of view has its turn once it's back.
                if e.clips && holds(row.rect, 0.0, e.rect) {
                    assert!(
                        holds(row.rect, crate::theme::RING, e.rect),
                        "{name}: {:?} at {:?} in {:?} at {:?}",
                        row.key,
                        row.rect,
                        e.key,
                        e.rect
                    );
                }
                over = e.parent;
            }
            seen += 1;
        }
        assert!(seen > 0, "{name} shows {rows}");
    }
}

#[test]
fn send_is_one_arrow_unless_it_goes_in_right_away() {
    use crate::pages::send_button::Act;
    use crate::state::FollowupBehavior::{Queue, Steer};
    let mut looks = Vec::new();
    for busy in [false, true] {
        let mut s = run_chat(2, &[], if busy { ThreadStatus::Working } else { ThreadStatus::Idle });
        s.composer = TextEdit::new("And the docs");
        crate::tests::agents_on(&mut s);
        let mut rt = window(s, (1100.0, 720.0));
        looks.push((
            label(&rt, "composer-send"),
            rt.capture_subtree_pixels("composer-send").unwrap().to_rgba().unwrap().2,
        ));
        if busy {
            snap_window(&mut rt, "design-queue-key");
        }
    }
    assert_eq!((looks[0].0.as_str(), looks[1].0.as_str()), ("Send message", "Send when this answer is done"));
    assert!(looks[0].1 == looks[1].1, "the message itself shows that it waits, in the chat");
    // Steering needs a live agent that takes it, so its look is checked by name.
    let glyphs =
        [Act::Start, Act::Running(Queue), Act::Running(Steer)].map(|act| crate::pages::send_button::look(act).1.name);
    assert!(glyphs[0] == glyphs[1] && glyphs[2] != glyphs[0], "{glyphs:?}");
}

#[test]
fn a_pane_leaves_saying_it_works_or_asks_to_the_chat_in_it() {
    let mut s = hermetic();
    crate::panes::scenes::trio(&mut s);
    s.threads[1].status = ThreadStatus::Working;
    s.threads[2].status = ThreadStatus::Waiting;
    let rt = window(s, (1400.0, 900.0));
    let reads = |pane: usize, words: &str| {
        let name = element(&rt, &format!("pane-name-{pane}")).rect;
        rt.elements().iter().any(|e| {
            e.text.as_deref() == Some(words)
                && e.rect[1] >= name[1]
                && e.rect[1] < name[1] + name[3]
                && e.rect[0] >= name[0]
                && e.rect[0] < name[0] + name[2]
        })
    };
    assert!(!reads(2, "In progress") && !reads(3, "Needs input"));
    assert!(
        label(&rt, "pane-name-2").contains("In progress") && label(&rt, "pane-name-3").contains("Needs input"),
        "a screen reader hears it with the name"
    );
}

#[test]
fn narrow_split_tabs_show_each_chat_s_state() {
    let mut s = hermetic();
    crate::panes::scenes::trio(&mut s);
    s.threads[1].status = ThreadStatus::Working;
    s.threads[2].status = ThreadStatus::Waiting;
    let mut rt = window(s, (560.0, 480.0));
    assert!(label(&rt, "split-tab-2").contains("In progress"), "{}", label(&rt, "split-tab-2"));
    assert!(label(&rt, "split-tab-3").contains("Needs input"));
    let (tab, mark) = (element(&rt, "split-tab-3").rect, element(&rt, "split-tab-3-state").rect);
    assert!(mark[0] >= tab[0] && mark[0] + mark[2] <= tab[0] + tab[2], "{mark:?} in {tab:?}");
    snap_window(&mut rt, "design-split-tabs");
}

#[test]
fn split_panes_are_headed_by_their_chat() {
    let mut s = hermetic();
    crate::panes::scenes::grid(&mut s);
    let mut rt = window(s, (1240.0, 780.0));
    for (id, title) in [(1, "Fix the login redirect"), (2, "Add dark mode to settings"), (3, "Speed up the test suite")]
    {
        let bar = element(&rt, &format!("pane-bar-{id}")).rect;
        assert!(
            rt.elements().iter().any(|e| e.text.as_deref() == Some(title) && within(e.rect, bar)),
            "{title} heads its pane"
        );
    }
    snap_window(&mut rt, "design-split-grid");
}

#[test]
fn tools_over_the_chat_dim_it_and_step_aside_for_a_comment() {
    for (mode, name) in [(ColorMode::Light, "light"), (ColorMode::Dark, "dark")] {
        let mut s = hermetic();
        crate::scene_timeline(&mut s);
        s.settings.color_mode = mode;
        if !s.rail.is_open() {
            s.rail.toggle();
        }
        let mut rt = window(s, (560.0, 480.0));
        let (shade, sheet) = (element(&rt, "rail-dismiss").rect, element(&rt, "main-sheet").rect);
        assert_eq!(shade, sheet, "all of the chat is dimmed");
        assert!(element(&rt, crate::browser::COMPOSER_KEY).inert, "and out of the way of the keyboard");
        snap_window(&mut rt, &format!("design-rail-over-chat-{name}"));
        // A press beside the tools goes back to the chat.
        rt.pointer_down(sheet[0] + 12.0, sheet[1] + sheet[3] / 2.0);
        rt.pointer_up(sheet[0] + 12.0, sheet[1] + sheet[3] / 2.0);
        settle(&mut rt);
        assert!(!rt.state.rail.is_open());
        assert!(rt.find("rail-dismiss").is_none() && !element(&rt, crate::browser::COMPOSER_KEY).inert);
        // Escape does the same straight after opening them, with nothing in them focused.
        press(&mut rt, "rail-toggle");
        assert!(rt.state.rail.is_open());
        rt.key(rune::KeyEvent { key: rune::Key::Escape, mods: rune::Mods::default() });
        settle(&mut rt);
        assert!(!rt.state.rail.is_open(), "Escape closes the tools");
        // So does handing the chat a comment, with the composer ready to type in.
        rt.update(|s, _| s.rail.toggle());
        settle(&mut rt);
        rt.update(|s, tx| {
            let line = crate::thread::ContextRef::new(
                crate::thread::ContextKind::Element,
                "line 3",
                "notes.txt",
                "notes.txt line 3",
            );
            s.add_to_composer(line, "Why?", tx);
        });
        settle(&mut rt);
        assert!(!rt.state.rail.is_open());
        rt.key(rune::KeyEvent { key: rune::Key::Text(" Please check.".into()), mods: rune::Mods::default() });
        settle(&mut rt);
        assert!(rt.state.composer.text.ends_with("Please check."), "the composer has the keyboard");
        // With room for both, the tools stay.
        rt.set_viewport((1240.0, 780.0), 1.0);
        rt.update(|s, _| s.rail.toggle());
        settle(&mut rt);
        assert!(rt.find("rail-dismiss").is_none());
        rt.update(|s, tx| {
            let line = crate::thread::ContextRef::new(
                crate::thread::ContextKind::Element,
                "line 4",
                "notes.txt",
                "notes.txt line 4",
            );
            s.add_to_composer(line, "", tx);
        });
        assert!(rt.state.rail.is_open());
    }
}

#[test]
fn sort_and_the_latest_reply_s_actions_show_without_hovering() {
    let mut s = hermetic();
    let mut t = Thread::new(1, "Notes".into(), None);
    for n in 0..2 {
        t.push(user(&format!("Question {n}")));
        t.push(Item::Assistant { text: format!("Answer {n}") });
    }
    s.threads.push(t);
    s.next_thread_id = 2;
    s.active_thread = Some(1);
    let mut rt = window(s, (1100.0, 720.0));
    assert_eq!(element(&rt, "sidebar-chats-sort").opacity, 1.0);
    assert_eq!(element(&rt, "msg-3-copy").opacity, 1.0);
    assert_eq!(element(&rt, "msg-3-fork").opacity, 0.0, "the way to another chat waits for the pointer");
    assert_eq!(element(&rt, "msg-1-copy").opacity, 0.0, "earlier replies stay quiet");
    snap_window(&mut rt, "design-latest-reply");
}

#[test]
fn a_message_nothing_sends_says_how_to() {
    let mut s = run_chat(2, &[], ThreadStatus::Idle);
    s.threads[0].followups.push(Draft { text: "Then the docs".into(), ..Default::default() });
    let mut rt = window(s, (1100.0, 720.0));
    let id = rt.state.threads[0].id;
    assert!(said(&rt, "Then the docs"), "{:?}", words(&rt));
    assert_eq!(element(&rt, &format!("waiting-{id}-0-send")).opacity, 1.0);
    assert_eq!(label(&rt, &format!("waiting-{id}-0-send")), "Send: Then the docs");
    rt.update(|s, _| s.threads[0].followups.push(Draft { text: "And the notes".into(), ..Default::default() }));
    settle(&mut rt);
    assert!(rt.find(&format!("waiting-{id}-1-send")).is_none(), "the first one sent takes the others with it");
}

#[test]
fn clear_all_lines_up_with_the_files_it_clears() {
    for count in [2, 9, 30] {
        let mut s = run_chat(2, &[], ThreadStatus::Idle);
        for n in 0..count {
            let name = format!("notes-for-release-{n}.txt");
            s.composer_files.push(crate::thread::Attachment { path: format!("/tmp/{name}"), name, image: None });
        }
        let mut rt = window(s, (1100.0, 720.0));
        snap_window(&mut rt, &format!("design-clear-all-{count}"));
        let middle = |r: [f32; 4]| r[1] + r[3] / 2.0;
        let clear = middle(element(&rt, "composer-clear-attachments").rect);
        let rows: Vec<f32> = rt
            .elements()
            .into_iter()
            .filter(|e| e.key.as_deref().is_some_and(|k| k.starts_with("file-/tmp/")))
            .map(|e| middle(e.rect))
            .collect();
        assert!(rows.iter().any(|row| (row - clear).abs() < 0.6), "{count}: {clear} beside {rows:?}");
    }
}

/// Screens to look at; what they say is checked above.
#[test]
fn recovery_and_environment_screens_draw() {
    for (mode, theme) in [(ColorMode::Light, "light"), (ColorMode::Dark, "dark")] {
        for size in [(560.0, 480.0), (1100.0, 720.0)] {
            for name in ["newer", "damaged", "branch"] {
                let mut s = hermetic();
                match name {
                    "newer" => crate::scene_newer_workspace(&mut s),
                    "damaged" => crate::scene_recovery(
                        &mut s,
                        &[
                            (
                                "workspace.json",
                                r#"{"threads":[{"id":7,"title":"Review the import"}],"active_thread":7}"#,
                            ),
                            ("threads/7.json", "["),
                        ],
                    ),
                    _ => {
                        crate::scene_timeline(&mut s);
                        s.threads[0].worktree_branch = Some("molly/fix-the-login-redirect-1".into());
                        s.threads[0].cwd = Some("/Users/molly/.molly/worktrees/fix-the-login-1".into());
                    }
                }
                s.settings.color_mode = mode;
                let mut rt = window(s, size);
                assert!(rt.find("main-sheet").is_some());
                snap_window(&mut rt, &format!("design-{name}-{theme}-{}", size.0));
            }
        }
    }
}

#[test]
fn a_new_workflow_step_says_what_to_write() {
    let mut rt = window(run_chat(1, &[], ThreadStatus::Idle), (1100.0, 720.0));
    rt.poll = Some(crate::poll);
    rt.state.edit_workflow(1);
    settle(&mut rt);
    assert!(rt.accessibility_json().to_string().contains("Describe what the agent does first"));
    let field = rt.elements().into_iter().find(|e| e.focused).unwrap();
    assert!(field.path.contains("workflow-step-0"), "and can be written in at once, not {}", field.path);
    snap_window(&mut rt, "design-workflow-step");
}

#[test]
fn arrow_keys_move_a_segmented_choice() {
    let mut s = run_chat(1, &[], ThreadStatus::Idle);
    s.edit_workflow(1);
    s.workflow_editor.cadence = 0;
    let mut rt = window(s, (1100.0, 720.0));
    rt.update(|_, tx| tx.focus("wf-once", true));
    settle(&mut rt);
    for (key, cadence) in [(rune::Key::Right, 1), (rune::Key::Left, 0)] {
        rt.key(rune::KeyEvent { key, mods: rune::Mods::default() });
        settle(&mut rt);
        assert_eq!(rt.state.workflow_editor.cadence, cadence);
        snap_window(&mut rt, &format!("design-segmented-{cadence}"));
    }
}

/// While customizing the background, its pictures are one stop for Tab and its textures another.
/// Arrows choose among them, as they do for System, Light and Dark, and pass over your own
/// picture, whose press opens the file window.
#[test]
fn background_choices_are_one_stop_with_arrows_between_them() {
    use crate::backdrop::{Effect, Preset, Source};
    use rune::{Key, Mods};
    fn key(rt: &mut Runtime<Molly>, key: Key, shift: bool) -> String {
        rt.key(rune::KeyEvent { key, mods: Mods { shift, ..Default::default() } });
        settle(rt);
        rt.presented_focus_key().unwrap_or_default().to_owned()
    }
    let texture = |e: Effect| format!("preview-texture-{}", e.label().to_lowercase());
    let (picture, first, next) = (Preset::ALL[0], Effect::ALL[0], Effect::ALL[1]);
    let mut s = hermetic();
    s.settings.backdrop.source = Source::Preset(picture);
    s.settings.backdrop.effect = first;
    s.open_backdrop_preview();
    let mut rt = window(s, (1100.0, 900.0));
    rt.update(|_, tx| tx.focus("preview-visibility", true));
    settle(&mut rt);
    assert_eq!(key(&mut rt, Key::Tab, true), texture(first));
    assert_eq!(key(&mut rt, Key::Right, false), texture(next));
    assert_eq!(rt.state.settings.backdrop.effect, next);
    assert_eq!(key(&mut rt, Key::Tab, true), picture.key());
    assert_eq!(key(&mut rt, Key::Left, false), "backdrop-custom");
    assert_eq!(rt.state.settings.backdrop.source, Source::Preset(picture));
    assert_eq!(key(&mut rt, Key::Tab, false), texture(next));
}

#[test]
fn a_design_damaged_on_disk_is_written_again_when_it_is_kept() {
    let dir = std::env::temp_dir().join(format!("molly-design-repair-{}", uuid::Uuid::now_v7()));
    let html = "<h1>Harbour</h1>";
    let page = crate::design::store::Store::at(dir.clone()).keep(html).unwrap();
    let store = crate::design::store::Store::at(dir.clone());
    std::fs::write(store.file(&page).unwrap(), "").unwrap();
    assert_eq!(store.keep(html), Ok(page.clone()));
    assert_eq!(std::fs::read_to_string(store.file(&page).unwrap()).unwrap(), html);
    std::fs::remove_dir_all(dir).unwrap();
}

/// The line stands where it first appeared, from the first second to the last, with what the agent
/// says under it.
#[test]
fn the_line_of_work_never_moves() {
    for steps in [true, false] {
        let mut s = hermetic();
        let mut t = Thread::new(1, "Opening hours".into(), None);
        t.push(user("Put our opening hours on the home page"));
        t.status = ThreadStatus::Working;
        t.turn_since = Some(crate::clock::now() - 60);
        s.threads.push(t);
        s.active_thread = Some(1);
        let mut rt = window(s, (1100.0, 720.0));
        let at = |rt: &mut Runtime<Molly>, t: f64| {
            rt.update(move |s, tx| {
                crate::pages::trail::tick(s, t, tx);
            });
            settle(rt);
        };
        let lines = |rt: &Runtime<Molly>| {
            rt.elements()
                .into_iter()
                .filter(|e| {
                    e.key.as_deref().is_some_and(|k| k.strip_prefix("run-").is_some_and(|n| n.parse::<usize>().is_ok()))
                })
                .count()
        };
        at(&mut rt, 10.0);
        let place = element(&rt, "run-1").rect;
        let stays = |rt: &Runtime<Molly>, says: &str, words: Option<f32>| -> Option<f32> {
            assert_eq!((lines(rt), element(rt, "run-1").rect[1]), (1, place[1]), "{says}");
            assert!(label(rt, "run-1").starts_with(says), "{says}: {}", label(rt, "run-1"));
            let under = element(rt, "said-1").rect[1];
            assert!(under > place[1] && words.is_none_or(|was| was == under), "{says}: {words:?} {under}");
            Some(under)
        };
        assert!(["Starting", "Thinking"].iter().any(|says| label(&rt, "run-1").starts_with(says)));
        rt.update(|s, _| s.threads[0].streaming = "I'll look at how the hours are stored first.".into());
        at(&mut rt, 10.1);
        let words = stays(&rt, "Working", None);
        // It goes quiet: it is at something nobody has heard of yet.
        at(&mut rt, 12.0);
        stays(&rt, "Thinking", words);
        rt.update(|s, _| {
            s.threads[0].flush_streams();
        });
        at(&mut rt, 14.0);
        stays(&rt, "Thinking", words);
        if steps {
            rt.update(|s, _| s.threads[0].push(call(1, ToolState::Done)));
            at(&mut rt, 16.0);
            stays(&rt, "", words);
        }
        rt.update(|s, _| {
            let t = &mut s.threads[0];
            t.settle_turn();
            t.status = ThreadStatus::Idle;
        });
        at(&mut rt, 18.0);
        stays(&rt, if steps { "Worked for" } else { "Thought for" }, words);
    }
}

/// A turn that spoke between its steps: one line for all of them, over the last sentence.
#[test]
fn a_turn_of_many_sentences_has_one_line_of_work() {
    let mut s = run_chat(2, &[], ThreadStatus::Working);
    let t = &mut s.threads[0];
    for n in 2..5 {
        t.push(Item::Assistant { text: format!("Sentence {n}.") });
        t.push(call(n, ToolState::Done));
    }
    let mut rt = window(s, (1100.0, 720.0));
    let lines = |rt: &Runtime<Molly>| {
        rt.elements()
            .into_iter()
            .filter_map(|e| e.key.clone())
            .filter(|k| k.strip_prefix("run-").is_some_and(|n| n.parse::<usize>().is_ok()))
            .count()
    };
    assert_eq!(lines(&rt), 1);
    assert!(!said(&rt, "Sentence 3.") && said(&rt, "Sentence 4."), "what it says next takes the place of what it said");
    let line = element(&rt, "run-1").rect;
    assert!(line[1] < element(&rt, "item-1-7").rect[1], "the line keeps its place over it");
    press(&mut rt, "run-1");
    press(&mut rt, "run-1-earlier");
    assert!(
        ["step-1", "tool-4-c2", "tool-6-c3", "tool-8-c4"].iter().all(|k| rt.find(k).is_some()),
        "one press shows every step"
    );
    assert!(said(&rt, "Sentence 3."), "with what it said among them");
    assert_eq!(lines(&rt), 1);
    press(&mut rt, "run-1");
    assert!(rt.find("tool-8-c4").is_none());
    // Words that take a while to read stay.
    rt.update(|s, _| {
        s.threads[0].push(Item::Assistant { text: "First this.\n\nThen that, which matters more.".into() });
        s.threads[0].push(call(5, ToolState::Done));
        s.threads[0].streaming = "And now the last.".into();
    });
    settle(&mut rt);
    assert!(said(&rt, "First this.") && !said(&rt, "Sentence 4."));
}

#[test]
fn the_line_stays_on_working_while_the_answer_is_written() {
    let mut s = hermetic();
    let mut t = Thread::new(1, "List the folder".into(), None);
    t.status = crate::thread::ThreadStatus::Working;
    t.push(user("List the folder"));
    t.push(Item::Tool {
        id: "a".into(),
        name: "Bash".into(),
        summary: "ls src".into(),
        state: ToolState::Done,
        output: "a.html".into(),
        diffs: Vec::new(),
        steps: Vec::new(),
    });
    t.push(Item::Tool {
        id: "b".into(),
        name: "Write".into(),
        summary: "a.html".into(),
        state: ToolState::Done,
        output: String::new(),
        diffs: vec![crate::thread::FileDiff { path: "a.html".into(), patch: "+<p>".into() }],
        steps: Vec::new(),
    });
    t.streaming = "There is one page".into();
    s.threads.push(t);
    s.active_thread = Some(1);
    let mut rt = window(s, (1100.0, 720.0));
    assert_eq!(label(&rt, "run-1"), "Working");
    assert!(!said(&rt, "Open"), "nothing beside it belongs to a finished step");
    rt.update(|s, _| {
        let t = &mut s.threads[0];
        t.streaming.clear();
        t.push(Item::Assistant { text: "There is one page.".into() });
        t.worked.insert(1, 4);
        t.status = crate::thread::ThreadStatus::Idle;
    });
    settle(&mut rt);
    assert!(label(&rt, "run-1").starts_with("Worked for 4s"), "{}", label(&rt, "run-1"));
    // A page says what a press does, where a file says how much of it changed.
    assert!(said(&rt, "Open page") && !said(&rt, "+1"));
    // Those words are where people press. This page is gone, so it says that.
    let [x, y, w, h] = rt.elements().into_iter().find(|e| e.text.as_deref() == Some("Open page")).unwrap().rect;
    rt.pointer_move(x + w / 2.0, y + h / 2.0);
    rt.pointer_down(x + w / 2.0, y + h / 2.0);
    rt.pointer_up(x + w / 2.0, y + h / 2.0);
    settle(&mut rt);
    assert_eq!(rt.state.toast.as_ref().map(|t| t.message.as_str()), Some(crate::pages::attachments::FILE_GONE));
}

#[test]
fn an_opened_trail_is_a_plain_list_that_loses_nothing() {
    let mut s = hermetic();
    crate::pages::trail_scenes::web(&mut s);
    if let Some(Item::Tool { output, .. }) =
        s.threads.last_mut().and_then(|t| t.items.iter_mut().rfind(|i| matches!(i, Item::Tool { .. })))
    {
        output.clear();
    }
    let mut rt = window(s, (1100.0, 720.0));
    let trail = rt
        .elements()
        .into_iter()
        .filter_map(|e| e.key)
        .find(|k| k.strip_prefix("run-").is_some_and(|n| n.parse::<usize>().is_ok()))
        .unwrap();
    press(&mut rt, &trail);
    let keys = |rt: &Runtime<Molly>, start: &str| -> Vec<String> {
        rt.elements().into_iter().filter_map(|e| e.key).filter(|k| k.starts_with(start)).collect()
    };
    let step = keys(&rt, "step-").into_iter().find(|k| k["step-".len()..].parse::<usize>().is_ok()).unwrap();
    press(&mut rt, &step);
    let calls = |rt: &Runtime<Molly>, role: &str| -> Vec<String> {
        rt.elements()
            .into_iter()
            .filter(|e| e.role == role)
            .filter_map(|e| e.key)
            .filter(|k| k.starts_with("tool-"))
            .collect()
    };
    assert_eq!(calls(&rt, "link").len(), 1, "a page with nothing more to show opens from its row");
    for call in calls(&rt, "button") {
        let before = keys(&rt, "site-").len();
        press(&mut rt, &call);
        assert!(keys(&rt, "site-").len() > before, "{call} has the pages it reached under it");
    }
}

#[test]
fn a_turn_that_ends_without_an_answer_lists_what_it_changed() {
    let mut s = hermetic();
    crate::pages::trail_scenes::many_failed(&mut s);
    let rt = window(s, (1100.0, 720.0));
    let lists: Vec<String> = rt
        .elements()
        .into_iter()
        .filter_map(|e| e.key)
        .filter(|k| k.starts_with("msg-") && k.ends_with("-files"))
        .collect();
    assert_eq!(lists.len(), 1, "{lists:?}");
    // The line itself says how it ended, in sight without a pointer.
    assert!(rt.elements().into_iter().any(|e| e.key.as_deref().is_some_and(|k| k.starts_with("run-"))
        && e.label.as_deref().is_some_and(|l| l.contains("stopped unexpectedly"))
        && e.opacity == 1.0));
}

#[test]
fn what_an_agent_shows_in_a_row_is_one_list() {
    let mut s = hermetic();
    crate::pages::trail_scenes::shown(&mut s);
    let rt = window(s, (1100.0, 720.0));
    let rows: Vec<[f32; 4]> = (1..4).map(|i| element(&rt, &format!("shown-{i}")).rect).collect();
    assert!(rows.windows(2).all(|r| (r[0][1] + r[0][3] - r[1][1]).abs() < 1.5), "no gap between them: {rows:?}");
}

#[test]
fn an_answer_lists_each_changed_file_once() {
    use crate::thread::FileDiff;
    let mut s = hermetic();
    let mut t = Thread::new(1, "Rename the helper".into(), None);
    t.push(user("Rename the helper"));
    let edit = |n: usize, path: String, state| Item::Tool {
        id: format!("e{n}"),
        name: "Edit".into(),
        summary: path.clone(),
        state,
        output: String::new(),
        diffs: vec![FileDiff { path, patch: "-old\n+new".into() }],
        steps: Vec::new(),
    };
    for n in 0..5 {
        t.push(edit(n, format!("src/part_{n}.rs"), ToolState::Done));
    }
    for n in 5..7 {
        t.push(edit(n, format!("src/part_{n}/mod.rs"), ToolState::Done));
    }
    t.push(edit(7, "src/part_0.rs".into(), ToolState::Done));
    t.push(edit(8, "src/never.rs".into(), ToolState::Failed));
    t.push(Item::Assistant { text: "Renamed.".into() });
    s.threads.push(t);
    s.active_thread = Some(1);
    let mut rt = window(s, (1100.0, 720.0));
    assert_eq!(label(&rt, "msg-10-files"), "7 files changed");
    assert!(rt.find("msg-10-file-2").is_some() && rt.find("msg-10-file-3").is_none());
    assert!(said(&rt, "+2"), "both edits of a file count in its row");
    assert_eq!(element(&rt, "msg-10-file-0-folder").opacity, 0.0, "a folder waits for the pointer");
    press(&mut rt, "msg-10-files-more");
    assert!(rt.find("msg-10-file-6").is_some() && !said(&rt, "never.rs"), "a failed edit changed nothing");
    assert_eq!(element(&rt, "msg-10-file-6-folder").opacity, 1.0, "unless two files share a name");
    // The file isn't on this computer: it says so and stays in the chat.
    press(&mut rt, "msg-10-file-0");
    assert!(rt.state.toast.is_some() && !rt.state.rail.is_open());
}

#[test]
fn an_answer_lists_a_file_its_agent_only_named() {
    use crate::thread::{FileDiff, ToolStep};
    let mut s = hermetic();
    let mut t = Thread::new(1, "Water the plants".into(), None);
    (t.cwd, t.worktree_branch) = (Some("/work".into()), Some("water".into()));
    t.push(user("Water the plants"));
    let call = |name: &str, summary: &str, patch: Option<&str>, steps| Item::Tool {
        id: summary.into(),
        name: name.into(),
        summary: summary.into(),
        state: ToolState::Done,
        output: String::new(),
        diffs: patch.map(|p| FileDiff { path: summary.into(), patch: p.into() }).into_iter().collect(),
        steps,
    };
    t.push(call("Edit", "src/plants.js", Some("-old\n+new"), Vec::new()));
    t.push(call("Edit", "test/plants.test.js", None, Vec::new()));
    // The same file by its whole path, now without a diff: its count is no longer known.
    t.push(call("Edit", "/work/src/plants.js", None, Vec::new()));
    t.push(call("Edit", "write", None, Vec::new()));
    t.push(call("Edit", "3 files", None, Vec::new()));
    let step = |name: &str, summary: &str| ToolStep {
        id: summary.into(),
        name: name.into(),
        summary: summary.into(),
        state: ToolState::Done,
    };
    t.push(call("Task", "Write the page", None, vec![step("Read", "seen.md"), step("Edit", "page.md")]));
    t.push(Item::Assistant { text: "Watered.".into() });
    s.threads.push(t);
    s.active_thread = Some(1);
    let rt = window(s, (1100.0, 720.0));
    assert_eq!(label(&rt, "msg-7-files"), "3 files changed");
    let names: Vec<String> = (0..3).map(|n| label(&rt, &format!("msg-7-file-{n}"))).collect();
    assert_eq!(names, ["Open src/plants.js", "Open test/plants.test.js", "Open page.md"]);
    assert!(!said(&rt, "+1"), "half a count would be wrong");
}

#[test]
fn stopping_shows_at_once_and_the_line_over_the_work_says_it_stopped() {
    let tool = |state| Item::Tool {
        id: "a".into(),
        name: "Bash".into(),
        summary: "ls src".into(),
        state,
        output: String::new(),
        diffs: Vec::new(),
        steps: Vec::new(),
    };
    let stopped = || Item::Notice { text: "Stopped".into(), error: false, action: None };
    for streaming in ["", "There is one"] {
        let mut s = run_chat(0, &[], ThreadStatus::Working);
        let t = &mut s.threads[0];
        t.items = vec![
            user("List the folder"),
            tool(if streaming.is_empty() { ToolState::Running } else { ToolState::Done }),
        ];
        t.streaming = streaming.into();
        t.touch();
        let mut rt = window(s, (1100.0, 720.0));
        rt.update(|s, _| s.threads[0].stopping = true);
        rt.frame(0.0);
        assert_eq!(words(&rt).iter().filter(|w| *w == "Stopping").count(), 1, "said once: {:?}", words(&rt));
        rt.update(|s, _| {
            let t = &mut s.threads[0];
            t.settle_turn();
            assert!(!t.stopping);
            t.push(stopped());
            t.worked.insert(1, 6);
            t.status = ThreadStatus::Idle;
        });
        settle(&mut rt);
        assert!(label(&rt, "run-1").starts_with("Stopped after 6s"), "{}", label(&rt, "run-1"));
        assert!(!words(&rt).iter().any(|w| w == "Stopped"), "the line says it, so nothing else does: {:?}", words(&rt));
    }
    // So does the line over an answer without steps.
    let mut s = run_chat(0, &[], ThreadStatus::Working);
    s.threads[0].items = vec![user("List the folder")];
    s.threads[0].streaming = "There is one".into();
    s.threads[0].stopping = true;
    let now = crate::clock::now();
    (s.threads[0].turn_since, s.threads[0].answering) = (Some(now - 6), Some(now - 5));
    s.threads[0].touch();
    let mut rt = window(s, (1100.0, 720.0));
    assert_eq!(words(&rt).iter().filter(|w| *w == "Stopping").count(), 1, "{:?}", words(&rt));
    rt.update(|s, _| {
        let t = &mut s.threads[0];
        t.streaming.clear();
        t.push(Item::Assistant { text: "There is one".into() });
        t.settle_turn();
        t.push(stopped());
        t.status = ThreadStatus::Idle;
    });
    settle(&mut rt);
    let ends: Vec<String> = words(&rt).into_iter().filter(|w| w.starts_with("Stopped")).collect();
    // The whole time, not only until its first word. A slow machine may take a second longer.
    assert!(ends == ["Stopped after 6s"] || ends == ["Stopped after 7s"], "{ends:?}");
    // However long the answer is.
    let mut s = run_chat(0, &[], ThreadStatus::Idle);
    s.threads[0].items =
        vec![user("List the folder"), Item::Assistant { text: "There is one file in it.\n\n".repeat(12) }, stopped()];
    s.threads[0].worked.insert(1, 6);
    s.threads[0].touch();
    let ends: Vec<String> =
        words(&window(s, (1100.0, 720.0))).into_iter().filter(|w| w.starts_with("Stopped")).collect();
    assert_eq!(ends, ["Stopped after 6s"]);
    // Stopped before it did anything, there's no line to say it.
    let mut s = run_chat(0, &[], ThreadStatus::Idle);
    s.threads[0].items = vec![user("List the folder"), stopped()];
    s.threads[0].touch();
    assert!(said(&window(s, (1100.0, 720.0)), "Stopped"));
}
