use rune::{Key, Mods, PhysicalInput, Runtime};

use super::super::input::tests::{at, on_board, settle, ui, with};
use super::super::model::{Form, TextSize};
use super::*;
use crate::tests::press;

fn board(rt: &Runtime<Molly>) -> &Board {
    rt.state.board(rt.state.board_key()).unwrap()
}
fn rect(rt: &Runtime<Molly>, id: CardId) -> [f32; 4] {
    board(rt).get(id).unwrap_or_else(|| panic!("no card {id}")).rect()
}
fn ids(rt: &Runtime<Molly>) -> Vec<CardId> {
    board(rt).cards.iter().map(|c| c.id).collect()
}
fn steps(rt: &Runtime<Molly>) -> Vec<&'static str> {
    ui(rt).history.steps().map(|s| s.what).collect()
}
fn joins(rt: &Runtime<Molly>) -> Vec<[End; 2]> {
    board(rt)
        .cards
        .iter()
        .filter_map(|c| if let Kind::Arrow { from, to, .. } = c.kind { Some([from, to]) } else { None })
        .collect()
}
fn shape(at: [f32; 2]) -> (Kind, [f32; 4]) {
    (Kind::Shape { form: Form::Oval, text: "Home".into() }, [at[0], at[1], 160.0, 96.0])
}

fn tap(rt: &mut Runtime<Molly>, key: Key, mods: Mods) {
    press(rt, key, mods);
    settle(rt);
}

fn toward(rt: &mut Runtime<Molly>, key: Key) {
    tap(rt, key, Mods { cmd: true, ctrl: !cfg!(target_os = "macos"), ..Mods::default() });
}
fn write(rt: &mut Runtime<Molly>, words: &str) {
    tap(rt, Key::Text(words.into()), Mods::default());
}
fn escape(rt: &mut Runtime<Molly>) {
    tap(rt, Key::Escape, Mods::default());
}

fn pick(rt: &mut Runtime<Molly>, id: CardId) {
    rt.update(|s, tx| {
        let key = s.board_key();
        s.boards.get_mut(&key).unwrap().selected = BTreeSet::from([id]);
        tx.focus(input::CANVAS, true);
    });
    settle(rt);
}

/// Where the plus on one side of what's selected is in the window.
fn plus(rt: &Runtime<Molly>, side: [i8; 2]) -> (f32, f32) {
    let [x, y] = sides(board(rt), ui(rt))
        .into_iter()
        .find(|(s, _)| *s == side)
        .unwrap_or_else(|| panic!("a plus at {side:?}"))
        .1;
    at(rt, x, y)
}

fn click(rt: &mut Runtime<Molly>, (x, y): (f32, f32)) {
    rt.pointer_down(x, y);
    rt.frame(0.0);
    rt.pointer_up(x, y);
    settle(rt);
}

fn drag(rt: &mut Runtime<Molly>, from: (f32, f32), to: (f32, f32)) {
    rt.frame(1.0);
    rt.pointer_down(from.0, from.1);
    rt.frame(0.0);
    for part in [0.5, 1.0] {
        rt.pointer_move(from.0 + (to.0 - from.0) * part, from.1 + (to.1 - from.1) * part);
        rt.frame(1.0 / 60.0);
    }
    rt.pointer_up(to.0, to.1);
    settle(rt);
}

#[test]
fn a_plus_puts_another_beside_it_joined_and_ready_to_write_in() {
    let mut rt = with(vec![shape([0.0, 0.0])]);
    rt.update(|s, _| {
        s.edit_board(Some(1), Author::You, "Change color", |b| b.get_mut(1).unwrap().tone = Tone::Blue);
    });
    pick(&mut rt, 1);
    let right = plus(&rt, [1, 0]);
    click(&mut rt, right);
    assert_eq!(rect(&rt, 2), [160.0 + ARROW_GAP, 0.0, 160.0, 96.0], "the same size, level, with room for the arrow");
    let made = board(&rt).get(2).unwrap();
    assert_eq!((&made.kind, made.tone), (&Kind::Shape { form: Form::Oval, text: String::new() }, Tone::Blue));
    assert_eq!(joins(&rt), [[End::Card(1), End::Card(2)]]);
    write(&mut rt, "Plant");
    escape(&mut rt);
    assert!(matches!(&board(&rt).get(2).unwrap().kind, Kind::Shape { text, .. } if text == "Plant"));
    assert_eq!(steps(&rt), ["Change color", "Add shape"], "the thing, its arrow and its first words are one step");
    assert_eq!(ui(&rt).selected, BTreeSet::from([2]), "so the next one goes on from here");
    rt.update(|s, tx| input::step(s, Some(1), false, tx));
    assert_eq!(ids(&rt), [1]);
}

#[test]
fn a_second_press_on_a_plus_is_part_of_the_first() {
    for kind in [shape([0.0, 0.0]), (Kind::note("Home"), [0.0, 0.0, 240.0, 44.0])] {
        let mut rt = with(vec![kind]);
        pick(&mut rt, 1);
        let right = plus(&rt, [1, 0]);
        click(&mut rt, right);
        click(&mut rt, right);
        assert_eq!(ids(&rt).len(), 3, "one more thing and its arrow");
        assert!(ui(&rt).editing.is_some());
        write(&mut rt, "Plant");
        rt.frame(1.0);
        click(&mut rt, right);
        assert!(ui(&rt).editing.is_none(), "later a press there is a press on the page");
    }
}

#[test]
fn the_keys_draw_a_flow_and_what_comes_after_one_thing_twice_stands_in_line() {
    let mut rt = with(vec![shape([0.0, 0.0])]);
    pick(&mut rt, 1);
    toward(&mut rt, Key::Right);
    write(&mut rt, "Yes");
    escape(&mut rt);
    pick(&mut rt, 1);
    toward(&mut rt, Key::Right);
    write(&mut rt, "No");
    escape(&mut rt);
    assert_eq!(rect(&rt, 2)[0], rect(&rt, 4)[0]);
    assert_eq!(rect(&rt, 4)[1], rect(&rt, 2)[1] + 96.0 + GAP);
    for (key, there) in [
        (Key::Down, [0.0, 96.0 + ARROW_GAP]),
        (Key::Left, [-160.0 - ARROW_GAP, 0.0]),
        (Key::Up, [0.0, -96.0 - ARROW_GAP]),
    ] {
        pick(&mut rt, 1);
        toward(&mut rt, key);
        let [x, y, ..] = rect(&rt, *ui(&rt).selected.first().unwrap());
        assert_eq!([x, y], there);
        escape(&mut rt);
    }
    assert!(joins(&rt).iter().all(|[from, _]| *from == End::Card(1)));
    // With nothing or several things selected there's nothing to go on from.
    rt.update(|s, _| s.boards.get_mut(&Some(1)).unwrap().selected = BTreeSet::from([1, 2]));
    settle(&mut rt);
    let had = ids(&rt);
    toward(&mut rt, Key::Right);
    assert_eq!(ids(&rt), had);
}

#[test]
fn a_note_left_blank_goes_again_with_its_arrow_and_the_room_made_for_it() {
    let mut rt = with(vec![
        (Kind::Group { title: "Week".into() }, [-16.0, -40.0, 288.0, 120.0]),
        (Kind::note("Monday"), [0.0, 0.0, 240.0, 44.0]),
    ]);
    pick(&mut rt, 2);
    let was = board(&rt).cards.clone();
    toward(&mut rt, Key::Right);
    let next = *ui(&rt).selected.first().unwrap();
    assert_eq!(board(&rt).group_of(next), Some(1), "it's in the same group");
    assert_eq!(rect(&rt, 1)[2], GAP + 240.0 + ARROW_GAP + 240.0 + GAP);
    escape(&mut rt);
    assert_eq!(board(&rt).cards, was);
    assert!(steps(&rt).is_empty(), "nothing happened");
    assert!(on_board(&mut rt));
}

#[test]
fn dragged_a_plus_leads_an_arrow_to_what_is_there_or_to_a_new_one() {
    let mut rt = with(vec![shape([0.0, 100.0]), (Kind::note("Later"), [400.0, 200.0, 240.0, 44.0])]);
    pick(&mut rt, 1);
    let (right, note) = (plus(&rt, [1, 0]), at(&rt, 500.0, 220.0));
    drag(&mut rt, right, note);
    assert_eq!(joins(&rt), [[End::Card(1), End::Card(2)]]);
    assert_eq!(steps(&rt), ["Add arrow"]);
    assert_eq!(ui(&rt).selected, BTreeSet::from([1]), "more can be led from the same thing");

    let (down, page) = (plus(&rt, [0, 1]), at(&rt, 80.0, 348.0));
    drag(&mut rt, down, page);
    assert_eq!(rect(&rt, 4), [0.0, 304.0, 160.0, 96.0], "around where it was let go");
    assert_eq!(joins(&rt)[1], [End::Card(1), End::Card(4)]);
    write(&mut rt, "Plant");
    escape(&mut rt);
    assert_eq!(steps(&rt), ["Add arrow", "Add shape"]);

    // Let go where it began, nothing comes of it.
    pick(&mut rt, 1);
    let (left, home) = (plus(&rt, [-1, 0]), at(&rt, 60.0, 140.0));
    drag(&mut rt, left, home);
    assert_eq!(steps(&rt).len(), 2);
}

#[test]
fn a_plus_stands_only_where_theres_room_for_it() {
    let shown = |rt: &Runtime<Molly>| sides(board(rt), ui(rt)).into_iter().map(|(side, _)| side).collect::<Vec<_>>();
    let mut rt = with(vec![
        shape([0.0, 100.0]),
        (Kind::note("Close by"), [176.0, 120.0, 240.0, 44.0]),
        (Kind::Group { title: "Week".into() }, [0.0, 600.0, 300.0, 200.0]),
    ]);
    pick(&mut rt, 1);
    assert_eq!(shown(&rt), [[0, 1], [-1, 0]], "not over the note, and the keys are above");
    toward(&mut rt, Key::Down);
    write(&mut rt, "Next");
    escape(&mut rt);
    pick(&mut rt, 1);
    assert_eq!(shown(&rt), [[-1, 0]], "nor over an arrow");
    assert!(rt.find("board-next-2").is_some() && rt.find("board-next-0").is_none());

    pick(&mut rt, 3);
    assert_eq!(shown(&rt), Vec::<[i8; 2]>::new(), "a group has none");
    pick(&mut rt, 1);
    rt.update(|s, _| {
        s.boards.get_mut(&Some(1)).unwrap().selected.insert(2);
    });
    settle(&mut rt);
    assert_eq!(shown(&rt), Vec::<[i8; 2]>::new(), "nor have several things");
    pick(&mut rt, 1);
    rt.physical_input(PhysicalInput::Modifiers(Mods::default()));
    tap(&mut rt, Key::Text("a".into()), Mods::default());
    assert_eq!(shown(&rt), Vec::<[i8; 2]>::new(), "nor does a tool in hand");
}

#[test]
fn what_comes_next_is_more_of_what_draws_a_flow_and_a_note_after_the_rest() {
    let card = |kind, w, h| Card { id: 1, x: 0.0, y: 0.0, w, h, by: Author::Agent, tone: Tone::Plain, kind };
    let next = |kind, w, h| after(&card(kind, w, h));
    assert_eq!(
        next(Kind::Text { text: "Plan".into(), size: TextSize::Large }, 90.0, 40.0).kind,
        Kind::Text { text: String::new(), size: TextSize::Large }
    );
    let screen = next(Kind::Design { page: None, title: "Home".into(), was: Vec::new() }, 390.0, 844.0);
    assert!(matches!(screen.kind, Kind::Design { .. }) && [screen.w, screen.h] == [390.0, 844.0]);
    let note = next(Kind::note("A long one\nwith\nlines"), 320.0, 90.0);
    assert_eq!((note.kind, note.w), (Kind::note(""), 320.0));
    for kind in [Kind::File { path: "/x/a.txt".into() }, Kind::Chat { chat: 2 }] {
        assert_eq!(next(kind, 240.0, 64.0).kind, Kind::note(""));
    }
}
