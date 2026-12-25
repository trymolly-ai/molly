//! Molly: the lines around a patch's changes. A patch holds only a few of them, so the app is asked
//! for a file's text the first time one of its unchanged ranges is opened.

use super::{DiffState, Expand, Gap, layout};
use crate::diff::{FileDiff, LineKind, Side};

/// What there is of a file past its patch.
#[derive(Clone, Debug, Default, PartialEq)]
pub(super) enum Whole {
    /// Nothing, and nobody to ask.
    #[default]
    None,
    /// The app has it: [`DiffState::text_wanted`] says when.
    Ask,
    /// The new side's lines.
    Here(Vec<String>),
}

impl Whole {
    /// The new side's line `n`, counted from 1.
    pub(super) fn line(&self, n: u32) -> Option<&str> {
        let Whole::Here(lines) = self else { return None };
        lines.get((n as usize).checked_sub(1)?).map(String::as_str)
    }

    pub(super) fn lines(&self) -> &[String] {
        if let Whole::Here(lines) = self { lines } else { &[] }
    }
}

/// `f`'s unchanged ranges, the last as long as the text says.
pub(super) fn gaps(f: &FileDiff, whole: &Whole) -> Vec<Gap> {
    let mut gaps = layout::gaps(f);
    if let (Whole::Here(lines), Some(last)) = (whole, gaps.last_mut()) {
        last.len = Some((lines.len() as u32 + 1).saturating_sub(last.new));
    }
    gaps
}

/// Whether `f`'s patch may stop before the file does: it ends in the unchanged lines git puts
/// after a change, and git had as many as it wanted.
fn goes_on(f: &FileDiff) -> bool {
    f.hunks.last().is_some_and(|h| {
        let after = h.lines.iter().rev().take_while(|l| l.kind == LineKind::Context).count();
        after >= 3 && h.lines.last().is_some_and(|l| !l.no_newline)
    })
}

/// Whether `lines` are the new side of `f`: every line of its patch is there, in its place.
fn is_new_side(f: &FileDiff, lines: &[String]) -> bool {
    f.hunks.iter().flat_map(|h| &h.lines).all(|l| {
        l.new.is_none_or(|n| (n as usize).checked_sub(1).and_then(|i| lines.get(i)).is_some_and(|t| t.trim_end_matches('\r') == l.text.trim_end_matches('\r')))
    })
}

impl DiffState {
    /// Show `files` as [`DiffState::set_files_with_folds`] does, and offer the unchanged lines of
    /// those that are patches where `offer` says the app has the text. A file whose patch is the
    /// same as before keeps the ranges opened in it. The line cursor and the selection stay on their
    /// lines ([`DiffState::put_back`]).
    pub fn set_patches(&mut self, files: Vec<FileDiff>, collapsed: impl Fn(&FileDiff) -> bool, offer: impl Fn(&FileDiff) -> bool) {
        let place = self.place();
        let mut kept = std::collections::HashMap::new();
        for (i, f) in std::mem::take(&mut self.files).into_iter().enumerate() {
            let whole = std::mem::take(&mut self.whole[i]);
            if matches!(whole, Whole::Here(_)) || self.ui[i].revealed.iter().any(|&r| r != (0, 0)) {
                kept.insert(f.path().to_owned(), (f, whole, std::mem::take(&mut self.ui[i].revealed)));
            }
        }
        self.offers = files.iter().map(|f| !f.expandable() && !f.hunks.is_empty() && f.sole_side().is_none() && offer(f)).collect();
        self.kept = kept;
        self.set_files_with_folds(files, collapsed);
        self.put_back(place);
    }

    /// What there is of each of `files`, and what was open in it.
    pub(super) fn take_whole(&mut self, files: &[FileDiff]) -> Vec<(Whole, Option<Vec<(u32, u32)>>)> {
        let (offers, mut kept) = (std::mem::take(&mut self.offers), std::mem::take(&mut self.kept));
        files.iter().enumerate().map(|(i, f)| {
            let offered = offers.get(i).copied().unwrap_or(false);
            let same = kept.remove(f.path()).filter(|(old, ..)| old == f);
            match same {
                Some((_, whole @ Whole::Here(_), revealed)) if offered => (whole, Some(revealed)),
                Some((_, _, revealed)) if f.expandable() => (Whole::None, Some(revealed)),
                _ => (if offered { Whole::Ask } else { Whole::None }, None),
            }
        }).collect()
    }

    /// Whether the unchanged lines of file `f` can be shown.
    pub(crate) fn opens(&self, f: usize) -> bool {
        self.files[f].expandable() || self.whole[f] != Whole::None
    }

    /// Whether range `gap` of file `f` is the end of the file, not known yet to have any lines.
    pub(crate) fn rest_unread(&self, f: usize, gap: usize) -> bool {
        self.whole[f] == Whole::Ask && gap == self.files[f].hunks.len() && goes_on(&self.files[f])
    }

    /// Keeps a press on a range whose lines aren't here yet.
    pub(super) fn ask(&mut self, file: usize, gap: usize, how: Expand) {
        self.asked.push((file, gap, how));
        self.wanted = Some(file);
    }

    /// The file whose text is needed to open what was just pressed, once.
    pub fn text_wanted(&mut self) -> Option<usize> {
        self.wanted.take()
    }

    /// The new side of `file`, asked for by [`DiffState::text_wanted`], opening what was pressed.
    /// `None`, or a text the patch doesn't fit, and its ranges can't be opened: false.
    pub fn set_text(&mut self, file: usize, text: Option<&str>) -> bool {
        if self.whole.get(file) != Some(&Whole::Ask) { return false; }
        let lines: Option<Vec<String>> = text.map(|t| t.lines().map(str::to_owned).collect());
        let lines = lines.filter(|lines| is_new_side(&self.files[file], lines));
        let fits = lines.is_some();
        self.whole[file] = lines.map_or(Whole::None, Whole::Here);
        self.gaps[file] = gaps(&self.files[file], &self.whole[file]);
        self.digits[file] = self.digits[file].max(self.whole[file].lines().len().max(1).ilog10() + 1);
        for side in [Side::Old, Side::New] { self.chunks.borrow_mut().remove_file_side(file as u32, side); }
        self.refresh_file_width(file, false);
        let (now, later): (Vec<_>, Vec<_>) = std::mem::take(&mut self.asked).into_iter().partition(|a| a.0 == file);
        self.asked = later;
        self.rebuild();
        for (file, gap, how) in now { self.expand(file, gap, how); }
        fits
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::diff::{DiffMode, LineRef, parse_patch};

    fn text(change: &str) -> String {
        (1..=60).map(|n| if n == 30 { format!("{change}\n") } else { format!("line {n}\n") }).collect()
    }

    fn patch() -> Vec<FileDiff> {
        let mut patch = String::from("diff --git a/a.rs b/a.rs\n--- a/a.rs\n+++ b/a.rs\n@@ -27,7 +27,7 @@\n");
        for n in 27..=33 {
            patch += &if n == 30 { "-line 30\n+new\n".to_owned() } else { format!(" line {n}\n") };
        }
        parse_patch(&patch)
    }

    fn state() -> DiffState {
        let mut st = DiffState::default();
        st.set_patches(patch(), |_| false, |_| true);
        st
    }

    fn shown(st: &DiffState) -> usize { st.rows.iter().filter(|r| matches!(r, super::super::Row::Ctx { .. })).count() }

    #[test]
    fn a_range_of_a_patch_opens_once_its_file_is_read() {
        let mut st = state();
        assert!(st.opens(0) && st.rest_unread(0, 1), "the lines after the last change are offered too");
        st.expand(0, 0, Expand::Up);
        assert_eq!((shown(&st), st.text_wanted(), st.text_wanted()), (0, Some(0), None), "asked for once");
        assert!(st.set_text(0, Some(&text("new"))));
        assert_eq!(shown(&st), 20, "and what was pressed opens");
        assert_eq!(st.line_text(0, LineRef::new(Side::Old, 7)), Some("line 7"));
        assert_eq!(st.hidden(0, 1), Some(27));
        st.expand(0, 1, Expand::All);
        assert_eq!(st.text_wanted(), None, "the text is kept");
        assert_eq!(st.line_text(0, LineRef::new(Side::New, 60)), Some("line 60"));
        st.set_mode(DiffMode::Split);
        assert_eq!(shown(&st), 47);
        st.set_patches(patch(), |_| false, |_| true);
        assert_eq!(shown(&st), 47, "a reread that finds the same change leaves it open");
    }

    #[test]
    fn a_text_the_patch_does_not_fit_opens_nothing() {
        for other in [Some(text("something else")), None] {
            let mut st = state();
            st.expand(0, 0, Expand::All);
            assert!(!st.set_text(0, other.as_deref()));
            assert!(!st.opens(0) && shown(&st) == 0 && !st.rest_unread(0, 1));
        }
        let mut st = DiffState::new(patch());
        st.expand(0, 0, Expand::All);
        assert_eq!((st.opens(0), st.text_wanted()), (false, None), "nobody to ask");
    }
}
