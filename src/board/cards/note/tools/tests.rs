use rune::{Key, Mods, Runtime};

use super::*;
use crate::board::cards::start_editing;
use crate::board::input::tests::{settle, ui, with};
use crate::tests::press;

/// A note that says `said`, being written in the whole app, with `|` where the caret is or `‹`
/// and `›` around what's picked.
fn writing(said: &str) -> Runtime<Molly> {
    let plain = said.replace(['|', '‹', '›'], "");
    let mut rt = with(vec![(Kind::note(plain), [0.0, 0.0, 240.0, 44.0])]);
    rt.set_system_reduced_motion(true);
    rt.update(|s, _| start_editing(s, Some(1), 1));
    settle(&mut rt);
    let from = said.find(['|', '‹']).unwrap_or(said.len());
    let to = said.find('›').map_or(from, |to| to - '‹'.len_utf8());
    rt.update(|s, _| s.boards.get_mut(&Some(1)).unwrap().editing.as_mut().unwrap().1.set_selection(from, to));
    settle(&mut rt);
    rt
}

fn says(rt: &Runtime<Molly>) -> String {
    let (_, edit) = ui(rt).editing.as_ref().expect("still written in");
    let (from, to) = edit.range();
    let text = &edit.text;
    if from == to {
        return format!("{}|{}", &text[..from], &text[from..]);
    }
    format!("{}‹{}›{}", &text[..from], &text[from..to], &text[to..])
}

fn tap(rt: &mut Runtime<Molly>, key: Key) {
    press(rt, key, Mods::default());
    settle(rt);
}

fn types(rt: &mut Runtime<Molly>, words: &str) {
    for c in words.chars() {
        tap(rt, Key::Text(c.to_string()));
    }
}

fn shows(rt: &Runtime<Molly>, key: &str) -> bool {
    rt.elements().iter().any(|e| e.key.as_deref() == Some(key) && !e.exiting)
}

fn rect(rt: &Runtime<Molly>, key: &str) -> [f32; 4] {
    rt.elements()
        .into_iter()
        .find(|e| e.key.as_deref() == Some(key) && !e.exiting)
        .unwrap_or_else(|| panic!("{key} is drawn"))
        .rect
}

fn click(rt: &mut Runtime<Molly>, key: &str) {
    let (x, y) = rt.find(key).unwrap_or_else(|| panic!("{key} is drawn"));
    rt.pointer_move(x, y);
    rt.pointer_down(x, y);
    rt.pointer_up(x, y);
    settle(rt);
}

/// What the list under a slash has.
fn listed(rt: &Runtime<Molly>) -> Vec<String> {
    rt.elements()
        .into_iter()
        .filter(|e| {
            !e.exiting
                && e.key
                    .as_deref()
                    .is_some_and(|key| key.starts_with("board-write-list-") && key != "board-write-list-key")
        })
        .filter_map(|e| e.label)
        .collect()
}

#[test]
fn a_slash_lists_what_a_line_can_be() {
    let mut rt = writing("Plan\n|");
    assert!(listed(&rt).is_empty());
    types(&mut rt, "/");
    assert_eq!(listed(&rt).len(), ITEMS.len());
    // It stands under the slash, and in the window.
    let ([x, y, _, h], [_, line, ..]) = (rect(&rt, LIST), rect(&rt, AT));
    assert!((y - line - 20.0 - AWAY).abs() < 1.0 || (line - y - h - AWAY).abs() < 1.0, "{y} by {line}");
    assert!(x >= 0.0 && y >= 0.0 && y + h <= 780.0);
    types(&mut rt, "todo");
    assert_eq!(listed(&rt), ["To-do"]);
    tap(&mut rt, Key::Enter);
    assert_eq!(says(&rt), "Plan\n- [ ] |");
    assert!(listed(&rt).is_empty());
    types(&mut rt, "Pack /h");
    assert_eq!(listed(&rt), ["Heading", "Small heading"]);
    tap(&mut rt, Key::Down);
    tap(&mut rt, Key::Tab);
    assert_eq!(says(&rt), "Plan\n## Pack |");
}

#[test]
fn the_list_goes_round_and_is_put_away() {
    let mut rt = writing("|");
    types(&mut rt, "/");
    tap(&mut rt, Key::Up);
    tap(&mut rt, Key::Enter);
    assert_eq!(says(&rt), "---\n|", "the last of them");
    types(&mut rt, "/");
    tap(&mut rt, Key::Escape);
    assert!(listed(&rt).is_empty() && ui(&rt).editing.is_some(), "Escape is the list's first");
    types(&mut rt, "co");
    assert!(listed(&rt).is_empty(), "and it stays away from this slash");
    types(&mut rt, " /co");
    assert_eq!(listed(&rt), ["Code"]);
    tap(&mut rt, Key::Escape);
    tap(&mut rt, Key::Escape);
    assert!(ui(&rt).editing.is_none());
}

#[test]
fn a_slash_in_words_is_only_a_slash() {
    for said in ["and/|", "1/2|", "https://a.dev/|", "a / |", "/zebra|", "`a /|`", "```\n/|\n```", "[a](/|b)"] {
        assert!(listed(&writing(said)).is_empty(), "{said:?}");
    }
    for said in ["/|", "- /|", "# /|", "a /|", "  /|"] {
        assert_eq!(listed(&writing(said)).len(), ITEMS.len(), "{said:?}");
    }
}

#[test]
fn a_pick_makes_its_line() {
    let of = |what| ITEMS.iter().find(|item| item.name == what).unwrap().makes;
    for (before, what, after) in [
        ("Milk /he|", "Heading", "# Milk |"),
        ("- [x] Milk /|", "Bullet list", "- Milk |"),
        ("1. a\n2. b\n/|", "Numbered list", "1. a\n2. b\n3. |"),
        ("a\n/|", "Code", "a\n```\n|\n```"),
        ("a /|\nb", "Code", "a \n```\n|\n```\nb"),
        ("a /|\nb", "Line across", "a \n---\n|\nb"),
        ("- a /|", "Quote", "> a |"),
    ] {
        let at = before.find('|').unwrap();
        let text = before.replace('|', "");
        let (said, picked) = made(&text, slash(&text, at).unwrap(), of(what));
        assert_eq!(format!("{}|{}", &said[..picked.start], &said[picked.end..]), after, "{what} in {before:?}");
    }
}

#[test]
fn picked_words_have_keys_over_them() {
    let mut rt = writing("Buy ‹milk› and eggs");
    let ([x, y, w, h], at) = (rect(&rt, "board-write-keys"), rect(&rt, AT));
    assert!((y + h + AWAY - at[1]).abs() < 1.0, "just over the words");
    assert!(
        (x + w / 2.0 - at[0] - at[2] / 2.0).abs() < 1.0 && at[2] > 20.0 && at[2] < 40.0,
        "in the middle of them: {at:?}"
    );
    click(&mut rt, "board-write-bold");
    assert_eq!(says(&rt), "Buy **‹milk›** and eggs", "and writing goes on");
    click(&mut rt, "board-write-bold");
    click(&mut rt, "board-write-todo");
    assert_eq!(says(&rt), "- [ ] Buy ‹milk› and eggs");
    click(&mut rt, "board-write-list-key");
    assert_eq!(says(&rt), "- Buy ‹milk› and eggs");
    click(&mut rt, "board-write-list-key");
    assert_eq!(says(&rt), "Buy ‹milk› and eggs", "pressed again it's off");
    click(&mut rt, "board-write-link");
    assert_eq!(says(&rt), "Buy [milk](|) and eggs");
    assert!(shows(&rt, "board-write-address") && !shows(&rt, "board-write-keys"));
    rt.paste("https://a.dev");
    settle(&mut rt);
    assert!(!shows(&rt, "board-write-address"));
    tap(&mut rt, Key::Enter);
    assert_eq!(says(&rt), "Buy [milk](https://a.dev)| and eggs");
    // A press anywhere else still ends writing.
    rt.pointer_down(600.0, 700.0);
    rt.pointer_up(600.0, 700.0);
    settle(&mut rt);
    assert!(ui(&rt).editing.is_none() && !shows(&rt, "board-write-keys"));
}

#[test]
fn keys_stand_by_the_words_at_any_zoom() {
    let mut rt = writing("Buy ‹milk›");
    for scale in [0.5, 1.0, 2.0] {
        rt.update(|s, tx| {
            s.boards.get_mut(&Some(1)).unwrap().look(crate::board::model::View { scale, x: 200.0, y: 100.0 }, tx)
        });
        settle(&mut rt);
        if !shows(&rt, "board-write-keys") {
            continue;
        }
        let ([x, y, w, h], at) = (rect(&rt, "board-write-keys"), rt.find(AT).unwrap());
        assert!((h - STRIP_H).abs() < 0.1, "as large as ever");
        let gap = at.1 - 10.0 * scale - y - h;
        assert!((x + w / 2.0 - at.0).abs() < 1.5 && gap > 0.0 && gap < 14.0, "{scale}: {x} {y} {w} {h} by {at:?}");
    }
}
