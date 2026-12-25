//! Code in a chat and on a pull request: what a file held, a command, and a change. It takes
//! the colours Files and Changes use, so a line looks the same wherever it's read.

use std::ops::Range;
use std::rc::Rc;

use rune::{Color, El, col, el, row};
use rune_kit::Kit;
use rune_kit::syntax::{Highlight, highlight, lang_for_path};

use crate::streamer;
use crate::theme::{self, MollyColors};

/// The column a changed line's sign sits in.
const SIGN_W: f32 = 24.0;

/// `code` in mono, coloured as `lang` (a name or a file's extension) when that's a language Molly
/// knows, and in `ink` when it isn't. `place` is where an address in it is said to be.
pub(super) fn code(code: &str, lang: Option<&str>, ink: Color, place: &str, k: &Kit) -> El {
    lines(code, &highlight(lang, code), ink, place, k)
}

fn lines(code: &str, marks: &[Highlight], ink: Color, place: &str, k: &Kit) -> El {
    let ink = if marks.is_empty() { ink } else { k.c.text_base };
    let words = rune::text(code.to_owned()).font(k.ty.mono).color(ink).selectable(true);
    let words = if marks.is_empty() { words } else { words.spans(theme::code_colors(k).spans(marks, 0)) };
    streamer::prose(words, place, code)
}

/// What reading a file reported, without the number some agents put before each line.
pub(super) fn unnumbered(output: &str) -> String {
    let bare = |line: &str| -> Option<String> {
        let rest = line.trim_start().trim_start_matches(|c: char| c.is_ascii_digit());
        (rest.len() < line.trim_start().len()).then(|| rest.strip_prefix(['→', '\t']).map(str::to_owned))?
    };
    let output = output.trim_end();
    output.lines().map(bare).collect::<Option<Vec<_>>>().map_or_else(|| output.to_owned(), |lines| lines.join("\n"))
}

/// A run of a diff's lines of one kind: `+`, `-`, a space, or `…` where lines were left out.
pub(super) struct Piece {
    pub kind: char,
    pub lines: usize,
    /// The lines without their signs, so they copy as code.
    pub code: String,
    marks: Vec<Highlight>,
}

/// A diff as runs of lines, each at most `most` long. Each side is coloured as a whole, so a
/// changed line inside a long comment is still a comment.
pub(super) fn pieces(path: &str, patch: &str, most: usize) -> Vec<Piece> {
    const OLD: usize = 0;
    const NEW: usize = 1;
    let mut sides = [Side::default(), Side::default()];
    let mut runs: Vec<(char, usize, Range<usize>)> = Vec::new();
    for line in patch.lines() {
        let kind = line.chars().next().filter(|c| matches!(c, '+' | '-' | '…')).unwrap_or(' ');
        let said = if kind == '…' { line } else { line.strip_prefix(kind).unwrap_or(line) };
        let side = if kind == '-' { OLD } else { NEW };
        let start = sides[side].code.len();
        for side in if kind == ' ' { OLD..=NEW } else { side..=side } {
            sides[side].code.push_str(said);
            sides[side].code.push('\n');
        }
        let end = start + said.len();
        match runs.last_mut() {
            Some((last, count, range)) if *last == kind && *count < most => {
                *count += 1;
                range.end = end;
            }
            _ => runs.push((kind, 1, start..end)),
        }
    }
    let lang = lang_for_path(path);
    for side in &mut sides {
        side.marks = highlight(lang, &side.code);
    }
    runs.into_iter()
        .map(|(kind, lines, range)| {
            let side = if kind == '-' { OLD } else { NEW };
            let (code, marks) = sides[side].cut(range);
            Piece { kind, lines, code, marks }
        })
        .collect()
}

/// The file before a change or after it, as far as the diff shows it. Its lines are cut off in order.
#[derive(Default)]
struct Side {
    code: String,
    marks: Rc<[Highlight]>,
    /// How many marks ended before the last cut.
    done: usize,
}

impl Side {
    /// The code at `run`, and its marks counted from where it starts. A mark that goes on past
    /// the end, such as a long comment's, colours the next cut too.
    fn cut(&mut self, run: Range<usize>) -> (String, Vec<Highlight>) {
        let code = self.code[run.clone()].to_owned();
        let mut marks = Vec::new();
        for (at, paint) in &self.marks[self.done..] {
            if at.start >= run.end {
                break;
            }
            if at.end <= run.start {
                self.done += 1;
                continue;
            }
            marks.push((at.start.saturating_sub(run.start)..(at.end - run.start).min(code.len()), *paint));
        }
        (code, marks)
    }
}

/// What the gaps in a diff say: that the lines there didn't change, or how many didn't fit.
fn left_out(marks: &str) -> String {
    marks
        .lines()
        .map(|mark| match mark.trim_start_matches('…').trim() {
            "" => "Unchanged lines",
            more => more,
        })
        .collect::<Vec<_>>()
        .join("\n")
}

/// A run of a diff: a changed one sits on its tint, with its sign beside each line.
pub(super) fn change(piece: &Piece, place: &str, k: &Kit, mc: &MollyColors) -> El {
    let line = row().w_full();
    if piece.kind == '…' {
        return line
            .h(piece.lines as f32 * k.ty.mono.line_height)
            .center_y()
            .pl(SIGN_W)
            .fill(mc.diff_fold)
            .child(rune::text(left_out(&piece.code)).font(k.ty.small).color(mc.text_dim));
    }
    let code = lines(&piece.code, &piece.marks, k.c.text_base, place, k).ml(theme::GUTTER).mr(12.0);
    let (said, sign) = match piece.kind {
        '+' => ("Added", '+'),
        '-' => ("Removed", '\u{2212}'),
        _ => return line.child(el().w(SIGN_W).shrink_by(0.0)).child(code),
    };
    let ink = theme::changed(piece.kind == '+', mc);
    let signs = vec![sign.to_string(); piece.lines].join("\n");
    let label = if piece.lines == 1 { format!("{said} line") } else { format!("{said} {} lines", piece.lines) };
    line.role("group")
        .label(label)
        .fill(ink.line)
        .child(
            row()
                .w(SIGN_W)
                .shrink_by(0.0)
                .justify_center()
                .a11y_hidden()
                .child(rune::text(signs).font(k.ty.mono).color(ink.sign)),
        )
        .child(code)
}

/// A whole diff. A line too long to fit is reached by scrolling sideways.
pub(super) fn changes(path: &str, patch: &str, k: &Kit, mc: &MollyColors) -> El {
    kept(("changes", path, patch), k, || {
        let lines = col().children(pieces(path, patch, usize::MAX).iter().map(|piece| change(piece, path, k, mc)));
        col().w_full().child(lines).scroll_x()
    })
}

/// What `draw` makes of `what`, kept while neither it nor the look of things changes. A question
/// about a change stands over the chat box, so each letter written there draws it again.
fn kept(what: impl std::hash::Hash, k: &Kit, draw: impl FnOnce() -> El) -> El {
    rune::memo::cached(rune::memo::digest(&(what, k.dark, theme::stamp(), streamer::stamp())), draw)
}

/// What a change writes, for a question about it: a file that's new is only its words, since every
/// line of it is added.
pub(super) fn written(change: &crate::thread::FileDiff, place: &str, k: &Kit, mc: &MollyColors) -> El {
    kept(("written", &change.path, &change.patch, place), k, || {
        let lines: Option<Vec<&str>> = change.patch.lines().map(|l| l.strip_prefix('+')).collect();
        let Some(lines) = lines.filter(|l| !l.is_empty()) else { return changes(&change.path, &change.patch, k, mc) };
        col().w_full().child(code(&lines.join("\n"), lang_for_path(&change.path), mc.text, place, k)).scroll_x()
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_diff_breaks_where_its_kind_of_line_changes_and_at_the_limit() {
        let patch = " same\n+one\n+two\n+three\n-gone\n…\n+++x\n";
        let runs = pieces("notes.txt", patch, 2);
        let runs: Vec<(char, usize, &str)> = runs.iter().map(|p| (p.kind, p.lines, p.code.as_str())).collect();
        assert_eq!(
            runs,
            [
                (' ', 1, "same"),
                ('+', 2, "one\ntwo"),
                ('+', 1, "three"),
                ('-', 1, "gone"),
                ('…', 1, "…"),
                ('+', 1, "++x")
            ]
        );
        assert!(pieces("notes.txt", "", 2).is_empty());
        assert_eq!(left_out("…"), "Unchanged lines");
        assert_eq!(left_out("…\n… 40 more lines"), "Unchanged lines\n40 more lines");
    }

    #[test]
    fn a_file_is_shown_without_its_line_numbers() {
        assert_eq!(unnumbered("     1→use a;\n     2→\n    10→\tb();\n"), "use a;\n\n\tb();");
        assert_eq!(unnumbered("1\tone\n2\ttwo"), "one\ntwo");
        assert_eq!(
            unnumbered("12 monkeys\n7→x"),
            "12 monkeys\n7→x",
            "a file that only looks numbered in places is left alone"
        );
    }

    #[test]
    fn a_changed_line_is_coloured_by_what_is_around_it() {
        let patch = " /* A note\n-   let it go\n+   let it be\n  */\n+let x = 1;\n";
        let runs = pieces("src/a.rs", patch, 9);
        let paints = |i: usize| runs[i].marks.iter().map(|(_, paint)| *paint).collect::<Vec<_>>();
        let comment = paints(0)[0];
        assert!(paints(1).iter().chain(&paints(2)).all(|p| *p == comment), "words in a comment aren't keywords");
        assert!(paints(4).iter().any(|p| *p != comment), "code after it is code");
        for run in &runs {
            assert!(run.marks.iter().all(|(r, _)| r.end <= run.code.len() && run.code.is_char_boundary(r.start)));
        }
    }
}
