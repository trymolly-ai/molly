use rune::{Key, Mods, Runtime};

use super::*;
use crate::board::input::tests::{at, settle, ui, with};
use crate::board::model::Author;
use crate::tests::press;

fn cmd() -> Mods {
    Mods { cmd: true, ctrl: !cfg!(target_os = "macos"), ..Mods::default() }
}

fn tap(rt: &mut Runtime<Molly>, key: Key, mods: Mods) {
    press(rt, key, mods);
    settle(rt);
}

fn types(rt: &mut Runtime<Molly>, words: &str) {
    for c in words.chars() {
        tap(rt, Key::Text(c.to_string()), Mods::default());
    }
}

fn click(rt: &mut Runtime<Molly>, (x, y): (f32, f32)) {
    rt.frame(1.0);
    rt.pointer_move(x, y);
    rt.pointer_down(x, y);
    rt.frame(0.0);
    rt.pointer_up(x, y);
    settle(rt);
}

fn press_key(rt: &mut Runtime<Molly>, key: &str) {
    let p = rt.find(key).unwrap_or_else(|| panic!("{key} is drawn"));
    click(rt, p);
}

fn focused(rt: &mut Runtime<Molly>) -> Option<String> {
    let mut on = None;
    rt.update(|_, tx| on = tx.focused().map(str::to_owned));
    on
}

/// What the note says on the board.
fn says(rt: &Runtime<Molly>) -> String {
    match rt.state.threads[0].board.get(1).map(|c| &c.kind) {
        Some(Kind::Note { text, .. }) => text.clone(),
        other => panic!("{other:?}"),
    }
}

/// A note that says `said`, open on its own page.
fn page(said: &str) -> Runtime<Molly> {
    let mut rt = with(vec![(Kind::note(said), [0.0, 0.0, 240.0, 44.0])]);
    rt.set_system_reduced_motion(true);
    let p = at(&rt, 20.0, 20.0);
    click(&mut rt, p);
    tap(&mut rt, Key::Enter, cmd());
    assert_eq!(ui(&rt).paper, Some(1));
    rt
}

#[test]
fn a_note_opens_on_a_page_and_comes_back_with_what_was_written() {
    let mut rt = page("Plan");
    assert!(rt.find(CANVAS).is_none() && rt.find(view::ADD_KEY).is_none());
    types(&mut rt, "s ahead");
    tap(&mut rt, Key::Escape, Mods::default());
    assert_eq!((says(&rt).as_str(), ui(&rt).paper, focused(&mut rt).as_deref()), ("Plans ahead", None, Some(CANVAS)));
    assert_eq!(ui(&rt).selected, [1].into());
    tap(&mut rt, Key::Text("z".into()), cmd());
    tap(&mut rt, Key::Command('z'), cmd());
    assert_eq!(says(&rt), "Plan", "all of it is one step of Undo");
}

#[test]
fn the_caret_stays_in_sight_down_a_long_page() {
    let mut rt = page(&"One line after another\n".repeat(60));
    types(&mut rt, "End");
    for _ in 0..12 {
        tap(&mut rt, Key::Enter, Mods::default());
    }
    // Both in the page's own points, which are drawn larger.
    let last = ui(&rt).editing.as_ref().unwrap().1.focus;
    let [_, line, _, tall] = rt.text_line(cards::EDITOR, last).expect("the caret shows").rect;
    let [_, page, _, foot] = rt.elements().into_iter().find(|e| e.key.as_deref() == Some(PAPER)).unwrap().rect;
    assert!(line >= page && line + tall <= page + foot, "{line} in {page}, {foot}");
}

#[test]
fn the_chat_box_takes_the_keyboard_and_the_agents_words_show_at_once() {
    let mut rt = page("Plan");
    types(&mut rt, "s");
    press_key(&mut rt, crate::browser::COMPOSER_KEY);
    types(&mut rt, "shorter");
    assert_eq!(
        (rt.state.composer.text.as_str(), says(&rt).as_str(), ui(&rt).editing.is_none()),
        ("shorter", "Plans", true)
    );
    rt.update(|s, _| {
        s.edit_board(Some(1), Author::Agent, "Edit", |b| {
            if let Some(Kind::Note { text, .. }) = b.get_mut(1).map(|c| &mut c.kind) {
                *text = "Short".into()
            }
        })
        .unwrap()
    });
    settle(&mut rt);
    press_key(&mut rt, cards::EDITOR);
    tap(&mut rt, Key::End, Mods::default());
    types(&mut rt, "er");
    tap(&mut rt, Key::Escape, Mods::default());
    assert_eq!(says(&rt), "Shorter");
}

#[test]
fn a_page_without_a_word_waits_for_one_and_goes_when_its_left() {
    let mut rt = page("Plan");
    tap(&mut rt, Key::Command('a'), cmd());
    tap(&mut rt, Key::Backspace, Mods::default());
    press_key(&mut rt, crate::browser::COMPOSER_KEY);
    assert_eq!((says(&rt).as_str(), ui(&rt).paper), ("", Some(1)), "still there for the agent to fill");
    press_key(&mut rt, "board-paper-close");
    assert!(rt.state.threads[0].board.cards.is_empty() && ui(&rt).paper.is_none() && rt.find(CANVAS).is_some());
}

#[test]
fn a_press_beside_or_under_the_words_goes_on_from_the_nearest() {
    let mut rt = page("One\nTwo");
    let [x, y, w, h] = rt.elements().into_iter().find(|e| e.key.as_deref() == Some("main")).unwrap().rect;
    press_key(&mut rt, crate::browser::COMPOSER_KEY);
    click(&mut rt, (x + w / 2.0, y + h * 0.6));
    types(&mut rt, "!");
    tap(&mut rt, Key::Escape, Mods::default());
    assert_eq!(says(&rt), "One\nTwo!");
}

#[test]
fn a_note_getting_long_is_offered_a_page() {
    let mut rt = with(vec![
        (Kind::note("Short"), [0.0, 0.0, 240.0, 44.0]),
        (Kind::note("Line\n".repeat(20) + "End"), [300.0, 0.0, 240.0, 44.0]),
    ]);
    rt.set_system_reduced_motion(true);
    rt.update(|s, _| cards::start_editing(s, Some(1), 1));
    settle(&mut rt);
    assert!(rt.find("board-write-open").is_none());
    rt.update(|s, _| cards::start_editing(s, Some(1), 2));
    settle(&mut rt);
    types(&mut rt, "ing");
    press_key(&mut rt, "board-write-open");
    assert_eq!(ui(&rt).paper, Some(2));
    assert!(rt.find("board-write-open").is_none() && focused(&mut rt).as_deref() == Some(cards::EDITOR));
    types(&mut rt, "s");
    tap(&mut rt, Key::Escape, Mods::default());
    assert!(
        matches!(&rt.state.threads[0].board.get(2).unwrap().kind, Kind::Note { text, .. } if text.ends_with("Endings"))
    );
}

#[test]
fn a_page_stays_open_while_the_chat_is_looked_at_and_goes_with_its_note() {
    let mut rt = page("Plan");
    rt.update(|s, _| s.show_board(false));
    settle(&mut rt);
    assert!(rt.find(PAPER).is_none());
    rt.update(|s, _| s.show_board(true));
    settle(&mut rt);
    assert!(rt.find(PAPER).is_some());
    rt.update(|s, _| s.edit_board(Some(1), Author::Agent, "Remove", |b| b.remove(&[1].into())).unwrap());
    settle(&mut rt);
    assert!(rt.find(PAPER).is_none() && rt.find(CANVAS).is_some());
}

#[test]
fn a_screen_reader_hears_a_name_for_everything_to_press() {
    fn nameless(n: &serde_json::Value, inside: bool, found: &mut Vec<String>) {
        let inside = inside || n["key"] == PAPER;
        if inside
            && matches!(n["role"].as_str(), Some("button" | "check-box"))
            && n["name"].as_str().is_none_or(str::is_empty)
        {
            found.push(n.to_string());
        }
        for c in n["children"].as_array().into_iter().flatten() {
            nameless(c, inside, found);
        }
    }
    let rt = page("# Plan\n- [ ] Pack\nThen go");
    let tree = rt.accessibility_json();
    assert!(tree.to_string().contains("Note: Plan"));
    let mut found = Vec::new();
    nameless(&tree, false, &mut found);
    assert!(found.is_empty(), "{found:?}");
}
