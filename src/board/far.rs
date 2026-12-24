//! A board from far away, where words are too small to read: a group with a name says it large, in
//! its middle, for everything in it. What's in it is plain paper until someone comes closer, and
//! only what's a picture anyway still shows itself.

use std::collections::BTreeMap;

use rune::{El, TextStyle, row};
use rune_kit::Kit;

use super::model::{Board, Card, CardId, Kind, contains};
use super::{BoardUi, cards};
use crate::motion;
use crate::streamer::one_line;
use crate::theme::{self, MollyColors};

/// The part of the page a group can fill and still be one thing among others, not where one is.
const MOST: f32 = 1.0 / 3.0;
/// The least room a name needs across, and what it keeps clear on each side, in points on the page.
const LEAST: f32 = 48.0;
const PAD: f32 = 8.0;

/// What's told by a group's name rather than by itself, and those names.
#[derive(Default)]
pub(crate) struct Far {
    names: Vec<Name>,
    /// Everything in a group that speaks for it, however deep, and which group that is.
    within: BTreeMap<CardId, CardId>,
}

struct Name {
    id: CardId,
    font: TextStyle,
    size: [f32; 2],
}

impl Far {
    pub fn new(board: &Board, ui: &BoardUi, scale: f32, k: &Kit) -> Far {
        if scale >= cards::FAR {
            return Far::default();
        }
        let [w, h] = ui.size.get();
        let small = |c: &Card| c.w * c.h * scale * scale <= w * h * MOST;
        let writing = ui.editing.as_ref().map(|(id, _)| *id);
        let [large, less] = [theme::title_type(k), k.ty.ui_medium];
        let mut speak: Vec<(&Card, bool)> = board
            .cards
            .iter()
            .filter(|c| writing != Some(c.id) && small(c))
            .filter_map(|c| Some((c, name(c, scale, less)?.1)))
            .collect();
        let within = board.told_by(&speak.iter().map(|(c, _)| c.id).collect());
        // A group in one of them is told by it too.
        speak.retain(|(c, _)| !within.contains_key(&c.id));
        // All in one size: large, unless that cuts one short that's whole a step smaller.
        let cuts = |&(c, whole): &(&Card, bool)| name(c, scale, large).is_none_or(|(_, still)| whole && !still);
        let font = if speak.iter().any(cuts) { less } else { large };
        let names = speak.into_iter().filter_map(|(c, _)| Some(name(c, scale, font)?.0)).collect();
        Far { names, within }
    }

    /// The group that speaks for a card: itself, or the one it's in.
    pub fn told_by(&self, id: CardId) -> Option<CardId> {
        self.within.get(&id).copied().or_else(|| self.names.iter().any(|name| name.id == id).then_some(id))
    }

    /// The name at a point of the board.
    pub fn at(&self, board: &Board, at: [f32; 2]) -> Option<CardId> {
        self.names
            .iter()
            .rev()
            .find(|name| board.get(name.id).is_some_and(|c| contains(name.rect(c.rect()), at)))
            .map(|name| name.id)
    }

    /// A group's name over it, for one that stands at `rect`. Its card says it to a screen reader.
    pub fn name(&self, c: &Card, [x, y, w, h]: [f32; 4], mc: &MollyColors) -> Option<El> {
        let name = self.names.iter().find(|name| name.id == c.id)?;
        let [nx, ny, nw, nh] = name.rect([x, y, w, h]);
        let Kind::Group { title } = &c.kind else { return None };
        Some(
            motion::piece(row())
                .key(format!("board-name-{}", c.id))
                .absolute(nx, ny)
                .size(nw, nh)
                .center()
                .inert()
                .a11y_hidden()
                .child(one_line(title.clone()).font(name.font).color(mc.text)),
        )
    }
}

impl Name {
    /// Where it is over a group that stands at a rectangle: in the middle of it.
    fn rect(&self, [x, y, w, h]: [f32; 4]) -> [f32; 4] {
        let [nw, nh] = self.size;
        [x + (w - nw) / 2.0, y + (h - nh) / 2.0, nw, nh]
    }
}

/// A group's name in a size that's the same on the page from anywhere, and whether it's whole then.
/// `None` for what has none, or no room for one.
fn name(c: &Card, scale: f32, font: TextStyle) -> Option<(Name, bool)> {
    let Kind::Group { title } = &c.kind else { return None };
    let room = c.w * scale - 2.0 * PAD;
    if title.trim().is_empty() || room < LEAST || c.h * scale < font.line_height {
        return None;
    }
    let w = cards::page::size(title, font, None)[0].ceil() + 1.0;
    let up = |v: f32| v / scale;
    let size = [up(w.min(room)), up(font.line_height)];
    Some((
        Name {
            id: c.id,
            font: TextStyle {
                size: up(font.size),
                line_height: up(font.line_height),
                tracking: up(font.tracking),
                ..font
            },
            size,
        },
        w <= room,
    ))
}

#[cfg(test)]
#[path = "far_tests.rs"]
mod tests;
