//! A note on a page of its own: its words larger and in the middle, in place of the board, for
//! writing more than a card has room for. It's the same note and the same field as on its card,
//! and the chat box stays under it.

use rune::{El, ScrollSpec, Tx, col, text};
use rune_kit::Kit;

use super::input::CANVAS;
use super::model::{Board, Card, CardId, Kind};
use super::{BoardKey, BoardUi, cards, input, view};
use crate::state::Molly;
use crate::{streamer, theme};

pub(crate) const PAPER: &str = "board-paper";
/// How much larger the words are than on a card. What's below is in their own points.
const LARGER: f32 = 1.25;
/// How wide they get, the least room beside them, and the room above the first and under the last.
const WIDE: f32 = 528.0;
const BESIDE: f32 = 2.0 * theme::GUTTER;
const OVER: f32 = 4.0 * theme::GUTTER;
const UNDER: f32 = 96.0;

/// The note that's open on a page of its own.
pub(super) fn shown<'a>(board: &'a Board, ui: &BoardUi) -> Option<&'a Card> {
    board.get(ui.paper?).filter(|c| matches!(c.kind, Kind::Note { .. }))
}

pub(super) fn build(s: &Molly, key: BoardKey, ui: &BoardUi, c: &Card, k: &Kit, dark: bool) -> El {
    let (id, mc) = (c.id, theme::colors(dark));
    let [w, h] = [ui.size.get()[0] / LARGER, (ui.size.get()[1] - ui.dock.get()).max(1.0) / LARGER];
    let words = cards::open_note(s, key, c, WIDE.min(w - 2.0 * BESIDE).max(1.0), k, &mc);
    // What scrolls is larger as a whole, not what's in it: the caret is followed in its points.
    col()
        .key(PAPER)
        .role("group")
        .label(streamer::plain(&format!("Note: {}", cards::title(s, c))))
        .absolute(0.0, 0.0)
        .size(w, h)
        .origin(0.0, 0.0)
        .scale(LARGER)
        .clip_soft(theme::GUTTER)
        .scroll(ScrollSpec::default())
        .scroll_margin(3.0 * theme::GUTTER)
        .child(
            col()
                .w_full()
                .min_h(h)
                .pt(OVER)
                .pb(UNDER)
                .items_center()
                .child(words)
                // Beside the words, and under them, is as good a place to go on writing.
                .preserve_focus_on_press(true)
                .cursor(rune::Cursor::Text)
                .on_press_tx(move |s: &mut Molly, tx| cards::write_near(s, key, id, tx))
                // It's paper, not a button without a name.
                .role("none"),
        )
}

/// Goes back to the board, where the board has Add.
pub(super) fn done(key: BoardKey, k: &Kit, mc: &theme::MollyColors) -> El {
    view::strip_key("board-paper-close", "Back to the board", &["Esc"], mc)
        .px(theme::GUTTER)
        .child(text("Done").font(k.ty.ui_medium).color(mc.text))
        .on_press_tx(move |s: &mut Molly, tx| close(s, key, tx))
}

/// Opens a note on a page of its own, to write in.
pub(crate) fn open(s: &mut Molly, key: BoardKey, id: CardId) {
    if !s.board(key).and_then(|b| b.get(id)).is_some_and(|c| matches!(c.kind, Kind::Note { .. })) {
        return;
    }
    cards::finish_editing(s, key);
    // Left without a word, it went.
    if s.board(key).is_none_or(|b| b.get(id).is_none()) {
        return;
    }
    let ui = s.boards.entry(key).or_default();
    ui.let_go();
    (ui.selected, ui.cursor, ui.paper) = ([id].into(), Some(id), Some(id));
    cards::start_editing(s, key, id);
}

/// `open`, for the one note that's selected.
pub(crate) fn open_selected(s: &mut Molly, key: BoardKey, _: &mut Tx) {
    if let Some(id) = s.boards.get(&key).and_then(|ui| ui.selected.first().copied().filter(|_| ui.selected.len() == 1))
    {
        open(s, key, id);
    }
}

/// Goes back to the board, with the note selected and in sight.
pub(crate) fn close(s: &mut Molly, key: BoardKey, tx: &mut Tx) {
    let Some(id) = s.boards.get_mut(&key).and_then(|ui| ui.paper.take()) else { return };
    // A note without a word goes when it's left, as it does on the board.
    cards::take_up(s, key, id);
    cards::finish_editing(s, key);
    input::show_card(s, key, id, tx);
    s.pending_focus = Some(CANVAS);
}

#[cfg(test)]
#[path = "paper_tests.rs"]
mod tests;
