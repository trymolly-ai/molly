//! What's being written on a board is saved as it's typed, so nothing that stops Molly takes more
//! than the last word. It's kept beside the cards: a card changes, as one step of Undo, only once
//! writing ends, and here that's when Molly opens again.

use rune::TextEdit;
use serde::{Deserialize, Serialize};

use super::{BoardKey, CardId, cards};
use crate::state::Molly;

/// The words of a card somebody is still writing in.
#[derive(Serialize, Deserialize)]
pub(crate) struct Unfinished {
    chat: BoardKey,
    card: CardId,
    words: String,
}

/// The words still being written, on every board.
pub(crate) fn unfinished(s: &Molly) -> Vec<Unfinished> {
    let mut all: Vec<Unfinished> = s
        .boards
        .iter()
        .filter_map(|(&chat, ui)| {
            let (card, edit) = ui.editing.as_ref().filter(|(_, edit)| !cards::untouched(edit))?;
            Some(Unfinished { chat, card: *card, words: edit.text.clone() })
        })
        .collect();
    // The same words are the same file.
    all.sort_by_key(|w| w.chat);
    all
}

/// Ends the writing that was cut off. A card left without words keeps those it had.
pub(crate) fn finish(s: &mut Molly, all: Vec<Unfinished>) {
    for Unfinished { chat, card, words } in all.into_iter().filter(|w| !w.words.trim().is_empty()) {
        cards::end_editing(s, chat, card, &TextEdit::new(words), true);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::board::Author;
    use crate::board::model::{Board, Kind};
    use crate::store::Store;
    use crate::tests::hermetic;
    use crate::thread::Thread;

    /// What's on the boards when Molly opens again, after `write` and no goodbye.
    fn after(write: impl FnOnce(&mut Molly)) -> Molly {
        let root = std::env::temp_dir().join(format!("molly-unfinished-{}", uuid::Uuid::now_v7()));
        let (mut store, loaded) = Store::open_at(root.clone());
        let mut s = hermetic();
        s.apply_workspace(loaded);
        s.threads = vec![Thread::new(7, "Trip".into(), None)];
        write(&mut s);
        store.sync(&s);
        assert!(store.saved());
        drop(store);
        let (_store, loaded) = Store::open_at(root.clone());
        let mut again = hermetic();
        again.apply_workspace(loaded);
        std::fs::remove_dir_all(root).unwrap();
        again
    }

    fn put(board: &mut Board, kind: Kind) -> CardId {
        board.add(kind, [0.0, 0.0, 240.0, 40.0], Author::You).unwrap()
    }

    fn type_in(s: &mut Molly, key: BoardKey, id: CardId, words: &str) {
        cards::start_editing(s, key, id);
        s.boards.get_mut(&key).unwrap().editing.as_mut().unwrap().1.insert(words);
    }

    fn said(s: &Molly, key: BoardKey) -> Vec<&str> {
        s.board(key).unwrap().cards.iter().map(|c| c.kind.text().map_or("", String::as_str)).collect()
    }

    #[test]
    fn words_still_being_written_survive_a_crash() {
        let mut s = after(|s| {
            let id = put(&mut s.new_board, Kind::note("Milk"));
            type_in(s, None, id, " and eggs");
            let id = put(s.board_mut(Some(7)).unwrap(), Kind::note(""));
            type_in(s, Some(7), id, "Pack");
            assert_eq!(said(s, None), ["Milk"], "the card itself waits for the writing to end");
        });
        assert_eq!((said(&s, None), said(&s, Some(7))), (vec!["Milk and eggs"], vec!["Pack"]));
        assert!(s.boards.values().all(|ui| ui.editing.is_none()));
        assert_eq!(s.step_board(None, false), Some("Edit note"));
        assert_eq!(said(&s, None), ["Milk"], "Undo has what the note said before");
    }

    #[test]
    fn nothing_typed_changes_nothing() {
        let s = after(|s| {
            let id = put(&mut s.new_board, Kind::note("Milk"));
            cards::start_editing(s, None, id);
            assert!(unfinished(s).is_empty());
            let id = put(s.board_mut(Some(7)).unwrap(), Kind::note("Pack"));
            type_in(s, Some(7), id, "");
            let edit = &mut s.boards.get_mut(&Some(7)).unwrap().editing.as_mut().unwrap().1;
            edit.set_selection(0, 4);
            edit.insert("");
            // A card taken away since, and a chat that's gone.
            type_in(s, None, 1, "x");
            s.new_board.cards.clear();
        });
        assert!(said(&s, None).is_empty());
        assert_eq!(said(&s, Some(7)), ["Pack"]);
    }
}
