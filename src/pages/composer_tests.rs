//! The chat box's layout and keys, over the scenes in `composer_scenes`.

use rune::{Env, Key, Mods, Runtime};

use super::{composer_scenes as scenes, send_button};
use crate::state::{InteractionMode, Molly};
use crate::tests::press;
use crate::theme;
use crate::thread::RunPanel;

fn open(scene: fn(&mut Molly), size: (f32, f32)) -> Runtime<Molly> {
    let mut s = crate::tests::hermetic();
    scene(&mut s);
    let mut rt = Runtime::new(s, crate::shell::view, size, Env::new(true, 1.0));
    rt.poll = Some(crate::poll);
    rt.frame(0.0);
    rt.settle_all();
    rt
}

fn rect(rt: &Runtime<Molly>, key: &str) -> [f32; 4] {
    rt.elements()
        .into_iter()
        .find(|e| !e.exiting && e.key.as_deref() == Some(key))
        .unwrap_or_else(|| panic!("{key} isn't drawn"))
        .rect
}

fn drawn(rt: &Runtime<Molly>, key: &str) -> bool {
    rt.elements().into_iter().any(|e| !e.exiting && e.key.as_deref() == Some(key))
}

#[test]
fn nothing_beside_a_pill_moves_as_it_comes_and_goes() {
    for size in [(560.0, 600.0), (900.0, 700.0), (1240.0, 780.0)] {
        let mut rt = open(scenes::pills, size);
        rt.update(|s, _| s.permission = crate::state::Permission::AcceptEdits);
        rt.settle_all();
        rt.frame(0.0);
        let places = |rt: &Runtime<Molly>| {
            ["composer-writing", "composer-add", "permission", "composer-model", "composer-effort", "composer-send"]
                .map(|key| rect(rt, key))
        };
        let all_on = places(&rt);
        for off in [
            |s: &mut Molly| s.ultracode = false,
            |s: &mut Molly| s.fast = false,
            |s: &mut Molly| s.mode = InteractionMode::Chat,
        ] {
            rt.update(move |s, _| off(s));
            rt.frame(1.0 / 60.0);
            assert_eq!(places(&rt), all_on, "{size:?}");
        }
    }
}

#[test]
fn pills_without_room_for_their_words_all_stay_in_sight() {
    let mut rt = open(scenes::pills, (560.0, 600.0));
    let (tray, model) = (rect(&rt, "composer-pills"), rect(&rt, "composer-model"));
    for key in ["composer-mode", "composer-fast", "composer-ultracode"] {
        let pill = rect(&rt, key);
        assert_eq!((pill[2], pill[3]), (28.0, 28.0));
        assert!(pill[0] >= tray[0] && pill[0] + pill[2] <= model[0], "{key} is hidden");
    }
    rt.try_click("composer-ultracode").unwrap();
    assert!(!rt.state.ultracode, "with no × of its own, the glyph switches it off");
}

#[test]
fn a_long_model_name_leaves_room_for_the_rest() {
    for size in [(560.0, 600.0), (1240.0, 780.0)] {
        let rt = open(scenes::long_model, size);
        let (tray, plan, model, send) = (
            rect(&rt, "composer-controls"),
            rect(&rt, "composer-mode-pill"),
            rect(&rt, "composer-model"),
            rect(&rt, "composer-send"),
        );
        assert!(
            plan[0] + plan[2] <= model[0] && model[0] + model[2] < send[0] && send[0] + send[2] <= tray[0] + tray[2],
            "{size:?}"
        );
    }
}

#[test]
fn the_box_says_a_permission_that_lets_more_happen_and_the_plus_has_the_careful_one() {
    use crate::state::Permission;
    for perm in [Permission::AcceptEdits, Permission::Auto, Permission::FullAccess] {
        let mut rt = open(|s| crate::scene_first_chat(s, false), (840.0, 600.0));
        rt.update(|s, _| s.permission = perm);
        rt.frame(0.0);
        assert!(rect(&rt, "permission")[2] > 60.0, "{perm:?}: its name, not only a glyph");
    }
    let mut rt = open(|s| crate::scene_first_chat(s, false), (840.0, 600.0));
    assert!(!drawn(&rt, "permission"), "it asks before everything, so there's nothing to say");
    rt.try_click("composer-add").unwrap();
    rt.settle_all();
    rt.try_click("permission").unwrap();
    for _ in 0..36 {
        rt.frame(1.0 / 60.0);
    }
    rt.try_click("perm-accept-edits").unwrap();
    rt.settle_all();
    assert!(rt.state.asks(rt.state.active_thread) == Permission::AcceptEdits && drawn(&rt, "permission"));
}

#[test]
fn a_box_whose_agent_acts_unasked_says_so_in_words_at_every_width() {
    use crate::state::Permission;
    let words = |rt: &Runtime<Molly>, key: &str| {
        let ([x, _, w, _], [tx, _, tw, _]) = (rect(rt, key), rect(rt, "composer-controls"));
        assert!(x >= tx && x + w <= tx + tw + 1.0, "{key} runs out of the box");
        [x, w]
    };
    for perm in [Permission::FullAccess, Permission::AcceptEdits] {
        for scene in [scenes::running as fn(&mut Molly), scenes::long_model] {
            for (w, panel) in [(420.0, false), (620.0, false), (1240.0, true), (1240.0, false)] {
                let mut rt = open(scene, (w, 780.0));
                rt.update(|s, _| {
                    s.permission = perm;
                    s.mode = InteractionMode::Chat;
                    if panel {
                        s.rail.toggle();
                    }
                });
                rt.settle_all();
                rt.frame(0.0);
                let at = format!("{perm:?} at {w}, panel {panel}");
                let (may, model, send) =
                    (words(&rt, "permission"), words(&rt, "composer-model"), rect(&rt, "composer-controls"));
                assert!(may[1] >= perm.label().len() as f32 * 5.0, "{at}: its words are cut, {may:?}");
                assert!(
                    may[0] + may[1] <= model[0] && model[0] + model[1] <= send[0] + send[2],
                    "{at}: {may:?} {model:?}"
                );
                assert!(model[1] >= 28.0, "{at}: the model keeps its mark");
            }
        }
    }
    // With no model picked the button says the agent, led by its mark as a picked model is.
    let mut rt = open(scenes::running_empty, (840.0, 600.0));
    rt.update(|s, _| s.models.retain(|m| m.auto));
    rt.frame(0.0);
    assert!(rt.elements().iter().any(
        |e| e.key.as_deref() == Some("composer-model") && e.label.as_deref() == Some("Choose model · Claude Code")
    ));
    // The chats beside the open one have a box of one line each.
    let mut rt = open(scenes::panes, (1440.0, 900.0));
    assert!(!drawn(&rt, "pane-3-permission"));
    rt.update(|s, _| s.permission = Permission::FullAccess);
    rt.frame(0.0);
    assert!(drawn(&rt, "pane-3-permission"));
}

#[test]
fn a_double_press_on_a_menus_row_picks_nothing_from_the_list_it_opens() {
    use crate::state::{ComposerMenuKind, Overlay, Permission};
    let down_up = |rt: &mut Runtime<Molly>, at: (f32, f32)| {
        rt.pointer_down(at.0, at.1);
        rt.pointer_up(at.0, at.1);
        rt.frame(0.0);
    };
    for (scene, size) in [
        (scenes::running as fn(&mut Molly), (1240.0, 780.0)),
        (scenes::running, (420.0, 780.0)),
        (scenes::new_chat_pills, (1240.0, 780.0)),
    ] {
        for (row, list) in [("permission", "popover-permission"), ("composer-env", "popover-env")] {
            let mut rt = open(scene, size);
            rt.update(|s, _| {
                s.permission = Permission::Supervised;
                s.overlay = Some(Overlay::ComposerMenu(ComposerMenuKind::Add));
            });
            rt.settle_all();
            rt.frame(0.0);
            let Some(at) = rt.find(row) else {
                assert!(row == "composer-env" && rt.state.active_thread.is_none(), "{row} is in the menu");
                continue;
            };
            down_up(&mut rt, at);
            assert!(drawn(&rt, list), "{row} opens its list");
            let was = (rt.state.asks(rt.state.active_thread), rt.state.env_mode);
            // The second press lands where the first did, give or take a hurried hand, and may be a
            // tap that goes down and up at once.
            for (dx, dy) in [(0.0, 0.0), (0.0, 5.0), (0.0, -5.0), (5.0, 0.0), (-5.0, 0.0)] {
                down_up(&mut rt, (at.0 + dx, at.1 + dy));
            }
            assert!(drawn(&rt, list), "{row}: the list stays");
            assert_eq!((rt.state.asks(rt.state.active_thread), rt.state.env_mode), was, "{row}: nothing was picked");
        }
    }
    // A press after that picks, as in any list.
    let mut rt = open(scenes::running, (1240.0, 780.0));
    rt.update(|s, _| {
        s.permission = Permission::Supervised;
        s.overlay = Some(Overlay::ComposerMenu(ComposerMenuKind::Add));
    });
    rt.settle_all();
    rt.frame(0.0);
    let at = rt.find("permission").unwrap();
    down_up(&mut rt, at);
    for _ in 0..36 {
        rt.frame(1.0 / 60.0);
    }
    let at = rt.find("perm-full-access").unwrap();
    down_up(&mut rt, at);
    assert_eq!(rt.state.asks(rt.state.active_thread), Permission::FullAccess);
}

#[test]
fn backspace_steps_from_the_words_onto_the_tiles_and_takes_them_out() {
    let mut rt = open(scenes::page_context, (1240.0, 780.0));
    let focused = |rt: &mut Runtime<Molly>| {
        let mut key = None;
        rt.update(|_, tx| key = tx.focused().map(str::to_owned));
        key
    };
    rt.update(|_, tx| tx.focus(crate::browser::COMPOSER_KEY, true));
    rt.frame(0.0);
    press(&mut rt, Key::Backspace, Mods::default());
    assert_eq!(rt.state.composer_context.len(), 9, "the first press only steps back");
    assert_eq!(focused(&mut rt).as_deref(), Some("composer-context-8"));
    press(&mut rt, Key::Backspace, Mods::default());
    assert_eq!(rt.state.composer_context.len(), 8);
    assert_eq!(focused(&mut rt).as_deref(), Some("composer-context-7"), "and the next one has the keyboard");
    press(&mut rt, Key::Left, Mods::default());
    assert_eq!(
        focused(&mut rt).as_deref(),
        Some("composer-context-6"),
        "arrows go from tile to tile, past their remove keys"
    );
}

#[test]
fn holding_command_widens_the_send_key_over_its_neighbours() {
    let mut rt = open(scenes::running, (1240.0, 780.0));
    rt.update(|_, tx| tx.focus(crate::browser::COMPOSER_KEY, true));
    rt.frame(0.0);
    let hold = |rt: &mut Runtime<Molly>, down: bool| {
        rt.update(move |s, tx| {
            send_button::modifiers(
                s,
                Mods { cmd: down, ctrl: down && !cfg!(target_os = "macos"), ..Mods::default() },
                tx,
            );
        })
    };
    let neighbours =
        |rt: &Runtime<Molly>| ["composer-model", "composer-stop", "composer-writing"].map(|key| rect(rt, key));
    let (round, still) = (rect(&rt, "composer-send"), neighbours(&rt));
    assert_eq!((round[2], round[3]), (28.0, 28.0));
    hold(&mut rt, true);
    rt.frame(0.1);
    assert_eq!(rect(&rt, "composer-send"), round, "a quick shortcut doesn't flash it");
    for _ in 0..60 {
        rt.frame(1.0 / 60.0);
    }
    let wide = rect(&rt, "composer-send");
    assert!(
        wide[2] > 60.0 && (wide[0] + wide[2] - round[0] - round[2]).abs() < 0.5,
        "it grows left from its right edge: {wide:?}"
    );
    assert!(drawn(&rt, "send-says-Send now"));
    assert_eq!(neighbours(&rt), still, "nothing makes way");
    hold(&mut rt, false);
    for _ in 0..60 {
        rt.frame(1.0 / 60.0);
    }
    assert_eq!(rect(&rt, "composer-send"), round);
}

#[test]
fn command_enter_starts_a_chat_and_stays_for_the_next_one() {
    let mut rt = open(scenes::new_chat_company, (1240.0, 780.0));
    let command = Mods { cmd: true, ctrl: !cfg!(target_os = "macos"), ..Mods::default() };
    let before = rt.state.threads.len();
    // Not a Git project, so nothing is really copied.
    let folder = std::env::temp_dir().join(format!("molly-send-and-stay-{}", std::process::id()));
    std::fs::create_dir_all(&folder).unwrap();
    rt.state.projects[0].path = folder.to_string_lossy().into_owned();
    rt.update(|s, tx| {
        s.env_mode = crate::state::EnvMode::Worktree;
        tx.focus(crate::browser::COMPOSER_KEY, true);
    });
    rt.frame(0.0);
    press(&mut rt, Key::Enter, command);
    rt.frame(0.0);
    assert_eq!(rt.state.threads.len(), before + 1);
    assert!(rt.state.threads[0].title.starts_with("Fix the login redirect"));
    assert!(rt.state.active_thread.is_none(), "still on New chat");
    assert!(rt.state.composer.text.is_empty());
    assert_eq!(rt.state.env_mode, crate::state::EnvMode::Worktree, "the next one works the same way");
    rt.settle_all();
    let mut ready = false;
    rt.update(|_, tx| ready = tx.focus_within(crate::browser::COMPOSER_KEY));
    assert!(ready, "ready to write");
    press(&mut rt, Key::Enter, command);
    assert_eq!(rt.state.threads.len(), before + 1, "an empty box starts nothing");

    press(&mut rt, Key::Text("Write the release notes".into()), Mods::default());
    press(&mut rt, Key::Enter, Mods::default());
    assert_eq!(rt.state.threads.len(), before + 2);
    assert_eq!(rt.state.active_thread, Some(rt.state.threads[0].id), "Enter opens the chat it starts");
    let _ = std::fs::remove_dir_all(&folder);
}

#[test]
fn one_switch_gives_a_new_chat_its_own_copy() {
    use crate::state::EnvMode;
    let says = |rt: &Runtime<Molly>| {
        rt.elements()
            .into_iter()
            .find(|e| e.key.as_deref() == Some("launch-own-copy"))
            .and_then(|e| e.label.clone())
            .unwrap_or_default()
    };
    for width in [420.0, 1240.0] {
        let mut rt = open(scenes::new_chat_company, (width, 780.0));
        let (place, switch, controls) =
            (rect(&rt, "launch-project"), rect(&rt, "launch-own-copy"), rect(&rt, "composer-controls"));
        assert!(
            place[0] + place[2] <= switch[0]
                && switch[1] >= controls[1]
                && switch[1] + switch[3] <= controls[1] + controls[3],
            "{width}: beside the folder, on the box"
        );
        assert_eq!(says(&rt), "Own copy, separate from 2 others");
        assert_eq!(switch[2] > 200.0, width > 1000.0, "it says why where there's room");
        for on in [EnvMode::Worktree, EnvMode::Local] {
            rt.try_click("launch-own-copy").unwrap();
            rt.frame(0.0);
            rt.settle_all();
            assert_eq!((rt.state.env_mode, rect(&rt, "launch-own-copy")), (on, switch), "it holds still");
        }
    }
    let mut rt = open(scenes::new_chat_company, (1240.0, 780.0));
    // What it's given is what it takes, or the model's name beside it is cut.
    let fits = |rt: &Runtime<Molly>| {
        let (given, takes) = (super::composer::own_copy_takes(&says(rt)), rect(rt, "launch-own-copy")[2]);
        assert!((takes..takes + 5.0).contains(&given), "{given} for {takes}");
    };
    fits(&rt);
    let done = |s: &mut Molly, n: usize| {
        for t in s.threads.iter_mut().take(n) {
            t.preparing = None
        }
    };
    rt.update(|s, _| done(s, 1));
    rt.frame(0.0);
    assert_eq!(says(&rt), "Own copy, separate from 1 other");
    rt.settle_all();
    rt.frame(0.0);
    fits(&rt);
    rt.update(|s, _| done(s, 2));
    rt.frame(0.0);
    assert_eq!(says(&rt), "Own copy", "nobody is at work");
    rt.settle_all();
    rt.frame(0.0);
    fits(&rt);
}

#[test]
fn a_folder_folded_to_its_glyph_leaves_its_arrow_out_of_its_neighbours() {
    let mut seen = [false; 2];
    for width in (420..=1240).step_by(20) {
        let rt = open(scenes::new_chat_company, (width as f32, 780.0));
        let (place, switch) = (rect(&rt, "launch-project"), rect(&rt, "launch-own-copy"));
        let arrow = drawn(&rt, "launch-project-arrow");
        seen[usize::from(arrow)] = true;
        if arrow {
            let arrow = rect(&rt, "launch-project-arrow");
            assert!(
                arrow[0] + arrow[2] <= place[0] + place[2] && place[0] + place[2] <= switch[0],
                "{width}: the arrow is inside its key"
            );
        }
    }
    assert_eq!(seen, [true; 2], "with room and without");
}

#[test]
fn the_plus_starts_a_design_and_says_when_an_agent_cant_make_one() {
    let mut rt = open(scenes::menu, (1240.0, 780.0));
    rt.update(|s, _| s.composer = rune::TextEdit::new("a checkout"));
    rt.frame(0.0);
    assert!(!rt.state.settings.design, "off until it's asked for");
    rt.try_click("menu-design").unwrap();
    rt.frame(0.0);
    assert!(rt.state.settings.design);
    assert_eq!((rt.state.composer.text.as_str(), rt.state.overlay), ("/design a checkout", None));
    assert_eq!(rt.state.composer.range(), (18, 18), "ready to go on writing");
    // Choosing it twice asks once.
    rt.update(|s, _| s.ask_for_design());
    assert_eq!(rt.state.composer.text, "/design a checkout");

    rt.update(|s, _| {
        s.threads[0].provider = "pi".into();
        s.composer = rune::TextEdit::new("");
        s.overlay = Some(crate::state::Overlay::ComposerMenu(crate::state::ComposerMenuKind::Add));
    });
    rt.settle_all();
    rt.frame(0.016);
    assert!(drawn(&rt, "menu-design"));
    let _ = rt.try_click("menu-design");
    assert_eq!(rt.state.composer.text, "");
}

const DRAFT_KEYS: [&str; 6] =
    ["draft-previous", "composer-drafts", "draft-next", "draft-new", "draft-to-board", "draft-delete"];

fn chord() -> Mods {
    Mods { alt: true, cmd: true, ..Mods::default() }
}

#[test]
fn writing_changes_nothing_in_the_box_and_the_plus_keeps_a_draft() {
    for size in [(360.0, 700.0), (560.0, 600.0), (1400.0, 900.0)] {
        let mut rt = open(scenes::keep, size);
        assert!(!drawn(&rt, "draft-keys") && !drawn(&rt, "composer-place"));
        let near = [
            "composer-surface",
            "composer-writing",
            "composer-add",
            "composer-model",
            "composer-effort",
            "composer-send",
        ];
        let with = near.map(|key| rt.presented(key).unwrap());
        for words in ["", "t"] {
            rt.update(|s, _| s.composer = rune::TextEdit::new(words));
            for _ in 0..12 {
                rt.frame(1.0 / 60.0);
                assert_eq!(near.map(|key| rt.presented(key).unwrap().0), with.map(|w| w.0), "{size:?}");
            }
        }
        rt.try_click("composer-add").unwrap();
        rt.frame(0.0);
        rt.settle_all();
        rt.try_click("menu-new-draft").unwrap();
        assert_eq!((rt.state.draft_place(), rt.state.composer.text.as_str(), rt.state.overlay), ((2, 2), "", None));
    }
}

#[test]
fn the_strip_rises_from_behind_a_box_that_holds_still() {
    let mut rt = open(scenes::keep, (1000.0, 760.0));
    rt.update(|_, tx| tx.focus(crate::browser::COMPOSER_KEY, true));
    rt.frame(0.0);
    let bottom = |rt: &Runtime<Molly>| {
        let [x, y, w, h] = rect(rt, "composer-surface");
        (x, y + h, w)
    };
    let still = bottom(&rt);
    let box_top = rect(&rt, "composer-surface")[1];
    rt.update(|s, _| s.new_draft());
    let mut tops = Vec::new();
    for _ in 0..40 {
        rt.frame(1.0 / 60.0);
        assert_eq!(bottom(&rt), still);
        assert_eq!(rect(&rt, "composer-surface")[1], box_top, "the box doesn't jump");
        tops.push(rt.find("draft-next").unwrap().1);
    }
    rt.settle_all();
    let rest = rt.find("draft-next").unwrap().1;
    assert!(
        tops[0] > rest + 4.0 && tops.windows(2).all(|t| t[1] <= t[0] + 1.0),
        "it comes up from behind: {tops:?} to {rest}"
    );
    let strip = rect(&rt, "composer-place");
    assert_eq!((strip[1] + strip[3], strip[3]), (box_top, 32.0));
    assert_eq!(rt.state.draft_place(), (2, 2));
    assert!(rt.state.composer.focused, "and typing goes on");

    // Under Reduce Motion it's there at once.
    let mut s = crate::tests::hermetic();
    scenes::keep(&mut s);
    let mut rt = Runtime::new(s, crate::shell::view, (1000.0, 760.0), Env::new(false, 1.0));
    rt.poll = Some(crate::poll);
    rt.set_system_reduced_motion(true);
    rt.frame(0.0);
    rt.settle_all();
    rt.update(|s, _| s.new_draft());
    rt.frame(0.0);
    let first = rt.find("draft-next").unwrap();
    rt.settle_all();
    assert_eq!(rt.find("draft-next").unwrap(), first);
}

#[test]
fn every_draft_key_has_its_size_its_name_and_its_work() {
    let mut rt = open(scenes::drafts, (1400.0, 900.0));
    let mut end = 0.0;
    for key in DRAFT_KEYS {
        let [x, _, w, h] = rect(&rt, key);
        assert!(w >= 28.0 && h == 28.0 && x >= end, "{key} is {w} by {h}, at {x} after {end}");
        end = x + w;
        let e = rt.elements().into_iter().find(|e| e.key.as_deref() == Some(key)).unwrap();
        assert!(e.label.is_some_and(|label| !label.is_empty()), "{key} has no name");
    }
    let strip = rect(&rt, "composer-place");
    assert!(strip[0] + strip[2] - end <= 8.0, "at the strip's right end");
    let mut tap = |key: &str| {
        rt.try_click(key).unwrap();
        rt.frame(0.0);
        (rt.state.draft_place(), rt.state.composer.text.clone())
    };
    assert_eq!(tap("draft-next").0, (3, 3));
    assert_eq!(tap("draft-next").0, (1, 3));
    assert_eq!(tap("draft-previous").0, (3, 3));
    assert_eq!(tap("draft-new"), ((4, 4), String::new()));
    assert_eq!(tap("draft-delete").0, (3, 3));
    let (place, _) = tap("draft-to-board");
    assert_eq!((place, rt.state.threads[0].board.cards.len()), ((2, 2), 1));
    rt.try_click("toast-undo").unwrap();
    rt.frame(0.0);
    assert_eq!((rt.state.draft_place(), rt.state.threads[0].board.cards.len()), ((3, 3), 0));
}

#[test]
fn an_empty_box_offers_neither_a_new_draft_nor_the_board() {
    let mut rt = open(scenes::drafts, (1400.0, 900.0));
    rt.update(|s, _| s.new_draft());
    rt.frame(0.0);
    rt.settle_all();
    for key in ["draft-new", "draft-to-board"] {
        let _ = rt.try_click(key);
        assert_eq!((rt.state.draft_place(), rt.state.threads[0].board.cards.len()), ((3, 4), 0), "{key}");
    }
    rt.try_click("composer-add").unwrap();
    rt.frame(0.0);
    rt.settle_all();
    assert!(!drawn(&rt, "menu-new-draft") && !drawn(&rt, "menu-draft-to-board"));
    assert_eq!(rt.state.draft_place(), (3, 4));
}

#[test]
fn a_narrow_box_keeps_the_way_through_and_its_menu_has_the_rest() {
    let mut rt = open(scenes::drafts, (400.0, 700.0));
    for (n, key) in DRAFT_KEYS.iter().enumerate() {
        assert_eq!(drawn(&rt, key), n < 3, "{key}");
    }
    rt.try_click("composer-drafts").unwrap();
    rt.frame(0.0);
    rt.settle_all();
    let [x, _, w, _] = rect(&rt, "popover-drafts");
    assert!(x >= 0.0 && x + w <= 400.0);
    for key in ["menu-new-draft", "menu-draft-to-board", "menu-delete-draft"] {
        assert!(drawn(&rt, key), "{key}");
    }
    rt.try_click("menu-delete-draft").unwrap();
    rt.frame(0.0);
    assert_eq!((rt.state.draft_place(), rt.state.overlay), ((2, 2), None));
    // A worktree's name gives way to the keys beside it.
    let rt = open(scenes::drafts_worktree, (400.0, 700.0));
    let (place, keys) = (rect(&rt, "composer-env"), rect(&rt, "draft-keys"));
    assert!(place[2] >= 28.0 && place[0] + place[2] <= keys[0], "{place:?} {keys:?}");
}

#[test]
fn the_count_opens_every_draft_with_this_one_checked() {
    let mut rt = open(scenes::drafts, (1400.0, 900.0));
    rt.try_click("composer-drafts").unwrap();
    rt.frame(0.0);
    rt.settle_all();
    assert!(!drawn(&rt, "menu-delete-draft"), "the strip has those");
    let row = |rt: &Runtime<Molly>, n: usize| {
        rt.elements().into_iter().find(|e| e.key.as_deref() == Some(&format!("draft-{n}"))).unwrap()
    };
    assert_eq!(row(&rt, 1).label.as_deref(), Some("Draft 2: Steady the discount row first, before anything else"));
    let focused = |rt: &mut Runtime<Molly>| {
        let mut key = None;
        rt.update(|_, tx| key = tx.focused().map(str::to_owned));
        key
    };
    assert_eq!(focused(&mut rt).as_deref(), Some("draft-1"));
    press(&mut rt, Key::Down, Mods::default());
    press(&mut rt, Key::Enter, Mods::default());
    assert_eq!((rt.state.draft_place(), rt.state.overlay), ((3, 3), None));
    rt.frame(0.0);
    let mut back = false;
    rt.update(|_, tx| back = tx.focus_within(crate::browser::COMPOSER_KEY));
    assert!(back, "the box has the keyboard again");
}

#[test]
fn a_long_list_opens_at_the_draft_in_the_box() {
    let mut rt = open(scenes::keep, (1000.0, 760.0));
    rt.update(|s, _| {
        for n in 0..49 {
            s.add_draft(crate::drafts::Draft { text: format!("Idea {n}"), ..Default::default() });
        }
        s.open_draft(30);
    });
    rt.frame(0.0);
    rt.try_click("composer-drafts").unwrap();
    for _ in 0..4 {
        rt.frame(1.0 / 60.0);
    }
    rt.settle_all();
    let (list, row) = (rect(&rt, "drafts-list"), rect(&rt, "draft-30"));
    assert!(list[3] <= 11.0 * 34.0, "ten or so at a time: {list:?}");
    assert!(row[1] >= list[1] && row[1] + row[3] <= list[1] + list[3], "{row:?} in {list:?}");

    // Whatever the count says, the keys beside it keep their places.
    let keys = |rt: &Runtime<Molly>| DRAFT_KEYS.map(|key| rect(rt, key));
    let at = keys(&rt);
    for n in 0..50 {
        rt.update(move |s, _| s.open_draft(n));
        rt.frame(0.0);
        assert_eq!((rt.state.draft_place(), keys(&rt)), ((n + 1, 50), at));
    }
}

#[test]
fn the_shortcuts_move_and_add_from_the_keyboard() {
    let mut rt = open(scenes::drafts, (1400.0, 900.0));
    rt.on_key = Some(crate::shell::on_key);
    rt.update(|_, tx| tx.focus(crate::browser::COMPOSER_KEY, true));
    rt.frame(0.0);
    press(&mut rt, Key::Command(']'), chord());
    assert_eq!(rt.state.draft_place(), (3, 3));
    press(&mut rt, Key::Command('['), chord());
    press(&mut rt, Key::Command('['), chord());
    assert_eq!(rt.state.draft_place(), (1, 3));
    press(&mut rt, Key::Command('n'), chord());
    assert_eq!((rt.state.draft_place(), rt.state.active_thread), ((2, 4), Some(1)), "a new draft, not a new chat");
    assert!(rt.state.composer.focused);
    // An open menu of the box's own closes; a dialog over the page keeps the drafts out of reach.
    rt.update(|s, _| s.overlay = Some(crate::state::Overlay::ComposerMenu(crate::state::ComposerMenuKind::Drafts)));
    rt.frame(0.0);
    press(&mut rt, Key::Command(']'), chord());
    assert_eq!((rt.state.draft_place(), rt.state.overlay), ((2, 3), None));
    let place = rt.state.draft_place();
    rt.update(|s, _| s.overlay = Some(crate::state::Overlay::ConfirmArchive));
    rt.frame(0.0);
    for c in [']', '[', 'n'] {
        press(&mut rt, Key::Command(c), chord());
    }
    assert_eq!(rt.state.draft_place(), place);
    rt.update(|s, _| s.open_settings(crate::state::SettingsSection::General));
    rt.frame(0.0);
    for c in [']', '[', 'n'] {
        press(&mut rt, Key::Command(c), chord());
    }
    assert_eq!(rt.state.draft_place(), place);
}

#[test]
fn a_new_chats_strip_shares_its_line_with_the_project() {
    for width in [420.0, 760.0, 1400.0] {
        let rt = open(scenes::drafts_new_chat, (width, 700.0));
        let (strip, project, keys) =
            (rect(&rt, "composer-place"), rect(&rt, "launch-project"), rect(&rt, "draft-keys"));
        assert_eq!(strip[3], 32.0);
        assert!(
            project[0] >= strip[0] && project[0] + project[2] <= keys[0] && keys[0] + keys[2] <= strip[0] + strip[2],
            "{width}: {project:?} {keys:?} in {strip:?}"
        );
    }
}

#[test]
fn a_read_only_chat_moves_between_drafts_and_changes_none() {
    let mut s = crate::tests::hermetic();
    crate::scene_newer_workspace(&mut s);
    for words in ["a", "b"] {
        s.add_draft(crate::drafts::Draft { text: words.into(), ..Default::default() });
    }
    let mut rt = Runtime::new(s, crate::shell::view, (1240.0, 780.0), Env::new(false, 1.0));
    rt.poll = Some(crate::poll);
    rt.frame(0.0);
    rt.settle_all();
    for (n, key) in DRAFT_KEYS.iter().enumerate() {
        assert_eq!(drawn(&rt, key), n < 3, "{key}");
    }
    assert!(drawn(&rt, "copy-draft"));
    rt.try_click("draft-previous").unwrap();
    assert_eq!(rt.state.composer.text, "a");
    rt.try_click("composer-drafts").unwrap();
    rt.frame(0.0);
    rt.settle_all();
    assert!(drawn(&rt, "draft-1") && !drawn(&rt, "menu-delete-draft"));
}

#[test]
fn every_kind_of_attachment_has_its_name_and_kind_in_words() {
    let rt = open(scenes::attachments, (1240.0, 780.0));
    let label = |rt: &Runtime<Molly>, key: &str| {
        rt.elements().into_iter().find(|e| e.key.as_deref() == Some(key)).and_then(|e| e.label)
    };
    for file in rt.state.composer_files.clone() {
        let said = label(&rt, &format!("file-{}", file.path)).unwrap_or_default();
        assert!(said.contains(&file.name) && said.len() > file.name.len(), "{said:?}");
    }
}

#[test]
fn a_new_chats_box_and_words_go_to_their_places_in_the_chat() {
    let mut rt = open(scenes::new_chat_company, (1240.0, 780.0));
    let (from, words) = (rect(&rt, "composer-surface"), rect(&rt, "composer-writing"));
    rt.key(rune::KeyEvent::from(rune::Key::Enter));
    rt.frame(1.0 / 60.0);
    let moved = rt.matched_handovers();
    assert_eq!(moved.len(), 2, "the box and the words: {moved:?}");
    assert!(
        moved.iter().any(|m| (m.from_rect[1] - from[1]).abs() < 1.0)
            && moved.iter().any(|m| (m.from_rect[1] - words[1]).abs() < 1.0),
        "each starts where it was: {moved:?}"
    );
    for _ in 0..3 {
        rt.frame(1.0 / 60.0);
    }
    assert!(!drawn(&rt, "launch-heading"), "the page it left is gone before the box has arrived");
    for _ in 0..60 {
        rt.frame(1.0 / 60.0);
    }
    assert!(rect(&rt, "composer-surface")[1] > from[1] + 100.0 && rect(&rt, "msg-0-prompt")[1] < words[1] - 100.0);
}

#[test]
fn opening_another_chat_moves_no_box() {
    let mut rt = open(scenes::new_chat_company, (1240.0, 780.0));
    let id = rt.state.threads[0].id;
    rt.update(|s, _| s.open_chat(id));
    rt.frame(1.0 / 60.0);
    assert!(rt.matched_handovers().is_empty());
}

#[test]
fn every_attached_file_shows_the_key_that_takes_it_out() {
    let mut rt = open(scenes::twenty_attachments, (1100.0, 720.0));
    let seen = |rt: &Runtime<Molly>, key: &str| {
        rt.elements()
            .into_iter()
            .find(|e| !e.exiting && e.key.as_deref() == Some(key))
            .unwrap_or_else(|| panic!("{key} isn't drawn"))
            .opacity
    };
    let files: Vec<String> = rt.state.composer_files.iter().map(|f| f.path.clone()).collect();
    let cross = |n: usize| format!("file-remove-{}", files[n]);
    for n in 0..files.len() {
        assert_eq!(seen(&rt, &cross(n)), 1.0, "file {n}");
    }
    // Clearing them all is less often wanted, so that waits.
    assert_eq!(seen(&rt, "composer-clear-attachments"), 0.0);

    // The way to clear them all is at the end of the row, which comes into view with the keyboard.
    let first = format!("file-{}", files[0]);
    rt.update(move |_, tx| tx.focus(first, true));
    rt.frame(0.0);
    press(&mut rt, Key::Tab, Mods::default());
    rt.settle_all();
    rt.update(|_, tx| assert_eq!(tx.focused(), Some("composer-clear-attachments")));
    rt.frame(0.0);
    assert_eq!(seen(&rt, "composer-clear-attachments"), 1.0);
    let (strip, clear) = (rect(&rt, "attachment-strip"), rect(&rt, "composer-clear-attachments"));
    assert!(clear[0] >= strip[0] && clear[0] + clear[2] <= strip[0] + strip[2], "{clear:?} in {strip:?}");
    press(&mut rt, Key::Enter, Mods::default());
    assert!(rt.state.composer_files.is_empty());
}

#[test]
fn clear_all_is_never_cut_by_the_end_of_the_row() {
    // At every width some tile or the key ends at the edge.
    for width in [700, 760, 840, 900] {
        let mut rt = open(scenes::attachments, (width as f32, 720.0));
        let mut shown = 0;
        for _ in 0..14 {
            let strip = rect(&rt, "attachment-strip");
            rt.pointer_move(strip[0] + 30.0, strip[1] + strip[3] / 2.0);
            for _ in 0..30 {
                rt.frame(1.0 / 60.0);
            }
            let clear = rt
                .elements()
                .into_iter()
                .find(|e| !e.exiting && e.key.as_deref() == Some("composer-clear-attachments"))
                .unwrap();
            if clear.opacity > 0.0 {
                shown += 1;
                assert!(
                    clear.rect[0] + clear.rect[2] <= strip[0] + strip[2] + 1.0,
                    "{width}: {:?} past {strip:?}",
                    clear.rect
                );
            }
            rt.wheel_xy(strip[0] + 30.0, strip[1] + strip[3] / 2.0, -90.0, 0.0);
            for _ in 0..30 {
                rt.frame(1.0 / 60.0);
            }
        }
        assert!(shown > 0, "{width}: the end of the row has it");
    }
    // Something just attached brings the end of the row along, and the key is there whole.
    let mut rt = open(scenes::attachments, (760.0, 720.0));
    rt.update(super::attachments::sync);
    // As the app does it: the file arrives and the row is told in the same tick, before it's drawn.
    rt.update(|s, tx| {
        let mut one = s.composer_files[0].clone();
        one.path.push_str("-more");
        s.composer_files.push(one);
        super::attachments::sync(s, tx);
    });
    rt.frame(0.0);
    rt.settle_all();
    let (strip, clear) = (rect(&rt, "attachment-strip"), rect(&rt, "composer-clear-attachments"));
    assert!(clear[0] >= strip[0] && clear[0] + clear[2] <= strip[0] + strip[2] + 1.0, "{clear:?} in {strip:?}");
}

#[test]
fn a_full_box_leaves_the_chat_its_room() {
    for (size, scene) in [
        ((1100.0, 720.0), scenes::full as fn(&mut Molly)),
        ((480.0, 420.0), scenes::full),
        ((480.0, 420.0), scenes::long_text),
        ((1100.0, 720.0), scenes::full_pane),
    ] {
        let mut rt = open(scene, size);
        // The page's height is known from the frame before.
        rt.frame(0.0);
        rt.settle_all();
        let (page, surface) = (rect(&rt, "main"), rect(&rt, "composer-surface"));
        assert!(surface[1] - page[1] >= page[3] * 0.25, "{size:?}: the box {surface:?} leaves too little of {page:?}");
        assert!(rect(&rt, "composer-input")[3] >= 2.0 * 22.0, "{size:?}: two lines to write in");
    }
    // A short message takes what it needs and no more.
    let rt = open(scenes::one_attachment, (480.0, 420.0));
    assert!(rect(&rt, "composer-input")[3] < 40.0);
}

#[test]
fn an_empty_box_doesnt_say_to_write_a_message_when_the_pointer_rests_on_send() {
    let mut rt = open(scenes::one_attachment, (1100.0, 720.0));
    rt.update(|s, _| {
        s.clear_composer_attachments();
        s.composer = rune::TextEdit::new("");
    });
    rt.settle_all();
    let [x, y, w, h] = rect(&rt, "composer-send");
    rt.pointer_move(x + w / 2.0, y + h / 2.0);
    for _ in 0..90 {
        rt.frame(1.0 / 60.0);
    }
    let send = rt.elements().into_iter().find(|e| e.key.as_deref() == Some("composer-send")).unwrap();
    assert_eq!(send.label.as_deref(), Some("Send message · Write a message first"), "a screen reader still hears why");
    assert_eq!(rt.help_tooltip().map(|(said, _)| said.to_owned()), None, "nothing over the box");
}

/// An agent goes on as its turn began. Asked to ask from now on, it still says it doesn't yet.
#[test]
fn a_turn_that_began_without_asking_says_so_until_it_ends() {
    use crate::state::Permission::{FullAccess, Supervised};
    let mut rt = open(scenes::panes, (1440.0, 900.0));
    let label = |rt: &Runtime<Molly>, key: &str| {
        rt.elements()
            .into_iter()
            .find(|e| !e.exiting && e.key.as_deref() == Some(key))
            .map(|e| e.label.or(e.text).unwrap_or_default())
    };
    rt.update(|s, _| {
        s.permission = Supervised;
        s.threads.iter_mut().find(|t| t.id == 3).unwrap().turn_access = Some((FullAccess, false));
    });
    rt.frame(0.0);
    assert_eq!(label(&rt, "pane-3-permission").as_deref(), Some("Never asks this turn"));
    rt.update(|s, _| s.focus_pane(3));
    rt.settle_all();
    rt.frame(0.0);
    assert!(
        label(&rt, "permission").is_some_and(|says| says.contains("Never asks this turn")),
        "{:?}",
        label(&rt, "permission")
    );
    // A plan's turn does its work the way it began too, once the plan is approved.
    rt.update(|s, _| s.threads.iter_mut().find(|t| t.id == 3).unwrap().turn_access = Some((FullAccess, true)));
    rt.frame(0.0);
    assert!(
        label(&rt, "permission").is_some_and(|says| says.contains("Never asks this turn")),
        "{:?}",
        label(&rt, "permission")
    );
    rt.update(|s, _| s.agents.close(3));
    rt.settle_all();
    rt.frame(0.0);
    assert!(!drawn(&rt, "permission") && !drawn(&rt, "pane-3-permission"), "it asks first now");
}

#[test]
fn a_chat_beside_the_open_one_says_the_mode_of_an_agent_with_its_own() {
    use crate::thread::{Choice, Control, ControlKind};
    let mut rt = open(scenes::panes, (1440.0, 900.0));
    rt.update(|s, _| {
        s.permission = crate::state::Permission::Supervised;
        let t = s.threads.iter_mut().find(|t| t.id == 3).unwrap();
        t.provider = "grok".into();
        let mode = |value: &str| Choice { value: value.into(), name: value.into(), description: String::new() };
        t.controls = vec![Control {
            id: "mode".into(),
            name: "Mode".into(),
            kind: ControlKind::Mode,
            current: "Yolo".into(),
            choices: vec![mode("Ask"), mode("Yolo")],
            boolean: false,
        }];
    });
    rt.frame(0.0);
    assert!(
        rt.elements()
            .iter()
            .any(|e| e.key.as_deref() == Some("pane-3-permission") && e.text.as_deref() == Some("Yolo"))
    );
}

/// Beside the side panel, and in a small window, what the agent may do alone is said whole, and
/// everything on the box can still be pressed.
#[test]
fn in_the_narrowest_boxes_an_agents_own_mode_covers_nothing() {
    use crate::thread::{Choice, Control, ControlKind};
    for (w, panel) in [(340.0, false), (400.0, false), (800.0, true), (860.0, true), (930.0, true)] {
        let mut rt = open(scenes::long_model, (w, 700.0));
        rt.update(|s, _| {
            let at = s.active_thread;
            let t = s.threads.iter_mut().find(|t| Some(t.id) == at).unwrap();
            t.provider = "grok".into();
            let mode = |value: &str| Choice { value: value.into(), name: value.into(), description: String::new() };
            t.controls = vec![Control {
                id: "mode".into(),
                name: "Mode".into(),
                kind: ControlKind::Mode,
                current: "Bypass permissions".into(),
                choices: vec![mode("Ask"), mode("Bypass permissions")],
                boolean: false,
            }];
            if panel {
                s.rail.toggle();
            }
        });
        rt.frame(0.0);
        rt.settle_all();
        rt.frame(0.0);
        let (mode, model) = (rect(&rt, "composer-mode"), rect(&rt, "composer-model"));
        assert!(model[2] >= 28.0, "{w}: {model:?}");
        assert!(
            mode[0] + mode[2] <= model[0] + 0.5 || mode[1] + mode[3] <= model[1] + 0.5,
            "{w}: {mode:?} over {model:?}"
        );
    }
}

#[test]
fn in_the_narrowest_boxes_the_permission_is_said_and_covers_nothing() {
    use crate::state::Permission::{self, AcceptEdits, Auto, FullAccess, Supervised};
    let sizes = [
        (340.0, false),
        (360.0, false),
        (400.0, false),
        (480.0, false),
        (800.0, true),
        (860.0, true),
        (930.0, true),
        (940.0, true),
        (1000.0, true),
        (1100.0, true),
    ];
    let begun: [(Permission, Option<Permission>); 4] =
        [(FullAccess, None), (AcceptEdits, None), (Auto, None), (Supervised, Some(FullAccess))];
    for (asked, began) in begun {
        for scene in [scenes::running as fn(&mut Molly), scenes::long_model, scenes::worktree] {
            for (w, panel) in sizes {
                let mut rt = open(scene, (w, 700.0));
                rt.update(|s, _| {
                    s.permission = asked;
                    s.mode = InteractionMode::Chat;
                    if let Some(id) = s.active_thread.filter(|_| began.is_some()) {
                        s.agents.scene_turn(id, "claude");
                    }
                    if let Some(t) = s.threads.iter_mut().find(|t| Some(t.id) == s.active_thread) {
                        t.turn_access = began.map(|may| (may, false));
                    }
                    if panel {
                        s.rail.toggle();
                    }
                });
                rt.frame(0.0);
                rt.settle_all();
                rt.frame(0.0);
                let keys: Vec<_> = [
                    "composer-add",
                    "permission",
                    "composer-model",
                    "composer-effort",
                    "composer-stop",
                    "composer-send",
                ]
                .into_iter()
                .filter(|key| drawn(&rt, key))
                .map(|key| (key, rect(&rt, key)))
                .collect();
                let at = format!("{asked:?} after {began:?} at {w}, panel {panel}: {keys:?}");
                assert!(keys.iter().all(|(_, [_, _, w, _])| *w >= 28.0), "{at}");
                let apart = |a: [f32; 4], b: [f32; 4]| {
                    a[0] + a[2] <= b[0] + 0.5
                        || b[0] + b[2] <= a[0] + 0.5
                        || a[1] + a[3] <= b[1] + 0.5
                        || b[1] + b[3] <= a[1] + 0.5
                };
                for (n, a) in keys.iter().enumerate() {
                    assert!(keys[n + 1..].iter().all(|b| apart(a.1, b.1)), "{at}");
                }
                {
                    let (surface, says) = (rect(&rt, "composer-surface"), rect(&rt, "permission"));
                    assert!(says[0] >= surface[0] && says[0] + says[2] <= surface[0] + surface[2], "{at}");
                    assert!(says[2] >= 90.0, "in words: {at}");
                }
            }
        }
    }
}

/// A new chat's folder keeps its whole name for as long as the row has room for it.
#[test]
fn a_folders_name_isnt_cut_beside_empty_room() {
    for long in [false, true] {
        let (mut whole, mut named) = (0.0, 0.0);
        for w in [1240, 900, 880, 860, 840, 820, 790, 760, 740, 730, 640, 620, 600, 580] {
            let mut rt = open(scenes::new_chat_company, (w as f32, 700.0));
            rt.update(|s, _| {
                s.threads.clear();
                s.projects[0].name = "garden-app".into();
                if long {
                    s.choose_model("claude-opus-5-5");
                }
                s.permission = crate::state::Permission::Supervised;
            });
            rt.frame(0.0);
            rt.settle_all();
            rt.frame(0.0);
            let (place, copy, model) =
                (rect(&rt, "launch-project"), rect(&rt, "launch-own-copy"), rect(&rt, "composer-model"));
            if whole == 0.0 {
                (whole, named) = (place[2], model[2]);
            }
            let free = model[0] - copy[0] - copy[2];
            assert!(free >= 0.0, "{w}: the model is clear of the switch");
            assert!(
                place[2] <= 28.0 || model[2] >= named - 0.5,
                "{w}: the model is cut to {} of {named} for the folder",
                model[2]
            );
            assert!(
                place[2] >= whole || free <= whole - place[2] + 40.0,
                "{w}: {} of {whole} with {free} free",
                place[2]
            );
        }
    }
}

#[test]
fn a_chat_and_its_box_share_one_pair_of_edges() {
    let edges = |rt: &Runtime<Molly>, key: &str| {
        let [x, _, w, _] = rect(rt, key);
        (x, x + w)
    };
    for size in [(1240.0, 780.0), (760.0, 640.0), (480.0, 640.0)] {
        let rt = open(scenes::attachments, size);
        let (chat, surface, page) = (edges(&rt, "timeline"), edges(&rt, "composer-surface"), edges(&rt, "main"));
        let margin = theme::SETTINGS_PAD;
        assert_eq!((chat.0 + margin, chat.1 - margin), surface, "{size:?}: the words and the box");
        assert!(surface.0 - page.0 >= margin && page.1 - surface.1 >= margin, "{size:?}: {surface:?} in {page:?}");
        // Its mark is 13pt wide in a 28pt button.
        let (plus, words) = (edges(&rt, "composer-add").0 + 7.5, edges(&rt, "composer-input").0 + theme::GUTTER);
        assert!((plus - words).abs() <= 1.0, "{size:?}: the plus at {plus}, the words at {words}");
        assert_eq!(edges(&rt, "composer-files").0, words, "{size:?}: attached files");
    }
}

/// Each chat has its own answer to when its agent asks, so each box says its own: the open chat's,
/// the ones beside it, and the one the next chat starts with.
#[test]
fn every_box_says_what_its_own_chat_may_do_without_asking() {
    use crate::state::Permission::{FullAccess, Supervised};
    let mut rt = open(scenes::panes, (1440.0, 900.0));
    // The third is at work; the fourth's agent may only read, whatever the answer.
    let says = |rt: &Runtime<Molly>| {
        [1, 2, 3].map(|id| {
            let key = if rt.state.active_thread == Some(id) {
                "permission".to_owned()
            } else {
                format!("pane-{id}-permission")
            };
            drawn(rt, &key)
        })
    };
    for (first, second) in [(FullAccess, Supervised), (Supervised, FullAccess)] {
        for open in [1, 2] {
            for usual in [Supervised, FullAccess] {
                rt.update(|s, _| {
                    s.permission = usual;
                    for (id, asks) in [(1, first), (2, second), (3, Supervised)] {
                        s.set_asks(Some(id), asks);
                    }
                    s.focus_pane(open);
                });
                rt.settle_all();
                rt.frame(0.0);
                assert_eq!(
                    says(&rt),
                    [first == FullAccess, second == FullAccess, false],
                    "chat {open} open, new chats {usual:?}"
                );
            }
        }
    }
    // The next chat's box says how it starts, not how the last one did.
    for (usual, pick, says) in [
        (Supervised, None, false),
        (FullAccess, None, true),
        (FullAccess, Some(Supervised), false),
        (Supervised, Some(FullAccess), true),
    ] {
        rt.update(|s, _| {
            s.permission = usual;
            s.start_new_chat();
            s.new_chat_asks = pick;
        });
        rt.settle_all();
        rt.frame(0.0);
        assert_eq!(drawn(&rt, "permission"), says, "new chats {usual:?}, this one {pick:?}");
    }
}

/// The plus says when the open chat's agent asks, not how new chats start.
#[test]
fn the_plus_says_when_this_chats_agent_asks() {
    use crate::state::{
        ComposerMenuKind, Overlay,
        Permission::{FullAccess, Supervised},
    };
    let mut rt = open(scenes::one_attachment, (1100.0, 720.0));
    rt.update(|s, _| {
        crate::tests::agents_on(s);
        s.permission = FullAccess;
        s.set_asks(s.active_thread, Supervised);
        s.overlay = Some(Overlay::ComposerMenu(ComposerMenuKind::Add));
    });
    rt.settle_all();
    rt.frame(0.0);
    let row = rt.elements().into_iter().find(|e| !e.exiting && e.key.as_deref() == Some("permission")).unwrap();
    assert_eq!(row.label.as_deref(), Some("When agents ask · Asks first"));
}

#[test]
fn chats_side_by_side_start_their_words_on_the_same_line() {
    let rt = open(scenes::full_pane, (1240.0, 780.0));
    let inset = |words: &str, surface: &str| rect(&rt, words)[0] - rect(&rt, surface)[0];
    let other =
        rt.state.panes.tree.as_ref().unwrap().ids().into_iter().find(|&id| Some(id) != rt.state.active_thread).unwrap();
    assert_eq!(
        inset("composer-input", "composer-surface"),
        inset(&format!("pane-{other}-composer-input"), &format!("pane-{other}-composer"))
    );
}

/// `open`, with the window's keys and Tab as they are in the app.
fn keyed(scene: fn(&mut Molly)) -> Runtime<Molly> {
    let size = (1240.0, 780.0);
    let mut spec = rune::AppSpec::new("Molly", size, crate::tests::hermetic, crate::shell::view);
    spec.on_key = Some(crate::shell::on_key);
    spec.poll = Some(crate::poll);
    let mut rt =
        crate::molly_app(spec).on_key_capture(crate::shell::on_key_capture).headless_runtime(size, Env::new(true, 1.0));
    rt.update(|s, _| scene(s));
    rt.frame(0.0);
    rt.settle_all();
    rt
}

/// Presses `key` with the keyboard, then says where the keyboard is.
fn return_on(rt: &mut Runtime<Molly>, key: &str) -> Option<String> {
    rt.update(|_, tx| tx.focus(key, true));
    rt.frame(0.1);
    assert_eq!(rt.presented_focus_key(), Some(key), "{key} takes the keyboard");
    press_and_rest(rt, Key::Enter);
    rt.presented_focus_key().map(str::to_owned)
}

fn press_and_rest(rt: &mut Runtime<Molly>, key: Key) {
    press(rt, key, Mods::default());
    for _ in 0..10 {
        rt.frame(0.1);
    }
}

fn writing_in(rt: &mut Runtime<Molly>, key: &str) -> bool {
    let mut there = false;
    rt.update(|_, tx| there = tx.focus_within(key));
    there
}

#[test]
fn a_key_that_goes_as_its_pressed_leaves_the_keyboard_where_it_was() {
    let mut rt = keyed(crate::chat_org::sidebar_scene);

    // One key opens Settings and closes it, and the tools' two keys take each other's place.
    let settings = |rt: &Runtime<Molly>| matches!(rt.state.route, crate::state::Route::Settings(_));
    assert_eq!(return_on(&mut rt, "sidebar-settings").as_deref(), Some("sidebar-settings"));
    assert!(settings(&rt));
    press_and_rest(&mut rt, Key::Enter);
    assert!(!settings(&rt), "a second Return closes them");
    assert_eq!(return_on(&mut rt, "rail-toggle").as_deref(), Some("rail-close"));
    press_and_rest(&mut rt, Key::Enter);
    assert!(!rt.state.rail.is_open());
    assert_eq!(rt.presented_focus_key(), Some("rail-toggle"));

    let mut rt = keyed(crate::panes::scenes::grid);
    return_on(&mut rt, "pane-close-2");
    assert_eq!(rt.state.split_chats().map(|ids| ids.len()), Some(3));
    assert!(writing_in(&mut rt, crate::browser::COMPOSER_KEY), "writing goes on in the open chat");
}

/// The key that has the keyboard, and whether it shows its ring.
fn ringed(rt: &Runtime<Molly>) -> (Option<String>, bool) {
    let on = rt.elements().into_iter().find(|e| e.focused);
    on.map_or((None, false), |e| (e.key, e.focus_visible))
}

/// A press and its release, as often as `times`, with `button`.
fn mouse(rt: &mut Runtime<Molly>, key: &str, button: rune::PointerButton, times: usize) {
    let (x, y) = rt.find(key).unwrap_or_else(|| panic!("{key} is on screen"));
    rt.pointer_move(x, y);
    for _ in 0..times {
        if button == rune::PointerButton::Primary {
            rt.pointer_down(x, y);
            rt.frame(0.02);
            rt.pointer_up(x, y);
        } else {
            rt.secondary_down(x, y);
            rt.secondary_up(x, y);
        }
        rt.frame(0.05);
    }
    for _ in 0..15 {
        rt.frame(0.1);
    }
}

#[test]
fn a_name_gives_the_keyboard_back_to_what_it_names_with_a_ring_only_for_the_keyboard() {
    use rune::PointerButton::{Primary, Secondary};
    // What was renamed, the menu row that does it, and its field.
    let names = [
        ("thread-menu-trigger", "chat-menu-rename", crate::state::RENAME_FIELD),
        ("project-1", "project-menu-rename", crate::row_actions::PROJECT_RENAME_FIELD),
    ];
    for (named, rename, field) in names {
        for end in [Key::Enter, Key::Escape] {
            for by_mouse in [false, true] {
                let mut rt = keyed(crate::chat_org::sidebar_scene);
                let chat = named != "project-1";
                if by_mouse {
                    // Keys used before it don't count.
                    press_and_rest(&mut rt, Key::Tab);
                    mouse(&mut rt, named, if chat { Primary } else { Secondary }, 1);
                    mouse(&mut rt, rename, Primary, 1);
                } else {
                    rt.update(|_, tx| tx.focus(named, true));
                    rt.frame(0.1);
                    press_and_rest(&mut rt, if chat { Key::Enter } else { Key::ContextMenu });
                    rt.update(|_, tx| tx.focus(rename, true));
                    rt.frame(0.1);
                    press_and_rest(&mut rt, Key::Enter);
                }
                assert!(writing_in(&mut rt, field), "{named}: mouse {by_mouse}");
                press(&mut rt, Key::Text("New".into()), Mods::default());
                press_and_rest(&mut rt, end.clone());
                assert_eq!(ringed(&rt), (Some(named.into()), !by_mouse), "{named} {end:?}: mouse {by_mouse}");
                let (name, was) = if chat {
                    (&rt.state.threads[0].title, "Fix the login redirect")
                } else {
                    (&rt.state.projects[0].name, "Molly")
                };
                assert_eq!(name, if end == Key::Enter { "New" } else { was });
            }
        }
    }

    // The mouse on the key in the field, however the renaming began.
    let mut rt = keyed(crate::chat_org::sidebar_scene);
    press_and_rest(&mut rt, Key::Tab);
    rt.update(|s, _| s.begin_rename(1));
    rt.frame(0.1);
    mouse(&mut rt, "rename-suggest", Primary, 1);
    assert_eq!(rt.state.renaming_thread, None);
    assert!(!ringed(&rt).1);

    // Two presses on a project's row.
    let mut rt = keyed(crate::chat_org::sidebar_scene);
    mouse(&mut rt, "project-1", Primary, 2);
    assert_eq!(rt.state.renaming_project, Some(1));
    press_and_rest(&mut rt, Key::Enter);
    assert_eq!(ringed(&rt), (Some("project-1".into()), false));
}

#[test]
fn a_waiting_message_moves_with_the_keyboard_and_leaves_it_by_the_next() {
    let mut rt = open(
        |s| {
            crate::panes::scenes::above_box(s);
            for text in ["Second", "Third"] {
                s.threads[0].followups.push(crate::drafts::Draft {
                    thread: Some(1),
                    text: text.into(),
                    ..Default::default()
                });
            }
        },
        (1240.0, 780.0),
    );
    let order = |rt: &Runtime<Molly>| rt.state.threads[0].followups.iter().map(|d| d.text.clone()).collect::<Vec<_>>();
    assert_eq!(return_on(&mut rt, "waiting-1-2-up").as_deref(), Some("waiting-1-1-up"));
    assert_eq!(order(&rt), ["Then add a clear button", "Third", "Second"]);
    press_and_rest(&mut rt, Key::Enter);
    assert_eq!(order(&rt), ["Third", "Then add a clear button", "Second"], "a second press goes on up");
    assert_eq!(rt.presented_focus_key(), Some("waiting-1-0-edit"));

    assert_eq!(return_on(&mut rt, "waiting-1-0-remove").as_deref(), Some("waiting-1-0-remove"));
    return_on(&mut rt, "waiting-1-1-remove");
    assert_eq!(order(&rt), ["Then add a clear button"]);
    assert!(writing_in(&mut rt, crate::browser::COMPOSER_KEY));

    // Beside the open chat, it's that chat's own box.
    let mut rt = open(
        |s| {
            crate::panes::scenes::grid(s);
            crate::tests::agents_on(s);
            let waits = crate::drafts::Draft { thread: Some(2), text: "Second".into(), ..Default::default() };
            s.threads[1].followups.push(waits);
        },
        (1240.0, 780.0),
    );
    return_on(&mut rt, "waiting-2-0-remove");
    assert!(rt.state.threads[1].followups.is_empty());
    assert!(writing_in(&mut rt, "pane-2-composer-input"));

    // In a chat's own window, it's that window's.
    let mut s = crate::tests::hermetic();
    crate::panes::scenes::above_box(&mut s);
    s.detached.insert("chat-1".into(), 1);
    let mut rt = Runtime::new(s, crate::pages::chat::detached_view, (820.0, 720.0), Env::new(true, 1.0));
    rt.set_window_key(Some("chat-1"));
    rt.frame(0.0);
    rt.settle_all();
    rt.update(|_, tx| tx.focus("waiting-1-0-remove", true));
    rt.frame(0.1);
    press_and_rest(&mut rt, Key::Text(" ".into()));
    assert!(rt.state.threads[0].followups.is_empty());
    assert!(writing_in(&mut rt, "detached-composer-input"));
}

#[test]
fn return_presses_what_the_keyboard_is_on_in_a_chats_own_window() {
    let mut s = crate::tests::hermetic();
    crate::panes::scenes::above_box(&mut s);
    s.detached.insert("chat-1".into(), 1);
    let mut rt = Runtime::new(s, crate::pages::chat::detached_view, (820.0, 720.0), Env::new(true, 1.0));
    rt.set_window_key(Some("chat-1"));
    rt.frame(0.0);
    rt.settle_all();
    return_on(&mut rt, "waiting-1-0-remove");
    assert!(rt.state.threads[0].followups.is_empty());
}

/// Whether all of `key` lies in the pane of chat `id`.
fn in_pane(rt: &Runtime<Molly>, key: &str, id: usize) -> bool {
    let ([_, y, _, h], [_, top, _, room]) = (rect(rt, key), rect(rt, &format!("pane-body-{id}")));
    y >= top - 0.5 && y + h <= top + room + 0.5
}

#[test]
fn a_box_with_more_on_it_than_its_low_pane_holds_can_still_be_sent() {
    let mut rt = open(scenes::full_pane, (1240.0, 780.0));
    rt.set_system_text_scale(2.0);
    for _ in 0..4 {
        rt.frame(0.1);
    }
    rt.settle_all();
    assert_eq!(rt.state.split_chats().map(|ids| ids.len()), Some(4));
    // The open chat's, and one beside it.
    assert!(in_pane(&rt, "composer-send", 1));
    assert!(in_pane(&rt, "pane-2-composer-send", 2));
}

#[test]
fn tab_brings_all_it_reaches_into_sight_where_the_box_scrolls_with_its_chat() {
    for scene in [crate::panes::scenes::grid as fn(&mut Molly), super::ask_scenes::pictures] {
        let mut rt = open(scene, (1240.0, 780.0));
        rt.set_system_text_scale(2.0);
        for _ in 0..4 {
            rt.frame(0.1);
        }
        rt.settle_all();
        rt.update(|_, tx| tx.focus("thread-menu-trigger", true));
        rt.frame(0.1);
        let mut fields = 0;
        for _ in 0..40 {
            press_and_rest(&mut rt, Key::Tab);
            let on = rt.elements().into_iter().find(|e| e.focused).expect("something has the keyboard");
            // All of it, or as much of something taller as a pane holds.
            assert!(on.visible[3] >= on.rect[3].min(20.0), "{} is out of sight", on.path);
            fields += usize::from(on.path.contains("composer-input"));
        }
        assert!(fields > 0, "Tab came by a message field");
    }
}

#[test]
fn a_low_pane_keeps_the_keyboard_as_its_box_grows() {
    let mut rt = open(scenes::panes, (1240.0, 440.0));
    // Whether the box is at the end of what scrolls, or under it.
    let scrolls = |rt: &Runtime<Molly>| {
        let send = rt.elements().into_iter().find(|e| !e.exiting && e.key.as_deref() == Some("composer-send"));
        send.unwrap().path.contains("timeline-wrap-1")
    };
    assert!(!scrolls(&rt));
    rt.update(|_, tx| tx.focus(crate::browser::COMPOSER_KEY, true));
    for line in 1..=4 {
        press(&mut rt, Key::Text(format!("line {line}")), Mods::default());
        press(&mut rt, Key::Enter, Mods { shift: true, ..Mods::default() });
        rt.settle_all();
        assert!(writing_in(&mut rt, crate::browser::COMPOSER_KEY), "after line {line}");
        assert!(in_pane(&rt, "composer-send", 1), "after line {line}");
    }
    assert!(scrolls(&rt), "it grew past the room beside its chat");
    assert_eq!(rt.state.composer.text, "line 1\nline 2\nline 3\nline 4\n");
}

#[test]
fn opening_the_list_of_the_work_leaves_the_box_where_it_was_in_a_low_pane() {
    let mut rt = open(super::trail_scenes::team_split, (1240.0, 780.0));
    rt.set_system_text_scale(2.0);
    for _ in 0..4 {
        rt.frame(0.1);
    }
    rt.settle_all();
    let send = "pane-4-composer-find-agent";
    let was = rect(&rt, send);
    return_on(&mut rt, "progress-line-4");
    rt.settle_all();
    assert!(rt.state.threads.iter().any(|t| t.id == 4 && t.panel == Some(RunPanel::Progress)), "the list is open");
    assert_eq!(rect(&rt, send), was);
}

#[test]
fn a_link_is_pasted_where_its_field_opened_and_the_message_goes_on_after() {
    let (url, message) = ("https://github.com/acme/molly/issues/3", "Fix this ");
    // How the field is left, and how many links the chat has then.
    for (leave, links) in [("Return", 2), ("chat-link-ok", 2), ("Escape", 1), ("chat-link-cancel", 1)] {
        let mut rt = keyed(|s| {
            crate::sidebar::chats_scene(s, 3);
            // Nothing asks GitHub.
            s.defer_jobs();
        });
        let chat = rt.state.active_thread.unwrap();
        let linked = |rt: &Runtime<Molly>| rt.state.threads.iter().find(|t| t.id == chat).unwrap().links.len();
        assert_eq!(linked(&rt), 1);
        rt.update(|_, tx| tx.focus(crate::browser::COMPOSER_KEY, false));
        rt.frame(0.1);
        press(&mut rt, Key::Text(message.into()), Mods::default());
        mouse(&mut rt, "chat-link-open", rune::PointerButton::Primary, 1);
        press(&mut rt, Key::Text(url.into()), Mods::default());
        assert_eq!((rt.state.link_input.text.as_str(), rt.state.composer.text.as_str()), (url, message));
        match leave {
            "Return" => press_and_rest(&mut rt, Key::Enter),
            "Escape" => press_and_rest(&mut rt, Key::Escape),
            key => mouse(&mut rt, key, rune::PointerButton::Primary, 1),
        }
        assert!(!drawn(&rt, "chat-link-input"), "{leave} shuts the field");
        assert_eq!(linked(&rt), links, "{leave}");
        press(&mut rt, Key::Text("next".into()), Mods::default());
        assert_eq!(rt.state.composer.text, "Fix this next", "{leave}");
        assert!(rt.state.link_input.text.is_empty());
    }
}

#[test]
fn a_link_begun_in_one_chat_never_goes_to_another() {
    let mut rt = keyed(|s| {
        crate::sidebar::chats_scene(s, 3);
        s.defer_jobs();
    });
    let links = |rt: &Runtime<Molly>| rt.state.threads.iter().map(|t| t.links.len()).collect::<Vec<_>>();
    let was = links(&rt);
    let other = rt.state.sidebar_order().into_iter().find(|id| Some(*id) != rt.state.active_thread).unwrap();
    mouse(&mut rt, "chat-link-open", rune::PointerButton::Primary, 1);
    press(&mut rt, Key::Text("https://github.com/acme/molly/issues/3".into()), Mods::default());
    mouse(&mut rt, &format!("thread-{other}"), rune::PointerButton::Primary, 1);
    assert_eq!(rt.state.active_thread, Some(other));
    assert!(!drawn(&rt, "chat-link-input"), "the field belongs to the chat it opened in");
    press_and_rest(&mut rt, Key::Enter);
    assert_eq!(links(&rt), was);
}
