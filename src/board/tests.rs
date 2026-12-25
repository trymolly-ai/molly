//! The board as a whole: saving, moving between chats, and what people and agents do on it.

use std::collections::BTreeSet;
use std::path::{Path, PathBuf};

use rune::TextEdit;
use serde_json::{Value, json};

use super::agent::tests::{asked, call, cards_of, chats, edit, mine, text};
use super::cards;
use super::model::{Author, Board, CardId, Kind, View};
use crate::drafts::Draft;
use crate::state::Molly;
use crate::store::Store;
use crate::thread::{Attachment, Item, ShownKind, Thread};

const AT: [f32; 4] = [0.0, 0.0, 240.0, 40.0];

fn folder(name: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("molly-{name}-{}", uuid::Uuid::now_v7()));
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

/// A picture Molly keeps, as if just pasted.
fn pasted() -> (PathBuf, Attachment) {
    let dir = crate::agent::pasted_dir().unwrap();
    std::fs::create_dir_all(&dir).unwrap();
    let path = dir.join(format!("pasted-{}.png", uuid::Uuid::now_v7()));
    std::fs::write(&path, b"fixture").unwrap();
    crate::attachment_image::record_copy(&path);
    let file = Attachment { path: path.to_string_lossy().into_owned(), name: "Pasted.png".into(), image: None };
    (path, file)
}

fn words(s: &Molly, id: CardId) -> &str {
    match s.board(Some(1)).and_then(|b| b.get(id)).map(|c| &c.kind) {
        Some(Kind::Note { text, .. }) => text,
        other => panic!("no note {id}: {other:?}"),
    }
}

/// Everything saved and opened again, as the next launch finds it.
fn reopened(root: &Path, s: &Molly) -> Molly {
    let (mut store, _) = Store::open_at(root.to_path_buf());
    store.sync(s);
    assert!(store.saved());
    drop(store);
    opened(root)
}

fn opened(root: &Path) -> Molly {
    let (store, loaded) = Store::open_at(root.to_path_buf());
    assert_eq!(store.alert(), None);
    let mut s = crate::tests::hermetic();
    s.apply_workspace(loaded);
    s
}

fn write_in(s: &mut Molly, id: CardId, said: &str) {
    let mut field = TextEdit::new(words(s, id).to_owned());
    field.set_selection(0, field.text.len());
    field.insert(said);
    field.mark_edited();
    s.boards.entry(Some(1)).or_default().editing = Some((id, field));
}

#[test]
fn boards_are_saved_with_their_chats_and_the_new_chats_with_the_workspace() {
    let root = folder("board-saved");
    let mut s = chats();
    edit(&mut s, json!([
        { "do": "group", "title": "Launch", "as": "g" }, { "do": "note", "text": "Name it\n- [ ] ask Ana", "into": "g" }, { "do": "chat", "chat": 2 },
        { "do": "widget", "widget": { "parts": [{ "part": "slider", "id": "p", "label": "Price", "max": 9 }] } },
    ])).unwrap();
    mine(
        &mut s,
        Kind::Note {
            text: "é 雪".into(),
            files: vec![Attachment { path: "/x/a.png".into(), name: "a.png".into(), image: Some("image/png".into()) }],
            context: Vec::new(),
        },
        [-900.0, 0.0, 240.0, 40.0],
    );
    mine(&mut s, Kind::File { path: "/x/plan.md".into() }, [-900.0, 600.0, 240.0, 40.0]);
    s.threads[0].board.open = true;
    s.threads[0].board.view = Some(View { scale: 0.5, x: 40.0, y: -8.0 });
    s.edit_board(None, Author::You, "Add note", |b| b.add(Kind::note("Before there's a chat"), AT, Author::You));
    let empty =
        mine(&mut s, Kind::Design { page: None, title: String::new(), was: Vec::new() }, [-900.0, 900.0, 390.0, 844.0]);
    let wish = crate::board::cards::design::wish_key(Some(1), empty);
    s.window_text.insert(wish.clone(), TextEdit::new("a tide clock"));
    let again = reopened(&root, &s);
    assert_eq!(
        again.window_text.get(&wish).map(|edit| edit.text.as_str()),
        Some("a tide clock"),
        "what a design should be waits too"
    );
    let board = |s: &Molly, id: usize| s.threads.iter().find(|t| t.id == id).unwrap().board.clone();
    assert_eq!(board(&again, 1), board(&s, 1));
    assert!(board(&again, 2).is_blank());
    assert_eq!(again.new_board, s.new_board);
    assert!(again.boards.is_empty(), "Undo and the selection are this run's");
    // An id that went is never used again, not even after a restart.
    let mut again = again;
    let last = cards_of(&again).iter().map(|c| c.id).max().unwrap();
    again.edit_board(Some(1), Author::You, "Delete", |b| b.remove(&BTreeSet::from([last])));
    let mut third = reopened(&root, &again);
    assert!(mine(&mut third, Kind::note("n"), AT) > last);
    std::fs::remove_dir_all(root).unwrap();
}

#[test]
fn a_chat_without_a_board_saves_none_and_an_older_file_opens_without_one() {
    let root = folder("board-older");
    let s = chats();
    reopened(&root, &s);
    let file = root.join("workspace.json");
    let saved: Value = serde_json::from_slice(&std::fs::read(&file).unwrap()).unwrap();
    let bare = saved["threads"]
        .as_array()
        .unwrap()
        .iter()
        .chain([&saved])
        .all(|v| v.get("board").is_none() && v.get("new_board").is_none());
    assert!(bare, "nothing to say about empty boards");
    let s = opened(&root);
    assert!(s.threads.iter().all(|t| t.board.is_blank()) && s.new_board.is_blank());
    std::fs::remove_dir_all(root).unwrap();
}

#[test]
fn a_damaged_board_costs_its_damaged_cards_and_nothing_else() {
    let root = folder("board-damaged");
    let mut s = chats();
    let ids: Vec<CardId> = ["one", "two", "three"]
        .iter()
        .enumerate()
        .map(|(n, t)| mine(&mut s, Kind::note(*t), [0.0, n as f32 * 80.0, 240.0, 40.0]))
        .collect();
    reopened(&root, &s);
    let file = root.join("workspace.json");
    let whole: Value = serde_json::from_slice(&std::fs::read(&file).unwrap()).unwrap();
    let at = whole["threads"].as_array().unwrap().iter().position(|t| t["id"] == 1).unwrap();
    for (damage, left) in [
        (json!({ "cards": [{ "id": 1, "kind": "file" }, whole["threads"][at]["board"]["cards"][1], 7, null] }), 1),
        (json!({ "cards": "none", "view": "far" }), 0),
        (json!([1, 2]), 0),
        (json!("board"), 0),
        (json!(null), 0),
    ] {
        let mut value = whole.clone();
        value["threads"][at]["board"] = damage.clone();
        value["new_board"] = damage.clone();
        std::fs::write(&file, serde_json::to_vec(&value).unwrap()).unwrap();
        let again = opened(&root);
        assert_eq!(again.threads.len(), 2, "{damage}");
        assert_eq!(cards_of(&again).len(), left, "{damage}");
        assert_eq!(again.new_board.cards.len(), left);
        if left == 1 {
            assert_eq!((cards_of(&again)[0].id, words(&again, ids[1])), (ids[1], "two"));
        }
    }
    std::fs::remove_dir_all(root).unwrap();
}

#[test]
fn the_first_message_takes_the_new_chats_board_along() {
    let mut s = chats();
    let id =
        s.edit_board(None, Author::You, "Add note", |b| b.add(Kind::note("First"), AT, Author::You)).flatten().unwrap();
    s.boards.get_mut(&None).unwrap().selected.insert(id);
    s.hand_over_new_board(1);
    assert_eq!(words(&s, id), "First");
    assert!(s.new_board.is_blank() && !s.boards.contains_key(&None));
    assert!(s.boards[&Some(1)].selected.contains(&id));
    assert_eq!(s.step_board(Some(1), false), Some("Add note"), "Undo came along");
    assert!(cards_of(&s).is_empty());
    // Nothing on it: the chat keeps its own, and a chat that isn't there takes nothing.
    mine(&mut s, Kind::note("Own"), AT);
    s.hand_over_new_board(1);
    assert_eq!(cards_of(&s).len(), 1);
    s.new_board.add(Kind::note("Waits"), AT, Author::You);
    s.hand_over_new_board(99);
    assert_eq!(s.new_board.cards.len(), 1);
}

#[test]
fn a_change_that_changes_nothing_is_no_step_and_an_unknown_board_has_none() {
    let mut s = chats();
    let id = mine(&mut s, Kind::note("a"), AT);
    s.edit_board(Some(1), Author::You, "Move", |b| b.shift(&BTreeSet::from([id]), 0.0, 0.0));
    assert_eq!(s.boards[&Some(1)].history.steps().count(), 1);
    assert_eq!(s.edit_board(Some(9), Author::You, "Move", |_| ()), None);
    assert_eq!(s.step_board(Some(9), false), None);
    assert_eq!(s.step_board(Some(1), true), None);
    assert!(!s.boards.contains_key(&Some(9)));
}

#[test]
fn undo_goes_back_through_the_agents_changes_and_the_persons_alike() {
    let mut s = chats();
    let a = mine(&mut s, Kind::note("a"), AT);
    edit(&mut s, json!([{ "do": "move", "id": a, "x": 400, "y": 0 }, { "do": "note", "text": "b", "as": "b" }]))
        .unwrap();
    s.edit_board(Some(1), Author::You, "Delete", |b| b.remove(&BTreeSet::from([2])));
    assert_eq!(s.step_board(Some(1), false), Some("Delete"));
    assert_eq!(s.step_board(Some(1), false), Some("Agent's changes"));
    assert_eq!(cards_of(&s).iter().map(|c| (c.id, c.x)).collect::<Vec<_>>(), [(a, 0.0)]);
    s.step_board(Some(1), true);
    assert_eq!(cards_of(&s).iter().map(|c| (c.id, c.x)).collect::<Vec<_>>(), [(a, 400.0), (2, cards_of(&s)[1].x)]);
    // A new change ends what could be redone.
    edit(&mut s, json!([{ "do": "note", "text": "c" }])).unwrap();
    assert_eq!(s.step_board(Some(1), true), None);
}

#[test]
fn the_agent_works_on_while_the_person_writes_and_both_are_kept() {
    let mut s = chats();
    let note = mine(&mut s, Kind::note("Draft"), AT);
    write_in(&mut s, note, "Draft, longer");
    edit(&mut s, json!([{ "do": "note", "text": "Beside" }])).unwrap();
    assert!(
        edit(&mut s, json!([{ "do": "set", "id": note, "text": "Agent's" }])).unwrap_err().contains("is writing in")
    );
    cards::finish_editing(&mut s, Some(1));
    assert_eq!((words(&s, note), words(&s, 2)), ("Draft, longer", "Beside"));
    // Undo takes back the words, then the agent's note, then the first words.
    for left in [2, 1, 0] {
        assert!(s.step_board(Some(1), false).is_some() && cards_of(&s).len() == left);
    }
}

#[test]
fn what_the_person_writes_into_the_agents_note_is_theirs() {
    let mut s = chats();
    edit(&mut s, json!([{ "do": "note", "text": "- [ ] Name it" }, { "do": "group", "title": "G" }])).unwrap();
    let by = |s: &Molly, id: CardId| s.board(Some(1)).unwrap().get(id).unwrap().by;
    let say = |s: &mut Molly, said: &str| {
        let said = said.to_owned();
        s.edit_board(Some(1), Author::You, "Edit note", |b| {
            if let Some(Kind::Note { text, .. }) = b.get_mut(1).map(|c| &mut c.kind) {
                *text = said;
            }
        });
    };
    say(&mut s, "- [x] Name it");
    s.edit_board(Some(1), Author::You, "Move", |b| b.shift(&BTreeSet::from([1, 2]), 80.0, 0.0));
    assert_eq!(by(&s, 1), Author::Agent, "a tick or a move leaves it the agent's");
    edit(&mut s, json!([{ "do": "set", "id": 1, "text": "- [x] Name it\n- [ ] Ship it" }])).unwrap();
    assert!(asked(&s).is_none());
    say(&mut s, "- [x] Name it Molly");
    assert_eq!(by(&s, 1), Author::You);
    let waits = call(&mut s, "board_edit", json!({ "edits": [{ "do": "set", "id": 1, "text": "Mine" }] }));
    assert!(waits.try_recv().is_err());
    let (request, title, detail, _) = asked(&s).unwrap();
    assert_eq!((title.as_str(), detail.as_str()), ("Rewrite your note", "Rewrite “Name it Molly”\nas “Mine”"));
    s.answer_approval(1, &request, "deny");
    assert!(text(waits).is_err());
    s.step_board(Some(1), false);
    assert_eq!(by(&s, 1), Author::Agent, "with their words gone it's the agent's again");
}

#[test]
fn a_chats_board_is_there_when_it_comes_back_from_the_archive() {
    let mut s = chats();
    let note = mine(&mut s, Kind::note("Kept"), AT);
    s.archive_chats(&[1]);
    assert!(s.threads[0].archived);
    s.restore_thread(1);
    assert_eq!(words(&s, note), "Kept");
    assert!(s.step_board(Some(1), false).is_some(), "with its Undo");
}

#[test]
fn a_boards_pictures_go_with_the_last_thing_that_has_them() {
    let mut s = chats();
    let (path, file) = pasted();
    let id = mine(&mut s, Kind::File { path: file.path.clone() }, AT);
    // The same picture in the chat box, and taken out of it again.
    s.composer_files = vec![file.clone()];
    s.remove_attachment(&file.path);
    assert!(path.exists(), "the board still shows it");
    s.edit_board(Some(1), Author::You, "Delete", |b| b.remove(&BTreeSet::from([id])));
    s.discard_unused_image(&file.path);
    assert!(path.exists(), "Undo can bring it back");
    s.step_board(Some(1), false);
    s.delete_thread(1);
    assert!(!path.exists(), "nothing has it any more");

    // Only Undo had it when its chat was deleted, or when Molly quit.
    for quit in [false, true] {
        let mut s = chats();
        let (path, file) = pasted();
        let id = mine(&mut s, Kind::Note { text: String::new(), files: vec![file], context: Vec::new() }, AT);
        s.edit_board(Some(1), Author::You, "Delete", |b| b.remove(&BTreeSet::from([id])));
        assert!(path.exists());
        if quit {
            s.forget_board_steps();
        } else {
            s.delete_thread(1);
        }
        assert!(!path.exists(), "quit: {quit}");
    }

    // Another chat's board and the new chat's keep it.
    for keep in [None, Some(2)] {
        let mut s = chats();
        let (path, file) = pasted();
        mine(&mut s, Kind::File { path: file.path.clone() }, AT);
        s.edit_board(keep, Author::You, "Paste", |b| b.add(Kind::File { path: file.path.clone() }, AT, Author::You));
        s.delete_thread(1);
        assert!(path.exists(), "{keep:?} has it");
        std::fs::remove_file(path).unwrap();
    }
}

#[test]
fn a_picture_only_a_forgotten_step_knew_goes_with_it() {
    let mut s = chats();
    let (path, file) = pasted();
    let id = mine(&mut s, Kind::File { path: file.path }, AT);
    let note = mine(&mut s, Kind::note("n"), [600.0, 0.0, 240.0, 40.0]);
    s.edit_board(Some(1), Author::You, "Delete", |b| b.remove(&BTreeSet::from([id])));
    let mut steps = 0;
    while path.exists() {
        s.edit_board(Some(1), Author::You, "Move", |b| b.shift(&BTreeSet::from([note]), 8.0, 0.0));
        steps += 1;
        assert!(steps <= super::model::UNDO_STEPS, "it's never let go");
    }
    assert!(steps >= super::model::UNDO_STEPS - 1, "gone after only {steps}");
}

#[test]
fn a_file_of_the_persons_own_is_never_deleted() {
    let root = folder("board-own");
    let own = root.join("photo.png");
    std::fs::write(&own, b"theirs").unwrap();
    let mut s = chats();
    let id = mine(&mut s, Kind::File { path: own.to_string_lossy().into_owned() }, AT);
    s.edit_board(Some(1), Author::You, "Delete", |b| b.remove(&BTreeSet::from([id])));
    s.forget_board_steps();
    s.delete_thread(1);
    assert!(own.exists());
    std::fs::remove_dir_all(root).unwrap();
}

#[test]
fn forgetting_board_history_waits_for_a_successful_save() {
    for quit in [false, true] {
        let mut s = chats();
        let root = folder("board-save");
        s.store = Some(Store::open_at(root.clone()).0);
        let (path, file) = pasted();
        let id = mine(&mut s, Kind::File { path: file.path.clone() }, AT);
        let note = mine(&mut s, Kind::note("n"), [600.0, 0.0, 240.0, 40.0]);
        s.persist_now();
        assert!(s.store.as_mut().unwrap().saved());
        let saved = std::fs::read(root.join("workspace.json")).unwrap();

        let full = [root.join("workspace.json.tmp"), root.join("pending-save/workspace.json.tmp")];
        for f in &full {
            std::fs::create_dir_all(f).unwrap();
        }
        s.edit_board(Some(1), Author::You, "Delete", |b| b.remove(&BTreeSet::from([id])));
        if quit {
            s.shutdown();
        } else {
            for _ in 0..=super::model::UNDO_STEPS {
                s.edit_board(Some(1), Author::You, "Move", |b| b.shift(&BTreeSet::from([note]), 8.0, 0.0));
            }
        }
        s.persist_now();
        assert!(!s.store.as_mut().unwrap().saved());
        s.poll_discarded_images();
        assert!(path.is_file(), "the saved board still has its picture");
        assert_eq!(std::fs::read(root.join("workspace.json")).unwrap(), saved);

        for f in &full {
            std::fs::remove_dir(f).unwrap();
        }
        assert!(s.store.as_mut().unwrap().saved());
        s.poll_discarded_images();
        assert!(!path.exists(), "the save without the card has landed");
        drop(s);
        std::fs::remove_dir_all(root).unwrap();
    }
}

#[test]
fn a_file_of_the_persons_own_in_pasted_is_never_deleted() {
    // Even a name that looks like an attachment Molly made is insufficient.
    let dir = crate::agent::pasted_dir().unwrap();
    std::fs::create_dir_all(&dir).unwrap();
    let own = dir.join(format!("pasted-{}.png", uuid::Uuid::now_v7()));
    std::fs::write(&own, b"theirs").unwrap();
    for forget in [false, true] {
        let mut s = chats();
        let id = mine(&mut s, Kind::File { path: own.to_string_lossy().into_owned() }, AT);
        if forget {
            s.edit_board(Some(1), Author::You, "Delete", |b| b.remove(&BTreeSet::from([id])));
            s.forget_board_steps();
        } else {
            s.delete_thread(1);
        }
        assert_eq!(std::fs::read(&own).unwrap(), b"theirs");
    }
    std::fs::remove_file(own).unwrap();
}

#[test]
fn a_picture_the_agent_showed_stays_for_the_board_that_has_it() {
    let Some(dir) = crate::shown::shown_dir() else { return };
    std::fs::create_dir_all(&dir).unwrap();
    let path = dir.join(format!("{}.png", uuid::Uuid::now_v7()));
    std::fs::write(&path, b"fixture").unwrap();
    let target = path.to_string_lossy().into_owned();
    let mut s = chats();
    s.threads[0].push(Item::Shown {
        what: ShownKind::Image,
        target: target.clone(),
        name: "a.png".into(),
        caption: String::new(),
        detail: String::new(),
        size: None,
    });
    s.edit_board(Some(2), Author::You, "Paste", |b| b.add(Kind::File { path: target }, AT, Author::You));
    s.delete_thread(1);
    assert!(path.exists(), "chat 2's board has it");
    s.delete_thread(2);
    assert!(!path.exists());
}

#[test]
fn a_deleted_chats_board_goes_and_a_chat_pinned_to_another_says_so() {
    let mut s = chats();
    mine(&mut s, Kind::Chat { chat: 2 }, AT);
    s.edit_board(Some(2), Author::You, "Add note", |b| b.add(Kind::note("n"), AT, Author::You));
    s.delete_thread(2);
    assert!(s.board(Some(2)).is_none() && !s.boards.contains_key(&Some(2)));
    assert!(text(call(&mut s, "board_read", json!({}))).unwrap().contains("chat 2, which was deleted"));
}

#[test]
fn a_draft_waiting_in_the_chat_box_keeps_its_pictures_when_the_board_lets_go() {
    let mut s = chats();
    let (path, file) = pasted();
    let id = mine(&mut s, Kind::File { path: file.path.clone() }, AT);
    s.drafts.insert(Some(2), Draft { attachments: vec![file], ..Default::default() });
    s.edit_board(Some(1), Author::You, "Delete", |b| b.remove(&BTreeSet::from([id])));
    s.delete_thread(1);
    assert!(path.exists());
    s.delete_thread(2);
    assert!(!path.exists());
}

#[test]
fn a_fork_starts_with_a_board_of_its_own() {
    let mut s = chats();
    s.threads[0].push(Item::User { text: "Go".into(), attachments: Vec::new(), context: Vec::new(), checkpoint: None });
    mine(&mut s, Kind::note("n"), AT);
    let before: Board = s.threads[0].board.clone();
    let fork = s.fork_thread(1, 0).unwrap();
    s.edit_board(Some(fork), Author::You, "Add note", |b| b.add(Kind::note("Only the fork's"), AT, Author::You));
    assert_eq!(s.threads.iter().find(|t: &&Thread| t.id == 1).unwrap().board, before);
}
