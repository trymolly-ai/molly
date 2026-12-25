//! What the pointer and the keyboard do on a board.
//!
//! One pane takes every press and finds the card under it itself, so a drag lives through
//! whatever happens to the card it began on: the agent can take the card away, and the page can
//! zoom. Nothing on the board changes until a drag is let go, and then once.

use std::collections::BTreeSet;
use std::path::{Path, PathBuf};

use rune::{Drag, Key, KeyEvent, MagnifyEvent, Mods, Phase, PointerButton, PointerEvent, TextEdit, Tx, WheelEvent};
use rune_kit::zoom_pan::{DRAG_THRESHOLD, ZOOM_STEP, ZoomPanKeyAction, decode_zoom_pan_key};

use super::cards::{chat, page};
use super::model::{
    Author, Board, Card, CardId, End, Form, GAP, GRID, GROUP_HEAD, Heads, Kind, Lay, Layout, MAX_W, MIN_H, MIN_W,
    NOTE_W, TextSize, Tone, View, Wires, bounds, contains, overlaps, snap,
};
use super::{BoardKey, BoardUi, arrive, cards, design, next, view, wire};
use crate::design::live::{self, Inside};
use crate::drafts::Draft;
use crate::state::{Molly, Overlay, RailTab};
use crate::thread::{Attachment, ContextKind, ContextRef};

pub(super) const FULL: &str = "This board is full. Delete something to add more.";
/// The pane the board is drawn in. The board's keys work while it has focus.
pub(crate) const CANVAS: &str = "board-canvas";
/// How near a card's side a press takes hold of the side, in points on the page.
pub(crate) const EDGE: f32 = 4.0;
/// A card drawn smaller than this has no sides to take hold of: there'd be no card left between.
pub(crate) const SLIGHT: f32 = 48.0;
/// How near the page's edge a drag starts to scroll it, and how fast at that distance past it.
const BAND: f32 = 32.0;
const PACE: f32 = 600.0;
/// A new group's size, and the most a new picture takes across or down.
const GROUP: [f32; 2] = [400.0, 280.0];
const PICTURE: f32 = 320.0;
/// A shape's size when it's put down with a click.
const SHAPE: [f32; 2] = [160.0, 96.0];
/// Where a note's words begin, from its corner.
const WORDS: [f32; 2] = [12.0, 20.0];
/// How near a line, or an arrow's end, a press takes hold of it, in points on the page.
const LINE: f32 = 6.0;
const HANDLE: f32 = 9.0;
/// How near to in line with something a drag has to be to go there, in points on the page.
const PULL: f32 = 6.0;
/// How long the ends of an even gap's mark are, in points on the page.
const EVEN: f32 = 8.0;
/// How far in from a group's side an arrow still holds on to the group rather than to a point
/// inside it.
const RIM: f32 = 12.0;

/// What the pointer makes on the page. Once it's made, the pointer selects and moves again; only
/// the pen stays in hand.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) enum Tool {
    #[default]
    Select,
    Text,
    Shape(Form),
    Arrow,
    Pen,
}

/// What lies under a point of the page.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) enum Hit {
    Page,
    Card(CardId),
    /// A group's name, large over it from far away.
    Name(CardId),
    /// A card's side or corner: which way it faces, across and down.
    Edge(CardId, [i8; 2]),
    /// An end of the selected arrow: whether it's the one it points at.
    End(CardId, bool),
    /// The plus on one side of the selected thing, which puts the next one there.
    Next(CardId, [i8; 2]),
}

impl Hit {
    fn card(self) -> Option<CardId> {
        match self {
            Hit::Page => None,
            Hit::Card(id) | Hit::Name(id) | Hit::Edge(id, _) | Hit::End(id, _) | Hit::Next(id, _) => Some(id),
        }
    }
}

/// What a press on the board is doing until it's let go. `at` is where it took hold, on the
/// board; `to` is where the pointer is now, on the page.
#[derive(Clone, Debug, Default, PartialEq)]
pub(crate) enum Gesture {
    #[default]
    Idle,
    /// Down, and still a click. `new`: the press itself selected the card.
    Press {
        on: Hit,
        at: [f32; 2],
        new: bool,
    },
    Pan {
        from: View,
        gone: [f32; 2],
    },
    /// `lead` is the card in hand: it lands on the grid, and the rest keep their places to it.
    /// `tied`: an arrow runs from one of them to something that stays. `copy`: they stay too, and
    /// copies go.
    Move {
        ids: BTreeSet<CardId>,
        lead: CardId,
        at: [f32; 2],
        to: [f32; 2],
        since: Option<f64>,
        tied: bool,
        copy: bool,
    },
    Size {
        id: CardId,
        side: [i8; 2],
        at: [f32; 2],
        to: [f32; 2],
        since: Option<f64>,
    },
    /// Drawing a box around cards, `adds` to the ones selected before it.
    Pick {
        had: BTreeSet<CardId>,
        adds: bool,
        at: [f32; 2],
        to: [f32; 2],
        since: Option<f64>,
    },
    /// Drawing what the tool in hand makes.
    Draw {
        at: [f32; 2],
        to: [f32; 2],
        since: Option<f64>,
    },
    /// The pen's way so far, on the board.
    Ink {
        points: Vec<[f32; 2]>,
    },
    /// Leading an arrow's end somewhere else.
    Aim {
        id: CardId,
        last: bool,
        to: [f32; 2],
        since: Option<f64>,
    },
    /// Leading an arrow out of the plus beside a card (`next::led`).
    Lead {
        id: CardId,
        to: [f32; 2],
        since: Option<f64>,
    },
}

impl Gesture {
    /// The press has become something, so what only fits a still page steps aside.
    pub fn moving(&self) -> bool {
        !matches!(self, Gesture::Idle | Gesture::Press { .. })
    }

    /// What's in hand, being moved or pulled wider.
    pub fn holds(&self) -> BTreeSet<CardId> {
        match self {
            Gesture::Move { ids, copy: false, .. } => ids.clone(),
            Gesture::Size { id, .. } => BTreeSet::from([*id]),
            _ => BTreeSet::new(),
        }
    }
}

/// Whether a file is a picture, which shows itself and keeps its shape.
pub(crate) fn is_picture(path: &str) -> bool {
    let ext = Path::new(path).extension().map(|e| e.to_string_lossy().to_ascii_lowercase());
    matches!(ext.as_deref(), Some("png" | "jpg" | "jpeg" | "gif" | "webp"))
}

/// Which of a card's sides can be pulled: across, and down.
pub(crate) fn pulls(kind: &Kind) -> [bool; 2] {
    match kind {
        Kind::Group { .. } | Kind::Shape { .. } | Kind::Drawing { .. } | Kind::Design { .. } | Kind::Chat { .. } => {
            [true, true]
        }
        Kind::File { path } => [true, is_picture(path)],
        Kind::Arrow { .. } | Kind::Ink { .. } | Kind::Later(_) => [false, false],
        _ => [true, false],
    }
}

/// The one arrow that's selected, whose ends can be taken hold of.
pub(crate) fn lone_arrow<'a>(board: &'a Board, ui: &BoardUi) -> Option<(&'a Card, wire::Wire)> {
    let card = ui.selected.first().filter(|_| ui.selected.len() == 1).and_then(|&id| board.get(id))?;
    Some((card, board.wire(card, Card::rect)?))
}

pub(crate) fn hit(board: &Board, ui: &BoardUi, page: [f32; 2]) -> Hit {
    let (at, scale) = (ui.zoom.screen_to_world(page), ui.zoom.scale());
    let near = EDGE / scale;
    if let Some((c, w)) = lone_arrow(board, ui) {
        let far = |p: [f32; 2]| (p[0] - at[0]).hypot(p[1] - at[1]) * scale;
        let (first, last) = (far(w.0[0]), far(w.0[3]));
        if first.min(last) <= HANDLE {
            return Hit::End(c.id, last <= first);
        }
    }
    if let Some(plus) = next::hit(board, ui, at) {
        return plus;
    }
    if let Some(id) = ui.far.borrow().at(board, at) {
        return Hit::Name(id);
    }
    let wires = board.wires();
    for c in board.cards.iter().rev() {
        let [x, y, w, h] = c.rect();
        let reach = LINE / scale;
        match &c.kind {
            Kind::Arrow { text, .. } => {
                let Some(wire) = wires.of(c, Card::rect) else { continue };
                let words = !text.trim().is_empty() && contains(page::label_rect(text, &wire), at);
                if words || wire.far(at) <= reach {
                    return Hit::Card(c.id);
                }
                continue;
            }
            Kind::Ink { path } => {
                let inside = contains([x - reach, y - reach, w + 2.0 * reach, h + 2.0 * reach], at);
                if inside && wire::far(&page::ink_points(path), [at[0] - x, at[1] - y]) <= reach {
                    return Hit::Card(c.id);
                }
                continue;
            }
            _ => {}
        }
        // A design is held by its name too, over it.
        let name = cards::design::NAME_H / scale;
        if matches!(c.kind, Kind::Design { .. })
            && contains([x, y - name, w, name - near], at)
            && (ui.selected.contains(&c.id) || cards::design::names(board, c, scale))
        {
            return Hit::Card(c.id);
        }
        if !contains([x - near, y - near, w + 2.0 * near, h + 2.0 * near], at) {
            continue;
        }
        let side = |pulls: bool, from: f32, len: f32| {
            if !pulls || len * scale < SLIGHT {
                0
            } else if from <= near {
                -1
            } else if from >= len - near {
                1
            } else {
                0
            }
        };
        let [across, down] = pulls(&c.kind);
        let side = [side(across, at[0] - x, w), side(down, at[1] - y, h)];
        if side != [0, 0] {
            return Hit::Edge(c.id, side);
        }
        if contains(c.rect(), at) {
            return Hit::Card(c.id);
        }
    }
    Hit::Page
}

/// Whether a point is where a group is only page: under its title, inside it.
fn in_body(c: &Card, at: [f32; 2]) -> bool {
    c.kind.is_group() && at[1] - c.y > GROUP_HEAD
}

/// Whether a box drawn on the board takes a card in. A group counts once the box holds all of
/// it, so what's in it can be picked by itself.
fn touches(wires: &Wires, c: &Card, around: [f32; 4]) -> bool {
    let [x, y, w, h] = c.rect();
    match &c.kind {
        Kind::Group { .. } => contains(around, [x, y]) && contains(around, [x + w, y + h]),
        Kind::Arrow { .. } => {
            wires.of(c, Card::rect).is_some_and(|w| wire::crosses(&w.points().collect::<Vec<_>>(), around))
        }
        Kind::Ink { path } => {
            overlaps(around, c.rect())
                && wire::crosses(&page::ink_points(path), [around[0] - x, around[1] - y, around[2], around[3]])
        }
        _ => overlaps(around, c.rect()),
    }
}

/// Whether all of a card moves when `ids` do. An arrow follows what it joins.
pub(crate) fn goes_along(c: &Card, ids: &BTreeSet<CardId>) -> bool {
    let Kind::Arrow { from, to, .. } = c.kind else { return ids.contains(&c.id) };
    [from, to].into_iter().all(|end| ids.contains(&end.card().unwrap_or(c.id)))
}

/// Whether an arrow runs from what's among `ids` to what isn't.
fn tied(board: &Board, ids: &BTreeSet<CardId>) -> bool {
    board.cards.iter().any(|c| {
        let Kind::Arrow { from, to, .. } = c.kind else { return false };
        let moves = |end: End| ids.contains(&end.card().unwrap_or(c.id));
        moves(from) != moves(to)
    })
}

/// Whether nothing moves when `ids` do: arrows between things that stay.
fn stays(board: &Board, ids: &BTreeSet<CardId>) -> bool {
    board.cards.iter().filter(|c| ids.contains(&c.id)).all(|c| {
        matches!(c.kind, Kind::Arrow { from: End::Card(from), to: End::Card(to), .. } if !ids.contains(&from) && !ids.contains(&to))
    })
}

/// Whether a card grows without changing its shape.
pub(super) fn keeps_shape(kind: &Kind) -> bool {
    matches!(kind, Kind::File { path } if is_picture(path)) || matches!(kind, Kind::Drawing { .. })
}

/// The card's place and size with one of its sides pulled by `[dx, dy]`. The side across from it
/// stays where it is. `even`: it keeps its shape, as a picture always does.
pub(crate) fn pulled(c: &Card, side: [i8; 2], by: [f32; 2], even: bool) -> [f32; 4] {
    let [x, y, w, h] = c.rect();
    let pull = |side: i8, from: f32, len: f32, by: f32, lo: f32, hi: f32| match side {
        0 => len,
        1 => (snap(from + len + by) - from).clamp(lo, hi),
        _ => (from + len - snap(from + by)).clamp(lo, hi),
    };
    let ([min_w, min_h], [max_w, max_h]) = (c.kind.least(), c.kind.most());
    let mut wide = pull(side[0], x, w, by[0], min_w, max_w);
    let least = if c.kind.is_group() { GROUP_HEAD + GAP } else { cards::least_height(&c.kind, wide) };
    let mut tall = pull(side[1], y, h, by[1], least, max_h).max(least);
    if keeps_shape(&c.kind) || even && matches!(c.kind, Kind::Shape { .. }) {
        // A picture grows by whichever of its sides was pulled further.
        let shape = h / w;
        if (tall / h - 1.0).abs() > (wide / w - 1.0).abs() {
            wide = tall / shape;
        }
        wide = wide.clamp(min_w.max(min_h / shape), max_w.min(max_h / shape).max(min_w));
        tall = wide * shape;
    } else if let Some(natural) = cards::natural_height(&c.kind, wide) {
        tall = natural;
    }
    let from = |side: i8, from: f32, was: f32, len: f32| if side < 0 { from + was - len } else { from };
    [from(side[0], x, w, wide), from(side[1], y, h, tall), wide, tall]
}

/// The card's place and size `w` wide, or as near to that as it can be. The side across from the
/// one that's pulled stays where it is, and so does its top.
fn widened(c: &Card, side: i8, w: f32) -> [f32; 4] {
    let ([min_w, min_h], [max_w, max_h]) = (c.kind.least(), c.kind.most());
    let shape = c.h / c.w;
    let (wide, tall) = if keeps_shape(&c.kind) {
        let wide = w.clamp(min_w.max(min_h / shape), max_w.min(max_h / shape).max(min_w));
        (wide, wide * shape)
    } else {
        let wide = w.clamp(min_w, max_w);
        (wide, cards::natural_height(&c.kind, wide).unwrap_or_else(|| c.h.max(cards::least_height(&c.kind, wide))))
    };
    [if side < 0 { c.x + c.w - wide } else { c.x }, c.y, wide, tall]
}

/// What's being pulled by a side, as it stands now. Pulled across, whatever is selected with it
/// gets its width; a group doesn't, since its width says what it holds.
pub(crate) fn sizing(board: &Board, ui: &BoardUi) -> Vec<(CardId, [f32; 4])> {
    let Gesture::Size { id, side, at, to, .. } = &ui.gesture else { return Vec::new() };
    let Some(card) = board.get(*id) else { return Vec::new() };
    let now = ui.zoom.screen_to_world(*to);
    let own = pulled(card, *side, [now[0] - at[0], now[1] - at[1]], ui.mods.shift);
    let along = side[0] != 0 && !card.kind.is_group() && ui.selected.contains(id);
    let rest = board
        .cards
        .iter()
        .filter(|c| along && c.id != *id && ui.selected.contains(&c.id) && !c.kind.is_group() && pulls(&c.kind)[0]);
    std::iter::once((*id, own)).chain(rest.map(|c| (c.id, widened(c, side[0], own[2])))).collect()
}

/// What an arrow drawn to `p` holds on to there: the card, or the point itself.
pub(crate) fn end_at(board: &Board, p: [f32; 2]) -> End {
    let rim = |c: &Card| {
        let [x, y, w, h] = c.rect();
        !in_body(c, p) || p[0] - x < RIM || x + w - p[0] < RIM || y + h - p[1] < RIM
    };
    let on = board
        .cards
        .iter()
        .rev()
        .find(|c| c.kind.takes_room() && contains(c.rect(), p) && (!c.kind.is_group() || rim(c)));
    on.map_or(End::At(p.map(f32::round)), |c| End::Card(c.id))
}

/// `to`, straight across or down from `from` when Shift is held.
fn straight(from: [f32; 2], to: [f32; 2], mods: Mods) -> [f32; 2] {
    match mods.shift {
        true if (to[0] - from[0]).abs() >= (to[1] - from[1]).abs() => [to[0], from[1]],
        true => [from[0], to[1]],
        false => to,
    }
}

/// The arrow whose end is being led somewhere, as it would be if it were let go now.
pub(crate) fn aiming(board: &Board, ui: &BoardUi) -> Option<Card> {
    let Gesture::Aim { id, last, to, .. } = &ui.gesture else { return None };
    let mut card = board.get(*id)?.clone();
    let held = board.wire(&card, Card::rect)?.0[if *last { 0 } else { 3 }];
    let end = end_at(board, straight(held, ui.zoom.screen_to_world(*to), ui.mods));
    let Kind::Arrow { from, to, .. } = &mut card.kind else { return None };
    if *last {
        *to = end
    } else {
        *from = end
    }
    Some(card).filter(|c| !matches!(c.kind, Kind::Arrow { from, to, .. } if from == to))
}

/// What the tool in hand is making, as it would be if it were let go now. `None` until it has
/// any size.
pub(crate) fn drawing(board: &Board, ui: &BoardUi) -> Option<Card> {
    let made = |kind: Kind, [x, y, w, h]: [f32; 4], tone| Card { id: 0, x, y, w, h, by: Author::You, tone, kind };
    if let Gesture::Ink { points } = &ui.gesture {
        let (path, r) = page::ink_from(points)?;
        return Some(made(Kind::Ink { path }, r, ui.pen));
    }
    let Gesture::Draw { at, to, .. } = &ui.gesture else { return None };
    let now = ui.zoom.screen_to_world(*to);
    if (now[0] - at[0]).hypot(now[1] - at[1]) * ui.zoom.scale() < DRAG_THRESHOLD {
        return None;
    }
    if ui.tool == Tool::Arrow {
        let (from, to) = (end_at(board, *at), end_at(board, straight(*at, now, ui.mods)));
        let mut card = made(Kind::Arrow { from, to, text: String::new(), heads: Heads::End }, [0.0; 4], Tone::Plain);
        [card.x, card.y, card.w, card.h] = board.wire(&card, Card::rect).filter(|_| from != to)?.bounds();
        return Some(card);
    }
    let kind = kind_of(ui)?;
    let (from, to) = (at.map(snap), now.map(snap));
    let least = if matches!(kind, Kind::Text { .. }) { 2.0 * MIN_H } else { kind.least()[0] };
    let mut size = [(to[0] - from[0]).abs().max(least), (to[1] - from[1]).abs().max(kind.least()[1])];
    if ui.mods.shift && matches!(kind, Kind::Shape { .. }) {
        size = [size[0].max(size[1]); 2];
    }
    if let Some(natural) = cards::natural_height(&kind, size[0]) {
        size[1] = natural;
    }
    let corner = [0, 1].map(|i| if to[i] < from[i] { from[i] - size[i] } else { from[i] });
    Some(made(kind, [corner[0], corner[1], size[0], size[1]], Tone::Plain))
}

/// What the tool in hand makes, before there are any words in it.
fn kind_of(ui: &BoardUi) -> Option<Kind> {
    match ui.tool {
        Tool::Text => Some(Kind::Text { text: String::new(), size: ui.words }),
        Tool::Shape(form) => Some(Kind::Shape { form, text: String::new() }),
        Tool::Select | Tool::Arrow | Tool::Pen => None,
    }
}

/// The box being drawn around cards, on the board.
pub(crate) fn picking(ui: &BoardUi) -> Option<[f32; 4]> {
    let Gesture::Pick { at, to, .. } = &ui.gesture else { return None };
    let now = ui.zoom.screen_to_world(*to);
    Some([at[0].min(now[0]), at[1].min(now[1]), (now[0] - at[0]).abs(), (now[1] - at[1]).abs()])
}

/// `ids` in the order they read: down the page in lines and along each line, with what a group
/// holds right after it.
pub(crate) fn reading_order(board: &Board, ids: &BTreeSet<CardId>) -> Vec<CardId> {
    let cards: Vec<&Card> = board.cards.iter().filter(|c| ids.contains(&c.id)).collect();
    let held = board.held();
    let holder = |c: &Card| held.get(&c.id).copied().filter(|g| ids.contains(g));
    let placed: Vec<(Option<CardId>, &Card)> = cards.iter().map(|c| (holder(c), *c)).collect();
    fn lay(within: Option<CardId>, placed: &[(Option<CardId>, &Card)], out: &mut Vec<CardId>) {
        let mut left: Vec<&Card> = placed.iter().filter(|(g, _)| *g == within).map(|(_, c)| *c).collect();
        left.sort_by(|a, b| a.y.total_cmp(&b.y).then(a.x.total_cmp(&b.x)).then(a.id.cmp(&b.id)));
        while let Some(first) = left.first() {
            let foot = first.y + (first.h / 2.0).min(GROUP_HEAD);
            let mut line: Vec<&Card> = left.iter().copied().take_while(|c| c.y < foot).collect();
            left.drain(..line.len());
            line.sort_by(|a, b| a.x.total_cmp(&b.x).then(a.y.total_cmp(&b.y)).then(a.id.cmp(&b.id)));
            for c in line {
                out.push(c.id);
                if c.kind.is_group() {
                    lay(Some(c.id), placed, out);
                }
            }
        }
    }
    let mut out = Vec::with_capacity(cards.len());
    lay(None, &placed, &mut out);
    out
}

/// Whether there's something to a card in a chat, where it's seen as well as read. What's empty has nothing.
fn says(c: &Card) -> bool {
    match &c.kind {
        Kind::Design { page: None, .. } | Kind::Later(_) => false,
        Kind::Group { title: text } | Kind::Text { text, .. } => !text.trim().is_empty(),
        Kind::Note { text, files, context } => !text.trim().is_empty() || !files.is_empty() || !context.is_empty(),
        _ => true,
    }
}

/// Whether the selection, with what its groups hold, has something to say in a chat.
pub(crate) fn can_say(board: &Board, ui: &BoardUi) -> bool {
    let ids = board.with_held(&ui.selected);
    board.cards.iter().any(|c| ids.contains(&c.id) && says(c))
}

/// Whether anything of the selection lies over or under something else, so that which is in front
/// shows. Groups are always behind.
pub(crate) fn can_stack(board: &Board, ui: &BoardUi) -> bool {
    let ids = board.with_held(&ui.selected);
    let wires = board.wires();
    let room = |c: &Card| wires.of(c, Card::rect).map_or(c.rect(), |wire| wire.bounds());
    let (chosen, rest): (Vec<&Card>, Vec<&Card>) =
        board.cards.iter().filter(|c| !c.kind.is_group()).partition(|c| ids.contains(&c.id));
    let rest: Vec<[f32; 4]> = rest.into_iter().map(room).collect();
    chosen.into_iter().map(room).any(|own| rest.iter().any(|&other| overlaps(own, other)))
}

/// The selected things that are in a group, and can leave it.
pub(crate) fn in_groups(board: &Board, ui: &BoardUi) -> Vec<CardId> {
    let (tops, held) = (board.tops(&ui.selected), board.held());
    board
        .cards
        .iter()
        .filter(|c| tops.contains(&c.id) && !matches!(c.kind, Kind::Arrow { .. }) && held.contains_key(&c.id))
        .map(|c| c.id)
        .collect()
}

/// What deleting the selection does. A file on disk and a chat only leave the board; what a group
/// holds goes with it.
pub(crate) fn delete_label(board: &Board, ui: &BoardUi) -> &'static str {
    let all: Vec<&Card> = board.cards.iter().filter(|c| ui.selected.contains(&c.id)).collect();
    if !all.is_empty() && all.iter().all(|c| only_shown(c)) {
        return "Remove from board";
    }
    if board.with_held(&ui.selected).len() > all.len() { "Delete with contents" } else { "Delete" }
}

/// Whether a card only shows something that's kept somewhere else.
fn only_shown(c: &Card) -> bool {
    matches!(c.kind, Kind::File { .. } | Kind::Chat { .. })
}

/// What `cards` are, in the board's words: "note" for one, "files", or "things" for a mix.
pub(crate) fn noun<'a>(cards: impl IntoIterator<Item = &'a Card>) -> &'static str {
    let mut names = cards.into_iter().map(|c| match &c.kind {
        Kind::Note { .. } => ["note", "notes"],
        Kind::File { path } if is_picture(path) => ["picture", "pictures"],
        Kind::File { .. } => ["file", "files"],
        Kind::Chat { .. } => ["chat", "chats"],
        Kind::Group { .. } => ["group", "groups"],
        Kind::Shape { .. } => ["shape", "shapes"],
        Kind::Arrow { .. } => ["arrow", "arrows"],
        Kind::Drawing { .. } => ["drawing", "drawings"],
        Kind::Design { .. } => ["design", "designs"],
        Kind::Ink { .. } => ["pen line", "pen lines"],
        Kind::Widget(_) | Kind::Text { .. } | Kind::Later(_) => ["thing", "things"],
    });
    let Some(first) = names.next() else { return "things" };
    let mut rest = names.peekable();
    if rest.peek().is_none() {
        first[0]
    } else if rest.all(|name| name == first) {
        first[1]
    } else {
        "things"
    }
}

/// The view that shows all of `rect`, never larger than life, in the room between the tools and
/// the chat box.
pub(crate) fn fitting(rect: [f32; 4], ui: &BoardUi) -> View {
    fitting_under(rect, ui, 1.0, 0.0)
}

/// `fitting` for `cards`, no nearer than `most`, with the names that stand over designs.
pub(crate) fn fitting_all<'a>(cards: impl Iterator<Item = &'a Card> + Clone, ui: &BoardUi, most: f32) -> Option<View> {
    let all = bounds(cards.clone().map(Card::rect))?;
    let v = fitting_under(all, ui, most, 0.0);
    let name = cards::design::NAME_H;
    let named = cards.clone().any(|c| matches!(c.kind, Kind::Design { .. }) && (c.y - all[1]) * v.scale < name);
    Some(if named { fitting_under(all, ui, most, name) } else { v })
}

/// `fitting`, no nearer than `most`, with `over` points clear between the tools and it.
fn fitting_under(rect: [f32; 4], ui: &BoardUi, most: f32, over: f32) -> View {
    let (room, off) = room(ui, over);
    let scale = (room[0] / rect[2].max(1.0)).min(room[1] / rect[3].max(1.0)).clamp(view::ZOOM[0], most);
    View { scale, x: rect[0] + rect[2] / 2.0, y: rect[1] + rect[3] / 2.0 + off / scale }
}

/// The room for cards in points, with `over` points clear between the tools and it, and how far its
/// middle is above the page's.
fn room(ui: &BoardUi, over: f32) -> ([f32; 2], f32) {
    let [w, h] = ui.size.get();
    let edge = (w * 0.06).clamp(24.0, 56.0);
    let (top, foot) = (edge.max(view::TOOLS_FOOT + over), ui.dock.get() + edge);
    ([w - 2.0 * edge, h - top - foot].map(|v| v.max(1.0)), (foot - top) / 2.0)
}

/// A board of words opens no smaller than this by itself: a note's are still 11 points tall.
const READS: f32 = 0.86;

/// The view a board opens with: everything on it, or its beginning where all of it would be too
/// small to read. A board that's mostly designs and pictures is looked at, so it always shows whole.
fn beginning(board: &Board, ui: &BoardUi) -> Option<View> {
    let all = fitting_all(board.cards.iter(), ui, 1.0)?;
    let pictures = board.cards.iter().filter(|c| {
        matches!(&c.kind, Kind::Design { .. } | Kind::Drawing { .. } | Kind::Widget(_))
            || matches!(&c.kind, Kind::File { path } if is_picture(path))
    });
    if all.scale >= READS || 2 * pictures.count() > board.cards.iter().filter(|c| c.kind.takes_room()).count() {
        return Some(all);
    }
    let [x, y, w, h] = board.bounds()?;
    // The card nearest the corner is in sight, however far from it that is.
    let cards = || board.cards.iter().filter(|c| c.kind.takes_room());
    let [cx, cy, ..] =
        cards().map(Card::rect).min_by(|a, b| (a[0] - x + a[1] - y).total_cmp(&(b[0] - x + b[1] - y)))?;
    let named = cards().any(|c| matches!(c.kind, Kind::Design { .. }) && (c.y - y) * READS < cards::design::NAME_H);
    let (room, off) = room(ui, if named { cards::design::NAME_H } else { 0.0 });
    // Along each side: the middle of it all where it fits, else from its start.
    let along = |from: f32, len: f32, card: f32, room: f32| {
        let room = room / READS;
        if len <= room {
            return from + len / 2.0;
        }
        (if card - from > room / 2.0 { card } else { from }) + room / 2.0
    };
    Some(View { scale: READS, x: along(x, w, cx, room[0]), y: along(y, h, cy, room[1]) + off / READS })
}

/// The view that shows `c`: words at the size they're read, from their top when they're taller
/// than the page, and anything else all at once.
fn onto(c: &Card, ui: &BoardUi) -> View {
    if let Some(v) =
        fitting_all(std::iter::once(c), ui, 1.0).filter(|v| v.scale >= 1.0 || !matches!(c.kind, Kind::Note { .. }))
    {
        return v;
    }
    let [x, y, w, _] = c.rect();
    View { scale: 1.0, x: x + w / 2.0, y: y + ui.size.get()[1] / 2.0 - view::TOOLS_FOOT - GAP }
}

/// Where a board opens that hasn't been looked at in this run: on the card that was looked for,
/// else where it was left, else on everything there is, or where that begins.
pub(crate) fn first_view(board: &Board, ui: &BoardUi) -> View {
    let sought = ui.sought.and_then(|id| board.get(id)).map(|c| onto(c, ui));
    sought.or(board.view).filter(|_| !board.cards.is_empty()).or_else(|| beginning(board, ui)).unwrap_or(View {
        scale: 1.0,
        x: 0.0,
        y: ui.dock.get() / 2.0,
    })
}

/// Brings the first view into the page before anything moves it.
pub(crate) fn place(s: &mut Molly, key: BoardKey, tx: &mut Tx) {
    if s.boards.get(&key).is_some_and(|ui| ui.placed.get()) {
        return;
    }
    let Some(board) = s.board(key).cloned() else { return };
    let ui = s.boards.entry(key).or_default();
    let v = first_view(&board, ui);
    ui.look(v, tx);
    // Nothing arrived out of sight on a board that opens on everything.
    if ui.sought.take().is_none() && board.view.is_none() && fitting_all(board.cards.iter(), ui, 1.0) == Some(v) {
        ui.news.clear();
    }
}

/// The board and what it needs while Molly runs, with the first view in place.
fn at_hand<'a>(s: &'a mut Molly, key: BoardKey, tx: &mut Tx) -> Option<(&'a Board, &'a mut BoardUi)> {
    place(s, key, tx);
    s.board_and_ui(key)
}

/// Moves the page by `[dx, dy]` points. The last build still serves unless the page left what
/// it drew.
pub(crate) fn pan(s: &mut Molly, key: BoardKey, by: [f32; 2], tx: &mut Tx) {
    let Some((board, ui)) = at_hand(s, key, tx) else { return };
    let v = ui.view();
    // The page goes no further than cards can.
    let stop = |by: f32, at: f32| by.clamp((at - super::model::REACH) * v.scale, (at + super::model::REACH) * v.scale);
    // A side being pulled, or a box being drawn, is drawn anew to reach the pointer again.
    let reaches = matches!(
        ui.gesture,
        Gesture::Size { .. } | Gesture::Pick { .. } | Gesture::Draw { .. } | Gesture::Aim { .. } | Gesture::Lead { .. }
    );
    let stays = !by.iter().all(|d| d.is_finite()) || !ui.zoom.pan_by([stop(by[0], v.x), stop(by[1], v.y)], tx);
    let serves = !stays && view::follow(board, ui) && !reaches;
    if stays || serves && view::follow_element(s, key) {
        tx.live_only();
    }
}

/// Takes whatever is in hand along after the page moved or zoomed under the pointer. Shift keeps
/// it on one line, and ⌘ leaves it wherever it's put.
fn carry(board: &Board, ui: &BoardUi) {
    let Gesture::Move { ids, lead, at, to, .. } = &ui.gesture else { return };
    // The agent can take away the card in hand; the rest still follow.
    let Some(card) = board.get(*lead).or_else(|| ids.iter().find_map(|id| board.get(*id))) else { return };
    let now = ui.zoom.screen_to_world(*to);
    let by = straight([0.0; 2], [now[0] - at[0], now[1] - at[1]], ui.mods);
    if ui.mods.cmd {
        ui.moved.set(by.map(f32::round));
        ui.guide(Vec::new());
        return;
    }
    // What hasn't come yet is nothing to line up with.
    let others: Vec<[f32; 4]> = board
        .cards
        .iter()
        .filter(|c| {
            c.kind.takes_room() && !ids.contains(&c.id) && !ui.glide.hides(c.id) && overlaps(ui.seen(), c.rect())
        })
        .map(Card::rect)
        .collect();
    let all = bounds(board.cards.iter().filter(|c| ids.contains(&c.id)).map(Card::rect)).unwrap_or(card.rect());
    let mut there = [0, 1].map(|axis| {
        in_line(axis, [all[0] + by[0], all[1] + by[1], all[2], all[3]], &others, PULL / ui.zoom.scale()).map_or_else(
            || {
                let from = card.rect()[axis];
                snap(from + by[axis]) - from
            },
            |off| by[axis] + off,
        )
    });
    if ui.mods.shift {
        for i in 0..2 {
            if by[i] == 0.0 {
                there[i] = 0.0;
            }
        }
    }
    ui.moved.set(there);
    let hand = [all[0] + there[0], all[1] + there[1], all[2], all[3]];
    let lines = [guides(hand, &others), even_marks(hand, &others, EVEN / ui.zoom.scale())].concat();
    ui.guide(lines.into_iter().map(|line| line.map(|p| ui.zoom.world_to_screen(p))).collect());
}

/// What the pointer has hold of on the board: a corner of what's in hand, or the side being pulled.
pub(super) fn grip(board: &Board, ui: &BoardUi) -> Option<[f32; 2]> {
    let (id, side) = match &ui.gesture {
        Gesture::Move { lead, .. } => (lead, [-1, -1]),
        Gesture::Size { id, side, .. } => (id, *side),
        _ => return None,
    };
    let [x, y, w, h] = board.get(*id)?.rect();
    Some([if side[0] > 0 { x + w } else { x }, if side[1] > 0 { y + h } else { y }])
}

/// Keeps what the pointer has hold of under it when an agent just put it somewhere else: `was` is
/// where it had hold of it (`grip`). Let go, it's where the person has it.
pub(super) fn keep_grip(board: &Board, ui: &mut BoardUi, was: [f32; 2]) {
    let Some(now) = grip(board, ui) else { return };
    if now == was {
        return;
    }
    if let Gesture::Move { at, .. } | Gesture::Size { at, .. } = &mut ui.gesture {
        *at = [at[0] + now[0] - was[0], at[1] + now[1] - was[1]];
    }
    carry(board, ui);
}

/// How far `hand` has to go along `axis` to line up with the nearest thing: side with side,
/// middle with middle, a `GAP` from one it's beside, or as far from it as things in the same row
/// are from each other. `None` when nothing is within `reach`.
fn in_line(axis: usize, hand: [f32; 4], others: &[[f32; 4]], reach: f32) -> Option<f32> {
    let cross = 1 - axis;
    let (from, len) = (hand[axis], hand[axis + 2]);
    others
        .iter()
        .flat_map(|r| {
            let (at, long) = (r[axis], r[axis + 2]);
            let beside = hand[cross] < r[cross] + r[cross + 2] && r[cross] < hand[cross] + hand[cross + 2];
            let sides = [at - from, at + long - from - len, at + long / 2.0 - from - len / 2.0];
            let gaps = [at + long + GAP - from, at - GAP - len - from];
            sides.into_iter().chain(gaps.into_iter().filter(move |_| beside))
        })
        .chain(even(axis, hand, others).into_iter().map(|to| to - from))
        .filter(|off| off.abs() <= reach)
        .min_by(|a, b| a.abs().total_cmp(&b.abs()))
}

/// What's in a row with `hand` along `axis`, the two nearest before it and after it, nearest first.
/// Something in a group counts only for what's in there with it.
fn in_row(axis: usize, hand: [f32; 4], others: &[[f32; 4]]) -> [Vec<[f32; 4]>; 2] {
    let cross = 1 - axis;
    let middle = |r: &[f32; 4]| r[axis] + r[axis + 2] / 2.0;
    let inside =
        |a: &[f32; 4], b: &[f32; 4]| a != b && contains(*b, [a[0], a[1]]) && contains(*b, [a[0] + a[2], a[1] + a[3]]);
    let at = [hand[0] + hand[2] / 2.0, hand[1] + hand[3] / 2.0];
    let row = others
        .iter()
        .filter(|r| hand[cross] < r[cross] + r[cross + 2] && r[cross] < hand[cross] + hand[cross + 2])
        .filter(|r| !contains(**r, at) && !others.iter().any(|group| inside(r, group) && !contains(*group, at)));
    let (mut before, mut after): (Vec<[f32; 4]>, Vec<[f32; 4]>) = row.partition(|r| middle(r) < middle(&hand));
    before.sort_by(|a, b| (b[axis] + b[axis + 2]).total_cmp(&(a[axis] + a[axis + 2])));
    after.sort_by(|a, b| a[axis].total_cmp(&b[axis]));
    [before, after].map(|mut side| {
        side.truncate(2);
        side
    })
}

/// Where along `axis` `hand` would be as far from what's beside it as that is from the next, or
/// in the middle between two things.
fn even(axis: usize, hand: [f32; 4], others: &[[f32; 4]]) -> Vec<f32> {
    let [before, after] = in_row(axis, hand, others);
    let (from, to, len) = (|r: &[f32; 4]| r[axis], |r: &[f32; 4]| r[axis] + r[axis + 2], hand[axis + 2]);
    let gap = |a: &[f32; 4], b: &[f32; 4]| Some(from(b) - to(a)).filter(|gap| *gap >= 1.0);
    let between = before
        .first()
        .zip(after.first())
        .filter(|(a, b)| from(b) - to(a) - len >= 2.0)
        .map(|(a, b)| (to(a) + from(b) - len) / 2.0);
    let past = if let [near, next] = &before[..] { gap(next, near).map(|gap| to(near) + gap) } else { None };
    let ahead = if let [near, next] = &after[..] { gap(near, next).map(|gap| from(near) - gap - len) } else { None };
    [between, past, ahead].into_iter().flatten().collect()
}

/// A mark in each of the even gaps `hand` stands by: a line across it between two ends `end` long.
fn even_marks(hand: [f32; 4], others: &[[f32; 4]], end: f32) -> Vec<[[f32; 2]; 2]> {
    let mut lines = Vec::new();
    for axis in 0..2 {
        let cross = 1 - axis;
        let [before, after] = in_row(axis, hand, others);
        // From left to right or top to bottom, with `hand` where it stands.
        let row: Vec<[f32; 4]> = before.into_iter().rev().chain([hand]).chain(after).collect();
        let gaps: Vec<f32> = row.windows(2).map(|two| two[1][axis] - two[0][axis] - two[0][axis + 2]).collect();
        let own = |n: usize| row[n] == hand || row[n + 1] == hand;
        let same = |a: usize, b: usize| gaps[a] >= 1.0 && (gaps[a] - gaps[b]).abs() < 0.5;
        for (n, two) in row.windows(2).enumerate() {
            let [left, right] = [n.checked_sub(1), Some(n + 1).filter(|&m| m < gaps.len())];
            if ![left, right].into_iter().flatten().any(|m| (own(n) || own(m)) && same(n, m)) {
                continue;
            }
            // Its ends stand clear of the sides they'd be lost against.
            let clear = (end / 2.0).min(gaps[n] / 4.0);
            let [a, b] = [two[0][axis] + two[0][axis + 2] + clear, two[1][axis] - clear];
            let (lo, hi) = (
                two[0][cross].max(two[1][cross]),
                (two[0][cross] + two[0][cross + 2]).min(two[1][cross] + two[1][cross + 2]),
            );
            let at = (hand[cross] + hand[cross + 2] / 2.0).clamp(lo.min(hi), hi.max(lo));
            let line = |from: [f32; 2], to: [f32; 2]| {
                if axis == 0 { [from, to] } else { [[from[1], from[0]], [to[1], to[0]]] }
            };
            lines.extend([
                line([a, at], [b, at]),
                line([a, at - end / 2.0], [a, at + end / 2.0]),
                line([b, at - end / 2.0], [b, at + end / 2.0]),
            ]);
        }
    }
    lines
}

/// The lines on the board that `hand` shares with `others`, each as long as all it joins.
fn guides(hand: [f32; 4], others: &[[f32; 4]]) -> Vec<[[f32; 2]; 2]> {
    let mut lines = Vec::new();
    let whole: Vec<[f32; 4]> =
        others.iter().copied().filter(|r| !contains(*r, [hand[0], hand[1]])).chain([hand]).collect();
    for axis in 0..2 {
        let cross = 1 - axis;
        let shared = |k: f32| {
            let at = hand[axis] + hand[axis + 2] * k;
            let on = others.iter().filter(|r| (r[axis] + r[axis + 2] * k - at).abs() < 0.5);
            let (lo, hi) = on.fold((f32::INFINITY, f32::NEG_INFINITY), |(lo, hi), r| {
                (lo.min(r[cross]), hi.max(r[cross] + r[cross + 2]))
            });
            (lo <= hi).then(|| (at, lo.min(hand[cross]), hi.max(hand[cross] + hand[cross + 2])))
        };
        let sides = [shared(0.0), shared(1.0)];
        // Its sides say it better than its middle does.
        let middle = if sides.iter().any(Option::is_some) { None } else { shared(0.5) };
        for (at, lo, hi) in sides.into_iter().chain([middle]).flatten() {
            // Between the things it joins, never through what's on them.
            let mut inside: Vec<[f32; 2]> = whole
                .iter()
                .filter(|r| r[axis] + 1.0 < at && at < r[axis] + r[axis + 2] - 1.0)
                .map(|r| [r[cross], r[cross] + r[cross + 2]])
                .collect();
            inside.sort_by(|a, b| a[0].total_cmp(&b[0]));
            let mut from = lo;
            for [a, b] in inside.into_iter().chain([[hi, hi]]) {
                let to = a.min(hi);
                if to - from > 0.5 {
                    lines.push(if axis == 0 { [[at, from], [at, to]] } else { [[from, at], [to, at]] });
                }
                from = from.max(b);
            }
        }
    }
    lines
}

pub(crate) fn wheel(s: &mut Molly, key: BoardKey, e: WheelEvent, tx: &mut Tx) -> bool {
    if !(e.mods.ctrl || e.mods.cmd) {
        pan(s, key, [e.dx, e.dy], tx);
    } else if let Some((_, ui)) = at_hand(s, key, tx) {
        ui.zoom.handle_wheel(e, tx);
    }
    if let Some((board, ui)) = at_hand(s, key, tx) {
        carry(board, ui);
    }
    true
}

pub(crate) fn magnify(s: &mut Molly, key: BoardKey, e: MagnifyEvent, tx: &mut Tx) -> bool {
    let Some((board, ui)) = at_hand(s, key, tx) else { return false };
    ui.zoom.handle_magnify(e, tx);
    carry(board, ui);
    true
}

/// Looks at the selection, or at everything when nothing is selected.
pub(crate) fn fit_selected(s: &mut Molly, key: BoardKey, tx: &mut Tx) {
    let Some((board, ui)) = at_hand(s, key, tx) else { return };
    if ui.size.get() == [0.0; 2] {
        // A board nobody has opened yet has no size to fit things to: it opens on them instead.
        ui.sought = ui.selected.first().copied();
        ui.placed.set(false);
        return;
    }
    match fitting_all(board.cards.iter().filter(|c| ui.selected.contains(&c.id)), ui, 1.0) {
        Some(v) => arrive::go(ui, v, tx),
        None => fit(s, key, tx),
    }
}

/// Zooms to `scale` with the middle of the page where it is.
pub(crate) fn zoom_to(s: &mut Molly, key: BoardKey, scale: f32, tx: &mut Tx) {
    let Some((board, ui)) = at_hand(s, key, tx) else { return };
    let [w, h] = ui.size.get();
    ui.zoom.zoom_at(scale, [w / 2.0, (h - ui.dock.get()) / 2.0], tx);
    carry(board, ui);
}

/// `zoom_to` one step larger, or smaller.
pub(crate) fn zoom_by(s: &mut Molly, key: BoardKey, closer: bool, tx: &mut Tx) {
    let Some(scale) = s.boards.get(&key).map(|ui| ui.zoom.scale()) else { return };
    zoom_to(s, key, if closer { scale * ZOOM_STEP } else { scale / ZOOM_STEP }, tx);
}

/// Shows the whole board.
pub(crate) fn fit(s: &mut Molly, key: BoardKey, tx: &mut Tx) {
    let Some((board, ui)) = at_hand(s, key, tx) else { return };
    let v = fitting_all(board.cards.iter(), ui, 1.0).unwrap_or(View { scale: 1.0, x: 0.0, y: ui.dock.get() / 2.0 });
    arrive::go(ui, v, tx);
}

/// Moves the page the least that shows `rect`, or shows where it begins when it's too large.
pub(crate) fn reveal(ui: &mut BoardUi, rect: [f32; 4], tx: &mut Tx) {
    let ([x, y, w, h], scale) = (ui.seen(), ui.zoom.scale());
    let edge = GAP / scale;
    let by = |at: f32, room: f32, from: f32, len: f32| {
        let (lo, hi) = (from - edge - at, from + len + edge - (at + room));
        if lo < 0.0 || len + 2.0 * edge > room { lo } else { hi.max(0.0) }
    };
    let [dx, dy] = [by(x, w, rect[0], rect[2]), by(y, h, rect[1], rect[3])];
    if [dx, dy] != [0.0, 0.0] {
        ui.zoom.pan_by([-dx * scale, -dy * scale], tx);
    }
}

/// Shows what the agent did out of sight.
pub(crate) fn show_news(s: &mut Molly, key: BoardKey, tx: &mut Tx) {
    let Some((board, ui)) = at_hand(s, key, tx) else { return };
    let ids: BTreeSet<CardId> = std::mem::take(&mut ui.news).into_keys().collect();
    let Some(v) = fitting_all(board.cards.iter().filter(|c| ids.contains(&c.id)), ui, ui.zoom.scale().min(1.0)) else {
        return;
    };
    arrive::go(ui, v, tx);
}

// The pointer.

pub(crate) fn drag(s: &mut Molly, key: BoardKey, d: &Drag, tx: &mut Tx) {
    match d.phase {
        Phase::Down if tx.button() == PointerButton::Middle => hold_page(s, key, tx),
        Phase::Down if s.boards.get(&key).is_some_and(|ui| next::again(ui, d)) => tx.live_only(),
        Phase::Down => press(s, key, [d.x, d.y], d.press_mods(), tx),
        Phase::Move => travel(s, key, d, tx),
        Phase::Up => release(s, key, d, tx),
    }
}

/// Takes hold of the page itself, whatever is under the pointer.
fn hold_page(s: &mut Molly, key: BoardKey, tx: &mut Tx) {
    let Some((_, ui)) = at_hand(s, key, tx) else { return };
    ui.gesture = Gesture::Pan { from: ui.view(), gone: [0.0; 2] };
}

/// A press anywhere while Space is held: only the page moves.
pub(crate) fn drag_page(s: &mut Molly, key: BoardKey, d: &Drag, tx: &mut Tx) {
    if d.phase == Phase::Down { hold_page(s, key, tx) } else { drag(s, key, d, tx) }
}

/// Where on the board the pointer rests, while it does.
fn pointed(ui: &BoardUi) -> Option<[f32; 2]> {
    ui.pointer.map(|at| ui.zoom.screen_to_world(at))
}

/// Takes a tool in hand; the one already there is put away.
pub(crate) fn take_tool(s: &mut Molly, key: BoardKey, tool: Tool, tx: &mut Tx) {
    cards::finish_editing(s, key);
    let Some((_, ui)) = at_hand(s, key, tx) else { return };
    ui.tool = if ui.tool == tool { Tool::Select } else { tool };
    ui.gesture = Gesture::Idle;
    if let Tool::Shape(form) = ui.tool {
        ui.form = form;
    }
    if ui.tool != Tool::Select {
        ui.selected.clear();
    }
    tx.focus(CANVAS, false);
}

/// A press anywhere while a tool is in hand: what it makes begins there.
pub(crate) fn draw(s: &mut Molly, key: BoardKey, d: &Drag, tx: &mut Tx) {
    if d.phase != Phase::Down || tx.button() == PointerButton::Middle {
        return drag(s, key, d, tx);
    }
    cards::finish_editing(s, key);
    let Some((_, ui)) = at_hand(s, key, tx) else { return };
    ui.selected.clear();
    ui.mods = d.press_mods();
    let at = ui.zoom.screen_to_world([d.x, d.y]);
    ui.gesture = if ui.tool == Tool::Pen {
        Gesture::Ink { points: vec![at] }
    } else {
        Gesture::Draw { at, to: [d.x, d.y], since: None }
    };
    tx.focus(CANVAS, false);
}

fn press(s: &mut Molly, key: BoardKey, at: [f32; 2], mods: Mods, tx: &mut Tx) {
    let Some((board, ui)) = at_hand(s, key, tx) else { return };
    ui.arrive.stay();
    let on = hit(board, ui, at);
    let id = on.card();
    if ui.inside.is_some_and(|(inside, _)| Some(inside) != id) {
        design::step_out(s, key);
    }
    let Some((board, ui)) = at_hand(s, key, tx) else { return };
    // Inside a group is page until a click says the group is meant.
    let body = id
        .and_then(|id| board.get(id))
        .is_some_and(|c| matches!(on, Hit::Card(_)) && in_body(c, ui.zoom.screen_to_world(at)));
    if ui.editing.as_ref().is_some_and(|(writing, _)| Some(*writing) != id) {
        cards::finish_editing(s, key);
    }
    let Some((_, ui)) = at_hand(s, key, tx) else { return };
    if ui.editing.is_none() {
        tx.focus(CANVAS, false);
    }
    ui.mods = mods;
    let new = !body && id.is_some_and(|id| !ui.selected.contains(&id));
    if let Some(id) = id.filter(|_| new) {
        if !(mods.shift || mods.cmd) {
            ui.selected.clear();
        }
        ui.selected.insert(id);
    }
    ui.gesture = Gesture::Press { on, at: ui.zoom.screen_to_world(at), new };
}

fn travel(s: &mut Molly, key: BoardKey, d: &Drag, tx: &mut Tx) {
    let Some((board, ui)) = at_hand(s, key, tx) else { return };
    let page = [d.x, d.y];
    let (held, adds) = (std::mem::replace(&mut ui.mods, tx.mods()), d.press_mods().shift || d.press_mods().cmd);
    tx.instant();
    let mut began = held.alt != ui.mods.alt;
    if let Gesture::Press { on, at, .. } = ui.gesture {
        if d.dx.hypot(d.dy) < DRAG_THRESHOLD {
            tx.live_only();
            return;
        }
        began = true;
        let page_like =
            |id| board.get(id).is_some_and(|c| in_body(c, at) && (d.press_mods().shift || !ui.selected.contains(&id)));
        ui.gesture = match on {
            Hit::Card(id) if ui.editing.as_ref().is_some_and(|(writing, _)| *writing == id) => Gesture::Idle,
            Hit::Page => Gesture::Pick { had: ui.selected.clone(), adds, at, to: page, since: None },
            Hit::Card(id) if page_like(id) => {
                Gesture::Pick { had: ui.selected.clone(), adds, at, to: page, since: None }
            }
            Hit::Card(id) | Hit::Name(id) if board.get(id).is_some() => {
                ui.selected.insert(id);
                let ids = board.with_held(&ui.selected);
                Gesture::Move { tied: tied(board, &ids), ids, lead: id, at, to: page, since: None, copy: false }
            }
            Hit::Edge(id, side) if board.get(id).is_some() => Gesture::Size { id, side, at, to: page, since: None },
            Hit::End(id, last) if board.get(id).is_some() => Gesture::Aim { id, last, to: page, since: None },
            Hit::Next(id, _) if board.get(id).is_some() => Gesture::Lead { id, to: page, since: None },
            Hit::Card(_) | Hit::Name(_) | Hit::Edge(..) | Hit::End(..) | Hit::Next(..) => Gesture::Idle,
        };
    }
    if let Gesture::Pan { gone, .. } = &mut ui.gesture {
        let first = *gone == [0.0; 2];
        let by = [d.dx - gone[0], d.dy - gone[1]];
        *gone = [d.dx, d.dy];
        // The first move changes the pointer and puts the selection's keys away.
        if first {
            ui.zoom.pan_by(by, tx);
        } else {
            pan(s, key, by, tx);
        }
        return;
    }
    if let Gesture::Ink { points } = &mut ui.gesture {
        let at = ui.zoom.screen_to_world(page);
        if points.last() != Some(&at) {
            points.push(at);
        }
        return;
    }
    let alt = ui.mods.alt;
    if let Gesture::Move { copy, .. } = &mut ui.gesture {
        *copy = alt;
    }
    let scrolled = scroll_near_edge(ui, page, d.time(), tx);
    let still = !scrolled || view::follow(board, ui);
    carry(board, ui);
    let landing =
        if let Gesture::Move { ids, .. } = &ui.gesture { board.landing(ids, ui.moved.get()) } else { BTreeSet::new() };
    let lands = std::mem::replace(&mut ui.landing, landing) != ui.landing;
    match &ui.gesture {
        // Everything else is where it was: only what's in hand moves.
        Gesture::Move { tied, copy, .. } if still && !began && !lands && (!tied || *copy) => tx.live_only(),
        Gesture::Pick { had, adds, .. } => {
            let around = picking(ui).unwrap_or_default();
            let mut picked = if *adds { had.clone() } else { BTreeSet::new() };
            let wires = board.wires();
            picked.extend(board.cards.iter().filter(|c| touches(&wires, c, around)).map(|c| c.id));
            ui.selected = board.tops(&picked);
        }
        _ => {}
    }
}

/// Keeps the pointer's place, and scrolls the page while it's near an edge. Whether it scrolled.
fn scroll_near_edge(ui: &mut BoardUi, page: [f32; 2], now: f64, tx: &mut Tx) -> bool {
    let ([w, h], dock) = (ui.size.get(), ui.dock.get());
    let (Gesture::Move { to, since, .. }
    | Gesture::Size { to, since, .. }
    | Gesture::Pick { to, since, .. }
    | Gesture::Draw { to, since, .. }
    | Gesture::Aim { to, since, .. }
    | Gesture::Lead { to, since, .. }) = &mut ui.gesture
    else {
        return false;
    };
    *to = page;
    let pull = |at: f32, len: f32| {
        let over = if at < BAND {
            at - BAND
        } else if at > len - BAND {
            at - (len - BAND)
        } else {
            0.0
        };
        (over / BAND).clamp(-2.0, 2.0)
    };
    let pull = [pull(page[0], w), pull(page[1], h - dock)];
    if pull == [0.0; 2] {
        *since = None;
        return false;
    }
    let passed = since.map_or(0.0, |then| (now - then).clamp(0.0, 0.05)) as f32;
    *since = Some(now);
    tx.drag_repeat_next_frame();
    passed > 0.0 && ui.zoom.pan_by(pull.map(|p| -p * PACE * passed), tx)
}

fn release(s: &mut Molly, key: BoardKey, d: &Drag, tx: &mut Tx) {
    let Some((board, ui)) = at_hand(s, key, tx) else { return };
    let (sized, aimed, drawn, led) = (sizing(board, ui), aiming(board, ui), drawing(board, ui), next::led(board, ui));
    let gesture = std::mem::take(&mut ui.gesture);
    let moved = ui.moved.get();
    ui.moved.set([0.0; 2]);
    ui.landing.clear();
    ui.guide(Vec::new());
    if gesture.moving() {
        tx.instant();
    }
    if d.cancelled() {
        match gesture {
            Gesture::Pan { from, .. } => ui.look(from, tx),
            Gesture::Pick { had, .. } => ui.selected = had,
            _ => {}
        }
        // A card the agent took away meanwhile stays away.
        ui.selected.retain(|id| board.get(*id).is_some());
        return;
    }
    match gesture {
        Gesture::Press { on, new, .. } => click(s, key, on, new, d, tx),
        Gesture::Move { ids, copy: true, .. } if moved != [0.0; 2] => {
            let from = board.taken(&ids);
            put_copies(s, key, &from, moved, "Duplicate", tx);
        }
        Gesture::Move { ids, .. } if moved != [0.0; 2] && !stays(board, &ids) => {
            // Put down on another card it lies on top, as it did in hand.
            s.edit_board(key, Author::You, "Move", |b| {
                b.shift(&ids, moved[0], moved[1]);
                b.raise(&ids);
            });
            say_moved(s, key);
        }
        Gesture::Size { .. } => {
            s.edit_board(key, Author::You, "Resize", |b| {
                for (id, [x, y, w, h]) in sized {
                    if let Some(c) = b.get_mut(id) {
                        (c.x, c.y, c.w, c.h) = (x, y, w, h);
                    }
                }
            });
        }
        Gesture::Aim { .. } => {
            let Some(aimed) = aimed else { return };
            s.edit_board(key, Author::You, "Move arrow", |b| {
                if let Some(c) = b.get_mut(aimed.id) {
                    c.kind = aimed.kind;
                }
            });
        }
        Gesture::Lead { id, .. } => {
            if let Some(led) = led {
                next::let_go(s, key, id, led, tx);
            }
        }
        Gesture::Draw { at, .. } => put_drawn(s, key, drawn, at, tx),
        Gesture::Ink { points } => put_drawn(s, key, drawn, points[0], tx),
        _ => {}
    }
}

/// Puts what a tool made on the board: `drawn`, or after a click at `at` one of its usual size.
fn put_drawn(s: &mut Molly, key: BoardKey, drawn: Option<Card>, at: [f32; 2], tx: &mut Tx) {
    let Some(ui) = s.boards.get_mut(&key) else { return };
    let (tool, usual) = (ui.tool, kind_of(ui));
    if tool != Tool::Pen {
        ui.tool = Tool::Select;
    }
    let card = drawn.or_else(|| {
        let kind = usual?;
        let [w, h] = first_size(&kind);
        let [x, y] = match &kind {
            // The caret comes where the click was.
            Kind::Text { .. } => [(at[0] - page::ROOM[0]).round(), (at[1] - h / 2.0).round()],
            _ => [snap(at[0] - w / 2.0), snap(at[1] - h / 2.0)],
        };
        Some(Card { id: 0, x, y, w, h, by: Author::You, tone: Tone::Plain, kind })
    });
    // A click with the arrow tool joins nothing.
    let Some(Card { x, y, w, h, tone, kind, .. }) = card else { return };
    let writes = !matches!(kind, Kind::Arrow { .. } | Kind::Ink { .. });
    let made = s
        .edit_board(key, Author::You, adds(&kind), |b| {
            let id = b.add(kind, [x, y, w, h], Author::You)?;
            if let Some(c) = b.get_mut(id) {
                c.tone = tone;
            }
            Some(id)
        })
        .flatten();
    let Some(id) = made else { return s.notify(FULL) };
    if tool != Tool::Pen {
        select_only(s, key, id);
    }
    if writes {
        write_new(s, key, id, tx);
    }
    tx.instant();
}

/// What the step that puts one of these on the board is called.
pub(super) fn adds(kind: &Kind) -> &'static str {
    match kind {
        Kind::Note { .. } => "Add note",
        Kind::Text { .. } => "Add text",
        Kind::Shape { .. } => "Add shape",
        Kind::Arrow { .. } => "Add arrow",
        Kind::Design { .. } => "Add design",
        _ => "Draw",
    }
}

/// Puts the caret in something just made: its first words are the same step of Undo.
pub(super) fn write_new(s: &mut Molly, key: BoardKey, id: CardId, tx: &mut Tx) {
    write(s, key, id, tx);
    if let Some(ui) = s.boards.get_mut(&key) {
        ui.fresh = Some(id);
    }
    tx.instant();
}

fn select_only(s: &mut Molly, key: BoardKey, id: CardId) {
    if let Some(ui) = s.boards.get_mut(&key) {
        ui.selected = BTreeSet::from([id]);
    }
}

fn click(s: &mut Molly, key: BoardKey, on: Hit, new: bool, d: &Drag, tx: &mut Tx) {
    let Some((board, ui)) = at_hand(s, key, tx) else { return };
    let adds = d.press_mods().shift || d.press_mods().cmd;
    let id = on.card();
    // A press beside the words of a note being written in changes nothing about it.
    if ui.editing.as_ref().is_some_and(|(writing, _)| Some(*writing) == id) {
        return;
    }
    if let Hit::Next(from, side) = on {
        ui.plus_at = Some(d.window_point());
        return next::add(s, key, from, side, tx);
    }
    if d.clicks == 2 && !adds {
        // Where a group speaks for what's in it, that's too small to work on: this goes closer.
        let told = id.and_then(|id| ui.far.borrow().told_by(id)).and_then(|by| board.get(by));
        if let Some(v) =
            told.and_then(|group| fitting_all(std::iter::once(group), ui, 1.0)).filter(|v| v.scale > ui.zoom.scale())
        {
            ui.selected.clear();
            return arrive::go(ui, v, tx);
        }
        let at = ui.zoom.screen_to_world([d.x, d.y]);
        let title = |c: &Card| !c.kind.is_group() || at[1] - c.y <= GROUP_HEAD;
        match id.and_then(|id| board.get(id)) {
            // Its name is over it.
            Some(c) if matches!(c.kind, Kind::Design { page: Some(_), .. }) && at[1] < c.y => {
                let id = c.id;
                design::rename(s, key, id, tx)
            }
            Some(c) if title(c) => {
                let id = c.id;
                open(s, key, id, tx);
                cards::caret_at(s, key, id, at, d.window_point(), tx);
            }
            // Inside a group is as good a place to write as beside it.
            _ => new_note(s, key, Some(at), tx),
        }
        return;
    }
    match id {
        Some(_) if new => {}
        Some(id) if adds => {
            if !ui.selected.remove(&id) {
                ui.selected.insert(id);
            }
        }
        Some(id) => ui.selected = BTreeSet::from([id]),
        None if !adds => ui.selected.clear(),
        None => {}
    }
}

/// Escape, inside a design: it stays selected, and the board has the keys.
pub(crate) fn leave_design(s: &mut Molly, key: BoardKey, tx: &mut Tx) {
    design::step_out(s, key);
    tx.focus(CANVAS, false);
}

/// The menu for what's under the pointer, or for the empty page there. From the keyboard it's for
/// the selection, and stands under it.
pub(crate) fn menu(s: &mut Molly, key: BoardKey, p: PointerEvent, tx: &mut Tx) {
    cards::finish_editing(s, key);
    let Some((board, ui)) = at_hand(s, key, tx) else { return };
    ui.let_go();
    let mut on_page = [p.x, p.y];
    if tx.by_keys() {
        let ([w, h], foot) = (ui.size.get(), ui.dock.get());
        let chosen = bounds(board.cards.iter().filter(|c| ui.selected.contains(&c.id)).map(Card::rect));
        on_page = match chosen {
            Some([x, y, _, h]) => ui.zoom.world_to_screen([x, y + h]),
            None => [w / 2.0, (h - foot) / 2.0],
        };
        on_page = [on_page[0].clamp(0.0, w), on_page[1].clamp(0.0, (h - foot).max(0.0))];
    } else {
        match hit(board, ui, on_page) {
            Hit::Card(id) | Hit::Name(id) | Hit::Edge(id, _) | Hit::End(id, _) | Hit::Next(id, _)
                if !ui.selected.contains(&id) =>
            {
                ui.selected = BTreeSet::from([id])
            }
            Hit::Page => ui.selected.clear(),
            _ => {}
        }
    }
    ui.spot = Some(ui.zoom.screen_to_world(on_page));
    tx.focus(CANVAS, false);
    let at = p.window();
    s.menu_at = (at.x + on_page[0] - p.x, at.y + on_page[1] - p.y);
    s.overlay = Some(Overlay::BoardMenu);
}

// What the menus, the keys and the pointer ask for.

/// Edits a note or a group's title, opens a file or a chat, or steps into what can be used.
pub(crate) fn open(s: &mut Molly, key: BoardKey, id: CardId, tx: &mut Tx) {
    let Some(card) = s.board(key).and_then(|b| b.get(id)) else { return };
    match card.kind.clone() {
        Kind::Note { .. } | Kind::Group { .. } | Kind::Text { .. } | Kind::Shape { .. } | Kind::Arrow { .. } => {
            write(s, key, id, tx)
        }
        Kind::Design { page: Some(_), .. } => design::enter(s, key, id, Inside::Edit, tx),
        Kind::Design { page: None, .. } => tx.focus(cards::design::field_key(id), true),
        Kind::Ink { .. } | Kind::Drawing { .. } | Kind::Later(_) => {}
        Kind::File { path } => {
            if !Path::new(&path).is_file() {
                s.notify("That file isn’t there any more.");
                return;
            }
            if !s.rail.is_open() {
                s.rail.toggle();
            }
            crate::rail::select_tool(s, RailTab::Files);
            s.open_rail_file(&path);
        }
        Kind::Chat { chat } if s.threads.iter().any(|t| t.id == chat) => s.open_chat(chat),
        Kind::Chat { chat: chat::NEW } => tx.focus(chat::field_key(id), true),
        Kind::Chat { .. } => s.notify("That chat was deleted."),
        Kind::Widget(_) => tx.focus(view::card_key(id), true),
    }
}

/// Puts the caret in a note, or in a group's or a design's name.
pub(crate) fn write(s: &mut Molly, key: BoardKey, id: CardId, tx: &mut Tx) {
    cards::start_editing(s, key, id);
    let Some((board, ui)) = at_hand(s, key, tx) else { return };
    let Some(card) = board.get(id) else { return };
    ui.selected = BTreeSet::from([id]);
    let [x, y, w, h] = card.rect();
    if matches!(card.kind, Kind::Design { .. }) {
        // Its name is as large however far away it is.
        let h = cards::design::NAME_H / ui.zoom.scale();
        return reveal(ui, [x, y - h, w, h], tx);
    }
    let h = if card.kind.is_group() { GROUP_HEAD } else { h };
    // Words too small to read are too small to write.
    if ui.zoom.scale() < cards::FAR {
        ui.look(View { scale: 1.0, x: x + w / 2.0, y: y + h / 2.0 + ui.dock.get() / 2.0 }, tx);
    }
    reveal(ui, [x, y, w, h], tx);
}

/// How wide and tall a picture file shows. A camera held on its side saves the picture lying down
/// with a note to turn it, and turning by a quarter swaps the two.
fn picture_shape(path: &str) -> Option<[f32; 2]> {
    let mut file = image::ImageReader::open(path).ok()?.with_guessed_format().ok()?.into_decoder().ok()?;
    // In that note 1 to 4 keep the picture's sides where they are, and 5 to 8 swap them.
    let on_its_side = image::ImageDecoder::orientation(&mut file).is_ok_and(|turn| turn.to_exif() > 4);
    let (across, down) = image::ImageDecoder::dimensions(&file);
    let mut shape = [across, down].map(|side| side.max(1) as f32);
    if on_its_side {
        shape.reverse();
    }
    Some(shape)
}

/// How large a new card is.
pub(crate) fn first_size(kind: &Kind) -> [f32; 2] {
    match kind {
        Kind::Group { .. } => GROUP,
        Kind::Shape { .. } => SHAPE,
        Kind::Design { .. } => crate::design::DESKTOP,
        Kind::Chat { .. } => chat::SIZE,
        Kind::Text { text, size } => {
            let w = page::text_width(text, *size, MAX_W);
            [w, cards::natural_height(kind, w).unwrap_or(MIN_H)]
        }
        Kind::File { path } if is_picture(path) => {
            let [w, h] = picture_shape(path).unwrap_or([4.0, 3.0]);
            let fit = (PICTURE / w).min(PICTURE / h);
            [(w * fit).max(MIN_W), (h * fit * (MIN_W / (w * fit)).max(1.0)).max(MIN_H)]
        }
        _ => [NOTE_W, cards::natural_height(kind, NOTE_W).unwrap_or(MIN_H)],
    }
}

/// Puts new cards on the board by `near` (else in the middle of what shows), each clear of the
/// rest, as one step of Undo. They come selected. The ids of those there was room for.
pub(crate) fn put(
    s: &mut Molly,
    key: BoardKey,
    kinds: Vec<Kind>,
    near: Option<[f32; 2]>,
    what: &'static str,
    tx: &mut Tx,
) -> Vec<CardId> {
    cards::finish_editing(s, key);
    place(s, key, tx);
    let near = near.unwrap_or_else(|| s.board_middle(key));
    let asked = kinds.len();
    let ids = s
        .edit_board(key, Author::You, what, |b| {
            // Dropped in a group, it stays in the group.
            let into = b.group_at(near);
            kinds
                .into_iter()
                .filter_map(|kind| {
                    let [w, h] = first_size(&kind);
                    let [x, y] = b.free_spot_for(&kind, [w, h], near, into);
                    b.add(kind, [x, y, w, h], Author::You)
                })
                .collect::<Vec<_>>()
        })
        .unwrap_or_default();
    if ids.len() < asked {
        s.notify(FULL);
    }
    show_new(s, key, &ids, tx);
    ids
}

/// Moves the page the least that shows a card.
pub(crate) fn show_card(s: &mut Molly, key: BoardKey, id: CardId, tx: &mut Tx) {
    let Some((board, ui)) = at_hand(s, key, tx) else { return };
    if let Some(c) = board.get(id) {
        reveal(ui, c.rect(), tx);
    }
}

/// Selects cards just added and brings them into sight.
fn show_new(s: &mut Molly, key: BoardKey, ids: &[CardId], tx: &mut Tx) {
    let Some((board, ui)) = at_hand(s, key, tx) else { return };
    let Some(all) = bounds(board.cards.iter().filter(|c| ids.contains(&c.id)).map(Card::rect)) else { return };
    ui.selected = board.tops(&ids.iter().copied().collect());
    reveal(ui, all, tx);
    tx.instant();
}

/// A note to write in at once: its first line where the pointer is, or clear of the rest.
pub(crate) fn new_note(s: &mut Molly, key: BoardKey, at: Option<[f32; 2]>, tx: &mut Tx) {
    let Some(at) = at else { return begin(s, key, Kind::note(""), None, tx) };
    cards::finish_editing(s, key);
    let kind = Kind::note("");
    let [w, h] = first_size(&kind);
    let corner = [snap(at[0] - WORDS[0]), snap(at[1] - WORDS[1])];
    match s
        .edit_board(key, Author::You, "Add note", |b| b.add(kind, [corner[0], corner[1], w, h], Author::You))
        .flatten()
    {
        Some(id) => write_new(s, key, id, tx),
        None => s.notify(FULL),
    }
}

/// Puts something to write in by `near`, clear of the rest, the caret in it.
fn begin(s: &mut Molly, key: BoardKey, kind: Kind, near: Option<[f32; 2]>, tx: &mut Tx) {
    let what = adds(&kind);
    if let Some(&id) = put(s, key, vec![kind], near, what, tx).first() {
        write_new(s, key, id, tx);
    }
}

/// Opens the list of chats to put on the board, the caret in its search.
pub(crate) fn find_chat(s: &mut Molly, key: BoardKey) {
    let ui = s.boards.entry(key).or_default();
    (ui.finding, ui.tool) = (TextEdit::new(""), Tool::Select);
    s.overlay = Some(Overlay::BoardChats);
    s.pending_focus = Some(view::FIND_KEY);
}

/// Puts chats on the board. One that's there already is shown instead.
pub(crate) fn add_chats(s: &mut Molly, key: BoardKey, chats: &[usize], near: Option<[f32; 2]>, tx: &mut Tx) {
    let Some(board) = s.board(key) else { return };
    let there = |id: usize| board.cards.iter().find(|c| c.kind == Kind::Chat { chat: id }).map(|c| c.id);
    let (old, new): (Vec<usize>, Vec<usize>) = chats.iter().partition(|&&id| there(id).is_some());
    let old: Vec<CardId> = old.into_iter().filter_map(there).collect();
    if new.is_empty() {
        return show_new(s, key, &old, tx);
    }
    let what = if new.len() == 1 { "Add chat" } else { "Add chats" };
    put(s, key, new.into_iter().map(|chat| Kind::Chat { chat }).collect(), near, what, tx);
}

/// A chat that starts with what's written on its card.
pub(crate) fn new_chat(s: &mut Molly, key: BoardKey, near: Option<[f32; 2]>, tx: &mut Tx) {
    if let Some(&id) = put(s, key, vec![Kind::Chat { chat: chat::NEW }], near, "Add chat", tx).first() {
        tx.focus(chat::field_key(id), true);
    }
}

/// An empty group, its title ready to write.
pub(crate) fn new_group(s: &mut Molly, key: BoardKey, near: Option<[f32; 2]>, tx: &mut Tx) {
    if let Some(&id) = put(s, key, vec![Kind::Group { title: String::new() }], near, "Add group", tx).first() {
        write(s, key, id, tx);
    }
}

/// Puts files on the board. Folders stay behind.
pub(crate) fn add_files(s: &mut Molly, key: BoardKey, paths: &[PathBuf], near: Option<[f32; 2]>, tx: &mut Tx) {
    let (pages, paths): (Vec<&PathBuf>, Vec<&PathBuf>) =
        paths.iter().partition(|p| p.is_file() && design::is_page_file(p));
    for page in pages {
        if let Err(why) = design::add_page_file(s, key, page, near, tx) {
            s.notify(why);
        }
    }
    let files: Vec<&PathBuf> = paths.iter().filter(|p| p.is_file()).copied().collect();
    if files.len() < paths.len() {
        s.notify("Folders can’t go on a board. Pick the files inside instead.");
    }
    let mut kinds = Vec::new();
    let mut copies = Vec::new();
    for file in files {
        let path = if crate::attachment_image::is_lent(file) {
            match copy_lent(file) {
                Ok(copy) => {
                    copies.push(copy.clone());
                    copy
                }
                Err(why) => {
                    s.notify(why);
                    continue;
                }
            }
        } else {
            file.to_string_lossy().into_owned()
        };
        kinds.push(Kind::File { path });
    }
    if kinds.is_empty() {
        return;
    }
    let ids = put(s, key, kinds, near, "Add files", tx);
    // There may have been no room for one.
    for copy in copies {
        s.discard_unused_image(&copy);
    }
    say_did(s, key, "Added", &ids.into_iter().collect());
}

/// A copy of a file macOS only lends while it's dragged, under the name it had: a card says its
/// file's name. A Mac makes it at once however large it is, since both share what's in them.
fn copy_lent(path: &Path) -> Result<String, &'static str> {
    let dir = crate::agent::pasted_dir().ok_or("Molly couldn't locate the attachment folder.")?;
    let own = Attachment::from_path(path).ok_or("Molly couldn't save the attachment.")?;
    let copy = PathBuf::from(crate::attachment_image::keep_lent(own, &dir)?.path);
    // The end of its number is what's different each time.
    let id = copy.file_stem().unwrap_or_default().to_string_lossy();
    let id = id.rsplit('-').next().unwrap_or_default();
    let name = format!("{} {id}", path.file_stem().unwrap_or_default().to_string_lossy());
    let named = match copy.extension() {
        Some(ext) => copy.with_file_name(format!("{name}.{}", ext.to_string_lossy())),
        None => copy.with_file_name(name),
    };
    // Publish the name without overwriting a file that is already there.
    let kept = if std::fs::hard_link(&copy, &named).is_ok() {
        crate::attachment_image::record_copy(&named);
        crate::attachment_image::remove_copy(&copy.to_string_lossy());
        named
    } else {
        copy
    };
    Ok(kept.to_string_lossy().into_owned())
}

/// Asks which files to put on the board.
pub(crate) fn pick_files(key: BoardKey, near: Option<[f32; 2]>, tx: &mut Tx) {
    let options = rune::FileDialogOptions { title: "Add files to the board".into(), ..Default::default() };
    tx.open_files(options, move |s: &mut Molly, picked, tx| {
        match picked {
            Ok(Some(paths)) => add_files(s, key, &paths, near, tx),
            Ok(None) => {}
            Err(e) => s.notify(format!("Couldn’t open the file picker. {e}")),
        }
        tx.focus(CANVAS, false);
    });
}

pub(crate) fn delete(s: &mut Molly, key: BoardKey, tx: &mut Tx) {
    cards::finish_editing(s, key);
    let Some((board, ui)) = at_hand(s, key, tx) else { return };
    let ids = board.with_held(&ui.selected);
    if ids.is_empty() {
        return;
    }
    let shown = board.cards.iter().filter(|c| ids.contains(&c.id)).all(only_shown);
    say_did(s, key, if shown { "Removed" } else { "Deleted" }, &ids);
    s.edit_board(key, Author::You, "Delete", |b| b.remove(&ids));
    tx.focus(CANVAS, tx.by_keys());
}

/// Puts a group around the selection, its title ready to write.
pub(crate) fn group(s: &mut Molly, key: BoardKey, tx: &mut Tx) {
    cards::finish_editing(s, key);
    let Some((_, ui)) = at_hand(s, key, tx) else { return };
    let ids = ui.selected.clone();
    if ids.is_empty() {
        return;
    }
    match s.edit_board(key, Author::You, "Group", |b| b.group(String::new(), &ids, Author::You)).flatten() {
        Some(id) => write(s, key, id, tx),
        None => s.notify("There’s no room for a group around these."),
    }
}

/// Takes the selected groups away and leaves what they held, selected with the rest. A group in
/// one of them stays a group.
pub(crate) fn ungroup(s: &mut Molly, key: BoardKey, tx: &mut Tx) {
    cards::finish_editing(s, key);
    let Some((board, ui)) = at_hand(s, key, tx) else { return };
    let (groups, rest): (BTreeSet<CardId>, BTreeSet<CardId>) =
        board.tops(&ui.selected).into_iter().partition(|&id| board.get(id).is_some_and(|c| c.kind.is_group()));
    if groups.is_empty() {
        return;
    }
    ui.selected = groups.iter().flat_map(|&id| board.held_by(id)).chain(rest).collect();
    s.edit_board(key, Author::You, "Ungroup", |b| b.ungroup(&groups));
}

/// Puts the selected things beside the group they're in, or into the one around that.
pub(crate) fn take_out(s: &mut Molly, key: BoardKey, tx: &mut Tx) {
    cards::finish_editing(s, key);
    let Some((board, ui)) = at_hand(s, key, tx) else { return };
    let ids = in_groups(board, ui);
    if ids.is_empty() {
        return;
    }
    s.edit_board(key, Author::You, "Take out of group", |b| {
        for &id in &ids {
            b.take_out(id);
        }
    });
    show_new(s, key, &ids, tx);
}

pub(crate) fn bring_to_front(s: &mut Molly, key: BoardKey) {
    let Some(ids) = s.boards.get(&key).map(|ui| ui.selected.clone()) else { return };
    s.edit_board(key, Author::You, "Bring to front", |b| {
        let ids = b.with_held(&ids);
        b.raise(&ids);
    });
}

/// Puts copies of `from` on the board, `by` away from where they lay, and selects them.
fn put_copies(s: &mut Molly, key: BoardKey, from: &[Card], by: [f32; 2], what: &'static str, tx: &mut Tx) {
    let ids = s.edit_board(key, Author::You, what, |b| b.add_copies(from, by, Author::You)).unwrap_or_default();
    if ids.len() < from.len() {
        s.notify(FULL);
    }
    show_new(s, key, &ids, tx);
}

/// The selection with what its groups hold, back to front.
fn chosen(s: &Molly, key: BoardKey) -> Vec<Card> {
    let (Some(board), Some(ui)) = (s.board(key), s.boards.get(&key)) else { return Vec::new() };
    board.taken(&board.with_held(&ui.selected))
}

pub(crate) fn duplicate(s: &mut Molly, key: BoardKey, tx: &mut Tx) {
    cards::finish_editing(s, key);
    let from = chosen(s, key);
    if !from.is_empty() {
        put_copies(s, key, &from, [GAP, GAP], "Duplicate", tx);
    }
}

/// The words of the selection for the clipboard, and the cards themselves for another board.
pub(crate) fn copy(s: &mut Molly, key: BoardKey, tx: &mut Tx) -> bool {
    let from = chosen(s, key);
    let Some(board) = s.board(key).filter(|_| !from.is_empty()) else { return false };
    let order = reading_order(board, &from.iter().map(|c| c.id).collect());
    let cards: Vec<&Card> = order.iter().filter_map(|&id| board.get(id)).collect();
    let mut words: Vec<String> = cards.iter().map(|c| cards::words(s, c)).filter(|w| !w.trim().is_empty()).collect();
    // The clipboard has to hold something for a paste to know them by.
    if words.is_empty() {
        words = cards.iter().map(|c| cards::title(s, c)).collect();
    }
    let words = words.join("\n\n");
    // Files go as files, for a folder or another app.
    let files = files_of(&from).filter(|files| files.iter().all(|path| path.exists()));
    if let Some((_, was, _)) = s.board_clip.replace((words.clone(), from, key)) {
        s.discard_pictures(&was);
    }
    match files {
        Some(files) => crate::row_actions::put_files_on_clipboard(words, files, tx),
        None => crate::row_actions::put_on_clipboard(words, tx),
    }
    true
}

/// ⇧⌘C: a picture of what's selected, or of the whole board, on the clipboard.
pub(crate) fn copy_picture(s: &mut Molly, key: BoardKey) {
    if s.board(key).is_none_or(|b| b.cards.is_empty()) {
        return;
    }
    let ids = s.boards.get(&key).map(|ui| ui.selected.clone()).unwrap_or_default();
    s.take_picture(key, &ids, None);
}

/// Saves a picture of the whole board where the person says, under its chat's name.
pub(crate) fn save_picture(s: &mut Molly, key: BoardKey, tx: &mut Tx) {
    let chat = key.and_then(|id| s.threads.iter().find(|t| t.id == id)).map_or("Board", |t| &t.title);
    Molly::ask_where_to_save("Save as picture", design::as_file(chat, "png"), tx, move |s, path| {
        if path.is_some() {
            s.take_picture(key, &BTreeSet::new(), path);
        }
    });
}

/// The files on `cards`, when there's nothing else among them.
fn files_of(cards: &[Card]) -> Option<Vec<PathBuf>> {
    cards.iter().map(|c| if let Kind::File { path } = &c.kind { Some(PathBuf::from(path)) } else { None }).collect()
}

/// ⌘X: `copy`, then `delete`.
pub(crate) fn cut(s: &mut Molly, key: BoardKey, tx: &mut Tx) -> bool {
    let copied = copy(s, key, tx);
    if copied {
        delete(s, key, tx);
    }
    copied
}

/// `paste` at the pointer, from a menu.
pub(crate) fn paste_at(key: BoardKey, near: Option<[f32; 2]>, tx: &mut Tx) {
    tx.read_clipboard(move |s: &mut Molly, content: &rune::ClipboardContent, tx| {
        if content.files().is_empty() && content.text().trim().is_empty() && content.image().is_none() {
            return s.notify("There’s nothing to paste.");
        }
        paste(s, key, content, near, tx);
    });
}

/// ⌘V on the board: cards copied from a board, files, words as a note, or a picture. They come
/// to `near`, else beside what was copied or to the middle of what shows.
pub(crate) fn paste(
    s: &mut Molly,
    key: BoardKey,
    content: &rune::ClipboardContent,
    near: Option<[f32; 2]>,
    tx: &mut Tx,
) {
    let words = content.text();
    // Off macOS the files of copied cards come back without their words.
    let same = |copied: &str, from: &[Card]| match content.files() {
        [] => copied.trim_end() == words.trim_end(),
        files => files_of(from).is_some_and(|own| own == files),
    };
    if let Some((copied, from, board)) = s.board_clip.clone().filter(|(copied, from, _)| same(copied, from)) {
        // Pasted again, the next copy lies beyond the last. On another board they come to the middle.
        // An arrow was copied by the points it runs between.
        let alike = |a: &Kind, b: &Kind| a == b || matches!((a, b), (Kind::Arrow { .. }, Kind::Arrow { .. }));
        let there = board == key
            && s.board(key)
                .is_some_and(|b| from.iter().all(|c| b.get(c.id).is_some_and(|now| alike(&now.kind, &c.kind))));
        let by = if there && near.is_none() {
            [GAP, GAP]
        } else {
            let (mid, all) =
                (near.unwrap_or_else(|| s.board_middle(key)), bounds(from.iter().map(Card::rect)).unwrap_or_default());
            [snap(mid[0] - all[2] / 2.0) - all[0], snap(mid[1] - all[3] / 2.0) - all[1]]
        };
        put_copies(s, key, &from, by, "Paste", tx);
        let next = from
            .into_iter()
            .map(|mut c| {
                c.shift(by[0], by[1]);
                c
            })
            .collect();
        s.board_clip = Some((copied, next, board));
        return;
    }
    if !content.files().is_empty() {
        return add_files(s, key, content.files(), near, tx);
    }
    if design::is_page(words) {
        if let Err(why) = design::add_page(s, key, words, None, near, tx) {
            s.notify(why);
        }
        return;
    }
    if !words.trim().is_empty() {
        let most = super::model::MAX_TEXT;
        let mut words = cards::pasted(content).trim_end().to_owned();
        // Where only the marks and addresses of a page are too much, its plain words still fit.
        if words.chars().count() > most {
            words = cards::tidied(content.text()).trim_end().to_owned();
        }
        if words.chars().count() > most {
            return s.notify(cards::too_long("a note", most));
        }
        put(s, key, vec![Kind::note(words)], near, "Paste", tx);
        return;
    }
    let Some(image) = content.image().cloned() else { return };
    let resize = s.settings.resize_image_attachments;
    let near = near.unwrap_or_else(|| s.board_middle(key));
    let started = s.try_spawn_job(move || {
        let made = crate::agent::pasted_dir()
            .ok_or("Molly couldn't locate the attachment folder.")
            .and_then(|dir| crate::attachment_image::prepare_paste(image.png(), resize, &dir));
        Box::new(move |s: &mut Molly| match made {
            Ok(picture) => {
                let path = picture.path;
                let kind = Kind::File { path: path.clone() };
                let [w, h] = first_size(&kind);
                let id = s
                    .edit_board(key, Author::You, "Paste", |b| {
                        let [x, y] = b.free_spot([w, h], near, None);
                        b.add(kind, [x, y, w, h], Author::You)
                    })
                    .flatten();
                match id {
                    // Where there was room for it can be out of sight by now.
                    Some(id) => {
                        if let Some(ui) = s.boards.get_mut(&key) {
                            ui.selected = BTreeSet::from([id]);
                            ui.news.insert(id, true);
                        }
                    }
                    None => {
                        s.discard_unused_image(&path);
                        if s.board(key).is_some() {
                            s.notify(FULL);
                        }
                    }
                }
            }
            Err(why) => s.notify(why),
        })
    });
    if !started {
        s.notify("Molly couldn't start preparing this picture.");
    }
}

/// The one note or file that's selected, as the message it would be by itself. Anything else is more
/// than its words.
fn as_draft(s: &Molly, key: BoardKey) -> Option<Draft> {
    let (board, ui) = s.board(key).zip(s.boards.get(&key))?;
    let one = ui.selected.first().filter(|_| ui.selected.len() == 1)?;
    match &board.get(*one)?.kind {
        Kind::Note { text, files, context } => Some(Draft {
            text: text.trim().to_owned(),
            attachments: files.clone(),
            context: context.clone(),
            ..Default::default()
        }),
        Kind::File { path } => {
            Some(Draft { attachments: vec![Attachment::from_path(Path::new(path))?], ..Default::default() })
        }
        _ => None,
    }
}

/// What's selected, named as one thing, and the only card there is of it. An arrow between things is
/// no thing to count, unless there's nothing else.
fn selection<'a>(s: &Molly, board: &'a Board, ui: &BoardUi) -> (String, Option<&'a Card>) {
    let tops = board.tops(&ui.selected);
    let all: Vec<&Card> = board.cards.iter().filter(|c| tops.contains(&c.id)).collect();
    let but: Vec<&Card> = all.iter().filter(|c| !matches!(c.kind, Kind::Arrow { .. })).copied().collect();
    match if but.is_empty() { &all } else { &but }[..] {
        [one] => (cards::title(s, one), Some(one)),
        ref many => (format!("{} {}", many.len(), noun(many.iter().copied())), None),
    }
}

/// What a message written over the board is about: what's selected there, unless the chat box has it
/// already. A command is about nothing.
pub(crate) fn about(s: &Molly) -> Option<String> {
    let key = s.board_key();
    // What's only just being written isn't something to talk about yet.
    let (board, ui) = s
        .board(key)
        .zip(s.boards.get(&key))
        .filter(|(board, ui)| s.board_showing() && ui.fresh.is_none() && can_say(board, ui))?;
    let (name, _) = selection(s, board, ui);
    let there = s.composer_context.iter().any(|c| c.kind == ContextKind::Board && c.title == name);
    (!there && !s.composer.text.starts_with('/')).then_some(name)
}

/// Puts what the message is about with it, as it's sent.
pub(crate) fn add_about(s: &mut Molly) {
    if about(s).is_none() {
        return;
    }
    let Some((_, mut what)) = as_attachment(s, s.board_key(), true) else { return };
    what.body.insert_str(0, "The user has this selected as they write, so it's what \"this\" or \"these\" means.\n");
    s.composer_context.push(what);
}

/// The selection as one attachment, and everything in it: with what its groups hold, and the arrows
/// between them.
fn as_attachment(s: &Molly, key: BoardKey, here: bool) -> Option<(BTreeSet<CardId>, ContextRef)> {
    let (board, ui) = s.board(key).zip(s.boards.get(&key))?;
    if !can_say(board, ui) {
        return None;
    }
    let ids = super::look::with_arrows(board, &ui.selected);
    let (title, one) = selection(s, board, ui);
    let source = if one.is_some_and(|c| matches!(c.kind, Kind::Design { .. })) { "Design" } else { "Board" };
    // An agent without Molly's tools can't make designs, or reach the board.
    let here = here && s.no_designs(s.threads.iter().find(|t| Some(t.id) == key)).is_none();
    let about = ContextRef::new(ContextKind::Board, title, source, s.board_part(key, &ids, here));
    Some((ids, about))
}

/// Puts what `as_attachment` made in the chat box, beside what's written there.
fn attach(s: &mut Molly, key: BoardKey, ids: &BTreeSet<CardId>, about: ContextRef) {
    if s.composer_files.len() + s.preparing_attachments.len() >= crate::agent::MAX_ATTACHMENTS {
        return s.notify(format!("A message takes up to {} files.", crate::agent::MAX_ATTACHMENTS));
    }
    let away = s.active_thread.and_then(|id| s.threads.iter().find(|t| t.id == id)).is_some_and(|t| t.host.is_some());
    if away {
        s.keep_context(about, "");
        s.notify("This chat runs on another machine, so this was added without its picture.");
    } else {
        s.attach(key, ids, about);
        s.say("Added to the chat box");
    }
    let_go(s, key);
    s.focus_composer_soon();
}

/// Leaves nothing selected.
pub(crate) fn let_go(s: &mut Molly, key: BoardKey) {
    if let Some(ui) = s.boards.get_mut(&key) {
        ui.selected.clear();
    }
}

/// Puts the selection in the chat box, which says so from there on. What's on the board stays.
pub(crate) fn use_in_chat(s: &mut Molly, key: BoardKey) {
    cards::finish_editing(s, key);
    if let Some(mut draft) = as_draft(s, key).filter(|draft| !draft.is_empty()) {
        // What's typed next is no part of the note's last word.
        if !draft.text.is_empty() {
            draft.text.push_str("\n\n");
        }
        s.add_draft(draft);
        let_go(s, key);
        return s.say("Added to the chat box");
    }
    let Some((ids, about)) = as_attachment(s, key, true) else {
        return s.notify("There’s nothing here to send yet.");
    };
    attach(s, key, &ids, about);
}

/// Opens a new chat with the selection in its box.
pub(crate) fn start_chat(s: &mut Molly, key: BoardKey) {
    cards::finish_editing(s, key);
    let draft = as_draft(s, key).filter(|draft| !draft.is_empty());
    let attachment = if draft.is_none() { as_attachment(s, key, false) } else { None };
    if draft.is_none() && attachment.is_none() {
        return s.notify("There’s nothing here to send yet.");
    }
    s.start_new_chat();
    s.sync_draft();
    if let Some(draft) = draft {
        s.add_draft(draft);
    }
    if let Some((ids, about)) = attachment {
        attach(s, key, &ids, about);
    }
}

// How things look.

/// Changes how each selected thing looks, as one step of Undo.
fn restyle(s: &mut Molly, key: BoardKey, what: &'static str, change: impl Fn(&mut Card)) {
    cards::finish_editing(s, key);
    let Some(ids) = s.boards.get(&key).map(|ui| ui.selected.clone()) else { return };
    s.edit_board(key, Author::You, what, |b| {
        for c in b.cards.iter_mut().filter(|c| ids.contains(&c.id)) {
            change(c);
        }
    });
}

pub(crate) fn set_tone(s: &mut Molly, key: BoardKey, tone: Tone) {
    restyle(s, key, "Change color", |c| {
        if c.kind.takes_tone() {
            c.tone = tone;
        }
    });
    let pen = s.board(key).zip(s.boards.get(&key)).is_some_and(|(b, ui)| {
        ui.selected.iter().any(|&id| b.get(id).is_some_and(|c| matches!(c.kind, Kind::Ink { .. })))
    });
    if let Some(ui) = s.boards.get_mut(&key).filter(|ui| pen || ui.tool == Tool::Pen) {
        ui.pen = tone;
    }
}

pub(crate) fn set_size(s: &mut Molly, key: BoardKey, to: TextSize) {
    restyle(s, key, "Change size", |c| {
        let Kind::Text { text, .. } = &c.kind else { return };
        let (text, narrowed) = (text.clone(), cards::fitted(c, &format!("{text}…")) == c.w);
        c.kind = Kind::Text { text: text.clone(), size: to };
        if !narrowed {
            c.w = page::text_width(&text, to, cards::TEXT_W);
        }
    });
    if let Some(ui) = s.boards.get_mut(&key) {
        ui.words = to;
    }
}

pub(crate) fn set_form(s: &mut Molly, key: BoardKey, to: Form) {
    restyle(s, key, "Change shape", |c| {
        if let Kind::Shape { form, .. } = &mut c.kind {
            *form = to;
        }
    });
    let Some(ui) = s.boards.get_mut(&key) else { return };
    ui.form = to;
    if let Tool::Shape(form) = &mut ui.tool {
        *form = to;
    }
}

pub(crate) fn set_heads(s: &mut Molly, key: BoardKey, to: Heads) {
    restyle(s, key, "Change arrow", |c| {
        if let Kind::Arrow { heads, .. } = &mut c.kind {
            *heads = to;
        }
    });
}

/// What `tidy_up` would lay out: the selected things, or what the one selected group holds.
pub(crate) fn untidy(board: &Board, ui: &BoardUi) -> bool {
    let solid = |ids: &mut dyn Iterator<Item = CardId>| {
        ids.filter(|&id| board.get(id).is_some_and(|c| c.kind.takes_room())).count() > 1
    };
    match ui.selected.first() {
        Some(&one) if ui.selected.len() == 1 => solid(&mut board.held_by(one).into_iter()),
        _ => solid(&mut ui.selected.iter().copied()),
    }
}

/// What setting things straight is called, which glides them there (`glide.rs`).
pub(crate) const TIDY: &str = "Tidy up";

/// Sets the selection straight with even gaps, each where it is against the others. What lies all
/// in one place becomes a grid.
pub(crate) fn tidy_up(s: &mut Molly, key: BoardKey, tx: &mut Tx) {
    cards::finish_editing(s, key);
    let Some((board, ui)) = at_hand(s, key, tx) else { return };
    let lone = ui.selected.first().copied().filter(|_| ui.selected.len() == 1);
    let ids: BTreeSet<CardId> =
        lone.map_or_else(|| ui.selected.clone(), |group| board.held_by(group).into_iter().collect());
    let order: Vec<CardId> = reading_order(board, &ids)
        .into_iter()
        .filter(|&id| board.get(id).is_some_and(|c| c.kind.takes_room()))
        .collect();
    let rects: Vec<[f32; 4]> = order.iter().filter_map(|&id| board.get(id)).map(Card::rect).collect();
    let pile = rects.iter().all(|&a| rects.iter().all(|&b| overlaps(a, b)));
    let how = Lay { gap: board.gap_between(&order), ..if pile { Layout::Grid } else { Layout::Kept }.into() };
    tx.request_poll();
    s.edit_board(key, Author::You, TIDY, |b| match lone {
        Some(group) => {
            b.arrange_in(group, how);
        }
        None => b.arrange(&order, how, None),
    });
    if let Some((board, ui)) = at_hand(s, key, tx)
        && let Some(all) = bounds(board.cards.iter().filter(|c| ids.contains(&c.id)).map(Card::rect))
    {
        reveal(ui, all, tx);
    }
}

pub(crate) fn send_to_back(s: &mut Molly, key: BoardKey) {
    let Some(ids) = s.boards.get(&key).map(|ui| ui.selected.clone()) else { return };
    s.edit_board(key, Author::You, "Send to back", |b| {
        let ids = b.with_held(&ids);
        b.lower(&ids);
    });
}

pub(crate) fn select_all(s: &mut Molly, key: BoardKey) {
    let Some(all) = s.board(key).map(|b| b.tops(&b.cards.iter().map(|c| c.id).collect())) else { return };
    s.boards.entry(key).or_default().selected = all;
}

/// Takes back the last change, or puts it back, and shows where it was. What came back with it
/// is selected.
pub(crate) fn step(s: &mut Molly, key: BoardKey, redo: bool, tx: &mut Tx) {
    let had: BTreeSet<CardId> = s.board(key).into_iter().flat_map(|b| &b.cards).map(|c| c.id).collect();
    let Some(what) = s.step_board(key, redo) else { return };
    tx.request_poll();
    s.say(format!("{what} {}", if redo { "redone" } else { "undone" }));
    let Some((board, ui)) = at_hand(s, key, tx) else { return };
    let back: BTreeSet<CardId> = board.cards.iter().map(|c| c.id).filter(|id| !had.contains(id)).collect();
    if !back.is_empty() {
        ui.selected = board.tops(&back);
    }
    let last = if redo { ui.history.last() } else { ui.history.steps().last() };
    let ids: BTreeSet<CardId> = last.into_iter().flat_map(|step| step.remembered()).map(|c| c.id).collect();
    let seen = ui.seen();
    let Some(all) = bounds(board.cards.iter().filter(|c| ids.contains(&c.id)).map(Card::rect)) else { return };
    if !overlaps(seen, all) {
        reveal(ui, all, tx);
    }
}

fn say_did(s: &mut Molly, key: BoardKey, did: &str, ids: &BTreeSet<CardId>) {
    let Some(board) = s.board(key) else { return };
    let cards: Vec<&Card> = board.cards.iter().filter(|c| ids.contains(&c.id)).collect();
    let words = match cards.as_slice() {
        [] => return,
        [one] => format!("{did} {}", crate::streamer::plain(&cards::title(s, one))),
        many => format!("{did} {} {}", many.len(), noun(many.iter().copied())),
    };
    s.say(words);
}

fn say_moved(s: &mut Molly, key: BoardKey) {
    let Some(ids) = s.boards.get(&key).map(|ui| ui.selected.clone()) else { return };
    say_did(s, key, "Moved", &ids);
}

// The keyboard.

/// Escape, from something on a card or beside it: the board has the keyboard again, or the design
/// someone is inside.
pub(crate) fn back(s: &mut Molly, key: BoardKey, ev: &KeyEvent, tx: &mut Tx) -> bool {
    if ev.key != Key::Escape || tx.text_focused() {
        return false;
    }
    let inside = s.boards.get(&key).and_then(|ui| ui.inside);
    tx.focus(inside.map_or(CANVAS.to_owned(), |(id, _)| live::focus_key((key, id))), true);
    true
}

/// Whether letters are words for the agent: with nothing on the board there's nothing to use a tool
/// on. Once something is, they're its tools.
pub(crate) fn letters_ask(s: &Molly, key: BoardKey) -> bool {
    s.board(key).is_none_or(|b| b.cards.is_empty()) && s.current_thread().is_none_or(|t| !t.archived)
}

/// The board's keys, with its pane focused.
pub(crate) fn key(s: &mut Molly, key: BoardKey, ev: &KeyEvent, tx: &mut Tx) -> bool {
    if s.overlay.is_some() {
        return false;
    }
    // Undo and Redo work from inside a design too, unless words are being written there.
    let inside = s.boards.get(&key).and_then(|ui| ui.inside);
    if inside.is_some_and(|(id, _)| tx.focused() == Some(live::focus_key((key, id)).as_str()))
        && ev.is_command('z')
        && !ev.mods.alt
        && !inside.is_some_and(|(id, _)| s.designs.live.typing((key, id)))
    {
        step(s, key, ev.mods.shift, tx);
        return true;
    }
    if tx.focused() != Some(CANVAS) {
        // Something on a card or beside it has the keyboard. Escape hands it back to the board.
        return back(s, key, ev, tx);
    }
    let m = ev.mods;
    let extra = m.alt || cfg!(target_os = "macos") && m.ctrl;
    let bare = !m.cmd && !m.ctrl && !m.alt && !m.logo;
    // Numbers and signs begin a message too, and there's nothing to zoom.
    if let Key::Text(t) = &ev.key
        && bare
        && !t.trim().is_empty()
        && letters_ask(s, key)
    {
        s.composer.insert(t);
        tx.focus(crate::browser::COMPOSER_KEY, false);
        return true;
    }
    if let Some(zoom) = decode_zoom_pan_key(ev) {
        match zoom {
            ZoomPanKeyAction::Fit => fit(s, key, tx),
            step => zoom_by(s, key, step == ZoomPanKeyAction::ZoomIn, tx),
        }
        return true;
    }
    let Some((_, ui)) = at_hand(s, key, tx) else { return false };
    let any = !ui.selected.is_empty();
    match &ev.key {
        Key::Text(t) if t == " " && bare => {
            if std::mem::replace(&mut ui.space, true) {
                tx.live_only();
            }
        }
        Key::Tab if bare => return walk(s, key, m.shift, tx),
        Key::Left | Key::Right | Key::Up | Key::Down if bare => arrow(s, key, ev, tx),
        Key::Left | Key::Right | Key::Up | Key::Down if m.cmd && !extra && !m.shift => {
            return next::key(s, key, &ev.key, tx);
        }
        Key::PageUp | Key::PageDown if bare && !m.shift => {
            let page = ui.seen()[3] * ui.zoom.scale() - 2.0 * BAND;
            pan(s, key, [0.0, if ev.key == Key::PageUp { page } else { -page }], tx);
        }
        // What a press would put where it is comes in the middle, for whoever has no pointer.
        Key::Enter if bare && ui.tool != Tool::Select => {
            if let Some(kind) = kind_of(ui) {
                ui.tool = Tool::Select;
                begin(s, key, kind, None, tx);
            }
        }
        Key::Enter if bare && !m.shift => {
            let one = ui.selected.first().copied().filter(|_| ui.selected.len() == 1);
            if let Some(id) = one {
                open(s, key, id, tx);
            }
        }
        Key::Enter if bare && any => keep_picked(s, key),
        Key::Enter if m.cmd && !extra && !m.shift => super::paper::open_selected(s, key, tx),
        Key::Backspace | Key::Delete if bare && any => delete(s, key, tx),
        Key::Escape if ui.tool != Tool::Select => ui.tool = Tool::Select,
        Key::Escape if any => ui.selected.clear(),
        Key::Escape => s.focus_composer_soon(),
        // Digits need ⇧ on some keyboards, such as French ones.
        Key::Text(t) if bare && (!m.shift || t.bytes().all(|b| b.is_ascii_digit())) => {
            let form = ui.form;
            match rune_kit::letter::letter(t, tx).as_str() {
                "v" => {
                    ui.tool = Tool::Select;
                }
                "n" => {
                    let near = pointed(ui);
                    begin(s, key, Kind::note(""), near, tx)
                }
                "t" => take_tool(s, key, Tool::Text, tx),
                "r" => take_tool(s, key, Tool::Shape(if form == Form::Oval { Form::Box } else { form }), tx),
                "o" => take_tool(s, key, Tool::Shape(Form::Oval), tx),
                "a" => take_tool(s, key, Tool::Arrow, tx),
                "p" => take_tool(s, key, Tool::Pen, tx),
                "d" => {
                    let near = pointed(ui);
                    design::add(s, key, near, tx)
                }
                "c" => {
                    ui.spot = None;
                    find_chat(s, key);
                }
                "1" => zoom_to(s, key, 1.0, tx),
                "2" => fit_selected(s, key, tx),
                "]" if any => bring_to_front(s, key),
                "[" if any => send_to_back(s, key),
                _ => return false,
            }
        }
        _ if extra => return false,
        _ if ev.is_command('a') && !m.shift => select_all(s, key),
        _ if ev.is_command('c') => {
            if m.shift {
                copy_picture(s, key)
            } else {
                return copy(s, key, tx);
            }
        }
        _ if ev.is_command('x') && !m.shift => return cut(s, key, tx),
        _ if ev.is_command('d') && !m.shift && any => duplicate(s, key, tx),
        _ if ev.is_command('g') && any => {
            if m.shift {
                ungroup(s, key, tx)
            } else {
                group(s, key, tx)
            }
        }
        _ if ev.is_command('z') => step(s, key, m.shift, tx),
        _ => return false,
    }
    true
}

pub(crate) fn key_up(s: &mut Molly, key: BoardKey, ev: &KeyEvent) -> bool {
    let space = matches!(&ev.key, Key::Text(t) if t == " ");
    space && s.boards.get_mut(&key).is_some_and(|ui| std::mem::take(&mut ui.space))
}

/// ⇧Enter keeps what's selected as Tab goes on, so several things can be picked. On something
/// that's kept already, it lets go of it.
fn keep_picked(s: &mut Molly, key: BoardKey) {
    let Some(ui) = s.boards.get_mut(&key) else { return };
    let Some(at) = ui.lead() else { return };
    ui.kept = ui.staying();
    let lets_go = ui.kept.remove(&at);
    // What was picked some other way stays too.
    if !lets_go {
        ui.kept.extend(&ui.selected);
    }
    ui.cursor = Some(at);
    say_did(s, key, if lets_go { "Won’t keep" } else { "Picked" }, &BTreeSet::from([at]));
}

/// Tab goes from card to card in reading order, and on to the next control after the last.
fn walk(s: &mut Molly, key: BoardKey, back: bool, tx: &mut Tx) -> bool {
    let Some((board, ui)) = at_hand(s, key, tx) else { return false };
    let order = reading_order(board, &board.cards.iter().map(|c| c.id).collect());
    let stay = ui.staying();
    let on = |id: &CardId| if stay.is_empty() { ui.selected.contains(id) } else { ui.cursor == Some(*id) };
    let at = if back { order.iter().position(on) } else { order.iter().rposition(on) };
    let next = match (at, back) {
        (None, false) => 0,
        (Some(at), false) => at + 1,
        (Some(at), true) if at > 0 => at - 1,
        _ => return false,
    };
    let Some(card) = order.get(next).and_then(|&id| board.get(id)) else {
        // Past the controls inside the cards, which Return steps into.
        tx.focus(crate::browser::COMPOSER_KEY, true);
        return true;
    };
    (ui.selected, ui.cursor, ui.kept) = (&stay | &BTreeSet::from([card.id]), Some(card.id), stay);
    reveal(ui, card.rect(), tx);
    true
}

/// Moves the selection a step, or the page when nothing is selected.
fn arrow(s: &mut Molly, key: BoardKey, ev: &KeyEvent, tx: &mut Tx) {
    let Some((board, ui)) = at_hand(s, key, tx) else { return };
    let way = match ev.key {
        Key::Left => [-1.0, 0.0],
        Key::Right => [1.0, 0.0],
        Key::Up => [0.0, -1.0],
        _ => [0.0, 1.0],
    };
    if ui.selected.is_empty() {
        return pan(s, key, way.map(|v| -v * 2.0 * BAND), tx);
    }
    let by = way.map(|v| v * if ev.mods.shift { 1.0 } else { GRID });
    let ids = ui.selected.clone();
    if stays(board, &ids) {
        return;
    }
    // A held key is one move, unless something else changed the board in between. The arrows drawn
    // to what moves go along without being part of the selection.
    let all = board.with_held(&ids);
    let held = tx.key_repeat()
        && ui.history.last().is_some_and(|step| {
            let moved: BTreeSet<CardId> = step.touched().collect();
            let apart = &moved ^ &all;
            step.by == Author::You
                && step.what == "Move"
                && !moved.is_disjoint(&all)
                && apart.iter().all(|&id| board.get(id).is_some_and(|c| matches!(c.kind, Kind::Arrow { .. })))
        });
    let moved = s.edit_board(key, Author::You, "Move", |b| {
        let was = bounds(b.cards.iter().filter(|c| ids.contains(&c.id)).map(Card::rect));
        b.shift(&ids, by[0], by[1]);
        was != bounds(b.cards.iter().filter(|c| ids.contains(&c.id)).map(Card::rect))
    });
    if !held {
        say_moved(s, key);
    } else if moved == Some(true) {
        s.join_steps(key, "Move");
    }
    if let Some((board, ui)) = at_hand(s, key, tx)
        && let Some(all) = bounds(board.cards.iter().filter(|c| ids.contains(&c.id)).map(Card::rect))
    {
        reveal(ui, all, tx);
    }
    tx.instant();
}

#[cfg(test)]
#[path = "input_tests.rs"]
pub(super) mod tests;
