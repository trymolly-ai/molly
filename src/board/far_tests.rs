use rune::Runtime;

use super::super::input::tests::{at, click, double, drag_by, settle, there, ui, with};
use super::super::model::{Author, View};
use super::*;
use crate::state::Molly;

/// A named group of six notes, and a loose note beside it, looked at from `scale`.
fn board(title: &str, scale: f32) -> Runtime<Molly> {
    let mut cards: Vec<(Kind, [f32; 4])> = (0..6)
        .map(|n| {
            (Kind::note(format!("Harbour number {n}")), [(n % 3) as f32 * 264.0, (n / 3) as f32 * 88.0, 240.0, 64.0])
        })
        .collect();
    cards.push((Kind::note("Loose"), [1_400.0, 0.0, 240.0, 64.0]));
    let mut rt = with(cards);
    rt.update(|s, _| {
        s.edit_board(Some(1), Author::You, "Group", |b| {
            b.group(title.into(), &(1..=6).collect(), Author::You);
        });
    });
    look(&mut rt, scale);
    rt
}

fn look(rt: &mut Runtime<Molly>, scale: f32) {
    rt.update(|s, tx| s.boards.get_mut(&Some(1)).unwrap().look(View { scale, x: 700.0, y: 100.0 }, tx));
    settle(rt);
    rt.frame(1.0);
}

/// The words on the board, and how large they are on the page.
fn words(rt: &Runtime<Molly>) -> Vec<(String, f32)> {
    let zoom = ui(rt).zoom.scale();
    rt.elements()
        .into_iter()
        .filter(|e| !e.exiting && e.path.contains("board-sheet"))
        .filter_map(|e| Some((e.text.filter(|t| !t.is_empty())?, e.text_style?.size * zoom)))
        .collect()
}

fn says(rt: &Runtime<Molly>, what: &str) -> bool {
    words(rt).iter().any(|(said, _)| said == what)
}

fn group(rt: &Runtime<Molly>) -> Card {
    rt.state.board(Some(1)).unwrap().cards.iter().find(|c| c.kind.is_group()).unwrap().clone()
}

fn middle(rt: &Runtime<Molly>) -> (f32, f32) {
    let g = group(rt);
    at(rt, g.x + g.w / 2.0, g.y + g.h / 2.0)
}

fn picked(rt: &Runtime<Molly>) -> Vec<CardId> {
    ui(rt).selected.iter().copied().collect()
}

#[test]
fn from_far_away_a_groups_name_speaks_for_whats_in_it() {
    let mut rt = board("Harbours", 0.4);
    for scale in [0.4, 0.3, 0.2] {
        look(&mut rt, scale);
        let all = words(&rt);
        assert_eq!(all.iter().filter(|(said, _)| said == "Harbours").count(), 1, "said once: {all:?}");
        let size = all.iter().find(|(said, _)| said == "Harbours").unwrap().1;
        assert!((size - 20.0).abs() < 0.1, "{scale}: as large from anywhere, {size}");
        assert!(!all.iter().any(|(said, _)| said.starts_with("Harbour number")), "{all:?}");
        assert!(says(&rt, "Loose"), "what's in no group says what it is itself");
        // A screen reader hears what each one is, and the pointer can ask.
        let has = |what: &str| {
            rt.elements()
                .into_iter()
                .any(|e| e.key.as_deref() == Some("board-card-3") && e.label.is_some_and(|l| l.contains(what)))
        };
        assert!(
            has("Harbour number 2") && rt.elements().into_iter().any(|e| e.help.as_deref() == Some("Harbour number 2"))
        );
    }
    look(&mut rt, 0.6);
    assert!(
        says(&rt, "Harbour number 2") && words(&rt).iter().any(|(said, size)| said == "Harbours" && *size < 20.0),
        "{:?}",
        words(&rt)
    );
}

#[test]
fn a_group_without_a_name_or_as_large_as_the_page_leaves_its_things_to_speak() {
    let mut rt = board("", 0.4);
    assert!(says(&rt, "Harbour number 2"));
    rt = board("Harbours", 0.4);
    rt.update(|s, _| {
        s.edit_board(Some(1), Author::You, "Size", |b| {
            let g = b.cards.iter_mut().find(|c| c.kind.is_group()).unwrap();
            (g.w, g.h) = (2_400.0, 1_600.0);
        });
    });
    look(&mut rt, 0.4);
    assert!(says(&rt, "Harbour number 2") && says(&rt, "Harbours"), "{:?}", words(&rt));
}

#[test]
fn the_names_beside_each_other_are_all_one_size() {
    let mut rt = board("Harbours", 0.4);
    let second = |rt: &mut Runtime<Molly>, title: &str| {
        rt.update(|s, _| {
            s.edit_board(Some(1), Author::You, "Group", |b| {
                b.cards.retain(|c| c.id != 99);
                let Some(id) = b.add(Kind::Group { title: title.into() }, [1_000.0, 300.0, 272.0, 200.0], Author::You)
                else {
                    return;
                };
                b.get_mut(id).unwrap().id = 99;
            });
        });
        look(rt, 0.4);
        ["Harbours", title].map(|name| words(rt).into_iter().find(|(said, _)| said == name).unwrap().1.round())
    };
    assert_eq!(second(&mut rt, "Tides"), [20.0, 20.0]);
    // One that's only whole a step smaller takes the others along.
    let [a, b] = second(&mut rt, "Tides, wind");
    assert!(a == b && a < 20.0, "{a} {b}");
    // One that's too long in either size fades, and leaves them large.
    assert_eq!(second(&mut rt, "Everything we ever heard about the tides"), [20.0, 20.0]);
}

#[test]
fn a_group_in_a_group_is_told_by_the_one_around_it() {
    let mut rt = board("Harbours", 0.2);
    rt.update(|s, _| {
        s.edit_board(Some(1), Author::You, "Group", |b| {
            let all = b.cards.iter().map(|c| c.id).collect();
            b.group("Everything".into(), &all, Author::You);
        });
    });
    look(&mut rt, 0.2);
    assert!(says(&rt, "Everything") && !says(&rt, "Harbours") && !says(&rt, "Loose"), "{:?}", words(&rt));
}

#[test]
fn a_press_on_its_name_takes_the_group_and_a_press_beside_it_a_note() {
    let mut rt = board("Harbours", 0.4);
    let id = group(&rt).id;
    let name = middle(&rt);
    click(&mut rt, name);
    assert_eq!(picked(&rt), [id]);
    let was = group(&rt);
    drag_by(&mut rt, name, [40.0, 0.0]);
    assert!(group(&rt).x > was.x + 60.0, "it's carried by its name");
    let note = at(&rt, was.x + 100.0 + group(&rt).x - was.x, was.y + 60.0);
    click(&mut rt, note);
    assert_eq!(picked(&rt), [1]);
    assert!(!says(&rt, "Harbour number 0") && says(&rt, "Harbours"), "the chat box says which it is: {:?}", words(&rt));
}

#[test]
fn a_double_click_goes_closer_to_the_group() {
    for beside in [false, true] {
        let mut rt = board("Harbours", 0.3);
        let p = if beside { at(&rt, 60.0, 20.0) } else { middle(&rt) };
        double(&mut rt, p);
        there(&mut rt);
        assert!(ui(&rt).editing.is_none() && ui(&rt).zoom.scale() >= cards::FAR, "{}", ui(&rt).zoom.scale());
        assert!(says(&rt, "Harbour number 2"));
        // From there the next one writes, as it does on any note.
        let note = at(&rt, 60.0, 20.0);
        double(&mut rt, note);
        assert_eq!(ui(&rt).editing.as_ref().map(|(id, _)| *id), Some(1));
    }
}
