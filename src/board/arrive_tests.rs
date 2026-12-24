use std::collections::BTreeSet;

use rune::Runtime;

use super::super::input::tests::{settle, with};
use super::super::model::{Author, Kind};
use super::*;

fn board() -> Runtime<Molly> {
    with(vec![(Kind::note("Mine"), [0.0, 0.0, 240.0, 44.0])])
}

fn say(rt: &mut Runtime<Molly>) {
    rt.update(|s, _| {
        s.threads[0].push(Item::User {
            text: "Add three".into(),
            attachments: Vec::new(),
            context: Vec::new(),
            checkpoint: None,
        })
    });
    settle(rt);
}

fn agent_adds(rt: &mut Runtime<Molly>, x: f32) -> CardId {
    rt.update(|s, _| {
        s.edit_board(Some(1), Author::Agent, "Edit", |b| {
            b.add(Kind::note("New"), [x, 0.0, 240.0, 44.0], Author::Agent)
        });
    });
    settle(rt);
    rt.state.board(Some(1)).unwrap().cards.last().unwrap().id
}

fn wait(rt: &mut Runtime<Molly>) {
    for _ in 0..12 {
        rt.frame(0.1);
        settle(rt);
    }
}

fn now(rt: &Runtime<Molly>) -> View {
    rt.state.boards[&Some(1)].view()
}

/// Whether all of a card shows, clear of the tools and the chat box.
fn shown(rt: &Runtime<Molly>, id: CardId) -> bool {
    let [x, y, w, h] = rt.state.board(Some(1)).unwrap().get(id).unwrap().rect();
    let clear = view::clear(&rt.state.boards[&Some(1)], now(rt));
    model::contains(clear, [x, y]) && model::contains(clear, [x + w, y + h])
}

fn told(rt: &Runtime<Molly>) -> bool {
    rt.find("board-news").is_some()
}

#[test]
fn the_page_goes_to_what_was_asked_for() {
    let mut rt = board();
    say(&mut rt);
    let was = now(&rt);
    let first = agent_adds(&mut rt, 3_000.0);
    assert!(!told(&rt), "it's on its way there");
    wait(&mut rt);
    assert!(shown(&rt, first) && !told(&rt));
    assert_eq!(now(&rt).scale, was.scale, "no nearer or further than it has to be");
    // Both of what one message asked for show together.
    let second = agent_adds(&mut rt, 4_400.0);
    wait(&mut rt);
    assert!(shown(&rt, first) && shown(&rt, second) && now(&rt).scale < was.scale);
    // Too far apart to read, it's the latest.
    let far = agent_adds(&mut rt, 40_000.0);
    wait(&mut rt);
    assert!(shown(&rt, far) && !shown(&rt, first) && now(&rt).scale > LEAST);
}

#[test]
fn what_shows_already_moves_nothing() {
    let mut rt = board();
    say(&mut rt);
    let was = now(&rt);
    agent_adds(&mut rt, 260.0);
    wait(&mut rt);
    assert_eq!(now(&rt), was);
}

#[test]
fn someone_at_work_on_the_board_keeps_their_place_and_is_told() {
    let acts: [fn(&mut Runtime<Molly>); 4] = [
        |_| {},
        |rt| {
            say(rt);
            rt.update(|s, tx| input::pan(s, Some(1), [40.0, 0.0], tx));
        },
        |rt| {
            say(rt);
            rt.update(|s, _| {
                s.edit_board(Some(1), Author::You, "Move", |b| b.shift(&BTreeSet::from([1]), 16.0, 0.0));
            });
        },
        |rt| {
            say(rt);
            let (x, y) = rt.find("board-card-1").unwrap();
            rt.pointer_down(x, y);
            rt.pointer_up(x, y);
        },
    ];
    for (n, act) in acts.into_iter().enumerate() {
        let mut rt = board();
        act(&mut rt);
        settle(&mut rt);
        let was = now(&rt);
        agent_adds(&mut rt, 3_000.0);
        wait(&mut rt);
        assert_eq!(now(&rt), was, "{n}");
        assert!(told(&rt), "{n}");
    }
}

#[test]
fn less_motion_goes_there_at_once() {
    let mut rt = board();
    rt.set_system_reduced_motion(true);
    rt.frame(0.0);
    say(&mut rt);
    let id = agent_adds(&mut rt, 3_000.0);
    assert!(shown(&rt, id));
}

#[test]
fn the_page_travels_to_what_someone_asks_to_see() {
    let far = || with([0.0, 6_000.0].map(|x| (Kind::note("Note"), [x, 0.0, 240.0, 44.0])).into());
    let ask = |rt: &mut Runtime<Molly>| {
        rt.update(|s, tx| input::fit(s, Some(1), tx));
        settle(rt);
    };
    let mut rt = far();
    let was = now(&rt);
    ask(&mut rt);
    rt.frame(0.1);
    settle(&mut rt);
    let half = now(&rt);
    wait(&mut rt);
    let all = now(&rt);
    assert!(
        shown(&rt, 1) && shown(&rt, 2) && all.scale < half.scale && half.scale < was.scale,
        "{was:?} {half:?} {all:?}"
    );
    // Whoever moves the page on the way has it from there.
    let mut rt = far();
    ask(&mut rt);
    rt.frame(0.1);
    settle(&mut rt);
    rt.update(|s, tx| input::pan(s, Some(1), [40.0, 0.0], tx));
    let mine = now(&rt);
    wait(&mut rt);
    assert_eq!(now(&rt), mine);
    let mut rt = far();
    rt.set_system_reduced_motion(true);
    rt.frame(0.0);
    ask(&mut rt);
    assert!(same(now(&rt), all), "with less motion it's there at once");
}

#[test]
fn what_someone_comes_closer_to_never_goes_away_from_them() {
    let (a, b) = (View { scale: 0.2, x: 0.0, y: 0.0 }, View { scale: 1.0, x: 2_000.0, y: 900.0 });
    for (a, b) in [(a, b), (b, a), (a, View { scale: 0.2, ..b })] {
        let off = |v: View| (b.x - v.x).hypot(b.y - v.y) * v.scale;
        let way: Vec<f32> = (0..=20).map(|i| off(between(a, b, i as f32 / 20.0))).collect();
        assert!(way.windows(2).all(|w| w[1] <= w[0] + 0.01), "{way:?}");
        assert!(same(between(a, b, 0.0), a) && same(between(a, b, 1.0), b));
    }
}

#[test]
fn a_question_just_answered_leaves_its_room_to_whats_new() {
    for still in [false, true] {
        let went = [false, true].map(|asked| {
            let mut rt = board();
            rt.set_system_reduced_motion(still);
            rt.frame(0.0);
            say(&mut rt);
            rt.update(|s, _| {
                if asked {
                    let dock = &s.boards[&Some(1)].dock;
                    dock.set(dock.get() + 200.0);
                }
                s.edit_board(Some(1), Author::Agent, "Edit", |b| {
                    b.add(Kind::note("New"), [3_000.0, 0.0, 240.0, 400.0], Author::Agent)
                });
            });
            settle(&mut rt);
            wait(&mut rt);
            now(&rt)
        });
        assert!(same(went[0], went[1]), "{still}: {went:?}");
    }
}
