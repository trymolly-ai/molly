//! Molly's motion, frame by frame on a virtual clock (`rune::motion_gate`): what a person would
//! see go wrong as pages, panels and dialogs come and go.

use rune::motion_gate::{Finding, Run, check};
use rune::{Env, Key, KeyEvent, Mods, Runtime};

use crate::state::Molly;
use crate::thread::Item;

/// A chat with a run in it, or a project's chats, in a window that has come to rest.
fn at_rest(scene: fn(&mut Molly)) -> Run<Molly> {
    let mut s = crate::tests::hermetic();
    scene(&mut s);
    let mut run = Run::new(Runtime::new(s, crate::shell::view, (1240.0, 780.0), Env::new(true, 1.0)), 60.0);
    run.idle(1.0);
    run.step();
    run
}

/// What goes wrong as each of `keys` is pressed, half a second apart.
fn pressing(mut run: Run<Molly>, keys: &[&str]) -> Vec<Finding> {
    for key in keys {
        run.act(key, |rt| Run::tap(rt, key));
        run.play(0.5);
    }
    check(&run.rec)
}

fn of<'a>(found: &'a [Finding], kinds: &[&str], within: &str) -> Vec<&'a Finding> {
    found.iter().filter(|f| kinds.contains(&f.kind) && f.element.contains(within)).collect()
}

/// How long the words of two pages may show through each other, in frames at 60 a second.
const CROSSING: usize = 4;

/// Findings of words over words that last longer than a blink.
fn crossed(found: &[Finding]) -> Vec<&Finding> {
    found
        .iter()
        .filter(|f| f.kind == "ink-overlap")
        .filter(|f| {
            let frames =
                f.detail.rsplit_once(" for ").and_then(|(_, n)| n.split(' ').next()).and_then(|n| n.parse().ok());
            frames.is_none_or(|n: usize| n > CROSSING)
        })
        .collect()
}

#[test]
fn one_page_goes_before_the_next_is_read() {
    let found = pressing(
        at_rest(crate::chat_org::sidebar_scene),
        &["thread-2", "chat-or-board", "chat-or-board", "nav-new-chat", "nav-pull-requests", "thread-1"],
    );
    let crossed = crossed(&found);
    assert!(crossed.is_empty(), "words read through other words:\n{}", list(&crossed));
}

#[test]
fn the_sidebars_lists_are_never_read_through_each_other() {
    let found = pressing(at_rest(crate::chat_org::sidebar_scene), &["sidebar-settings", "sidebar-settings"]);
    let crossed: Vec<_> = crossed(&found)
        .into_iter()
        .filter(|f| ["settings-nav-", "sidebar-", "line/title"].iter().any(|part| f.element.contains(part)))
        .collect();
    assert!(crossed.is_empty(), "words read through other words:\n{}", list(&crossed));
}

#[test]
fn what_takes_a_place_waits_for_what_was_there() {
    for (at, scene, keys) in [
        ("a form", crate::scene_form as fn(&mut Molly), &["form-f1-send"] as &[&str]),
        ("a form turned down", crate::scene_form, &["form-f1-decline"]),
        ("pull requests", |s| crate::pr_detail::scene(s), &["pr-back"]),
        ("a file", |s| crate::scene_files(s, true), &["files-tree-toggle", "files-back-to-preview", "files-close"]),
        ("the usage limit", |s| crate::limits::scene(s, false, false), &["limit-resume-1", "limit-cancel-1"]),
    ] {
        let found = pressing(at_rest(scene), keys);
        let crossed = crossed(&found);
        assert!(crossed.is_empty(), "{at}: words read through other words:\n{}", list(&crossed));
    }
}

#[test]
fn words_stay_as_another_chat_beside_them_takes_the_focus() {
    let found = pressing(at_rest(crate::panes::scenes::grid), &["pane-locator", "pane-locator"]);
    let crossed = crossed(&found);
    assert!(crossed.is_empty(), "words read through themselves:\n{}", list(&crossed));
}

#[test]
fn one_tool_goes_before_the_next_is_read() {
    let mut run = at_rest(crate::scene_timeline);
    run.act("rail-toggle", |rt| Run::tap(rt, "rail-toggle"));
    run.play(0.8);
    let found = pressing(
        run,
        &["rail-tab-terminal", "rail-tab-files", "rail-tab-changes", "rail-tab-terminal", "rail-tab-changes"],
    );
    let crossed = crossed(&found);
    assert!(crossed.is_empty(), "words read through other words:\n{}", list(&crossed));
}

#[test]
fn the_page_goes_to_a_failed_step_in_one_movement() {
    let mut run = at_rest(crate::scene_timeline);
    run.rt.poll = Some(crate::poll);
    run.play(0.5);
    let top =
        |rt: &Runtime<Molly>| rt.elements().into_iter().find(|e| e.key.as_deref() == Some("run-1")).unwrap().rect[1];
    let mut tops = vec![top(&run.rt)];
    run.act("run-1-failed", |rt| Run::tap(rt, "run-1-failed"));
    for _ in 0..45 {
        tops.push(top(&run.rt));
        run.step();
    }
    let steps: Vec<f32> = tops.windows(2).map(|w| w[0] - w[1]).collect();
    let far: f32 = steps.iter().sum();
    assert!(far > 300.0, "the step is further down: {far}");
    assert!(steps.iter().all(|step| (-0.5..far / 4.0).contains(step)), "it glides there: {steps:?}");
    assert!(steps[..4].iter().sum::<f32>() > 20.0, "and sets off at once: {steps:?}");
}

#[test]
fn the_chat_slides_as_one_when_a_panel_opens_beside_it() {
    let found =
        pressing(at_rest(crate::scene_timeline), &["sidebar-toggle", "sidebar-toggle", "rail-toggle", "rail-close"]);
    let kinds = ["jump", "appear-then-jump", "jerk", "reversal", "overshoot", "jiggle"];
    for part in ["timeline-wrap-1/timeline", "item-", "chat-dock", "composer-controls/composer-", "composer-send"] {
        let jumped = of(&found, &kinds, part);
        assert!(jumped.is_empty(), "{part} didn't glide:\n{}", list(&jumped));
    }
}

#[test]
fn a_dialog_is_solid_at_once_and_leaves_whole() {
    let mut run = at_rest(crate::scene_timeline);
    run.act("open", |rt| Run::tap(rt, "nav-search"));
    run.play(0.05);
    let card = |rt: &Runtime<Molly>| {
        rt.elements().into_iter().find(|e| e.key.as_deref() == Some("command-palette")).map(|e| e.opacity)
    };
    assert!(card(&run.rt).is_some_and(|o| o > 0.95), "its words can be read: {:?}", card(&run.rt));
    run.play(0.5);
    run.act("close", |rt| {
        rt.key(KeyEvent { key: Key::Escape, mods: Mods::default() });
    });
    run.play(0.5);
    assert!(card(&run.rt).is_none());
    let found = check(&run.rec);
    let crossed = crossed(&found);
    assert!(crossed.is_empty(), "words read through the dialog:\n{}", list(&crossed));
    let cut = of(&found, &["pop-in", "pop-out", "cut-exit"], "command-palette");
    assert!(cut.is_empty(), "{}", list(&cut));
}

#[test]
fn a_menu_is_solid_at_once_and_soon_gone() {
    for (opener, menu) in [("composer-execution", "popover-model"), ("composer-add", "popover-add")] {
        let mut run = at_rest(crate::scene_timeline);
        run.act("open", |rt| Run::tap(rt, opener));
        run.play(0.05);
        let solid =
            |rt: &Runtime<Molly>| rt.elements().into_iter().find(|e| e.key.as_deref() == Some(menu)).map(|e| e.opacity);
        assert!(solid(&run.rt).is_some_and(|o| o > 0.95), "{menu}: the chat is read through it: {:?}", solid(&run.rt));
        run.play(0.5);
        run.act("close", |rt| {
            rt.key(KeyEvent { key: Key::Escape, mods: Mods::default() });
        });
        run.play(0.1);
        assert!(solid(&run.rt).is_none_or(|o| o < 0.05), "{menu}: still over the chat: {:?}", solid(&run.rt));
    }
}

/// Where `line` stands, frame by frame, for most of a second after `act`. The agent goes on sending all the while, which must not cut the motion short.
fn travel(run: &mut Run<Molly>, line: &str, act: impl FnOnce(&mut Runtime<Molly>)) -> Vec<f32> {
    let top = |rt: &Runtime<Molly>| rt.presented(line).unwrap_or_else(|| panic!("{line} isn't drawn")).0[1];
    let mut seen = vec![top(&run.rt)];
    act(&mut run.rt);
    run.rt.poll = Some(|_, _, _| true);
    for _ in 0..50 {
        run.step();
        seen.push(top(&run.rt));
    }
    run.rt.poll = None;
    seen
}

/// One glide from first to last: all one way, and never most of the distance in a frame.
#[track_caller]
fn glides(seen: &[f32], up: bool) {
    let way = if up { -1.0 } else { 1.0 };
    let whole = (seen[seen.len() - 1] - seen[0]) * way;
    assert!(whole > 30.0, "it moves: {seen:?}");
    for step in seen.windows(2).map(|w| (w[1] - w[0]) * way) {
        assert!(step > -0.6 && step < whole * 0.35, "a step of {step} in {whole}: {seen:?}");
    }
}

/// The same chat with an afternoon of messages before it, enough that only the rows near the
/// window are built.
fn after_many_turns(s: &mut Molly) {
    crate::scene_timeline(s);
    let t = &mut s.threads[0];
    let items = std::mem::take(&mut t.items);
    for n in 0..60 {
        t.push(Item::User {
            text: format!("Question {n}"),
            attachments: Vec::new(),
            context: Vec::new(),
            checkpoint: None,
        });
        t.push(Item::Assistant { text: format!("Answer {n}") });
    }
    for item in items {
        t.push(item);
    }
}

#[test]
fn an_answered_request_closes_in_one_glide() {
    /// With its steps open, so the chat is taller than the page.
    fn read(s: &mut Molly) {
        crate::scene_timeline(s);
        s.expanded_tools.insert("1:run:1".into());
    }
    for (scene, step) in [(read as fn(&mut Molly), "step-calls-7"), (after_many_turns, "history-1-121")] {
        let mut run = at_rest(scene);
        let seen = travel(&mut run, step, |rt| Run::tap(rt, "approval-r1-allow"));
        glides(&seen, false);
    }
}

#[test]
fn a_sent_message_brings_the_chat_up_in_one_glide() {
    for scene in [crate::pages::reading_scenes::answer as fn(&mut Molly), crate::pages::reading_scenes::long] {
        let mut run = at_rest(scene);
        run.rt.update(|s, _| {
            crate::tests::agents_on(s);
            s.composer = rune::TextEdit::new("Keep it");
        });
        run.idle(0.5);
        let last = run.rt.state.threads[0].items.len() - 1;
        let seen = travel(&mut run, &format!("msg-{last}-copy"), |rt| Run::tap(rt, "composer-send"));
        glides(&seen, true);
    }
}

#[test]
fn a_message_taller_than_the_page_lands_at_once() {
    let mut run = at_rest(crate::pages::reading_scenes::answer);
    run.rt.update(|s, _| {
        crate::tests::agents_on(s);
        s.composer = rune::TextEdit::new("One line of many\n".repeat(80));
    });
    run.idle(0.5);
    Run::tap(&mut run.rt, "composer-send");
    run.step();
    let place = |rt: &Runtime<Molly>| rt.presented("msg-2-prompt").map(|p| p.0);
    let first = place(&run.rt).expect("the message is there");
    run.play(0.5);
    let rest = place(&run.rt).unwrap();
    // A notice under it may still make room for itself.
    assert!((first[1] - rest[1]).abs() < 120.0, "its words raced past: {first:?} then {rest:?}");
}

/// New chat is one column in the middle of the card, so it stays in the middle as the card's edge moves.
#[test]
fn new_chat_glides_as_a_panel_opens_and_shuts_beside_it() {
    let mut run = at_rest(|s| crate::scene_new_chat(s, false));
    for key in ["rail-toggle", "rail-close"] {
        let mut seen = vec![middle(&run.rt)];
        Run::tap(&mut run.rt, key);
        for _ in 0..50 {
            run.step();
            seen.push(middle(&run.rt));
        }
        glides(&seen, key == "rail-toggle");
    }

    fn middle(rt: &Runtime<Molly>) -> f32 {
        let p = rt.presented("launch-heading").expect("it asks what to work on").0;
        p[0] + p[2] / 2.0
    }
}

#[test]
fn a_file_that_folds_on_a_pull_request_never_crosses_what_is_under_it() {
    let files = |s: &mut Molly| {
        crate::pr_detail::scene(s);
        s.pr_detail.files = true;
        s.pr_detail.expanded.insert("src/net/fetch.rs".into());
    };
    let found = pressing(at_rest(files), &["pr-file-0", "pr-file-0"]);
    let crossed = crossed(&found);
    assert!(crossed.is_empty(), "its lines were read through the comments:\n{}", list(&crossed));
}

#[test]
fn rows_that_fold_in_the_sidebar_never_cross_their_neighbours() {
    let found =
        pressing(at_rest(crate::chat_org::sidebar_scene), &["subagents-1", "subagents-1", "project-1", "project-1"]);
    let crossed: Vec<_> = found.iter().filter(|f| f.kind == "ink-overlap").collect();
    assert!(crossed.is_empty(), "a chat's words were read through another's:\n{}", list(&crossed));
}

#[test]
fn a_shut_fold_leaves_no_room() {
    let mut run = at_rest(crate::chat_org::sidebar_scene);
    let place = |rt: &Runtime<Molly>, key: &str| rt.presented(key).map(|p| p.0).expect("it's there");
    let gap = |run: &Run<Molly>| {
        let (over, under) = (place(&run.rt, "thread-1"), place(&run.rt, "thread-4"));
        under[1] - over[1] - over[3]
    };
    let next = |run: &Run<Molly>| {
        let (over, under) = (place(&run.rt, "thread-4"), place(&run.rt, "thread-5"));
        under[1] - over[1] - over[3]
    };
    Run::tap(&mut run.rt, "subagents-1");
    run.play(0.6);
    assert_eq!(gap(&run), next(&run), "chats are as far apart as any two");
}

#[test]
fn reduced_motion_moves_nothing() {
    let mut run = at_rest(crate::scene_timeline);
    run.rt.set_system_reduced_motion(true);
    run.idle(0.2);
    for key in ["sidebar-toggle", "sidebar-toggle", "nav-new-chat", "thread-1", "nav-search"] {
        run.rt.update(|s, _| s.overlay = None);
        run.idle(0.3);
        Run::tap(&mut run.rt, key);
        run.idle(1.0 / 60.0);
        let place = |rt: &Runtime<Molly>| {
            ["main-sheet", "main", "empty-landing", "command-palette"]
                .map(|key| rt.elements().into_iter().find(|e| e.key.as_deref() == Some(key)).map(|e| e.rect))
        };
        let first = place(&run.rt);
        run.idle(0.5);
        let rest = place(&run.rt);
        for (first, rest) in first.into_iter().zip(rest) {
            assert!(rest.is_none() || first == rest, "after {key}: {first:?} then {rest:?}");
        }
    }
}

fn list(found: &[&Finding]) -> String {
    found.iter().map(|f| format!("{f}\n")).collect()
}

/// New chat with a message written, about to be sent.
fn about_to_send(still: bool) -> Run<Molly> {
    let mut run = at_rest(crate::pages::composer_scenes::new_chat_company);
    run.rt.set_system_reduced_motion(still);
    run.idle(0.5);
    run
}

fn middle(rt: &Runtime<Molly>, key: &str) -> f32 {
    let p = rt.presented(key).unwrap_or_else(|| panic!("{key} isn't drawn")).0;
    p[1] + p[3] / 2.0
}

#[test]
fn the_first_message_takes_the_box_down_and_leaves_it_as_a_message() {
    let mut run = about_to_send(false);
    let (from, words) = (middle(&run.rt, "composer-surface"), middle(&run.rt, "composer-writing"));
    Run::tap(&mut run.rt, "composer-send");
    let (mut boxes, mut prompts) = (vec![from], vec![words]);
    for _ in 0..50 {
        run.step();
        boxes.push(middle(&run.rt, "composer-surface"));
        prompts.push(middle(&run.rt, "msg-0-prompt"));
    }
    glides(&boxes, false);
    glides(&prompts, true);
}

#[test]
fn an_answer_that_comes_early_doesnt_cut_the_first_message_short() {
    let mut run = about_to_send(false);
    let mut boxes = vec![middle(&run.rt, "composer-surface")];
    Run::tap(&mut run.rt, "composer-send");
    for n in 0..50 {
        if n == 5 {
            run.rt.update(|s, _| {
                let chat = s.active_thread;
                let chat = s.threads.iter_mut().find(|t| Some(t.id) == chat).unwrap();
                chat.items.push(crate::thread::Item::Assistant { text: "Here is what I found.".into() });
            });
        }
        run.step();
        boxes.push(middle(&run.rt, "composer-surface"));
    }
    glides(&boxes, false);
}

#[test]
fn what_the_box_says_next_waits_for_your_words_to_leave_it() {
    let mut run = about_to_send(false);
    run.rt.poll = Some(crate::poll);
    Run::tap(&mut run.rt, "composer-send");
    let box_says = |rt: &Runtime<Molly>| rt.presented("composer-words").map(|(_, seen)| seen).unwrap();
    for _ in 0..5 {
        run.step();
        assert!(box_says(&run.rt) < 0.1, "read through the message");
    }
    run.play(0.5);
    assert!(box_says(&run.rt) > 0.99);
}

#[test]
fn a_page_that_is_slow_to_draw_holds_back_what_the_box_says_next() {
    let mut s = crate::tests::hermetic();
    s.create_beside(None, "Write the winter page");
    // The first page with the chat on it took 0.4 seconds, and the words set off as it showed.
    for (t, gone) in [(1.0, false), (1.4, false), (1.45, false), (1.52, true)] {
        assert_eq!(s.settle_begun(t), gone, "at {t}");
        assert_eq!(s.leaving.is_none(), gone, "at {t}");
    }
}

#[test]
fn the_keyboard_stays_in_the_box_as_the_first_message_goes() {
    for still in [false, true] {
        let mut run = about_to_send(still);
        run.rt.poll = Some(crate::poll);
        run.rt.on_key = Some(crate::shell::on_key);
        Run::tap(&mut run.rt, "composer-input");
        run.step();
        run.rt.key(KeyEvent { key: Key::Enter, mods: Mods::default() });
        for frame in 0..60 {
            run.step();
            assert_eq!(run.rt.presented_focus_key(), Some("input"), "frame {frame}, still: {still}");
        }
        assert!(run.rt.state.active_thread.is_some(), "it was sent");
    }
}

#[test]
fn a_new_chat_never_crosses_the_one_it_moves_down() {
    let mut run = about_to_send(false);
    run.act("composer-send", |rt| Run::tap(rt, "composer-send"));
    run.play(0.8);
    let found = check(&run.rec);
    let crossed: Vec<_> = of(&found, &["ink-overlap"], "thread-");
    assert!(crossed.is_empty(), "a chat's words were read through another's:\n{}", list(&crossed));
}

#[test]
fn a_forked_chat_never_crosses_the_one_it_moves_down() {
    let mut run = at_rest(crate::scene_timeline);
    run.act("fork", |rt| {
        rt.update(|s, _| {
            let id = s.active_thread.unwrap();
            s.fork_thread(id, 0);
        })
    });
    run.play(0.8);
    let found = check(&run.rec);
    let crossed: Vec<_> = of(&found, &["ink-overlap"], "thread-");
    assert!(crossed.is_empty(), "a chat's words were read through another's:\n{}", list(&crossed));
}

#[test]
fn a_chats_project_never_shows_through_its_title() {
    let found = pressing(at_rest(crate::scene_large_project), &["sidebar-toggle", "sidebar-toggle"]);
    let crossed: Vec<_> = of(&found, &["ink-overlap"], "title");
    assert!(crossed.is_empty(), "read through each other:\n{}", list(&crossed));
}

#[test]
fn under_reduced_motion_the_first_message_is_in_its_place_at_once() {
    let mut run = about_to_send(true);
    Run::tap(&mut run.rt, "composer-send");
    run.step();
    let place = |rt: &Runtime<Molly>| (middle(rt, "composer-surface"), middle(rt, "msg-0-prompt"));
    let first = place(&run.rt);
    run.idle(0.8);
    assert_eq!(first, place(&run.rt));
}

/// The header over a chat goes as Settings opens. Its room isn't a journey for the page.
#[test]
fn a_page_without_the_header_is_in_place_and_ready_at_once() {
    let mut run = at_rest(crate::scene_timeline);
    run.rt.update(|s, _| s.open_settings(crate::state::SettingsSection::General));
    run.step();
    let first = middle(&run.rt, "time-24h");
    Run::tap(&mut run.rt, "time-24h");
    run.play(0.8);
    assert!(run.rt.state.settings.use_24h_time, "pressed on its first frame");
    let rest = middle(&run.rt, "time-24h");
    assert!((first - rest).abs() < 8.0, "it slid from {first} to {rest}");
}

#[test]
fn the_reply_takes_the_place_of_starting_at_once() {
    let mut run = at_rest(|s| {
        crate::scene_timeline(s);
        let t = &mut s.threads[0];
        t.items.truncate(1);
        t.status = crate::thread::ThreadStatus::Working;
        t.turn_since = Some(crate::clock::now());
    });
    let starting = |rt: &Runtime<Molly>| {
        rt.elements()
            .into_iter()
            .filter(|e| e.path.contains("timeline/") && e.text.as_deref() == Some("Starting"))
            .map(|e| e.path)
            .collect::<Vec<_>>()
    };
    assert_eq!(starting(&run.rt).len(), 1);
    run.rt.update(|s, _| s.threads[0].streaming.push_str("Here is what I found."));
    run.step();
    assert_eq!(starting(&run.rt), Vec::<String>::new(), "read through the reply");
}
