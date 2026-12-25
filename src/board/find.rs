//! Finding what's written on any chat's board, from the search over everything (⌘K).

use std::cmp::Reverse;

use rune::Icon;

use super::model::{Card, CardId, Kind};
use super::{BoardKey, cards, input};
use crate::icons;
use crate::state::Molly;

/// How many of what's found the search lists.
const SHOWN: usize = 20;

/// A card whose words have what's searched for.
pub(crate) struct Found {
    pub board: BoardKey,
    pub card: CardId,
    pub glyph: &'static Icon,
    /// Which card it is, when `excerpt` doesn't say, and whose board it's on.
    pub place: String,
    pub excerpt: String,
    /// It has only nearly what was typed.
    pub nearly: bool,
}

/// The first cards that say `query`, and how many there are: the open chat's before other chats',
/// those named so before those that only have it in them, and the latest first. When none do, the
/// cards whose names nearly say it.
pub(crate) fn search(s: &Molly, query: &str) -> (Vec<Found>, usize) {
    let needle = query.trim();
    let typed = crate::fuzzy::Typed::new(needle);
    if needle.is_empty() {
        return Default::default();
    }
    let here = s.board_key();
    let mut boards: Vec<_> = s
        .threads
        .iter()
        .filter(|t| !t.archived)
        .map(|t| (Some(t.id), t.title.as_str(), t.updated_at, &t.board))
        .chain([(None, "New chat", u64::MAX, &s.new_board)])
        .collect();
    boards.sort_by_key(|(key, _, at, _)| (*key != here, Reverse(*at)));
    let mut found = Vec::new();
    for &(board, chat, _, on) in &boards {
        for c in on.cards.iter().rev() {
            let Some((glyph, kind, said)) = about(s, c) else { continue };
            let Some(all) = crate::transcript::find(&said, needle) else { continue };
            // The line that says it reads better than the middle of a list run together.
            let excerpt = said.lines().find_map(|line| crate::transcript::find(line, needle)).unwrap_or(all);
            let title = cards::title(s, c);
            let is_named = typed.fold(&title).contains(&typed.text);
            let place = format!("{} · {chat}", if is_named { kind } else { &title });
            found.push((board != here, !is_named, Found { board, card: c.id, glyph, place, excerpt, nearly: false }));
        }
    }
    let wanted = crate::fuzzy::Query::new(query);
    if found.is_empty() && wanted.forgives() {
        for &(board, chat, _, on) in &boards {
            for c in on.cards.iter().rev() {
                let Some((glyph, kind, _)) = about(s, c) else { continue };
                let title = cards::title(s, c);
                if wanted.nearly(&title, "") {
                    found.push((
                        board != here,
                        false,
                        Found {
                            board,
                            card: c.id,
                            glyph,
                            place: format!("{kind} · {chat}"),
                            excerpt: title,
                            nearly: true,
                        },
                    ));
                }
            }
        }
    }
    let count = found.len();
    found.sort_by_key(|(elsewhere, within, _)| (*elsewhere, *within));
    (found.into_iter().take(SHOWN).map(|(.., found)| found).collect(), count)
}

/// What a card is and says, unless something else finds it: a chat is found by its own name.
fn about(s: &Molly, c: &Card) -> Option<(&'static Icon, &'static str, String)> {
    let (glyph, kind) = match &c.kind {
        Kind::Chat { .. } => return None,
        // Its name: the folders it's in would match on every file.
        Kind::File { .. } => return Some((&icons::FILES, "File", cards::title(s, c))),
        Kind::Note { .. } => (&icons::NOTE, "Note"),
        Kind::Group { .. } => (&icons::GROUP, "Group"),
        _ => (&icons::BOARD, "Board"),
    };
    Some((glyph, kind, cards::words(s, c)))
}

/// Opens the board `card` is on, with the card selected and in sight.
pub(crate) fn open(s: &mut Molly, key: BoardKey, card: CardId) {
    match key {
        Some(id) => {
            s.open_chat(id);
            // Chats side by side leave no room for a board.
            for other in s.split_chats().unwrap_or_default() {
                if other != id {
                    s.close_pane(other);
                }
            }
        }
        None if s.board_key().is_some() || s.route != crate::state::Route::Chat => s.start_new_chat(),
        None => s.overlay = None,
    }
    s.show_board(true);
    if !s.board_showing() {
        return;
    }
    cards::finish_editing(s, key);
    let ui = s.boards.entry(key).or_default();
    ui.let_go();
    (ui.selected, ui.cursor, ui.paper) = ([card].into(), Some(card), None);
    // The page may not have been laid out yet, so it goes there once it is.
    ui.sought = Some(card);
    ui.placed.set(false);
    s.pending_focus = Some(input::CANVAS);
}

#[cfg(test)]
mod tests {
    use rune::{Key, Mods, Runtime};

    use super::*;
    use crate::board::input::tests::{settle, ui, with};
    use crate::board::model::{Author, View};
    use crate::tests::press;

    const AT: [f32; 4] = [0.0, 0.0, 240.0, 44.0];

    fn note(said: &str, x: f32) -> (Kind, [f32; 4]) {
        (Kind::note(said), [x, 0.0, 240.0, 44.0])
    }

    fn found(rt: &Runtime<Molly>, query: &str) -> Vec<(String, String)> {
        search(&rt.state, query).0.into_iter().map(|f| (f.place, f.excerpt)).collect()
    }

    /// Searches everything for `query` with the keyboard, and opens the first of what's found.
    fn seek(rt: &mut Runtime<Molly>, query: &str) {
        rt.update(|s, _| s.open_palette());
        settle(rt);
        rt.update(|s, _| {
            s.palette_query = rune::TextEdit::new(query);
            s.search_messages();
        });
        settle(rt);
        press(rt, Key::Enter, Mods::default());
        settle(rt);
    }

    #[test]
    fn every_board_is_searched_the_open_one_first_and_names_before_the_rest() {
        let mut rt = with(vec![
            note("Trip to Lisbon\n- Book **the** flights\n- [ ] Ask Ana about the car", 0.0),
            (Kind::Group { title: "Lisbon ideas".into() }, [0.0, 200.0, 300.0, 200.0]),
        ]);
        rt.update(|s, _| {
            s.threads[1].board.add(Kind::note("Ana's birthday"), AT, Author::Agent).unwrap();
            s.new_board.add(Kind::note("Call Ana"), AT, Author::You).unwrap();
        });
        let pair = |a: &str, b: &str| (a.to_owned(), b.to_owned());
        assert_eq!(
            found(&rt, "ANA"),
            [
                pair("Trip to Lisbon · Launch", "Ask Ana about the car"),
                pair("Note · New chat", "Call Ana"),
                pair("Note · Release notes", "Ana's birthday"),
            ],
            "the board that's open first"
        );
        assert_eq!(
            found(&rt, "book the flights"),
            [pair("Trip to Lisbon · Launch", "Book the flights")],
            "marks don't get in the way"
        );
        assert_eq!(
            found(&rt, "lisbon"),
            [pair("Note · Launch", "Trip to Lisbon"), pair("Group · Launch", "Lisbon ideas")]
        );
        assert_eq!(found(&rt, "birthdya"), [pair("Note · Release notes", "Ana's birthday")], "a slip of the keyboard");
        assert!(found(&rt, " ").is_empty() && found(&rt, "porto").is_empty());
        rt.update(|s, _| {
            s.threads[0].board.add(Kind::note("École\n- Fly to İstanbul"), AT, Author::You).unwrap();
        });
        assert_eq!(found(&rt, "ecole"), [pair("Note · Launch", "École")], "named so, without its accent");
        assert_eq!(found(&rt, "İstanbul"), [pair("École · Launch", "Fly to İstanbul")]);
        rt.update(|s, _| s.threads[1].archived = true);
        assert_eq!(found(&rt, "birthday"), [], "archived chats stay out of the way");
    }

    #[test]
    fn a_note_found_opens_its_board_on_it_ready_to_write_in() {
        let mut rt = with(vec![note("Here", 0.0)]);
        rt.update(|s, _| {
            let b = &mut s.threads[1].board;
            b.add(Kind::note("Near"), AT, Author::You).unwrap();
            b.add(Kind::note("Far away"), [4000.0, 3000.0, 240.0, 44.0], Author::You).unwrap();
            b.view = Some(View { scale: 0.2, x: 0.0, y: 0.0 });
        });
        seek(&mut rt, "far away");
        assert_eq!((rt.state.active_thread, rt.state.board_showing(), rt.state.overlay), (Some(2), true, None));
        let seen = ui(&rt).seen();
        assert!(
            crate::board::model::overlaps(seen, [4000.0, 3000.0, 240.0, 44.0]) && ui(&rt).zoom.scale() == 1.0,
            "{seen:?}"
        );
        assert_eq!(ui(&rt).selected, [2].into());
        press(&mut rt, Key::Enter, Mods::default());
        settle(&mut rt);
        assert_eq!(ui(&rt).editing.as_ref().map(|(id, _)| *id), Some(2));

        // Again from there, to another one on the same board: what's being written is kept.
        press(&mut rt, Key::Text("!".into()), Mods::default());
        seek(&mut rt, "near");
        assert_eq!(ui(&rt).selected, [1].into());
        assert!(
            ui(&rt).editing.is_none()
                && matches!(&rt.state.threads[1].board.get(2).unwrap().kind, Kind::Note { text, .. } if text == "Far away!")
        );
        assert!(crate::board::model::overlaps(ui(&rt).seen(), AT));
    }

    #[test]
    fn find_on_a_board_searches_what_it_says_and_goes_there() {
        let mut rt = with(vec![note("Here", 0.0), note("Book the flights", 4000.0)]);
        rt.on_key = Some(crate::shell::on_key);
        rt.update(|_, tx| tx.focus(input::CANVAS, false));
        press(&mut rt, Key::Command('f'), Mods { cmd: true, ..Mods::default() });
        assert_eq!(rt.state.overlay, Some(crate::state::Overlay::CommandPalette));
        press(&mut rt, Key::Text("flights".into()), Mods::default());
        press(&mut rt, Key::Enter, Mods::default());
        settle(&mut rt);
        assert_eq!((ui(&rt).selected.clone(), rt.state.overlay), ([2].into(), None));
        assert!(crate::board::model::overlaps(ui(&rt).seen(), [4000.0, 0.0, 240.0, 44.0]));
    }

    #[test]
    fn a_long_note_opens_at_its_top_at_the_size_its_read() {
        let mut rt = with(vec![note("Here", 0.0)]);
        rt.update(|s, _| {
            let b = &mut s.threads[1].board;
            b.add(Kind::note((1..200).map(|n| format!("- Thing {n}")).collect::<Vec<_>>().join("\n")), AT, Author::You)
                .unwrap();
            b.tidy();
        });
        seek(&mut rt, "thing 150");
        let [_, top, _, tall] = ui(&rt).seen();
        assert!(ui(&rt).zoom.scale() == 1.0 && top < 0.0 && top + tall > 200.0, "{:?}", ui(&rt).seen());
    }

    #[test]
    fn chats_side_by_side_make_way_for_a_board() {
        let mut rt = with(vec![note("Here", 0.0)]);
        rt.update(|s, _| {
            s.threads[1].board.add(Kind::note("There"), AT, Author::You).unwrap();
            s.dock_chats(&[2], crate::panes::Edge::Right);
        });
        settle(&mut rt);
        assert!(rt.state.split_chats().is_some());
        seek(&mut rt, "there");
        assert_eq!((rt.state.active_thread, rt.state.board_showing()), (Some(2), true));
    }

    #[test]
    fn a_note_thats_gone_opens_nothing() {
        let mut rt = with(vec![note("Here", 0.0)]);
        rt.update(|s, _| {
            s.open_palette();
            s.palette_query = rune::TextEdit::new("here");
            s.search_messages();
        });
        rt.update(|s, _| s.threads[0].board.cards.clear());
        settle(&mut rt);
        press(&mut rt, Key::Enter, Mods::default());
        settle(&mut rt);
        assert!(rt.state.overlay.is_some() && rt.state.search.cards.is_empty());
    }
}
