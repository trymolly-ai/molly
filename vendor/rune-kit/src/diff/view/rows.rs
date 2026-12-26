//! Unified and split diff line row builders, line-number cells, comment `+`, and code cells.

use rune::{Color, Cursor, TextHighlight, icon, rich, text};

use super::marks::RowHighlights;
use super::spans::{layer, tabbed};
use super::*;

impl View {
    /// Molly: the ring round the line cursor, over the line numbers, which covered its start, and as
    /// wide as the view, so both ends show however long the line is.
    fn cursor_ring(&self, width: Option<f32>) -> El {
        let ring = row().key("cursor").absolute(0.0, 0.0).h_full().outline(1.0, -1.0, self.look.focus).inert().a11y_hidden();
        match width {
            Some(w) => ring.w(w).sticky_left(0.0),
            None => ring.w_full(),
        }
    }

    pub(super) fn unified(&self, st: &DiffState, i: usize, f: usize, c: Cell<'_>, highlights: Vec<TextHighlight>, discard: bool) -> El {
        let l = &self.look;
        let selected = st.row_selected(i, None);
        let is_cursor = st.row_cursor(i).is_some();
        let tinted = st.tinted(c.new);
        let tints = l.tints(c.kind).or(tinted.then_some(&l.add));
        let base_fill = if selected { l.selected } else { tints.map_or(l.bg, |t| t.line) };
        let fill = if is_cursor { crate::over(l.hover, base_fill) } else { base_fill };
        let base_gutter = if tinted && !selected { l.add.line } else { l.gutter_fill(c.kind, selected) };
        let gutter_fill = if is_cursor { crate::over(l.hover, base_gutter) } else { base_gutter };
        let digits = st.digits(f);
        let copy = match c.kind {
            LineKind::Context => true,
            LineKind::Added => st.copy_side() == Side::New,
            LineKind::Removed => st.copy_side() == Side::Old,
        };
        // Molly: one address per unified row, shared with the accessible line label.
        // Context and additions use the current file; deletions use the original.
        let (side, number) = c.source();
        let target = self.unified_comment_target(f, c);
        let mut gutter = row()
            .key("gutter")
            .self_stretch()
            .items_stretch()
            .fill(gutter_fill)
            .border_sides([0.0, 1.0, 0.0, 0.0], l.gutter_edge)
            .child(self.bar(c.kind))
            .child(self.number(st, i, f, Some(number), side, c.kind, selected, is_cursor, digits, target.is_some()).key("number"));
        if let Some(at) = target {
            gutter = gutter.child(self.plus(f, at, is_cursor).absolute(BAR + l.plus_x(digits, number), l.plus_y()));
        }
        if !st.wraps() {
            gutter = gutter.sticky_left(0.0);
        }
        let mut line = l.apply_hover_motion(
            row()
                .w_full()
                .min_h(l.line_h())
                .items_start()
                .fill(fill)
                .hover(l.hover)
                .hover_group()
                .role("listitem")
                .focus_selected(selected)
                .label(self.cell_label(&c))
                .child(gutter)
                .child(self.code_or_field(st, f, &c, copy, side, &st.row_key(i).unwrap_or_default(), highlights).key("code"))
                .children(discard.then(|| self.discard(st, i, side, c.kind, is_cursor)).flatten()),
        );
        if is_cursor {
            line = line.child(self.cursor_ring(self.view_w(st, false)));
        }
        line
    }

    #[allow(clippy::too_many_arguments)]
    pub(super) fn split<'a>(
        &self,
        st: &'a DiffState,
        i: usize,
        f: usize,
        old: Option<Cell<'a>>,
        new: Option<Cell<'a>>,
        highlights: RowHighlights,
        discard: bool,
    ) -> El {
        let digits = st.digits(f);
        let single = st.single_column(f);
        let half = |side: Side, c: Option<Cell<'a>>, side_hl: Vec<TextHighlight>| -> El {
            let l = &self.look;
            let key = if side == Side::Old { "old" } else { "new" };
            let mut h = row().key(key).grow(1.0).min_w(0.0).min_h(l.line_h()).items_start().self_stretch();
            let Some(c) = c else {
                return h.fill(l.empty_bg);
            };
            // An unchanged line shows on both sides as context.
            let kind = c.kind;
            let selected = st.row_selected(i, Some(side));
            let is_cursor = st.row_cursor(i) == Some(side);
            let base_fill = if selected { l.selected } else { l.tints(kind).map_or(l.bg, |t| t.line) };
            let fill = if is_cursor { crate::over(l.hover, base_fill) } else { base_fill };
            let n = if side == Side::Old { c.old } else { c.new };
            let mut cell = c;
            if kind == LineKind::Context
                && let Some(line) = n
            {
                cell.text = st.side_line(f, side, line).unwrap_or(c.text);
            }
            let copy = st.copy_side() == side;
            let number = n.unwrap_or_else(|| cell.source().1);
            h = l.apply_hover_motion(h.fill(fill).hover(l.hover).hover_group())
                .role("listitem")
                .focus_selected(selected)
                .label(self.label(DiffLabel::Line { kind: cell.kind, number, text: cell.text }))
                .child(self.bar(kind))
                .child(self.number(st, i, f, n, side, kind, selected, is_cursor, digits, n.is_some_and(|n| self.bind.can_comment(f, LineRef::new(side, n)))).key("n"))
                .child(self.code_or_field(st, f, &cell, copy, side, &st.row_key(i).unwrap_or_default(), side_hl).key("code"))
                .children(discard.then(|| self.discard(st, i, side, kind, is_cursor)).flatten());
            if let Some(at) = n.map(|n| LineRef::new(side, n)).filter(|&at| self.bind.can_comment(f, at)) {
                // Molly: the "+" takes the place of the number it comments on, centred on it.
                h = h.child(self.plus(f, at, is_cursor).absolute(BAR + l.plus_x(digits, at.line), l.plus_y()));
            }
            if is_cursor {
                h = h.child(self.cursor_ring(None));
            }
            h
        };
        let mut line = row().w_full().min_h(self.look.line_h()).items_stretch();
        if let Some(w) = self.view_w(st, false) {
            line = line.w(w).sticky_left(0.0);
        }
        // An added or deleted file has one side: it takes the whole width, as one column.
        match single {
            Some(Side::Old) => line.child(half(Side::Old, old, highlights.old)),
            Some(Side::New) => line.child(half(Side::New, new, highlights.new)),
            None => {
                let divider = col().key("divider").w(1.0).self_stretch().fill(self.look.border);
                line.child(half(Side::Old, old, highlights.old)).child(divider).child(half(Side::New, new, highlights.new))
            }
        }
    }

    fn bar(&self, kind: LineKind) -> El {
        let b = col().key("bar").w(BAR).self_stretch().a11y_hidden();
        match self.look.tints(kind) {
            Some(t) => b.fill(t.bar),
            None => b,
        }
    }

    /// A line-number cell: pressing it selects the line, shift-pressing extends the selection
    /// to it, and dragging down the numbers selects the lines passed.
    #[allow(clippy::too_many_arguments)]
    fn number(&self, st: &DiffState, i: usize, f: usize, n: Option<u32>, side: Side, kind: LineKind, selected: bool, cursor: bool, digits: u32, plus: bool) -> El {
        let l = &self.look;
        let unified = st.mode() == DiffMode::Unified;
        let mut c = row().w(l.number_w(digits)).min_h(l.line_h()).self_stretch().px(8.0).justify_end().items_start().a11y_hidden();
        if !unified {
            let base = l.gutter_fill(kind, selected);
            c = c.fill(if cursor { crate::over(l.hover, base) } else { base }).border_sides([0.0, 1.0, 0.0, 0.0], l.gutter_edge);
        }
        if let Some(n) = n {
            let color = if selected { l.text } else { l.tints(kind).map_or(l.faint, |t| t.number) };
            let digit = text(n.to_string()).font(l.font).color(color);
            // Molly: the number gives way to the "+" while its row is hovered or has the cursor.
            c = c.child(if !plus { digit } else if cursor { digit.opacity(0.0) } else { digit.group_opacity(1.0, 0.0) });
        }
        let at = n.map(|n| LineRef::new(side, n)).or_else(|| {
            let other = if side == Side::Old { Side::New } else { Side::Old };
            unified.then(|| st.row_line(st.rows[i], other).map(|n| LineRef::new(other, n))).flatten()
        });
        let Some(at) = at else { return c };
        self.bind.bind_number_drag(c.cursor(Cursor::Pointer), GutterDrag { file: f, at, side, unified, row_at: i as u32 })
    }

    /// The "+" that appears by the numbers of the hovered or cursor line.
    fn plus(&self, f: usize, at: LineRef, visible: bool) -> El {
        let l = &self.look;
        let mut button = row()
            .key("plus")
            .size(l.glyph(16.0), l.glyph(16.0))
            .center()
            .radius(4.0)
            .fill(l.accent)
            .cursor(Cursor::Pointer)
            .role("button")
            .label(self.label(DiffLabel::CommentLine))
            .child(icon(&PLUS, l.glyph(12.0)).color(l.on_accent));
        if !visible {
            button = button.group_opacity(0.0, 1.0);
        }
        self.bind.bind_plus(button, f, at)
    }

    /// Molly: the Discard key at the end of a changed line, in view however far the code scrolls
    /// sideways. It takes no room, so the code never moves for it.
    fn discard(&self, st: &DiffState, i: usize, side: Side, kind: LineKind, visible: bool) -> Option<El> {
        if kind == LineKind::Context { return None; }
        let (f, h, line) = st.change_at(i, side)?;
        let l = &self.look;
        let (added, removed) = crate::diff::state::change_size(&st.files()[f].hunks[h], line);
        let w = l.glyph(60.0);
        let mut key = row()
            .key("discard")
            .size(w, l.line_h())
            .center()
            .radius(6.0)
            .fill(l.header_bg)
            .border(1.0, l.border)
            .hover(l.hover)
            .cursor(Cursor::Pointer)
            .role("button")
            .label(self.label(DiffLabel::DiscardChange { added, removed }))
            .help(self.label(DiffLabel::DiscardChange { added, removed }))
            .child(text(self.label(DiffLabel::Discard)).font(l.action).color(l.text));
        if !visible { key = key.group_opacity(0.0, 1.0); }
        let key = self.bind.bind_discard(key, f, h, line).absolute(-w - l.glyph(12.0), 0.0);
        Some(row().key("discard-at").w(0.0).h(l.line_h()).sticky_right(0.0).child(key))
    }

    /// The code of a line: syntax colours under word changes, tabs padded to four columns.
    #[allow(clippy::too_many_arguments)]
    pub(super) fn code(&self, st: &DiffState, f: usize, c: &Cell<'_>, copy: bool, side: Side, row_key: &str, highlights: Vec<TextHighlight>) -> El {
        let l = &self.look;
        let (src, n) = match (side, c.old, c.new) {
            (Side::Old, Some(n), _) => (Side::Old, n),
            (Side::New, _, Some(n)) => (Side::New, n),
            _ => c.source(),
        };
        let syntax: Vec<(Range<usize>, Color)> = st
            .highlights_for(f, src, n, c.text)
            .into_iter()
            .map(|(r, p)| (r, l.syntax.paint(p)))
            .collect();
        let word = l.tints(c.kind).map(|t| t.word);
        let spans = layer(c.text.len(), &syntax, word.map_or(&[][..], |_| c.changes), word);
        let split_unwrapped = !st.wraps() && st.mode() == DiffMode::Split;
        let (shown, spans, highlights, pads) = tabbed(c.text, spans, highlights, st.wraps());
        let mut t = rich(shown, spans).font(l.font).color(l.text).key("text");
        if !highlights.is_empty() {
            t = t.text_highlights(highlights);
        }
        t = if st.wraps() { t.w_full() } else { t.nowrap() };
        if split_unwrapped {
            t = t.live_offset(st.split_scroll_x());
        }
        if copy {
            t = t.selectable(true).trailing_space_on_double_click(self.trailing_space_on_double_click).selection_color(l.selection);
            t = pads.into_iter().fold(t, |t, r| t.uncopied(r));
        }
        let mut box_el = col().grow(1.0).min_w(0.0).pl(CODE_PAD.0).pr(CODE_PAD.1);
        if split_unwrapped {
            box_el = box_el.items_start().clip_soft(0.0);
        }
        // Molly: added and removed read apart without their colours too. The sign sits in the space
        // before the code, so nothing moves for it, and it isn't copied.
        let sign = match c.kind {
            LineKind::Added => Some("+"),
            LineKind::Removed => Some("−"),
            LineKind::Context => None,
        };
        if let Some((sign, tint)) = sign.zip(l.tints(c.kind)) {
            box_el = box_el.child(text(sign).key("sign").font(l.font).color(tint.number).a11y_hidden().inert().absolute(((CODE_PAD.0 - l.adv) / 2.0).max(0.0), 0.0));
        }
        let mut code = self.bind.bind_code_hover(
            box_el.child(t),
            side,
            format!("{row_key}.{}", side as u8),
        );
        if c.no_newline {
            let mut eof = text(self.label(DiffLabel::NoNewlineAtEndOfFile)).font(l.said).color(l.muted).opacity(0.6).key("eof").pb(2.0);
            if split_unwrapped {
                eof = eof.nowrap().live_offset(st.split_scroll_x());
            }
            code = code.child(eof);
        }
        code
    }

    pub(super) fn gutter_w(&self, st: &DiffState, f: usize) -> f32 {
        BAR + self.look.number_w(st.digits(f))
    }
}
