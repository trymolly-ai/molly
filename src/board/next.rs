//! The next thing: a plus stands on each free side of what's selected. A press on one puts another
//! of the same kind there with an arrow to it, ready to write in, so a flow is drawn without going
//! back to the tools. Dragged, it leads the arrow to something, or to where the next one goes.

use std::collections::BTreeSet;

use rune::{Drag, El, Key, Side, Tx, el, icon};

use super::input::{self, Gesture, Hit, Tool};
use super::model::{
    ARROW_GAP, Author, Board, Card, CardId, End, GAP, Heads, Kind, MAX_CARDS, Tone, contains, overlaps, snap,
};
use super::{BoardKey, BoardUi, cards, design, view, wire};
use crate::state::Molly;
use crate::{icons, theme};

/// How large a plus is, how far its middle is from the side it stands by, and how near to that a
/// press takes hold of it, in points on the page.
const SIZE: f32 = 20.0;
const OUT: f32 = 20.0;
const NEAR: f32 = 12.0;
/// Each side, the key that goes that way, and where a plus there says what it does: away from what
/// it stands by.
const SIDES: [([i8; 2], &str, Side); 4] =
    [([1, 0], "→", Side::Right), ([0, 1], "↓", Side::Bottom), ([-1, 0], "←", Side::Left), ([0, -1], "↑", Side::Top)];

/// What the next thing after `c` is, before there's anything on it: another of what draws a flow,
/// and a note after anything else. Its corner is still where `c` has it.
fn after(c: &Card) -> Card {
    let kind = match &c.kind {
        Kind::Shape { form, .. } => Kind::Shape { form: *form, text: String::new() },
        Kind::Text { size, .. } => Kind::Text { text: String::new(), size: *size },
        Kind::Design { .. } => Kind::Design { page: None, title: String::new(), was: Vec::new() },
        _ => Kind::note(""),
    };
    let [w, h] = match (&c.kind, input::first_size(&kind)) {
        (Kind::Shape { .. } | Kind::Design { .. }, _) => [c.w, c.h],
        (Kind::Note { .. }, [_, h]) => [c.w, cards::natural_height(&kind, c.w).unwrap_or(h)],
        (_, size) => size,
    };
    let tone = if kind.takes_tone() { c.tone } else { Tone::Plain };
    Card { id: 0, x: c.x, y: c.y, w, h, by: Author::You, tone, kind }
}

/// The one thing that's selected, if something can come after it.
fn lone<'a>(board: &'a Board, ui: &BoardUi) -> Option<&'a Card> {
    let id = ui.selected.first().filter(|_| ui.selected.len() == 1)?;
    board.get(*id).filter(|c| c.kind.takes_room() && !c.kind.is_group())
}

/// What the next thing after the selection would be called.
pub(crate) fn noun(board: &Board, ui: &BoardUi) -> Option<&'static str> {
    let next = after(lone(board, ui)?);
    Some(if matches!(next.kind, Kind::Text { .. }) { "text" } else { input::noun([&next]) })
}

/// Where the middle of the plus on one side of `c` is, on the board.
fn beside(c: &Card, side: [i8; 2], scale: f32) -> [f32; 2] {
    let [x, y] = c.middle();
    [x + f32::from(side[0]) * (c.w / 2.0 + OUT / scale), y + f32::from(side[1]) * (c.h / 2.0 + OUT / scale)]
}

/// The sides of what's selected that have a plus, and where it is on the board: those where there's
/// room for it, and the selection's keys, other things and arrows leave it alone.
pub(crate) fn sides(board: &Board, ui: &BoardUi) -> Vec<([i8; 2], [f32; 2])> {
    let still = matches!(ui.gesture, Gesture::Idle | Gesture::Press { new: false, .. })
        && ui.editing.is_none()
        && ui.inside.is_none()
        && !ui.away;
    let scale = ui.zoom.scale();
    if !still || ui.tool != Tool::Select || scale < cards::FAR {
        return Vec::new();
    }
    let Some(c) = lone(board, ui) else { return Vec::new() };
    let keys = view::keys_rect(board, ui);
    let r = SIZE / 2.0 / scale;
    let wires = board.wires();
    let own: Vec<wire::Wire> = board.cards.iter().filter_map(|a| wires.of(a, Card::rect)).collect();
    SIDES
        .into_iter()
        .map(|(side, ..)| (side, beside(c, side, scale)))
        .filter(|(_, at)| {
            let own_room = [at[0] - r, at[1] - r, 2.0 * r, 2.0 * r];
            !keys.is_some_and(|keys| overlaps(keys, own_room))
                && !board
                    .cards
                    .iter()
                    .any(|o| o.id != c.id && o.kind.takes_room() && !o.kind.is_group() && overlaps(o.rect(), own_room))
                && !own.iter().any(|w| w.far(*at) < r)
        })
        .collect()
}

/// The plus under a point of the board.
pub(super) fn hit(board: &Board, ui: &BoardUi, at: [f32; 2]) -> Option<Hit> {
    let near = NEAR / ui.zoom.scale();
    let (side, _) = sides(board, ui).into_iter().find(|(_, p)| (p[0] - at[0]).hypot(p[1] - at[1]) <= near)?;
    Some(Hit::Next(lone(board, ui)?.id, side))
}

/// What an arrow is being led out of.
pub(crate) fn from(ui: &BoardUi) -> Option<CardId> {
    if let Gesture::Lead { id, .. } = ui.gesture { Some(id) } else { None }
}

/// What's led out of a plus, as it would be if it were let go now: the next thing, unless the arrow
/// has come to something that's there already, and the arrow. `None` back where it began.
pub(crate) fn led(board: &Board, ui: &BoardUi) -> Option<(Option<Card>, Card)> {
    let Gesture::Lead { id, to, .. } = &ui.gesture else { return None };
    let (from, now) = (board.get(*id)?, ui.zoom.screen_to_world(*to));
    if contains(from.rect(), now) {
        return None;
    }
    if let on @ End::Card(_) = input::end_at(board, now) {
        return Some((None, arrow(*id, on)));
    }
    let next = after(from);
    let next = Card { x: snap(now[0] - next.w / 2.0), y: snap(now[1] - next.h / 2.0), ..next };
    (!overlaps(next.rect(), from.rect())).then(|| (Some(next), arrow(*id, End::Card(0))))
}

fn arrow(from: CardId, to: End) -> Card {
    let kind = Kind::Arrow { from: End::Card(from), to, text: String::new(), heads: Heads::End };
    Card { id: 0, x: 0.0, y: 0.0, w: 0.0, h: 0.0, by: Author::You, tone: Tone::Plain, kind }
}

/// `next` on one side of `c`, level with it, and past whatever is there already: what comes after
/// one thing twice stands in a line of its own.
fn placed(board: &Board, c: &Card, next: Card, side: [i8; 2]) -> Card {
    let along = usize::from(side[0] == 0);
    let cross = 1 - along;
    let ([w, h], own) = ([next.w, next.h], c.rect());
    let mut at = [own[0] + (own[2] - w) / 2.0, own[1] + (own[3] - h) / 2.0];
    at[along] =
        if side[along] > 0 { own[along] + own[along + 2] + ARROW_GAP } else { own[along] - ARROW_GAP - [w, h][along] };
    let around: BTreeSet<CardId> = std::iter::successors(board.group_of(c.id), |&g| board.group_of(g)).collect();
    let taken: Vec<[f32; 4]> =
        board.cards.iter().filter(|o| o.kind.takes_room() && !around.contains(&o.id)).map(Card::rect).collect();
    // Each one in the way is passed once at most.
    for _ in 0..taken.len() {
        let room = [at[0] - GAP + 1.0, at[1] - GAP + 1.0, w + 2.0 * GAP - 2.0, h + 2.0 * GAP - 2.0];
        let Some(past) = taken.iter().filter(|r| overlaps(**r, room)).map(|r| r[cross] + r[cross + 2]).reduce(f32::max)
        else {
            break;
        };
        at[cross] = past + GAP;
    }
    Card { x: at[0], y: at[1], ..next }
}

/// Puts the next thing on one side of `from`, in the same group.
pub(super) fn add(s: &mut Molly, key: BoardKey, from: CardId, side: [i8; 2], tx: &mut Tx) {
    let Some((board, c)) = s.board(key).and_then(|b| Some((b, b.get(from)?))) else { return };
    let next = placed(board, c, after(c), side);
    let group = board.group_of(from);
    put(s, key, from, next, group, tx);
}

/// Puts what was led out of a plus on the board.
pub(super) fn let_go(s: &mut Molly, key: BoardKey, from: CardId, led: (Option<Card>, Card), tx: &mut Tx) {
    match led {
        (Some(next), _) => put(s, key, from, next, None, tx),
        (None, arrow) => {
            let made =
                s.edit_board(key, Author::You, "Add arrow", |b| b.add(arrow.kind, [0.0; 4], Author::You)).flatten();
            if made.is_none() {
                s.notify(input::FULL);
            }
        }
    }
}

fn put(s: &mut Molly, key: BoardKey, from: CardId, next: Card, group: Option<CardId>, tx: &mut Tx) {
    let is_design = matches!(next.kind, Kind::Design { .. });
    let made = s
        .edit_board(key, Author::You, input::adds(&next.kind), |b| {
            if b.cards.len() + 2 > MAX_CARDS {
                return None;
            }
            let id = b.add(next.kind, [next.x, next.y, next.w, next.h], Author::You)?;
            if let Some(c) = b.get_mut(id) {
                c.tone = next.tone;
            }
            if let Some(group) = group {
                b.put_in(id, group, Some([next.x, next.y]));
            }
            b.add(arrow(from, End::Card(id)).kind, [0.0; 4], Author::You);
            Some(id)
        })
        .flatten();
    let Some(id) = made else { return s.notify(input::FULL) };
    if is_design {
        design::begin(s, key, id, tx);
    } else {
        input::write_new(s, key, id, tx);
    }
}

/// ⌘ and an arrow key: the next thing that way.
pub(super) fn key(s: &mut Molly, key: BoardKey, way: &Key, tx: &mut Tx) -> bool {
    let side = match way {
        Key::Left => [-1, 0],
        Key::Right => [1, 0],
        Key::Up => [0, -1],
        _ => [0, 1],
    };
    let from = s.board(key).zip(s.boards.get(&key)).and_then(|(board, ui)| lone(board, ui)).map(|c| c.id);
    let Some(from) = from else { return false };
    add(s, key, from, side, tx);
    true
}

/// Whether a press is the second of a double one on a plus, which already did what it does.
pub(super) fn again(ui: &BoardUi, d: &Drag) -> bool {
    d.clicks > 1 && ui.plus_at.is_some_and(|at| same_spot(at, d.window_point()))
}

/// Whether two presses in the window are on the same plus.
pub(super) fn same_spot(a: [f32; 2], b: [f32; 2]) -> bool {
    (a[0] - b[0]).hypot(a[1] - b[1]) <= NEAR
}

/// Whether the pluses of the last build are still those there should be, now the page has moved.
pub(super) fn serves(board: &Board, ui: &BoardUi) -> bool {
    sides(board, ui).iter().map(|(side, _)| *side).eq(ui.nexts.borrow().iter().copied())
}

/// The pluses, where they stand on the board.
pub(super) fn keys(board: &Board, ui: &BoardUi, scale: f32, mc: &theme::MollyColors) -> Vec<El> {
    let shown = sides(board, ui);
    *ui.nexts.borrow_mut() = shown.iter().map(|(side, _)| *side).collect();
    let Some(noun) = noun(board, ui) else { return Vec::new() };
    let size = SIZE / scale;
    shown
        .into_iter()
        .map(|(side, [x, y])| {
            let n = SIDES.iter().position(|(s, ..)| *s == side).unwrap_or_default();
            el().key(format!("board-next-{n}"))
                .absolute(x - size / 2.0, y - size / 2.0)
                .size(size, size)
                .center()
                .radius(theme::RADIUS_FULL)
                .fill(mc.popover_bg)
                .border(1.0 / scale, mc.pick_edge)
                .hover(mc.hover)
                .press(mc.press)
                .help(format!("Add next {noun}, or drag an arrow"))
                .help_keys(crate::keys::caps(&["⌘", SIDES[n].1]))
                .help_side(SIDES[n].2)
                .a11y_hidden()
                .child(icon(&icons::PLUS, theme::ICON_DETAIL / scale).color(mc.text_muted))
        })
        .collect()
}

#[cfg(test)]
#[path = "next_tests.rs"]
mod tests;
