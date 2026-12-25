//! A chat's several drafts: moving between them, and that nothing written is ever lost.

use rune::TextEdit;

use crate::board::model::{Author, Kind, MAX_CARDS, MAX_TEXT, NOTE_W};
use crate::chat_org::{MAX_UNDO, Undo};
use crate::drafts::{Draft, MAX_DRAFTS};
use crate::state::{ChipRef, ComposerMenuKind, Molly, Overlay};
use crate::tests::hermetic;
use crate::thread::{Attachment, ContextKind, ContextRef, Thread};

/// Chat 1 open, with a second one beside it.
fn chat() -> Molly {
    let mut s = hermetic();
    s.threads.push(Thread::new(1, "One".into(), None));
    s.threads.push(Thread::new(2, "Two".into(), None));
    s.next_thread_id = 3;
    s.active_thread = Some(1);
    s.sync_draft();
    s
}

fn go(s: &mut Molly, chat: Option<usize>) {
    s.active_thread = chat;
    s.sync_draft();
}

fn write(s: &mut Molly, words: &str) {
    s.composer = TextEdit::new(words);
}

/// Words an input method shows in the box and hasn't written yet.
fn compose(s: &mut Molly, words: &str) {
    s.composer.ime(&rune::Ime::Preedit(words.into(), None, Vec::new()));
}

/// Writes each of `words` as a draft of its own, the last one left in the box.
fn drafts(s: &mut Molly, words: &[&str]) {
    for words in words {
        s.add_draft(Draft { text: (*words).into(), ..Default::default() });
    }
}

/// Every draft in order, the box's in brackets.
fn laid(s: &Molly) -> Vec<String> {
    let (before, after) = s
        .shelves
        .get(&s.draft_thread)
        .map(|shelf| (shelf.before.as_slice(), shelf.after.as_slice()))
        .unwrap_or_default();
    before
        .iter()
        .map(|d| d.text.clone())
        .chain([format!("[{}]", s.composer.text)])
        .chain(after.iter().map(|d| d.text.clone()))
        .collect()
}

fn file(path: &str) -> Attachment {
    Attachment { path: path.into(), name: path.rsplit('/').next().unwrap().into(), image: None }
}

/// A pasted picture on disk, as Molly keeps them.
fn pasted() -> (std::path::PathBuf, Attachment) {
    let dir = crate::agent::pasted_dir().unwrap();
    std::fs::create_dir_all(&dir).unwrap();
    let path = dir.join(format!("pasted-{}.png", uuid::Uuid::now_v7()));
    std::fs::write(&path, b"fixture").unwrap();
    crate::attachment_image::record_copy(&path);
    let a = Attachment {
        path: path.to_string_lossy().into_owned(),
        name: "Pasted image".into(),
        image: Some("image/png".into()),
    };
    (path, a)
}

fn toast(s: &mut Molly) -> Option<String> {
    s.toast.take().map(|t| t.message)
}

/// The folder `s` is saved to.
fn saved(s: &mut Molly) -> std::path::PathBuf {
    let root = std::env::temp_dir().join(format!("molly-drafts-{}", uuid::Uuid::now_v7()));
    s.store = Some(crate::store::Store::open_at(root.clone()).0);
    s.persist_now();
    s.store.take().unwrap().flush();
    root
}

/// What the next launch makes of a saved folder.
fn opened(root: &std::path::Path) -> Molly {
    let mut s = hermetic();
    s.apply_workspace(crate::store::Store::open_at(root.to_owned()).1);
    let _ = std::fs::remove_dir_all(root);
    s
}

#[test]
fn moving_goes_round_and_puts_each_draft_back_in_its_place() {
    let mut s = chat();
    s.step_draft(true);
    s.step_draft(false);
    assert_eq!((laid(&s), s.draft_place()), (vec!["[]".into()], (1, 1)), "one draft has nowhere to go");
    drafts(&mut s, &["a", "b", "c"]);
    assert_eq!(laid(&s), ["a", "b", "[c]"]);
    s.step_draft(true);
    assert_eq!(laid(&s), ["[a]", "b", "c"], "past the end is the beginning");
    s.step_draft(false);
    assert_eq!(laid(&s), ["a", "b", "[c]"]);
    s.step_draft(false);
    assert_eq!((laid(&s), s.draft_place()), (vec!["a".into(), "[b]".into(), "c".into()], (2, 3)));
    assert_eq!(s.said.as_deref(), Some("Draft 2 of 3"));
    s.open_draft(0);
    assert_eq!(laid(&s), ["[a]", "b", "c"]);
    s.open_draft(0);
    s.open_draft(9);
    assert_eq!(laid(&s), ["[a]", "b", "c"], "the one that's open, and one that isn't there");
}

#[test]
fn an_empty_draft_goes_when_it_is_left() {
    for blank in ["", "  \n\t"] {
        let mut s = chat();
        drafts(&mut s, &["a", "b", "c"]);
        s.open_draft(0);
        s.new_draft();
        assert_eq!((laid(&s), s.draft_place()), (vec!["a".into(), "[]".into(), "b".into(), "c".into()], (2, 4)));
        write(&mut s, blank);
        s.new_draft();
        assert_eq!(s.draft_place(), (2, 4), "never a second empty one");
        s.open_draft(3);
        assert_eq!(laid(&s), ["a", "b", "[c]"], "the places after it close up");
        s.new_draft();
        s.step_draft(false);
        assert_eq!(laid(&s), ["a", "b", "[c]"]);
        s.new_draft();
        s.step_draft(true);
        assert_eq!(laid(&s), ["[a]", "b", "c"]);
    }
    let mut s = chat();
    drafts(&mut s, &["only"]);
    s.new_draft();
    assert_eq!(laid(&s), ["only", "[]"]);
    s.step_draft(true);
    assert_eq!(laid(&s), ["[only]"]);
    assert!(s.shelves.is_empty(), "one draft needs no shelf");
}

#[test]
fn fifty_drafts_are_enough_but_nothing_is_turned_away() {
    let mut s = chat();
    for n in 1..=MAX_DRAFTS {
        s.new_draft();
        write(&mut s, &format!("draft {n}"));
    }
    assert_eq!((s.draft_place(), toast(&mut s)), ((MAX_DRAFTS, MAX_DRAFTS), None));
    s.new_draft();
    assert_eq!(s.draft_place().1, MAX_DRAFTS);
    assert_eq!(s.composer.text, "draft 50", "what's written stays in the box");
    assert_eq!(toast(&mut s).as_deref(), Some("A chat holds up to 50 drafts. Send or delete one first."));
    // A note or a queued message has nowhere else to go, so it gets its place.
    drafts(&mut s, &["from the board"]);
    assert_eq!((s.draft_place(), s.composer.text.as_str()), ((51, 51), "from the board"));
    s.delete_draft();
    s.delete_draft();
    s.new_draft();
    assert_eq!(s.draft_place(), (50, 50), "with one gone there is room again");
}

#[test]
fn an_added_draft_takes_an_empty_box_or_goes_beside_what_is_written() {
    let mut s = chat();
    drafts(&mut s, &["a"]);
    assert_eq!(laid(&s), ["[a]"]);
    drafts(&mut s, &["c"]);
    s.open_draft(0);
    drafts(&mut s, &["b"]);
    assert_eq!(laid(&s), ["a", "[b]", "c"]);
    assert_eq!(s.pending_focus, Some(crate::browser::COMPOSER_KEY));
    // Files alone are something written too.
    s.composer.clear();
    s.composer_files = vec![file("/tmp/one.md")];
    drafts(&mut s, &["b2"]);
    assert_eq!((laid(&s), s.composer_files.len()), (vec!["a".into(), "".into(), "[b2]".into(), "c".into()], 0));
    s.step_draft(false);
    assert_eq!(s.composer_files, [file("/tmp/one.md")]);
    // It belongs to the chat it comes into, whichever it was written for.
    s.add_draft(Draft { thread: Some(2), text: "moved".into(), ..Default::default() });
    s.step_draft(false);
    assert!(s.shelves[&Some(1)].drafts().all(|d| d.thread == Some(1)));
}

#[test]
fn files_context_and_a_word_being_composed_travel_with_their_draft() {
    let mut s = chat();
    let pick = ContextRef::new(ContextKind::Page, "Checkout", "localhost", "the page");
    write(&mut s, "with files ");
    s.composer.focused = true;
    s.composer_files = vec![file("/nope/gone.md"), file(concat!(env!("CARGO_MANIFEST_DIR"), "/Cargo.toml"))];
    s.composer_context = vec![pick.clone()];
    compose(&mut s, "にほ");
    s.command_off = true;
    s.mention_sel = 3;
    s.overlay = Some(Overlay::ComposerMenu(ComposerMenuKind::Chip(ChipRef::File(1))));
    s.new_draft();
    assert!(s.composer_files.is_empty() && s.composer_context.is_empty() && !s.composer.is_composing());
    assert!(s.composer.focused, "the keyboard stays in the box");
    assert_eq!((s.overlay, s.command_off, s.mention_sel), (None, false, 0), "what was open was about the other draft");
    s.missing_attachments.clear();
    s.step_draft(false);
    assert_eq!(s.composer.text, "with files にほ");
    assert_eq!((s.composer_files.len(), &s.composer_context), (2, &vec![pick]));
    assert!(
        s.missing_attachments.contains("/nope/gone.md") && s.missing_attachments.len() == 1,
        "a missing file says so again"
    );

    // A box holding nothing but an unfinished word isn't empty.
    let mut s = chat();
    compose(&mut s, "か");
    s.new_draft();
    assert_eq!(laid(&s), ["か", "[]"]);
    compose(&mut s, "き");
    go(&mut s, Some(2));
    go(&mut s, Some(1));
    assert_eq!(laid(&s), ["か", "[き]"], "nor when the chat changes under it");
}

#[test]
fn sending_empties_the_box_and_brings_nothing_up() {
    let mut s = chat();
    s.agents.scene_turn(1, "claude");
    drafts(&mut s, &["a", "b", "c"]);
    s.open_draft(1);
    s.submit_composer();
    assert_eq!(laid(&s), ["a", "[]", "c"]);
    s.submit_composer();
    s.sync_draft();
    s.submit_composer();
    let queued: Vec<_> = s.threads[0].followups.iter().map(|d| d.text.as_str()).collect();
    assert_eq!(queued, ["b"], "a second Return has nothing to send");
    assert_eq!(laid(&s), ["a", "[]", "c"]);
    go(&mut s, Some(2));
    assert_eq!(s.draft_place(), (1, 1));
    go(&mut s, Some(1));
    assert_eq!(laid(&s), ["a", "[]", "c"], "the empty place is still there after a look elsewhere");
}

#[test]
fn a_new_chats_waiting_drafts_go_into_the_chat_it_makes() {
    let mut s = hermetic();
    drafts(&mut s, &["first", "second", "third", "gone"]);
    s.delete_draft();
    s.open_draft(1);
    s.toast = None;
    s.send_composer();
    s.sync_draft();
    let id = s.active_thread.expect("the message made a chat");
    assert_eq!((s.draft_thread, laid(&s)), (Some(id), vec!["first".into(), "[]".into(), "third".into()]));
    assert!(s.shelves[&Some(id)].drafts().all(|d| d.thread == Some(id)));
    assert!(s.undo_last());
    assert_eq!(laid(&s), ["first", "third", "[gone]"], "and one deleted before comes back there");
    s.start_new_chat();
    s.sync_draft();
    assert_eq!((laid(&s), s.draft_place()), (vec!["[]".into()], (1, 1)), "the next new chat starts clean");
    // Sending to a chat that exists hands nothing over.
    drafts(&mut s, &["mine", "too"]);
    go(&mut s, Some(id));
    write(&mut s, "a reply");
    s.send_composer();
    go(&mut s, None);
    assert_eq!(laid(&s), ["mine", "[too]"]);
}

#[test]
fn deleting_shows_the_neighbour_and_undo_puts_it_back_in_place() {
    for (at, after, back) in [
        (0, ["[b]", "c"], ["[a]", "b", "c"]),
        (1, ["a", "[c]"], ["a", "[b]", "c"]),
        (2, ["a", "[b]"], ["a", "b", "[c]"]),
    ] {
        let mut s = chat();
        drafts(&mut s, &["a", "b", "c"]);
        s.open_draft(at);
        s.delete_draft();
        assert_eq!(laid(&s), after);
        assert!(s.toast.as_ref().is_some_and(|t| t.undo && t.message == "Draft deleted"));
        assert!(s.undo_last());
        assert_eq!(laid(&s), back);
        assert!(s.toast.is_none(), "the box says it's back");
    }
    let mut s = chat();
    drafts(&mut s, &["only"]);
    s.delete_draft();
    assert_eq!(laid(&s), ["[]"]);
    s.undo_last();
    assert_eq!(laid(&s), ["[only]"]);
    // An empty one just goes, with nothing to put back.
    s.new_draft();
    s.undo_stack.clear();
    s.delete_draft();
    assert_eq!(laid(&s), ["[only]"]);
    assert!(s.toast.is_none() && s.undo_stack.is_empty());
    s.composer.clear();
    s.delete_draft();
    assert_eq!((laid(&s), s.undo_stack.len()), (vec!["[]".into()], 0));
}

#[test]
fn undo_finds_a_drafts_chat_wherever_the_person_is_by_then() {
    let mut s = chat();
    drafts(&mut s, &["a", "b", "c"]);
    s.open_draft(1);
    s.delete_draft();
    // Something new was written meanwhile, and another chat is open.
    s.new_draft();
    write(&mut s, "d");
    go(&mut s, Some(2));
    write(&mut s, "elsewhere");
    s.undo_last();
    assert_eq!(laid(&s), ["[elsewhere]"], "the open chat isn't touched");
    assert_eq!(toast(&mut s).as_deref(), Some("Restored the draft in “One”"));
    go(&mut s, Some(1));
    assert_eq!(laid(&s), ["a", "b", "c", "[d]"]);

    s.delete_draft();
    go(&mut s, None);
    s.undo_last();
    go(&mut s, Some(1));
    assert_eq!(laid(&s), ["a", "b", "[c]", "d"], "a place after the box");

    drafts(&mut s, &["x"]);
    s.delete_draft();
    s.delete_thread(1);
    s.sync_draft();
    s.toast = None;
    s.undo_last();
    assert_eq!(toast(&mut s).as_deref(), Some("Can’t restore the draft because its chat was deleted."));
    assert!(s.shelves.is_empty());
}

#[test]
fn each_chat_keeps_its_own_drafts_archived_or_not() {
    let mut s = chat();
    drafts(&mut s, &["a", "b"]);
    go(&mut s, None);
    drafts(&mut s, &["new one", "new two"]);
    s.step_draft(false);
    go(&mut s, Some(2));
    assert_eq!(s.draft_place(), (1, 1));
    s.threads[0].archived = true;
    s.sync_draft();
    s.threads[0].archived = false;
    go(&mut s, Some(1));
    assert_eq!(laid(&s), ["a", "[b]"]);
    go(&mut s, None);
    assert_eq!(laid(&s), ["[new one]", "new two"]);
}

#[test]
fn drafts_come_back_after_a_quit() {
    let mut s = chat();
    drafts(&mut s, &["a", "b", "c"]);
    s.open_draft(1);
    s.composer_files = vec![file("/nope/gone.md")];
    go(&mut s, None);
    drafts(&mut s, &["new one", "new two"]);
    go(&mut s, Some(2));
    drafts(&mut s, &["x"]);
    s.new_draft();
    let root = saved(&mut s);
    let mut s = opened(&root);
    assert_eq!((s.active_thread, laid(&s)), (Some(2), vec!["x".into(), "[]".into()]), "an empty box keeps its place");
    go(&mut s, Some(1));
    assert_eq!((laid(&s), s.composer_files.len()), (vec!["a".into(), "[b]".into(), "c".into()], 1));
    go(&mut s, None);
    assert_eq!(laid(&s), ["new one", "[new two]"]);
    // Shelves lie in a map, but are saved in one order, so a save with nothing new looks the same.
    let order = |s: &Molly| {
        s.saved_shelves().into_iter().map(|shelf| shelf.drafts().next().unwrap().thread).collect::<Vec<_>>()
    };
    assert_eq!(order(&s), [None, Some(1), Some(2)]);
}

#[test]
fn a_damaged_or_older_file_loses_only_what_it_cannot_say() {
    let (path, picture) = pasted();
    let mut s = chat();
    let file = |root: &std::path::Path| root.join("workspace.json");
    let read = |root: &std::path::Path| {
        serde_json::from_slice::<serde_json::Value>(&std::fs::read(file(root)).unwrap()).unwrap()
    };
    write(&mut s, "b");
    let root = saved(&mut s);
    assert!(read(&root).get("shelves").is_none(), "as an older Molly wrote it");
    assert_eq!(laid(&opened(&root)), ["[b]"]);

    drafts(&mut s, &["c"]);
    let root = saved(&mut s);
    let mut workspace = read(&root);
    let gone =
        Draft { thread: Some(99), text: "no such chat".into(), attachments: vec![picture], ..Default::default() };
    workspace["shelves"].as_array_mut().unwrap().extend([
        serde_json::json!({}),
        serde_json::json!({ "before": [{ "thread": 1, "text": "  " }], "after": [{ "thread": 1, "text": "z" }] }),
        serde_json::json!({ "after": [gone] }),
    ]);
    std::fs::write(file(&root), serde_json::to_vec(&workspace).unwrap()).unwrap();
    let next = opened(&root);
    assert_eq!(laid(&next), ["b", "[c]", "z"], "two shelves for one chat are both kept, without the empty one");
    assert_eq!(next.shelves.len(), 1);
    assert!(!path.exists(), "a picture only the missing chat's draft held goes with it");
}

#[test]
fn a_waiting_drafts_picture_lives_as_long_as_the_draft_can_come_back() {
    let (path, picture) = pasted();
    let mut s = chat();
    s.add_draft(Draft { text: "look".into(), attachments: vec![picture.clone()], ..Default::default() });
    s.new_draft();
    s.discard_unused_image(&picture.path);
    assert!(path.exists(), "on the shelf");
    s.step_draft(false);
    s.delete_draft();
    s.discard_unused_image(&picture.path);
    assert!(path.exists(), "deleted, but Undo has it");
    s.undo_last();
    s.new_draft();
    go(&mut s, Some(2));
    s.delete_thread(1);
    assert!(!path.exists(), "deleting the chat lets it go");

    // Undo forgetting the draft lets it go too, and so does quitting.
    for quit in [false, true] {
        let (path, picture) = pasted();
        let mut s = chat();
        s.add_draft(Draft { attachments: vec![picture], ..Default::default() });
        s.delete_draft();
        assert!(path.exists());
        if quit {
            s.shutdown();
        } else {
            for _ in 0..MAX_UNDO {
                s.push_undo(Undo::Unpin(vec![1]), "Unpinned".into());
            }
        }
        assert!(!path.exists(), "quit: {quit}");
    }
}

#[test]
fn editing_a_queued_message_keeps_what_is_written_beside_it() {
    let mut s = chat();
    s.agents.scene_turn(1, "claude");
    for words in ["queued one", "queued two"] {
        write(&mut s, words);
        s.submit_composer();
    }
    write(&mut s, "half a thought");
    s.edit_followup(1, 0);
    assert_eq!(laid(&s), ["half a thought", "[queued one]"]);
    assert_eq!(s.threads[0].followups.len(), 1);
    assert!(s.threads[0].queue_access.is_none() && s.toast.is_none());
    s.submit_composer();
    s.edit_followup(1, 0);
    assert_eq!(laid(&s), ["half a thought", "[queued two]"], "an empty box takes it");
    s.edit_followup(1, 7);
    s.edit_followup(2, 0);
    assert_eq!(laid(&s), ["half a thought", "[queued two]"]);
}

/// What `prepare_attachment` does before its job starts.
fn prepare(s: &mut Molly) -> uuid::Uuid {
    let picture = uuid::Uuid::now_v7();
    s.preparing_attachments.push(picture);
    picture
}

fn land(s: &mut Molly, picture: uuid::Uuid, name: &str) {
    s.picture_done(picture).expect("its draft is waiting for it").push(file(name));
}

#[test]
fn a_picture_still_being_prepared_lands_in_its_own_draft() {
    let mut s = chat();
    drafts(&mut s, &["a"]);
    let (one, two) = (prepare(&mut s), prepare(&mut s));
    s.new_draft();
    assert!(s.preparing_attachments.is_empty(), "the empty box isn't waiting for anything");
    write(&mut s, "b");
    assert!(s.composer_ready(), "so what's written there can go");
    land(&mut s, one, "/tmp/one.png");
    assert!(s.composer_files.is_empty());
    s.step_draft(false);
    assert_eq!((s.composer_files.len(), s.preparing_attachments.len()), (1, 1));
    assert!(!s.composer_ready());

    s.delete_draft();
    land(&mut s, two, "/tmp/two.png");
    s.undo_last();
    assert_eq!(
        (s.composer.text.as_str(), s.composer_files.len()),
        ("a", 2),
        "one deleted meanwhile has it when it's back"
    );

    // With nothing else written, the picture alone keeps the draft.
    s.new_draft();
    let three = prepare(&mut s);
    s.step_draft(false);
    assert_eq!(s.draft_place().1, 3);
    assert_eq!(s.draft_lines()[1].as_deref(), Some("Image"));
    go(&mut s, Some(2));
    land(&mut s, three, "/tmp/three.png");
    go(&mut s, Some(1));
    s.step_draft(true);
    assert_eq!(s.composer_files, [file("/tmp/three.png")]);

    // It couldn't be prepared: an empty draft isn't left behind.
    s.new_draft();
    let four = prepare(&mut s);
    s.step_draft(false);
    assert!(s.picture_done(four).is_some());
    s.drop_empty_drafts();
    assert_eq!(s.draft_place().1, 3);

    // Cleared from the box, it has nowhere to land.
    let five = prepare(&mut s);
    s.clear_composer_attachments();
    assert!(s.picture_done(five).is_none());
    // And it follows a new chat's drafts into the chat.
    go(&mut s, None);
    drafts(&mut s, &["later"]);
    let six = prepare(&mut s);
    s.new_draft();
    write(&mut s, "send this one");
    s.send_composer();
    s.sync_draft();
    land(&mut s, six, "/tmp/six.png");
    s.step_draft(false);
    assert_eq!((s.composer.text.as_str(), s.composer_files.len()), ("later", 1));
}

#[test]
fn a_pasted_picture_finds_its_draft_on_the_shelf() {
    let mut s = chat();
    drafts(&mut s, &["with a picture"]);
    let picture = rune::ClipboardImage::from_rgba(2, 2, &[200; 16]).expect("a 2×2 picture");
    assert!(s.paste_into_composer(&rune::ClipboardContent::new("").with_image(picture)));
    s.new_draft();
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
    while s.shelves[&Some(1)].before[0].attachments.is_empty() && std::time::Instant::now() < deadline {
        s.drain_jobs();
        std::thread::sleep(std::time::Duration::from_millis(5));
    }
    assert!(s.composer_files.is_empty());
    s.step_draft(false);
    assert_eq!(s.composer_files.iter().map(|f| f.name.as_str()).collect::<Vec<_>>(), ["Pasted image"]);
    let path = std::path::PathBuf::from(&s.composer_files[0].path);
    assert!(path.is_file());
    s.clear_composer_attachments();
    assert!(!path.exists());
}

fn cards(s: &Molly, chat: Option<usize>) -> Vec<Kind> {
    s.board(chat).unwrap().cards.iter().map(|c| c.kind.clone()).collect()
}

#[test]
fn a_draft_saved_to_the_board_is_a_note_with_everything_it_had() {
    let mut s = chat();
    let pick = ContextRef::new(ContextKind::Page, "Checkout", "localhost", "the page");
    drafts(&mut s, &["a", "  an idea\n"]);
    s.composer_files = vec![file("/tmp/one.md")];
    s.composer_context = vec![pick.clone()];
    s.save_draft_to_board();
    assert_eq!(laid(&s), ["[a]"], "it leaves the box as a deleted one does");
    let note = Kind::Note { text: "an idea".into(), files: vec![file("/tmp/one.md")], context: vec![pick] };
    assert_eq!(cards(&s, Some(1)), [note]);
    let card = &s.threads[0].board.cards[0];
    assert_eq!((card.w, card.by), (NOTE_W, Author::You));
    assert!(s.toast.as_ref().is_some_and(|t| t.undo && t.message == "Saved to board"));
    s.save_draft_to_board();
    let [first, second] = [0, 1].map(|n| s.threads[0].board.cards[n].rect());
    assert!(!crate::board::model::overlaps(first, second), "notes don't land on each other");
    assert_eq!(laid(&s), ["[]"]);
    s.toast = None;
    s.save_draft_to_board();
    assert_eq!((cards(&s, Some(1)).len(), s.toast.is_none()), (2, true), "an empty box saves nothing");

    // Undo takes each note back into the box.
    s.undo_last();
    s.undo_last();
    assert_eq!((laid(&s), cards(&s, Some(1)).len()), (vec!["a".into(), "[  an idea\n]".into()], 0));
    assert_eq!(s.composer_files.len(), 1);
    // A note changed since is someone's work, so it stays.
    s.save_draft_to_board();
    s.edit_board(Some(1), Author::You, "Edit note", |b| {
        if let Kind::Note { text, .. } = &mut b.cards[0].kind {
            text.push_str(", better")
        }
    });
    s.undo_last();
    assert_eq!((laid(&s).len(), cards(&s, Some(1)).len()), (2, 1));

    // The new chat has a board of its own.
    go(&mut s, None);
    drafts(&mut s, &["for later"]);
    s.save_draft_to_board();
    assert_eq!(cards(&s, None).len(), 1);
}

#[test]
fn on_the_board_itself_a_saved_note_needs_no_toast() {
    let mut s = chat();
    s.threads[0].board.open = true;
    assert!(s.board_showing());
    drafts(&mut s, &["an idea"]);
    s.save_draft_to_board();
    assert_eq!((s.toast.is_none(), s.said.as_deref(), cards(&s, Some(1)).len()), (true, Some("Saved to board"), 1));
    s.undo_last();
    assert_eq!((laid(&s), cards(&s, Some(1)).len()), (vec!["[an idea]".into()], 0));
}

#[test]
fn a_draft_the_board_cannot_hold_whole_stays_in_the_box() {
    let mut s = chat();
    let long = "é".repeat(MAX_TEXT + 1);
    let refused = |s: &mut Molly, why: &str| {
        let before = (laid(s), cards(s, Some(1)).len());
        s.save_draft_to_board();
        assert!(toast(s).is_some_and(|t| t.contains(why)), "{why}");
        assert_eq!((laid(s), cards(s, Some(1)).len()), before);
    };
    write(&mut s, &long);
    refused(&mut s, "too long for one note");
    write(&mut s, &long[..long.len() - 'é'.len_utf8()]);
    s.save_draft_to_board();
    assert!(
        matches!(&cards(&s, Some(1))[0], Kind::Note { text, .. } if text.chars().count() == MAX_TEXT),
        "one that just fits is whole"
    );

    write(&mut s, "a");
    let picture = prepare(&mut s);
    refused(&mut s, "prepare the image");
    s.picture_done(picture);

    s.edit_board(Some(1), Author::You, "Fill", |b| {
        while b.cards.len() < MAX_CARDS {
            b.add(Kind::Group { title: String::new() }, [0.0, 0.0, 200.0, 200.0], Author::You);
        }
    });
    refused(&mut s, "The board is full");
}

#[test]
fn a_read_only_workspace_shows_every_draft_and_copies_them_all() {
    let mut s = hermetic();
    crate::scene_newer_workspace(&mut s);
    drafts(&mut s, &["a", "b"]);
    s.open_draft(0);
    assert_eq!(laid(&s), ["[a]", "b"], "looking is fine");
    for change in [Molly::new_draft, Molly::delete_draft, Molly::save_draft_to_board] {
        s.toast = None;
        change(&mut s);
        assert_eq!(laid(&s), ["[a]", "b"]);
        assert!(toast(&mut s).is_some_and(|t| t.starts_with("Molly can’t save right now")));
    }
    s.copy_unsent_texts();
    assert_eq!(s.pending_copy.as_deref(), Some("New chat\na\n\nNew chat\nb"));
    // With nothing in the box, the waiting ones still need copying.
    s.composer.clear();
    assert!(s.draft_protection(None).is_some_and(|t| t.contains("Copy your draft")));
    s.copy_unsent_texts();
    assert_eq!(s.pending_copy.as_deref(), Some("b"));
}

#[test]
fn a_docked_pane_sends_its_draft_and_leaves_the_others_waiting() {
    let mut s = chat();
    go(&mut s, Some(2));
    drafts(&mut s, &["a", "b", "c"]);
    s.open_draft(1);
    go(&mut s, Some(1));
    s.dock_chats(&[2], crate::panes::Edge::Right);
    let key = crate::panes::text_key(2);
    assert_eq!(s.window_text[&key].text, "b");
    s.agents.scene_turn(2, "claude");
    s.send_draft_with(&key, 2, crate::state::FollowupBehavior::Queue);
    s.focus_pane(2);
    s.sync_draft();
    assert_eq!(laid(&s), ["a", "[]", "c"]);
    // Typed in the pane, it's the chat's draft again, between the same two.
    s.focus_pane(1);
    s.sync_draft();
    s.window_text.insert(key.clone(), TextEdit::new("b again"));
    let root = saved(&mut s);
    assert_eq!(opened(&root).shelves[&Some(2)].drafts().count(), 2);
    s.focus_pane(2);
    s.sync_draft();
    assert_eq!(laid(&s), ["a", "[b again]", "c"]);
}

#[test]
fn the_resume_list_reads_a_draft_waiting_beside_an_empty_box() {
    let mut s = chat();
    drafts(&mut s, &["a", "b"]);
    s.new_draft();
    assert_eq!(s.chat_draft(1), Some("b"));
    go(&mut s, None);
    assert_eq!((s.chat_draft(1), s.chat_draft(2)), (Some("b"), None));
}

#[test]
fn a_draft_goes_by_its_first_words() {
    let mut s = chat();
    drafts(&mut s, &["\n\n## Plan **B**\nmore", "---"]);
    s.add_draft(Draft { attachments: vec![file("/tmp/totals.csv")], ..Default::default() });
    s.add_draft(Draft {
        context: vec![ContextRef::new(ContextKind::Page, "Checkout", "localhost", "")],
        ..Default::default()
    });
    s.new_draft();
    let lines = s.draft_lines();
    let lines: Vec<_> = lines.iter().map(Option::as_deref).collect();
    assert_eq!(lines, [Some("Plan B"), Some("---"), Some("totals.csv"), Some("Checkout"), None]);
}
