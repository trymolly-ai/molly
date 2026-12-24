use std::collections::BTreeSet;

use rune::{Key, Mods, Runtime};

use super::super::input::tests::{at, notes, on_board, runtime, settle, there, ui, with};
use super::super::model::{Author, End, Kind, View};
use super::super::scenes;
use super::*;
use crate::panes::Edge;
use crate::tests::{hermetic, press};
use crate::thread::ApprovalOption;

/// Where what's called `key` is in the window.
fn rect(rt: &Runtime<Molly>, key: &str) -> [f32; 4] {
    rt.elements()
        .into_iter()
        .find(|e| e.key.as_deref() == Some(key) && !e.exiting)
        .unwrap_or_else(|| panic!("{key} is drawn"))
        .rect
}

fn shows(rt: &Runtime<Molly>, key: &str) -> bool {
    rt.elements().iter().any(|e| e.key.as_deref() == Some(key) && !e.exiting)
}

fn click(rt: &mut Runtime<Molly>, key: &str) {
    rest(rt);
    let (x, y) = rt.find(key).unwrap_or_else(|| panic!("{key} is drawn"));
    rt.pointer_down(x, y);
    rt.pointer_up(x, y);
    settle(rt);
}

fn node(rt: &Runtime<Molly>, key: &str) -> serde_json::Value {
    fn find(n: &serde_json::Value, key: &str) -> Option<serde_json::Value> {
        if n.get("key").and_then(|k| k.as_str()) == Some(key) {
            return Some(n.clone());
        }
        n.get("children")?.as_array()?.iter().find_map(|c| find(c, key))
    }
    find(&rt.accessibility_json(), key).unwrap_or_else(|| panic!("a screen reader finds {key}"))
}

/// Lets everything that's moving come to rest.
fn rest(rt: &mut Runtime<Molly>) {
    for _ in 0..4 {
        rt.frame(1.0);
    }
}

fn look(rt: &mut Runtime<Molly>, v: View) {
    rt.update(|s, tx| {
        let key = s.board_key();
        s.boards.get_mut(&key).unwrap().look(v, tx);
    });
    settle(rt);
}

fn write_note(rt: &mut Runtime<Molly>) {
    rt.update(|s, tx| {
        let key = s.board_key();
        input::new_note(s, key, None, tx);
    });
    settle(rt);
}

fn agent(rt: &mut Runtime<Molly>, change: impl FnOnce(&mut Board)) {
    rt.update(|s, _| {
        s.edit_board(Some(1), Author::Agent, "Edit", change);
    });
    settle(rt);
}

const TOGGLE: Mods = Mods { cmd: true, alt: true, ctrl: !cfg!(target_os = "macos"), shift: false, logo: false };

fn toggle(rt: &mut Runtime<Molly>) {
    press(rt, Key::Command('b'), TOGGLE);
    settle(rt);
}

#[test]
fn the_colour_key_says_what_else_it_has() {
    let shape = Kind::Shape { form: Form::Box, text: "S".into() };
    let words = Kind::Text { text: "Words".into(), size: TextSize::Medium };
    let mut rt = with(vec![
        (Kind::note("n"), [0.0, 0.0, 240.0, 44.0]),
        (shape, [0.0, 100.0, 160.0, 96.0]),
        (words, [0.0, 220.0, 100.0, 24.0]),
    ]);
    for (ids, says) in [
        (&[1][..], "Color"),
        (&[2], "Color and shape"),
        (&[3], "Color and size"),
        (&[1, 2], "Color and shape"),
        (&[2, 3], "Color and style"),
    ] {
        rt.update(|s, _| s.boards.get_mut(&Some(1)).unwrap().selected = ids.iter().copied().collect());
        settle(&mut rt);
        assert_eq!(node(&rt, STYLE_KEY)["name"], says);
    }
}

// ── Getting there and back ──

#[test]
fn the_header_the_shortcut_and_the_palette_all_turn_the_page() {
    let mut rt = notes(&[[0.0, 0.0]]);
    rt.update(|s, _| s.show_board(false));
    settle(&mut rt);
    assert!(!shows(&rt, CANVAS));
    click(&mut rt, "chat-or-board");
    assert!(rt.state.board_showing() && shows(&rt, CANVAS));
    click(&mut rt, "chat-or-board");
    assert!(!shows(&rt, CANVAS));
    toggle(&mut rt);
    assert!(shows(&rt, CANVAS));
    toggle(&mut rt);
    assert!(!shows(&rt, CANVAS));
    for on in [true, false] {
        rt.update(|s, _| s.open_palette());
        settle(&mut rt);
        rt.update(|s, _| s.palette_query = rune::TextEdit::new(if on { "show the board" } else { "show the chat" }));
        settle(&mut rt);
        click(&mut rt, "cmd-board");
        assert_eq!((rt.state.board_showing(), rt.state.overlay), (on, None));
    }
}

#[test]
fn each_chat_keeps_its_own_page_and_a_new_chat_has_one_too() {
    let mut rt = notes(&[[0.0, 0.0]]);
    rt.update(|s, _| s.open_chat(2));
    settle(&mut rt);
    assert!(!shows(&rt, CANVAS), "the other chat was left in its transcript");
    rt.update(|s, _| s.start_new_chat());
    settle(&mut rt);
    toggle(&mut rt);
    assert!(rt.state.board_showing() && rt.state.active_thread.is_none());
    assert!(shows(&rt, "board-empty") && shows(&rt, "board-page-new"));
    write_note(&mut rt);
    press(&mut rt, Key::Text("Plan".into()), Mods::default());
    settle(&mut rt);
    rt.update(|s, _| s.open_chat(1));
    settle(&mut rt);
    assert!(shows(&rt, "board-page-1") && shows(&rt, &card_key(1)));
    assert!(
        matches!(&rt.state.new_board.cards[0].kind, Kind::Note { text, .. } if text == "Plan"),
        "words half written are kept"
    );
}

#[test]
fn a_split_and_other_pages_have_no_board() {
    let mut rt = notes(&[[0.0, 0.0]]);
    rt.update(|s, _| s.dock_chats(&[2], Edge::Right));
    settle(&mut rt);
    assert!(rt.state.live_tree().is_some());
    for key in [CANVAS, "chat-or-board"] {
        assert!(!shows(&rt, key), "{key}");
    }
    toggle(&mut rt);
    assert!(!rt.state.board_showing());
    rt.update(|s, _| s.close_pane(2));
    settle(&mut rt);
    assert!(shows(&rt, CANVAS), "with the chat alone again the board is back");
    rt.update(|s, _| s.route = crate::state::Route::Settings(crate::state::SettingsSection::General));
    settle(&mut rt);
    assert!(!shows(&rt, CANVAS));
    toggle(&mut rt);
    assert!(rt.state.threads[0].board.open, "and nothing turns it from there");
}

#[test]
fn one_key_goes_to_the_board_and_back_at_every_width() {
    let mut rt = notes(&[[0.0, 0.0]]);
    rt.update(|s, _| {
        s.show_board(false);
        s.rail.toggle();
    });
    for w in (560..=1400).step_by(40) {
        rt.set_viewport((w as f32, 600.0), 1.0);
        settle(&mut rt);
        assert!(shows(&rt, "chat-or-board"), "at {w}");
        rest(&mut rt);
        let [_, _, w, h] = rect(&rt, "chat-or-board");
        assert!(w >= 28.0 && h >= 28.0 && w <= 64.0, "{w} by {h}");
    }
    assert_eq!(node(&rt, "chat-or-board")["name"], "Show the board");
    click(&mut rt, "chat-or-board");
    assert!(shows(&rt, CANVAS));
    assert_eq!(node(&rt, "chat-or-board")["name"], "Show the chat");
}

// ── The page ──

#[test]
fn the_chat_box_stands_where_it_stands_in_the_chat() {
    for size in [(560.0, 480.0), (760.0, 700.0), (1240.0, 780.0), (2000.0, 1200.0)] {
        let mut rt = notes(&[[0.0, 0.0]]);
        rt.set_viewport(size, 1.0);
        rt.update(|s, _| s.show_board(false));
        settle(&mut rt);
        let there = rect(&rt, "composer");
        rt.update(|s, _| s.show_board(true));
        settle(&mut rt);
        // Only its top moves: at rest it's one line there.
        let foot = |[x, y, w, h]: [f32; 4]| [x, w, y + h];
        assert_eq!(foot(rect(&rt, "composer")), foot(there), "{size:?}");
        // With words in it, and more of them than one line.
        rt.update(|s, _| s.composer = rune::TextEdit::new("One\ntwo\nthree\nfour"));
        settle(&mut rt);
        let here = rect(&rt, "composer");
        rt.update(|s, _| s.show_board(false));
        settle(&mut rt);
        assert_eq!(rect(&rt, "composer"), here, "{size:?}");
    }
}

#[test]
fn the_chat_box_is_one_line_until_its_wanted_and_its_keys_stay_put() {
    for size in [(560.0, 480.0), (1240.0, 780.0)] {
        let mut rt = notes(&[[0.0, 0.0]]);
        rt.update(|s, _| crate::tests::agents_on(s));
        rt.set_viewport(size, 1.0);
        rest(&mut rt);
        let keys = |rt: &Runtime<Molly>| ["composer-add", "composer-send"].map(|key| rect(rt, key));
        let foot = |rt: &Runtime<Molly>| {
            let [_, y, _, h] = rect(rt, "composer");
            y + h
        };
        let (line, stay, end) = (rect(&rt, "composer")[3], keys(&rt), foot(&rt));
        assert!(line < 50.0 && !shows(&rt, "permission") && !shows(&rt, "composer-model"), "{size:?}: {line}");
        let whole = |rt: &Runtime<Molly>| {
            assert!(rect(rt, "composer")[3] > line + 20.0 && shows(rt, "composer-model"), "{size:?}");
            assert_eq!((keys(rt), foot(rt)), (stay, end), "{size:?}");
        };

        let glide = |rt: &mut Runtime<Molly>| {
            settle(rt);
            for _ in 0..10 {
                rt.frame(0.1);
            }
        };

        // A press in it brings the rest, and one on the page puts that away.
        click(&mut rt, crate::browser::COMPOSER_KEY);
        glide(&mut rt);
        whole(&rt);
        rt.update(|_, tx| assert!(tx.focus_within(crate::browser::COMPOSER_KEY)));
        let away = |rt: &mut Runtime<Molly>| {
            let page = rect(rt, CANVAS);
            let (x, y) = (page[0] + 12.0, page[1] + page[3] / 2.0);
            rt.pointer_down(x, y);
            rt.pointer_up(x, y);
            settle(rt);
            glide(rt);
            assert!(on_board(rt));
        };
        away(&mut rt);
        assert_eq!((rect(&rt, "composer")[3], keys(&rt)), (line, stay), "{size:?}");

        // What's written stays in sight.
        click(&mut rt, crate::browser::COMPOSER_KEY);
        press(&mut rt, Key::Text("Hello".into()), Mods::default());
        away(&mut rt);
        whole(&rt);
    }
}

#[test]
fn the_chat_box_is_one_line_again_once_a_message_went() {
    let mut rt = notes(&[[0.0, 0.0]]);
    rt.update(|s, _| crate::tests::agents_on(s));
    rest(&mut rt);
    let line = rect(&rt, "composer")[3];
    let glide = |rt: &mut Runtime<Molly>| {
        settle(rt);
        for _ in 0..10 {
            rt.frame(0.1);
        }
    };
    let writes = |rt: &mut Runtime<Molly>| {
        let mut on = false;
        rt.update(|_, tx| on = tx.focus_within(crate::browser::COMPOSER_KEY));
        on
    };
    click(&mut rt, crate::browser::COMPOSER_KEY);
    press(&mut rt, Key::Text("Shorter".into()), Mods::default());
    glide(&mut rt);
    assert!(rect(&rt, "composer")[3] > line + 20.0);
    press(&mut rt, Key::Enter, Mods::default());
    glide(&mut rt);
    assert_eq!((rt.state.composer.text.as_str(), rect(&rt, "composer")[3]), ("", line));
    // The keyboard is still in it: the next letter goes on, and brings the rest.
    assert!(writes(&mut rt));
    press(&mut rt, Key::Text("And".into()), Mods::default());
    glide(&mut rt);
    assert!(rt.state.composer.text == "And" && rect(&rt, "composer")[3] > line + 20.0);
    // So does a press.
    press(&mut rt, Key::Enter, Mods::default());
    glide(&mut rt);
    assert_eq!(rect(&rt, "composer")[3], line);
    click(&mut rt, crate::browser::COMPOSER_KEY);
    glide(&mut rt);
    assert!(writes(&mut rt) && rect(&rt, "composer")[3] > line + 20.0);
}

#[test]
fn the_line_says_when_an_agent_may_act_without_asking() {
    use crate::state::Permission;
    for size in [(560.0, 480.0), (1240.0, 780.0)] {
        let mut rt = notes(&[[0.0, 0.0]]);
        rt.update(|s, _| crate::tests::agents_on(s));
        rt.set_viewport(size, 1.0);
        rest(&mut rt);
        let line = rect(&rt, "composer")[3];
        assert!(!shows(&rt, "permission"), "one that asks first has nothing to say");
        for may in [Permission::AcceptEdits, Permission::FullAccess] {
            rt.update(|s, _| s.permission = may);
            settle(&mut rt);
            let [words, says, send] =
                [crate::browser::COMPOSER_KEY, "permission", "composer-send"].map(|key| rect(&rt, key));
            assert!(
                words[0] + words[2] <= says[0] + 1.0 && says[0] + says[2] <= send[0],
                "{size:?}: {words:?} {says:?} {send:?}"
            );
            assert!(says[2] > 60.0, "in words, not a picture: {says:?}");
            assert_eq!(rect(&rt, "composer")[3], line, "{size:?}");
        }

        // It opens the chat's own list, and the box stays the line it was, before and after.
        click(&mut rt, "permission");
        settle(&mut rt);
        assert!(shows(&rt, "popover-permission"));
        assert_eq!(rect(&rt, "composer")[3], line, "{size:?}");
        click(&mut rt, "perm-supervised");
        settle(&mut rt);
        for _ in 0..10 {
            rt.frame(0.1);
        }
        assert_eq!(rt.state.asks(rt.state.active_thread), Permission::Supervised);
        assert!(!shows(&rt, "popover-permission") && !shows(&rt, "permission"));
        assert_eq!(rect(&rt, "composer")[3], line, "{size:?}");
    }
}

#[test]
fn the_line_says_what_a_message_is_about() {
    // The way to an agent, where there is none, is wider than the send key.
    for (found, end) in [(true, "composer-send"), (false, "composer-find-agent")] {
        let mut rt = notes(&[[0.0, 0.0]]);
        if found {
            rt.update(|s, _| crate::tests::agents_on(s));
        }
        rt.update(|s, _| {
            s.boards.get_mut(&Some(1)).unwrap().selected = BTreeSet::from([1]);
        });
        settle(&mut rt);
        let apart = |rt: &Runtime<Molly>| {
            let [words, about, end] = [crate::browser::COMPOSER_KEY, "composer-on-line", end].map(|key| rect(rt, key));
            assert!(
                words[0] + words[2] <= about[0] + 1.0 && about[0] + about[2] <= end[0],
                "{words:?} {about:?} {end:?}"
            );
        };
        apart(&rt);
        // A long name gives way first: the words before it stay on their one line.
        agent(&mut rt, |b| b.get_mut(1).unwrap().kind = Kind::note("Ask Mum about the opening hours of the shop"));
        // As the box writes them, inside its padding.
        let asks =
            rune::text::advance("Ask about this", crate::theme::kit(false, false).ty.body) + 2.0 * crate::theme::GUTTER;
        for w in (560..=1240).step_by(20) {
            rt.set_viewport((w as f32, 780.0), 1.0);
            settle(&mut rt);
            apart(&rt);
            let room = rect(&rt, crate::browser::COMPOSER_KEY)[2];
            assert!(room >= asks, "at {w}: {room} for {asks}");
        }
        click(&mut rt, "composer-about-off");
        assert!(!shows(&rt, "composer-on-line") && ui(&rt).selected.is_empty());
    }
}

#[test]
fn pressing_what_a_message_is_about_leaves_the_keyboard_in_the_message() {
    for key in ["composer-about", "composer-about-off"] {
        let mut rt = notes(&[[0.0, 0.0]]);
        rt.update(|s, _| {
            s.boards.get_mut(&Some(1)).unwrap().selected = BTreeSet::from([1]);
        });
        settle(&mut rt);
        click(&mut rt, key);
        settle(&mut rt);
        rt.ime(rune::Ime::Commit("Text her".into()));
        settle(&mut rt);
        assert_eq!(rt.state.composer.text, "Text her", "{key}");
    }
}

#[test]
fn the_cards_run_behind_the_chat_box_and_presses_beside_it_are_the_boards() {
    let mut rt = notes(&[[0.0, 0.0]]);
    let (page, dock) = (rect(&rt, CANVAS), rect(&rt, "composer"));
    assert!(
        (page[1] + page[3] - (dock[1] + dock[3])).abs() < 40.0 && page[1] + page[3] > dock[1] + dock[3],
        "the page goes to the foot of the window"
    );
    let beside = (dock[0] - 60.0, dock[1] + dock[3] / 2.0);
    assert!(beside.0 > page[0]);
    let was = ui(&rt).view();
    rt.wheel_xy(beside.0, beside.1, -20.0, 0.0);
    rt.frame(0.0);
    assert_eq!(ui(&rt).view().x, was.x + 20.0);
    rt.frame(1.0);
    rt.pointer_down(beside.0, beside.1);
    rt.pointer_up(beside.0, beside.1);
    settle(&mut rt);
    assert!(on_board(&mut rt));
}

#[test]
fn a_board_opens_where_it_was_left_or_on_everything() {
    let mut rt = notes(&[[0.0, 0.0], [500.0, 200.0]]);
    let v = View { scale: 0.5, x: 321.0, y: 123.0 };
    look(&mut rt, v);
    assert_eq!(rt.state.threads[0].board.view, Some(v), "kept with the chat");
    // A new run knows only what was saved.
    rt.update(|s, _| {
        s.boards.clear();
    });
    settle(&mut rt);
    assert_eq!(ui(&rt).view(), v);

    rt.update(|s, _| {
        s.boards.clear();
        s.threads[0].board.view = None;
    });
    settle(&mut rt);
    let seen = ui(&rt).seen();
    for c in &rt.state.threads[0].board.cards {
        assert!(model::contains(seen, [c.x, c.y]) && model::contains(seen, [c.x + c.w, c.y + c.h]));
    }

    // Where all of it would be too small to read it opens on its beginning, and says what else is new.
    rt.update(|s, _| {
        s.boards.clear();
        s.threads[0].board.view = None;
    });
    agent(&mut rt, |b| {
        b.add(Kind::note("Away"), [5_000.0, 0.0, 240.0, 44.0], Author::Agent);
    });
    settle(&mut rt);
    assert!(model::contains(ui(&rt).seen(), [0.0, 0.0]) && ui(&rt).view().scale > 0.8);
    assert_eq!(node(&rt, "board-news")["name"], "1 new note");

    // An empty board keeps no place: the first note comes to the middle.
    rt.update(|s, _| {
        s.open_chat(2);
        s.show_board(true);
    });
    settle(&mut rt);
    look(&mut rt, View { scale: 0.4, x: 9_000.0, y: 0.0 });
    assert_eq!(rt.state.threads[1].board.view, None);
}

#[test]
fn looking_somewhere_unreal_opens_somewhere_real() {
    let mut rt = notes(&[[0.0, 0.0]]);
    rt.update(|s, _| {
        s.boards.clear();
        s.threads[0].board.view = Some(View { scale: 0.0, x: 0.0, y: 0.0 });
    });
    settle(&mut rt);
    let v = ui(&rt).view();
    assert!(v.scale >= ZOOM[0] && v.x.is_finite() && v.y.is_finite(), "{v:?}");
}

#[test]
fn a_new_window_size_keeps_the_middle_in_the_middle() {
    let mut rt = notes(&[[0.0, 0.0]]);
    look(&mut rt, View { scale: 1.5, x: 210.0, y: 95.0 });
    for size in [(760.0, 700.0), (2000.0, 1200.0), (560.0, 480.0), (1240.0, 780.0)] {
        rt.set_viewport(size, 1.0);
        settle(&mut rt);
        let v = ui(&rt).view();
        assert!((v.x - 210.0).abs() < 0.5 && (v.y - 95.0).abs() < 0.5 && v.scale == 1.5, "{size:?}: {v:?}");
    }
}

#[test]
fn the_page_draws_past_its_edges_and_builds_again_only_there() {
    let mut s = hermetic();
    scenes::many(&mut s);
    let mut rt = runtime(s);
    rt.check_live_only(false);
    let all = rt.state.threads[0].board.cards.len();
    let count = |rt: &Runtime<Molly>| {
        rt.elements().iter().filter(|e| e.key.as_deref().is_some_and(|k| k.starts_with("board-place-"))).count()
    };
    assert_eq!(all, 300);
    assert!(count(&rt) < 150, "{} of them are near enough to draw", count(&rt));
    let (x, y) = rt.find(CANVAS).unwrap();
    let built = rt.stats.rebuilds;
    for _ in 0..40 {
        rt.wheel_xy(x, y - 200.0, -10.0, -4.0);
        rt.frame(1.0 / 60.0);
    }
    assert_eq!(rt.stats.rebuilds, built, "400 points of panning build nothing");
    for _ in 0..200 {
        rt.wheel_xy(x, y - 200.0, -10.0, -4.0);
        rt.frame(1.0 / 60.0);
    }
    let more = rt.stats.rebuilds - built;
    assert!((1..=8).contains(&more), "2400 points take a few: {more}");
    let seen = ui(&rt).seen();
    for c in rt.state.threads[0].board.cards.iter().filter(|c| model::overlaps(seen, c.rect())) {
        assert!(shows(&rt, &card_key(c.id)), "nothing in sight is missing");
    }
}

#[test]
fn undo_and_redo_come_and_go_without_moving_another_key() {
    let mut rt = notes(&[[0.0, 0.0]]);
    look(&mut rt, View { scale: 1.5, x: 0.0, y: 0.0 });
    rest(&mut rt);
    let (add, zoom) = (rect(&rt, ADD_KEY), rect(&rt, "board-zoom"));
    assert!(!shows(&rt, "board-undo") && !shows(&rt, "board-redo"));
    rt.update(|s, _| {
        s.edit_board(Some(1), Author::You, "Move", |b| b.shift(&BTreeSet::from([1]), 8.0, 0.0));
    });
    settle(&mut rt);
    assert_eq!((rect(&rt, ADD_KEY), rect(&rt, "board-zoom")), (add, zoom));
    rest(&mut rt);
    let undo = rect(&rt, "board-undo");
    assert!(!shows(&rt, "board-redo"), "nothing was taken back");
    click(&mut rt, "board-undo");
    rest(&mut rt);
    let redo = rect(&rt, "board-redo");
    assert!(
        add[0] + add[2] <= zoom[0] + 0.1 && zoom[0] + zoom[2] <= undo[0] + 0.1 && undo[0] + undo[2] <= redo[0] + 0.1,
        "{undo:?}, {redo:?}, {zoom:?}, {add:?}"
    );
    assert!([undo, redo].iter().all(|key| key[2] >= 27.9 && key[3] >= 27.9), "{undo:?} {redo:?}");
    assert_eq!(rt.state.threads[0].board.cards[0].x, 0.0);
    assert_eq!(rect(&rt, "board-undo"), undo, "Undo stays, so Redo never comes under the pointer");
    click(&mut rt, "board-redo");
    assert_eq!(rt.state.threads[0].board.cards[0].x, 8.0);
}

#[test]
fn the_zoom_says_how_large_and_its_menu_shows_everything() {
    let mut rt = notes(&[[0.0, 0.0], [2_000.0, 1_000.0]]);
    rest(&mut rt);
    let add = rect(&rt, ADD_KEY);
    look(&mut rt, View { scale: 2.0, x: 0.0, y: 0.0 });
    assert_eq!(node(&rt, "board-zoom")["name"], "Zoom, now 200%");
    let room = rect(&rt, "board-zoom");
    look(&mut rt, View { scale: 0.2, x: 0.0, y: 0.0 });
    assert_eq!((rect(&rt, ADD_KEY), rect(&rt, "board-zoom")), (add, room), "the numbers keep their room");
    click(&mut rt, "board-zoom");
    assert_eq!(rt.state.overlay, Some(Overlay::BoardZoom));
    click(&mut rt, "board-zoom-all");
    let seen = ui(&rt).seen();
    assert!(model::contains(seen, [0.0, 0.0]) && model::contains(seen, [2_240.0, 1_044.0]), "{seen:?}");
}

#[test]
fn a_board_at_a_size_to_read_says_nothing_of_its_zoom() {
    let mut rt = notes(&[[0.0, 0.0]]);
    rest(&mut rt);
    let add = rect(&rt, ADD_KEY);
    for scale in [1.0, 0.86] {
        look(&mut rt, View { scale, x: 0.0, y: 0.0 });
        assert!(!shows(&rt, "board-zoom"), "{scale}");
    }
    look(&mut rt, View { scale: 0.8, x: 0.0, y: 0.0 });
    assert_eq!(node(&rt, "board-zoom")["name"], "Zoom, now 80%");
    assert_eq!(rect(&rt, ADD_KEY), add, "Add stays as it comes");
    // Its menu stays under it while the zoom passes 100%.
    click(&mut rt, "board-zoom");
    look(&mut rt, View { scale: 1.0, x: 0.0, y: 0.0 });
    assert!(shows(&rt, "board-zoom"));
}

#[test]
fn everything_shown_is_clear_of_the_header_and_the_chat_box() {
    let mut rt = notes(&[[0.0, 0.0], [560.0, 0.0], [0.0, 500.0], [560.0, 500.0]]);
    for size in [(1240.0, 780.0), (760.0, 700.0), (560.0, 480.0)] {
        rt.set_viewport(size, 1.0);
        settle(&mut rt);
        rt.update(|s, tx| input::fit(s, Some(1), tx));
        there(&mut rt);
        rest(&mut rt);
        let (page, tools) = (rect(&rt, CANVAS), rect(&rt, "chat-header"));
        let foot = page[1] + page[3] - ui(&rt).dock.get();
        for id in 1..=4 {
            let card = rect(&rt, &format!("board-place-{id}"));
            assert!(!model::overlaps(card, tools), "{size:?}: {card:?} under {tools:?}");
            assert!(
                card[0] >= page[0]
                    && card[1] >= page[1]
                    && card[0] + card[2] <= page[0] + page[2]
                    && card[1] + card[3] <= foot,
                "{size:?}: {card:?} in {page:?} above {foot}"
            );
        }
    }
}

#[test]
fn the_selections_keys_stay_on_the_page_and_off_the_header() {
    let mut rt = notes(&[[0.0, 0.0]]);
    rt.update(|s, _| {
        s.boards.get_mut(&Some(1)).unwrap().selected = BTreeSet::from([1]);
    });
    for size in [(1240.0, 780.0), (560.0, 480.0)] {
        rt.set_viewport(size, 1.0);
        settle(&mut rt);
        let page = rect(&rt, CANVAS);
        let foot = page[1] + page[3] - ui(&rt).dock.get();
        for scale in [0.25, 1.0, 2.0] {
            for x in (-10..=10).map(|i| i as f32 * 80.0) {
                for y in (-10..=10).map(|i| i as f32 * 48.0) {
                    rt.update(|s, tx| s.boards.get_mut(&Some(1)).unwrap().look(View { scale, x, y }, tx));
                    rt.frame(0.0);
                    let all = rt.elements();
                    let find =
                        |key: &str| all.iter().find(|e| e.key.as_deref() == Some(key) && !e.exiting).map(|e| e.rect);
                    let (Some(keys), Some(tools)) = (find("board-keys"), find("chat-header")) else { continue };
                    assert!(
                        keys[0] >= page[0] + AWAY - 0.6 && keys[0] + keys[2] <= page[0] + page[2] - AWAY + 0.6,
                        "{size:?} {scale} {x} {y}: {keys:?} in {page:?}"
                    );
                    assert!(
                        keys[1] >= page[1] + AWAY - 0.6 && keys[1] + keys[3] <= foot + 0.6,
                        "{size:?} {scale} {x} {y}: {keys:?} above {foot}"
                    );
                    assert!(!model::overlaps(keys, tools), "{size:?} {scale} {x} {y}: {keys:?} over {tools:?}");
                }
            }
        }
    }
    look(&mut rt, View { scale: 1.0, x: 9_000.0, y: 0.0 });
    assert!(!shows(&rt, "board-keys"), "out of sight there's nothing to stand by");
}

#[test]
fn the_selections_keys_follow_the_page_as_it_pans() {
    let mut rt = notes(&[[0.0, 0.0]]);
    rt.update(|s, _| {
        s.boards.get_mut(&Some(1)).unwrap().selected = BTreeSet::from([1]);
    });
    settle(&mut rt);
    rt.check_live_only(false);
    let (was, built) = (rect(&rt, "board-keys"), rt.stats.rebuilds);
    let (x, y) = at(&rt, 500.0, 300.0);
    rt.wheel_xy(x, y, 24.0, 32.0);
    rt.frame(0.0);
    let now = rt.find("board-keys").unwrap();
    assert_eq!(rt.stats.rebuilds, built);
    assert!(
        (now.0 - (was[0] + was[2] / 2.0) - 24.0).abs() < 1.0 && (now.1 - (was[1] + was[3] / 2.0) - 32.0).abs() < 1.0
    );
}

#[test]
fn the_keys_cover_nothing_else_where_there_is_room() {
    // No room over it, and another right under it.
    let mut rt = notes(&[[0.0, 0.0], [0.0, 60.0]]);
    look(&mut rt, View { scale: 1.0, x: 400.0, y: 320.0 });
    let clear =
        |rt: &Runtime<Molly>, other: CardId| !model::overlaps(rect(rt, "board-keys"), rect(rt, &card_key(other)));
    let select = |rt: &mut Runtime<Molly>, id: CardId| {
        rt.update(move |s, _| s.boards.get_mut(&Some(1)).unwrap().selected = BTreeSet::from([id]));
        settle(rt);
        rest(rt);
    };
    select(&mut rt, 1);
    let (keys, card) = (rect(&rt, "board-keys"), rect(&rt, &card_key(1)));
    assert!(clear(&rt, 2) && clear(&rt, 1), "{keys:?} {card:?}");
    assert!(keys[0] >= card[0] + card[2], "beside it");
    // With room over it again, that's where they go.
    look(&mut rt, View { scale: 1.0, x: 400.0, y: 200.0 });
    rest(&mut rt);
    let (keys, card) = (rect(&rt, "board-keys"), rect(&rt, &card_key(1)));
    assert!(keys[1] + keys[3] <= card[1] && clear(&rt, 2));
}

#[test]
fn the_keys_leave_an_arrow_that_comes_in_over_it_to_be_seen() {
    let mut rt = notes(&[[0.0, 0.0], [0.0, 108.0]]);
    rt.update(|s, _| {
        let arrow = Kind::Arrow { from: End::Card(1), to: End::Card(2), text: String::new(), heads: Heads::End };
        s.edit_board(Some(1), Author::You, "Add arrow", |b| b.add(arrow, [0.0; 4], Author::You));
        s.boards.get_mut(&Some(1)).unwrap().selected = BTreeSet::from([2]);
    });
    look(&mut rt, View { scale: 1.0, x: 400.0, y: 200.0 });
    rest(&mut rt);
    let (keys, card) = (rect(&rt, "board-keys"), rect(&rt, &card_key(2)));
    assert!(
        keys[1] + keys[3] <= card[1] && keys[0] > card[0] + card[2] / 2.0,
        "over it still, and beside the arrow: {keys:?} {card:?}"
    );
    assert!(
        (0..4).filter(|n| shows(&rt, &format!("board-next-{n}"))).count() == 3,
        "and every side but the arrow's has its plus"
    );
}

#[test]
fn the_keys_step_aside_while_someone_writes_in_the_chat_box() {
    let mut rt = notes(&[[0.0, 0.0]]);
    click(&mut rt, &card_key(1));
    assert!(shows(&rt, "board-keys"));
    click(&mut rt, crate::browser::COMPOSER_KEY);
    settle(&mut rt);
    assert!(!shows(&rt, "board-keys") && ui(&rt).selected.contains(&1), "it's still what's meant");
    click(&mut rt, &card_key(1));
    assert!(shows(&rt, "board-keys"));
}

#[test]
fn an_empty_board_says_how_to_begin_until_something_is_on_it() {
    let mut rt = with(Vec::new());
    rest(&mut rt);
    let (say, ask, composer) = (rect(&rt, "board-empty-words"), rect(&rt, "board-ask-map"), rect(&rt, "composer"));
    let free = [rect(&rt, CANVAS), ask].map(|r| r[1]);
    assert!((say[1] + say[3] / 2.0 - (free[0] + free[1]) / 2.0).abs() < 40.0, "in the middle of what's free");
    let last = rect(&rt, "board-ask-how");
    assert!(
        ask[0] >= composer[0] && ask[0] < composer[0] + 48.0 && last[1] + last[3] <= composer[1],
        "{ask:?} and {last:?} over {composer:?}"
    );
    write_note(&mut rt);
    assert!(!shows(&rt, "board-empty") && ui(&rt).editing.is_some());
    press(&mut rt, Key::Escape, Mods::default());
    settle(&mut rt);
    assert!(shows(&rt, "board-empty"));
    assert_eq!(ui(&rt).view().scale, 1.0);
}

#[test]
fn what_an_empty_board_offers_to_ask_starts_where_the_chat_boxs_words_do() {
    let mut rt = with(Vec::new());
    rest(&mut rt);
    // Both have the same room inside.
    let starts = |rt: &Runtime<Molly>| {
        ["board-ask-map", "board-ask-how", crate::browser::COMPOSER_KEY].map(|key| rect(rt, key)[0])
    };
    let line = starts(&rt);
    assert!(line.iter().all(|x| (x - line[0]).abs() < 0.5), "beside the plus: {line:?}");
    click(&mut rt, crate::browser::COMPOSER_KEY);
    settle(&mut rt);
    rest(&mut rt);
    let whole = starts(&rt);
    assert!(whole.iter().all(|x| (x - whole[0]).abs() < 0.5) && whole[0] < line[0], "over the plus: {whole:?}");
}

#[test]
fn an_empty_board_offers_words_to_ask_an_agent_with() {
    let mut rt = with(Vec::new());
    rest(&mut rt);
    click(&mut rt, "board-ask-map");
    settle(&mut rt);
    assert_eq!(rt.state.composer.text, "Map this idea out on the board: ", "in the chat box, for you to finish");
    press(&mut rt, Key::Text("a market stall".into()), Mods::default());
    assert_eq!(rt.state.composer.text, "Map this idea out on the board: a market stall");
    assert!(rt.state.threads[0].items.is_empty(), "nothing is sent for you");
    click(&mut rt, "board-ask-week");
    settle(&mut rt);
    assert!(rt.state.composer.text.starts_with("Plan my week"));
    rt.update(|s, _| s.step_draft(false));
    assert_eq!(rt.state.composer.text, "Map this idea out on the board: a market stall", "what was written is kept");
}

#[test]
fn a_short_page_keeps_only_what_an_empty_board_has_room_for() {
    let mut rt = with(Vec::new());
    rest(&mut rt);
    assert!(shows(&rt, "board-empty-words") && shows(&rt, "board-ask-map"));
    rt.set_viewport((840.0, 280.0), 1.0);
    rest(&mut rt);
    assert!(shows(&rt, "board-empty-words") && !shows(&rt, "board-ask-map"));
    let (say, composer) = (rect(&rt, "board-empty-words"), rect(&rt, "composer"));
    assert!(say[1] + say[3] <= composer[1], "{say:?} over {composer:?}");
}

#[test]
fn an_empty_board_offers_nothing_while_its_chat_is_at_work() {
    let mut rt = with(Vec::new());
    rest(&mut rt);
    assert!(shows(&rt, "board-empty"));
    say_in(&mut rt, |t| t.status = ThreadStatus::Working);
    assert!(!shows(&rt, "board-empty"), "something is on its way");
    say_in(&mut rt, |t| t.status = ThreadStatus::Idle);
    assert!(shows(&rt, "board-empty"));
}

// ── What the agent does ──

#[test]
fn what_the_agent_does_out_of_sight_is_said_and_never_moves_the_page() {
    let mut rt = notes(&[[0.0, 0.0]]);
    let was = ui(&rt).view();
    agent(&mut rt, |b| {
        b.add(Kind::note("Here"), [300.0, 0.0, 240.0, 44.0], Author::Agent);
    });
    assert!(!shows(&rt, "board-news"), "in sight it speaks for itself");
    agent(&mut rt, |b| {
        for i in 0..3 {
            b.add(Kind::note("Away"), [5_000.0, 60.0 * i as f32, 240.0, 44.0], Author::Agent);
        }
    });
    assert_eq!(node(&rt, "board-news")["name"], "3 new notes");
    agent(&mut rt, |b| {
        b.group("Week".into(), &BTreeSet::from([3, 4, 5]), Author::Agent);
    });
    assert_eq!(node(&rt, "board-news")["name"], "4 new things");
    assert_eq!(ui(&rt).view(), was);
    let news = rect(&rt, "board-news");
    let composer = rect(&rt, "composer");
    assert!(news[1] + news[3] <= composer[1]);
    click(&mut rt, "board-news");
    there(&mut rt);
    let seen = ui(&rt).seen();
    assert!(model::contains(seen, [5_000.0, 0.0]) && model::contains(seen, [5_240.0, 164.0]));
    assert!(!shows(&rt, "board-news"));

    // Something of the old lot changed, not new; and what's taken away again is no news.
    agent(&mut rt, |b| b.shift(&BTreeSet::from([1]), 0.0, 80.0));
    assert_eq!(node(&rt, "board-news")["name"], "1 note changed");
    agent(&mut rt, |b| b.remove(&BTreeSet::from([1])));
    assert!(!shows(&rt, "board-news"));
    agent(&mut rt, |b| b.shift(&BTreeSet::from([2]), 0.0, 80.0));
    look(&mut rt, View { scale: 1.0, x: 300.0, y: 0.0 });
    assert!(!shows(&rt, "board-news"), "seen by panning there, it's no news either");
}

#[test]
fn what_the_person_does_out_of_sight_is_no_news() {
    let mut rt = notes(&[[0.0, 0.0]]);
    rt.update(|s, _| {
        s.edit_board(Some(1), Author::You, "Add note", |b| {
            b.add(Kind::note("x"), [5_000.0, 0.0, 240.0, 44.0], Author::You)
        });
    });
    settle(&mut rt);
    assert!(!shows(&rt, "board-news"));
}

#[test]
fn the_agents_moves_glide_unless_motion_is_reduced() {
    for still in [false, true] {
        let mut rt = notes(&[[0.0, 0.0]]);
        rt.set_system_reduced_motion(still);
        settle(&mut rt);
        let from = rt.find(&card_key(1)).unwrap();
        rt.update(|s, _| {
            s.edit_board(Some(1), Author::Agent, "Edit", |b| b.shift(&BTreeSet::from([1]), 400.0, 0.0));
        });
        rt.update(|s, tx| {
            tick(s, tx);
        });
        rt.frame(1.0 / 60.0);
        let drawn = rt.elements().into_iter().find(|e| e.key.as_deref() == Some("board-place-1")).unwrap().rect;
        let gone = drawn[0] + drawn[2] / 2.0 - from.0;
        if still {
            assert!((gone - 400.0).abs() < 1.0, "there at once: {gone}");
        } else {
            assert!(gone < 390.0, "on its way: {gone}");
        }
        for _ in 0..120 {
            rt.frame(1.0 / 60.0);
            settle(&mut rt);
        }
        assert!((rt.find(&card_key(1)).unwrap().0 - from.0 - 400.0).abs() < 1.0);
    }
}

// ── The line over the chat box ──

fn say_in(rt: &mut Runtime<Molly>, change: impl FnOnce(&mut Thread)) {
    rt.update(|s, _| change(&mut s.threads[0]));
    settle(rt);
}

fn user(t: &mut Thread) {
    t.push(Item::User { text: "And now?".into(), attachments: Vec::new(), context: Vec::new(), checkpoint: None });
}

#[test]
fn the_line_over_the_chat_box_says_what_the_chat_is_doing() {
    let mut rt = notes(&[[0.0, 0.0]]);
    assert!(!shows(&rt, "board-reply"), "nothing to say yet");
    say_in(&mut rt, |t| {
        user(t);
        t.push(Item::Assistant { text: "**Done.** The list is on the board.\n\nMore below.".into() });
    });
    let line = node(&rt, "board-reply-open")["name"].as_str().unwrap().to_owned();
    assert!(line.starts_with("Done. The list is on the board."), "{line}");
    rest(&mut rt);
    let (reply, composer) = (rect(&rt, "board-reply"), rect(&rt, "composer"));
    assert!(
        reply[1] + reply[3] <= composer[1] + 1.0
            && reply[0] >= composer[0]
            && reply[0] + reply[2] <= composer[0] + composer[2]
    );
    click(&mut rt, "board-reply-dismiss");
    assert!(!shows(&rt, "board-reply"));
    say_in(&mut rt, user);
    assert!(!shows(&rt, "board-reply"), "an answer to an older message isn't one to this");
    say_in(&mut rt, |t| t.push(Item::Assistant { text: "Now there are two.".into() }));
    assert_eq!(node(&rt, "board-reply-open")["name"], "Now there are two.");
    say_in(&mut rt, |t| t.status = ThreadStatus::Working);
    assert!(!shows(&rt, "board-reply-dismiss"), "what it's doing can't be put away");
    assert_eq!(node(&rt, "board-reply-open")["name"], "Working");
    click(&mut rt, "board-reply-open");
    assert!(!rt.state.board_showing(), "it opens the chat");
}

#[test]
fn an_answer_read_in_the_chat_isnt_said_again_over_the_board() {
    let mut rt = notes(&[[0.0, 0.0]]);
    let answer = |t: &mut Thread, words: &str| {
        user(t);
        t.push(Item::Assistant { text: words.into() });
    };
    say_in(&mut rt, |t| answer(t, "It's on the board."));
    assert!(shows(&rt, "board-reply"), "it came while the board showed");
    toggle(&mut rt);
    toggle(&mut rt);
    assert!(rt.state.board_showing() && !shows(&rt, "board-reply"), "the chat showed it");
    // Said while another chat was open, it's news here.
    rt.update(|s, _| {
        s.threads.push(Thread::new(2, "Other".into(), None));
        s.open_chat(2);
    });
    settle(&mut rt);
    rt.update(|s, _| {
        answer(&mut s.threads[0], "All three are done.");
        s.threads[0].unread = true;
        s.open_chat(1);
    });
    settle(&mut rt);
    assert_eq!(node(&rt, "board-reply-open")["name"], "All three are done.");
    // So it is on a board nobody has looked at since Molly opened. An old one isn't.
    for unread in [true, false] {
        rt.update(|s, _| {
            s.boards.clear();
            s.open_chat(2);
            s.threads[0].unread = unread;
            s.open_chat(1);
        });
        settle(&mut rt);
        assert_eq!(shows(&rt, "board-reply"), unread);
    }
}

fn ask(rt: &mut Runtime<Molly>, tool: &str, summary: &str, detail: &str, kinds: &[OptionKind]) {
    let options = kinds
        .iter()
        .map(|kind| {
            ApprovalOption::new(
                match kind {
                    OptionKind::AllowOnce => "allow",
                    OptionKind::AllowAlways => "always",
                    _ => "deny",
                },
                "",
                *kind,
            )
        })
        .collect();
    let (tool, summary, detail) = (tool.to_owned(), summary.to_owned(), detail.to_owned());
    say_in(rt, |t| {
        t.items.clear();
        t.status = ThreadStatus::Waiting;
        t.push(Item::Approval {
            request_id: "one".into(),
            tool,
            summary,
            detail,
            state: ApprovalState::Pending,
            options,
            diffs: Vec::new(),
            choice: None,
        });
    });
}

#[test]
fn what_molly_asks_for_the_agent_shows_on_the_board_too() {
    // These requests don't mark the chat as waiting: it's still at work, or done.
    for status in [ThreadStatus::Working, ThreadStatus::Idle] {
        let mut rt = notes(&[[0.0, 0.0]]);
        let once = [OptionKind::AllowOnce, OptionKind::RejectOnce];
        ask(&mut rt, "Board", "Delete 2 of your notes", "“One\ntwo”\n\n“Three”", &once);
        say_in(&mut rt, |t| t.status = status);
        assert_eq!(node(&rt, "board-ask")["name"], "Delete 2 of your notes?");
        assert!(
            ["One", "Three"]
                .iter()
                .all(|gone| rt.elements().iter().any(|e| e.text.as_deref().is_some_and(|t| t.contains(gone)))),
            "with what would go"
        );
        assert!(shows(&rt, "board-answer-allow") && !shows(&rt, "board-reply-dismiss"));
        ask(&mut rt, "Terminal", "Type in Terminal 1", "", &once);
        say_in(&mut rt, |t| t.status = status);
        assert!(shows(&rt, "board-answer-allow") || shows(&rt, "board-reply-answer"));
        say_in(&mut rt, |t| {
            for i in &mut t.items {
                if let Item::Approval { state, .. } = i {
                    *state = ApprovalState::Allowed;
                }
            }
        });
        assert!(!shows(&rt, "board-answer-allow") && !shows(&rt, "board-reply-answer"), "answered, it goes");
    }
}

#[test]
fn a_permission_is_given_from_the_line_only_when_the_line_says_all_of_it() {
    let once = [OptionKind::AllowOnce, OptionKind::AllowAlways, OptionKind::RejectOnce];
    let mut rt = notes(&[[0.0, 0.0]]);
    let quick = |rt: &Runtime<Molly>| shows(rt, "board-answer-allow") && shows(rt, "board-answer-deny");
    ask(&mut rt, "Bash", "bun run release", "", &once);
    assert!(quick(&rt) && !shows(&rt, "board-answer-always"), "a line has no room to say what a lasting rule covers");
    click(&mut rt, "board-ask-more");
    assert!(shows(&rt, "answer-always"), "the list behind the arrow has it, and says that");
    rt.update(|s, _| s.overlay = None);
    settle(&mut rt);
    assert!(shows(&rt, "board-reply") && !shows(&rt, "board-ask") && !shows(&rt, "board-reply-answer"));
    let said = |rt: &Runtime<Molly>| {
        rt.elements().iter().filter_map(|e| e.text.clone()).any(|t| t.contains("bun run release"))
    };
    assert!(said(&rt), "the command is there to read, whole");

    let long = format!("bun run release && {}", "echo and more ".repeat(20));
    for (tool, summary, detail, kinds) in [
        ("Bash", long.as_str(), "", &once[..]),
        ("Bash", "Publishes the package", "bun publish\nrm -rf dist", &once[..]),
        ("Bash", "Tidy up", "rm -rf ~/Documents", &once[..]),
        ("ExitPlanMode", "The plan", "", &once[..]),
        ("Bash", "bun run release", "", &[OptionKind::AllowAlways, OptionKind::RejectOnce][..]),
        ("Bash", "bun run release", "", &[][..]),
    ] {
        ask(&mut rt, tool, summary, detail, kinds);
        assert!(!shows(&rt, "board-reply") || shows(&rt, "board-reply-answer"), "{summary} / {detail}");
        // A plan is read in the chat, and what has no answers has none here either.
        assert_eq!(
            shows(&rt, "board-ask"),
            tool == "Bash" && !kinds.is_empty(),
            "{summary}: all of it, or the way to the chat"
        );
        assert_ne!(shows(&rt, "board-ask"), shows(&rt, "board-reply-answer"));
    }
    // A summary cut short is no matter when the line has the whole of it.
    ask(&mut rt, "Bash", "bun run release…", "bun run release --production", &once);
    assert!(
        quick(&rt)
            && rt
                .elements()
                .iter()
                .any(|e| e.text.as_deref().is_some_and(|t| t.contains("bun run release --production")))
    );
    ask(&mut rt, "Bash", "bun run release…", "", &once);
    assert!(shows(&rt, "board-ask"));
    ask(&mut rt, "Bash", "bun run release", "", &once);
    rt.set_viewport((560.0, 480.0), 1.0);
    settle(&mut rt);
    rest(&mut rt);
    let (reply, composer) =
        (rect(&rt, if shows(&rt, "board-reply") { "board-reply" } else { "board-ask" }), rect(&rt, "composer"));
    assert!(
        reply[0] >= composer[0] && reply[0] + reply[2] <= composer[0] + composer[2],
        "and it never runs past the box"
    );
    rt.set_viewport((1240.0, 780.0), 1.0);
    settle(&mut rt);
    click(&mut rt, "board-answer-deny");
    assert!(!matches!(&rt.state.threads[0].items[0], Item::Approval { state: ApprovalState::Pending, .. }));
    assert!(!quick(&rt));
}

// ── Screen readers ──

#[test]
fn a_screen_reader_hears_the_cards_and_what_happened_to_them() {
    let mut rt = notes(&[[0.0, 0.0], [300.0, 0.0]]);
    assert_eq!(node(&rt, CANVAS)["name"], "Board");
    assert!(node(&rt, &card_key(1))["name"].as_str().unwrap().contains("Note 1"));
    rt.update(|_, tx| tx.focus(CANVAS, true));
    settle(&mut rt);
    press(&mut rt, Key::Tab, Mods::default());
    press(&mut rt, Key::Right, Mods::default());
    let said = rt.state.said.take().unwrap();
    assert!(said.starts_with("Moved") && said.contains("Note 1"), "{said}");
    press(&mut rt, Key::Backspace, Mods::default());
    let said = rt.state.said.take().unwrap();
    assert!(said.starts_with("Deleted") && said.contains("Note 1"), "{said}");
    press(&mut rt, Key::Command('z'), Mods { cmd: true, ctrl: !cfg!(target_os = "macos"), ..Mods::default() });
    assert_eq!(rt.state.said.take().as_deref(), Some("Delete undone"));
    look(&mut rt, View { scale: 0.8, x: 0.0, y: 0.0 });
    for key in ["board-undo", "board-redo", ADD_KEY, "board-zoom"] {
        assert!(!node(&rt, key)["name"].as_str().unwrap_or_default().is_empty(), "{key} has a name");
    }
}

#[test]
fn the_boards_keys_work_as_soon_as_its_tab_is_pressed() {
    let mut rt = notes(&[[0.0, 0.0]]);
    rt.update(|s, _| s.show_board(false));
    settle(&mut rt);
    click(&mut rt, "chat-or-board");
    assert!(on_board(&mut rt));
    press(&mut rt, Key::Text("r".into()), Mods::default());
    assert_eq!(ui(&rt).tool, super::super::input::Tool::Shape(Form::Box));

    // Someone writing a message when it opens goes on writing.
    rt.update(|s, _| {
        s.show_board(false);
        s.focus_composer_soon();
    });
    settle(&mut rt);
    toggle(&mut rt);
    assert!(rt.state.board_showing() && !on_board(&mut rt));
}

#[test]
fn a_chats_card_says_what_that_chat_may_do_without_asking() {
    use crate::state::Permission::{FullAccess, Supervised};
    let mut rt = crate::board::input::tests::with(vec![(Kind::Chat { chat: 2 }, [0.0, 0.0, 320.0, 248.0])]);
    rt.update(|s, _| {
        crate::tests::agents_on(s);
        for t in &mut s.threads {
            t.provider = "claude".into();
        }
    });
    for (open, card) in [(FullAccess, Supervised), (Supervised, FullAccess), (Supervised, Supervised)] {
        rt.update(|s, _| {
            s.set_asks(Some(1), open);
            s.set_asks(Some(2), card);
        });
        rest(&mut rt);
        assert_eq!((shows(&rt, "permission"), shows(&rt, "board-may-1")), (open == FullAccess, card == FullAccess));
    }
}
