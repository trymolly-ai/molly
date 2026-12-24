//! Finding words in what Changes shows: every match is marked, folded files with one open when
//! it's reached, and the count says where you are.

use std::collections::HashMap;
use std::ops::Range;

use rune::{El, Key, KeyEvent, TextEdit, Tx, row};
use rune_kit::Kit;
use rune_kit::diff::{FileDiff, LineRef, Mark, Side};

use crate::find_bar::{self, Found};
use crate::rail::search_input;
use crate::state::Molly;
use crate::theme::MollyColors;

const FIELD: &str = "changes-find";
const DIFF: &str = "changes-diff";

#[derive(Default)]
pub struct DiffFind {
    pub(crate) open: bool,
    pub(crate) edit: TextEdit,
    /// Every match, from the top down.
    found: Vec<Hit>,
    /// Which of them are on a line.
    lines: HashMap<(usize, Side, u32), Range<usize>>,
    /// The one gone to last.
    at: Option<usize>,
}

struct Hit {
    file: usize,
    at: LineRef,
    range: Range<usize>,
}

/// Where `line` has `needle`, in lower case, whatever the case it's written in there.
fn matches(line: &str, needle: &str, out: &mut Vec<Range<usize>>) {
    if line.is_ascii() {
        let (line, needle) = (line.as_bytes(), needle.as_bytes());
        if needle.len() > line.len() {
            return;
        }
        let first = [needle[0], needle[0].to_ascii_uppercase()];
        let mut from = 0;
        while let Some(i) = memchr::memchr2(first[0], first[1], &line[from..]).map(|i| from + i) {
            if line.get(i..i + needle.len()).is_some_and(|s| s.eq_ignore_ascii_case(needle)) {
                out.push(i..i + needle.len());
                from = i + needle.len();
            } else {
                from = i + 1;
            }
        }
        return;
    }
    // Lower case can be longer or shorter than the letter it's of: keep where each came from.
    let (mut lower, mut from) = (String::new(), Vec::new());
    for (i, c) in line.char_indices() {
        for l in c.to_lowercase() {
            from.extend(std::iter::repeat_n(i..i + c.len_utf8(), l.len_utf8()));
            lower.push(l);
        }
    }
    out.extend(lower.match_indices(needle).map(|(i, m)| from[i].start..from[i + m.len() - 1].end));
}

fn search(files: &[FileDiff], needle: &str) -> Vec<Hit> {
    let mut found = Vec::new();
    let mut ranges = Vec::new();
    for (file, f) in files.iter().enumerate() {
        for line in f.hunks.iter().flat_map(|h| &h.lines) {
            let Some(at) =
                line.new.map(|n| LineRef::new(Side::New, n)).or(line.old.map(|n| LineRef::new(Side::Old, n)))
            else {
                continue;
            };
            matches(&line.text, needle, &mut ranges);
            found.extend(ranges.drain(..).map(|range| Hit { file, at, range }));
        }
    }
    found
}

impl Molly {
    /// Looks again, after the words or the changes did.
    pub(crate) fn find_in_changes(&mut self) {
        let find = &mut self.diff_find;
        if !find.open {
            return;
        }
        let was = find.at.and_then(|i| find.found.get(i)).map(|h| (h.file, h.at, h.range.clone()));
        let needle = find.edit.text.to_lowercase();
        find.found = if needle.is_empty() { Vec::new() } else { search(self.rail_diffs.files(), &needle) };
        find.lines.clear();
        for (i, h) in find.found.iter().enumerate() {
            find.lines.entry((h.file, h.at.side, h.at.line)).and_modify(|r| r.end = i + 1).or_insert(i..i + 1);
        }
        find.at = was.and_then(|(file, at, range)| {
            find.found.iter().position(|h| (h.file, h.at, &h.range) == (file, at, &range))
        });
    }

    pub(crate) fn toggle_changes_find(&mut self, tx: &mut Tx) {
        let open = !self.diff_find.open;
        self.diff_find = DiffFind { open, ..Default::default() };
        tx.focus(if open { FIELD } else { DIFF }, false);
    }

    /// Goes to the next match, or the one before; the first time, to the first from the file on
    /// screen down.
    pub(crate) fn step_changes_find(&mut self, forward: bool, tx: &mut Tx) {
        let n = self.diff_find.found.len();
        if n == 0 {
            return;
        }
        let next = match self.diff_find.at {
            Some(i) => (i + if forward { 1 } else { n - 1 }) % n,
            None => {
                let here = self.rail_diffs.visible_file();
                let first = self.diff_find.found.partition_point(|h| h.file < here) % n;
                if forward { first } else { (first + n - 1) % n }
            }
        };
        self.diff_find.at = Some(next);
        let hit = &self.diff_find.found[next];
        self.rail_diffs.scroll_to_line(hit.file, hit.at, tx);
    }

    /// ⌘F while Changes shows, and the keys of its field.
    pub(crate) fn changes_find_key(&mut self, ev: &KeyEvent, tx: &mut Tx) -> bool {
        if !self.changes_visible() || self.overlay.is_some() || self.rail_diffs.files().is_empty() {
            return false;
        }
        if ev.key == Key::Escape && self.diff_find.open && tx.focus_within(DIFF) {
            self.toggle_changes_find(tx);
            return true;
        }
        if ev.is_command('g')
            && !ev.mods.alt
            && self.diff_find.open
            && (tx.focus_within(DIFF) || tx.focus_within(FIELD))
        {
            self.step_changes_find(!ev.mods.shift, tx);
            return true;
        }
        if !ev.is_command('f') || ev.mods.shift || ev.mods.alt || (cfg!(target_os = "macos") && ev.mods.ctrl) {
            return false;
        }
        // Pressed again from elsewhere it goes back to the words already there.
        if self.diff_find.open && !tx.focus_within(FIELD) {
            tx.focus(FIELD, false);
        } else {
            self.toggle_changes_find(tx);
        }
        true
    }
}

/// The matches on a line, for the diff to mark.
pub(crate) fn marks(s: &Molly, file: usize, at: LineRef) -> Vec<(Range<usize>, Mark)> {
    let find = &s.diff_find;
    let Some(on) = find.lines.get(&(file, at.side, at.line)) else { return Vec::new() };
    on.clone()
        .map(|i| (find.found[i].range.clone(), if find.at == Some(i) { Mark::Active } else { Mark::Match }))
        .collect()
}

/// Finding, on the row that says what's compared, so opening it doesn't move the code.
pub(crate) fn bar(s: &Molly, k: &Kit, mc: &MollyColors) -> El {
    let find = &s.diff_find;
    let found = (!find.edit.text.is_empty()).then_some(Found { at: find.at, total: find.found.len() });
    let input = search_input(&find.edit)
        .label("Find in changes")
        .placeholder("Find in changes")
        .on_edit(|s: &mut Molly| &mut s.diff_find.edit)
        .on_change(|s: &mut Molly, _| s.find_in_changes())
        .on_submit(|s: &mut Molly, tx| s.step_changes_find(true, tx))
        .on_key(|s: &mut Molly, ev: &KeyEvent, tx| {
            if ev.key == Key::Enter && ev.mods.shift {
                s.step_changes_find(false, tx);
                return true;
            }
            ev.key == Key::Escape && {
                s.toggle_changes_find(tx);
                true
            }
        })
        .build(k)
        .key(FIELD);
    let bar = find_bar::bar("changes-find", input, found, k, mc, Molly::step_changes_find, Molly::toggle_changes_find);
    row().grow(1.0).min_w(0.0).child(find_bar::docked(bar, find.edit.focused, k, mc))
}

#[cfg(test)]
mod tests {
    use rune::Mods;

    use super::*;
    use crate::tests::{hermetic, press};

    #[test]
    fn a_match_is_found_in_any_case_and_marked_where_it_is() {
        let all = |line: &str, needle: &str| {
            let mut out = Vec::new();
            matches(line, needle, &mut out);
            out.into_iter().map(|r| line[r].to_owned()).collect::<Vec<_>>()
        };
        assert_eq!(all("Total total TOTAL", "total"), ["Total", "total", "TOTAL"]);
        assert_eq!(all("aaa", "aa"), ["aa"]);
        assert_eq!(all("İstanbul – ÉCOLE école", "école"), ["ÉCOLE", "école"]);
        assert_eq!(all("plain", "é"), Vec::<String>::new());
        assert_eq!(all("ab", "abc"), Vec::<String>::new());
    }

    /// As large a change as Changes shows: 400 files, 60,000 lines. Prints what each step takes:
    #[test]
    fn the_menu_of_changed_files_opens_find_with_the_caret_in_it() {
        let mut s = hermetic();
        crate::review_scene::files(&mut s);
        let mut rt = rune::Runtime::new(s, crate::shell::view, (1200.0, 700.0), rune::Env::new(false, 1.0));
        rt.on_key = Some(crate::shell::on_key);
        rt.frame(0.016);
        crate::tests::click(&mut rt, "changes-find-open");
        for _ in 0..3 {
            rt.frame(0.5);
        }
        press(&mut rt, Key::Text("code".into()), Mods::default());
        assert!(
            rt.state.overlay.is_none()
                && rt.state.diff_find.edit.text == "code"
                && !rt.state.diff_find.found.is_empty()
        );
    }

    /// `cargo test --release a_very_large_change -- --ignored --nocapture`.
    #[test]
    #[ignore = "a measurement"]
    fn a_very_large_change() {
        fn timed<T>(what: &str, f: impl FnOnce() -> T) -> T {
            let t = std::time::Instant::now();
            let out = f();
            println!("{what}: {:.1} ms", t.elapsed().as_secs_f64() * 1e3);
            out
        }
        let body = |new: bool| {
            (0..100)
                .map(|n| {
                    if n % 2 == 0 {
                        format!("    let value_{n} = compute(total, {n});\n")
                    } else {
                        format!("    call_{n}({new}, \"some words here\");\n")
                    }
                })
                .collect::<String>()
        };
        let mut patch = String::new();
        for i in 0..400 {
            patch += &format!(
                "diff --git a/src/m{i}.rs b/src/m{i}.rs\n--- a/src/m{i}.rs\n+++ b/src/m{i}.rs\n@@ -1,100 +1,100 @@\n"
            );
            for (a, b) in body(false).lines().zip(body(true).lines()) {
                if a == b {
                    patch += &format!(" {a}\n");
                } else {
                    patch += &format!("-{a}\n+{b}\n");
                }
            }
        }
        let files = timed("parse", || rune_kit::diff::parse(&patch));
        let again = files.clone();
        let mut s = hermetic();
        crate::scene_changes(&mut s);
        let root = s.workspace_root().unwrap();
        timed("land", || s.land_changes(s.rail_req, &root, "main".into(), files, 400, vec![]));
        timed("land the same again", || s.land_changes(s.rail_req, &root, "main".into(), again.clone(), 400, vec![]));
        timed("unfold all", || s.rail_diffs.set_all_collapsed(false));
        let mut changed = again;
        changed[200].hunks[0].lines[1].text.push('!');
        timed("land with one line more", || s.land_changes(s.rail_req, &root, "main".into(), changed, 400, vec![]));
        let tx = &mut Tx::default();
        timed("tick a file", || s.toggle_reviewed(0, tx));
        s.toggle_changes_find(tx);
        s.diff_find.edit = TextEdit::new("total");
        timed("find", || s.find_in_changes());
        timed("next match", || s.step_changes_find(true, tx));
        let mut rt = rune::Runtime::new(s, crate::shell::view, (1200.0, 700.0), rune::Env::new(false, 1.0));
        timed("first frame", || rt.frame(0.016));
        for i in 0..3 {
            rt.update(|s, tx| s.step_changes_find(i != 1, tx));
            timed("frame after a match", || rt.frame(0.016));
        }
        timed("idle view", || {
            rt.update(|s, _| s.checkpoints = std::mem::take(&mut s.checkpoints));
            rt.frame(0.016);
        });
        rt.update(|s, _| s.open_changed_files());
        timed("open the list", || rt.frame(0.016));
    }

    #[test]
    fn find_goes_through_folded_files_and_round_again() {
        let mut s = hermetic();
        crate::scene_changes(&mut s);
        let root = s.workspace_root().unwrap();
        let file = |i: usize| FileDiff::from_texts(format!("src/{i}.rs"), "keep\nold total\n", "keep\nnew Total\n");
        s.land_changes(s.rail_req, &root, "main".into(), (0..8).map(file).collect(), 8, vec![]);
        s.rail_diffs.set_all_collapsed(true);
        let mut rt = rune::Runtime::new(s, crate::shell::view, (1200.0, 700.0), rune::Env::new(false, 1.0));
        rt.on_key = Some(crate::shell::on_key);
        rt.frame(0.016);
        let code = crate::tests::rect_of(&rt, DIFF);
        press(&mut rt, Key::Command('f'), Mods { cmd: true, ..Mods::default() });
        rt.frame(0.016);
        assert_eq!(crate::tests::rect_of(&rt, DIFF), code, "the code stays where it was");
        for c in ["t", "o", "t"] {
            press(&mut rt, Key::Text(c.into()), Mods::default());
        }
        assert_eq!((rt.state.diff_find.edit.text.as_str(), rt.state.diff_find.found.len()), ("tot", 16));
        for _ in 0..3 {
            press(&mut rt, Key::Enter, Mods::default());
        }
        assert_eq!(rt.state.diff_find.at, Some(2));
        assert!(!rt.state.rail_diffs.collapsed(1) && rt.state.rail_diffs.collapsed(2), "only what it went to opens");
        assert_eq!(marks(&rt.state, 1, LineRef::new(Side::Old, 2)), [(4..7, Mark::Active)]);
        assert_eq!(marks(&rt.state, 1, LineRef::new(Side::New, 2)), [(4..7, Mark::Match)]);
        rt.update(|s, tx| {
            for _ in 0..3 {
                s.step_changes_find(false, tx);
            }
        });
        assert_eq!(rt.state.diff_find.at, Some(15), "round the start to the end");
        // The changes are read again with a file less: what's marked is what's there now.
        rt.update(|s, _| s.land_changes(s.rail_req, &root, "main".into(), (0..2).map(file).collect(), 2, vec![]));
        assert_eq!((rt.state.diff_find.found.len(), rt.state.diff_find.at), (4, None));
        press(&mut rt, Key::Escape, Mods::default());
        rt.frame(0.016);
        assert!(!rt.state.diff_find.open && marks(&rt.state, 1, LineRef::new(Side::Old, 2)).is_empty());
    }
}
