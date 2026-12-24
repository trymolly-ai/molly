//! Molly: a run of changed lines with nothing unchanged between them, the smallest part of a diff
//! that can be discarded.

use std::ops::Range;

use rune::Tx;

use super::{DiffState, Row};
use crate::diff::{Hunk, LineKind, Side};

/// The lines of the change that `hunk`'s line `at` is in: every added and removed line around it
/// up to the nearest unchanged ones. Empty when that line is unchanged or isn't there.
pub fn change_lines(hunk: &Hunk, at: usize) -> Range<usize> {
    let changed = |i: usize| hunk.lines.get(i).is_some_and(|l| l.kind != LineKind::Context);
    if !changed(at) { return at..at; }
    let start = (0..at).rev().find(|&i| !changed(i)).map_or(0, |i| i + 1);
    let end = (at..hunk.lines.len()).find(|&i| !changed(i)).unwrap_or(hunk.lines.len());
    start..end
}

impl DiffState {
    /// The changed line row `r` shows on `side`: its file, its hunk and its index there.
    pub(crate) fn change_at(&self, r: usize, side: Side) -> Option<(usize, usize, usize)> {
        let (f, h, i) = match *self.rows.get(r)? {
            Row::Line { f, h, i } => (f, h, i),
            Row::Pair { f, h, del, add } => (f, h, if side == Side::Old { del } else { add }),
            _ => return None,
        };
        let (f, h, i) = (f as usize, h as usize, i as usize);
        (self.files[f].hunks[h].lines[i].kind != LineKind::Context).then_some((f, h, i))
    }

    /// The changed line under the line cursor, while the diff itself has the keyboard.
    pub(crate) fn cursor_change(&self, tx: &Tx) -> Option<(usize, usize, usize)> {
        if !tx.key_on_focused() { return None; }
        self.change_at(self.cursor_row()?, self.cursor?.at.side)
    }
}

/// How many lines the change at `at` adds and removes.
pub(crate) fn change_size(hunk: &Hunk, at: usize) -> (usize, usize) {
    let lines = &hunk.lines[change_lines(hunk, at)];
    let added = lines.iter().filter(|l| l.kind == LineKind::Added).count();
    (added, lines.len() - added)
}
