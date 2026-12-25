//! How long what people do on a full board takes, beside the steps in `crate::speed_tests`.
//! `cargo test --release --bin molly -- --ignored --exact board::speed_tests::timings --nocapture`
//! prints them.

use std::collections::BTreeSet;
use std::hint::black_box;
use std::time::Instant;

use rune::{Key, Mods, Runtime};

use super::input::tests::{at, runtime};
use super::model::{Author, Board, Card, CardId, End, Form, Kind, TextSize, View};
use super::{BoardUi, input, view};
use crate::state::{Molly, Overlay};
use crate::tests::hermetic;
use crate::thread::Thread;

/// `cards` things in groups of ten: notes, a shape, words, a file and the arrows between them.
pub(super) fn full(cards: usize) -> Board {
    let mut b = Board::default();
    for n in 0..cards.div_ceil(10) {
        let [x, y] = [(n % 10) as f32 * 640.0, (n / 10) as f32 * 520.0];
        let mut put =
            |kind, [dx, dy, w, h]: [f32; 4]| b.add(kind, [x + dx, y + dy, w, h], Author::You).expect("there's room");
        put(Kind::Group { title: format!("Part {n}") }, [0.0, 0.0, 600.0, 480.0]);
        let [one, two, three] = [0.0, 1.0, 2.0].map(|row| {
            put(
                Kind::note(format!("**Note {n}.{row}**\n\nWhat it does, and why it matters.\n\n- one\n- two")),
                [16.0, 40.0 + row * 148.0, 240.0, 132.0],
            )
        });
        put(Kind::File { path: format!("/nowhere/{n}.txt") }, [320.0, 40.0, 240.0, 64.0]);
        let shape = put(Kind::Shape { form: Form::Diamond, text: "Ready?".into() }, [320.0, 208.0, 160.0, 96.0]);
        let words =
            put(Kind::Text { text: "What comes next".into(), size: TextSize::Large }, [320.0, 330.0, 220.0, 32.0]);
        for (from, to) in [(one, shape), (two, words), (three, words)] {
            let kind = Kind::Arrow {
                from: End::Card(from),
                to: End::Card(to),
                text: String::new(),
                heads: Default::default(),
            };
            put(kind, [0.0; 4]);
        }
    }
    b.tidy();
    b
}

fn open(board: Board, scale: f32) -> Runtime<Molly> {
    let mut s = hermetic();
    s.threads.push(Thread::new(1, "Launch".into(), None));
    s.next_thread_id = 2;
    s.open_chat(1);
    s.threads[0].board = Board { open: true, view: Some(View { scale, x: 600.0, y: 400.0 }), ..board };
    let mut rt = runtime(s);
    rt.update(|_, tx| tx.focus(input::CANVAS, true));
    frame(&mut rt);
    rt
}

fn frame(rt: &mut Runtime<Molly>) {
    rt.update(|s, tx| {
        view::tick(s, tx);
    });
    rt.frame(1.0 / 60.0);
}

fn choose(rt: &mut Runtime<Molly>, which: impl Fn(&Card) -> bool) {
    rt.update(|s, _| {
        let ids: BTreeSet<CardId> = s.threads[0].board.cards.iter().filter(|c| which(c)).map(|c| c.id).collect();
        s.boards.get_mut(&Some(1)).unwrap().selected = ids;
    });
    frame(rt);
}

/// Prints the middle and the slowest twentieth of `times` runs.
fn show(name: &str, times: usize, mut step: impl FnMut(usize)) {
    let mut ms: Vec<f64> = (0..times)
        .map(|n| {
            let from = Instant::now();
            step(n);
            from.elapsed().as_secs_f64() * 1_000.0
        })
        .collect();
    ms.sort_by(f64::total_cmp);
    println!("{name:<44} {:>8.2} ms  slowest {:>8.2} ms", ms[times / 2], ms[times * 19 / 20]);
}

fn cmd() -> Mods {
    Mods { cmd: true, ctrl: !cfg!(target_os = "macos"), ..Mods::default() }
}

fn press(rt: &mut Runtime<Molly>, key: Key, mods: Mods) {
    crate::tests::press(rt, key, mods);
    frame(rt);
}

/// How long the quickest of a few runs takes, which leaves out what else the computer is doing.
fn quickest<R>(step: impl Fn() -> R) -> f64 {
    let once = || {
        let from = Instant::now();
        black_box(step());
        from.elapsed().as_secs_f64()
    };
    (0..7).map(|_| once()).fold(f64::INFINITY, f64::min)
}

#[test]
fn a_full_board_is_looked_through_once_and_not_for_every_card() {
    let b = full(1_000);
    let all: BTreeSet<CardId> = b.cards.iter().map(|c| c.id).collect();
    let everything = BoardUi { selected: all.clone(), ..Default::default() };
    // One is left out, away from the rest, so each of them is held against it.
    let but_one = BoardUi { selected: all.iter().copied().skip(1).collect(), ..Default::default() };
    let one_by_one = quickest(|| b.cards.iter().filter_map(|c| b.group_of(c.id)).count());
    for (what, times, took) in [
        ("finding what groups hold", 3.0, quickest(|| b.held())),
        ("reading order", 3.0, quickest(|| input::reading_order(&b, &all))),
        ("where a drag would land", 8.0, quickest(|| b.landing(&all, [8.0, 8.0]))),
        ("what can leave its group", 3.0, quickest(|| input::in_groups(&b, &everything))),
        ("what can come to the front", 3.0, quickest(|| input::can_stack(&b, &but_one))),
    ] {
        assert!(took * times < one_by_one, "{what} takes as long as looking through the board for each card");
    }
}

#[test]
#[ignore = "timings"]
fn timings() {
    for cards in [100, 1_000] {
        println!("── {cards} cards");
        let fresh = || open(full(cards), 1.0);

        let mut rt = fresh();
        show("rest", 60, |_| frame(&mut rt));
        choose(&mut rt, |c| c.id == 2);
        show("rest, one selected", 60, |_| {
            rt.update(|_, _| {});
            frame(&mut rt)
        });
        show("pan, one selected", 60, |n| {
            rt.wheel_xy(600.0, 300.0, if n % 2 == 0 { 9.0 } else { -9.0 }, 0.0);
            frame(&mut rt);
        });
        choose(&mut rt, |_| true);
        show("rest, all selected", 30, |_| {
            rt.update(|_, _| {});
            frame(&mut rt)
        });
        choose(&mut rt, |c| c.id % 2 == 0);
        show("rest, half selected", 30, |_| {
            rt.update(|_, _| {});
            frame(&mut rt)
        });
        show("pan, half selected", 30, |n| {
            rt.wheel_xy(600.0, 300.0, if n % 2 == 0 { 9.0 } else { -9.0 }, 0.0);
            frame(&mut rt);
        });
        rt.update(|s, _| {
            s.boards.get_mut(&Some(1)).unwrap().spot = Some([0.0; 2]);
            s.menu_at = (400.0, 300.0);
            s.overlay = Some(Overlay::BoardMenu);
        });
        show("menu open, half selected", 2, |_| {
            rt.update(|_, _| {});
            frame(&mut rt)
        });

        let mut rt = fresh();
        show("walk with Tab", 40, |_| press(&mut rt, Key::Tab, Mods::default()));
        let mut rt = fresh();
        choose(&mut rt, |c| c.id == 2);
        show("nudge with an arrow key", 40, |n| {
            press(&mut rt, if n % 2 == 0 { Key::Right } else { Key::Left }, Mods::default())
        });
        show("undo", 40, |_| press(&mut rt, Key::Command('z'), cmd()));
        choose(&mut rt, |_| true);
        show("nudge everything", 10, |n| {
            press(&mut rt, if n % 2 == 0 { Key::Right } else { Key::Left }, Mods::default())
        });
        show("select everything", 10, |_| press(&mut rt, Key::Command('a'), cmd()));
        show("copy everything", 5, |_| press(&mut rt, Key::Command('c'), cmd()));
        show("group everything, then undo", 3, |_| {
            press(&mut rt, Key::Command('g'), cmd());
            rt.update(|s, tx| input::step(s, Some(1), false, tx));
        });
        choose(&mut rt, |_| true);
        show("tidy everything up, then undo", 3, |_| {
            rt.update(|s, tx| input::tidy_up(s, Some(1), tx));
            frame(&mut rt);
            rt.update(|s, tx| input::step(s, Some(1), false, tx));
        });

        let half = full(cards / 2);
        let mut rt = open(half, 1.0);
        choose(&mut rt, |_| true);
        show("duplicate half a board, then undo", 5, |_| {
            press(&mut rt, Key::Command('d'), cmd());
            rt.update(|s, tx| input::step(s, Some(1), false, tx));
        });
        let kinds: Vec<Kind> = (0..cards / 10).map(|n| Kind::File { path: format!("/nowhere/{n}.pdf") }).collect();
        show("add a tenth as many files, then undo", 3, |_| {
            rt.update(|s, tx| {
                input::put(s, Some(1), kinds.clone(), None, "Add files", tx);
            });
            rt.update(|s, tx| input::step(s, Some(1), false, tx));
        });

        let mut rt = fresh();
        show("add a note, then undo", 10, |_| {
            press(&mut rt, Key::Text("n".into()), Mods::default());
            rt.update(|s, tx| input::step(s, Some(1), false, tx));
            frame(&mut rt);
            rt.update(|_, tx| tx.focus(input::CANVAS, false));
        });

        let mut rt = fresh();
        press(&mut rt, Key::Text("n".into()), Mods::default());
        show("type in a note", 30, |_| press(&mut rt, Key::Text("a".into()), Mods::default()));

        for (name, scale) in [("", 1.0), (" from far away", 0.2)] {
            let mut rt = open(full(cards), scale);
            show(&format!("zoom{name}"), 40, |n| {
                rt.update(|s, tx| {
                    let ui = s.boards.get_mut(&Some(1)).unwrap();
                    ui.look(View { scale: scale * (1.0 + 0.004 * n as f32), x: 600.0, y: 400.0 }, tx);
                });
                frame(&mut rt);
            });
            let mut rt = open(full(cards), scale);
            let (x, y) = at(&rt, 100.0, 60.0);
            rt.pointer_down(x, y);
            show(&format!("drag a card with an arrow{name}"), 40, |n| {
                rt.pointer_move(x + 6.0 + n as f32, y + n as f32);
                frame(&mut rt);
            });
            rt.pointer_up(x, y);
            let mut rt = open(full(cards), scale);
            choose(&mut rt, |_| true);
            let (x, y) = at(&rt, 100.0, 60.0);
            rt.pointer_down(x, y);
            show(&format!("drag everything{name}"), 20, |n| {
                rt.pointer_move(x + 6.0 + n as f32, y + n as f32);
                frame(&mut rt);
            });
            rt.pointer_up(x, y);
            let mut rt = open(full(cards), scale);
            let (x, y) = at(&rt, -20.0, -20.0);
            rt.pointer_down(x, y);
            show(&format!("draw a box around cards{name}"), 40, |n| {
                rt.pointer_move(x + 10.0 + 12.0 * n as f32, y + 10.0 + 8.0 * n as f32);
                frame(&mut rt);
            });
            rt.pointer_up(x, y);
        }
    }
}
