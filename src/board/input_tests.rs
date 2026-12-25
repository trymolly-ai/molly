use crate::board::model::{self, ARROW_GAP, MAX_CARDS, MAX_H};
use rune::{ClipboardContent, ClipboardImage, Env, PhysicalInput, Runtime};

use super::*;
use crate::state::FollowupBehavior;
use crate::tests::{hermetic, press, texts_in};
use crate::thread::Thread;

const NOTE: [f32; 4] = [0.0, 0.0, 240.0, 44.0];

pub(in crate::board) fn runtime(s: Molly) -> Runtime<Molly> {
    let mut rt = Runtime::new(s, crate::shell::view, (1240.0, 780.0), Env::new(false, 1.0));
    rt.on_key = Some(crate::shell::on_key);
    rt.frame(0.0);
    settle(&mut rt);
    rt
}

/// Lets the page get to what was asked for.
pub(in crate::board) fn there(rt: &mut Runtime<Molly>) {
    rt.frame(1.0);
    settle(rt);
}

/// What a frame of the app does, and what follows from it.
pub(in crate::board) fn settle(rt: &mut Runtime<Molly>) {
    for _ in 0..2 {
        rt.update(|s, tx| {
            if let Some(key) = s.pending_focus.take() {
                tx.focus(key, false);
            }
            view::tick(s, tx);
        });
        rt.frame(0.0);
    }
}

/// Two chats, the first with `cards` on its open board. The board's 0,0 is well inside the page.
pub(in crate::board) fn with(cards: Vec<(Kind, [f32; 4])>) -> Runtime<Molly> {
    let mut s = hermetic();
    for (id, title) in [(1, "Launch"), (2, "Release notes")] {
        s.threads.push(Thread::new(id, title.into(), None));
    }
    s.next_thread_id = 3;
    s.open_chat(1);
    let b = &mut s.threads[0].board;
    b.open = true;
    for (kind, at) in cards {
        b.add(kind, at, Author::You).unwrap();
    }
    b.tidy();
    b.view = Some(View { scale: 1.0, x: 400.0, y: 300.0 });
    runtime(s)
}

pub(in crate::board) fn notes(at: &[[f32; 2]]) -> Runtime<Molly> {
    with(
        at.iter()
            .enumerate()
            .map(|(i, [x, y])| (Kind::note(format!("Note {}", i + 1)), [*x, *y, 240.0, 44.0]))
            .collect(),
    )
}

pub(in crate::board) fn ui(rt: &Runtime<Molly>) -> &BoardUi {
    &rt.state.boards[&rt.state.board_key()]
}
fn board(rt: &Runtime<Molly>) -> &Board {
    rt.state.board(rt.state.board_key()).unwrap()
}
fn place_of(rt: &Runtime<Molly>, id: CardId) -> [f32; 2] {
    board(rt).get(id).map(|c| [c.x, c.y]).unwrap_or_else(|| panic!("no card {id}"))
}
fn picked(rt: &Runtime<Molly>) -> Vec<CardId> {
    ui(rt).selected.iter().copied().collect()
}
fn steps(rt: &Runtime<Molly>) -> Vec<&'static str> {
    ui(rt).history.steps().map(|s| s.what).collect()
}
fn ids(rt: &Runtime<Molly>) -> Vec<CardId> {
    board(rt).cards.iter().map(|c| c.id).collect()
}

fn said(rt: &Runtime<Molly>, id: CardId) -> String {
    match &board(rt).get(id).unwrap().kind {
        Kind::Note { text, .. } => text.clone(),
        Kind::Group { title } => title.clone(),
        other => panic!("{other:?}"),
    }
}

/// Where a point of the board is in the window.
pub(in crate::board) fn at(rt: &Runtime<Molly>, x: f32, y: f32) -> (f32, f32) {
    let ui = ui(rt);
    let (mid, [w, h]) = (rt.find(CANVAS).expect("the board shows"), ui.size.get());
    let [px, py] = ui.zoom.world_to_screen([x, y]);
    (mid.0 - w / 2.0 + px, mid.1 - h / 2.0 + py)
}

fn hold(rt: &mut Runtime<Molly>, mods: Mods) {
    rt.physical_input(PhysicalInput::Modifiers(mods));
}
fn shift() -> Mods {
    Mods { shift: true, ..Mods::default() }
}
fn cmd() -> Mods {
    Mods { cmd: true, ctrl: !cfg!(target_os = "macos"), ..Mods::default() }
}
fn cmd_shift() -> Mods {
    Mods { shift: true, ..cmd() }
}

/// Past the time in which a second press makes a double one.
fn pause(rt: &mut Runtime<Molly>) {
    rt.frame(1.0);
}

fn down(rt: &mut Runtime<Molly>, (x, y): (f32, f32)) {
    rt.pointer_down(x, y);
    rt.frame(0.0);
}

fn to(rt: &mut Runtime<Molly>, (x, y): (f32, f32)) {
    rt.pointer_move(x, y);
    rt.frame(1.0 / 60.0);
}

fn up(rt: &mut Runtime<Molly>, (x, y): (f32, f32)) {
    rt.pointer_up(x, y);
    settle(rt);
}

pub(in crate::board) fn click(rt: &mut Runtime<Molly>, p: (f32, f32)) {
    pause(rt);
    down(rt, p);
    up(rt, p);
}

pub(in crate::board) fn double(rt: &mut Runtime<Molly>, p: (f32, f32)) {
    click(rt, p);
    down(rt, p);
    up(rt, p);
}

pub(in crate::board) fn drag_by(rt: &mut Runtime<Molly>, from: (f32, f32), by: [f32; 2]) {
    pause(rt);
    down(rt, from);
    to(rt, (from.0 + by[0] / 2.0, from.1 + by[1] / 2.0));
    to(rt, (from.0 + by[0], from.1 + by[1]));
    up(rt, (from.0 + by[0], from.1 + by[1]));
}

fn tap(rt: &mut Runtime<Molly>, key: Key, mods: Mods) {
    press(rt, key, mods);
    settle(rt);
}

fn letter(rt: &mut Runtime<Molly>, words: &str) {
    tap(rt, Key::Text(words.into()), Mods::default());
}
fn command(rt: &mut Runtime<Molly>, c: char) {
    tap(rt, Key::Command(c), cmd());
}

fn focus_board(rt: &mut Runtime<Molly>) {
    rt.update(|_, tx| tx.focus(CANVAS, true));
    settle(rt);
    assert!(on_board(rt));
}

pub(in crate::board) fn on_board(rt: &mut Runtime<Molly>) -> bool {
    let mut on = false;
    rt.update(|_, tx| on = tx.focused() == Some(CANVAS));
    on
}

fn focused_in(rt: &mut Runtime<Molly>, key: &str) -> bool {
    let mut on = false;
    rt.update(|_, tx| on = tx.focus_within(key));
    on
}

pub(in crate::board) fn press_key(rt: &mut Runtime<Molly>, key: &str) {
    // Where it lands: the header's keys glide aside for one another.
    rt.frame(1.0);
    let p = rt.find(key).unwrap_or_else(|| panic!("{key} should be on the page"));
    click(rt, p);
}

fn agent(rt: &mut Runtime<Molly>, change: impl FnOnce(&mut Board)) {
    rt.update(|s, _| {
        s.edit_board(Some(1), Author::Agent, "Edit", change);
    });
    settle(rt);
}

fn folder(name: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("molly-board-{name}-{}", uuid::Uuid::now_v7()));
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

// ── What the pointer finds, and shapes ──

#[test]
fn a_press_finds_the_front_card_and_its_sides() {
    let mut rt = with(vec![
        (Kind::note("Under"), [0.0, 0.0, 240.0, 44.0]),
        (Kind::note("Over"), [200.0, 0.0, 240.0, 44.0]),
        (Kind::Group { title: "Week".into() }, [0.0, 200.0, 400.0, 240.0]),
        (Kind::Chat { chat: 2 }, [500.0, 0.0, 240.0, 64.0]),
        (Kind::File { path: "/x/plan.txt".into() }, [500.0, 100.0, 240.0, 64.0]),
        (Kind::File { path: "/x/hero.PNG".into() }, [500.0, 200.0, 240.0, 160.0]),
    ]);
    let find = |rt: &Runtime<Molly>, x: f32, y: f32| hit(board(rt), ui(rt), ui(rt).zoom.world_to_screen([x, y]));
    assert_eq!(find(&rt, 100.0, 20.0), Hit::Card(1));
    assert_eq!(find(&rt, 220.0, 20.0), Hit::Card(2), "the one in front");
    assert_eq!(find(&rt, 440.0, 20.0), Hit::Edge(2, [1, 0]));
    assert_eq!(find(&rt, 443.0, 20.0), Hit::Edge(2, [1, 0]), "a little outside counts");
    assert_eq!(find(&rt, 446.0, 20.0), Hit::Page);
    assert_eq!(find(&rt, 0.0, 20.0), Hit::Edge(1, [-1, 0]));
    assert_eq!(find(&rt, 100.0, 1.0), Hit::Card(1), "a note has no top to pull");
    assert_eq!(find(&rt, 1.0, 201.0), Hit::Edge(3, [-1, -1]));
    assert_eq!(find(&rt, 399.0, 439.0), Hit::Edge(3, [1, 1]));
    assert_eq!(find(&rt, 200.0, 439.0), Hit::Edge(3, [0, 1]));
    assert_eq!(find(&rt, 739.0, 63.0), Hit::Edge(4, [1, 1]), "a chat grows both ways");
    assert_eq!(find(&rt, 739.0, 163.0), Hit::Edge(5, [1, 0]), "and so does a plain file");
    assert_eq!(find(&rt, 739.0, 359.0), Hit::Edge(6, [1, 1]), "a picture has corners");
    assert_eq!(find(&rt, -300.0, -300.0), Hit::Page);

    // From far away a small card is all card: there would be nothing left between its sides.
    rt.update(|s, tx| s.boards.get_mut(&Some(1)).unwrap().look(View { scale: 0.25, x: 0.0, y: 0.0 }, tx));
    rt.frame(0.0);
    assert_eq!(find(&rt, 0.0, 20.0), Hit::Edge(1, [-1, 0]), "60 points across still has sides");
    rt.update(|s, tx| {
        s.edit_board(Some(1), Author::You, "Resize", |b| b.get_mut(1).unwrap().w = 160.0);
        s.boards.get_mut(&Some(1)).unwrap().look(View { scale: 0.25, x: 0.0, y: 0.0 }, tx);
    });
    assert_eq!(find(&rt, 159.0, 20.0), Hit::Card(1), "40 doesn't");
}

#[test]
fn pulling_a_side_keeps_the_side_across_from_it() {
    let card = |kind, r: [f32; 4]| Card {
        id: 1,
        x: r[0],
        y: r[1],
        w: r[2],
        h: r[3],
        by: Author::You,
        tone: Default::default(),
        kind,
    };
    let note = card(Kind::note("One line"), NOTE);
    let natural = |w| cards::natural_height(&note.kind, w).unwrap();
    assert_eq!(
        pulled(&note, [1, 0], [61.0, 500.0], false),
        [0.0, 0.0, 304.0, natural(304.0)],
        "on the grid, as tall as its words"
    );
    assert_eq!(pulled(&note, [1, 0], [-900.0, 0.0], false)[2], MIN_W);
    assert_eq!(pulled(&note, [1, 0], [90_000.0, 0.0], false)[2], MAX_W);
    let [x, _, w, _] = pulled(&note, [-1, 0], [40.0, 0.0], false);
    assert_eq!((x, x + w), (40.0, 240.0));
    let [x, _, w, _] = pulled(&note, [-1, 0], [900.0, 0.0], false);
    assert_eq!((w, x + w), (MIN_W, 240.0), "it stops, and doesn't push the card along");

    let group = card(Kind::Group { title: String::new() }, [0.0, 0.0, 400.0, 280.0]);
    assert_eq!(pulled(&group, [1, 1], [40.0, 24.0], false), [0.0, 0.0, 440.0, 304.0]);
    assert_eq!(pulled(&group, [-1, -1], [40.0, 24.0], false), [40.0, 24.0, 360.0, 256.0]);
    assert_eq!(pulled(&group, [0, 1], [500.0, -900.0], false), [0.0, 0.0, 400.0, GROUP_HEAD + GAP]);

    let picture = card(Kind::File { path: "hero.png".into() }, [0.0, 0.0, 300.0, 200.0]);
    for (side, by) in [
        ([1, 0], [90.0, 0.0]),
        ([0, 1], [0.0, 90.0]),
        ([1, 1], [90.0, 10.0]),
        ([-1, -1], [-90.0, 4.0]),
        ([1, 1], [-9_000.0, -9_000.0]),
        ([1, 1], [9_000.0, 9_000.0]),
    ] {
        let [x, y, w, h] = pulled(&picture, side, by, false);
        assert!((w / h - 1.5).abs() < 0.01, "{side:?} {by:?} keeps its shape: {w} by {h}");
        assert!(w >= MIN_W && h >= MIN_H && w <= MAX_W && h <= MAX_H, "{w} by {h}");
        if side[0] < 0 {
            assert!((x + w - 300.0).abs() < 0.01 && (y + h - 200.0).abs() < 0.01);
        }
    }
    // A panorama can't be both wide enough and tall enough by the usual limits.
    let strip = card(Kind::File { path: "wide.png".into() }, [0.0, 0.0, 1_600.0, 40.0]);
    for by in [-3_000.0, 0.0, 3_000.0] {
        assert!(pulled(&strip, [1, 0], [by, 0.0], false).iter().all(|v| v.is_finite()));
    }
}

#[test]
fn cards_read_in_lines_with_what_a_group_holds_after_it() {
    let rt = with(vec![
        (Kind::note("Right, a hair higher"), [300.0, -6.0, 240.0, 44.0]),
        (Kind::note("Left"), [0.0, 0.0, 240.0, 44.0]),
        (Kind::note("Under"), [0.0, 60.0, 240.0, 44.0]),
        (Kind::Group { title: "Week".into() }, [0.0, 200.0, 600.0, 200.0]),
        (Kind::note("Second in week"), [300.0, 260.0, 240.0, 44.0]),
        (Kind::note("First in week"), [16.0, 260.0, 240.0, 44.0]),
        (Kind::note("Beside the group"), [640.0, 200.0, 240.0, 44.0]),
    ]);
    let all: BTreeSet<CardId> = ids(&rt).into_iter().collect();
    assert_eq!(reading_order(board(&rt), &all), [2, 1, 3, 4, 6, 5, 7]);
    assert_eq!(
        reading_order(board(&rt), &BTreeSet::from([5, 6])),
        [6, 5],
        "without the group they stand by themselves"
    );
    assert!(reading_order(board(&rt), &BTreeSet::new()).is_empty());
    assert!(reading_order(board(&rt), &BTreeSet::from([99])).is_empty());
}

#[test]
fn reading_order_names_every_card_once() {
    let mut b = Board::default();
    let mut n = 7u32;
    let mut some = |most: u32| {
        n = n.wrapping_mul(1_103_515_245).wrapping_add(12_345);
        (n >> 16) % most
    };
    for _ in 0..200 {
        let kind = if some(5) == 0 { Kind::Group { title: String::new() } } else { Kind::note("x") };
        let at = [some(2_000) as f32, some(2_000) as f32, 120.0 + some(600) as f32, 60.0 + some(600) as f32];
        b.add(kind, at, Author::You);
    }
    b.tidy();
    let all: BTreeSet<CardId> = b.cards.iter().map(|c| c.id).collect();
    let order = reading_order(&b, &all);
    assert_eq!(order.len(), all.len());
    assert_eq!(order.iter().copied().collect::<BTreeSet<_>>(), all);
}

#[test]
fn everything_fits_above_the_chat_box_and_never_larger_than_life() {
    let rt = notes(&[[0.0, 0.0]]);
    let ui = ui(&rt);
    assert_eq!(fitting([0.0, 0.0, 100.0, 40.0], ui).scale, 1.0);
    assert_eq!(fitting([0.0, 0.0, 90_000.0, 40.0], ui).scale, view::ZOOM[0]);
    let all = [-300.0, 50.0, 2_000.0, 900.0];
    let v = fitting(all, ui);
    let [w, h] = ui.size.get();
    let place = |x: f32, y: f32| [w / 2.0 + (x - v.x) * v.scale, h / 2.0 + (y - v.y) * v.scale];
    let ([x0, y0], [x1, y1]) = (place(all[0], all[1]), place(all[0] + all[2], all[1] + all[3]));
    assert!(
        x0 >= 24.0 && y0 >= 24.0 && x1 <= w - 24.0 && y1 <= h - ui.dock.get() - 24.0,
        "{x0} {y0} {x1} {y1} in {w} by {h}, box {}",
        ui.dock.get()
    );
    assert!((x0 - (w - x1)).abs() < 0.5 && (y0 - (h - ui.dock.get() - y1)).abs() < 0.5, "in the middle of what's free");
}

#[test]
fn a_board_of_words_opens_large_enough_to_read() {
    // What shows of a board that has never been looked at, in its own points, clear of the tools and the chat box.
    let opened = |cards: Vec<(Kind, [f32; 4])>| {
        let rt = with(cards);
        let (ui, v) = (ui(&rt), first_view(&Board { view: None, ..board(&rt).clone() }, ui(&rt)));
        let [w, h] = ui.size.get();
        let (left, top) = (v.x - w / 2.0 / v.scale, v.y - h / 2.0 / v.scale);
        (
            v,
            [left, top + view::TOOLS_FOOT / v.scale, w / v.scale, (h - view::TOOLS_FOOT - ui.dock.get()) / v.scale],
            fitting_all(board(&rt).cards.iter(), ui, 1.0).unwrap(),
        )
    };
    let note = |x: f32, y: f32| (Kind::note("Read me"), [x, y, 240.0, 44.0]);
    let whole = |seen: [f32; 4], [x, y]: [f32; 2]| {
        model::contains(seen, [x, y]) && model::contains(seen, [x + 240.0, y + 44.0])
    };

    let (v, _, all) = opened(vec![note(0.0, 0.0), note(300.0, 0.0)]);
    assert_eq!(v, all, "a small board shows whole");
    let (v, seen, all) = opened(vec![note(0.0, 0.0), note(4_000.0, 0.0), note(0.0, 100.0), note(0.0, 3_000.0)]);
    assert!(all.scale < 0.5 && v.scale == READS);
    assert!(whole(seen, [0.0, 0.0]) && whole(seen, [0.0, 100.0]), "from its beginning: {seen:?}");
    let (v, seen, _) = opened(vec![note(3_000.0, 0.0), note(2_000.0, 1_500.0), note(0.0, 4_000.0)]);
    assert!(v.scale == READS && whole(seen, [3_000.0, 0.0]), "never on an empty corner: {seen:?}");
    let design =
        |x: f32| (Kind::Design { page: None, title: "Shop".into(), was: Vec::new() }, [x, 0.0, 1_280.0, 800.0]);
    let (v, _, all) = opened(vec![design(0.0), design(1_400.0), note(0.0, 900.0)]);
    assert_eq!(v, all, "designs are looked at");
}

#[test]
fn a_designs_name_is_clear_of_the_header_when_everything_fits() {
    let name = crate::board::cards::design::NAME_H;
    let mut rt =
        with(vec![(Kind::Design { page: None, title: "Tides".into(), was: Vec::new() }, [0.0, 0.0, 1_280.0, 800.0])]);
    for size in [[540.0, 460.0], [1_200.0, 700.0], [2_400.0, 700.0]] {
        let ui = ui(&rt);
        ui.size.set(size);
        let v = fitting_all(board(&rt).cards.iter(), ui, 1.0).unwrap();
        let top = |y: f32| size[1] / 2.0 + (y - v.y) * v.scale;
        assert!(top(0.0) - name >= view::TOOLS_FOOT - 0.5, "{size:?}: {}", top(0.0));
        assert!(top(800.0) <= size[1] - ui.dock.get(), "{size:?}");
    }
    // Under something else its name takes no room of its own.
    rt.update(|s, _| {
        s.edit_board(Some(1), Author::You, "Add", |b| b.add(Kind::note("n"), [0.0, -200.0, 240.0, 44.0], Author::You));
    });
    let ui = ui(&rt);
    assert_eq!(fitting_all(board(&rt).cards.iter(), ui, 1.0), board(&rt).bounds().map(|all| fitting(all, ui)));
}

#[test]
fn a_designs_name_is_never_written_over_whats_above_it() {
    let design = |title: &str| Kind::Design { page: None, title: title.into(), was: Vec::new() };
    let mut rt = with(vec![(design("Shop"), [0.0, 0.0, 600.0, 400.0]), (design("Cart"), [0.0, 444.0, 600.0, 400.0])]);
    let look = |rt: &mut Runtime<Molly>, scale: f32| {
        rt.update(|s, tx| s.boards.get_mut(&Some(1)).unwrap().look(View { scale, x: 300.0, y: 422.0 }, tx));
        settle(rt);
    };
    let press_name = |rt: &mut Runtime<Molly>, y: f32| {
        focus_board(rt);
        command(rt, 'a');
        tap(rt, Key::Escape, Mods::default());
        let (px, py) = at(rt, 40.0, y);
        click(rt, (px, py - 10.0));
        picked(rt)
    };
    let named = |rt: &Runtime<Molly>| ["Shop", "Cart"].map(|name| texts_in(rt, CANVAS).iter().any(|t| t == name));
    look(&mut rt, 0.5);
    assert_eq!(named(&rt), [true, true]);
    assert_eq!(press_name(&mut rt, 444.0), [2], "it's held by its name");
    look(&mut rt, 0.2);
    assert!(press_name(&mut rt, 1_300.0).is_empty());
    assert_eq!(named(&rt), [true, false], "no room between the two");
    assert_eq!(press_name(&mut rt, 444.0), [1], "what's drawn there is what's pressed");
    let middle = at(&rt, 300.0, 700.0);
    click(&mut rt, middle);
    assert_eq!(named(&rt), [true, true], "but always for the one that's selected");
}

#[test]
fn a_count_says_what_it_counts() {
    let card =
        |kind| Card { id: 1, x: 0.0, y: 0.0, w: 240.0, h: 40.0, by: Author::You, tone: Default::default(), kind };
    let (note, file, hero) =
        (card(Kind::note("a")), card(Kind::File { path: "a.txt".into() }), card(Kind::File { path: "a.JPG".into() }));
    assert_eq!(noun([&note]), "note");
    assert_eq!(noun([&note, &note]), "notes");
    assert_eq!(noun([&note, &file]), "things");
    assert_eq!(noun([&hero, &hero]), "pictures");
    assert_eq!(noun([]), "things");
}

#[test]
fn a_design_put_down_with_its_letter_hides_nothing() {
    let mut rt = notes(&[[0.0, 0.0]]);
    let put = |rt: &mut Runtime<Molly>, x: f32, y: f32| {
        let beside = at(rt, x, y);
        focus_board(rt);
        to(rt, beside);
        letter(rt, "d");
        board(rt).cards.last().unwrap().clone()
    };
    let one = put(&mut rt, 300.0, 20.0);
    assert!(matches!(one.kind, Kind::Design { page: None, .. }));
    let note = board(&rt).get(1).unwrap().rect();
    assert!(!overlaps(one.rect(), note), "{:?} over {note:?}", one.rect());
    // With room for it, it goes around the pointer.
    rt.update(|s, tx| {
        s.step_board(Some(1), false);
        s.boards.get_mut(&Some(1)).unwrap().look(View { scale: 0.2, x: 0.0, y: 0.0 }, tx)
    });
    settle(&mut rt);
    let two = put(&mut rt, 1_200.0, 1_000.0);
    let [x, y] = two.middle();
    assert!((x - 1_200.0).abs() <= 8.0 && (y - 1_000.0).abs() <= 8.0, "{:?}", two.rect());
}

#[test]
fn a_new_design_leaves_the_names_of_designs_to_be_read() {
    let mut b = Board::default();
    let design = || Kind::Design { page: None, title: "Tides".into(), was: Vec::new() };
    let size = [390.0, 844.0];
    let first = b.free_spot_for(&design(), size, [0.0, 0.0], None);
    assert_eq!(first, [-192.0, -424.0], "in the middle when there's nothing else");
    b.add(design(), [first[0], first[1], size[0], size[1]], Author::You);
    // Over it, under it, and with a note right over that one.
    for near in [[0.0, -700.0], [0.0, 700.0]] {
        let [_, y] = b.free_spot_for(&design(), size, near, None);
        let gap = if y < first[1] { first[1] - (y + size[1]) } else { y - (first[1] + size[1]) };
        assert!(gap >= 64.0, "{gap}");
        let [x, y] = b.free_spot_for(&Kind::note("n"), [240.0, 44.0], [near[0], near[1] * 0.7], None);
        assert!(!overlaps([x, y, 240.0, 44.0], [first[0], first[1] - 48.0, size[0], size[1] + 48.0]));
    }
}

// ── Selecting ──

#[test]
fn presses_select_add_and_let_go() {
    let mut rt = notes(&[[0.0, 0.0], [300.0, 0.0], [600.0, 0.0]]);
    let (one, two, three) = (at(&rt, 100.0, 20.0), at(&rt, 400.0, 20.0), at(&rt, 700.0, 20.0));
    click(&mut rt, one);
    assert_eq!(picked(&rt), [1]);
    assert!(on_board(&mut rt), "a press on a card gives the board the keyboard");
    click(&mut rt, two);
    assert_eq!(picked(&rt), [2]);
    hold(&mut rt, shift());
    click(&mut rt, one);
    assert_eq!(picked(&rt), [1, 2]);
    hold(&mut rt, cmd());
    click(&mut rt, three);
    assert_eq!(picked(&rt), [1, 2, 3]);
    click(&mut rt, one);
    assert_eq!(picked(&rt), [2, 3], "again takes it back out");
    hold(&mut rt, Mods::default());
    click(&mut rt, two);
    assert_eq!(picked(&rt), [2], "a plain press on one of them picks it alone");
    let away = at(&rt, 100.0, 300.0);
    hold(&mut rt, shift());
    click(&mut rt, away);
    assert_eq!(picked(&rt), [2], "a press beside a card with ⇧ held loses nothing");
    hold(&mut rt, Mods::default());
    click(&mut rt, away);
    assert!(picked(&rt).is_empty());
    assert_eq!(steps(&rt), Vec::<&str>::new(), "looking changes nothing");
}

#[test]
fn a_drag_with_shift_draws_a_box_around_cards() {
    let mut rt = with(vec![
        (Kind::note("One"), [0.0, 0.0, 240.0, 44.0]),
        (Kind::note("Two"), [0.0, 80.0, 240.0, 44.0]),
        (Kind::Group { title: "Week".into() }, [300.0, 0.0, 400.0, 200.0]),
        (Kind::note("In the week"), [320.0, 60.0, 240.0, 44.0]),
    ]);
    hold(&mut rt, shift());
    let from = at(&rt, -40.0, -40.0);
    drag_by(&mut rt, from, [100.0, 60.0]);
    assert_eq!(picked(&rt), [1]);
    let from = at(&rt, 280.0, 150.0);
    drag_by(&mut rt, from, [60.0, -70.0]);
    assert_eq!(picked(&rt), [1, 4], "on top of what was selected; a group only once all of it is in");
    let from = at(&rt, 720.0, 220.0);
    drag_by(&mut rt, from, [-460.0, -240.0]);
    assert_eq!(picked(&rt), [1, 3], "a group stands for what it holds");

    // Begun in a group, where a plain drag would carry the group.
    hold(&mut rt, Mods::default());
    let away = at(&rt, 100.0, 300.0);
    click(&mut rt, away);
    hold(&mut rt, shift());
    let from = at(&rt, 600.0, 180.0);
    drag_by(&mut rt, from, [-100.0, -100.0]);
    assert_eq!(picked(&rt), [4]);
    assert_eq!(place_of(&rt, 3), [300.0, 0.0]);

    // Taken back, it leaves what was there before.
    let from = at(&rt, -40.0, -40.0);
    pause(&mut rt);
    down(&mut rt, from);
    to(&mut rt, (from.0 + 100.0, from.1 + 200.0));
    assert_eq!(picked(&rt), [1, 2, 4]);
    assert!(rt.find("board-pick").is_some());
    tap(&mut rt, Key::Escape, Mods::default());
    assert_eq!(picked(&rt), [4]);
    up(&mut rt, from);
    assert_eq!(ui(&rt).gesture, Gesture::Idle);
    assert!(rt.find("board-pick").is_none());
}

// ── Moving ──

#[test]
fn a_drag_moves_the_selection_once_and_lands_on_the_grid() {
    let mut rt = notes(&[[0.0, 0.0], [300.0, 4.0], [600.0, 0.0]]);
    rt.check_live_only(false);
    let (one, two) = (at(&rt, 100.0, 20.0), at(&rt, 400.0, 20.0));
    click(&mut rt, one);
    hold(&mut rt, shift());
    click(&mut rt, two);
    hold(&mut rt, Mods::default());
    pause(&mut rt);
    down(&mut rt, one);
    to(&mut rt, (one.0 + 1.0, one.1 + 1.0));
    assert!(!ui(&rt).gesture.moving(), "a hand isn't still, and that's no drag");
    to(&mut rt, (one.0 + 30.0, one.1 + 50.0));
    assert!(matches!(ui(&rt).gesture, Gesture::Move { .. }));
    assert_eq!(place_of(&rt, 1), [0.0, 0.0], "the board waits for the hand to let go");
    assert_eq!(ui(&rt).moved.get(), [32.0, 48.0]);
    assert!(rt.find("board-keys").is_none(), "the keys over the selection step aside");
    let built = rt.stats.rebuilds;
    for i in 0..40 {
        to(&mut rt, (one.0 + 30.0 + i as f32, one.1 + 50.0));
    }
    assert_eq!(rt.stats.rebuilds, built, "only what's in hand moves");
    up(&mut rt, (one.0 + 69.0, one.1 + 50.0));
    assert_eq!(
        [place_of(&rt, 1), place_of(&rt, 2), place_of(&rt, 3)],
        [[72.0, 48.0], [372.0, 52.0], [600.0, 0.0]],
        "the one in hand lands on the grid; the others keep their places to it"
    );
    assert_eq!(steps(&rt), ["Move"]);
    assert_eq!(ui(&rt).moved.get(), [0.0; 2]);
    assert!(rt.find("board-keys").is_some());
    command(&mut rt, 'z');
    assert_eq!([place_of(&rt, 1), place_of(&rt, 2)], [[0.0, 0.0], [300.0, 4.0]]);
}

#[test]
fn what_is_dragged_goes_over_the_rest_and_lies_on_top_where_it_lands() {
    let mut rt = with(vec![
        (Kind::Group { title: "Week".into() }, [0.0, 0.0, 300.0, 200.0]),
        (Kind::note("In the week"), [16.0, 60.0, 240.0, 44.0]),
        (Kind::Group { title: "Later".into() }, [400.0, 0.0, 300.0, 200.0]),
        (Kind::note("In front"), [420.0, 60.0, 240.0, 44.0]),
    ]);
    let was = ids(&rt);
    assert_eq!(was, [3, 1, 2, 4], "groups lie under the notes");
    let head = at(&rt, 150.0, 20.0);
    pause(&mut rt);
    down(&mut rt, head);
    to(&mut rt, (head.0 + 200.0, head.1));
    to(&mut rt, (head.0 + 400.0, head.1));
    let drawn: Vec<String> =
        rt.elements().into_iter().filter_map(|e| e.key).filter(|k| k.starts_with("board-place-")).collect();
    assert_eq!(drawn, ["board-place-3", "board-place-1", "board-place-4", "board-place-2"]);
    up(&mut rt, (head.0 + 400.0, head.1));
    assert_eq!(ids(&rt), [3, 1, 4, 2]);
    let both = at(&rt, 430.0, 80.0);
    click(&mut rt, both);
    assert_eq!(picked(&rt), [2]);
    command(&mut rt, 'z');
    assert_eq!(ids(&rt), was, "Undo puts it back under, too");
}

#[test]
fn a_drag_stops_at_even_gaps_and_marks_them() {
    let marked = |rt: &Runtime<Molly>| {
        ui(rt).guides.borrow().iter().filter(|[a, b]| (a[0] - b[0]).hypot(a[1] - b[1]) == EVEN).count() / 2
    };
    let carried = |others: &[[f32; 2]], to_there: [f32; 2]| {
        let mut rt = notes(&[others, &[[500.0, 420.0]]].concat());
        let from = at(&rt, 620.0, 442.0);
        let there = (from.0 + to_there[0] - 500.0, from.1 + to_there[1] - 420.0);
        down(&mut rt, from);
        for p in [(from.0 - 30.0, from.1 - 30.0), there] {
            to(&mut rt, p);
        }
        let marks = marked(&rt);
        up(&mut rt, there);
        assert!(ui(&rt).guides.borrow().is_empty(), "they go with the drag");
        (place_of(&rt, others.len() as CardId + 1), marks)
    };
    // As far below the second as that is from the first, and in the middle between two.
    assert_eq!(carried(&[[0.0, 0.0], [0.0, 100.0]], [2.0, 203.0]), ([0.0, 200.0], 2));
    assert_eq!(carried(&[[0.0, 0.0], [0.0, 300.0]], [2.0, 147.0]), ([0.0, 150.0], 2));
    // What isn't in a row with it says nothing about its gaps.
    assert_eq!(carried(&[[0.0, 0.0], [300.0, 100.0]], [2.0, 207.0]).1, 0);
}

#[test]
fn dragging_leaves_no_stale_picture() {
    let mut rt = notes(&[[0.0, 0.0], [300.0, 0.0]]);
    let one = at(&rt, 100.0, 20.0);
    pause(&mut rt);
    down(&mut rt, one);
    for i in 0..60 {
        to(&mut rt, (one.0 + 3.0 * i as f32, one.1 + 2.0 * i as f32));
    }
    up(&mut rt, (one.0 + 180.0, one.1 + 120.0));
    let (x, y) = at(&rt, 700.0, 400.0);
    for i in 0..60 {
        rt.wheel_xy(x, y, if i % 2 == 0 { 6.0 } else { -4.0 }, 3.0);
        rt.frame(1.0 / 60.0);
    }
    for _ in 0..40 {
        rt.frame(1.0 / 60.0);
    }
    assert!(rt.live_only_warnings().is_empty(), "{:?}", rt.live_only_warnings());
}

#[test]
fn a_press_that_selects_can_go_on_to_drag() {
    let mut rt = notes(&[[0.0, 0.0], [300.0, 0.0]]);
    let (one, two) = (at(&rt, 100.0, 20.0), at(&rt, 400.0, 20.0));
    click(&mut rt, one);
    drag_by(&mut rt, two, [0.0, 80.0]);
    assert_eq!([place_of(&rt, 1), place_of(&rt, 2)], [[0.0, 0.0], [304.0, 80.0]], "onto the grid");
    assert_eq!(picked(&rt), [2]);
}

#[test]
fn a_group_carries_what_it_holds_and_cards_can_leave_it() {
    let mut rt = with(vec![
        (Kind::Group { title: "Week".into() }, [0.0, 0.0, 400.0, 200.0]),
        (Kind::note("Inside"), [16.0, 60.0, 240.0, 44.0]),
        (Kind::note("Outside"), [500.0, 0.0, 240.0, 44.0]),
    ]);
    let head = at(&rt, 200.0, 20.0);
    drag_by(&mut rt, head, [40.0, 80.0]);
    assert_eq!([place_of(&rt, 1), place_of(&rt, 2), place_of(&rt, 3)], [[40.0, 80.0], [56.0, 140.0], [500.0, 0.0]]);
    let inside = at(&rt, 100.0, 160.0);
    drag_by(&mut rt, inside, [0.0, 240.0]);
    let head = at(&rt, 200.0, 100.0);
    drag_by(&mut rt, head, [-40.0, -80.0]);
    assert_eq!([place_of(&rt, 1), place_of(&rt, 2)], [[0.0, 0.0], [56.0, 384.0]], "out of the group, it stays behind");
}

#[test]
fn escape_puts_a_dragged_card_back() {
    let mut rt = notes(&[[0.0, 0.0]]);
    let one = at(&rt, 100.0, 20.0);
    down(&mut rt, one);
    to(&mut rt, (one.0 + 80.0, one.1 + 80.0));
    tap(&mut rt, Key::Escape, Mods::default());
    assert_eq!(ui(&rt).gesture, Gesture::Idle);
    assert_eq!(ui(&rt).moved.get(), [0.0; 2]);
    assert_eq!(picked(&rt), [1], "Escape steps back once: out of the drag");
    to(&mut rt, (one.0 + 120.0, one.1 + 80.0));
    up(&mut rt, (one.0 + 120.0, one.1 + 80.0));
    assert_eq!(place_of(&rt, 1), [0.0, 0.0]);
    assert!(steps(&rt).is_empty());
}

#[test]
fn a_drag_ends_soundly_outside_the_window_or_when_the_system_takes_it() {
    let mut rt = notes(&[[0.0, 0.0]]);
    let one = at(&rt, 100.0, 20.0);
    down(&mut rt, one);
    to(&mut rt, (one.0 + 40.0, one.1));
    to(&mut rt, (one.0 + 40.0, -400.0));
    up(&mut rt, (one.0 + 40.0, -400.0));
    assert_eq!(ui(&rt).gesture, Gesture::Idle);
    assert_eq!(steps(&rt), ["Move"]);
    assert!(place_of(&rt, 1)[1] < -300.0);

    let [x, y] = place_of(&rt, 1);
    rt.update(|s, tx| s.boards.get_mut(&Some(1)).unwrap().look(View { scale: 1.0, x, y }, tx));
    rt.frame(0.0);
    let one = at(&rt, x + 100.0, y + 20.0);
    pause(&mut rt);
    down(&mut rt, one);
    to(&mut rt, (one.0 + 80.0, one.1));
    rt.cancel_pointer();
    settle(&mut rt);
    assert_eq!(place_of(&rt, 1), [x, y], "taken away, it goes back");
    assert_eq!(ui(&rt).gesture, Gesture::Idle);
    assert_eq!(steps(&rt), ["Move"]);
}

#[test]
fn the_agent_can_take_away_the_card_in_hand() {
    let mut rt = notes(&[[0.0, 0.0], [300.0, 0.0]]);
    let (one, two) = (at(&rt, 100.0, 20.0), at(&rt, 400.0, 20.0));
    click(&mut rt, one);
    hold(&mut rt, shift());
    click(&mut rt, two);
    hold(&mut rt, Mods::default());
    pause(&mut rt);
    down(&mut rt, one);
    to(&mut rt, (one.0 + 40.0, one.1 + 40.0));
    agent(&mut rt, |b| b.remove(&BTreeSet::from([1])));
    to(&mut rt, (one.0 + 80.0, one.1 + 80.0));
    assert_eq!(ui(&rt).moved.get(), [84.0, 80.0], "the rest still follow, onto the grid");
    up(&mut rt, (one.0 + 80.0, one.1 + 80.0));
    assert_eq!(ids(&rt), [2]);
    assert_eq!(place_of(&rt, 2), [384.0, 80.0]);
    assert_eq!(picked(&rt), [2]);

    // The last one too: there's nothing left to move, and no step for it.
    let two = at(&rt, 480.0, 100.0);
    pause(&mut rt);
    down(&mut rt, two);
    to(&mut rt, (two.0 + 40.0, two.1));
    agent(&mut rt, |b| b.cards.clear());
    to(&mut rt, (two.0 + 80.0, two.1));
    up(&mut rt, (two.0 + 80.0, two.1));
    assert_eq!(steps(&rt), ["Edit", "Move", "Edit"]);
    assert_eq!(ui(&rt).gesture, Gesture::Idle);

    // Between the press and the drag.
    rt.update(|s, _| {
        s.step_board(Some(1), false);
    });
    settle(&mut rt);
    let two = at(&rt, 480.0, 100.0);
    pause(&mut rt);
    down(&mut rt, two);
    agent(&mut rt, |b| b.cards.clear());
    to(&mut rt, (two.0 + 40.0, two.1));
    up(&mut rt, (two.0 + 40.0, two.1));
    assert_eq!(ui(&rt).gesture, Gesture::Idle);
}

#[test]
fn what_is_in_hand_stays_there_when_the_agent_moves_it() {
    let mut rt = notes(&[[0.0, 0.0]]);
    let one = at(&rt, 100.0, 20.0);
    let drawn = |rt: &Runtime<Molly>| {
        rt.elements().into_iter().find(|e| e.key.as_deref() == Some("board-place-1")).unwrap().rect
    };
    down(&mut rt, one);
    to(&mut rt, (one.0 + 40.0, one.1));
    rt.frame(1.0);
    let held = drawn(&rt);
    agent(&mut rt, |b| b.shift(&BTreeSet::from([1]), 0.0, 160.0));
    for _ in 0..3 {
        rt.frame(0.1);
        assert_eq!(drawn(&rt), held, "it doesn't leave the pointer");
    }
    to(&mut rt, (one.0 + 80.0, one.1));
    up(&mut rt, (one.0 + 80.0, one.1));
    assert_eq!(place_of(&rt, 1), [80.0, 0.0], "it's where the person put it");

    // Not put down after all, it's where the agent has it.
    let one = at(&rt, 180.0, 20.0);
    pause(&mut rt);
    down(&mut rt, one);
    to(&mut rt, (one.0 + 40.0, one.1));
    agent(&mut rt, |b| b.shift(&BTreeSet::from([1]), 0.0, 160.0));
    tap(&mut rt, Key::Escape, Mods::default());
    up(&mut rt, (one.0 + 40.0, one.1));
    assert_eq!(place_of(&rt, 1), [80.0, 160.0]);
}

#[test]
fn a_side_being_pulled_stays_with_the_pointer_when_the_agent_moves_the_card() {
    let mut rt = notes(&[[0.0, 0.0]]);
    let side = at(&rt, 239.0, 20.0);
    down(&mut rt, side);
    to(&mut rt, (side.0 + 80.0, side.1));
    agent(&mut rt, |b| b.shift(&BTreeSet::from([1]), -40.0, 0.0));
    up(&mut rt, (side.0 + 80.0, side.1));
    let [x, _, w, _] = board(&rt).get(1).unwrap().rect();
    assert_eq!([x, x + w], [-40.0, 320.0]);
}

#[test]
fn nothing_lines_up_with_what_has_not_come_yet() {
    let mut rt = notes(&[[0.0, 0.0]]);
    let one = at(&rt, 100.0, 20.0);
    down(&mut rt, one);
    to(&mut rt, (one.0 + 20.0, one.1));
    // Not `agent`, which lets time pass until they've come.
    rt.update(|s, _| {
        s.edit_board(Some(1), Author::Agent, "Edit", |b| {
            for i in 0..9 {
                b.add(Kind::note("x"), [51.0, 200.0 + 60.0 * i as f32, 240.0, 44.0], Author::Agent);
            }
        });
    });
    to(&mut rt, (one.0 + 50.0, one.1));
    assert!(ui(&rt).glide.hides(10), "still to come");
    assert_eq!(ui(&rt).moved.get(), [48.0, 0.0], "on the grid, not at 51 with them");
}

#[test]
fn zooming_and_scrolling_keep_a_dragged_card_in_hand() {
    let mut rt = notes(&[[0.0, 0.0]]);
    let one = at(&rt, 100.0, 20.0);
    down(&mut rt, one);
    let p = (one.0 + 80.0, one.1 + 80.0);
    to(&mut rt, p);
    for delta in [-0.4, 0.9, -0.2] {
        rt.magnify_event(MagnifyEvent::new(delta).at(p.0, p.1));
        rt.frame(1.0 / 60.0);
    }
    rt.wheel_xy(p.0, p.1, -60.0, 90.0);
    rt.frame(1.0 / 60.0);
    let scale = ui(&rt).zoom.scale();
    assert!(scale != 1.0);
    let origin = at(&rt, 0.0, 0.0);
    let [mx, my] = ui(&rt).moved.get();
    let held = [(p.0 - origin.0) / scale - mx, (p.1 - origin.1) / scale - my];
    assert!(
        (held[0] - 100.0).abs() <= GRID && (held[1] - 20.0).abs() <= GRID,
        "the same spot of it is under the pointer: {held:?}"
    );
    up(&mut rt, p);
    let [x, y] = place_of(&rt, 1);
    assert_eq!([x, y], [mx, my], "and it lands where it was held");
}

#[test]
fn a_drag_near_the_edge_scrolls_the_page() {
    let mut rt = notes(&[[0.0, 0.0]]);
    let one = at(&rt, 100.0, 20.0);
    let was = ui(&rt).view();
    let (mid, [w, _]) = (rt.find(CANVAS).unwrap(), ui(&rt).size.get());
    let edge = (mid.0 + w / 2.0 - 6.0, mid.1 - 100.0);
    down(&mut rt, one);
    to(&mut rt, edge);
    for _ in 0..60 {
        rt.frame(1.0 / 60.0);
    }
    let now = ui(&rt).view();
    assert!(now.x > was.x + 100.0, "held at the right edge, more of the right comes: {} to {}", was.x, now.x);
    assert!((now.y - was.y).abs() < 0.5);
    let origin = at(&rt, 0.0, 0.0);
    let held = edge.0 - origin.0 - ui(&rt).moved.get()[0];
    assert!((held - 100.0).abs() <= GRID + 1.0, "the card stays in hand: {held}");
    to(&mut rt, mid);
    let rest = ui(&rt).view();
    for _ in 0..30 {
        rt.frame(1.0 / 60.0);
    }
    assert_eq!(ui(&rt).view(), rest, "away from the edge it stops");
    up(&mut rt, mid);
    assert_eq!(steps(&rt), ["Move"]);
}

#[test]
fn leaving_the_board_mid_drag_lets_go() {
    let mut rt = notes(&[[0.0, 0.0]]);
    let one = at(&rt, 100.0, 20.0);
    down(&mut rt, one);
    to(&mut rt, (one.0 + 80.0, one.1));
    rt.update(|s, _| s.open_chat(2));
    settle(&mut rt);
    to(&mut rt, (one.0 + 120.0, one.1));
    up(&mut rt, (one.0 + 120.0, one.1));
    assert_eq!(rt.state.boards[&Some(1)].gesture, Gesture::Idle);
    let first = &rt.state.threads[0].board;
    assert_eq!([first.cards[0].x, first.cards[0].y], [0.0, 0.0], "the card is where it was");

    rt.update(|s, _| s.open_chat(1));
    settle(&mut rt);
    let one = at(&rt, 100.0, 20.0);
    pause(&mut rt);
    down(&mut rt, one);
    to(&mut rt, (one.0 + 80.0, one.1));
    rt.update(|s, _| s.show_board(false));
    settle(&mut rt);
    up(&mut rt, (one.0 + 80.0, one.1));
    assert_eq!(rt.state.boards[&Some(1)].gesture, Gesture::Idle);
    assert_eq!(rt.state.threads[0].board.cards[0].x, 0.0);

    // The chat deleted under a drag.
    rt.update(|s, _| s.show_board(true));
    settle(&mut rt);
    pause(&mut rt);
    down(&mut rt, one);
    to(&mut rt, (one.0 + 80.0, one.1));
    rt.update(|s, _| {
        s.threads.remove(0);
        s.active_thread = None;
    });
    settle(&mut rt);
    up(&mut rt, (one.0 + 80.0, one.1));
}

// ── Sizing ──

#[test]
fn sides_resize_live_and_as_one_step() {
    let mut rt = with(vec![
        (Kind::note("Words long enough to need another line once the note gets narrow"), [0.0, 0.0, 240.0, 64.0]),
        (Kind::Group { title: "Week".into() }, [300.0, 0.0, 320.0, 200.0]),
    ]);
    let tall = board(&rt).get(1).unwrap().h;
    let side = at(&rt, 239.0, 20.0);
    pause(&mut rt);
    down(&mut rt, side);
    to(&mut rt, (side.0 - 60.0, side.1));
    to(&mut rt, (side.0 - 100.0, side.1 + 300.0));
    let (id, live) = sizing(board(&rt), ui(&rt))[0];
    assert_eq!((id, live[0], live[2]), (1, 0.0, 144.0));
    assert!(live[3] > tall, "narrower is taller");
    assert_eq!(board(&rt).get(1).unwrap().w, 240.0);
    up(&mut rt, (side.0 - 100.0, side.1 + 300.0));
    let c = board(&rt).get(1).unwrap();
    assert_eq!([c.x, c.y, c.w, c.h], live);
    let corner = at(&rt, 301.0, 1.0);
    drag_by(&mut rt, corner, [-40.0, -24.0]);
    assert_eq!(board(&rt).get(2).unwrap().rect(), [264.0, -24.0, 356.0, 224.0]);
    assert_eq!(steps(&rt), ["Resize", "Resize"]);
    command(&mut rt, 'z');
    command(&mut rt, 'z');
    assert_eq!(board(&rt).get(1).unwrap().rect(), [0.0, 0.0, 240.0, tall]);

    let side = at(&rt, 239.0, 20.0);
    pause(&mut rt);
    down(&mut rt, side);
    to(&mut rt, (side.0 + 80.0, side.1));
    tap(&mut rt, Key::Escape, Mods::default());
    up(&mut rt, (side.0 + 80.0, side.1));
    assert_eq!(board(&rt).get(1).unwrap().w, 240.0, "Escape puts it back");

    pause(&mut rt);
    down(&mut rt, side);
    to(&mut rt, (side.0 + 80.0, side.1));
    agent(&mut rt, |b| b.remove(&BTreeSet::from([1])));
    to(&mut rt, (side.0 + 90.0, side.1));
    up(&mut rt, (side.0 + 90.0, side.1));
    assert_eq!(ids(&rt), [2], "taken away while pulled, it stays away");
    assert_eq!(ui(&rt).gesture, Gesture::Idle);
}

// ── The page ──

#[test]
fn the_page_pans_by_wheel_and_by_space_and_its_background_picks() {
    let mut rt = notes(&[[0.0, 0.0]]);
    rt.check_live_only(false);
    let was = ui(&rt).view();
    let page = at(&rt, 300.0, 300.0);
    let built = rt.stats.rebuilds;
    rt.wheel_xy(page.0, page.1, -30.0, -50.0);
    rt.frame(1.0 / 60.0);
    let now = ui(&rt).view();
    assert_eq!((now.x - was.x, now.y - was.y, now.scale), (30.0, 50.0, 1.0));
    assert_eq!(rt.stats.rebuilds, built);

    // A drag on the background draws a box that picks what it touches, and the page stays.
    let from = at(&rt, 300.0, 200.0);
    drag_by(&mut rt, from, [-120.0, -170.0]);
    assert_eq!(ui(&rt).view(), now);
    assert_eq!(picked(&rt), [1]);

    // Space takes hold of the page wherever it's pressed.
    focus_board(&mut rt);
    letter(&mut rt, " ");
    assert!(ui(&rt).space);
    let one = at(&rt, 100.0, 40.0);
    assert_eq!(hit(board(&rt), ui(&rt), ui(&rt).zoom.world_to_screen([100.0, 40.0])), Hit::Card(1));
    drag_by(&mut rt, one, [40.0, 40.0]);
    assert_eq!(place_of(&rt, 1), [0.0, 0.0]);
    assert_eq!((ui(&rt).view().x - was.x, ui(&rt).view().y - was.y), (-10.0, 10.0));
    assert!(rt.key_up(KeyEvent { key: Key::Text(" ".into()), mods: Mods::default() }));
    settle(&mut rt);
    assert!(!ui(&rt).space);
    letter(&mut rt, " ");
    rt.update(|s, _| s.focus_composer());
    settle(&mut rt);
    assert!(!ui(&rt).space, "the page isn't left in hand when the keyboard goes elsewhere");
}

#[test]
fn escape_puts_the_page_back() {
    let mut rt = notes(&[[0.0, 0.0]]);
    let was = ui(&rt).view();
    let from = at(&rt, 300.0, 300.0);
    focus_board(&mut rt);
    letter(&mut rt, " ");
    down(&mut rt, from);
    to(&mut rt, (from.0 + 100.0, from.1));
    to(&mut rt, (from.0 + 200.0, from.1));
    assert!(ui(&rt).view() != was);
    tap(&mut rt, Key::Escape, Mods::default());
    assert_eq!(ui(&rt).view(), was);
    up(&mut rt, from);
}

#[test]
fn zoom_stays_under_the_pointer_and_within_its_limits() {
    let mut rt = notes(&[[0.0, 0.0]]);
    let p = at(&rt, 100.0, 20.0);
    let near = |rt: &Runtime<Molly>| {
        let now = at(rt, 100.0, 20.0);
        (now.0 - p.0).abs() < 0.6 && (now.1 - p.1).abs() < 0.6
    };
    rt.magnify_event(MagnifyEvent::new(0.5).at(p.0, p.1));
    rt.frame(0.0);
    assert!((ui(&rt).zoom.scale() - 1.5).abs() < 0.01 && near(&rt));
    rt.wheel_event(WheelEvent::new(0.0, -80.0).at(p.0, p.1).mods(cmd()));
    rt.frame(0.0);
    assert!(ui(&rt).zoom.scale() < 1.5 && near(&rt), "⌘ and the wheel zoom too");
    for _ in 0..40 {
        rt.magnify_event(MagnifyEvent::new(-0.4).at(p.0, p.1));
        rt.frame(0.0);
    }
    assert_eq!(ui(&rt).zoom.scale(), view::ZOOM[0]);
    for _ in 0..40 {
        rt.magnify_event(MagnifyEvent::new(0.6).at(p.0, p.1));
        rt.frame(0.0);
    }
    assert_eq!(ui(&rt).zoom.scale(), view::ZOOM[1]);
    for delta in [f32::NAN, f32::INFINITY, -50.0] {
        rt.magnify_event(MagnifyEvent::new(delta).at(p.0, p.1));
        rt.frame(0.0);
    }
    let v = ui(&rt).view();
    assert!(v.scale.is_finite() && v.x.is_finite() && v.y.is_finite(), "{v:?}");
}

#[test]
fn the_page_goes_no_further_than_cards_can() {
    let mut rt = notes(&[[0.0, 0.0]]);
    let page = at(&rt, 300.0, 300.0);
    for _ in 0..40 {
        rt.wheel_xy(page.0, page.1, -9_000.0, 9_000.0);
        rt.frame(0.0);
    }
    let v = ui(&rt).view();
    assert!(v.x <= super::super::model::REACH + 1.0 && v.y >= -super::super::model::REACH - 1.0, "{v:?}");
    focus_board(&mut rt);
    letter(&mut rt, "0");
    there(&mut rt);
    assert!(rt.find(&view::card_key(1)).is_some(), "and 0 brings it back");
}

// ── Writing ──

#[test]
fn a_double_press_on_the_page_writes_a_note_there_as_one_step() {
    let mut rt = notes(&[[0.0, 0.0]]);
    let spot = at(&rt, 404.0, 303.0);
    double(&mut rt, spot);
    assert_eq!(ids(&rt), [1, 2]);
    assert_eq!(place_of(&rt, 2), [392.0, 280.0], "its first words begin at the pointer, on the grid");
    assert!(focused_in(&mut rt, cards::EDITOR));
    letter(&mut rt, "Ask Ana");
    letter(&mut rt, " 0+-");
    let away = at(&rt, 700.0, 100.0);
    click(&mut rt, away);
    assert_eq!(said(&rt, 2), "Ask Ana 0+-", "the board's own keys are only letters here");
    assert_eq!(steps(&rt), ["Add note"]);
    command(&mut rt, 'z');
    assert_eq!(ids(&rt), [1], "the note and its first words are one step");
    tap(&mut rt, Key::Command('z'), cmd_shift());
    assert_eq!(said(&rt, 2), "Ask Ana 0+-");

    // Written in again, that's another.
    let note = at(&rt, 500.0, 300.0);
    double(&mut rt, note);
    letter(&mut rt, "!");
    tap(&mut rt, Key::Escape, Mods::default());
    assert_eq!(said(&rt, 2), "Ask Ana 0+-!");
    assert_eq!(steps(&rt).len(), 2);
    assert!(on_board(&mut rt), "Escape gives the board the keyboard back");
    assert_eq!(picked(&rt), [2]);
    tap(&mut rt, Key::Escape, Mods::default());
    assert!(picked(&rt).is_empty());
    tap(&mut rt, Key::Escape, Mods::default());
    assert!(focused_in(&mut rt, crate::browser::COMPOSER_KEY), "and then the chat box");
}

#[test]
fn tidy_up_leaves_an_arrow_room_to_be_seen() {
    let shape = || Kind::Shape { form: Form::Box, text: String::new() };
    let arrow =
        |from, to| Kind::Arrow { from: End::Card(from), to: End::Card(to), text: String::new(), heads: Heads::End };
    let tidied = |more: Option<Kind>, chosen: &[CardId]| {
        let mut cards = vec![
            (shape(), [0.0, 0.0, 160.0, 80.0]),
            (shape(), [300.0, 16.0, 160.0, 80.0]),
            (shape(), [0.0, 400.0, 160.0, 80.0]),
        ];
        cards.extend(more.map(|kind| (kind, [0.0; 4])));
        let mut rt = with(cards);
        let chosen = BTreeSet::from_iter(chosen.iter().copied());
        rt.update(|s, tx| {
            let key = s.board_key();
            s.boards.get_mut(&key).unwrap().selected = chosen;
            tidy_up(s, key, tx);
        });
        let (a, b) = (place_of(&rt, 1), place_of(&rt, 2));
        assert_eq!(a[1], b[1], "a row");
        b[0] - a[0] - 160.0
    };
    assert_eq!(tidied(None, &[1, 2]), GAP);
    assert_eq!(tidied(Some(arrow(1, 2)), &[1, 2]), ARROW_GAP);
    assert_eq!(tidied(Some(arrow(1, 3)), &[1, 2]), GAP, "one that leads elsewhere needs none between them");
}

#[test]
fn tidy_up_keeps_everything_where_it_is_against_the_rest() {
    let shape = || Kind::Shape { form: Form::Box, text: String::new() };
    let arrow =
        |from, to| Kind::Arrow { from: End::Card(from), to: End::Card(to), text: String::new(), heads: Heads::End };
    let tidied = |cards| {
        let mut rt = with(cards);
        focus_board(&mut rt);
        command(&mut rt, 'a');
        rt.update(|s, tx| {
            let key = s.board_key();
            tidy_up(s, key, tx)
        });
        rt
    };
    // A line over a flow of three: a grid as wide would send its first step to the end of the line above.
    let rt = tidied(vec![
        (Kind::Text { text: "Plan".into(), size: TextSize::Large }, [0.0, 0.0, 400.0, 40.0]),
        (shape(), [10.0, 90.0, 160.0, 80.0]),
        (shape(), [250.0, 70.0, 160.0, 120.0]),
        (shape(), [520.0, 96.0, 160.0, 80.0]),
        (arrow(2, 3), [0.0; 4]),
        (arrow(3, 4), [0.0; 4]),
    ]);
    let [title, a, b, c] = [1, 2, 3, 4].map(|id| place_of(&rt, id));
    assert_eq!((a[0], b[0], c[0]), (title[0], a[0] + 160.0 + ARROW_GAP, b[0] + 160.0 + ARROW_GAP));
    assert!(a[1] > title[1] && a[1] == c[1] && a[1] == b[1] + 20.0, "level with the tall one: {a:?} {b:?}");
    assert_eq!(steps(&rt).len(), 1, "one step of Undo");
    // What lies all in one place has no places to keep.
    let rt = tidied((0..4).map(|n| (shape(), [4.0 * n as f32, 0.0, 160.0, 80.0])).collect());
    let places: BTreeSet<[i32; 2]> = (1..5).map(|id| place_of(&rt, id)).map(|r| [r[0] as i32, r[1] as i32]).collect();
    assert_eq!(places, BTreeSet::from([[0, 0], [176, 0], [0, 96], [176, 96]]), "a grid");
}

/// The app may look at the board once after the Escape and not again until something else happens,
/// so nothing is waited for here.
#[test]
fn escape_from_writing_gives_the_board_its_keys_at_once() {
    let group = Kind::Group { title: "Later".into() };
    let shape = Kind::Shape { form: Form::Box, text: "Home".into() };
    let mut rt = with(vec![
        (Kind::note("Ask Ana"), [0.0, 0.0, 240.0, 44.0]),
        (shape, [0.0, 100.0, 160.0, 80.0]),
        (group, [300.0, 0.0, 200.0, 160.0]),
    ]);
    for id in [1, 2, 3] {
        rt.update(|s, tx| {
            let key = s.board_key();
            crate::board::input::write(s, key, id, tx)
        });
        settle(&mut rt);
        assert!(focused_in(&mut rt, cards::EDITOR), "card {id}");
        press(&mut rt, Key::Escape, Mods::default());
        rt.frame(0.0);
        assert!(on_board(&mut rt), "card {id}");
        letter(&mut rt, "t");
        assert!(ui(&rt).tool == Tool::Text, "card {id}");
        tap(&mut rt, Key::Escape, Mods::default());
    }
}

#[test]
fn a_note_left_empty_never_was() {
    let mut rt = notes(&[[0.0, 0.0]]);
    let spot = at(&rt, 400.0, 300.0);
    double(&mut rt, spot);
    assert_eq!(ids(&rt).len(), 2);
    tap(&mut rt, Key::Escape, Mods::default());
    assert_eq!(ids(&rt), [1]);
    assert!(steps(&rt).is_empty());
    assert!(rt.find("board-undo").is_none());
    double(&mut rt, spot);
    let away = at(&rt, 700.0, 100.0);
    click(&mut rt, away);
    assert_eq!(ids(&rt), [1]);
    double(&mut rt, spot);
    rt.update(|s, _| s.show_board(false));
    settle(&mut rt);
    assert_eq!(rt.state.threads[0].board.cards.len(), 1, "not when the page turns either");
}

#[test]
fn a_double_press_opens_what_it_lands_on() {
    let dir = folder("open");
    let file = dir.join("plan.txt");
    std::fs::write(&file, "Ship it").unwrap();
    let mut rt = with(vec![
        (Kind::Group { title: "Week".into() }, [0.0, 0.0, 400.0, 200.0]),
        (Kind::File { path: file.to_string_lossy().into_owned() }, [500.0, 0.0, 240.0, 64.0]),
        (Kind::File { path: dir.join("gone.txt").to_string_lossy().into_owned() }, [500.0, 100.0, 240.0, 64.0]),
        (Kind::Chat { chat: 99 }, [500.0, 200.0, 240.0, 64.0]),
        (Kind::Chat { chat: 2 }, [500.0, 300.0, 240.0, 64.0]),
    ]);
    let head = at(&rt, 200.0, 20.0);
    double(&mut rt, head);
    assert!(focused_in(&mut rt, cards::EDITOR));
    letter(&mut rt, "end");
    tap(&mut rt, Key::Enter, Mods::default());
    assert_eq!(said(&rt, 1), "Weekend");
    assert!(on_board(&mut rt));

    let inside = at(&rt, 200.0, 120.0);
    double(&mut rt, inside);
    assert_eq!(ids(&rt).len(), 6, "the rest of a group is a place to write");
    letter(&mut rt, "In here");
    tap(&mut rt, Key::Escape, Mods::default());
    let new = *ids(&rt).last().unwrap();
    assert_eq!(board(&rt).group_of(new), Some(1));

    let missing = at(&rt, 600.0, 130.0);
    double(&mut rt, missing);
    assert!(rt.state.toast.as_ref().is_some_and(|t| t.message.contains("isn’t there any more")));
    let deleted = at(&rt, 600.0, 230.0);
    double(&mut rt, deleted);
    assert!(rt.state.toast.as_ref().is_some_and(|t| t.message.contains("deleted")));
    assert_eq!(rt.state.active_thread, Some(1));
    let chat = at(&rt, 600.0, 330.0);
    double(&mut rt, chat);
    assert_eq!(rt.state.active_thread, Some(2));
    rt.update(|s, _| s.open_chat(1));
    settle(&mut rt);
    let there = at(&rt, 600.0, 30.0);
    double(&mut rt, there);
    assert!(rt.state.rail.is_open());
    assert_eq!(rt.state.rail_tab, RailTab::Files);
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn what_is_under_a_note_moves_down_as_it_is_written_in() {
    let mut rt = with(vec![
        (Kind::Group { title: "Week".into() }, [-16.0, -40.0, 272.0, 224.0]),
        (Kind::note("Monday"), [0.0, 0.0, 240.0, 44.0]),
        (Kind::note("Friday"), [0.0, 60.0, 240.0, 44.0]),
        (Kind::note("Beside"), [300.0, 60.0, 240.0, 44.0]),
    ]);
    let drawn = |rt: &Runtime<Molly>, id: CardId| rt.find(&format!("board-card-{id}")).unwrap();
    let was = [1, 2, 3, 4].map(|id| drawn(&rt, id));
    let (x, y) = at(&rt, 120.0, 22.0);
    double(&mut rt, (x, y));
    letter(&mut rt, "\nBake the bread\nOpen the shop\nCount the till\nSweep up");
    for _ in 0..30 {
        rt.frame(1.0 / 60.0);
    }
    let now = [1, 2, 3, 4].map(|id| drawn(&rt, id));
    assert!(
        now[2].1 >= was[2].1 + 60.0 && now[0].1 > was[0].1,
        "Friday goes down and the group stretches: {was:?} {now:?}"
    );
    assert_eq!(now[3], was[3]);
    assert_eq!((place_of(&rt, 3), steps(&rt).len()), ([0.0, 60.0], 0), "nothing's kept yet");
    // A press finds it where it shows, and that's where it stays.
    click(&mut rt, now[2]);
    for _ in 0..30 {
        rt.frame(1.0 / 60.0);
    }
    assert_eq!((picked(&rt), steps(&rt)), (vec![3], vec!["Edit note"]));
    assert_eq!(drawn(&rt, 3), now[2]);
    command(&mut rt, 'z');
    for _ in 0..30 {
        rt.frame(1.0 / 60.0);
        settle(&mut rt);
    }
    assert_eq!([1, 2, 3, 4].map(|id| drawn(&rt, id)), was);
}

#[test]
fn pressing_beside_the_words_of_a_note_being_written_changes_nothing() {
    let mut rt = notes(&[[0.0, 0.0]]);
    let one = at(&rt, 100.0, 20.0);
    double(&mut rt, one);
    letter(&mut rt, " more");
    let corner = at(&rt, 8.0, 6.0);
    double(&mut rt, corner);
    drag_by(&mut rt, corner, [60.0, 60.0]);
    assert!(ui(&rt).editing.is_some());
    assert_eq!(place_of(&rt, 1), [0.0, 0.0]);
    let away = at(&rt, 600.0, 200.0);
    click(&mut rt, away);
    assert_eq!(said(&rt, 1), "Note 1 more");
}

// ── Keys ──

#[test]
fn tab_walks_the_cards_and_leaves_at_both_ends() {
    let mut rt = notes(&[[300.0, 0.0], [0.0, 0.0], [0.0, 100.0]]);
    focus_board(&mut rt);
    for want in [2, 1, 3] {
        tap(&mut rt, Key::Tab, Mods::default());
        assert_eq!(picked(&rt), [want]);
        assert!(on_board(&mut rt));
    }
    tap(&mut rt, Key::Tab, Mods::default());
    settle(&mut rt);
    assert!(
        !on_board(&mut rt) && focused_in(&mut rt, crate::browser::COMPOSER_KEY),
        "past the last one is the chat box"
    );
    focus_board(&mut rt);
    for want in [1, 2] {
        tap(&mut rt, Key::Tab, shift());
        assert_eq!(picked(&rt), [want]);
    }
    tap(&mut rt, Key::Tab, shift());
    assert!(!on_board(&mut rt), "and before the first, the one before");
}

#[test]
fn tab_brings_a_card_into_sight() {
    let mut rt = notes(&[[0.0, 0.0], [4_000.0, 3_000.0]]);
    focus_board(&mut rt);
    tap(&mut rt, Key::Tab, Mods::default());
    tap(&mut rt, Key::Tab, Mods::default());
    let seen = ui(&rt).seen();
    assert!(contains(seen, [4_000.0, 3_000.0]) && contains(seen, [4_240.0, 3_044.0]), "{seen:?}");
}

#[test]
fn arrows_nudge_and_a_held_one_is_one_step() {
    let mut rt = notes(&[[0.0, 0.0], [300.0, 0.0]]);
    let one = at(&rt, 100.0, 20.0);
    click(&mut rt, one);
    tap(&mut rt, Key::Right, Mods::default());
    tap(&mut rt, Key::Down, shift());
    assert_eq!(place_of(&rt, 1), [GRID, 1.0]);
    assert_eq!(steps(&rt).len(), 2);
    press(&mut rt, Key::Right, Mods::default());
    for _ in 0..9 {
        rt.repeat_key(KeyEvent { key: Key::Right, mods: Mods::default() });
        rt.frame(1.0 / 30.0);
    }
    assert_eq!(place_of(&rt, 1), [11.0 * GRID, 1.0]);
    assert_eq!(steps(&rt).len(), 3, "held, it's one move");
    command(&mut rt, 'z');
    assert_eq!(place_of(&rt, 1), [GRID, 1.0]);

    // Something the agent did in between stands by itself.
    press(&mut rt, Key::Left, Mods::default());
    agent(&mut rt, |b| b.shift(&BTreeSet::from([2]), 0.0, 80.0));
    rt.repeat_key(KeyEvent { key: Key::Left, mods: Mods::default() });
    rt.frame(0.0);
    assert_eq!(steps(&rt), ["Move", "Move", "Move", "Edit", "Move"]);

    // At the end of the world a held arrow does nothing, and joins nothing.
    rt.update(|s, _| {
        s.edit_board(Some(1), Author::You, "Arrange", |b| b.get_mut(1).unwrap().x = -super::super::model::REACH);
    });
    settle(&mut rt);
    let many = steps(&rt).len();
    press(&mut rt, Key::Left, Mods::default());
    for _ in 0..3 {
        rt.repeat_key(KeyEvent { key: Key::Left, mods: Mods::default() });
        rt.frame(0.0);
    }
    assert_eq!(steps(&rt).len(), many);

    // With nothing selected they move the page.
    tap(&mut rt, Key::Escape, Mods::default());
    let was = ui(&rt).view();
    tap(&mut rt, Key::Right, Mods::default());
    assert!(ui(&rt).view().x > was.x);
}

#[test]
fn the_boards_chords_do_what_they_say() {
    let clipboard = rune::clipboard::memory();
    let mut rt = notes(&[[0.0, 0.0], [300.0, 0.0]]);
    rt.use_clipboard(&clipboard);
    focus_board(&mut rt);
    command(&mut rt, 'a');
    assert_eq!(picked(&rt), [1, 2]);
    command(&mut rt, 'd');
    assert_eq!(ids(&rt), [1, 2, 3, 4]);
    assert_eq!(picked(&rt), [3, 4], "the copies are in hand");
    assert_eq!(place_of(&rt, 3), [GAP, GAP]);
    tap(&mut rt, Key::Backspace, Mods::default());
    assert_eq!(ids(&rt), [1, 2]);
    assert!(on_board(&mut rt));
    command(&mut rt, 'z');
    assert_eq!(ids(&rt).len(), 4);
    tap(&mut rt, Key::Command('z'), cmd_shift());
    assert_eq!(ids(&rt), [1, 2]);

    command(&mut rt, 'a');
    command(&mut rt, 'g');
    let group = *picked(&rt).first().unwrap();
    assert!(board(&rt).get(group).unwrap().kind.is_group());
    assert!(focused_in(&mut rt, cards::EDITOR), "named at once");
    letter(&mut rt, "Launch");
    tap(&mut rt, Key::Enter, Mods::default());
    assert_eq!(board(&rt).held_by(group).len(), 2);
    tap(&mut rt, Key::Command('g'), cmd_shift());
    assert_eq!(picked(&rt), [1, 2], "taken apart, what it held is in hand");
    assert_eq!(ids(&rt).len(), 2);

    command(&mut rt, 'x');
    assert_eq!(ids(&rt), Vec::<CardId>::new());
    assert_eq!(rt.state.board_clip.as_ref().unwrap().0, "Note 1\n\nNote 2");
}

#[test]
fn deleting_a_group_takes_what_it_holds_and_undo_brings_it_all_back() {
    let mut rt = with(vec![
        (Kind::Group { title: "Week".into() }, [0.0, 0.0, 400.0, 200.0]),
        (Kind::note("Inside"), [16.0, 60.0, 240.0, 44.0]),
        (Kind::note("Outside"), [500.0, 0.0, 240.0, 44.0]),
    ]);
    let head = at(&rt, 200.0, 20.0);
    click(&mut rt, head);
    tap(&mut rt, Key::Delete, Mods::default());
    assert_eq!(ids(&rt), [3]);
    command(&mut rt, 'z');
    assert_eq!(ids(&rt), [1, 2, 3]);
}

#[test]
fn zoom_keys_work_on_the_board() {
    let mut rt = notes(&[[0.0, 0.0], [3_000.0, 2_000.0]]);
    focus_board(&mut rt);
    letter(&mut rt, "+");
    assert!(ui(&rt).zoom.scale() > 1.3);
    letter(&mut rt, "-");
    assert!((ui(&rt).zoom.scale() - 1.0).abs() < 0.01);
    letter(&mut rt, "0");
    there(&mut rt);
    let seen = ui(&rt).seen();
    assert!(contains(seen, [0.0, 0.0]) && contains(seen, [3_240.0, 2_044.0]));
    tap(&mut rt, Key::PageDown, Mods::default());
    assert!(ui(&rt).seen()[1] > seen[1]);
}

#[test]
fn nothing_typed_elsewhere_reaches_the_board() {
    let mut rt = notes(&[[0.0, 0.0], [300.0, 0.0]]);
    let one = at(&rt, 100.0, 20.0);
    click(&mut rt, one);
    rt.update(|s, _| s.focus_composer());
    settle(&mut rt);
    assert!(focused_in(&mut rt, crate::browser::COMPOSER_KEY));
    let (was, view) = (board(&rt).clone(), ui(&rt).view());
    for words in ["a", "0", "+", "-", " "] {
        letter(&mut rt, words);
    }
    for key in [Key::Backspace, Key::Delete, Key::Left, Key::Right, Key::Up, Key::Down] {
        tap(&mut rt, key, Mods::default());
    }
    for c in ['a', 'c', 'x', 'd', 'z'] {
        command(&mut rt, c);
    }
    assert_eq!(*board(&rt), Board { view: board(&rt).view, ..was });
    assert_eq!(ui(&rt).view(), view);
    assert_eq!(picked(&rt), [1], "the selection waits");
    assert!(rt.state.board_clip.is_none());
}

#[test]
fn the_apps_own_undo_still_works_away_from_the_board() {
    let mut rt = notes(&[[0.0, 0.0]]);
    let undo = KeyEvent { key: Key::Command('z'), mods: cmd() };
    rt.update(|s, _| s.archive_chats(&[2]));
    settle(&mut rt);
    assert!(!rt.state.undo_stack.is_empty());
    focus_board(&mut rt);
    rt.update(|s, tx| assert!(!crate::shell::on_key_capture(s, &undo, tx), "with the board in hand it's the board's"));
    rt.update(|_, tx| tx.focus(view::ADD_KEY, true));
    rt.frame(0.0);
    rt.update(|s, tx| assert!(crate::shell::on_key_capture(s, &undo, tx)));
}

// ── Pasting and dropping ──

fn paste_in(rt: &mut Runtime<Molly>, content: ClipboardContent) {
    let clipboard = rune::clipboard::memory();
    rt.use_clipboard(&clipboard);
    clipboard.set_content(content);
    rt.update(|_, tx| tx.request_paste());
    settle(rt);
}

#[test]
fn paste_makes_a_card_of_whatever_it_is() {
    let dir = folder("paste");
    let (a, b) = (dir.join("notes.md"), dir.join("plan.txt"));
    std::fs::write(&a, "a").unwrap();
    std::fs::write(&b, "b").unwrap();
    let mut rt = notes(&[[0.0, 0.0]]);
    focus_board(&mut rt);
    paste_in(&mut rt, ClipboardContent::new("Two lines\nof words\n\n"));
    assert_eq!(said(&rt, 2), "Two lines\nof words");
    assert_eq!(picked(&rt), [2]);
    paste_in(&mut rt, ClipboardContent::new("notes.md\nplan.txt").with_files([a.clone(), b.clone()]));
    let files: Vec<String> = board(&rt)
        .cards
        .iter()
        .filter_map(|c| match &c.kind {
            Kind::File { path } => Some(path.clone()),
            _ => None,
        })
        .collect();
    assert_eq!(files, [a.to_string_lossy(), b.to_string_lossy()]);
    paste_in(&mut rt, ClipboardContent::new("   \n"));
    assert_eq!(ids(&rt).len(), 4, "blank paper isn't a note");
    paste_in(&mut rt, ClipboardContent::new("").with_image(ClipboardImage::from_rgba(40, 20, &[200; 3_200]).unwrap()));
    let last = board(&rt).cards.last().unwrap().clone();
    let Kind::File { path } = &last.kind else { panic!("{last:?}") };
    assert!(is_picture(path) && Path::new(path).is_file());
    assert_eq!((last.w / last.h).round(), 2.0);
    assert_eq!(steps(&rt), ["Paste", "Add files", "Paste"]);
    assert!(rt.state.composer.text.is_empty() && rt.state.composer_files.is_empty(), "none of it went to the chat");
    let long = "word ".repeat(4_000);
    let there = ids(&rt);
    paste_in(&mut rt, ClipboardContent::new(long));
    assert_eq!(ids(&rt), there, "more than a note holds is left where it was copied");
    assert!(rt.state.toast.take().is_some_and(|t| t.message.contains("8,000 characters")));
    let _ = std::fs::remove_file(path);
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn a_page_whose_links_make_it_too_long_is_pasted_as_its_plain_words() {
    let mut rt = notes(&[[0.0, 0.0]]);
    focus_board(&mut rt);
    let words: Vec<String> = (0..200).map(|n| format!("Thing {n}")).collect();
    let page = |word: &str| format!("<li><a href=\"https://example.com/{}\">{word}</a></li>", "a".repeat(60));
    let html = format!("<ul>{}</ul>", words.iter().map(|word| page(word)).collect::<String>());
    paste_in(&mut rt, ClipboardContent::new(words.join("\n")).with_html(html));
    assert_eq!(said(&rt, 2), words.join("\n"));
    assert!(rt.state.toast.is_none());
    // Whose words alone are too many stays out.
    let long = "word ".repeat(2_000);
    paste_in(&mut rt, ClipboardContent::new(&long).with_html(format!("<h1>Words</h1><p>{long}</p>")));
    assert!(ids(&rt).len() == 2 && rt.state.toast.take().unwrap().message.contains("8,000 characters"));
}

#[test]
fn paste_goes_to_the_chat_box_when_that_has_the_keyboard() {
    let mut rt = notes(&[[0.0, 0.0]]);
    rt.update(|s, _| s.focus_composer());
    settle(&mut rt);
    paste_in(&mut rt, ClipboardContent::new("For the chat"));
    assert_eq!(rt.state.composer.text, "For the chat");
    assert_eq!(ids(&rt), [1]);
}

#[test]
fn a_picture_of_the_board_or_whats_selected_is_one_key_or_one_choice_away() {
    let mut rt = with(vec![(Kind::note("One"), NOTE), (Kind::note("Two"), [300.0, 0.0, 240.0, 44.0])]);
    // The tests' own program can't draw it, which is said once it was asked for.
    let asked = |rt: &mut Runtime<Molly>| {
        rt.state.toast.take().is_some_and(|t| t.message.starts_with("Couldn’t copy the picture."))
    };
    focus_board(&mut rt);
    tap(&mut rt, Key::Command('c'), cmd_shift());
    settle(&mut rt);
    assert!(asked(&mut rt) && rt.state.board_clip.is_none(), "all of it, and nothing else is copied");
    let one = at(&rt, 100.0, 20.0);
    right_click(&mut rt, one);
    press_key(&mut rt, "board-menu-copy-picture");
    settle(&mut rt);
    assert!(asked(&mut rt));
    let page = at(&rt, 200.0, 300.0);
    right_click(&mut rt, page);
    assert!(rt.find("board-menu-picture").is_some() && rt.find("board-menu-copy-picture").is_none());
}

#[test]
fn copied_cards_come_back_as_cards_here_and_on_another_board() {
    let mut rt = with(vec![
        (Kind::Group { title: "Week".into() }, [0.0, 0.0, 400.0, 200.0]),
        (Kind::note("Inside"), [16.0, 60.0, 240.0, 44.0]),
    ]);
    let head = at(&rt, 200.0, 20.0);
    click(&mut rt, head);
    command(&mut rt, 'c');
    let words = rt.state.board_clip.as_ref().unwrap().0.clone();
    assert_eq!(words, "Week\n\nInside");
    paste_in(&mut rt, ClipboardContent::new(words.clone()));
    paste_in(&mut rt, ClipboardContent::new(words.clone()));
    assert_eq!(ids(&rt).len(), 6);
    assert_eq!([place_of(&rt, 3), place_of(&rt, 5)], [[GAP, GAP], [2.0 * GAP, 2.0 * GAP]], "each copy beyond the last");
    rt.update(|s, _| {
        s.open_chat(2);
        s.show_board(true);
    });
    settle(&mut rt);
    focus_board(&mut rt);
    paste_in(&mut rt, ClipboardContent::new(words));
    assert_eq!(board(&rt).cards.len(), 2);
    let seen = ui(&rt).seen();
    assert!(contains(seen, board(&rt).cards[0].middle()), "in the middle of what shows there");
    paste_in(&mut rt, ClipboardContent::new("Something copied since"));
    assert_eq!(said(&rt, 3), "Something copied since");
}

#[test]
fn an_unnamed_group_can_be_copied_and_never_stands_in_for_a_picture() {
    let mut rt = with(vec![(Kind::Group { title: String::new() }, [0.0, 0.0, 400.0, 200.0])]);
    let head = at(&rt, 200.0, 20.0);
    click(&mut rt, head);
    command(&mut rt, 'c');
    let words = rt.state.board_clip.as_ref().unwrap().0.clone();
    assert!(!words.is_empty());
    paste_in(&mut rt, ClipboardContent::new(words));
    assert_eq!(ids(&rt).len(), 2);
    paste_in(&mut rt, ClipboardContent::new("").with_image(ClipboardImage::from_rgba(4, 4, &[200; 64]).unwrap()));
    let Kind::File { path } = board(&rt).cards.last().unwrap().kind.clone() else { panic!("a picture") };
    let _ = std::fs::remove_file(path);
}

#[test]
fn files_land_where_they_are_dropped() {
    let dir = folder("drop");
    let (a, b) = (dir.join("a.txt"), dir.join("b.txt"));
    std::fs::write(&a, "a").unwrap();
    std::fs::write(&b, "b").unwrap();
    let mut rt = with(vec![(Kind::Group { title: "Files".into() }, [0.0, 0.0, 640.0, 320.0])]);
    let p = at(&rt, 200.0, 160.0);
    rt.drop_files(vec![a.clone(), b.clone()], Some(p));
    settle(&mut rt);
    assert_eq!(ids(&rt).len(), 3);
    assert_eq!(board(&rt).held_by(1).len(), 2, "dropped in a group, they're in the group");
    let [one, two] = [board(&rt).cards[1].rect(), board(&rt).cards[2].rect()];
    assert!(!overlaps(one, two));
    assert_eq!(steps(&rt), ["Add files"]);

    rt.drop_files(vec![dir.clone()], Some(p));
    settle(&mut rt);
    assert_eq!(ids(&rt).len(), 3);
    assert!(rt.state.toast.as_ref().is_some_and(|t| t.message.contains("Folders")));

    let chat = rt.find(crate::browser::COMPOSER_KEY).unwrap();
    rt.drop_files(vec![a.clone()], Some(chat));
    settle(&mut rt);
    assert_eq!(ids(&rt).len(), 3);
    assert_eq!(rt.state.composer_files.len(), 1, "the chat box still attaches");
    let _ = std::fs::remove_dir_all(dir);
}

/// Dragging the thumbnail macOS shows after a screenshot gives a file it soon takes away.
#[test]
fn a_dragged_screenshot_outlives_the_file_macos_lends_for_the_drag() {
    let root = folder("lent");
    let lent = root.join("TemporaryItems/NSIRD_screencaptureui_aB3xYz");
    std::fs::create_dir_all(&lent).unwrap();
    let (shot, own) = (lent.join("Screenshot at 9.41.png"), root.join("plan.txt"));
    image::RgbImage::new(80, 60).save(&shot).unwrap();
    std::fs::write(&own, "Theirs").unwrap();
    let mut rt = with(vec![group([0.0, 0.0, 600.0, 400.0])]);
    rt.update(|s, tx| add_files(s, Some(1), &[shot.clone(), own.clone()], Some([300.0, 200.0]), tx));
    settle(&mut rt);
    std::fs::remove_file(&shot).unwrap();
    let paths: Vec<PathBuf> = board(&rt)
        .cards
        .iter()
        .filter_map(|c| if let Kind::File { path } = &c.kind { Some(PathBuf::from(path)) } else { None })
        .collect();
    let kept = paths.iter().find(|path| is_picture(&path.to_string_lossy())).expect("the picture's card").clone();
    assert!(paths.len() == 2 && paths.contains(&own), "a file that stays is shown where it is");
    assert!(kept.is_file(), "the board still has the picture");
    let name = kept.file_name().unwrap().to_string_lossy();
    assert!(name.starts_with("Screenshot at 9.41 "), "and it's still called what it was: {name}");
    assert_eq!(board(&rt).held_by(1).len(), 2, "dropped in a group, both stay in it");

    // One there's no room for leaves nothing behind.
    let kept_by_molly = || {
        let files = std::fs::read_dir(kept.parent().unwrap()).unwrap().flatten();
        files.filter(|file| file.file_name().to_string_lossy().starts_with("Screenshot at 9.41 ")).count()
    };
    let was = kept_by_molly();
    image::RgbImage::new(80, 60).save(&shot).unwrap();
    rt.update(|s, tx| {
        s.edit_board(Some(1), Author::You, "Fill", |b| {
            while b.add(Kind::note("n"), [900.0, 0.0, 240.0, 44.0], Author::You).is_some() {}
        });
        add_files(s, Some(1), std::slice::from_ref(&shot), None, tx);
    });
    assert_eq!((board(&rt).cards.len(), kept_by_molly()), (MAX_CARDS, was));

    // Its copy goes once nothing has it any more.
    rt.update(|s, _| {
        s.edit_board(Some(1), Author::You, "Delete", |b| b.cards.clear());
        s.forget_board_steps();
    });
    assert!(!kept.exists() && own.exists());
    let _ = std::fs::remove_dir_all(root);
}

#[test]
fn a_full_board_says_so() {
    let mut rt = with(vec![]);
    rt.update(|s, _| {
        s.edit_board(Some(1), Author::You, "Fill", |b| {
            for i in 0..MAX_CARDS {
                b.add(Kind::note("x"), [(i % 20) as f32 * 260.0, (i / 20) as f32 * 60.0, 240.0, 44.0], Author::You);
            }
        });
    });
    settle(&mut rt);
    focus_board(&mut rt);
    paste_in(&mut rt, ClipboardContent::new("One more"));
    assert_eq!(ids(&rt).len(), MAX_CARDS);
    assert!(rt.state.toast.as_ref().is_some_and(|t| t.message == FULL));
    rt.update(|s, tx| {
        s.toast = None;
        s.boards.get_mut(&Some(1)).unwrap().look(View { scale: 1.0, x: -400.0, y: 300.0 }, tx);
    });
    settle(&mut rt);
    let page = at(&rt, -200.0, 300.0);
    double(&mut rt, page);
    assert!(rt.state.toast.is_some() && ui(&rt).editing.is_none());
}

// ── Menus and the keys over the selection ──

fn right_click(rt: &mut Runtime<Molly>, (x, y): (f32, f32)) {
    pause(rt);
    rt.secondary_down(x, y);
    rt.secondary_up(x, y);
    settle(rt);
}

#[test]
fn the_right_click_menu_is_about_what_is_under_it() {
    let mut rt = notes(&[[0.0, 0.0], [300.0, 0.0]]);
    let (one, two) = (at(&rt, 100.0, 20.0), at(&rt, 400.0, 20.0));
    click(&mut rt, one);
    right_click(&mut rt, two);
    assert_eq!(rt.state.overlay, Some(Overlay::BoardMenu));
    assert_eq!(picked(&rt), [2], "it picks what it's about");
    assert!(rt.find("board-menu-open").is_some() && rt.find("board-menu-group").is_none());
    press_key(&mut rt, "board-menu-duplicate");
    assert_eq!(ids(&rt).len(), 3);
    assert_eq!(rt.state.overlay, None);

    focus_board(&mut rt);
    command(&mut rt, 'a');
    right_click(&mut rt, one);
    assert_eq!(picked(&rt).len(), 3, "on one of several it's about them all");
    assert!(rt.find("board-menu-open").is_none() && rt.find("board-menu-group").is_some());
    press_key(&mut rt, "board-menu-delete");
    assert_eq!(ids(&rt), Vec::<CardId>::new());

    // On the page it's about the page: what's added goes there.
    // Under the keys an empty board starts with.
    let page = at(&rt, 520.0, 400.0);
    right_click(&mut rt, page);
    assert!(rt.find("board-menu-all").is_none(), "nothing to select on an empty board");
    press_key(&mut rt, "board-menu-add");
    press_key(&mut rt, "board-add-note");
    let id = *ids(&rt).last().unwrap();
    assert_eq!(place_of(&rt, id), [512.0, 384.0]);
    assert!(focused_in(&mut rt, cards::EDITOR));
    letter(&mut rt, "Here");
    right_click(&mut rt, page);
    assert_eq!(said(&rt, id), "Here", "a right-click finishes the writing");
    tap(&mut rt, Key::Escape, Mods::default());
    assert_eq!(rt.state.overlay, None);
}

#[test]
fn add_takes_a_tool_in_hand_for_what_is_drawn() {
    let mut rt = notes(&[[0.0, 0.0]]);
    for (key, tool, options) in [
        ("text", Tool::Text, true),
        ("shape", Tool::Shape(Form::Box), true),
        ("arrow", Tool::Arrow, false),
        ("pen", Tool::Pen, true),
    ] {
        press_key(&mut rt, view::ADD_KEY);
        press_key(&mut rt, &format!("board-add-{key}"));
        assert_eq!((ui(&rt).tool, rt.state.overlay), (tool, None), "{key}");
        assert_eq!(rt.find("board-options").is_some(), options, "{key}");
        tap(&mut rt, Key::Escape, Mods::default());
        assert_eq!(ui(&rt).tool, Tool::Select);
        settle(&mut rt);
        assert!(rt.find("board-options").is_none(), "only while it's in hand");
    }
}

#[test]
fn add_puts_a_note_in_sight_to_write_in() {
    let mut rt = notes(&[[0.0, 0.0]]);
    press_key(&mut rt, view::ADD_KEY);
    press_key(&mut rt, "board-add-note");
    letter(&mut rt, "Ideas");
    tap(&mut rt, Key::Escape, Mods::default());
    assert_eq!(said(&rt, 2), "Ideas");
    assert!(overlaps(ui(&rt).seen(), board(&rt).get(2).unwrap().rect()));
}

#[test]
fn add_puts_what_is_picked_in_sight() {
    let mut rt = notes(&[[0.0, 0.0]]);
    press_key(&mut rt, view::ADD_KEY);
    assert_eq!(rt.state.overlay, Some(Overlay::BoardAdd));
    press_key(&mut rt, "board-add-group");
    assert!(board(&rt).get(2).unwrap().kind.is_group());
    letter(&mut rt, "Ideas");
    tap(&mut rt, Key::Enter, Mods::default());
    assert_eq!(said(&rt, 2), "Ideas");
    assert!(overlaps(ui(&rt).seen(), board(&rt).get(2).unwrap().rect()));

    press_key(&mut rt, view::ADD_KEY);
    press_key(&mut rt, "board-add-chat");
    assert_eq!(rt.state.overlay, Some(Overlay::BoardChats));
    assert!(rt.find("board-chat-1").is_none(), "not the chat whose board this is");
    press_key(&mut rt, "board-chat-2");
    assert_eq!(board(&rt).cards.last().unwrap().kind, Kind::Chat { chat: 2 });
    assert_eq!(rt.state.overlay, None);

    // A chat is on a board once: picked again, it's only shown.
    press_key(&mut rt, view::ADD_KEY);
    press_key(&mut rt, "board-add-chat");
    press_key(&mut rt, "board-chat-2");
    assert_eq!(ids(&rt).len(), 3);

    // From the page's own menu it goes to the spot, and Add forgets it.
    rt.update(|s, _| s.threads.push(Thread::new(3, "Third".into(), None)));
    rt.frame(0.0);
    let page = at(&rt, 700.0, 400.0);
    right_click(&mut rt, page);
    press_key(&mut rt, "board-menu-add");
    press_key(&mut rt, "board-add-chat");
    press_key(&mut rt, "board-chat-3");
    let [x, y] = board(&rt).cards.last().unwrap().middle();
    assert!((x - 700.0).abs() < 300.0 && (y - 400.0).abs() < 200.0, "{x} {y}");
    press_key(&mut rt, view::ADD_KEY);
    assert_eq!(ui(&rt).spot, None);
}

#[test]
fn use_in_chat_makes_one_attachment_of_what_is_selected_and_leaves_the_cards() {
    let dir = folder("use");
    let file = dir.join("plan.txt");
    std::fs::write(&file, "a").unwrap();
    let path = file.to_string_lossy().into_owned();
    let mut rt = with(vec![
        (Kind::note("Second"), [300.0, 0.0, 240.0, 44.0]),
        (Kind::note("First"), [0.0, 0.0, 240.0, 44.0]),
        (Kind::File { path: path.clone() }, [0.0, 100.0, 240.0, 64.0]),
        (
            Kind::Arrow { from: End::Card(2), to: End::Card(1), text: "then".into(), heads: Heads::End },
            [0.0, 0.0, 40.0, 40.0],
        ),
    ]);
    rt.update(|s, _| s.composer = TextEdit::new("Build this"));
    focus_board(&mut rt);
    command(&mut rt, 'a');
    tap(&mut rt, Key::ContextMenu, Mods::default());
    press_key(&mut rt, "board-menu-use");
    assert_eq!(
        (&*rt.state.composer.text, rt.state.draft_place()),
        ("Build this", (1, 1)),
        "it goes with what's written"
    );
    assert!(rt.state.composer_files.is_empty() && rt.state.preparing_attachments.is_empty());
    let [about] = &rt.state.composer_context[..] else { panic!("one attachment") };
    assert_eq!((about.kind, &*about.title, &*about.source), (ContextKind::Board, "3 things", "Board"));
    for said in
        ["note 2 · 0,0 240×44", ": First", "note 1 · 300,0 240×44", ": Second", &path, " · 2 to 1: then", "board_look"]
    {
        assert!(about.body.contains(said), "{said} in {}", about.body);
    }
    assert_eq!(ids(&rt).len(), 4);
    assert!(steps(&rt).is_empty());
    assert!(focused_in(&mut rt, crate::browser::COMPOSER_KEY), "ready to send");

    rt.update(|s, _| {
        s.boards.get_mut(&Some(1)).unwrap().selected = BTreeSet::from([1]);
    });
    rt.update(|s, _| start_chat(s, Some(1)));
    settle(&mut rt);
    assert_eq!(rt.state.active_thread, None);
    assert_eq!(
        (rt.state.composer.text.trim(), rt.state.composer_context.len()),
        ("Second", 0),
        "a note by itself is a message"
    );
    rt.update(|s, _| {
        s.boards.get_mut(&Some(1)).unwrap().selected = BTreeSet::from([1, 2]);
        start_chat(s, Some(1));
    });
    settle(&mut rt);
    let about = &rt.state.composer_context[0];
    assert_eq!(about.title, "2 notes");
    assert!(about.body.contains(": First") && about.body.contains(" · 2 to 1: then"), "{}", about.body);
    assert!(!about.body.contains("board_"), "another chat's agent can't reach this board: {}", about.body);
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn a_message_is_about_what_is_selected_and_says_so_first() {
    let mut rt = notes(&[[0.0, 0.0], [300.0, 0.0]]);
    let pill = |rt: &Runtime<Molly>| rt.find("composer-about").map(|_| label(rt, "composer-about"));
    assert_eq!(pill(&rt), None);
    select(&mut rt, &[1, 2]);
    assert_eq!(pill(&rt).as_deref(), Some("About 2 notes"));
    let dock = ui(&rt).dock.get();
    select(&mut rt, &[1]);
    assert_eq!((pill(&rt).as_deref(), ui(&rt).dock.get()), (Some("About Note 1"), dock), "nothing moves for it");
    // A note with nothing in it yet is nothing to ask about.
    rt.update(|s, _| {
        s.edit_board(Some(1), Author::You, "Add", |b| b.add(Kind::note(""), [0.0, 300.0, 240.0, 44.0], Author::You));
    });
    select(&mut rt, &[3]);
    assert_eq!(pill(&rt), None);
    select(&mut rt, &[1]);
    // Selected alone it's nothing to send.
    rt.update(|s, _| s.submit_composer());
    assert!(rt.state.threads[0].items.is_empty());
    rt.update(|s, _| {
        s.composer = TextEdit::new("Make this shorter");
        add_about(s);
    });
    settle(&mut rt);
    let [about] = &rt.state.composer_context[..] else { panic!("one thing") };
    assert_eq!((about.kind, &*about.title), (ContextKind::Board, "Note 1"));
    assert!(about.body.contains("note 1 · 0,0 240×44") && !about.body.contains("note 2"), "{}", about.body);
    assert_eq!(pill(&rt), None, "the box has it now");
    // The cross leaves it out, and so does a command.
    rt.update(|s, _| {
        s.composer_context.clear();
        s.composer = TextEdit::new("/compact");
    });
    settle(&mut rt);
    assert_eq!(pill(&rt), None);
    rt.update(|s, _| s.composer = TextEdit::new("Thanks"));
    settle(&mut rt);
    press_key(&mut rt, "composer-about-off");
    rt.update(|s, _| add_about(s));
    assert!(picked(&rt).is_empty() && rt.state.composer_context.is_empty());
    // A message that waits its turn takes it along, and it's still selected for the next.
    select(&mut rt, &[1]);
    rt.update(|s, _| {
        s.threads[0].preparing = Some("Working".into());
        s.submit_composer_with(FollowupBehavior::Queue);
    });
    let [waiting] = &rt.state.threads[0].followups[..] else { panic!("one waits") };
    assert_eq!((&*waiting.text, &*waiting.context[0].title), ("Thanks", "Note 1"));
    assert_eq!(picked(&rt), [1]);
    // Off the board there's nothing in sight to be about.
    select(&mut rt, &[1]);
    rt.update(|s, _| s.threads[0].board.open = false);
    settle(&mut rt);
    assert_eq!(pill(&rt), None);
}

#[test]
fn what_is_typed_after_a_note_in_the_chat_box_stands_apart_from_it() {
    let mut rt = with(vec![(Kind::note("Share a bed plan"), [0.0, 0.0, 240.0, 44.0])]);
    select(&mut rt, &[1]);
    rt.update(|s, _| use_in_chat(s, Some(1)));
    settle(&mut rt);
    rt.update(|s, _| s.composer.insert("Start here"));
    assert_eq!(rt.state.composer.text, "Share a bed plan\n\nStart here");
}

#[test]
fn a_pen_line_can_go_to_the_chat_since_the_agent_sees_it() {
    let mut rt = with(vec![(Kind::Ink { path: INK.into() }, [0.0, 0.0, 60.0, 40.0])]);
    select(&mut rt, &[1]);
    tap(&mut rt, Key::ContextMenu, Mods::default());
    press_key(&mut rt, "board-menu-use");
    assert!(rt.state.composer_context[0].body.contains("a pen line, which only the picture shows"));
}

#[test]
fn an_empty_selection_has_nothing_to_send() {
    let mut rt = with(vec![(Kind::Group { title: String::new() }, [0.0, 0.0, 400.0, 200.0])]);
    let head = at(&rt, 200.0, 20.0);
    click(&mut rt, head);
    assert!(rt.find("board-keys").is_some());
    right_click(&mut rt, head);
    for gone in ["board-menu-use", "board-menu-chat", "board-menu-front", "board-menu-back"] {
        assert!(rt.find(gone).is_none(), "{gone} would do nothing");
    }
    rt.update(|s, _| use_in_chat(s, Some(1)));
    assert!(rt.state.composer.text.is_empty());
    assert!(rt.state.toast.is_some());
}

#[test]
fn front_and_back_are_offered_only_where_something_lies_over_something() {
    let mut rt =
        with(vec![note([0.0, 0.0]), note([120.0, 20.0]), note([0.0, 300.0]), group([-24.0, 260.0, 300.0, 120.0])]);
    let offered = |rt: &mut Runtime<Molly>, on: [f32; 2]| {
        let p = at(rt, on[0], on[1]);
        click(rt, p);
        right_click(rt, p);
        let shown = ["board-menu-front", "board-menu-back"].map(|key| rt.find(key).is_some());
        press(rt, Key::Escape, Mods::default());
        settle(rt);
        shown
    };
    assert_eq!(offered(&mut rt, [20.0, 10.0]), [true; 2]);
    assert_eq!(offered(&mut rt, [20.0, 310.0]), [false; 2], "a group is always behind");
}

const INK: &str = "M0 0L60 40";

/// How long the shown label of what's called `key` is said to be.
fn label(rt: &Runtime<Molly>, key: &str) -> String {
    fn find(n: &serde_json::Value, key: &str) -> Option<String> {
        if n.get("key").and_then(|k| k.as_str()) == Some(key) {
            return n.get("name").and_then(|l| l.as_str()).map(str::to_owned);
        }
        n.get("children")?.as_array()?.iter().find_map(|c| find(c, key))
    }
    find(&rt.accessibility_json(), key).unwrap_or_else(|| panic!("{key} is there with a label"))
}

fn group(at: [f32; 4]) -> (Kind, [f32; 4]) {
    (Kind::Group { title: "Week".into() }, at)
}
fn note(at: [f32; 2]) -> (Kind, [f32; 4]) {
    (Kind::note("A note"), [at[0], at[1], 240.0, 44.0])
}

fn select(rt: &mut Runtime<Molly>, ids: &[CardId]) {
    let ids = ids.iter().copied().collect();
    rt.update(|s, _| {
        let key = s.board_key();
        s.boards.get_mut(&key).unwrap().selected = ids;
    });
    focus_board(rt);
}

#[test]
fn an_arrow_kept_from_the_last_build_follows_what_it_joins() {
    let arrow = |text: &str| Kind::Arrow { from: End::Card(1), to: End::Card(2), text: text.into(), heads: Heads::End };
    let mut rt = with(vec![
        (Kind::note("Milk"), [0.0, 0.0, 240.0, 44.0]),
        (Kind::note("Eggs"), [400.0, 0.0, 240.0, 44.0]),
        (arrow(""), [0.0; 4]),
    ]);
    let shown = |rt: &Runtime<Molly>| (label(rt, "board-card-3"), rt.find("board-card-3").unwrap());
    let change = |rt: &mut Runtime<Molly>, with: &dyn Fn(&mut Board)| {
        rt.update(|s, _| {
            s.edit_board(Some(1), Author::You, "Edit", |b| with(b));
        });
        settle(rt);
        pause(rt);
    };
    settle(&mut rt);
    let (said, at) = shown(&rt);
    assert_eq!(said, "Arrow from Milk to Eggs");
    change(&mut rt, &|b| b.get_mut(2).unwrap().kind = Kind::note("Bread"));
    assert_eq!(shown(&rt), ("Arrow from Milk to Bread".to_owned(), at), "it's named after what it joins now");
    change(&mut rt, &|b| b.shift(&BTreeSet::from([2]), 160.0, 200.0));
    let moved = shown(&rt).1;
    assert!(moved != at, "it went along: {moved:?}");
    change(&mut rt, &|b| b.get_mut(3).unwrap().kind = arrow("then"));
    assert_eq!(shown(&rt).0, "then from Milk to Bread");
}

#[test]
fn a_shape_left_blank_is_a_step_of_its_own() {
    let mut rt = notes(&[[0.0, 0.0]]);
    focus_board(&mut rt);
    letter(&mut rt, "r");
    let page = at(&rt, 500.0, 300.0);
    click(&mut rt, page);
    let away = at(&rt, 0.0, 400.0);
    click(&mut rt, away);
    assert!(ui(&rt).fresh.is_none());
    select(&mut rt, &[1]);
    tap(&mut rt, Key::Right, Mods::default());
    assert_eq!(steps(&rt), ["Add shape", "Move"]);
    command(&mut rt, 'z');
    assert_eq!((ids(&rt), place_of(&rt, 1)), (vec![1, 2], [0.0, 0.0]), "only the move is taken back");
}

#[test]
fn a_chats_line_to_answer_from_comes_when_someone_turns_to_it() {
    let mut rt = with(vec![(Kind::Chat { chat: 2 }, [0.0, 0.0, 320.0, 248.0]), note([400.0, 0.0])]);
    rt.update(|s, _| s.threads[1].push(crate::thread::Item::Assistant { text: "It's done.".into() }));
    let shown = |rt: &mut Runtime<Molly>| {
        settle(rt);
        rt.frame(1.0);
        rt.frame(1.0);
        rt.elements().iter().find(|e| e.key.as_deref() == Some("board-line-1")).unwrap().opacity
    };
    let (away, over) = (at(&rt, 700.0, 300.0), at(&rt, 100.0, 40.0));
    rt.pointer_move(away.0, away.1);
    assert_eq!(shown(&mut rt), 0.0, "what it said has the card");
    rt.pointer_move(over.0, over.1);
    assert_eq!(shown(&mut rt), 1.0);
    // It stays while it's written in, wherever the pointer goes, and while it has words.
    let field = crate::board::cards::chat::field_key(1);
    let line = rt.find(&field).unwrap();
    click(&mut rt, line);
    assert!(focused_in(&mut rt, &field) && ui(&rt).selected.is_empty());
    rt.pointer_move(away.0, away.1);
    assert_eq!(shown(&mut rt), 1.0);
    letter(&mut rt, "And then?");
    focus_board(&mut rt);
    assert_eq!(shown(&mut rt), 1.0);
    // The keyboard finds it too.
    rt.update(|s, _| s.window_text.clear());
    assert_eq!(shown(&mut rt), 0.0);
    select(&mut rt, &[1]);
    assert_eq!(shown(&mut rt), 1.0);
}

#[test]
fn escape_in_the_chat_box_gives_the_board_the_keyboard() {
    let mut rt = notes(&[[0.0, 0.0]]);
    rt.update(|_, tx| tx.focus(crate::browser::COMPOSER_KEY, false));
    settle(&mut rt);
    letter(&mut rt, "h");
    tap(&mut rt, Key::Escape, Mods::default());
    assert!(on_board(&mut rt));
    assert_eq!(rt.state.composer.text, "h", "what's written stays");
    // And back again.
    tap(&mut rt, Key::Escape, Mods::default());
    assert!(focused_in(&mut rt, crate::browser::COMPOSER_KEY));
}

#[test]
fn letters_are_for_the_agent_until_something_is_on_the_board() {
    let typed = |rt: &mut Runtime<Molly>, words: &str| {
        for c in words.chars() {
            tap(rt, Key::Text(c.to_string()), Mods { shift: c.is_uppercase(), ..Mods::default() });
        }
    };
    // Any sentence, whatever it begins with.
    for words in [
        "Plan it",
        "plan it",
        "new list",
        "draw a map",
        "create one",
        "make it blue",
        "über",
        "3 ideas",
        "0 to 1",
        "- milk",
        "[x] done",
    ] {
        let mut rt = notes(&[]);
        focus_board(&mut rt);
        typed(&mut rt, words);
        assert_eq!((rt.state.composer.text.as_str(), ids(&rt).len(), ui(&rt).tool), (words, 0, Tool::Select));
        assert!(focused_in(&mut rt, crate::browser::COMPOSER_KEY) && rt.state.overlay.is_none());
    }
    // With something there each is what the menu says it is, and the others are nothing.
    let mut rt = notes(&[[0.0, 0.0]]);
    focus_board(&mut rt);
    typed(&mut rt, "mPp");
    assert_eq!((rt.state.composer.text.as_str(), ui(&rt).tool), ("", Tool::Pen));
}

#[test]
fn the_add_menu_shows_a_letter_only_while_it_works() {
    for (there, shown) in [(notes(&[]), false), (notes(&[[0.0, 0.0]]), true)] {
        let mut rt = there;
        press_key(&mut rt, view::ADD_KEY);
        settle(&mut rt);
        let row = crate::tests::rect_of(&rt, "board-add-note");
        let letter = rt
            .elements()
            .into_iter()
            .any(|e| e.text.as_deref() == Some("N") && e.rect[1] >= row[1] && e.rect[1] < row[1] + row[3]);
        assert_eq!(letter, shown);
    }
}

#[test]
fn a_press_anywhere_on_the_chat_box_writes_in_it() {
    let mut rt = notes(&[[0.0, 0.0]]);
    focus_board(&mut rt);
    let [x, y, w, h] =
        rt.elements().iter().find(|e| e.key.as_deref() == Some("composer-surface")).map(|e| e.rect).unwrap();
    // Above its words, under them, and between its keys: what's typed next never runs the board's.
    for p in [(x + w / 2.0, y + 4.0), (x + w / 2.0, y + h - 22.0), (x + 6.0, y + h / 2.0)] {
        focus_board(&mut rt);
        click(&mut rt, p);
        assert!(focused_in(&mut rt, crate::browser::COMPOSER_KEY), "{p:?} in {:?}", [x, y, w, h]);
    }
    letter(&mut rt, "n");
    assert_eq!((ids(&rt), rt.state.composer.text.as_str()), (vec![1], "n"));
}

#[test]
fn n_writes_a_note_where_the_pointer_is() {
    let mut rt = notes(&[[0.0, 0.0]]);
    focus_board(&mut rt);
    let p = at(&rt, 400.0, 300.0);
    to(&mut rt, p);
    letter(&mut rt, "n");
    assert!(
        focused_in(&mut rt, cards::EDITOR) && ui(&rt).tool == Tool::Select,
        "ready to write in, with nothing in hand"
    );
    let new = board(&rt).cards.last().unwrap().clone();
    assert!(contains(new.rect(), [400.0, 300.0]), "{:?}", new.rect());
    // Over something it's beside it, and with the pointer somewhere else in the middle.
    tap(&mut rt, Key::Text("Ask Ana".into()), Mods::default());
    tap(&mut rt, Key::Escape, Mods::default());
    let p = at(&rt, 100.0, 20.0);
    to(&mut rt, p);
    letter(&mut rt, "n");
    let new = board(&rt).cards.last().unwrap().clone();
    assert!(
        new.id > 2 && !overlaps(new.rect(), board(&rt).get(1).unwrap().rect()) && new.y < 200.0,
        "{:?}",
        new.rect()
    );
    tap(&mut rt, Key::Escape, Mods::default());
    assert_eq!(ids(&rt), [1, 2], "without words it's gone again");
    to(&mut rt, (4.0, 400.0));
    letter(&mut rt, "n");
    let new = board(&rt).cards.last().unwrap().clone();
    let [_, _, w, h] = ui(&rt).seen();
    let [x, y] = new.middle();
    assert!((x - 400.0).abs() < w / 4.0 && (y - 300.0).abs() < h / 2.0, "{:?}", new.rect());
}

#[test]
fn return_puts_down_whats_in_hand_for_whoever_has_no_pointer() {
    let mut rt = notes(&[]);
    focus_board(&mut rt);
    for (key, words) in [("t", "Tides"), ("r", "Build it"), ("o", "Ready")] {
        // The first is chosen in the menu: on an empty board letters are for the agent.
        if ids(&rt).is_empty() {
            press_key(&mut rt, view::ADD_KEY);
            press_key(&mut rt, "board-add-text");
        } else {
            letter(&mut rt, key);
        }
        tap(&mut rt, Key::Enter, Mods::default());
        assert!(ui(&rt).tool == Tool::Select && focused_in(&mut rt, cards::EDITOR), "{key}");
        assert!(rt.find("composer-about").is_none(), "{key}: there's nothing in it to ask about yet");
        tap(&mut rt, Key::Text(words.into()), Mods::default());
        tap(&mut rt, Key::Escape, Mods::default());
        let made = board(&rt).cards.last().unwrap();
        assert!(
            matches!(&made.kind, Kind::Text { text, .. } | Kind::Shape { text, .. } if text == words),
            "{:?}",
            made.kind
        );
        assert!(contains(ui(&rt).seen(), made.middle()));
    }
    let all: Vec<_> = board(&rt).cards.iter().map(Card::rect).collect();
    assert!((0..3).all(|i| (0..i).all(|j| !overlaps(all[i], all[j]))), "{all:?}");
    // An arrow needs two ends, and a pen a hand.
    for key in ["a", "p"] {
        letter(&mut rt, key);
        tap(&mut rt, Key::Enter, Mods::default());
        assert_eq!(ids(&rt).len(), 3, "{key}");
        tap(&mut rt, Key::Escape, Mods::default());
    }
}

#[test]
fn the_board_keeps_the_keyboard_when_one_of_its_keys_is_pressed() {
    let mut rt = with(vec![note([0.0, 0.0]), note([0.0, 100.0])]);
    select(&mut rt, &[1, 2]);
    for key in ["board-delete", "board-undo"] {
        press_key(&mut rt, key);
        assert!(on_board(&mut rt), "{key}");
    }
    // Add says what's in hand, and puts it away.
    letter(&mut rt, "t");
    assert_eq!(ui(&rt).tool, Tool::Text);
    press_key(&mut rt, view::ADD_KEY);
    assert!(on_board(&mut rt) && ui(&rt).tool == Tool::Select && rt.state.overlay.is_none());
}

#[test]
fn a_group_stands_for_what_it_holds_and_only_it_is_taken_apart() {
    let mut rt = with(vec![
        group([0.0, 0.0, 500.0, 400.0]),
        group([16.0, 60.0, 300.0, 200.0]),
        note([32.0, 110.0]),
        note([600.0, 0.0]),
    ]);
    focus_board(&mut rt);
    command(&mut rt, 'a');
    assert_eq!(picked(&rt), [1, 4]);
    command(&mut rt, 'd');
    assert_eq!((picked(&rt).len(), ids(&rt).len()), (2, 8), "the copies too");
    command(&mut rt, 'z');
    select(&mut rt, &[1, 4]);
    let head = at(&rt, 200.0, 20.0);
    right_click(&mut rt, head);
    press_key(&mut rt, "board-menu-ungroup");
    assert_eq!(
        (ids(&rt).len(), picked(&rt)),
        (3, vec![2, 4]),
        "the group in it stays one, and what was picked beside it stays picked"
    );
}

#[test]
fn writing_from_far_out_comes_near_enough_to_read() {
    let mut rt = notes(&[[0.0, 0.0], [6_000.0, 4_000.0]]);
    focus_board(&mut rt);
    letter(&mut rt, "0");
    there(&mut rt);
    assert!(ui(&rt).zoom.scale() < cards::FAR);
    select(&mut rt, &[2]);
    tap(&mut rt, Key::Enter, Mods::default());
    let seen = ui(&rt).seen();
    assert_eq!(ui(&rt).zoom.scale(), 1.0);
    assert!(contains(seen, [6_000.0, 4_000.0]) && contains(seen, [6_240.0, 4_044.0]), "{seen:?}");
}

#[test]
fn the_menu_key_is_about_the_selection_and_opens_under_it() {
    for (key, mods) in [(Key::ContextMenu, Mods::default()), (Key::Function(10), shift())] {
        let mut rt = notes(&[[0.0, 0.0], [300.0, 0.0]]);
        select(&mut rt, &[1, 2]);
        tap(&mut rt, key, mods);
        assert_eq!((rt.state.overlay, picked(&rt)), (Some(Overlay::BoardMenu), vec![1, 2]));
        let (x, y) = at(&rt, 0.0, board(&rt).get(1).unwrap().h);
        assert!(
            (rt.state.menu_at.0 - x).abs() < 1.0 && (rt.state.menu_at.1 - y).abs() < 1.0,
            "{:?} {x} {y}",
            rt.state.menu_at
        );
        assert!(rt.find("board-menu-group").is_some());
    }
    let mut rt = notes(&[[0.0, 0.0]]);
    focus_board(&mut rt);
    tap(&mut rt, Key::ContextMenu, Mods::default());
    assert!(rt.find("board-menu-add").is_some(), "with nothing picked it's the page's");
}

#[test]
fn nothing_stands_beside_the_selection_while_its_menu_is_open() {
    let mut rt = notes(&[[0.0, 0.0], [600.0, 0.0]]);
    let beside = |rt: &Runtime<Molly>| {
        ["board-keys", "board-next-0", "board-next-1"]
            .map(|key| rt.elements().iter().any(|e| !e.exiting && e.key.as_deref() == Some(key)))
    };
    select(&mut rt, &[1]);
    settle(&mut rt);
    assert_eq!(beside(&rt), [true; 3]);
    let one = at(&rt, 100.0, 20.0);
    right_click(&mut rt, one);
    assert_eq!(beside(&rt), [false; 3]);
    assert!(rt.find("board-menu-delete").is_some());
    tap(&mut rt, Key::Escape, Mods::default());
    assert_eq!((beside(&rt), picked(&rt)), ([true; 3], vec![1]));
}

#[test]
fn a_note_has_a_key_for_its_own_page_only_when_it_is_long() {
    let long = "One line after another.\n\n".repeat(20);
    let mut rt = with(vec![note([0.0, 0.0]), (Kind::note(&long), [400.0, 0.0, 240.0, 600.0])]);
    for (id, there) in [(1, false), (2, true)] {
        select(&mut rt, &[id]);
        settle(&mut rt);
        assert_eq!(rt.find("board-open-page").is_some(), there, "{id}");
        assert!(rt.find("board-delete").is_some() && rt.find(view::STYLE_KEY).is_some());
        tap(&mut rt, Key::Enter, cmd());
        assert_eq!(ui(&rt).paper, Some(id), "the keyboard opens either");
        press_key(&mut rt, "board-paper-close");
    }
}

#[test]
fn the_page_offers_to_show_everything_only_when_something_is_out_of_sight() {
    let mut rt = notes(&[[0.0, 0.0]]);
    let page = at(&rt, 100.0, 300.0);
    right_click(&mut rt, page);
    assert!(rt.find("board-menu-all").is_some() && rt.find("board-menu-fit").is_none());
    tap(&mut rt, Key::Escape, Mods::default());
    agent(&mut rt, |b| {
        b.add(Kind::note("Far"), [6_000.0, 0.0, 240.0, 44.0], Author::Agent);
    });
    right_click(&mut rt, page);
    press_key(&mut rt, "board-menu-fit");
    there(&mut rt);
    let seen = ui(&rt).seen();
    assert!(contains(seen, [0.0, 0.0]) && contains(seen, [6_240.0, 44.0]), "{seen:?}");
}

#[test]
fn a_picture_pasted_out_of_sight_is_news() {
    let mut rt = notes(&[[0.0, 0.0]]);
    focus_board(&mut rt);
    // It takes a moment to come, and by then the page looks elsewhere.
    rt.update(|s, tx| {
        paste(
            s,
            Some(1),
            &ClipboardContent::new("").with_image(ClipboardImage::from_rgba(40, 20, &[200; 3_200]).unwrap()),
            None,
            tx,
        );
        s.boards.get_mut(&Some(1)).unwrap().look(View { scale: 1.0, x: 9_000.0, y: 9_000.0 }, tx);
    });
    settle(&mut rt);
    assert_eq!(ids(&rt).len(), 2);
    assert!(rt.find("board-news").is_some());
    let Kind::File { path } = board(&rt).cards.last().unwrap().kind.clone() else { panic!("a picture") };
    let _ = std::fs::remove_file(path);
}

#[test]
fn the_menus_copy_and_paste_where_they_are() {
    let mut rt = notes(&[[0.0, 0.0], [300.0, 0.0]]);
    let clipboard = rune::clipboard::memory();
    rt.use_clipboard(&clipboard);
    let page = at(&rt, 500.0, 300.0);
    right_click(&mut rt, page);
    press_key(&mut rt, "board-menu-paste");
    assert!(rt.state.toast.as_ref().is_some_and(|t| t.message.contains("nothing to paste")));
    let one = at(&rt, 100.0, 20.0);
    right_click(&mut rt, one);
    press_key(&mut rt, "board-menu-copy");
    assert_eq!(ids(&rt), [1, 2]);
    right_click(&mut rt, page);
    press_key(&mut rt, "board-menu-paste");
    assert_eq!(said(&rt, 3), "Note 1");
    let [x, y] = board(&rt).get(3).unwrap().middle();
    assert!((x - 500.0).abs() <= GRID && (y - 300.0).abs() <= GRID, "at the pointer: {x} {y}");
    let two = at(&rt, 400.0, 20.0);
    right_click(&mut rt, two);
    press_key(&mut rt, "board-menu-copy");
    assert_eq!((ids(&rt).len(), clipboard.content().unwrap().text().to_owned()), (3, "Note 2".to_owned()));
}

#[test]
fn a_drag_shows_the_group_it_would_land_in_and_a_menu_takes_things_out() {
    let mut rt = with(vec![group([0.0, 0.0, 400.0, 200.0]), note([16.0, 60.0]), note([500.0, 60.0])]);
    let (from, over) = (at(&rt, 600.0, 80.0), at(&rt, 260.0, 130.0));
    pause(&mut rt);
    down(&mut rt, from);
    to(&mut rt, (from.0 - 10.0, from.1));
    assert!(rt.find("board-joins-1").is_none());
    to(&mut rt, over);
    assert!(rt.find("board-joins-1").is_some(), "it says where the note goes");
    to(&mut rt, from);
    assert!(rt.find("board-joins-1").is_none());
    to(&mut rt, over);
    up(&mut rt, over);
    assert!(rt.find("board-joins-1").is_none());
    assert_eq!(board(&rt).held_by(1), [2, 3]);
    select(&mut rt, &[2]);
    let inside = at(&rt, 60.0, 80.0);
    right_click(&mut rt, inside);
    press_key(&mut rt, "board-menu-out");
    assert_eq!((board(&rt).held_by(1), picked(&rt)), (vec![3], vec![2]));
    let out = {
        let [x, y, w, h] = board(&rt).get(2).unwrap().rect();
        at(&rt, x + w / 2.0, y + h / 2.0)
    };
    right_click(&mut rt, out);
    assert!(rt.find("board-menu-duplicate").is_some() && rt.find("board-menu-out").is_none());
}

#[test]
fn the_menu_offers_only_what_works_and_says_what_delete_does() {
    let mut rt = with(vec![
        (Kind::Chat { chat: 77 }, [0.0, 0.0, 240.0, 120.0]),
        (Kind::Chat { chat: 2 }, [300.0, 0.0, 240.0, 120.0]),
        (Kind::File { path: "/nowhere/plan.md".into() }, [0.0, 200.0, 240.0, 64.0]),
        (Kind::Ink { path: INK.into() }, [300.0, 200.0, 60.0, 40.0]),
        group([400.0, 200.0, 300.0, 200.0]),
        note([416.0, 260.0]),
    ]);
    rt.update(|s, tx| {
        s.poll_board_files(0.0, tx);
    });
    let menu = |rt: &mut Runtime<Molly>, ids: &[CardId]| {
        select(rt, ids);
        tap(rt, Key::ContextMenu, Mods::default());
        let shown = (
            rt.find("board-menu-open").is_some(),
            rt.find("board-menu-chat").is_some(),
            label(rt, "board-menu-delete"),
        );
        tap(rt, Key::Escape, Mods::default());
        assert_eq!(label(rt, "board-delete"), shown.2, "the key and the menu say the same");
        shown
    };
    let off = "Remove from board".to_owned();
    assert_eq!(menu(&mut rt, &[1]), (false, true, off.clone()), "a chat that was deleted can't be opened");
    assert_eq!(menu(&mut rt, &[2]), (true, true, off.clone()));
    assert_eq!(menu(&mut rt, &[3]), (false, true, off.clone()), "nor a file that's gone");
    assert_eq!(menu(&mut rt, &[1, 2, 3]).2, off);
    assert_eq!(menu(&mut rt, &[4]), (false, true, "Delete".into()), "a line has no words, but the agent sees it");
    assert_eq!(menu(&mut rt, &[5]), (true, true, "Delete with contents".into()));
    assert_eq!(menu(&mut rt, &[1, 5]).2, "Delete with contents");
    assert_eq!(menu(&mut rt, &[1, 6]).2, "Delete");
}

#[test]
fn copied_files_go_to_other_apps_as_files_and_come_back_as_cards() {
    let dir = folder("copy");
    let (a, b) = (dir.join("a.txt"), dir.join("b.txt"));
    for file in [&a, &b] {
        std::fs::write(file, "x").unwrap();
    }
    let card =
        |path: &PathBuf, y: f32| (Kind::File { path: path.to_string_lossy().into_owned() }, [0.0, y, 300.0, 64.0]);
    let mut rt = with(vec![card(&a, 0.0), card(&b, 100.0), note([500.0, 0.0])]);
    let clipboard = rune::clipboard::memory();
    rt.use_clipboard(&clipboard);
    select(&mut rt, &[1, 2]);
    command(&mut rt, 'c');
    assert_eq!(clipboard.content().unwrap().files(), [a.clone(), b.clone()]);
    // Windows and Linux keep the files and drop the words.
    paste_in(&mut rt, ClipboardContent::new("").with_files([a.clone(), b.clone()]));
    assert_eq!(
        (ids(&rt).len(), place_of(&rt, 4), steps(&rt)),
        (5, [GAP, GAP], vec!["Paste"]),
        "as they were copied, not as new files"
    );
    rt.use_clipboard(&clipboard);
    select(&mut rt, &[1, 3]);
    command(&mut rt, 'c');
    assert!(
        clipboard.content().unwrap().files().is_empty() && clipboard.content().unwrap().text().contains("A note"),
        "with words among them it's words"
    );
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn things_selected_together_get_the_width_one_is_pulled_to() {
    let words = "Some words that need another line once there is less room for them";
    let mut rt = with(vec![
        note([0.0, 0.0]),
        (Kind::note(words), [40.0, 100.0, 400.0, 44.0]),
        (Kind::Drawing { svg: "<svg/>".into(), title: String::new() }, [0.0, 200.0, 200.0, 100.0]),
        group([600.0, 0.0, 300.0, 200.0]),
        note([0.0, 400.0]),
    ]);
    let was: Vec<[f32; 4]> = (1..=5).map(|id| board(&rt).get(id).unwrap().rect()).collect();
    select(&mut rt, &[1, 2, 3, 4]);
    let from = at(&rt, 240.0, 22.0);
    pause(&mut rt);
    down(&mut rt, from);
    to(&mut rt, (from.0 - 40.0, from.1));
    to(&mut rt, (from.0 - 80.0, from.1));
    assert_eq!(sizing(board(&rt), ui(&rt)).len(), 3, "it shows on all of them at once");
    up(&mut rt, (from.0 - 80.0, from.1));
    let now = |rt: &Runtime<Molly>, id: CardId| board(rt).get(id).unwrap().rect();
    assert_eq!([1, 2, 3].map(|id| now(&rt, id)[2]), [160.0; 3]);
    assert!(now(&rt, 2)[0] == 40.0 && now(&rt, 2)[3] > was[1][3], "its words go on in the next line");
    let under = now(&rt, 2)[1] + now(&rt, 2)[3] + GAP;
    assert_eq!(now(&rt, 3), [0.0, under, 160.0, 80.0], "a picture keeps its shape, and makes way for the note over it");
    assert_eq!([now(&rt, 4), now(&rt, 5)], [was[3], was[4]], "a group, and what isn't selected, stay");
    assert_eq!((steps(&rt), picked(&rt)), (vec!["Resize"], vec![1, 2, 3, 4]));
    command(&mut rt, 'z');
    assert_eq!((1..=5).map(|id| now(&rt, id)).collect::<Vec<_>>(), was);

    // By its left side, the right sides stay.
    select(&mut rt, &[1, 2]);
    let from = at(&rt, 0.0, 22.0);
    drag_by(&mut rt, from, [-80.0, 0.0]);
    assert_eq!([now(&rt, 1), now(&rt, 2)].map(|[x, _, w, _]| [x, w]), [[-80.0, 320.0], [120.0, 320.0]]);
    // By its foot, only the one that's pulled.
    let tall = now(&rt, 2);
    select(&mut rt, &[2, 3]);
    let from = at(&rt, 100.0, 300.0);
    drag_by(&mut rt, from, [0.0, 40.0]);
    assert!(now(&rt, 3)[3] > 100.0 && now(&rt, 2) == tall);
}

#[test]
fn undo_selects_what_it_brings_back() {
    let mut rt = with(vec![group([0.0, 0.0, 400.0, 200.0]), note([16.0, 60.0]), note([500.0, 0.0])]);
    select(&mut rt, &[1, 3]);
    tap(&mut rt, Key::Delete, Mods::default());
    assert!(ids(&rt).is_empty());
    command(&mut rt, 'z');
    assert_eq!(picked(&rt), [1, 3]);
}

#[test]
fn several_things_can_be_picked_without_the_pointer() {
    let mut rt = notes(&[[0.0, 0.0], [300.0, 0.0], [600.0, 0.0], [900.0, 0.0]]);
    focus_board(&mut rt);
    let tab = |rt: &mut Runtime<Molly>| tap(rt, Key::Tab, Mods::default());
    let keep = |rt: &mut Runtime<Molly>| tap(rt, Key::Enter, shift());
    tab(&mut rt);
    keep(&mut rt);
    tab(&mut rt);
    assert_eq!((picked(&rt), ui(&rt).lead()), (vec![1, 2], Some(2)));
    tab(&mut rt);
    assert_eq!(picked(&rt), [1, 3], "only what was kept stays");
    keep(&mut rt);
    tap(&mut rt, Key::Tab, shift());
    assert_eq!((picked(&rt), ui(&rt).lead()), (vec![1, 2, 3], Some(2)), "back works too");
    tap(&mut rt, Key::Tab, shift());
    keep(&mut rt);
    tab(&mut rt);
    assert_eq!(picked(&rt), [2, 3], "again lets go of it");
    // Anything else that selects begins anew.
    rt.update(|s, tx| s.boards.get_mut(&Some(1)).unwrap().look(View { scale: 1.0, x: 700.0, y: 300.0 }, tx));
    settle(&mut rt);
    let four = at(&rt, 950.0, 20.0);
    click(&mut rt, four);
    tap(&mut rt, Key::Tab, shift());
    assert_eq!(picked(&rt), [3]);
}

#[test]
fn an_arrow_between_things_that_stay_leaves_no_step_behind() {
    let arrow = Kind::Arrow { from: End::Card(1), to: End::Card(2), text: String::new(), heads: Heads::End };
    let mut rt = with(vec![note([0.0, 0.0]), note([600.0, 0.0]), (arrow, [0.0; 4]), note([0.0, 300.0])]);
    let on = at(&rt, 420.0, 22.0);
    drag_by(&mut rt, on, [0.0, 80.0]);
    assert_eq!((picked(&rt), steps(&rt)), (vec![3], Vec::<&str>::new()));
    tap(&mut rt, Key::Down, Mods::default());
    assert_eq!(steps(&rt), Vec::<&str>::new());
}

#[test]
fn lines_pasted_alone_on_another_board_come_into_sight() {
    let mut rt = with(vec![(Kind::Ink { path: INK.into() }, [0.0, 0.0, 60.0, 40.0]), note([0.0, 200.0])]);
    select(&mut rt, &[1]);
    command(&mut rt, 'c');
    let words = rt.state.board_clip.as_ref().unwrap().0.clone();
    paste_in(&mut rt, ClipboardContent::new(words.clone()));
    assert_eq!(place_of(&rt, 3), [GAP, GAP], "here, beside itself");
    rt.update(|s, _| {
        s.open_chat(2);
        s.show_board(true);
    });
    settle(&mut rt);
    focus_board(&mut rt);
    rt.update(|s, tx| s.boards.get_mut(&Some(2)).unwrap().look(View { scale: 1.0, x: 9_000.0, y: 9_000.0 }, tx));
    paste_in(&mut rt, ClipboardContent::new(words));
    assert!(contains(ui(&rt).seen(), board(&rt).cards[0].middle()), "{:?}", board(&rt).cards[0].rect());
}

#[test]
fn enter_on_something_to_use_goes_to_what_can_take_the_keys_or_stays() {
    use super::super::widget::{Part, Widget};
    let words =
        Widget { title: "Plan".into(), parts: vec![Part::Text { text: "Only words".into() }], ..Default::default() };
    let mut rt = with(vec![(Kind::Widget(words), [0.0, 0.0, 280.0, 100.0])]);
    select(&mut rt, &[1]);
    tap(&mut rt, Key::Enter, Mods::default());
    assert!(on_board(&mut rt), "nothing in it takes the keyboard, so the board keeps it");
}

#[test]
fn a_menu_about_something_the_agent_took_away_lets_the_keys_go() {
    for menu in [Overlay::BoardAdjust, Overlay::BoardVersions, Overlay::BoardStyle, Overlay::BoardMore] {
        let mut s = hermetic();
        s.threads.push(Thread::new(1, "Launch".into(), None));
        s.open_chat(1);
        let page = s.designs.store.keep("<!doctype html><title>T</title><p>Nine</p>").unwrap();
        s.threads[0].board.open = true;
        for kind in [Kind::Design { page: Some(page.clone()), title: "T".into(), was: vec![page] }, Kind::note("n")] {
            s.threads[0].board.add(kind, [0.0, 0.0, 400.0, 300.0], Author::You).unwrap();
        }
        let mut rt = runtime(s);
        let id = if menu == Overlay::BoardStyle { 2 } else { 1 };
        select(&mut rt, &[id]);
        rt.update(|s, _| s.overlay = Some(menu));
        settle(&mut rt);
        assert_eq!(rt.state.overlay, Some(menu), "it stays while there's something to show");
        rt.update(|s, _| {
            s.edit_board(Some(1), Author::Agent, "Edit", |b| b.remove(&BTreeSet::from([id])));
        });
        settle(&mut rt);
        assert_eq!(rt.state.overlay, None, "{menu:?}");
        assert!(on_board(&mut rt));
    }
}

#[test]
fn a_card_moves_by_its_switch_which_a_plain_press_turns() {
    use super::super::widget::{Part, Widget};
    let switch = Widget {
        title: "Plan".into(),
        parts: vec![Part::Switch { id: "yearly".into(), label: "Billed yearly".into(), on: false }],
        ..Default::default()
    };
    let on = |rt: &Runtime<Molly>| match &board(rt).get(1).unwrap().kind {
        Kind::Widget(w) => w.value("yearly"),
        _ => None,
    };
    for by in [[8.0, 160.0], [160.0, 8.0]] {
        let mut rt = with(vec![(Kind::Widget(switch.clone()), [0.0, 0.0, 280.0, 100.0])]);
        let row = rt.find("widget-1-0").expect("the switch shows");
        drag_by(&mut rt, row, by);
        assert_eq!(place_of(&rt, 1), by, "it goes with the pointer, down or across");
        assert_eq!(on(&rt), Some(0.0), "a drag turns nothing");
        assert_eq!(steps(&rt).len(), 1);
        let row = rt.find("widget-1-0").unwrap();
        click(&mut rt, row);
        assert_eq!(on(&rt), Some(1.0));
        assert_eq!(place_of(&rt, 1), by);
    }
}

#[test]
fn undo_with_a_blank_note_open_takes_back_only_the_note() {
    let mut rt = notes(&[[0.0, 0.0]]);
    let note = at(&rt, 40.0, 20.0);
    drag_by(&mut rt, note, [0.0, 160.0]);
    let moved = place_of(&rt, 1);
    let spot = at(&rt, 400.0, 300.0);
    double(&mut rt, spot);
    assert_eq!(ids(&rt).len(), 2);
    rt.update(|s, tx| step(s, Some(1), false, tx));
    settle(&mut rt);
    assert_eq!(ids(&rt), [1]);
    assert_eq!(place_of(&rt, 1), moved, "the move before it stays");
    rt.update(|s, tx| step(s, Some(1), false, tx));
    settle(&mut rt);
    assert_eq!(place_of(&rt, 1), [0.0, 0.0]);
}

#[test]
fn a_photo_lying_on_its_side_in_its_file_stands_up_on_the_board() {
    let dir = folder("photo");
    let path = dir.join("photo.jpg");
    let mut jpeg = std::io::Cursor::new(Vec::new());
    image::RgbImage::new(400, 200).write_to(&mut jpeg, image::ImageFormat::Jpeg).unwrap();
    let mut jpeg = jpeg.into_inner();
    let kind = Kind::File { path: path.to_string_lossy().into_owned() };
    std::fs::write(&path, &jpeg).unwrap();
    let [w, h] = first_size(&kind);
    assert!(w > h);
    jpeg.splice(
        2..2,
        b"\xff\xe1\x00\x22Exif\0\0II\x2a\0\x08\0\0\0\x01\0\x12\x01\x03\0\x01\0\0\0\x06\0\0\0\0\0\0\0".iter().copied(),
    );
    std::fs::write(&path, &jpeg).unwrap();
    assert_eq!(first_size(&kind), [h, w]);
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn writing_starts_where_the_words_were_pressed() {
    let said = "# Plan\nWe go on the **4th** of May\n- Pack light\n```\nlet a;\n```";
    // Points across the card and lines down it, 12 points in, and what's said once an X is typed.
    for (x, line, after) in [
        (200.0, 0, "# PlanX\nWe go on the **4th** of May\n- Pack light\n```\nlet a;\n```"),
        (12.0, 1, "# Plan\nXWe go on the **4th** of May\n- Pack light\n```\nlet a;\n```"),
        (220.0, 1, "# Plan\nWe go on the **4th** of MayX\n- Pack light\n```\nlet a;\n```"),
        (14.0, 2, "# Plan\nWe go on the **4th** of May\n- XPack light\n```\nlet a;\n```"),
        (200.0, 2, "# Plan\nWe go on the **4th** of May\n- Pack lightX\n```\nlet a;\n```"),
        (200.0, 4, "# Plan\nWe go on the **4th** of May\n- Pack light\n```\nlet a;X\n```"),
    ] {
        let mut rt = with(vec![(Kind::note(said), [0.0, 0.0, 240.0, 144.0])]);
        let p = at(&rt, x, 12.0 + 20.0 * line as f32 + 10.0);
        double(&mut rt, p);
        letter(&mut rt, "X");
        tap(&mut rt, Key::Escape, Mods::default());
        assert_eq!(rt.state.threads[0].board.get(1).and_then(|c| c.kind.text()).map(String::as_str), Some(after));
    }
}

#[test]
fn a_side_pulled_on_something_large_goes_on_from_where_it_is() {
    let card = |kind, w, h| Card { id: 1, x: 0.0, y: 0.0, w, h, by: Author::You, tone: Default::default(), kind };
    let wide = card(Kind::Group { title: "Plan".into() }, 3_200.0, 5_600.0);
    assert_eq!(pulled(&wide, [1, 0], [16.0, 0.0], false), [0.0, 0.0, 3_216.0, 5_600.0]);
    assert_eq!(pulled(&wide, [0, 1], [0.0, -16.0], false), [0.0, 0.0, 3_200.0, 5_584.0]);
    assert_eq!(pulled(&wide, [-1, -1], [16.0, 16.0], false), [16.0, 16.0, 3_184.0, 5_584.0]);
    let design = card(Kind::Design { page: None, title: String::new(), was: Vec::new() }, 1_920.0, 1_080.0);
    assert_eq!(pulled(&design, [1, 0], [16.0, 0.0], false), [0.0, 0.0, 1_936.0, 1_080.0]);
    assert_eq!(widened(&design, 1, 1_920.0), [0.0, 0.0, 1_920.0, 1_080.0]);

    // All of it, with the pointer: what the group holds stays in it.
    let mut rt = with(vec![group([0.0, 0.0, 3_200.0, 400.0]), note([2_800.0, 100.0])]);
    let foot = at(&rt, 400.0, 400.0);
    drag_by(&mut rt, foot, [0.0, 40.0]);
    assert_eq!(board(&rt).get(1).unwrap().rect(), [0.0, 0.0, 3_200.0, 440.0]);
    rt.update(|s, tx| s.boards.get_mut(&Some(1)).unwrap().look(View { scale: 1.0, x: 3_000.0, y: 300.0 }, tx));
    settle(&mut rt);
    let side = at(&rt, 3_200.0, 200.0);
    drag_by(&mut rt, side, [40.0, 0.0]);
    assert_eq!(board(&rt).get(1).unwrap().rect(), [0.0, 0.0, 3_240.0, 440.0]);
    assert_eq!(board(&rt).held_by(1), [2]);
}

#[test]
fn a_held_arrow_key_is_one_step_with_an_arrow_drawn_to_what_moves() {
    let mut rt = notes(&[[0.0, 0.0], [300.0, 200.0]]);
    rt.update(|s, _| {
        s.edit_board(Some(1), Author::You, "Add arrow", |b| {
            let kind =
                Kind::Arrow { from: End::Card(1), to: End::Card(2), text: String::new(), heads: Default::default() };
            b.add(kind, [0.0; 4], Author::You)
        });
    });
    settle(&mut rt);
    let one = at(&rt, 100.0, 20.0);
    click(&mut rt, one);
    press(&mut rt, Key::Down, Mods::default());
    // As long as it takes to cross a page: more steps than Undo remembers.
    for _ in 0..70 {
        rt.repeat_key(KeyEvent { key: Key::Down, mods: Mods::default() });
        rt.frame(1.0 / 30.0);
    }
    assert_eq!(place_of(&rt, 1), [0.0, 71.0 * GRID]);
    assert_eq!(steps(&rt), ["Add arrow", "Move"]);
    command(&mut rt, 'z');
    assert_eq!(place_of(&rt, 1), [0.0, 0.0]);
}

#[test]
fn a_copied_picture_can_be_pasted_after_undo_let_go_of_it() {
    let mut rt = notes(&[[0.0, 0.0]]);
    focus_board(&mut rt);
    paste_in(&mut rt, ClipboardContent::new("").with_image(ClipboardImage::from_rgba(4, 4, &[200; 64]).unwrap()));
    let Kind::File { path } = board(&rt).cards.last().unwrap().kind.clone() else { panic!("a picture") };
    let path = PathBuf::from(path);
    command(&mut rt, 'x');
    assert_eq!(ids(&rt), [1]);
    let words = rt.state.board_clip.as_ref().unwrap().0.clone();
    for _ in 0..model::UNDO_STEPS + 1 {
        rt.update(|s, _| {
            s.edit_board(Some(1), Author::You, "Move", |b| b.shift(&BTreeSet::from([1]), GRID, 0.0));
        });
    }
    assert!(path.is_file(), "it's still copied");
    paste_in(&mut rt, ClipboardContent::new(words));
    let Kind::File { path: back } = board(&rt).cards.last().unwrap().kind.clone() else { panic!("a picture") };
    assert_eq!(Path::new(&back), path);

    // Once it's neither copied nor on a board, it goes.
    rt.update(|s, tx| {
        s.edit_board(Some(1), Author::You, "Delete", |b| b.remove(&b.cards.iter().map(|c| c.id).skip(1).collect()));
        s.edit_board(Some(1), Author::You, "Add note", |b| {
            b.add(Kind::note("Else"), [0.0, 600.0, 240.0, 44.0], Author::You)
        });
        select_all(s, Some(1));
        copy(s, Some(1), tx);
        s.forget_board_steps();
    });
    assert!(!path.exists());
}

/// The letters on the board's menus work with Caps Lock on, and on a keyboard that types another
/// script, where the key with an N on it types т.
#[test]
fn the_boards_letters_work_whatever_the_keyboard_types() {
    use rune::PhysicalKeyCode as At;
    for (types, at, tool) in [
        ("T", At::KeyT, Tool::Text),
        ("е", At::KeyT, Tool::Text),
        ("ε", At::KeyT, Tool::Text),
        ("A", At::KeyA, Tool::Arrow),
        ("ф", At::KeyA, Tool::Arrow),
        // A letter of its own, on an A key held with AltGr.
        ("ą", At::KeyA, Tool::Select),
    ] {
        let mut rt = notes(&[[0.0, 0.0]]);
        focus_board(&mut rt);
        let base = types.to_lowercase().chars().next();
        rt.key_with(rune::KeyEvent { key: Key::Text(types.into()), mods: Mods::default() }, at, base);
        settle(&mut rt);
        assert!(ui(&rt).tool == tool, "{types} from {at:?} takes {tool:?}, not {:?}", ui(&rt).tool);
    }
    // Digits need ⇧ in France.
    let mut rt = notes(&[[0.0, 0.0]]);
    focus_board(&mut rt);
    rt.update(|s, _| s.boards.get_mut(&Some(1)).unwrap().placed.set(true));
    letter(&mut rt, "+");
    assert!(ui(&rt).zoom.scale() > 1.05);
    let shift = Mods { shift: true, ..Mods::default() };
    rt.key_with(rune::KeyEvent { key: Key::Text("1".into()), mods: shift }, At::Digit1, Some('&'));
    for _ in 0..60 {
        rt.frame(1.0 / 60.0);
    }
    assert!((ui(&rt).zoom.scale() - 1.0).abs() < 0.01, "at {}", ui(&rt).zoom.scale());
}

#[test]
fn what_is_too_long_to_paste_on_an_arrow_stays_out_and_molly_says_why() {
    let line = Kind::Arrow {
        from: End::At([0.0, 0.0]),
        to: End::At([300.0, 0.0]),
        text: "then".into(),
        heads: Default::default(),
    };
    let mut rt = with(vec![(line, [0.0; 4])]);
    rt.update(|s, tx| write(s, Some(1), 1, tx));
    settle(&mut rt);
    rt.paste("x".repeat(model::MAX_TITLE));
    settle(&mut rt);
    tap(&mut rt, Key::Escape, Mods::default());
    assert_eq!(board(&rt).get(1).unwrap().kind.text().unwrap(), "then");
    assert_eq!(
        rt.state.toast.take().unwrap().message,
        "Nothing was pasted: an arrow holds up to 200 characters. Paste it in a note instead."
    );
}

/// Rune draws by itself where there's no GPU, and one frame it can't draw moves the window to a
/// software one, many times slower, for as long as Molly runs.
#[test]
fn a_board_needs_no_gpu() {
    use rune::render::cpu_boot::Scene;
    // The board is what Molly opens on, so its first frame counts too.
    let mut s = hermetic();
    s.threads.push(Thread::new(1, "Launch".into(), None));
    s.open_chat(1);
    let b = &mut s.threads[0].board;
    b.open = true;
    for (kind, at) in [(Kind::note("One"), [0.0, 0.0, 240.0, 44.0]), group([0.0, 100.0, 400.0, 300.0])] {
        b.add(kind, at, Author::You).unwrap();
    }
    b.tidy();
    let mut rt = Runtime::new(s, crate::shell::view, (1240.0, 780.0), Env::new(false, 1.0));
    rt.set_renderer_kind(rune::RendererKind::Cpu);
    rt.on_key = Some(crate::shell::on_key);
    rt.frame(0.0);
    let mut draws = |what: &str, step: &dyn Fn(&mut Runtime<Molly>)| {
        step(&mut rt);
        for n in 0..30 {
            if n > 0 {
                settle(&mut rt);
                rt.frame(1.0 / 60.0);
            }
            let scene = Scene::new(&rt.instances, &rt.text.atlas, &rt.images, (1240, 780), rt.clear_color())
                .srgb_blend(rt.srgb_blend());
            assert_eq!(scene.needs_gpu(), None, "{what}, frame {n}");
        }
        assert!(rt.find("board-dots").is_some(), "{what}: the dots are there all the same");
    };
    draws("open", &|_| {});
    draws("panned", &|rt| rt.wheel_xy(800.0, 400.0, -40.0, -25.0));
    draws("zoomed", &|rt| {
        rt.update(|s, tx| s.boards.get_mut(&Some(1)).unwrap().look(View { scale: 0.3, x: 0.0, y: 0.0 }, tx))
    });
    draws("selected", &|rt| select(rt, &[1, 2]));
}
