use rune::{Env, Key, KeyEvent, Mods, Runtime};

use super::*;
use crate::pages::ask_scenes as scenes;
use crate::shell::view;
use crate::tests::{click, hermetic, press, rect_of, texts_in};
use crate::thread::{ApprovalState, FormState};

fn window(scene: fn(&mut Molly), size: (f32, f32)) -> Runtime<Molly> {
    let mut s = hermetic();
    scene(&mut s);
    let mut rt = Runtime::new(s, view, size, Env::new(false, 1.0));
    rt.frame(0.0);
    rt.settle_all();
    rt
}

fn draft(rt: &Runtime<Molly>, key: &str) -> Option<FieldValue> {
    rt.state.form_drafts.get(&draft_key(1, "q1")).and_then(|d| d.values.get(key).cloned())
}

/// No agent is running here, so what was sent ends as not delivered, with its answers kept.
fn sent(s: &Molly) -> Vec<String> {
    s.threads[0]
        .items
        .iter()
        .find_map(|i| match i {
            Item::Form { state, answers, .. } if *state != FormState::Pending => {
                Some(answers.iter().map(|(_, a)| a.clone()).collect())
            }
            _ => None,
        })
        .unwrap_or_default()
}

fn write(rt: &mut Runtime<Molly>, words: &str) {
    rt.update(|_, tx| tx.focus(crate::browser::COMPOSER_KEY, true));
    press(rt, Key::Text(words.into()), Mods::default());
    rt.frame(1.0 / 60.0);
    rt.settle_all();
}

#[test]
fn each_answer_brings_the_next_question_and_the_last_one_sends_them() {
    let mut rt = window(scenes::first_of_three, (1240.0, 780.0));
    let on_box = |rt: &Runtime<Molly>| texts_in(rt, "ask").join("\n");
    assert!(on_box(&rt).contains("1 of 3") && on_box(&rt).contains("Which queue"));
    assert!(rect_of(&rt, "ask")[1] > rect_of(&rt, &crate::pages::chat::timeline_key(1))[1]);
    click(&mut rt, "ask-q1-0-1");
    rt.settle_all();
    assert_eq!(draft(&rt, "0"), Some(FieldValue::Text("SQS".into())));
    assert!(on_box(&rt).contains("2 of 3"));
    // Someone who can't see it hears what's asked now.
    let second = rt.state.threads[0].items.iter().find_map(Item::questions).unwrap()[1].title.clone();
    assert_eq!(rt.state.said.take(), Some(crate::activity::plain(&second)));
    // Back to change the first, which goes on to the one that still has no answer.
    click(&mut rt, "ask-previous-1");
    rt.settle_all();
    click(&mut rt, "ask-q1-0-0");
    rt.settle_all();
    assert!(on_box(&rt).contains("2 of 3"));
    click(&mut rt, "ask-q1-1-2");
    rt.settle_all();
    assert!(on_box(&rt).contains("3 of 3"));
    click(&mut rt, "ask-q1-2-0");
    click(&mut rt, "ask-q1-2-2");
    assert!(rt.state.threads[0].has_pending_approval(), "ticking isn't sending");
    rt.settle_all();
    click(&mut rt, "composer-send");
    rt.settle_all();
    assert_eq!(sent(&rt.state), ["Kafka (Recommended)", "Sample data", "Europe, Asia"]);
    // No agent runs here, so they aren't delivered, and the box says nothing it doesn't know.
    assert!(rt.find("ask").is_none());
    delivered(&mut rt);
    // What was pressed stays a moment, and can't be pressed again.
    assert!(on_box(&rt).contains("3 of 3"));
    let _ = rt.try_click("ask-q1-2-1");
    assert!(draft(&rt, "2").is_none());
    pass(&mut rt);
    assert!(rt.find("ask").is_none() && rt.state.asks.is_empty());
}

/// As if an agent had taken the answer.
fn delivered(rt: &mut Runtime<Molly>) {
    for item in &mut rt.state.threads[0].items {
        match item {
            Item::Approval { state, .. } if *state == ApprovalState::Expired => *state = ApprovalState::Allowed,
            Item::Form { state, .. } if *state == FormState::Expired => *state = FormState::Sent,
            _ => {}
        }
    }
    // It was on its way out, so it comes back before it comes to rest.
    for _ in 0..2 {
        rt.frame(1.0 / 60.0);
        rt.settle_all();
    }
}

/// The moment an answer stays goes by.
fn pass(rt: &mut Runtime<Molly>) {
    for at in [10.0, 10.0 + STAYS / 2.0, 10.0 + STAYS] {
        assert!(rt.find("ask").is_some());
        rt.update(|s, tx| {
            tick(s, at, tx);
        });
        rt.settle_all();
        rt.frame(1.0 / 60.0);
    }
}

#[test]
fn a_permission_shows_what_was_pressed_where_it_was_pressed() {
    let mut rt = window(scenes::command, (1240.0, 780.0));
    let main = "approval-r1-allow";
    let (before, was) = (rect_of(&rt, main), rect_of(&rt, "ask"));
    click(&mut rt, main);
    delivered(&mut rt);
    assert!(texts_in(&rt, "ask").join("\n").contains("Running"));
    assert_eq!((rect_of(&rt, main), rect_of(&rt, "ask")), (before, was), "nothing moves");
    // Another question never waits for it to go.
    let mut next = rt.state.threads[0].items.last().unwrap().clone();
    if let Item::Approval { request_id, state, .. } = &mut next {
        *request_id = "next".into();
        *state = ApprovalState::Pending;
    }
    let whole = rt.state.threads[0].items.clone();
    rt.state.threads[0].items.push(next);
    rt.frame(0.0);
    rt.settle_all();
    assert!(!texts_in(&rt, "ask").join("\n").contains("Running"));
    rt.state.threads[0].items = whole;
    rt.frame(0.0);
    pass(&mut rt);
    assert!(rt.find("ask").is_none());
}

#[test]
fn what_is_asked_takes_the_place_of_the_steps_and_gives_it_back() {
    let mut rt = window(crate::pages::trail_scenes::team, (1240.0, 780.0));
    assert!(rt.find("progress-line-1").is_some());
    rt.state.threads[0].items.push(scenes::form("q1", vec![scenes::queue(0)]));
    rt.frame(0.0);
    rt.settle_all();
    assert!(rt.find("ask").is_some() && rt.find("progress-line-1").is_none() && rt.find("progress-panel").is_none());
    rt.state.threads[0].items.pop();
    rt.frame(0.0);
    rt.settle_all();
    assert!(rt.find("ask").is_none() && rt.find("progress-line-1").is_some());
}

#[test]
fn the_chat_box_takes_a_number_or_words_of_your_own() {
    let mut rt = window(scenes::one, (1240.0, 780.0));
    write(&mut rt, "2");
    let chosen =
        |n: usize| rt.elements().into_iter().find(|e| e.key.as_deref() == Some(&format!("ask-q1-0-{n}"))).unwrap().fill;
    let [first, second, third] = [0, 1, 2].map(chosen);
    assert_eq!(rt.state.composer.text, "2");
    assert!(first == third && second != first, "the answer it stands for shows as chosen");
    assert!(rt.state.threads[0].has_pending_approval(), "a number alone doesn't answer");
    press(&mut rt, Key::Enter, Mods::default());
    assert_eq!((sent(&rt.state), rt.state.composer.text.as_str()), (vec!["SQS".to_owned()], ""));

    let mut rt = window(scenes::one, (1240.0, 780.0));
    write(&mut rt, "2 of them, whichever is cheaper");
    press(&mut rt, Key::Enter, Mods::default());
    assert_eq!(sent(&rt.state), ["2 of them, whichever is cheaper"]);
    assert!(rt.state.threads[0].followups.is_empty());

    // Words go with what's ticked, and numbers stand for all of it.
    let mut rt = window(scenes::several, (1240.0, 780.0));
    assert!(rt.state.answer_typed(1, "Brazil"));
    assert_eq!(sent(&rt.state), ["Europe, Brazil"]);
    let mut rt = window(scenes::several, (1240.0, 780.0));
    assert!(rt.state.answer_typed(1, "2, 3"));
    assert_eq!(sent(&rt.state), ["United States, Asia"]);
}

#[test]
fn what_is_put_off_folds_and_leaves_the_box_to_messages() {
    let mut rt = window(scenes::first_of_three, (1240.0, 780.0));
    click(&mut rt, "ask-later-1");
    rt.settle_all();
    assert!(rt.find("ask").is_none() && rt.state.threads[0].has_pending_approval());
    assert!(!rt.state.answer_typed(1, "2"), "nothing written now is an answer");
    let rest = window(scenes::first_of_three, (1240.0, 780.0));
    assert!(rest.find("ask-skip-1").is_none(), "skipping waits behind putting off");
    click(&mut rt, "ask-back-1");
    rt.settle_all();
    assert!(texts_in(&rt, "ask").join("\n").contains("1 of 3"));
    click(&mut rt, "ask-later-1");
    rt.settle_all();
    click(&mut rt, "ask-skip-1");
    assert!(!rt.state.threads[0].has_pending_approval());
}

#[test]
fn a_message_with_files_and_a_permission_are_not_answered_by_typing() {
    let mut rt = window(scenes::one, (1240.0, 780.0));
    rt.state.composer_files.push(crate::thread::Attachment {
        path: "/tmp/a.txt".into(),
        name: "a.txt".into(),
        image: None,
    });
    assert!(!rt.state.answer_typed(1, "2"));
    let mut rt = window(scenes::command, (1240.0, 780.0));
    assert!(!rt.state.answer_typed(1, "1") && !rt.state.answer_typed(1, "yes"));
    assert!(matches!(rt.state.threads[0].items.last(), Some(Item::Approval { state: ApprovalState::Pending, .. })));
}

#[test]
fn every_answer_can_be_reached_in_a_small_window() {
    for scene in [scenes::one as fn(&mut Molly), scenes::pictures, scenes::several] {
        for size in [(560.0, 480.0), (900.0, 640.0), (1240.0, 780.0)] {
            let rt = window(scene, size);
            let (ask, foot) = (rect_of(&rt, "ask"), rect_of(&rt, "composer-surface")[1]);
            let head = rect_of(&rt, "ask-later-1");
            assert!(head[1] >= theme::PANE_HEADER_H && head[1] + head[3] < foot, "{size:?} {head:?}");
            assert!(ask[1] + ask[3] <= foot + 1.0, "{size:?}: {ask:?} over the box at {foot}");
            let first = rect_of(&rt, "ask-q1-0-0");
            assert!(
                first[0] >= ask[0] && first[0] + first[2] <= ask[0] + ask[2] + 0.5,
                "{size:?}: {first:?} in {ask:?}"
            );
        }
    }
}

#[test]
fn the_mark_on_an_agents_own_choice_is_read_and_put_aside() {
    assert_eq!(recommended("Kafka (Recommended)"), ("Kafka", true));
    assert_eq!(recommended("Kafka (recommended) "), ("Kafka", true));
    for whole in ["Kafka", "(Recommended)", "カフカ", "", "é(recommended"] {
        assert_eq!(recommended(whole), (whole, false));
    }
}

#[test]
fn numbers_only_stand_for_answers_that_are_there() {
    let (one, many) = (scenes::queue(0), scenes::field(0, "", true, &[("a", "", ""), ("b", "", ""), ("c", "", "")]));
    assert_eq!(numbered(&one, "4"), [3]);
    for not in ["", "0", "5", "1 2", "2nd", "-1", "2.5"] {
        assert!(numbered(&one, not).is_empty(), "{not}");
    }
    assert_eq!(numbered(&many, "3, 1 3"), [2, 0]);
}

#[test]
fn the_line_of_work_grows_into_a_question_and_folds_back_from_the_box() {
    let mut rt = window(crate::pages::trail_scenes::team, (1240.0, 780.0));
    rt.frame(1.0 / 60.0);
    let plate = |rt: &Runtime<Molly>| {
        let r = rect_of(rt, "composer-shelf-plate");
        [r[1], r[1] + r[3]]
    };
    let [line, foot] = plate(&rt);
    // Each frame's top edge, while the bottom one stays with the box.
    let film = |rt: &mut Runtime<Molly>| {
        (0..40)
            .map(|_| {
                rt.frame(1.0 / 60.0);
                let [top, bottom] = plate(rt);
                assert!((bottom - foot).abs() < 0.6, "{bottom} left the box at {foot}");
                top
            })
            .collect::<Vec<_>>()
    };
    rt.update(|s, tx| {
        s.threads[0].items.push(scenes::form("q1", vec![scenes::queue(0)]));
        s.threads[0].status = ThreadStatus::Waiting;
        tick(s, 1.0, tx);
    });
    let grows = film(&mut rt);
    assert!(grows.is_sorted_by(|a, b| a >= b) && grows[0] > line - 60.0 && grows[39] < line - 150.0, "{grows:?}");
    rt.update(|s, tx| {
        s.threads[0].items.pop();
        tick(s, 2.0, tx);
    });
    let folds = film(&mut rt);
    assert!(folds.is_sorted() && folds[0] < line - 150.0 && (folds[39] - line).abs() < 1.0, "{folds:?}");
}

#[test]
fn a_long_list_is_cut_through_an_answer_and_a_number_brings_its_answer_up() {
    let mut rt = window(
        |s| {
            let mut field = scenes::queue(0);
            if let FieldKind::Choice { options } = &mut field.kind {
                *options = options.iter().cycle().take(12).cloned().collect();
            }
            scenes::chat(s, vec![scenes::form("q1", vec![field])]);
        },
        (1240.0, 780.0),
    );
    let inside = |rt: &Runtime<Molly>, n: usize| {
        let ([_, top, _, h], [_, y, _, tall]) = (rect_of(rt, "ask-q1-0-body"), rect_of(rt, &format!("ask-q1-0-{n}")));
        ((y + tall).min(top + h) - y.max(top)).max(0.0) / tall
    };
    let partly = (0..12).filter(|&n| (0.3..0.7).contains(&inside(&rt, n))).count();
    assert_eq!(partly, 1, "{:?}", (0..12).map(|n| inside(&rt, n)).collect::<Vec<_>>());
    assert_eq!(inside(&rt, 11), 0.0);
    write(&mut rt, "12");
    assert!(inside(&rt, 11) > 0.99, "{}", inside(&rt, 11));
}

#[test]
fn a_permission_says_each_thing_once_and_allowing_it_always_is_two_presses() {
    use crate::pages::choices::At;
    use crate::thread::{FileDiff, ToolState};
    let ask = || {
        let mut s = hermetic();
        crate::scene_review(&mut s);
        let t = &mut s.threads[0];
        t.status = ThreadStatus::Waiting;
        let at = t.items.len() - 1;
        if let Item::Approval { tool, summary, detail, diffs, .. } = &mut t.items[at] {
            (*tool, *summary, *detail) = ("Edit".into(), "bakery/index.html".into(), String::new());
            *diffs = vec![FileDiff {
                path: "bakery/index.html".into(),
                patch: " <h1>Bakery</h1>\n+<ul id=\"hours\"></ul>".into(),
            }];
        }
        t.items.insert(
            at,
            Item::Tool {
                id: "e".into(),
                name: "Edit".into(),
                summary: "bakery/index.html".into(),
                state: ToolState::Running,
                output: String::new(),
                diffs: Vec::new(),
                steps: Vec::new(),
            },
        );
        let mut rt = Runtime::new(s, view, (1240.0, 780.0), Env::new(false, 1.0));
        rt.frame(0.0);
        rt.settle_all();
        rt
    };
    let mut rt = ask();
    let chat = texts_in(&rt, &crate::pages::chat::timeline_key(1)).join("\n");
    assert!(!chat.contains("Waiting for you") && !chat.contains("Editing"), "{chat}");
    let asked = texts_in(&rt, "ask").join("\n");
    assert_eq!(asked.matches("index.html").count(), 1, "{asked}");
    assert!(asked.contains("hours") && !asked.contains("Always allow"), "{asked}");
    // Going back to what's asked answers nothing.
    click(&mut rt, "ask-more");
    assert_eq!(rt.state.overlay, Some(crate::state::Overlay::Answers(At::Chat(1))));
    press(&mut rt, Key::Escape, Mods::default());
    rt.update(|_, tx| assert_eq!(tx.focused(), Some("ask-more")));
    assert!(rt.state.threads[0].has_pending_approval());
    click(&mut rt, "ask-more");
    rt.settle_all();
    click(&mut rt, "answer-allow_always");
    assert!(rt.state.overlay.is_none() && !rt.state.threads[0].has_pending_approval());
    // A menu goes with the request it answers.
    let mut rt = ask();
    click(&mut rt, "ask-more");
    rt.update(|s, tx| {
        s.threads[0].items.pop();
        tick(s, 1.0, tx);
    });
    assert!(rt.state.overlay.is_none());
}

#[test]
fn a_permission_with_no_work_to_go_back_to_folds_behind_the_box() {
    let mut rt = window(scenes::command, (1240.0, 780.0));
    let foot = {
        let r = rect_of(&rt, "composer-shelf-plate");
        r[1] + r[3]
    };
    let surface = rect_of(&rt, "composer-surface");
    rt.frame(1.0 / 60.0);
    rt.update(|s, tx| {
        s.threads[0].items.pop();
        tick(s, 1.0, tx);
    });
    let tall: Vec<f32> = (0..40)
        .map(|_| {
            rt.frame(1.0 / 60.0);
            let r = rect_of(&rt, "composer-shelf-plate");
            assert!((r[1] + r[3] - foot).abs() < 0.6 && rect_of(&rt, "composer-surface") == surface, "{r:?}");
            r[3]
        })
        .collect();
    assert!(tall.is_sorted_by(|a, b| a >= b) && tall[0] > 60.0 && tall[39] < 1.0, "{tall:?}");
}

/// A chat whose agent asks which queue to use, in a chat of its own.
fn agent_asks() -> Runtime<Molly> {
    window(crate::pages::trail_scenes::team_question, (1240.0, 780.0))
}

fn agent_state(rt: &Runtime<Molly>) -> Option<FormState> {
    rt.state.threads.iter().find(|t| t.id == 2)?.items.iter().find_map(|i| match i {
        Item::Form { state, .. } => Some(*state),
        _ => None,
    })
}

#[test]
fn an_agents_question_is_answered_from_the_chat_that_started_it() {
    let mut rt = agent_asks();
    assert!(texts_in(&rt, "ask").join("\n").contains("Test the yearly switch"), "it says who asks");
    assert!(rt.find("progress-line-1").is_none());
    click(&mut rt, "ask-q-0-1");
    assert_eq!(rt.state.active_thread, Some(1));
    assert_eq!(
        rt.state.pending_focus,
        Some(crate::browser::COMPOSER_KEY),
        "the keyboard goes back to the box it was on"
    );
    assert!(agent_state(&rt).is_some_and(|s| s != FormState::Pending));
    let answered = rt.state.threads[1]
        .items
        .iter()
        .any(|i| matches!(i, Item::Form { answers, .. } if answers.iter().any(|(_, a)| a == "SQS")));
    assert!(answered);
}

#[test]
fn nothing_typed_answers_another_chats_question() {
    let mut rt = agent_asks();
    write(&mut rt, "2");
    assert!(!takes(&rt.state, 1, "2") && placeholder(&rt.state, 1).is_none() && reached(&rt.state).is_none());
    assert!(!rt.state.answer_typed(1, "2"));
    assert_eq!(agent_state(&rt), Some(FormState::Pending));
}

#[test]
fn a_chats_own_question_goes_before_its_agents() {
    let mut rt = agent_asks();
    assert!(crate::tests::rect_of(&rt, "ask-from-2")[3] >= 24.0, "a big enough place to press");
    rt.state.threads[0].items.push(scenes::form("q1", vec![scenes::queue(0)]));
    rt.frame(0.0);
    assert!(rt.find("ask-q1-0-0").is_some() && rt.find("ask-q-0-0").is_none() && rt.find("ask-from-2").is_none());
}

#[test]
fn an_agent_that_asks_later_waits_its_turn() {
    let mut rt = agent_asks();
    rt.update(|s, tx| {
        tick(s, 1.0, tx);
    });
    // An older chat of the same team starts to ask. What's under the pointer stays.
    let mut first = crate::pages::trail_scenes::chat("Check the phone layout", "claude");
    first.id = 0;
    first.delegated_from = Some(1);
    first.status = ThreadStatus::Waiting;
    first.items.push(scenes::form("early", vec![scenes::queue(0)]));
    rt.state.threads.insert(1, first);
    rt.update(|s, tx| {
        tick(s, 2.0, tx);
    });
    rt.frame(0.0);
    assert!(rt.find("ask-q-0-0").is_some() && rt.find("ask-early-0-0").is_none());
}

#[test]
fn a_question_for_words_or_several_answers_is_asked_in_its_own_chat() {
    let mut rt = agent_asks();
    if let Some(Item::Form { fields, .. }) = rt.state.threads[1].items.last_mut() {
        fields[0].kind = FieldKind::Text { format: None, min_len: None, max_len: None };
    }
    rt.frame(0.0);
    rt.settle_all();
    assert!(rt.find("ask").is_none());
    click(&mut rt, "progress-answer-1");
    assert_eq!(rt.state.active_thread, Some(2));
}

/// Two requests one after the other, answered without the mouse, as `main.rs` runs it.
#[test]
fn the_keyboard_goes_back_to_the_box_after_each_answer() {
    let mut rt = window(scenes::command, (1240.0, 780.0));
    rt.update(|s, _| s.agents.scene_turn(1, "claude"));
    rt.update(|_, tx| tx.focus(crate::browser::COMPOSER_KEY, true));
    let second = match rt.state.threads[0].items.last().cloned() {
        Some(Item::Approval { tool, summary, detail, options, diffs, .. }) => Item::Approval {
            request_id: "r2".into(),
            tool,
            summary,
            detail,
            options,
            diffs,
            state: ApprovalState::Pending,
            choice: None,
        },
        _ => panic!("the scene asks"),
    };
    for after in [Some(second), None] {
        let request = match rt.state.threads[0].items.last() {
            Some(Item::Approval { request_id, .. }) => request_id.clone(),
            _ => panic!("it asks"),
        };
        let on_it = |rt: &mut Runtime<Molly>| {
            let mut on = false;
            rt.update(|_, tx| on = tx.focused().is_some_and(|k| k.starts_with(&format!("approval-{request}-"))));
            on
        };
        for _ in 0..3 {
            if on_it(&mut rt) {
                break;
            }
            press(&mut rt, Key::Tab, Mods { shift: true, ..Mods::default() });
        }
        assert!(on_it(&mut rt), "{request} is a step or two back from the box");
        press(&mut rt, Key::Enter, Mods::default());
        // Asked for: Rune only sometimes finds the box by itself after the button has gone.
        assert_eq!(rt.state.pending_focus, Some(crate::browser::COMPOSER_KEY));
        rt.poll = Some(crate::poll);
        rt.frame(1.0 / 60.0);
        assert!(!rt.state.threads[0].has_pending_approval(), "{request}");
        if let Some(next) = after {
            rt.update(|s, _| {
                s.threads[0].items.push(next);
                s.threads[0].status = ThreadStatus::Waiting;
            });
        }
        for _ in 0..60 {
            rt.frame(1.0 / 60.0);
        }
        rt.poll = None;
        rt.update(|_, tx| assert!(tx.focus_within(crate::browser::COMPOSER_KEY), "{:?}", tx.focused()));
    }
    press(&mut rt, Key::Text("hey".into()), Mods::default());
    assert_eq!(rt.state.composer.text, "hey");
}

#[test]
fn an_answer_makes_way_sooner_once_the_agent_goes_on() {
    let leaves = |goes_on: bool| {
        let mut rt = window(scenes::command, (1240.0, 780.0));
        rt.update(|s, tx| {
            s.permit(1, "r1", "allow");
            assert!(!tick(s, 1.0, tx));
            if goes_on {
                s.threads[0].items.push(Item::Assistant { text: "Added.".into() });
            }
        });
        let mut at = 1.0;
        rt.update(|s, tx| {
            while !tick(s, at, tx) {
                at += 0.05;
            }
        });
        at - 1.0
    };
    assert!((0.15..0.3).contains(&leaves(true)), "{}", leaves(true));
    assert!((0.4..0.5).contains(&leaves(false)), "{}", leaves(false));
}

#[test]
fn a_long_request_says_what_it_touches_first_and_keeps_its_answers_in_sight() {
    for size in [(560.0, 480.0), (1240.0, 780.0)] {
        for (scene, last) in [
            (scenes::long_change as fn(&mut Molly), "tests/ingest.rs"),
            (scenes::long_file, "src/ingest.rs"),
            (scenes::long_command, "docker"),
        ] {
            let mut rt = window(scene, size);
            let sight = |rt: &Runtime<Molly>| {
                let (box_, yes) = (rect_of(rt, "composer-surface"), rect_of(rt, "approval-r1-allow"));
                assert!(yes[1] > 0.0 && yes[1] + yes[3] <= box_[1] + 0.5, "{size:?}: {yes:?} over {box_:?}");
            };
            sight(&rt);
            assert!(texts_in(&rt, "ask").join("\n").contains(last), "{size:?}");
            if rt.find("ask-file-1/r1-1").is_none() {
                continue;
            }
            // Every file and its size, before any of their lines.
            let asked = texts_in(&rt, "ask").join("\n");
            assert!(
                asked.contains("Edit 3 files?") && ["+120", "+60", "+20"].iter().all(|n| asked.contains(n)),
                "{asked}"
            );
            assert!(!rt.elements().iter().any(|e| e.text.as_deref().is_some_and(|t| t.contains("step_1("))));
            click(&mut rt, "ask-file-1/r1-1");
            rt.settle_all();
            // The lines are cut where they stop fitting, so they're looked for in the window.
            let lines = |rt: &Runtime<Molly>| {
                rt.elements().iter().any(|e| !e.exiting && e.text.as_deref().is_some_and(|t| t.contains("step_1(")))
            };
            assert!(lines(&rt));
            sight(&rt);
            click(&mut rt, "ask-file-1/r1-1");
            rt.settle_all();
            assert!(!lines(&rt));
        }
    }
}

#[test]
fn a_new_file_is_asked_for_and_answered_in_its_own_words() {
    let mut rt = window(scenes::new_file, (1240.0, 780.0));
    let asked = texts_in(&rt, "ask").join("\n");
    assert!(["Create src/queue.rs?", "Create file", "Don't create"].iter().all(|w| asked.contains(w)), "{asked}");
    click(&mut rt, "approval-r1-allow");
    delivered(&mut rt);
    assert!(texts_in(&rt, "ask").join("\n").contains("Creating"));
}

/// The scene with its question still to come, run as `main.rs` runs it.
fn before_it_asks(scene: fn(&mut Molly)) -> (Runtime<Molly>, Item) {
    let mut rt = window(scene, (1240.0, 780.0));
    rt.poll = Some(crate::poll);
    let asked = rt.state.threads[0].items.pop().unwrap();
    rt.update(|s, _| {
        s.agents.scene_turn(1, "claude");
        s.threads[0].status = ThreadStatus::Working;
    });
    wait(&mut rt, 1.0);
    rt.update(|_, tx| tx.focus(crate::browser::COMPOSER_KEY, true));
    (rt, asked)
}

fn wait(rt: &mut Runtime<Molly>, secs: f32) {
    for _ in 0..(secs * 60.0) as usize {
        rt.frame(1.0 / 60.0);
    }
}

fn arrives(rt: &mut Runtime<Molly>, asked: Item) {
    rt.update(|s, _| {
        s.threads[0].items.push(asked);
        s.threads[0].status = ThreadStatus::Waiting;
    });
    rt.frame(1.0 / 60.0);
}

#[test]
fn what_was_being_written_as_a_question_arrives_stays_a_message() {
    for typed in ["2", "Also fix the footer"] {
        let (mut rt, asked) = before_it_asks(scenes::one);
        press(&mut rt, Key::Text(typed.into()), Mods::default());
        let at = rect_of(&rt, "composer-surface");
        arrives(&mut rt, asked);
        // The box stays under the hands, with the keyboard, as the question grows over it.
        for _ in 0..40 {
            assert_eq!(rect_of(&rt, "composer-surface"), at);
            rt.frame(1.0 / 60.0);
        }
        press(&mut rt, Key::Text(" too".into()), Mods::default());
        assert_eq!(rt.state.composer.text, format!("{typed} too"));
        rt.update(|s, _| {
            s.composer.clear();
            s.composer.insert(typed);
        });
        rt.frame(1.0 / 60.0);
        press(&mut rt, Key::Enter, Mods::default());
        assert!(rt.state.threads[0].has_pending_approval(), "{typed} isn't an answer");
        assert!(rt.state.composer.text.is_empty(), "it went as a message");
        // What's begun now is about the question.
        wait(&mut rt, 0.5);
        press(&mut rt, Key::Text("2".into()), Mods::default());
        press(&mut rt, Key::Enter, Mods::default());
        assert!(!rt.state.threads[0].has_pending_approval());
    }
}

#[test]
fn words_begun_for_one_question_never_answer_the_next() {
    let (mut rt, asked) = before_it_asks(scenes::first_of_three);
    arrives(&mut rt, asked);
    wait(&mut rt, 0.5);
    press(&mut rt, Key::Text("Redis".into()), Mods::default());
    assert!(takes(&rt.state, 1, "Redis"));
    click(&mut rt, "ask-q1-0-1");
    wait(&mut rt, 0.5);
    assert!(texts_in(&rt, "ask").join("\n").contains("2 of 3") && !takes(&rt.state, 1, "Redis"));
    assert_eq!(rt.state.composer.text, "Redis");
}

#[test]
fn a_press_meant_for_what_was_there_before_answers_nothing() {
    // A double click answers the first question only.
    let (mut rt, asked) = before_it_asks(scenes::first_of_three);
    arrives(&mut rt, asked);
    wait(&mut rt, 0.5);
    click(&mut rt, "ask-q1-0-1");
    rt.frame(1.0 / 60.0);
    click(&mut rt, "ask-q1-1-1");
    assert_eq!((draft(&rt, "0").is_some(), draft(&rt, "1")), (true, None));
    wait(&mut rt, 0.5);
    click(&mut rt, "ask-q1-1-1");
    assert!(draft(&rt, "1").is_some());
    // Nor does a press as a permission slides in under the pointer.
    let (mut rt, asked) = before_it_asks(scenes::command);
    arrives(&mut rt, asked);
    click(&mut rt, "approval-r1-allow");
    assert!(rt.state.threads[0].has_pending_approval());
    wait(&mut rt, 0.5);
    click(&mut rt, "approval-r1-allow");
    assert!(!rt.state.threads[0].has_pending_approval());
}

/// Two presses on one spot, as a hurried hand makes them.
fn double_click(rt: &mut Runtime<Molly>, key: &str, (held, between): (f32, f32)) {
    let [x, y, w, h] = rect_of(rt, key);
    let (x, y) = (x + w / 2.0, y + h / 2.0);
    for after in [between, 0.0] {
        rt.pointer_down(x, y);
        wait(rt, held);
        rt.pointer_up(x, y);
        rt.frame(0.0);
        wait(rt, after);
    }
}

#[test]
fn a_double_click_answers_one_question_and_picks_nothing_from_the_menu_it_opens() {
    // A tap on a touchpad can go down and up at once.
    for between in [(0.05, 0.05), (0.05, 0.15), (0.05, 0.25), (0.05, 0.33), (0.0, 0.1), (0.0, 0.25), (0.0, 0.35)] {
        let (mut rt, asked) = before_it_asks(scenes::long_file);
        let mut next = asked.clone();
        if let Item::Approval { request_id, .. } = &mut next {
            *request_id = "r2".into();
        }
        arrives(&mut rt, asked);
        // The next question waits already, so it comes as soon as the first makes way.
        rt.update(|s, _| s.threads[0].items.push(next));
        wait(&mut rt, 1.0);
        let open = |rt: &Runtime<Molly>| {
            rt.state.threads[0]
                .items
                .iter()
                .filter(|i| matches!(i, Item::Approval { state: ApprovalState::Pending, .. }))
                .count()
        };
        assert_eq!(open(&rt), 2);
        double_click(&mut rt, "ask-more", between);
        assert_eq!(rt.state.overlay, None, "{between:?}: its menu opens and closes again");
        assert_eq!(open(&rt), 2, "{between:?}: opening the menu answers nothing");
        wait(&mut rt, 1.0);
        click(&mut rt, "ask-more");
        assert!(matches!(rt.state.overlay, Some(crate::state::Overlay::Answers(_))));
        wait(&mut rt, 1.0);
        double_click(&mut rt, "answer-always", between);
        wait(&mut rt, 1.0);
        assert_eq!(open(&rt), 1, "{between:?}: from the menu, one of the two");
        double_click(&mut rt, "approval-r2-allow", between);
        assert_eq!(open(&rt), 0);

        let (mut rt, asked) = before_it_asks(scenes::long_file);
        let mut next = asked.clone();
        if let Item::Approval { request_id, .. } = &mut next {
            *request_id = "r2".into();
        }
        arrives(&mut rt, asked);
        rt.update(|s, _| s.threads[0].items.push(next));
        wait(&mut rt, 1.0);
        double_click(&mut rt, "approval-r1-allow", between);
        wait(&mut rt, 1.0);
        assert_eq!(open(&rt), 1, "{between:?}: from the box, one of the two");
    }
}

#[test]
fn the_keyboard_comes_to_the_smallest_permission_first_and_a_hurried_return_never_picks_a_lasting_one() {
    let shift = Mods { shift: true, ..Mods::default() };
    let on = |rt: &mut Runtime<Molly>| {
        let mut on = None;
        rt.update(|_, tx| on = tx.focused().map(str::to_owned));
        on.unwrap_or_default()
    };
    let (mut rt, asked) = before_it_asks(scenes::long_file);
    rt.on_key = Some(crate::shell::on_key);
    arrives(&mut rt, asked);
    wait(&mut rt, 1.0);
    rt.update(|_, tx| tx.focus(crate::browser::COMPOSER_KEY, true));
    rt.frame(0.0);
    press(&mut rt, Key::Tab, shift);
    assert_eq!(on(&mut rt), "approval-r1-allow");
    press(&mut rt, Key::Tab, shift);
    assert_eq!(on(&mut rt), "ask-more");
    // It still stands to the right of the button it's on, and neither covers the other.
    let (main, arrow) = (rect_of(&rt, "approval-r1-allow"), rect_of(&rt, "ask-more"));
    assert_eq!((arrow[0], arrow[1], arrow[3]), (main[0] + main[2] + 1.0, main[1], main[3]));
    for between in [0.0, 0.1, 0.25, 0.4] {
        press(&mut rt, Key::Enter, Mods::default());
        wait(&mut rt, between);
        assert!(matches!(rt.state.overlay, Some(crate::state::Overlay::Answers(_))), "{between}");
        press(&mut rt, Key::Enter, Mods::default());
        // Held down, it goes on saying the same.
        for _ in 0..40 {
            rt.repeat_key(KeyEvent { key: Key::Enter, mods: Mods::default() });
            rt.frame(1.0 / 60.0);
        }
        assert!(rt.state.threads[0].has_pending_approval(), "{between}: a second Return allows nothing");
        press(&mut rt, Key::Escape, Mods::default());
        wait(&mut rt, 1.0);
        assert_eq!(on(&mut rt), "ask-more");
    }
    press(&mut rt, Key::Enter, Mods::default());
    wait(&mut rt, 0.7);
    assert_eq!(on(&mut rt), "answer-always");
    // The ring around it is whole.
    let ([x, y, w, h], [a, b, c, d]) = (rect_of(&rt, "answers-menu-scroll"), rect_of(&rt, "answer-always"));
    assert!(a - 2.0 >= x && b - 2.0 >= y && a + c + 2.0 <= x + w && b + d + 2.0 <= y + h);
    press(&mut rt, Key::Enter, Mods::default());
    assert!(!rt.state.threads[0].has_pending_approval(), "once it's been seen, it's an answer like any other");
}

#[test]
fn a_second_click_on_open_chat_does_not_answer_what_it_opened() {
    let (mut rt, asked) = before_it_asks(scenes::command);
    arrives(&mut rt, asked);
    wait(&mut rt, 0.5);
    // It asked long ago, and was only now opened from another chat.
    rt.update(|s, _| {
        s.threads.push(crate::thread::Thread::new(2, "Other".into(), None));
        s.active_thread = Some(2);
    });
    wait(&mut rt, 0.5);
    rt.update(|s, _| s.open_chat(1));
    rt.frame(1.0 / 60.0);
    click(&mut rt, "approval-r1-allow");
    assert!(rt.state.threads[0].has_pending_approval());
    wait(&mut rt, 0.5);
    click(&mut rt, "approval-r1-allow");
    assert!(!rt.state.threads[0].has_pending_approval());
}

#[test]
fn an_answer_leaving_makes_whatever_takes_its_place_new() {
    let (mut rt, asked) = before_it_asks(scenes::command);
    let theirs = asked.clone();
    rt.update(|s, _| {
        // The chat on screen started another, whose question can stand in its box.
        let mut helper = crate::thread::Thread::new(2, "Helper".into(), None);
        (helper.status, helper.delegated_from) = (ThreadStatus::Waiting, Some(1));
        helper.items.push(theirs);
        s.threads.push(helper);
    });
    arrives(&mut rt, asked);
    wait(&mut rt, 0.5);
    assert!(!rt.state.too_soon(2, "r1"));
    click(&mut rt, "approval-r1-allow");
    let mut held = false;
    for _ in 0..40 {
        rt.frame(1.0 / 60.0);
        held |= rt.state.too_soon(2, "r1");
    }
    assert!(held);
    wait(&mut rt, 0.5);
    assert!(!rt.state.too_soon(2, "r1"));
    // Coming back to the chat that started it puts it in sight again.
    rt.update(|s, _| s.open_chat(2));
    wait(&mut rt, 0.5);
    rt.update(|s, _| {
        s.threads.push(crate::thread::Thread::new(3, "Other".into(), None));
        s.open_chat(3);
    });
    wait(&mut rt, 0.5);
    rt.update(|s, _| s.open_chat(1));
    rt.frame(1.0 / 60.0);
    assert!(rt.state.too_soon(2, "r1"));
}

#[test]
fn a_chat_that_asks_to_use_molly_waits_like_any_other() {
    let (mut rt, _) = before_it_asks(scenes::command);
    // Its agent never says that it waits, since Molly asks for itself.
    rt.update(|s, _| crate::browser_agent::ask_once(&mut s.threads, 1));
    wait(&mut rt, 0.1);
    assert_eq!(rt.state.threads[0].status, ThreadStatus::Waiting, "no \"Working\" while it waits");
    click(&mut rt, "approval-browser-1-deny");
    assert!(rt.state.threads[0].has_pending_approval(), "it has only just come");
    wait(&mut rt, 0.5);
    click(&mut rt, "approval-browser-1-deny");
    assert_eq!(rt.state.threads[0].status, ThreadStatus::Working);
}

#[test]
fn a_new_file_is_asked_about_by_its_words_alone() {
    let mut rt = window(scenes::new_file, (1240.0, 780.0));
    rt.frame(0.0);
    let shown = texts_in(&rt, "ask").join("\n");
    assert!(shown.contains("Create src/queue.rs?") && shown.contains("step_4(queue"), "{shown}");
    assert!(!shown.lines().any(|l| l.trim() == "+"), "every line of it is added: {shown}");
}

#[test]
fn answers_stand_under_each_other_where_their_words_would_break() {
    let answers = |rt: &Runtime<Molly>| [rect_of(rt, "approval-r1-deny"), rect_of(rt, "approval-r1-allow")];
    let [no, yes] = answers(&window(scenes::new_file, (1240.0, 780.0)));
    assert!(no[1] == yes[1] && no[3] == 28.0 && yes[3] == 28.0, "side by side: {no:?} {yes:?}");
    let rt = window(scenes::new_file_beside, (800.0, 560.0));
    let [no, yes] = answers(&rt);
    assert!(no[3] == 28.0 && yes[3] == 28.0, "each on one line: {no:?} {yes:?}");
    assert_eq!(yes[1], no[1] + 28.0 + theme::GUTTER);
    let arrow = rect_of(&rt, "ask-more");
    assert_eq!((no[0], no[0] + no[2]), (yes[0], arrow[0] + arrow[2]), "as wide as each other");
}
