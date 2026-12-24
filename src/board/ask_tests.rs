use rune::Runtime;

use super::super::input::tests::{settle, ui, with};
use super::super::model::{Author, View};
use super::*;
use crate::browser_agent::Call;
use crate::thread::{ApprovalOption, OptionKind};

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
fn rest(rt: &mut Runtime<Molly>) {
    for _ in 0..4 {
        rt.frame(1.0);
        settle(rt);
    }
}
fn click(rt: &mut Runtime<Molly>, key: &str) {
    rest(rt);
    let (x, y) = rt.find(key).unwrap_or_else(|| panic!("{key} is drawn"));
    rt.pointer_down(x, y);
    rt.pointer_up(x, y);
    settle(rt);
}
fn look(rt: &mut Runtime<Molly>, x: f32, y: f32) {
    rt.update(|s, tx| s.boards.get_mut(&Some(1)).unwrap().look(View { scale: 1.0, x, y }, tx));
    rest(rt);
}
fn ids(rt: &Runtime<Molly>) -> Vec<CardId> {
    rt.state.board(Some(1)).unwrap().cards.iter().map(|c| c.id).collect()
}
/// Whether the thing itself, or only what's written on it, is drawn as something that goes.
fn faint(rt: &Runtime<Molly>, id: CardId) -> [bool; 2] {
    let card = super::super::view::card_key(id);
    let at = |key: &str| {
        rt.elements()
            .into_iter()
            .find(|e| e.key.as_deref() == Some(key) && !e.exiting)
            .unwrap_or_else(|| panic!("{key} is drawn"))
    };
    let (place, within) = (at(&format!("board-place-{id}")).opacity, at(&card).path);
    let words = rt
        .elements()
        .into_iter()
        .filter(|e| e.path.starts_with(&within) && e.path != within && !e.exiting)
        .any(|e| e.opacity == cards::FAINT);
    [place == cards::FAINT, words && place == 1.0]
}
/// All that the question beside something says.
fn said(rt: &Runtime<Molly>) -> Vec<String> {
    let ask =
        rt.elements().into_iter().find(|e| e.key.as_deref() == Some("board-ask") && !e.exiting).expect("it asks").path;
    rt.elements().into_iter().filter(|e| e.path.starts_with(&ask)).filter_map(|e| e.text).collect()
}
fn waiting(rt: &Runtime<Molly>) -> bool {
    pending(&rt.state.threads[0]).is_some()
}

/// Four of the person's notes, in a column, and one beside them.
fn notes() -> Runtime<Molly> {
    let at = [[0.0, 0.0], [0.0, 80.0], [0.0, 160.0], [0.0, 240.0], [-600.0, 0.0]];
    with(at.into_iter().map(|[x, y]| (Kind::note("Mine"), [x, y, 240.0, 44.0])).collect())
}

/// The agent wants two of them gone.
fn wants(rt: &mut Runtime<Molly>, ids: [CardId; 2]) {
    rt.update(move |s, _| {
        s.agent_board_edit(
            Call::new(1, "board_edit", serde_json::json!({ "edits": [{ "do": "remove", "ids": ids }] })).0,
            None,
        )
    });
    rest(rt);
}

fn asks(rt: &mut Runtime<Molly>, tool: &str, summary: &str, options: &[(&str, OptionKind, Option<&str>)]) {
    let options = options
        .iter()
        .map(|&(id, kind, rule)| ApprovalOption { rule: rule.map(str::to_owned), ..ApprovalOption::new(id, "", kind) })
        .collect();
    let (tool, summary) = (tool.to_owned(), summary.to_owned());
    rt.update(move |s, _| {
        s.threads[0].push(Item::Approval {
            request_id: "one".into(),
            tool,
            summary,
            detail: String::new(),
            state: ApprovalState::Pending,
            options,
            diffs: Vec::new(),
            choice: None,
        })
    });
    rest(rt);
}

#[test]
fn what_an_agent_would_delete_is_faint_and_answered_beside_it() {
    let mut rt = notes();
    wants(&mut rt, [1, 2]);
    let ask = rect(&rt, "board-ask");
    assert_eq!([1, 2, 3].map(|id| faint(&rt, id)), [[true, false], [true, false], [false, false]]);
    for id in 1..=5 {
        assert!(!model::overlaps(ask, rect(&rt, &super::super::view::card_key(id))), "it covers none of them");
    }
    assert!(
        !shows(&rt, "board-reply-answer") && !shows(&rt, "board-reply"),
        "it isn't asked a second time over the chat box"
    );
    assert_eq!(ids(&rt), [1, 2, 3, 4, 5], "nothing goes before the answer");
    click(&mut rt, "board-answer-allow");
    assert_eq!(ids(&rt), [3, 4, 5]);
    assert!(!waiting(&rt) && !shows(&rt, "board-ask"), "and the chat has its answer too");

    wants(&mut rt, [3, 4]);
    click(&mut rt, "board-answer-deny");
    assert_eq!(ids(&rt), [3, 4, 5]);
    assert!(!waiting(&rt) && !shows(&rt, "board-ask"));
    rest(&mut rt);
    assert_eq!([3, 4, 5].map(|id| faint(&rt, id)), [[false; 2]; 3], "what stays is as it was");
}

#[test]
fn the_question_says_no_more_than_the_board_beside_it_shows() {
    let mut rt = notes();
    wants(&mut rt, [1, 2]);
    assert_eq!(said(&rt), ["Delete 2 of your notes?", "Keep them", "Delete them"]);
    let heard = |rt: &Runtime<Molly>| rt.accessibility_json().to_string().contains(r#""description":"“Mine”\n“Mine”""#);
    assert!(heard(&rt), "a screen reader still hears which ones");
    // One of them is out of sight, or all of them too small to read: it says what they are.
    let (at, top) = (ui(&rt).view(), ui(&rt).seen()[1]);
    for (to, short) in
        [(View { y: at.y + 20.0 - top, ..at }, false), (at, true), (View { scale: 0.3, ..at }, false), (at, true)]
    {
        rt.update(move |s, tx| s.boards.get_mut(&Some(1)).unwrap().look(to, tx));
        rest(&mut rt);
        assert!(
            ui(&rt).ask.get() && said(&rt).iter().any(|line| line.contains("Mine")) != short,
            "{to:?}: {:?}",
            said(&rt)
        );
    }
}

#[test]
fn a_note_an_agent_would_rewrite_keeps_its_paper_and_the_question_says_what_it_becomes() {
    let mut rt = notes();
    let edits =
        serde_json::json!({ "edits": [{ "do": "set", "id": 1, "text": "Theirs" }, { "do": "remove", "ids": [2] }] });
    rt.update(move |s, _| s.agent_board_edit(Call::new(1, "board_edit", edits).0, None));
    rest(&mut rt);
    assert_eq!([1, 2, 3].map(|id| faint(&rt, id)), [[false, true], [true, false], [false, false]]);
    assert_eq!(
        said(&rt),
        ["Delete your note and rewrite another?", "Its new words: “Theirs”", "Keep them", "Change them"]
    );
}

#[test]
fn an_answer_in_the_chat_takes_it_off_the_board() {
    let mut rt = notes();
    wants(&mut rt, [1, 2]);
    let Some(Item::Approval { request_id, .. }) = pending(&rt.state.threads[0]).cloned() else { panic!("it asks") };
    rt.update(move |s, _| s.answer_approval(1, &request_id, "deny"));
    rest(&mut rt);
    assert!(!shows(&rt, "board-ask") && !shows(&rt, "board-reply-answer"));
}

#[test]
fn it_goes_along_as_the_page_pans_and_to_the_chat_box_when_its_notes_are_out_of_sight() {
    let mut rt = notes();
    wants(&mut rt, [1, 2]);
    let was = rect(&rt, "board-ask");
    let (x, y) = rt.find(super::super::input::CANVAS).unwrap();
    let built = rt.stats.rebuilds;
    rt.wheel_xy(x, y + 100.0, 0.0, 16.0);
    rt.frame(0.0);
    assert_eq!(rt.stats.rebuilds, built);
    let now = rt.find("board-ask").unwrap();
    assert!((now.1 - (was[1] + was[3] / 2.0) - 16.0).abs() < 1.0, "{now:?} after {was:?}");
    look(&mut rt, 4_000.0, 0.0);
    let (ask, composer) = (rect(&rt, "board-ask"), rect(&rt, "composer"));
    assert!(ask[1] + ask[3] <= composer[1] + 1.0 && ask[0] >= composer[0], "{ask:?} {composer:?}");
    assert!(!ui(&rt).ask.get());
    click(&mut rt, "board-answer-allow");
    assert_eq!(ids(&rt), [3, 4, 5]);
}

#[test]
fn someone_who_asked_is_taken_to_what_it_is_about() {
    let mut rt = notes();
    look(&mut rt, 4_000.0, 0.0);
    rt.update(|s, _| {
        s.threads[0].push(Item::User {
            text: "Clear out the first two".into(),
            attachments: Vec::new(),
            context: Vec::new(),
            checkpoint: None,
        })
    });
    rest(&mut rt);
    wants(&mut rt, [1, 2]);
    assert!(ui(&rt).ask.get(), "beside them, not on the chat box");
    assert!(faint(&rt, 1)[0] && model::overlaps(ui(&rt).seen(), [0.0, 0.0, 240.0, 124.0]));
}

#[test]
fn it_stays_on_the_page_whatever_its_size() {
    for size in [(1240.0, 780.0), (840.0, 600.0), (680.0, 420.0), (1600.0, 1000.0)] {
        let mut rt = notes();
        rt.set_viewport(size, 1.0);
        rest(&mut rt);
        wants(&mut rt, [1, 2]);
        for (x, y) in [(0.0, 0.0), (300.0, 200.0), (-300.0, -200.0), (500.0, 0.0)] {
            look(&mut rt, x, y);
            let (page, ask) = (rect(&rt, super::super::input::CANVAS), rect(&rt, "board-ask"));
            let foot = rect(&rt, "composer")[1];
            assert!(
                ask[0] >= page[0]
                    && ask[0] + ask[2] <= page[0] + page[2]
                    && ask[1] >= page[1]
                    && ask[1] + ask[3] <= foot + 1.0,
                "{size:?} {x} {y}: {ask:?} in {page:?} over {foot}"
            );
            assert!(!ui(&rt).ask.get() || !model::overlaps(ask, rect(&rt, "chat-header")), "{size:?} {x} {y}");
        }
    }
}

#[test]
fn it_steps_aside_while_something_is_moved() {
    let mut rt = notes();
    wants(&mut rt, [1, 2]);
    let box_ = rect(&rt, "composer");
    let (x, y) = rt.find("board-place-1").unwrap();
    rt.pointer_down(x, y);
    rt.pointer_move(x + 40.0, y + 60.0);
    rt.frame(1.0);
    assert!(!shows(&rt, "board-ask"), "nor on the chat box, which stays as it is");
    assert_eq!(rect(&rt, "composer"), box_);
    assert!(faint(&rt, 1)[0], "what it would delete is still told apart");
    rt.pointer_up(x + 40.0, y + 60.0);
    rest(&mut rt);
    assert!(shows(&rt, "board-ask") && ui(&rt).ask.get());
}

#[test]
fn a_lasting_answer_says_what_it_covers_and_is_nobodys_default() {
    let mut rt = notes();
    let long = "cargo test ".repeat(20);
    asks(
        &mut rt,
        "Bash",
        &long,
        &[
            ("allow", OptionKind::AllowOnce, None),
            ("always", OptionKind::AllowAlways, Some("commands that start with cargo test")),
            ("deny", OptionKind::RejectOnce, None),
        ],
    );
    let [no, once, more] = ["board-answer-deny", "board-answer-allow", "board-ask-more"].map(|key| rect(&rt, key));
    assert!(no[0] + no[2] <= once[0] && once[0] + once[2] <= more[0] && no[1] == once[1], "side by side");
    let says = |rt: &Runtime<Molly>| {
        rt.elements().iter().any(|e| e.text.as_deref().is_some_and(|t| t.contains("start with cargo test")))
    };
    assert!(!says(&rt));
    crate::tests::click(&mut rt, "board-ask-more");
    rest(&mut rt);
    assert!(says(&rt) && shows(&rt, "answer-always") && waiting(&rt));
    crate::tests::press(&mut rt, rune::Key::Escape, rune::Mods::default());
    // Return in the chat box writes to the chat; it never answers.
    rt.update(|_, tx| tx.focus(crate::browser::COMPOSER_KEY, true));
    crate::tests::press(&mut rt, rune::Key::Enter, rune::Mods::default());
    rest(&mut rt);
    assert!(waiting(&rt) && shows(&rt, "board-ask"));
}

#[test]
fn what_a_chat_asks_while_it_makes_a_design_stands_beside_that_design() {
    let mut rt = with(vec![
        (Kind::Design { page: None, title: String::new(), was: Vec::new() }, [-260.0, -160.0, 240.0, 320.0]),
        (Kind::note("Mine"), [0.0, 400.0, 240.0, 44.0]),
    ]);
    rt.update(|s, _| {
        s.boards.entry(Some(1)).or_default().asked.insert(1);
        s.threads[0].status = crate::thread::ThreadStatus::Working;
    });
    asks(
        &mut rt,
        "Bash",
        "npm view fonts",
        &[("allow", OptionKind::AllowOnce, None), ("deny", OptionKind::RejectOnce, None)],
    );
    let (ask, design) = (rect(&rt, "board-ask"), rect(&rt, &super::super::view::card_key(1)));
    assert!(
        ui(&rt).ask.get() && ask[0] >= design[0] + design[2] && ask[1] < design[1] + design[3],
        "{ask:?} beside {design:?}"
    );
    assert_eq!(faint(&rt, 1), [false; 2], "nothing of it goes");
    // The agent's own things are no reason to ask, and a chat that asks nothing shows nothing.
    rt.update(|s, _| {
        s.threads[0].items.clear();
        s.edit_board(Some(1), Author::Agent, "Edit", |b| {
            b.add(Kind::note("Its own"), [600.0, 0.0, 240.0, 44.0], Author::Agent)
        });
    });
    rest(&mut rt);
    assert!(!shows(&rt, "board-ask"));
}
