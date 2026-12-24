//! The open file, drawn by the same diff component as Changes: one gutter, one hover, one `+`
//! and one comment box that opens under the line and pushes the rest down. The file is read as
//! an added file whose lines show as plain source (`rune_kit::diff::DiffLook::plain`), so nothing here draws
//! lines of its own.

use rune::{El, Tx, col};
use rune_kit::Kit;
use rune_kit::diff::{Annotation, DiffView, FileDiff, LineRange, LineRef, Side};

use crate::state::Molly;
use crate::theme;
use crate::thread::{ContextKind, ContextRef};

/// A comment being written on lines of a file. It stays with the file until it's sent or
/// cancelled, wherever its lines move.
pub struct FileNote {
    path: String,
    pub context: ContextRef,
    pub edit: rune::TextEdit,
    lines: LineRange,
    notice: Option<&'static str>,
}

fn location(lines: LineRange) -> String {
    let (a, b) = (lines.start.line.min(lines.end.line), lines.start.line.max(lines.end.line));
    if a == b { format!("L{a}") } else { format!("L{a}–{b}") }
}

/// `text`, whose first line is number `first` of its file, as a diff that adds every line.
fn source(path: &str, text: &str, first: usize) -> FileDiff {
    let mut file = FileDiff::from_texts(path.to_owned(), "", text);
    let skipped = first as u32 - 1;
    if skipped > 0 {
        // A diff made from a text always starts at line 1. One read from a patch keeps the
        // numbers its lines have.
        let mut part = rune_kit::diff::parse("--- /dev/null\n+++ b/part\n@@ -0,0 +1 @@\n+line\n").remove(0);
        part.new_path = Some(path.to_owned());
        part.hunks = std::mem::take(&mut file.hunks);
        for hunk in &mut part.hunks {
            hunk.new_start += skipped;
            hunk.lines.iter_mut().filter_map(|l| l.new.as_mut()).for_each(|n| *n += skipped);
        }
        return part;
    }
    file
}

const INPUT_KEY: &str = "file-note-input";
const CARD_INSET: f32 = 12.0;

impl Molly {
    /// Reads the open file's text into the viewer's diff, lighting the line a link named, with
    /// the comment being written on it.
    pub fn load_file_diff(&mut self) {
        self.files_diff.set_annotations(Vec::new());
        let Some(p) = &self.rail_preview else {
            self.files_diff.set_files(Vec::new());
            return;
        };
        let files = if p.edit.text.is_empty() { Vec::new() } else { vec![source(&p.path, &p.edit.text, p.first)] };
        self.streamer.open_file = files.iter().any(crate::streamer::in_file)
            || [&p.name, &p.dir].iter().any(|said| crate::streamer::holds(said));
        let lit = p.line.filter(|_| !files.is_empty());
        let marked: Vec<u32> = p.marked().collect();
        self.files_diff.set_files(files);
        self.files_diff.set_tinted(marked);
        if let Some(n) = lit {
            self.files_diff.set_selection(Some(LineRange::line(0, LineRef::new(Side::New, n as u32))));
        }
        self.place_file_note();
    }

    /// Puts the open file's comment under its lines, and any other file's away until that file
    /// is open again.
    fn place_file_note(&mut self) {
        let Some((path, state, shown, total)) =
            self.rail_preview.as_ref().map(|p| (p.path.clone(), p.state, p.first..=p.last(), p.total))
        else {
            return;
        };
        if self.file_note.as_ref().is_none_or(|n| n.path != path) {
            let note = self.files_watch.notes.remove(&path);
            if let Some(left) = std::mem::replace(&mut self.file_note, note) {
                let kept = format!("Your comment on {} is kept with the file.", crate::files::split_path(&left.path).0);
                self.files_watch.notes.insert(left.path.clone(), left);
                self.notify(kept);
            }
        }
        if state == crate::files::PreviewState::Loading {
            return;
        }
        let Some(note) = &mut self.file_note else { return };
        let start = note.lines.start.line.min(note.lines.end.line);
        let end = note.lines.start.line.max(note.lines.end.line) as usize;
        // Another part of a long file shows: the comment waits for its lines to come back.
        let elsewhere = (start as usize) < *shown.start() || (end > *shown.end() && total.is_none_or(|t| end <= t));
        if elsewhere && matches!(state, crate::files::PreviewState::Text { .. }) {
            note.notice = Some("These lines aren’t shown now. Your comment is kept.");
            return;
        }
        let found = self
            .files_diff
            .files()
            .first()
            .map(|file| crate::rail::lines_like(file, note.lines, &note.context.body))
            .unwrap_or_default();
        // The same code can be in several places: then the lines it was on, if they still match.
        let at = match found.as_slice() {
            [one] => Some(*one),
            many => many.iter().copied().find(|n| *n == start),
        };
        note.notice = at.is_none().then_some("The code changed. Review your comment.");
        let Some(at) = at else { return };
        for end in [&mut note.lines.start, &mut note.lines.end] {
            end.line = end.line - start + at;
        }
        note.context.source = location(note.lines);
        self.files_diff.set_annotations(vec![Annotation::new(0, note.lines.end, "note")]);
    }

    /// Whether the comment on the open file has no lines to sit under any more.
    pub(crate) fn file_note_adrift(&self) -> bool {
        self.file_note
            .as_ref()
            .zip(self.rail_preview.as_ref())
            .is_some_and(|(n, p)| n.path == p.path && n.notice.is_some())
    }

    /// The `+` on `lines`: snapshots them and opens the comment box under the last one. Words
    /// already typed on this file come along.
    pub fn open_file_note(&mut self, lines: LineRange, tx: &mut Tx) {
        let Some(p) = &self.rail_preview else { return };
        let diff = &self.files_diff;
        let code = if lines.start == lines.end {
            diff.line_text(0, lines.start).map(str::to_owned)
        } else if diff.selection() == Some(lines) {
            diff.selected_text()
        } else {
            None
        };
        let Some(code) = code else { return };
        let name = if p.dir.is_empty() { p.name.clone() } else { format!("{}/{}", p.dir, p.name) };
        let context = ContextRef::new(ContextKind::File, name.clone(), location(lines), format!("{name}\n{code}"));
        let path = p.path.clone();
        let edit = self.file_note.take().map(|n| n.edit).unwrap_or_default();
        self.file_note = Some(FileNote { path, context, edit, lines, notice: None });
        self.files_diff.set_annotations(vec![Annotation::new(0, lines.end, "note")]);
        tx.focus(INPUT_KEY, false);
        // The file may have changed since it was last looked at.
        self.refresh_rail_preview();
    }

    fn take_file_note(&mut self) -> Option<FileNote> {
        let note = self.file_note.take()?;
        self.files_diff.set_annotations(Vec::new());
        Some(note)
    }

    pub fn close_file_note(&mut self) {
        self.take_file_note();
    }

    /// Hands the lines and what was typed about them to the chat's composer.
    pub fn add_file_note_to_chat(&mut self, tx: &mut Tx) {
        let Some(note) = self.take_file_note() else { return };
        self.sync_draft();
        self.add_to_composer(note.context, &note.edit.text, tx);
    }
}

/// The file, as the Changes diff draws a change: the same builder, look and comment box.
pub fn view(s: &Molly, k: &Kit, mc: &theme::MollyColors) -> El {
    let shown = s.rail_preview.as_ref().is_some_and(|p| crate::streamer::file_shown(&p.path));
    DiffView::new(|s: &Molly| &s.files_diff, |s: &mut Molly| &mut s.files_diff)
        .key("files-code")
        // It's a file, not a change: no line here was added.
        .labels(move |label| match label {
            rune_kit::diff::DiffLabel::List => Some("File contents".into()),
            rune_kit::diff::DiffLabel::Line { number, text, .. } => {
                Some(format!("line {number}: {}", if shown { text.into() } else { crate::streamer::plain(text) }))
            }
            _ => None,
        })
        .text_highlights(|s: &Molly, file, at| {
            let path = s.rail_preview.as_ref().map_or("", |p| p.path.as_str());
            s.files_diff.line_text(file, at).map(|said| crate::streamer::line(path, said)).unwrap_or_default()
        })
        .focusable(true)
        .on_comment(Molly::open_file_note)
        .annotation({
            let look = crate::rail::drawn_later(k);
            move |s: &Molly, _: &Annotation| look(&|k, mc| note_card(s, k, mc))
        })
        .look(theme::diff_look(k, mc).gutter(mc.page_card, mc.transparent).plain(true))
        .header_height(0.0)
        .scroll_bar(true)
        .build(s, k)
}

pub(crate) fn note_card(s: &Molly, k: &Kit, mc: &theme::MollyColors) -> El {
    let Some(note) = &s.file_note else { return col() };
    let card = crate::rail::note_card(
        crate::rail::NoteCard {
            key: "file-note",
            return_to: "files-code",
            input_key: INPUT_KEY,
            label: "Comment on lines of the file",
            title: s.file_note_adrift().then(|| format!("{} · {}", note.context.title, note.context.source)),
            notice: note.notice,
            edit: &note.edit,
            edit_of: |s| &mut s.file_note.as_mut().expect("a note is open").edit,
            add: Molly::add_file_note_to_chat,
            close: Molly::close_file_note,
        },
        k,
        mc,
    );
    col().w_full().px(CARD_INSET).py(6.0).child(card)
}
