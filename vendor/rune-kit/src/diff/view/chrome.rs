//! Structural rows around diff lines: file headers, folded unchanged-range summaries, and
//! empty/binary file notes.

use std::any::Any;

use rune::{Color, Cursor, El, Icon, col, icon, row, text};

use super::{CODE_PAD, DiffLabel, DiffView, View, mode_words};
use crate::diff::FileStatus;
use crate::diff::state::{DiffState, EXPAND_STEP, Expand};

static EXPAND_UP: Icon = Icon {
    name: "kit-diff-expand-up",
    view: 16.0,
    body: r#"<path d="M4.5 9.5L8 6L11.5 9.5" stroke="currentColor" stroke-width="1.25" stroke-linecap="round" stroke-linejoin="round" fill="none"/>"#,
};
static EXPAND_DOWN: Icon = Icon {
    name: "kit-diff-expand-down",
    view: 16.0,
    body: r#"<path d="M4.5 6.5L8 10L11.5 6.5" stroke="currentColor" stroke-width="1.25" stroke-linecap="round" stroke-linejoin="round" fill="none"/>"#,
};
static EXPAND_ALL: Icon = Icon {
    name: "kit-diff-expand-all",
    view: 16.0,
    body: r#"<path d="M5 5.5L8 2.5L11 5.5M5 10.5L8 13.5L11 10.5" stroke="currentColor" stroke-width="1.25" stroke-linecap="round" stroke-linejoin="round" fill="none"/>"#,
};

impl<S: 'static> DiffView<S> {
    /// Override the file header band height in logical points (default `44.0`, scaled by
    /// `Kit::text_scale`). Used by each file's header row, the sticky overlay, the vertical
    /// scroll bar's default top track offset, and [`DiffState`] scroll/navigation estimates.
    ///
    /// Pass `0.0` to hide file headers and the sticky overlay altogether (useful for single-file
    /// views whose enclosing card already draws the header). Non-finite values (`NaN`, `±inf`)
    /// are ignored; negative values clamp to `0.0`. Explicit heights are used verbatim without
    /// applying `Kit::text_scale` a second time.
    ///
    /// ```
    /// # use rune::{row, text};
    /// # use rune_kit::{Kit, diff::{DiffState, DiffView}};
    /// # struct App { diff: DiffState }
    /// # let s = &App { diff: DiffState::default() };
    /// # let k = Kit::neutral(true);
    /// # let _ =
    /// DiffView::new(|s: &App| &s.diff, |s: &mut App| &mut s.diff)
    ///     .header_height(33.0)
    ///     .file_header(|s: &App, file, _| row().w_full().h_full().child(text(s.diff.files()[file].path().to_owned())))
    ///     .build(s, &k)
    /// # ;
    /// ```
    pub fn header_height(mut self, height: f32) -> Self {
        if height.is_finite() {
            self.header_height = Some(if height > 0.0 { height } else { 0.0 });
        }
        self
    }
}

impl View {
    /// The unchanged lines between two hunks, folded: buttons to show more, and the next
    /// hunk's header.
    pub(super) fn gap(&self, st: &DiffState, f: usize, gap: usize) -> El {
        let l = &self.look;
        let file = &st.files()[f];
        let hidden = st.hidden(f, gap).unwrap_or(0);
        let last = gap == file.hunks.len();
        let expandable = st.opens(f);
        let rest = st.rest_unread(f, gap);
        let mut buttons = Vec::new();
        if expandable {
            let mut add = |how: Expand, glyph: &'static Icon, label: String| {
                let btn = l.apply_hover_motion(
                    row()
                        .key(format!("{how:?}"))
                        .size(l.glyph(24.0), l.glyph(24.0))
                        .center()
                        .radius(6.0)
                        .hover(l.hover)
                        .cursor(Cursor::Pointer)
                        .role("button")
                        .label(label)
                        .focusable(true)
                        // Molly: the words say what's there; how to open it shows on the way to it.
                        .child(icon(glyph, l.glyph(16.0)).color(l.muted)).group_opacity(0.0, 1.0),
                );
                buttons.push(self.bind.bind_expand(btn, f, gap, how, false));
            };
            let step = hidden.min(EXPAND_STEP);
            if rest {
                add(Expand::Down, &EXPAND_DOWN, self.label(DiffLabel::ShowMoreLinesBelow(EXPAND_STEP)));
            } else if hidden <= EXPAND_STEP {
                add(Expand::All, &EXPAND_ALL, self.label(DiffLabel::ShowHiddenLines(hidden)));
            } else {
                if gap > 0 {
                    add(Expand::Down, &EXPAND_DOWN, self.label(DiffLabel::ShowMoreLinesBelow(step)));
                }
                if !last {
                    add(Expand::Up, &EXPAND_UP, self.label(DiffLabel::ShowMoreLinesAbove(step)));
                }
            }
        }
        // Molly: two keys take the space before the words too, so the words line up with the code.
        let (more, space) = if buttons.len() > 1 { (14.0, 0.0) } else { (0.0, 14.0) };
        let button_w = self.gutter_w(st, f) + more;
        let buttons = row().key("expand").w(button_w).h(l.gap_h()).center().gap(2.0).children(buttons);
        let mut inner = row().key("inner").h(l.gap_h()).items_center().gap(space).child(buttons);
        if let Some(w) = self.view_w(st, false) {
            inner = inner.max_w(w).sticky_left(0.0);
        }
        if hidden > 0 || rest {
            let words = if rest { DiffLabel::RestOfFile } else { DiffLabel::UnchangedLines(hidden) };
            let count = text(self.label(words)).font(l.said).color(l.muted).key("count");
            let count = if expandable {
                let name = if rest { DiffLabel::RestOfFile } else { DiffLabel::ShowAllLines(hidden) };
                let all = l.apply_hover_motion(row().key("all").px(6.0).h(l.glyph(24.0)).items_center().radius(6.0).hover(l.hover).cursor(Cursor::Pointer).role("button").label(self.label(name)));
                // Molly: the one button beside a short range opens all of it already.
                let all = if hidden > EXPAND_STEP || rest { all.focusable(true) } else { all };
                self.bind.bind_expand(all, f, gap, Expand::All, false).child(count)
            } else {
                row().key("all").px(6.0).child(count)
            };
            inner = inner.child(count);
        }
        let header = file.hunks.get(gap).map(|h| h.header());
        if let Some(header) = &header {
            // Keep raw patch coordinates available without a second set of line numbers.
            inner = inner.help(header.clone());
            if hidden == 0 {
                inner = inner.child(text(header.clone()).font(l.small).color(l.faint).truncate().min_w(0.0).key("header"));
            }
        }
        let label = match header.as_deref() {
            Some(header) => self.label(DiffLabel::UnchangedLinesBefore { count: hidden, header }),
            None if rest => self.label(DiffLabel::RestOfFile),
            None => self.label(DiffLabel::UnchangedLines(hidden)),
        };
        row().w_full().h(l.gap_h()).items_center().fill(l.gap_bg).hover_group().role("group").label(label).child(inner)
    }

    /// A file with no lines to show.
    pub(super) fn note(&self, st: &DiffState, f: usize) -> El {
        let l = &self.look;
        let file = &st.files()[f];
        let kind = if file.binary {
            DiffLabel::BinaryFile
        } else if file.status == FileStatus::Renamed || file.status == FileStatus::Copied {
            DiffLabel::MovedWithoutChanges
        } else if file.status == FileStatus::Added || file.status == FileStatus::Deleted {
            DiffLabel::EmptyFile
        } else if matches!((&file.old_mode, &file.new_mode), (Some(a), Some(b)) if a != b) {
            DiffLabel::ModeChanged
        } else {
            DiffLabel::NoChanges
        };
        let msg = self.label(kind);
        let mut inner = row().key("inner").h(l.note_h()).items_center().pl(self.gutter_w(st, f) + CODE_PAD.0).child(text(msg.clone()).font(l.said).color(l.muted));
        if let Some(w) = self.view_w(st, false) {
            inner = inner.max_w(w).sticky_left(0.0);
        }
        row().w_full().h(l.note_h()).fill(l.bg).role("note").label(msg).child(inner)
    }

    pub(super) fn file_header(&self, s: &dyn Any, st: &DiffState, f: usize, sticky: bool) -> El {
        let header_h = self.header_h();
        if header_h <= 0.0 {
            return col().w_full().h(0.0).a11y_hidden();
        }
        let l = &self.look;
        let file = &st.files()[f];
        let collapsed = st.collapsed(f);
        let (old, new) = (file.old_path.as_deref(), file.new_path.as_deref());
        let (adds, dels) = st.counts(f);
        let renamed_from = (file.status == FileStatus::Renamed).then_some(old).flatten();
        let label = self.label(DiffLabel::FileSummary {
            path: file.path(),
            renamed_from,
            additions: adds,
            deletions: dels,
        });
        // In the list, as wide as the view and held to its left edge while the code scrolls
        // sideways, so the counts and actions stay in sight.
        let pin = |h: El| match (sticky, self.view_w(st, false)) {
            (false, Some(w)) => h.w(w).sticky_left(0.0),
            _ => h,
        };
        if let Some(custom) = self.bind.file_header(s, f, collapsed) {
            let inner = row().key("inner").w_full().grow(1.0).min_w(0.0).min_h(0.0).items_center().child(custom);
            return pin(col().w_full().h(header_h).role("heading").label(label)).child(inner);
        }
        let toggle_label = self.label(if collapsed { DiffLabel::ExpandFile } else { DiffLabel::CollapseFile });
        let toggle = l.apply_hover_motion(
            row()
                .key("toggle")
                .size(l.glyph(24.0), l.glyph(24.0))
                .center()
                .radius(6.0)
                .hover(l.hover)
                .cursor(Cursor::Pointer)
                .role("button")
                .focusable(true)
                .label(toggle_label).expanded(!collapsed)
                .child(icon(if collapsed { l.triangle_right } else { l.triangle_down }, l.glyph(16.0)).color(l.muted)),
        );
        let toggle = self.bind.bind_toggle_file(toggle, f, sticky);
        // Molly: a run of closed files is a list to look down: no lines between them, and color
        // only once a file is open.
        let after_closed = collapsed && !sticky && f > 0 && st.collapsed(f - 1);
        let path = |p: &str, c: Color| text(p.to_owned()).font(l.label).color(c).truncate_head().min_w(0.0).shrink();
        let mut name = row().key("path").items_center().gap(6.0).min_w(0.0).shrink();
        name = match (file.status, old, new) {
            (FileStatus::Renamed | FileStatus::Copied, Some(a), Some(b)) => {
                name.child(path(a, l.muted).key("old")).child(text("→").font(l.label).color(l.faint).key("arrow")).child(path(b, l.text).key("new"))
            }
            // Molly: the name, then its folder a step quieter, as files read everywhere else.
            _ => {
                let (dir, base) = file.path().rsplit_once('/').unwrap_or(("", file.path()));
                name.child(path(base, l.text).shrink_by(0.0).max_w(l.glyph(320.0)).key("new"))
                    .children((!dir.is_empty()).then(|| path(dir, l.faint).key("dir")))
            }
        };
        let status_color = match file.status {
            FileStatus::Added => Some(l.add.count),
            FileStatus::Deleted => Some(l.del.count),
            FileStatus::Renamed | FileStatus::Copied => Some(l.muted),
            FileStatus::Modified => None,
        };
        // Molly: the name starts the line. What folds the file follows it, and shows only while the
        // pointer or the keyboard is there. So do the counts of an open file.
        let when_open = |e: El| if collapsed { e } else { e.group_opacity(0.0, 1.0) };
        let ink = |c: Color| if collapsed { l.muted } else { c };
        let mut inner = row().key("inner").w_full().grow(1.0).pl(16.0).pr(10.0).gap(8.0).items_center().child(name);
        if let Some(color) = status_color {
            inner = inner.child(text(self.label(DiffLabel::FileStatus(file.status))).font(l.said).color(ink(color)).key("status"));
        }
        if let (Some(a), Some(b)) = (&file.old_mode, &file.new_mode)
            && a != b
        {
            inner = inner.child(text(mode_words(a, b)).font(l.said).color(l.faint).key("mode"));
        }
        inner = inner.child(toggle.group_opacity(0.0, 1.0)).child(row().key("space").grow(1.0).a11y_hidden());
        if let Some(lead) = self.bind.header_lead(s, f) {
            inner = inner.child(lead.key("lead"));
        }
        if adds > 0 {
            inner = inner.child(when_open(text(format!("+{adds}")).font(l.small).color(ink(l.add.count)).key("adds")));
        }
        if dels > 0 {
            inner = inner.child(when_open(text(format!("−{dels}")).font(l.small).color(ink(l.del.count)).key("dels")));
        }
        if let Some(actions) = self.bind.header_action(s, f) {
            inner = inner.child(actions.key("actions"));
        }
        let line = |key: &'static str, c: Color| col().key(key).w_full().h(1.0).fill(c).a11y_hidden();
        let h = pin(col().w_full().h(header_h).fill(l.header_bg).role("heading").label(label).hover_group());
        // Molly: a closed file opens wherever its row is pressed.
        let h = if collapsed { self.bind.bind_toggle_file(l.apply_hover_motion(h.hover(l.hover).cursor(Cursor::Pointer)), f, sticky) } else { h };
        h.child(line("top", if f > 0 && !sticky && !after_closed { l.border } else { l.header_bg }))
            .child(inner)
            // Molly: one line between two files. Only the head held at the top needs one under it.
            .child(line("bottom", if sticky { l.border } else { l.header_bg }))
    }
}

#[cfg(test)]
#[path = "chrome_tests.rs"]
mod tests;
