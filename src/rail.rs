//! Right workspace tools page sitting beside the main chat sheet:
//! 1. Changes  — the branch and every change against the last commit, as foldable diffs
//! 2. Files    — the folder's tree, and an open file beside it (see `files_view.rs`)
//! 3. Browser  — Chromium pages with tabs and navigation (see `browser_view.rs`)
//! 4. Terminal — the user's login shell, full canvas (see `terminal.rs`)

use crate::streamer::{self, one_line, text};
use rune::{El, Icon, col, icon, row};
use rune_kit::Kit;
use rune_kit::diff::{Annotation, FileStatus, LineRange, LineRef};

use crate::find_bar::{self, Found};
use crate::overlays::dialogs::quiet_labeled;
use crate::pages::empty::empty;
use crate::state::{ChangedLines, Molly, RailTab};
use crate::theme::MollyColors;
use crate::{icons, theme};

/// Each tool's bar under the rail header (the Changes head, the browser's navigation, the files
/// filter and viewer head, the tab strip): one height, one quiet row.
pub const BAR_H: f32 = 44.0;
/// Where a bar's first word or glyph starts, and where its last glyph ends: the header's line.
pub const INSET: f32 = 16.0;
/// A bar that starts or ends with a 28pt icon button pads it this much, so its 16pt glyph
/// still lands on [`INSET`].
pub const BTN_INSET: f32 = INSET - 6.0;

pub fn search_input(edit: &rune::TextEdit) -> rune_kit::TextInput {
    rune_kit::TextInput::new(edit)
        .plain()
        .leading_icon(&icons::SEARCH)
        .leading_icon_size(theme::ICON_ROW)
        .height(28.0)
        .width(None)
}

pub fn quiet_field(key: &'static str, input: El, focused: bool, k: &Kit, mc: &theme::MollyColors) -> El {
    row()
        .key(key)
        .w_full()
        .h(28.0)
        .center_y()
        .radius(theme::RADIUS_TRACK)
        .fill(if focused { mc.selected } else { mc.hover })
        .focus_visible_within_ring(1.0, -1.0, k.c.border_focus)
        .hover(mc.hover)
        .press(mc.press)
        .child(input.grow(1.0).min_w(0.0))
}

pub(crate) const TOOLS: [(RailTab, &str, &Icon); 4] = [
    (RailTab::Changes, "Changes", &icons::DIFF),
    (RailTab::Files, "Files", &icons::FILES),
    (RailTab::Browser, "Browser", &icons::GLOBE),
    (RailTab::Terminal, "Terminal", &icons::TERMINAL),
];

pub(crate) fn select_tool(s: &mut Molly, tab: RailTab) {
    (s.rail_tab, s.rail_alone) = (tab, None);
    if tab == RailTab::Changes {
        s.refresh_rail_diff();
    } else if tab == RailTab::Files {
        s.refresh_files_view();
        s.refresh_files_index();
    }
}

fn tab_button(
    tab: RailTab,
    label: &'static str,
    glyph: &'static Icon,
    width: f32,
    active: bool,
    k: &Kit,
    mc: &theme::MollyColors,
) -> El {
    let c = &k.c;
    let key = match tab {
        RailTab::Changes => "rail-tab-changes",
        RailTab::Browser => "rail-tab-browser",
        RailTab::Files => "rail-tab-files",
        RailTab::Terminal => "rail-tab-terminal",
    };
    // One weight in every state, so picking a tab never moves its neighbours.
    let ink = if active { c.text_base } else { c.text_muted };
    let compact = width < theme::RAIL_MIN_W;
    row()
        .key(key)
        .role("tab")
        .label(label)
        .help(if compact { label } else { "" })
        .a11y_selected(active)
        .focusable(true)
        .h(28.0)
        .px(if !compact && width < 400.0 { 4.0 } else { 8.0 })
        .gap(8.0)
        .center_y()
        .radius(theme::RADIUS_ROW)
        .fill(if active { mc.selected } else { mc.transparent })
        .border(1.0, if active { mc.chosen_edge } else { mc.transparent })
        .hover(mc.hover)
        .press(mc.press)
        .on_press_tx(move |s: &mut Molly, tx| {
            select_tool(s, tab);
            // Choosing the terminal is to type in it.
            if tab == RailTab::Terminal {
                tx.focus_when_shown("terminal-screen", false);
            }
        })
        .child(if compact {
            icon(glyph, theme::ICON_TOOL).color(ink)
        } else {
            text(label).font(k.ty.ui_compact).color(ink)
        })
}

fn build_changes(s: &Molly, width: f32, k: &Kit, mc: &theme::MollyColors) -> El {
    let c = &k.c;
    let Some(proj) = s.current_project() else {
        return empty(
            "No folder open",
            None,
            Some(quiet_labeled("rail-add-project", "Open folder", k, mc, |s| s.open_add_project())),
            k,
        );
    };

    let files = s.rail_diffs.files();
    let git_button = crate::git_actions::head_button(s, k, mc);
    let mut summary = row().key("changes-summary").gap(6.0).center_y().shrink().min_w(0.0);
    if !files.is_empty() {
        let n = files.len();
        let total = s.auto_refresh.total_files;
        let done = s.reviewed_count();
        let label = if done > 0 {
            format!("{done} of {n} reviewed")
        } else if total > n {
            format!("{n} of {total} files")
        } else if n == 1 {
            "1 file".into()
        } else {
            format!("{n} files")
        };
        let shown = if width >= 360.0 {
            label.clone()
        } else if done > 0 {
            format!("{done} of {n}")
        } else if total > n {
            format!("{n} of {total}")
        } else {
            label.clone()
        };
        let mut detail = label;
        let open = s.overlay == Some(crate::state::Overlay::ChangedFiles);
        summary = summary
            .role("button")
            .focusable(true)
            .expanded(open)
            .h(28.0)
            .px(6.0)
            .radius(theme::RADIUS_ROW)
            .fill(if open { mc.selected } else { mc.transparent })
            .hover(mc.hover)
            .press(mc.press)
            .on_press(Molly::open_changed_files);
        // The smallest bar keeps its room for what is compared.
        summary = summary.children(
            (width >= 300.0).then(|| one_line(shown).font(k.ty.small).color(c.text_muted).min_w(0.0).shrink()),
        );
        if total <= n && s.auto_refresh.partial.is_empty() {
            let (adds, dels) =
                (0..n).map(|i| s.rail_diffs.counts(i)).fold((0, 0), |(a, d), (adds, dels)| (a + adds, d + dels));
            detail = format!("{detail}, +{adds} −{dels}");
        }
        summary = summary
            .child(icon(&icons::CHEVRON_DOWN, 12.0).color(c.text_muted))
            .label(streamer::plain(&format!("Show changed files · {detail}")))
            .help(streamer::plain(&detail));
    }
    // The chat header already names its folder; say it here only when the rail shows another.
    let mut where_ = row().grow(1.0).min_w(0.0).gap(8.0).center_y();
    if crate::shell::header_project(s).map(|p| p.id) != Some(proj.id) {
        where_ = where_.child(one_line(proj.name.clone()).font(k.ty.ui).color(c.text_base).shrink().min_w(24.0));
    }
    // One review line: what is being compared, how much changed, and the next Git action.
    // A checkpoint appearing must not push the first diff down under the pointer.
    let head = row().key("changes-head").w_full().h(BAR_H).pl(BTN_INSET).pr(BTN_INSET).gap(8.0).center_y();
    let finding = s.diff_find.open && !files.is_empty();
    let head = if finding {
        head.child(crate::diff_find::bar(s, k, mc))
    } else if s.writing_commit() {
        head.children(crate::git_actions::writing_head(s, width, k, mc))
    } else {
        let undo = s.discard_to_undo().map(|file| {
            let words = if width >= 420.0 { "Undo discard" } else { "Undo" };
            crate::overlays::dialogs::quiet_labeled("changes-undo", words, k, mc, |s| {
                s.undo_last();
            })
            .label(streamer::plain(&format!("Undo discard in {file}")))
            .help(streamer::plain(&format!("Bring back what was in {file} ({})", crate::keys::label("⌘Z"))))
        });
        head.child(where_.child(crate::checkpoints_view::scope_control(s, k, mc)).children(undo))
            .child(summary)
            .children(git_button)
    };
    // Keep the draft reachable when its inline anchor is folded or missing after a refresh.
    let head = col()
        .w_full()
        .child(head)
        .children(crate::git_actions::failed_line(s, k, mc))
        .children((s.diff_note.is_some() && !diff_note_inline(s)).then(|| diff_note_card(s, k, mc)));

    if files.is_empty() {
        if s.changes_reading() && (s.rail_branch.is_empty() || s.auto_refresh.returning) {
            return col().w_full().grow(1.0).child(head).child(
                col().w_full().grow(1.0).center().child(text("Reading changes").font(k.ty.ui).color(c.text_muted)),
            );
        }
        if let Some(why) = &s.auto_refresh.error {
            let again = quiet_labeled("changes-retry", "Try again", k, mc, Molly::refresh_rail_diff);
            return col().w_full().grow(1.0).child(head).child(empty(why.clone(), None, Some(again), k));
        }
        if let Some(empty) = crate::checkpoints_view::turn_empty(s, k, mc) {
            return col().w_full().grow(1.0).child(head).child(empty);
        }
        if let Some((message, pushed)) = s.just_committed() {
            let said = if pushed { "Committed and pushed" } else { "Committed" };
            return col()
                .w_full()
                .grow(1.0)
                .child(head)
                .child(empty(message.to_owned(), Some(said.into()), None, k).key("changes-committed"));
        }
        let files = quiet_labeled("changes-files", "Browse files", k, mc, |s| select_tool(s, RailTab::Files));
        return col().w_full().grow(1.0).child(head).child(empty("No uncommitted changes", None, Some(files), k));
    }

    // A line doesn't say whose it is, so what's read aloud opens once every file has.
    let shown = s.streamer.changed.iter().all(|path| streamer::file_shown(path));
    let named =
        files.iter().any(|f| [&f.old_path, &f.new_path].into_iter().flatten().any(|path| streamer::hides(path)));
    let look = drawn_later(k);
    let diff = rune_kit::diff::DiffView::new(|s: &Molly| &s.rail_diffs, |s: &mut Molly| &mut s.rail_diffs)
        .key("changes-diff")
        .labels(move |label| match label {
            rune_kit::diff::DiffLabel::EmptyFile => Some("No lines to show".into()),
            rune_kit::diff::DiffLabel::BinaryFile => Some("No preview for this kind of file".into()),
            rune_kit::diff::DiffLabel::ModeChanged => Some("No lines changed".into()),
            rune_kit::diff::DiffLabel::Line { kind, number, text } if !shown && streamer::hides(text) => {
                use rune_kit::diff::LineKind::*;
                let what = match kind {
                    Added => "added",
                    Removed => "removed",
                    _ => "unchanged",
                };
                Some(format!("{what} line {number}: {}", streamer::plain(text)))
            }
            rune_kit::diff::DiffLabel::FileSummary { path, renamed_from, additions, deletions } if named => {
                let from = renamed_from
                    .map(|old| format!(", renamed from {}", streamer::file_plain(path, old)))
                    .unwrap_or_default();
                Some(format!("{}{from}, {additions} added, {deletions} removed", streamer::file_plain(path, path)))
            }
            _ => None,
        })
        .text_highlights(|s: &Molly, file, at| {
            let diffs = &s.rail_diffs;
            diffs.line_text(file, at).map(|said| streamer::line(diffs.files()[file].path(), said)).unwrap_or_default()
        })
        .header_actions(head_actions)
        .header_lead({
            let look = look.clone();
            move |s: &Molly, file| look(&|k, mc| head_keys(s, file, k, mc))
        })
        .header_height(32.0)
        .focusable(true)
        .on_comment(open_diff_note)
        .on_text(Molly::read_around)
        .marks(crate::diff_find::marks)
        .on_discard(Molly::has_parts, |s: &mut Molly, file, hunk, line, tx| {
            s.press_discard(file, Some((hunk, line)), tx.clock())
        })
        .annotation({
            let look = look.clone();
            move |s: &Molly, _: &rune_kit::diff::Annotation| look(&|k, mc| diff_note_card(s, k, mc))
        })
        // File heads sit flat on the card, set off by the diff's own hairlines.
        .look(theme::diff_look(k, mc))
        .scroll_bar(true);
    let diff = if named {
        diff.file_header(move |s: &Molly, file, folded| look(&|k, mc| file_head(s, file, folded, k, mc)))
    } else {
        diff
    }
    .build(s, k)
    .motion(rune::Spring::NONE);
    let partial = &s.auto_refresh.partial;
    let note = partial.first().map(|first| {
        let msg =
            if partial.len() == 1 { first.clone() } else { format!("{} files aren’t shown whole", partial.len()) };
        row()
            .key("changes-partial")
            .w_full()
            .h(28.0)
            .center_y()
            .px(INSET)
            .help(streamer::plain(&partial.join("\n")))
            .child(text(msg).font(k.ty.small).color(c.text_muted).truncate_middle().min_w(0.0))
    });
    col().w_full().grow(1.0).min_h(0.0).child(head).children(note).child(
        col()
            .w_full()
            .grow(1.0)
            .min_h(0.0)
            .motion(rune::Spring::NONE)
            .clip_y()
            .on_key(|s: &mut Molly, ev, tx| s.review_key(ev, tx))
            .child(diff),
    )
}

/// The look a diff's own rows are drawn in. Rune draws them after the view is built, past where
/// the chosen theme is known.
pub(crate) fn drawn_later(k: &Kit) -> impl Fn(&dyn Fn(&Kit, &MollyColors) -> El) -> El + Clone + use<> {
    let (theme, dark, reduced) = (theme::capture(), k.dark, k.motion.control == rune::Spring::NONE);
    move |draw| theme::in_frame(theme.clone(), || draw(&theme::kit(dark, reduced), &theme::colors(dark)))
}

/// What ends a file's head in Changes: the key that shows its addresses, where it holds any.
fn head_actions(s: &Molly, file: usize) -> El {
    let path = s.rail_diffs.files()[file].path();
    row().center_y().children(streamer::file_key("changes-emails", path).filter(|_| s.streamer.changed.contains(path)))
}

/// What comes before the counts on a file's head: the keys that discard its changes and mark it
/// reviewed. They show while the pointer or the keyboard is on the head, and take no room from its
/// name until then. The mark of a reviewed file stays.
fn head_keys(s: &Molly, file: usize, k: &Kit, mc: &MollyColors) -> El {
    let label = streamer::plain(&format!(
        "Discard the changes to {}",
        crate::files::split_path(s.rail_diffs.files()[file].path()).0
    ))
    .into_owned();
    let (w, h) = (k.text_size(60.0), k.text_size(24.0));
    let discard = row()
        .key("discard-file")
        .role("button")
        .label(label.clone())
        .help(label)
        .focusable(true)
        .size(w, h)
        .radius(theme::RADIUS_ROW)
        .center()
        .fill(mc.page_card)
        .border(1.0, mc.card_edge)
        .hover(mc.hover)
        .press(mc.press)
        .on_press_tx(move |s: &mut Molly, tx| s.press_discard(file, None, tx.clock()))
        .child(text("Discard").font(k.ty.small).color(k.c.text_base))
        .group_opacity(0.0, 1.0);
    let tick = crate::reviewed::tick(s, file, k, mc);
    let side = crate::reviewed::TICK;
    if s.is_reviewed(file) {
        // Inside as many rows as below: focus stays on the tick when an edit takes it away.
        let keys = row().h(side).gap(4.0).center_y();
        return row().child(keys.child(row().w(0.0).h(h).child(discard.absolute(-w, 0.0))).child(tick));
    }
    let keys = row()
        .h(side)
        .w(w + 4.0 + side)
        .gap(4.0)
        .center_y()
        .child(discard)
        .child(tick.fill(mc.page_card).group_opacity(0.0, 1.0));
    row().w(0.0).h(side).child(keys.absolute(-(w + 4.0 + side), 0.0))
}

/// A file's head where a path in the diff holds an address. Rune's own head draws its path by
/// itself and covers no part of it, so this is that head again with the path covered.
fn file_head(s: &Molly, file: usize, folded: bool, k: &Kit, mc: &MollyColors) -> El {
    use rune_kit::diff::FileStatus::*;
    let f = &s.rail_diffs.files()[file];
    let scale = k.text_scale();
    let label = rune::TextStyle { size: k.text_size(13.0), line_height: k.text_size(20.0), ..k.ty.ui_medium };
    let small = rune::TextStyle { size: k.text_size(12.0), line_height: k.text_size(16.0), ..k.ty.mono };
    let (added, removed) = match mc.changed_lines {
        ChangedLines::GreenRed => (k.c.success.fg, k.c.danger.fg),
        ChangedLines::BlueOrange => (mc.diff_add_text, mc.diff_remove_text),
    };
    let flip = move |s: &mut Molly, tx: &mut rune::Tx| {
        // The file being read keeps its head at the top as its lines fold away.
        let reading = s.rail_diffs.visible_file() == file;
        s.rail_diffs.set_collapsed(file, !folded);
        if reading {
            s.rail_diffs.scroll_to_file(file, tx);
            // The head held at the top goes with it: on to the one in the list.
            if tx.by_keys()
                && let Some(row) = s.rail_diffs.file_key(file)
            {
                tx.focus_when_shown(row, true);
            }
        }
    };
    let toggle = row()
        .key("toggle")
        .size(24.0 * scale, 24.0 * scale)
        .center()
        .radius(6.0)
        .hover(mc.hover)
        .cursor(rune::Cursor::Pointer)
        .role("button")
        .label(if folded { "Expand file" } else { "Collapse file" })
        .expanded(!folded)
        .focusable(true)
        .on_press_tx(flip)
        .child(
            rune::icon(if folded { k.glyph.triangle_right } else { k.glyph.triangle_down }, 16.0 * scale)
                .color(k.c.text_muted),
        );
    // The one held at the top has nothing above it to be set off from.
    let held = s.rail_diffs.visible_file() == file;
    // A run of closed files is a list to look down, as the diff's own heads are.
    let after_closed = folded && !held && file > 0 && s.rail_diffs.collapsed(file - 1);
    let path = |said: &str, ink| {
        streamer::file_words(f.path(), said).font(label).color(ink).truncate_head().min_w(0.0).shrink()
    };
    let name = row().key("path").center_y().gap(6.0).min_w(0.0).shrink();
    let name = match (f.status, &f.old_path, &f.new_path) {
        (Renamed | Copied, Some(old), Some(new)) => name
            .child(path(old, k.c.text_muted))
            .child(rune::text("→").font(label).color(k.c.text_faint))
            .child(path(new, k.c.text_base)),
        _ => {
            let (base, dir) = crate::files::split_path(f.path());
            name.child(path(base, k.c.text_base)).children((!dir.is_empty()).then(|| path(dir, k.c.text_faint)))
        }
    };
    let status = match f.status {
        Added => Some(("Added", added)),
        Deleted => Some(("Deleted", removed)),
        Renamed => Some(("Renamed", k.c.text_muted)),
        Copied => Some(("Copied", k.c.text_muted)),
        Modified => None,
    };
    let mode = f
        .old_mode
        .as_ref()
        .zip(f.new_mode.as_ref())
        .filter(|(old, new)| old != new)
        .map(|(old, new)| rune_kit::diff::mode_words(old, new));
    let when_open = |e: El| if folded { e } else { e.group_opacity(0.0, 1.0) };
    let quiet = |ink| if folded { k.c.text_muted } else { ink };
    let count = |sign: char, n: usize, ink| {
        (n > 0).then(|| when_open(rune::text(format!("{sign}{n}")).font(small).color(quiet(ink))))
    };
    let (adds, dels) = s.rail_diffs.counts(file);
    let edge = |ink: rune::Color| col().w_full().h(1.0).fill(ink).a11y_hidden();
    let apart = file > 0 && !held && !after_closed;
    let head = col()
        .w_full()
        .h_full()
        .fill(mc.page_card)
        .hover_group()
        .child(edge(if apart { k.c.border_weak } else { mc.page_card }))
        .child(
            row()
                .w_full()
                .grow(1.0)
                .pl(16.0)
                .pr(10.0)
                .gap(8.0)
                .center_y()
                .child(name)
                .children(status.map(|(said, ink)| rune::text(said).font(k.ty.small).color(quiet(ink))))
                .children(mode.map(|said| rune::text(said).font(k.ty.small).color(k.c.text_faint)))
                .child(toggle.group_opacity(0.0, 1.0))
                .child(row().grow(1.0).a11y_hidden())
                .child(head_keys(s, file, k, mc))
                .children(count('+', adds, added))
                .children(count('−', dels, removed))
                .child(head_actions(s, file)),
        )
        .child(edge(if held { k.c.border_weak } else { mc.page_card }));
    if folded { head.hover(mc.hover).cursor(rune::Cursor::Pointer).on_press_tx(flip) } else { head }
}

/// A comment being written on lines of the diff: their snapshot (taken when the `+` was
/// pressed, before a Git refresh can replace the diff) and the words typed so far.
pub struct DiffNote {
    pub context: crate::thread::ContextRef,
    pub edit: rune::TextEdit,
    /// The chat it was begun beside.
    pub(crate) chat: Option<usize>,
    lines: LineRange,
    notice: Option<&'static str>,
}

const DIFF_NOTE_KEY: &str = "diff-note-input";

/// Where in `file` the code of a comment on `lines` is now: the first line of each match.
/// `body` is the comment's snapshot, the file's name and then the code.
pub(crate) fn lines_like(file: &rune_kit::diff::FileDiff, lines: LineRange, body: &str) -> Vec<u32> {
    let side = lines.start.side;
    let Some((_, code)) = body.split_once('\n').filter(|_| side == lines.end.side) else { return Vec::new() };
    let numbers: Vec<(u32, &str)> = file
        .hunks
        .iter()
        .flat_map(|h| &h.lines)
        .filter_map(|line| Some((line.number(side)?, line.text.as_str())))
        .collect();
    let code: Vec<&str> = code.split('\n').collect();
    let mut found: Vec<u32> = numbers
        .windows(code.len())
        .filter(|at| {
            at.iter().zip(&code).enumerate().all(|(i, ((n, text), code))| *n == at[0].0 + i as u32 && text == code)
        })
        .map(|at| at[0].0)
        .collect();
    found.dedup();
    found
}

pub(crate) fn refresh_diff_note(s: &mut Molly) {
    let Some(note) = s.diff_note.as_mut() else { return };
    let diff = &mut s.rail_diffs;
    let mut annotation = None;
    note.notice = Some('notice: {
        let Some(index) = diff.file_index(&note.context.title) else {
            break 'notice "This file is no longer in Changes. Review your comment.";
        };
        let file = &diff.files()[index];
        if file.status == FileStatus::Deleted && note.lines.start.side == rune_kit::diff::Side::New {
            break 'notice "This file was removed. Review your comment.";
        }
        let side = note.lines.start.side;
        let start = note.lines.start.line.min(note.lines.end.line);
        let &[found] = lines_like(file, note.lines, &note.context.body).as_slice() else {
            break 'notice "The code changed. Review your comment.";
        };
        let end = if note.lines.end.line < note.lines.start.line { found } else { found + note.lines.end.line - start };
        annotation = Some(Annotation::new(index, LineRef::new(side, end), "note"));
        if found == start {
            note.notice = None;
            diff.set_annotations(annotation.into_iter().collect());
            return;
        }
        "The lines moved. Review your comment."
    });
    diff.set_annotations(annotation.into_iter().collect());
}

/// Snapshot the displayed side before the next Git refresh can replace the diff.
fn diff_context(s: &Molly, lines: rune_kit::diff::LineRange) -> Option<crate::thread::ContextRef> {
    use crate::thread::{ContextKind, ContextRef};
    use rune_kit::diff::Side;
    let diff = &s.rail_diffs;
    let file = diff.files().get(lines.file)?;
    let side = lines.start.side;
    let path = if side == Side::Old { file.old_path.as_deref().unwrap_or(file.path()) } else { file.path() };
    let version = if side == Side::Old { "Before" } else { "After" };
    let code = if lines.start == lines.end {
        diff.line_text(lines.file, lines.start).map(str::to_owned)
    } else if diff.selection() == Some(lines) {
        diff.selected_text()
    } else {
        None
    }?;
    let start = if lines.end.side == side { lines.start.line.min(lines.end.line) } else { lines.start.line };
    let location = if lines.end.side != side {
        format!("from line {start}")
    } else if lines.start == lines.end {
        format!("L{start}")
    } else {
        format!("L{start}–{}", lines.start.line.max(lines.end.line))
    };
    Some(ContextRef::new(ContextKind::Diff, path, format!("{version} · {location}"), format!("{path}\n{code}")))
}

/// The `+` beside a line: opens a comment box right under it (or under the last selected line).
/// Words already typed for another line come along.
pub(crate) fn open_diff_note(s: &mut Molly, lines: rune_kit::diff::LineRange, tx: &mut rune::Tx) {
    let Some(context) = diff_context(s, lines) else { return };
    let edit = s.diff_note.take().map(|n| n.edit).unwrap_or_default();
    s.diff_note = Some(DiffNote { context, edit, chat: s.active_thread, lines, notice: None });
    s.rail_diffs.set_annotations(vec![rune_kit::diff::Annotation::new(lines.file, lines.end, "note")]);
    tx.focus(DIFF_NOTE_KEY, false);
}

pub(crate) fn close_diff_note(s: &mut Molly) {
    s.diff_note = None;
    s.rail_diffs.set_annotations(Vec::new());
}

/// Puts the comment away with its lines: what was typed goes to the box of the chat it was begun in.
pub(crate) fn leave_diff_note(s: &mut Molly) {
    let note = s.diff_note.take().filter(|n| !n.edit.text.trim().is_empty());
    s.rail_diffs.set_annotations(Vec::new());
    let Some(DiffNote { context, edit, chat, .. }) = note else { return };
    if chat == s.draft_thread {
        return s.keep_context(context, &edit.text);
    }
    let draft = s.drafts.entry(chat).or_insert_with(|| crate::drafts::Draft { thread: chat, ..Default::default() });
    draft.context.push(crate::half_written::with_note(context, &edit.text));
}

/// Hands the lines and what was typed about them to the chat's composer.
pub(crate) fn add_diff_note_to_chat(s: &mut Molly, tx: &mut rune::Tx) {
    let Some(note) = s.diff_note.take() else { return };
    s.rail_diffs.set_annotations(Vec::new());
    s.sync_draft();
    s.add_to_composer(note.context, &note.edit.text, tx);
}

/// A comment box: a field for the comment and where it goes. The diff and the file viewer each
/// place it under their line, which says what it's about.
pub(crate) struct NoteCard<'a> {
    pub key: &'static str,
    pub return_to: &'static str,
    pub input_key: &'static str,
    pub label: &'static str,
    /// What it's about, when its lines aren't right above it.
    pub title: Option<String>,
    pub notice: Option<&'static str>,
    pub edit: &'a rune::TextEdit,
    pub edit_of: fn(&mut Molly) -> &mut rune::TextEdit,
    pub add: fn(&mut Molly, &mut rune::Tx),
    pub close: fn(&mut Molly),
}

pub(crate) fn note_card(n: NoteCard, k: &Kit, mc: &theme::MollyColors) -> El {
    use crate::browser_view::button;
    let add = n.add;
    let close = move |s: &mut Molly, tx: &mut rune::Tx| {
        (n.close)(s);
        tx.focus(n.return_to, true);
    };
    let field = rune_kit::TextInput::new(n.edit)
        .height(28.0)
        .width(None)
        .placeholder("Comment for the agent")
        .label(n.label)
        .on_edit(n.edit_of)
        .on_submit(move |s: &mut Molly, tx| add(s, tx))
        .build(k)
        .key(n.input_key)
        .autofocus();
    col()
        .key(n.key)
        .role("form")
        .label(n.label)
        .w_full()
        .padding(6.0)
        .gap(6.0)
        .radius(theme::RADIUS_ROW + 6.0)
        .fill(mc.popover_bg)
        .border(1.0, mc.card_edge)
        .box_shadow(mc.elevation.modal_contact)
        // Escape closes it, even from the field; presses on the card stay on the card.
        .on_escape(close)
        .on_press(|_: &mut Molly| {})
        .children(n.title.map(|title| {
            row()
                .w_full()
                .px(6.0)
                .pt(4.0)
                .child(one_line(title).font(k.ty.ui_medium).color(k.c.text_base).grow(1.0).min_w(0.0))
        }))
        .children(n.notice.map(|notice| {
            row()
                .w_full()
                .px(6.0)
                .child(text(notice).key("diff-note-notice").font(k.ty.small).color(k.c.text_muted).wrap().min_w(0.0))
        }))
        .child(
            row()
                .w_full()
                .gap(4.0)
                .center_y()
                .child(field.grow(1.0).min_w(0.0))
                .child(crate::browser_view::icon_btn(
                    format!("{}-cancel", n.key),
                    &icons::CLOSE,
                    "Cancel comment",
                    None,
                    k,
                    mc,
                    close,
                ))
                .child(button(format!("{}-add", n.key), "Add to chat", true, true, k, mc, add)),
        )
}

/// Whether the comment box is under its lines, not at the top because they're folded or gone.
fn diff_note_inline(s: &Molly) -> bool {
    s.rail_diffs.annotations().first().is_some_and(|a| !s.rail_diffs.collapsed(a.file))
}

/// The comment box under a line of the diff.
fn diff_note_card(s: &Molly, k: &Kit, mc: &theme::MollyColors) -> El {
    let Some(note) = &s.diff_note else { return col() };
    let card = note_card(
        NoteCard {
            key: "diff-note",
            return_to: "changes-diff",
            input_key: DIFF_NOTE_KEY,
            label: "Comment on lines of the diff",
            title: (!diff_note_inline(s)).then(|| format!("{} · {}", note.context.title, note.context.source)),
            notice: note.notice,
            edit: &note.edit,
            edit_of: |s| &mut s.diff_note.as_mut().expect("a note is open").edit,
            add: add_diff_note_to_chat,
            close: close_diff_note,
        },
        k,
        mc,
    );
    // The diff's own gutter stays visible: the card sits in from the line numbers.
    col().w_full().px(INSET).py(6.0).child(card)
}

/// The terminal: its tabs over the shell on screen. With every tab closed, a way to open one.
fn build_terminal(s: &Molly, k: &Kit, mc: &theme::MollyColors, dark: bool, area: (f32, f32)) -> El {
    let c = &k.c;
    // An agent's own terminal is on the sheet over the chat, and a shell has one size at a time.
    if s.step_terminal_shown() {
        return col().key("rail-terminal").w_full().grow(1.0);
    }
    let cwd = s.terminal_cwd();
    let errored = s.term_error.as_ref().is_some_and(|(dir, _)| Some(dir) == cwd.as_ref());
    let labels = s.terminal_labels();
    if labels.is_empty() && !errored {
        return empty(
            "No terminal open",
            None,
            Some(quiet_labeled("terminal-new", "New terminal", k, mc, |s| s.new_terminal())),
            k,
        )
        .key("terminal-empty");
    }
    // Like the browser: one terminal needs no strip. The strip shows once there are two.
    if labels.len() < 2 {
        return rune::el()
            .key("rail-terminal")
            .w_full()
            .grow(1.0)
            .min_h(0.0)
            .child(terminal_surface(s, k, mc, dark, area));
    }
    let shown = s.visible_shell().map(|sh| sh.id);
    let tabs = labels
        .into_iter()
        .map(|(id, label)| {
            let exited = s.shells.iter().any(|sh| sh.id == id && sh.exited);
            crate::tabs::Tab::new(
                format!("terminal-tab-{id}"),
                label,
                icon(&icons::TERMINAL, theme::ICON_ROW).color(c.text_muted),
                shown == Some(id),
                move |s, tx| {
                    s.select_terminal(id);
                    tx.focus("terminal-screen", false);
                },
                move |s, _| s.close_terminal(id),
            )
            .faded(exited)
        })
        .collect();
    let strip = crate::tabs::strip("terminal-tabs", tabs, None, k, mc);
    col().key("rail-terminal").w_full().grow(1.0).min_h(0.0).child(strip).child(terminal_surface(
        s,
        k,
        mc,
        dark,
        (area.0, area.1 - crate::tabs::STRIP_H),
    ))
}

fn terminal_header_find(s: &Molly, k: &Kit, mc: &MollyColors) -> El {
    row()
        .key("terminal-header-find")
        .role("button")
        .label("Find in terminal")
        .help("Find")
        .help_keys(crate::keys::terminal_caps(&["⌘", "F"]))
        .size(28.0, 28.0)
        .radius(theme::RADIUS_ROW)
        .center()
        .fill(if s.term_find_open { mc.selected } else { mc.transparent })
        .hover(mc.hover)
        .press(mc.press)
        .focusable(true)
        .on_press_tx(Molly::toggle_terminal_find_with_focus)
        .child(icon(&icons::SEARCH, theme::ICON_TOOL).color(k.c.text_muted))
}

fn new_terminal_button(k: &Kit, mc: &theme::MollyColors) -> El {
    row()
        .key("terminal-tab-add")
        .role("button")
        .label("New terminal")
        .help("New terminal")
        .help_keys(crate::keys::terminal_caps(&["⌘", "T"]))
        .focusable(true)
        .size(28.0, 28.0)
        .radius(theme::RADIUS_ROW)
        .center()
        .hover(mc.hover)
        .press(mc.press)
        .on_press_tx(|s: &mut Molly, tx| {
            s.new_terminal();
            tx.focus("terminal-screen", false);
        })
        .child(icon(&icons::PLUS, theme::ICON_TOOL).color(k.c.text_muted))
}

/// The shell on screen fills the sheet: the grid, the cursor's mark over it, and once the shell
/// exits, a way to start it again.
pub(crate) fn terminal_surface(s: &Molly, k: &Kit, mc: &theme::MollyColors, dark: bool, area: (f32, f32)) -> El {
    use crate::terminal::{CursorShape, Fit};
    let c = &k.c;
    let surface = col()
        .key("rail-terminal-surface")
        .w_full()
        .grow(1.0)
        .min_h(0.0)
        .px(INSET)
        .pt(12.0)
        .pb(12.0)
        .clip_soft(0.0)
        .on_press_tx(|_: &mut Molly, tx| tx.focus("terminal-screen", false))
        // A press beside the shell's text goes to it. That's no button to a screen reader.
        .role("none");
    let cwd = s.terminal_cwd();
    if let Some((_, why)) = s.term_error.as_ref().filter(|(dir, _)| Some(dir) == cwd.as_ref()) {
        return surface
            .center()
            .gap(12.0)
            .child(text(why.clone()).font(k.ty.ui).color(c.text_muted).wrap().max_w(320.0))
            .child(crate::pages::timeline::button(
                "terminal-start".into(),
                "Retry shell".into(),
                true,
                k,
                mc,
                |s: &mut Molly| s.new_terminal(),
            ));
    }
    let Some(shell) = s.visible_shell() else {
        return surface;
    };
    const EXIT_GAP: f32 = 10.0;
    const EXIT_ROW_H: f32 = 28.0;
    // The shell's text starts on the rail's 16pt line, as every bar's does.
    let find_height = if s.term_find_open { 28.0 + 6.0 } else { 0.0 };
    // Setup's own row says how it ended, and has the key to try again.
    let ended = shell.exited && !s.agents_shown();
    let exit_height = if ended { EXIT_GAP + EXIT_ROW_H } else { 0.0 };
    let fit = Fit::new(area.0 - 2.0 * INSET, area.1 - 24.0 - find_height - exit_height, s.ui_scale);
    s.term_fit.set(Some(fit));
    s.term_dark.set(dark);
    shell.fit(&fit);
    let screen = shell.screen(&fit, dark, s.term_focused);
    let (gw, gh) = (f32::from(fit.cols) * fit.cell_w, f32::from(fit.rows) * fit.cell_h);
    let mut grid = rune::grid(fit.cols, fit.cell_w, fit.cell_h, screen.rows)
        .key("terminal-screen")
        .size(gw, gh)
        .focusable(true)
        .no_focus_ring()
        .label(streamer::plain(shell.title.as_deref().unwrap_or("Terminal")))
        .on_key(|s: &mut Molly, ev: &rune::KeyEvent, tx| s.terminal_key(ev, tx))
        .on_focus_change(|s: &mut Molly, focused, _| s.terminal_focus(focused))
        .on_wheel(|s: &mut Molly, e, _| s.terminal_wheel(e))
        .on_drag(|s: &mut Molly, d: &mut rune::Drag, tx| s.terminal_drag(d, tx))
        .on_secondary_press_local(|s: &mut Molly, p, tx| s.terminal_secondary(p, tx))
        .on_pointer_move_local(|s: &mut Molly, p, tx| s.terminal_hover(Some((p.x, p.y)), tx.mods().cmd, tx))
        .on_hover_change(|s: &mut Molly, inside, tx| {
            if !inside {
                s.terminal_hover(None, false, tx);
            }
        });
    if let Some((col, row)) = screen.caret {
        grid = grid.grid_caret(col, row);
    }
    // ⌘ over a link: a hand, and the link underlined in the text's colour.
    let link = s.term_link.as_ref().filter(|l| l.shell == shell.id);
    grid = grid.cursor(if link.is_some() { rune::Cursor::Pointer } else { rune::Cursor::Text });
    let mut canvas = rune::el().key("terminal-canvas").size(gw, gh).child(grid);
    if let Some(link) = link {
        let ink = theme::term_color(theme::term_palette(dark).fg);
        for &(r, c0, c1) in &link.spans {
            canvas = canvas.child(
                rune::el()
                    .key(format!("terminal-link-{r}"))
                    .absolute(f32::from(c0) * fit.cell_w, f32::from(r + 1) * fit.cell_h - 2.0)
                    .size(f32::from(c1 - c0) * fit.cell_w, 1.0)
                    .fill(ink)
                    .inert(),
            );
        }
    }
    if let Some(m) = screen.mark {
        let (x, y) = (f32::from(m.col) * fit.cell_w, f32::from(m.row) * fit.cell_h);
        let w = if m.wide { fit.cell_w * 2.0 } else { fit.cell_w };
        let mark = rune::el().key("terminal-cursor").inert();
        canvas = canvas.child(match m.shape {
            CursorShape::Beam => mark.absolute(x, y).size(2.0, fit.cell_h).fill(screen.color),
            CursorShape::Underline => mark.absolute(x, y + fit.cell_h - 2.0).size(w, 2.0).fill(screen.color),
            _ => mark.absolute(x, y).size(w, fit.cell_h).border(1.0, screen.color),
        });
    }
    if let Some((col, r, words)) = screen.preedit {
        let x = f32::from(col) * fit.cell_w;
        let y = f32::from(r) * fit.cell_h;
        let w = fit.cell_w * words.chars().count() as f32;
        let ink = theme::term_color(theme::term_palette(dark).fg);
        canvas = canvas
            .child(
                row()
                    .key("terminal-preedit")
                    .absolute(x, y)
                    .h(fit.cell_h)
                    .px(1.0)
                    .child(text(words).font(fit.style).color(ink)),
            )
            .child(rune::el().key("terminal-preedit-line").absolute(x, y + fit.cell_h - 1.0).size(w, 1.0).fill(ink));
    }
    let mut surface = surface;
    if s.term_find_open {
        surface = surface.child(terminal_find_bar(s, k, mc));
    }
    if shell.has_selection() {
        canvas = canvas.child(
            row()
                .pin(None, None, Some(8.0), Some(8.0))
                .key("terminal-add-chat")
                .role("button")
                .label("Add selection to chat")
                .focusable(true)
                .h(28.0)
                .px(8.0)
                .gap(4.0)
                .center_y()
                .radius(theme::RADIUS_ROW)
                .fill(mc.popover_bg)
                .border(1.0, mc.card_edge)
                .box_shadow(mc.elevation.modal_contact)
                .hover(mc.hover)
                .press(mc.press)
                .on_press_tx(|s: &mut Molly, tx| s.attach_terminal_selection(tx))
                .child(icon(&icons::PLUS, theme::ICON_ROW).color(c.text_base))
                .child(text("Add to chat").font(k.ty.ui).color(c.text_base)),
        );
    }
    let mut surface = surface.child(canvas);
    if ended {
        let label = match shell.exit_code {
            Some(code) if code != 0 => format!("Exited with code {code}"),
            _ => "Shell exited".to_owned(),
        };
        surface = surface.child(
            row()
                .key("terminal-exited")
                .w_full()
                .pt(EXIT_GAP)
                .gap(8.0)
                .center_y()
                .child(text(label).font(k.ty.ui).color(c.text_muted))
                .child(crate::pages::timeline::button(
                    "terminal-restart".into(),
                    "Restart shell".into(),
                    false,
                    k,
                    mc,
                    |s: &mut Molly| s.start_terminal(),
                )),
        );
    }
    surface
}

/// Find over the terminal's screen and scrollback: the field, its match count, and
/// previous/next keys. Esc or the close key puts it away.
fn terminal_find_bar(s: &Molly, k: &Kit, mc: &MollyColors) -> El {
    let found = (!s.term_find.text.is_empty()).then(|| Found { at: None, total: s.terminal_find_count() });
    let input = search_input(&s.term_find)
        .label("Find in terminal")
        .placeholder("Find in the terminal")
        .on_edit(|s: &mut Molly| {
            s.term_find_at = 0;
            &mut s.term_find
        })
        .on_submit(|s: &mut Molly, _| s.terminal_find_step(true))
        .build(k)
        .key(crate::terminal::TERM_FIND_KEY);
    let bar = find_bar::bar(
        "terminal-find",
        input,
        found,
        k,
        mc,
        |s, on, _| s.terminal_find_step(on),
        |s, tx| {
            s.toggle_terminal_find();
            tx.focus("terminal-screen", false);
        },
    );
    row().w_full().pb(6.0).child(find_bar::docked(bar, s.term_find.focused, k, mc))
}

fn unavailable_checkout(t: &crate::thread::Thread, k: &Kit, mc: &MollyColors) -> El {
    use crate::thread::{Item, NoticeAction};
    if let Some(progress) = &t.preparing {
        return col()
            .key("rail-checkout")
            .w_full()
            .grow(1.0)
            .center()
            .gap(8.0)
            .px(24.0)
            .child(rune_kit::Spinner::new().size(16.0).color(mc.text_muted).build(k))
            .child(text(progress.what.clone()).font(k.ty.ui).color(k.c.text_muted));
    }
    let id = t.id;
    let notice =
        t.items.iter().rposition(|i| matches!(i, Item::Notice { action: Some(NoticeAction::WorktreeFailed), .. }));
    let pending = t.worktree_pending;
    let label = if notice.is_some() {
        "Try again"
    } else if pending {
        "Make its own copy"
    } else {
        "Restore its own copy"
    };
    let again = quiet_labeled("rail-checkout-retry", label, k, mc, move |s| {
        if let Some(i) = notice {
            s.retry_worktree(id, i);
        } else if pending {
            s.begin_worktree(id);
        } else {
            s.restore_worktree(id);
        }
    });
    empty("Its own copy isn’t available", None, Some(again), k).key("rail-checkout")
}

/// The project's drive is away. What the tools last showed comes back with it.
fn away_folder(away: crate::project_folders::Away, k: &Kit) -> El {
    empty(away.ask(), None, None, k).key("rail-away").role("status")
}

/// The rail at `area` (its width and the window's height): a card 8pt off the window's edges that
/// opens with its own 48pt header — the four tools as pills, then a way to hide the rail — and a
/// hairline under it. A `floating` rail lies over the chat card and casts a shadow onto it.
pub fn build(s: &Molly, k: &Kit, dark: bool, area: (f32, f32), floating: bool, software: bool) -> El {
    use theme::{GUTTER, PANE_HEADER_H};
    let mc = theme::colors(dark);

    let tabs =
        row().key("rail-tabs").role("tablist").gap(2.0).center_y().children(
            TOOLS.map(|(tab, label, glyph)| tab_button(tab, label, glyph, area.0, s.rail_tab == tab, k, &mc)),
        );
    let close = crate::shell::rail_key(s, "rail-close", "Hide Changes, Files, Browser and Terminal", k, &mc);
    // With chats split, the tools belong to the focused one: say whose, once there is room.
    let owner = (area.0 >= 520.0 && s.split_chats().is_some()).then(|| s.current_thread()).flatten().map(|t| {
        one_line(t.title.clone())
            .key("rail-owner")
            .font(k.ty.small)
            .color(mc.text_muted)
            .shrink()
            .min_w(0.0)
            .max_w(160.0)
            .label(streamer::plain(&format!("Tools for {}", t.title)))
    });
    let away = s.tools_away();
    let blocked = s.current_thread().filter(|t| t.in_worktree() && away.is_none() && s.workspace_root().is_none());
    let find = match s.rail_tab {
        _ if away.is_some() || blocked.is_some() => None,
        RailTab::Terminal if s.visible_shell().is_some() => Some(terminal_header_find(s, k, &mc)),
        _ => None,
    };
    let actions = match s.rail_tab {
        RailTab::Terminal if away.is_none() && blocked.is_none() && s.visible_shell().is_some() => {
            Some(new_terminal_button(k, &mc))
        }
        RailTab::Browser => crate::browser_view::header_actions(s, k, &mc),
        _ => None,
    };
    let review = s.rail_tab == RailTab::Changes && s.current_project().is_some() && away.is_none() && blocked.is_none();
    // With files there, the menu of them has it.
    let refresh = (review && s.rail_diffs.files().is_empty()).then(|| {
        let reading = s.changes_reading();
        let label = if reading { "Reading changes" } else { "Refresh changes" };
        row()
            .key("rail-diff-refresh")
            .role("button")
            .label(label)
            .help(label)
            .busy(reading)
            .focusable(true)
            .size(28.0, 28.0)
            .radius(theme::RADIUS_ROW)
            .center()
            .hover(mc.hover)
            .press(mc.press)
            .on_press(|s: &mut Molly| s.refresh_rail_diff())
            .child(if reading {
                rune_kit::Spinner::new().size(16.0).color(mc.text_muted).build(k)
            } else {
                icon(&icons::REFRESH, theme::ICON_TOOL).color(mc.text_muted)
            })
    });
    let alone = s.file_alone().map(|p| {
        let close =
            crate::shell::header_icon_btn("rail-close", &icons::CLOSE, "Close file", false, k, &mc, |s: &mut Molly| {
                s.rail.toggle()
            })
            .help_keys(s.settings.keys.caps("⌥⌘I"));
        let emails = (!p.shows_picture() && !p.edit.text.is_empty() && s.streamer.open_file)
            .then(|| streamer::file_key("files-emails", &p.path))
            .flatten();
        row()
            .key("rail-header")
            .w_full()
            .h(PANE_HEADER_H)
            .pl(8.0)
            .pr(BTN_INSET)
            .gap(8.0)
            .center_y()
            .window_drag()
            .child(
                row()
                    .key("rail-file")
                    .grow(1.0)
                    .shrink()
                    .min_w(0.0)
                    .child(crate::files_view::alone_title(s, p, k, &mc)),
            )
            .children(emails)
            .child(close)
    });
    // Keep the first tab and the last glyph on the same inset as the tool below.
    let header = alone.unwrap_or_else(|| {
        row()
            .key("rail-header")
            .w_full()
            .h(PANE_HEADER_H)
            .pl(8.0)
            .pr(BTN_INSET)
            .gap(8.0)
            .center_y()
            .border_sides([0.0, 0.0, 1.0, 0.0], mc.divider)
            .window_drag()
            .child(row().grow(1.0).shrink().min_w(0.0).child(tabs))
            .children(owner)
            .child(row().center_y().gap(2.0).children(refresh).children(find).children(actions).child(close))
    });

    // The card's inside: gutters off the rail, its header off the height.
    let body_area = (area.0 - 2.0 * GUTTER, area.1 - 2.0 * GUTTER - PANE_HEADER_H);
    let body = match (s.rail_tab, blocked) {
        (RailTab::Browser, _) => crate::browser_view::build(s, k, &mc, dark, body_area, software),
        _ if away.is_some() => away_folder(away.unwrap(), k),
        (_, Some(t)) => unavailable_checkout(t, k, &mc),
        (RailTab::Changes, _) => build_changes(s, area.0, k, &mc),
        (RailTab::Files, _) => crate::files_view::build(s, k, &mc, body_area, dark),
        (RailTab::Terminal, _) => build_terminal(s, k, &mc, dark, body_area),
    };

    // The card's hairline is the same ring the chat card wears, cast from an unclipped wrapper
    // so the clipped inside never cuts it off.
    let inner = col()
        .key("rail-sheet-inner")
        .w_full()
        .h_full()
        .radius(theme::RADIUS_SHEET)
        .clip_rounded(theme::RADIUS_SHEET)
        .fill(k.c.bg_base)
        .child(s.grips.rail_part(header))
        // One tool goes before the next can be read.
        .child(
            crate::motion::piece(col().key(format!("rail-page-{:?}", s.rail_tab)))
                .w_full()
                .grow(1.0)
                .min_h(0.0)
                .child(body),
        );
    let sheet_card = col()
        .key("rail-sheet")
        .role("complementary")
        .label("Workspace tools")
        .w_full()
        .grow(1.0)
        .min_h(0.0)
        .radius(theme::RADIUS_SHEET)
        .fill(k.c.bg_base)
        .box_shadow(mc.elevation.sheet_contact)
        .box_shadow(if floating { mc.elevation.modal_ambient } else { mc.elevation.sheet_ambient })
        .child(s.grips.rail_part(inner));

    col()
        .key("rail")
        .w_full()
        .h_full()
        .padding(GUTTER)
        // Window and split constraints can leave much less room than the saved width.
        .on_layout_tx(|s: &mut Molly, [_, _, width, _], tx| {
            if s.sync_diff_mode(width) {
                tx.instant();
            } else {
                tx.live_only();
            }
        })
        .child(s.grips.rail_part(sheet_card))
        .children(if floating { crate::overlays::toast::dock(s, k, dark, 2.0 * GUTTER, None, true) } else { None })
}

#[cfg(test)]
#[path = "rail_keys_tests.rs"]
mod keys_tests;

#[cfg(test)]
mod tests {
    use rune_kit::diff::{FileDiff, LineRange, LineRef, Side};

    #[test]
    fn a_comment_moved_to_another_line_keeps_its_words() {
        let mut s = crate::tests::hermetic();
        s.rail_diffs.set_files(vec![FileDiff::from_texts("a.rs", "one\ntwo\n", "one\n2\n")]);
        let line = |n| LineRange::line(0, LineRef::new(Side::New, n));
        super::open_diff_note(&mut s, line(2), &mut rune::Tx::default());
        s.diff_note.as_mut().unwrap().edit = rune::TextEdit::new("Spell it out");
        super::open_diff_note(&mut s, line(1), &mut rune::Tx::default());
        let note = s.diff_note.as_ref().unwrap();
        assert_eq!(note.edit.text, "Spell it out");
        assert_eq!(note.lines, line(1), "the comment is about the new line");
    }
}
