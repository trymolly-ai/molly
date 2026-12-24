use rune::Runtime;

use super::super::input::tests::{settle, with};
use super::super::model::{Author, End, Form, Heads};
use super::*;

fn board() -> Runtime<Molly> {
    with(vec![
        (Kind::note("Order"), [0.0, 0.0, 240.0, 44.0]),
        (Kind::note("Bake"), [0.0, 200.0, 240.0, 44.0]),
        (Kind::Arrow { from: End::Card(1), to: End::Card(2), text: String::new(), heads: Heads::End }, [0.0; 4]),
    ])
}

fn agent(rt: &mut Runtime<Molly>, change: impl Fn(&mut Board)) {
    rt.update(|s, _| {
        s.edit_board(Some(1), Author::Agent, "Agent's changes", |b| change(b));
    });
    settle(rt);
}

fn drawn(rt: &Runtime<Molly>, id: CardId) -> Option<[f32; 4]> {
    let key = format!("board-place-{id}");
    rt.elements().into_iter().find(|e| e.key.as_deref() == Some(&*key) && !e.exiting).map(|e| e.rect)
}

fn wait(rt: &mut Runtime<Molly>, seconds: f32) {
    for _ in 0..(seconds / 0.02).round() as usize {
        rt.frame(0.02);
        settle(rt);
    }
}

#[test]
fn an_arrow_stays_joined_to_what_glides() {
    let mut rt = board();
    let [to_y, was] = [drawn(&rt, 2).unwrap()[1], drawn(&rt, 3).unwrap()[3]];
    agent(&mut rt, |b| b.get_mut(2).unwrap().y = 400.0);
    let joined = |rt: &Runtime<Molly>| {
        let (card, arrow) = (drawn(rt, 2).unwrap(), drawn(rt, 3).unwrap());
        (card[1], arrow[1] + arrow[3], arrow[3])
    };
    let (start, _, long) = joined(&rt);
    assert!((start - to_y).abs() < 1.0 && (long - was).abs() < 1.0, "it sets off from where it was: {start} {to_y}");
    let mut last = start;
    for _ in 0..40 {
        wait(&mut rt, 0.02);
        let (card, tip, _) = joined(&rt);
        assert!(card >= last && (card - tip).abs() < 24.0, "the arrow ends at the card: {card} {tip}");
        last = card;
    }
    assert!(last > start + 50.0 && !rt.state.boards[&Some(1)].glide.moves());
    // Undo glides back the same way.
    rt.update(|s, tx| super::super::input::step(s, Some(1), false, tx));
    settle(&mut rt);
    assert!((joined(&rt).0 - last).abs() < last - start);
    wait(&mut rt, 0.4);
    assert!((joined(&rt).0 - start).abs() < 1.0);
}

#[test]
fn what_an_agent_adds_comes_one_after_another_an_arrow_after_its_ends() {
    let mut rt = board();
    agent(&mut rt, |b| {
        let shape = |text: &str| Kind::Shape { form: Form::Box, text: text.into() };
        let a = b.add(shape("Pack"), [300.0, 0.0, 160.0, 96.0], Author::Agent).unwrap();
        let c = b.add(shape("Send"), [300.0, 200.0, 160.0, 96.0], Author::Agent).unwrap();
        for (from, to) in [(a, c), (2, a)] {
            b.add(
                Kind::Arrow { from: End::Card(from), to: End::Card(to), text: String::new(), heads: Heads::End },
                [0.0; 4],
                Author::Agent,
            );
        }
    });
    let mut came: Vec<CardId> = Vec::new();
    for _ in 0..60 {
        let new: Vec<CardId> =
            [4, 5, 6, 7].into_iter().filter(|&id| !came.contains(&id) && drawn(&rt, id).is_some()).collect();
        assert!(new.len() <= 1, "one at a time: {new:?}");
        came.extend(new);
        wait(&mut rt, 0.02);
    }
    assert_eq!(came, [4, 7, 5, 6]);
    // Without motion it's all there at once.
    let mut rt = board();
    rt.set_system_reduced_motion(true);
    settle(&mut rt);
    agent(&mut rt, |b| {
        for n in 0..3 {
            b.add(Kind::note("New"), [300.0, n as f32 * 80.0, 240.0, 44.0], Author::Agent);
        }
    });
    settle(&mut rt);
    assert!([4, 5, 6].iter().all(|&id| drawn(&rt, id).is_some()));
}

#[test]
fn many_things_take_no_longer_than_a_few() {
    let mut rt = board();
    agent(&mut rt, |b| {
        for n in 0..90 {
            b.add(
                Kind::note("New"),
                [300.0 + (n % 9) as f32 * 260.0, (n / 9) as f32 * 80.0, 240.0, 44.0],
                Author::Agent,
            );
        }
    });
    wait(&mut rt, 0.9);
    assert!(rt.state.boards[&Some(1)].glide.waiting.is_empty());
}
