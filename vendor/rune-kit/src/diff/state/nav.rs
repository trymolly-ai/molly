//! Scrolling, viewport tracking, sticky file headers, hunk/file navigation, and key bindings.

use rune::{Key, KeyEvent, Tx};

use super::{DiffAction, DiffState, Expand, FILE_TAIL, GAP_H, HEADER_H, LINE_H, LineRef, NOTE_H, Row};
use crate::diff::Side;

impl DiffState {
    pub fn visible_file(&self) -> usize {
        self.visible
    }

    /// Scroll `file`'s header to the top.
    pub fn scroll_to_file(&mut self, file: usize, tx: &mut Tx) {
        let Some(&r) = self.file_rows.get(file) else { return };
        self.reveal_at_top(r, tx);
        self.visible = file;
        self.nav = Some(r);
    }

    /// Scroll to `file`'s line `at`, opening the range it's in if it's hidden, and put it
    /// below the header.
    pub fn scroll_to_line(&mut self, file: usize, at: LineRef, tx: &mut Tx) {
        if self.collapsed(file) {
            self.set_collapsed(file, false);
        }
        if !self.row_of.contains_key(&(file as u32, at.side, at.line)) {
            let gap = self.gaps.get(file).and_then(|g| {
                g.iter().position(|g| {
                    let first = if at.side == Side::Old { g.old } else { g.new };
                    at.line >= first && g.len.is_none_or(|n| u64::from(at.line) < u64::from(first) + u64::from(n))
                })
            });
            if let Some(gap) = gap {
                self.expand(file, gap, Expand::All);
            }
        }
        let Some(&r) = self.row_of.get(&(file as u32, at.side, at.line)) else { return };
        self.reveal_below_header(r, tx);
        self.visible = file;
        self.nav = Some(r);
    }

    /// Bring the next (or previous) hunk to just below the sticky header.
    pub fn next_hunk(&mut self, forward: bool, tx: &mut Tx) -> bool {
        let from = self.position();
        let target = if forward {
            self.hunk_rows.iter().copied().find(|&r| r > from)
        } else {
            self.hunk_rows.iter().rev().copied().find(|&r| r < from)
        };
        let Some(r) = target else { return false };
        let Some(&row) = self.rows.get(r as usize) else { return false };
        self.reveal_below_header(r, tx);
        self.visible = row.file();
        self.nav = Some(r);
        true
    }

    /// Scroll to the next (or previous) file's header.
    pub fn next_file(&mut self, forward: bool, tx: &mut Tx) -> bool {
        let Some(&row) = self.rows.get(self.position() as usize) else { return false };
        let at = row.file();
        let target = if forward { at + 1 } else { at.wrapping_sub(1) };
        let Some(f) = (target < self.files.len()).then_some(target) else { return false };
        self.scroll_to_file(f, tx);
        true
    }

    /// The row under the sticky header: where navigation last put it, unless the list has
    /// scrolled away since.
    pub(super) fn position(&self) -> u32 {
        let top = self.row_below_header();
        match (self.nav, top) {
            (Some(n), Some(t)) if t.abs_diff(n) <= 3 => n,
            (_, Some(t)) => t,
            (Some(n), None) => n,
            (None, None) => 0,
        }
    }

    pub(super) fn row_below_header(&self) -> Option<u32> {
        if self.visible_rows.is_empty() {
            return None;
        }
        let mut r = self.visible_rows.start;
        if self.sticky().is_some() {
            let mut room = 0.0;
            while r + 1 < self.rows.len() && room < self.header_h() {
                room += self.estimate(r);
                r += 1;
            }
        }
        Some(r as u32)
    }

    /// Handle a key for the diff: `Up`/`Down`/`Home`/`End`/`PageUp`/`PageDown` move the line
    /// cursor (with `Shift` extending the selection), `Left`/`Right` switch sides in split mode,
    /// `Space` toggles selection on the cursor line, `j`/`k` jump hunks, `]`/`[` jump files,
    /// `Escape` clears the line selection, and `Cmd/Ctrl+C` copies it. Call it from the app's
    /// window `on_key` or from an element's `on_key` wrapping [`DiffView`](crate::diff::DiffView);
    /// it returns whether it took the key.
    ///
    /// Use [`DiffState::handle_key`] (or [`DiffView::focusable`](crate::diff::DiffView::focusable))
    /// when the caller also needs `on_select` notifications or `Enter` comment activation; `key`
    /// leaves `Enter` unhandled (`false`) because it has no comment callback.
    ///
    /// Navigation and `Escape` are ignored while an editable text field has focus, while focus
    /// sits inside an annotation widget, or when an unrelated control outside this diff has focus.
    pub fn key(&mut self, ev: &KeyEvent, tx: &mut Tx) -> bool {
        matches!(self.handle_key(ev, tx), DiffAction::Handled | DiffAction::Select(_))
    }

    pub(super) fn allows_key(&self, tx: &Tx) -> bool {
        if tx.text_focused() {
            return false;
        }
        if tx.focused().is_none() || tx.key_on_focused() {
            return true;
        }
        let scope = self.view_scope.borrow();
        if scope.root.is_empty() || !tx.focus_within(&scope.root) {
            return false;
        }
        self.annotations.is_empty() || !self.focus_in_annotation(tx, &scope.rows)
    }

    fn focus_in_annotation(&self, tx: &Tx, rows_prefix: &str) -> bool {
        let mut selector = String::new();
        for key in self.by_line.keys() {
            let Some(&row) = self.row_of.get(key) else { continue };
            let Some(row_key) = self.keys.get(row as usize) else { continue };
            selector.clear();
            selector.push_str(rows_prefix);
            selector.push('/');
            selector.push_str(row_key);
            selector.push_str("/notes");
            if tx.focus_within(&selector) {
                return true;
            }
        }
        false
    }

    /// The scroll viewport's rect.
    pub(crate) fn set_viewport(&self, r: [f32; 4]) {
        self.view_w.set(r[2]);
    }

    /// The height the view draws a code line at, so row estimates match what it lays out.
    pub(crate) fn set_line_height(&self, h: f32) {
        self.line_h.set(if h > 0.0 { h } else { LINE_H });
    }

    /// Explicit file header band height from the view, or `None` to use `HEADER_H * text_scale`.
    pub(crate) fn set_header_height(&self, h: Option<f32>) {
        self.header_h.set(h.and_then(|v| v.is_finite().then(|| if v > 0.0 { v } else { 0.0 })));
    }

    pub(crate) fn set_text_scale(&self, s: f32) {
        self.text_scale.set(s);
    }

    pub(crate) fn set_view_scope(&self, root: &str, scroll_path: &str) {
        let mut scope = self.view_scope.borrow_mut();
        if scope.root != root {
            scope.root.clear();
            scope.root.push_str(root);
        }
        let want_rows_len = scroll_path.len() + "/rows".len();
        if scope.rows.len() != want_rows_len
            || !scope.rows.starts_with(scroll_path)
            || !scope.rows.ends_with("/rows")
        {
            scope.rows.clear();
            scope.rows.reserve(want_rows_len);
            scope.rows.push_str(scroll_path);
            scope.rows.push_str("/rows");
        }
    }

    /// Molly: remembers the row a Tab was pressed in, for [`DiffState::tab_on`]. The head held at the
    /// top comes after the rows, so there it's still the last of them.
    pub(crate) fn note_tab(&mut self, ev: &KeyEvent, tx: &Tx) -> bool {
        if ev.key != Key::Tab || ev.mods != rune::Mods::default() { return false; }
        self.tab_from = if self.in_sticky(tx) { self.last_shown_row() } else { self.focused_row(tx) };
        self.tab_from.is_some()
    }

    pub(crate) fn finish_tab(&mut self) {
        self.tab_from = None;
    }

    /// Molly: only the rows around what shows are built, so Tab from the last button in them left
    /// the diff, however many files were still to come. Goes on to the next row with a button.
    pub(crate) fn tab_on(&mut self, tx: &mut Tx) -> bool {
        let Some(from) = self.tab_from.take().filter(|_| tx.focus_visible()) else { return false };
        let next = (from as usize + 1..self.rows.len()).find(|&r| match self.rows[r] {
            Row::File(_) => self.header_h() > 0.0,
            Row::Gap { f, .. } => self.opens(f as usize),
            row => self.has_annotation.get() && self.row_has_annotations(row),
        });
        let Some(key) = next.and_then(|r| self.keys.get(r)) else { return false };
        self.scroll_key_into_view(key, tx);
        tx.focus_when_shown(key.clone(), true);
        true
    }

    /// The row that holds what has focus.
    fn focused_row(&self, tx: &Tx) -> Option<u32> {
        let scope = self.view_scope.borrow();
        let (_, rest) = tx.focused_path()?.split_once(&format!("/{}/", scope.rows))?;
        let key = rest.split('/').next()?;
        self.keys.iter().position(|k| k == key).map(|r| r as u32)
    }

    fn in_sticky(&self, tx: &Tx) -> bool {
        tx.focus_within(&format!("{}/sticky", self.view_scope.borrow().root))
    }

    fn last_shown_row(&self) -> Option<u32> {
        self.visible_rows.end.min(self.rows.len()).checked_sub(1).map(|r| r as u32)
    }

    /// Molly: the key of `file`'s head in the list.
    pub(crate) fn file_key(&self, file: usize) -> Option<String> {
        self.keys.get(*self.file_rows.get(file)? as usize).cloned()
    }

    /// Molly: keep range `gap`'s buttons on screen as its lines open above them.
    pub(crate) fn reveal_gap(&self, file: usize, gap: usize, tx: &mut Tx) {
        let at = Row::Gap { f: file as u32, gap: gap as u32 };
        if let Some(key) = self.rows.iter().position(|&r| r == at).and_then(|r| self.keys.get(r)) {
            self.scroll_key_into_view(key, tx);
        }
    }

    /// Molly: the key of the last built view.
    pub(crate) fn root_key(&self) -> String {
        self.view_scope.borrow().root.clone()
    }

    pub(crate) fn header_h(&self) -> f32 {
        self.header_h.get().unwrap_or_else(|| HEADER_H * self.text_scale.get())
    }

    pub(crate) fn view_width(&self) -> f32 {
        self.view_w.get()
    }

    /// The virtual list's visible row range changed to `rows`: returns the file to report, and whether
    /// what is held at the top or the ring round the whole view changed.
    pub(crate) fn set_visible_rows(&mut self, rows: std::ops::Range<usize>) -> (Option<usize>, bool) {
        let before = (self.sticky(), self.cursor_in_sight());
        self.visible_rows = rows;
        if let Some(&r) = self.rows.get(self.visible_rows.start) {
            self.visible = r.file();
        }
        let reported = (!self.files.is_empty() && self.reported != Some(self.visible)).then(|| {
            self.reported = Some(self.visible);
            self.visible
        });
        (reported, (self.sticky(), self.cursor_in_sight()) != before)
    }

    /// Molly: whether the line with the cursor shows, and not only behind the head held at the top.
    pub(crate) fn cursor_in_sight(&self) -> bool {
        self.cursor_row().is_some_and(|r| {
            self.visible_rows.is_empty() || (r < self.visible_rows.end && self.row_below_header().is_none_or(|top| r as u32 >= top))
        })
    }

    /// The row reached by moving `y` points vertically from the top of row `from`.
    pub(crate) fn row_from(&self, from: u32, mut y: f32) -> Option<u32> {
        let mut r = usize::try_from(from).ok()?.min(self.rows.len().checked_sub(1)?);
        while y < 0.0 && r > 0 {
            r -= 1;
            y += self.estimate(r);
        }
        while r + 1 < self.rows.len() {
            let h = self.estimate(r);
            if y < h {
                break;
            }
            y -= h;
            r += 1;
        }
        Some(r as u32)
    }

    /// The visible file's header has scrolled above the viewport's top, so a copy of it sticks
    /// there.
    pub(crate) fn sticky(&self) -> Option<usize> {
        if self.files.is_empty() || self.visible_rows.is_empty() || self.header_h() <= 0.0 {
            return None;
        }
        let f = self.visible;
        let header = *self.file_rows.get(f)? as usize;
        (self.visible_rows.start > header).then_some(f)
    }

    /// Keep cursor row `r` inside the viewport and clear of any sticky file header.
    pub(super) fn reveal_cursor(&self, r: u32, tx: &mut Tx) {
        let Some(key) = self.keys.get(r as usize) else { return };
        if self.visible_rows.is_empty() {
            self.scroll_key_into_view(key, tx);
            return;
        }
        if self.row_below_header().is_some_and(|top| r < top) {
            self.reveal_below_header(r, tx);
        } else if (r as usize).saturating_add(1) >= self.visible_rows.end {
            self.scroll_key_into_view(key, tx);
        }
    }

    pub(super) fn scroll_key_into_view(&self, key: &str, tx: &mut Tx) {
        let root = &self.view_scope.borrow().root;
        if root.is_empty() {
            tx.scroll_into_view(key.to_owned());
        } else {
            tx.scroll_into_view_in(root.clone(), key.to_owned());
        }
    }

    /// Scroll so row `r` is at the top.
    fn reveal_at_top(&self, r: u32, tx: &mut Tx) {
        let Some(key) = self.keys.get(r as usize) else { return };
        // Molly: the lines of a file folded just now would close up after this had landed, and
        // carry the row off the top with them.
        tx.instant();
        // Molly: straight there. By way of the end, focus going to the row was lost on the way.
        tx.scroll_key_to(key.clone(), 0.0);
    }

    /// Scroll so row `r` sits just below the sticky header: the row a header's height above
    /// it goes to the top.
    pub(super) fn reveal_below_header(&self, r: u32, tx: &mut Tx) {
        let mut top = r as usize;
        if top >= self.rows.len() {
            return;
        }
        let mut room = 0.0;
        while top > 0 && room < self.header_h() {
            if matches!(self.rows[top], Row::File(_)) {
                break;
            }
            top -= 1;
            room += self.estimate(top);
        }
        self.reveal_at_top(top as u32, tx);
    }

    /// Whether row `i` is the last of a file's code and another file follows.
    pub(crate) fn ends_file(&self, i: usize) -> bool {
        self.header_h() > 0.0 && !matches!(self.rows[i], Row::File(_)) && matches!(self.rows.get(i + 1), Some(Row::File(_)))
    }

    fn estimate(&self, r: usize) -> f32 {
        let tail = if self.ends_file(r) { FILE_TAIL * self.text_scale.get() } else { 0.0 };
        tail + match self.rows[r] {
            Row::File(_) => self.header_h(),
            Row::Note(_) => NOTE_H * self.text_scale.get(),
            Row::Gap { .. } => GAP_H * self.text_scale.get(),
            _ => self.line_h.get(),
        }
    }
}
