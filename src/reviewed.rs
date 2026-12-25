//! Going through the files in Changes: a tick on each one read, which folds it away and goes on
//! to the next, and the list of them all to jump from. A file that changes after its tick loses
//! it, so what an agent did since is never missed.

use std::collections::HashSet;
use std::hash::{DefaultHasher, Hash, Hasher};

use rune::{El, ScrollSpec, TextEdit, Tx, col, icon, row};
use rune_kit::diff::{FileDiff, FileStatus};
use rune_kit::{Kit, Placement, TextInput, popover, scrim};

use crate::icons;
use crate::state::{Molly, Overlay};
use crate::streamer::{self, text};
use crate::theme::{self, MollyColors};

/// The Changes head's count, which the list hangs from.
pub(crate) const SUMMARY: &str = "changes-summary";
const LIST: &str = "changes-files-list";
/// From this many files on, the list has a field to find one.
const FIND_FROM: usize = 9;
const ROW_H: f32 = 28.0;

#[derive(Default)]
pub struct Reviewed {
    /// The contents ticked so far, each with its folder and path.
    ticked: HashSet<u64>,
    /// When a tick was last pressed, by the window's clock.
    pressed: Option<f64>,
    /// What each file in Changes is now, in its order there.
    prints: Vec<u64>,
    /// What's typed to find a file in the list.
    pub(crate) find: TextEdit,
}

/// Whether a tool wrote this file for itself: a lock file, a build's output. They come after the
/// others in Changes, and wait to be opened.
pub(crate) fn nobody_reads(file: &FileDiff) -> bool {
    const NAMES: [&str; 12] = [
        "package-lock.json",
        "npm-shrinkwrap.json",
        "pnpm-lock.yaml",
        "bun.lock",
        "bun.lockb",
        "go.sum",
        "Package.resolved",
        "packages.lock.json",
        "gradle.lockfile",
        ".terraform.lock.hcl",
        "deno.lock",
        "flake.lock",
    ];
    let name = file.path().rsplit('/').next().unwrap_or_default();
    NAMES.contains(&name)
        || [".lock", ".min.js", ".min.css", ".js.map", ".css.map"].iter().any(|end| name.ends_with(end))
}

/// One file's changes in `root`, as a number that's another once they are.
fn print(root: &str, file: &FileDiff) -> u64 {
    let mut h = DefaultHasher::new();
    (root, &file.old_path, &file.new_path, file.status as u8, file.binary, &file.new_mode).hash(&mut h);
    for line in file.hunks.iter().flat_map(|hunk| &hunk.lines) {
        (line.kind as u8, &line.text, line.no_newline).hash(&mut h);
    }
    h.finish()
}

impl Molly {
    /// Changes shows these files now. Returns the paths whose tick no longer holds.
    pub(crate) fn note_changed_files(&mut self, files: &[FileDiff]) -> HashSet<String> {
        let root = self.auto_refresh.root.as_deref().unwrap_or_default();
        let prints: Vec<u64> = files.iter().map(|f| print(root, f)).collect();
        let was: HashSet<&str> = self
            .rail_diffs
            .files()
            .iter()
            .enumerate()
            .filter(|(i, _)| self.is_reviewed(*i))
            .map(|(_, f)| f.path())
            .collect();
        let lost = files
            .iter()
            .zip(&prints)
            .filter(|(f, print)| was.contains(f.path()) && !self.reviewed.ticked.contains(print))
            .map(|(f, _)| f.path().to_owned())
            .collect();
        self.reviewed.prints = prints;
        lost
    }

    pub(crate) fn is_reviewed(&self, file: usize) -> bool {
        self.reviewed.prints.get(file).is_some_and(|print| self.reviewed.ticked.contains(print))
    }

    pub(crate) fn reviewed_count(&self) -> usize {
        (0..self.rail_diffs.files().len()).filter(|&i| self.is_reviewed(i)).count()
    }

    /// Ticks a file and goes on to the next one that isn't, or takes its tick away. Returns the file
    /// it went on to.
    pub(crate) fn toggle_reviewed(&mut self, file: usize, tx: &mut Tx) -> Option<usize> {
        let &print = self.reviewed.prints.get(file)?;
        if self.reviewed.ticked.remove(&print) {
            self.rail_diffs.set_collapsed(file, false);
            return None;
        }
        self.reviewed.ticked.insert(print);
        let at_cursor = self.rail_diffs.cursor().is_some_and(|c| c.file == file);
        let reading = self.rail_diffs.visible_file();
        self.rail_diffs.set_collapsed(file, true);
        let n = self.rail_diffs.files().len();
        let next = (file + 1..n).chain(0..file).find(|&i| !self.is_reviewed(i))?;
        if !nobody_reads(&self.rail_diffs.files()[next]) {
            self.rail_diffs.set_collapsed(next, false);
        }
        // Only the file being read takes the page along; a tick further down leaves it.
        if at_cursor {
            self.rail_diffs.cursor_to_file(next);
        }
        if at_cursor || reading >= file {
            self.rail_diffs.scroll_to_file(next, tx);
        }
        Some(next)
    }

    /// Opens a file from the list.
    pub(crate) fn show_change(&mut self, file: usize, tx: &mut Tx) {
        self.overlay = None;
        self.rail_diffs.set_collapsed(file, false);
        // The last files can't scroll up to the top: the cursor says which one is being read.
        self.rail_diffs.cursor_to_file(file);
        self.rail_diffs.scroll_to_file(file, tx);
        tx.focus("changes-diff", false);
    }

    pub(crate) fn open_changed_files(&mut self) {
        self.reviewed.find = TextEdit::default();
        self.toggle_overlay(Overlay::ChangedFiles);
    }

    /// `v` ticks the file being read, while the diff has the keyboard.
    pub(crate) fn review_key(&mut self, ev: &rune::KeyEvent, tx: &mut Tx) -> bool {
        if tx.text_focused() || ev.mods != rune::Mods::default() || self.rail_diffs.files().is_empty() {
            return false;
        }
        if !matches!(&ev.key, rune::Key::Text(t) if rune_kit::letter::letter(t, tx) == "v") {
            return false;
        }
        let file = self.rail_diffs.cursor().map_or_else(|| self.rail_diffs.visible_file(), |c| c.file);
        self.toggle_reviewed(file, tx);
        true
    }
}

/// The side of a file's tick.
pub(crate) const TICK: f32 = 28.0;

/// The tick's own key, which stays with its file as others come and go.
fn tick_key(s: &Molly, file: usize) -> String {
    format!("reviewed-{}", s.rail_diffs.file_key(file).unwrap_or_default().trim_start_matches("df"))
}

/// The tick on a file's head. It has no box, since a box in the commit list says what goes in the
/// commit.
pub(crate) fn tick(s: &Molly, file: usize, k: &Kit, mc: &MollyColors) -> El {
    let on = s.is_reviewed(file);
    let name = s.rail_diffs.files().get(file).map(|f| crate::files::split_path(f.path()).0).unwrap_or_default();
    row()
        .key(tick_key(s, file))
        .role("checkbox")
        .checked(on)
        .label(streamer::plain(&format!("{name} reviewed")).into_owned())
        .help(if on { "Mark as not reviewed" } else { "Mark as reviewed" })
        .help_keys(["V"])
        .focusable(true)
        .size(TICK, TICK)
        .radius(theme::RADIUS_ROW)
        // Inside it: the tick is as tall as the head, whose edges would cut the ring off.
        .focus_ring(theme::RING, -theme::RING, k.c.border_focus)
        .center()
        .hover(mc.hover)
        .press(mc.press)
        // The file folds away and the next one takes its place, so a double click would tick both.
        .on_press_tx(move |s: &mut Molly, tx| {
            if crate::checkpoints::discard::on_its_own(&mut s.reviewed.pressed, tx.clock()) {
                let next = s.toggle_reviewed(file, tx);
                // The keyboard goes along to the next tick, as that one comes under the pointer.
                if tx.by_keys() {
                    let next = next.unwrap_or(file);
                    if let Some(row) = s.rail_diffs.file_key(next) {
                        tx.scroll_into_view_in("changes-diff", row);
                    }
                    tx.focus_when_shown(tick_key(s, next), true);
                }
            }
        })
        .child(icon(&icons::CHECK, theme::ICON_TOOL).color(if on { k.c.text_base } else { k.c.text_muted }))
}

/// The box a tick goes in, for a row or a key that is the checkbox: `None` when only some of what
/// it stands for is ticked.
pub(crate) fn tick_box(on: Option<bool>, mc: &MollyColors) -> El {
    let filled = on != Some(false);
    row()
        .size(theme::ICON_TOOL, theme::ICON_TOOL)
        .center()
        .radius(theme::RADIUS_MARK)
        .a11y_hidden()
        .fill(if filled { mc.primary_key } else { mc.transparent })
        .border(1.0, if filled { mc.primary_key } else { mc.text_quiet })
        .children(filled.then(|| {
            icon(if on.is_none() { &icons::MINUS } else { &icons::CHECK }, theme::ICON_DETAIL).color(mc.primary_key_fg)
        }))
}

/// Every file in Changes: press one to go to it.
pub(crate) fn files_menu(s: &Molly, k: &Kit, dark: bool) -> Vec<El> {
    let mc = theme::colors(dark);
    let c = &k.c;
    let files = s.rail_diffs.files();
    let query = s.reviewed.find.text.trim().to_lowercase();
    let shown: Vec<usize> =
        (0..files.len()).filter(|&i| query.is_empty() || files[i].path().to_lowercase().contains(&query)).collect();
    let mut body = col().w_full().padding(4.0).gap(4.0);
    if files.len() >= FIND_FROM {
        let first = shown.first().copied();
        let mut find = TextInput::new(&s.reviewed.find)
            .plain()
            .leading_icon(&icons::SEARCH)
            .leading_icon_size(theme::ICON_ROW)
            .height(ROW_H)
            .width(None)
            .label("Find a file")
            .placeholder("Find a file")
            .autofocus()
            .on_edit(|s: &mut Molly| &mut s.reviewed.find)
            .on_change(|_: &mut Molly, tx| tx.scroll_to_instant(LIST, 0.0, 0.0))
            .on_submit(move |s: &mut Molly, tx| {
                if let Some(i) = first {
                    s.show_change(i, tx)
                }
            });
        if !s.reviewed.find.text.is_empty() {
            find = find.clear_button();
        }
        body = body.child(find.build(k).key("changes-files-find").w_full());
    }
    let one = |i: usize| {
        let f = &files[i];
        let (base, dir) = crate::files::split_path(f.path());
        let done = s.is_reviewed(i);
        let (adds, dels) = s.rail_diffs.counts(i);
        let count =
            |sign: char, n: usize| (n > 0).then(|| text(format!("{sign}{n}")).font(k.ty.small).color(c.text_muted));
        let what = match f.status {
            FileStatus::Added => "Added",
            FileStatus::Deleted => "Deleted",
            FileStatus::Renamed => "Renamed",
            _ => "",
        };
        row()
            .key(format!("changes-file-{i}"))
            .role("menuitem")
            .focusable(true)
            .w_full()
            .h(ROW_H)
            .px(8.0)
            .gap(8.0)
            .center_y()
            .radius(theme::RADIUS_ROW)
            .hover(mc.hover)
            .press(mc.press)
            .label(streamer::plain(&format!("{}{}", f.path(), if done { ", reviewed" } else { "" })).into_owned())
            .on_press_tx(move |s: &mut Molly, tx| s.show_change(i, tx))
            .child(
                row()
                    .size(theme::ICON_ROW, theme::ICON_ROW)
                    .children(done.then(|| icon(&icons::CHECK, theme::ICON_ROW).color(c.text_muted))),
            )
            .child(
                text(base.to_owned())
                    .font(k.ty.ui)
                    .color(if done { c.text_muted } else { c.text_base })
                    .truncate_middle()
                    .min_w(0.0)
                    .shrink(),
            )
            .child(
                text(dir.to_owned())
                    .font(k.ty.small)
                    .color(c.text_muted)
                    .truncate_head()
                    .min_w(0.0)
                    .shrink_by(4.0)
                    .grow(1.0),
            )
            .children((!what.is_empty()).then(|| text(what).font(k.ty.small).color(c.text_muted)))
            .children(count('+', adds))
            .children(count('−', dels))
    };
    let list = if shown.is_empty() {
        col().w_full().child(text("No matching files").font(k.ty.ui).color(c.text_muted).h(ROW_H).px(8.0))
    } else {
        col().w_full().gap(theme::ITEM_GAP).children(shown.iter().map(|&i| one(i)))
    };
    let expanded = (0..files.len()).any(|i| !s.rail_diffs.collapsed(i));
    // What's done with all of them. The words line up with the names above.
    let act = |key: &'static str,
               word: &'static str,
               on: Option<bool>,
               end: Option<String>,
               press: fn(&mut Molly, &mut Tx)| {
        let act = row()
            .key(key)
            .label(word)
            .focusable(true)
            .w_full()
            .h(ROW_H)
            .px(8.0)
            .gap(8.0)
            .center_y()
            .radius(theme::RADIUS_ROW)
            .hover(mc.hover)
            .press(mc.press)
            .on_press_tx(move |s: &mut Molly, tx| {
                s.overlay = None;
                press(s, tx);
            })
            .child(
                row()
                    .size(theme::ICON_ROW, theme::ICON_ROW)
                    .children((on == Some(true)).then(|| icon(&icons::CHECK, theme::ICON_ROW).color(c.text_muted))),
            )
            .child(text(word).font(k.ty.ui).color(c.text_base).grow(1.0))
            .children(end.map(|keys| text(keys).font(k.ty.small).color(c.text_muted)));
        match on {
            Some(on) => act.role("menuitemcheckbox").checked(on),
            None => act.role("menuitem"),
        }
    };
    let acts = col()
        .w_full()
        .pt(4.0)
        .border_sides([1.0, 0.0, 0.0, 0.0], mc.card_edge)
        .child(act("changes-find-open", "Find in changes", None, Some(crate::keys::label("⌘F")), |s, tx| {
            if !s.diff_find.open {
                s.toggle_changes_find(tx)
            }
        }))
        .child(if expanded {
            act("changes-fold-all", "Collapse all files", None, None, |s, _| s.rail_diffs.set_all_collapsed(true))
        } else {
            act("changes-fold-all", "Expand all files", None, None, |s, _| s.rail_diffs.set_all_collapsed(false))
        })
        .child(act("changes-wrap", "Wrap long lines", Some(s.rail_diffs.wrap()), None, |s, _| s.toggle_diff_wrap()))
        .child(act("rail-diff-refresh", "Refresh changes", None, None, |s, _| s.refresh_rail_diff()));
    body = body
        .child(
            col()
                .key(LIST)
                .mx(-theme::RING)
                .my(-theme::RING)
                .min_h(0.0)
                .shrink()
                .max_h(420.0 + 2.0 * theme::RING)
                .child(list.padding(theme::RING))
                .scroll(ScrollSpec::default()),
        )
        .child(acts);
    let card = col()
        .key("changes-files-menu")
        .role("menu")
        .directional_focus()
        .label("Changed files")
        .modal(true, crate::second_press::dismiss)
        .on_any_press(crate::second_press::note_in_menu)
        .w((s.rail.width() - 2.0 * theme::GUTTER).clamp(264.0, 440.0))
        .min_h(0.0)
        .shrink()
        .radius(theme::RADIUS_PANEL)
        .fill(mc.popover_bg)
        .border(1.0, mc.card_edge)
        .box_shadow(mc.elevation.modal_contact)
        .box_shadow(mc.elevation.modal_ambient)
        .child(body.min_h(0.0).shrink());
    // From the last key of the head, so the list stays in the panel when Commit stands after its word.
    let end =
        if crate::git_actions::head_button(s, k, &mc).is_some() { crate::git_actions::BUTTON_KEY } else { SUMMARY };
    vec![
        scrim("changes-files-scrim", |s: &mut Molly| s.overlay = None),
        popover::anchored(k, card, end, Placement::BottomEnd, 4.0),
    ]
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::shell::view;
    use crate::tests::{click, hermetic, press};

    fn land(s: &mut Molly, files: Vec<FileDiff>) {
        let (root, n) = (s.workspace_root().unwrap(), files.len());
        s.land_changes(s.rail_req, &root, "main".into(), files, n, vec![]);
    }

    fn file(i: usize, new: &str) -> FileDiff {
        FileDiff::from_texts(format!("src/{i}.rs"), "old\n", new)
    }

    #[test]
    fn a_tick_folds_the_file_and_goes_when_it_changes() {
        let mut s = hermetic();
        crate::scene_changes(&mut s);
        land(&mut s, (0..3).map(|i| file(i, "new\n")).collect());
        let tx = &mut Tx::default();
        s.toggle_reviewed(0, tx);
        s.toggle_reviewed(1, tx);
        assert_eq!((s.reviewed_count(), s.is_reviewed(1), s.rail_diffs.collapsed(1)), (2, true, true));
        // One changes, one doesn't, and a new file comes before them.
        land(&mut s, vec![file(9, "x\n"), file(0, "new\n"), file(1, "newer\n"), file(2, "new\n")]);
        assert_eq!((0..4).map(|i| s.is_reviewed(i)).collect::<Vec<_>>(), [false, true, false, false]);
        assert!(s.rail_diffs.collapsed(1) && !s.rail_diffs.collapsed(2), "what changed opens again");
        s.toggle_reviewed(1, tx);
        assert!(!s.is_reviewed(1) && !s.rail_diffs.collapsed(1));
    }

    #[test]
    fn a_tick_goes_to_the_top_of_the_next_file() {
        let long = |n: usize| (0..n).map(|l| format!("line {l}\n")).collect::<String>();
        // From files that all fit to ones longer than the panel: the next head can already be on
        // screen, held at the top, or far below.
        let mut off = Vec::new();
        let mut top = 0.0;
        for lines in [4, 12, 20, 28, 60] {
            let mut s = hermetic();
            crate::scene_changes(&mut s);
            land(&mut s, (0..4).map(|i| file(i, &long(if i == 0 { 8 } else { lines }))).collect());
            let mut rt = rune::Runtime::new(s, view, (1200.0, 700.0), rune::Env::new(false, 1.0));
            rt.on_key = Some(crate::shell::on_key);
            for _ in 0..60 {
                rt.frame(0.016);
            }
            let head = |rt: &rune::Runtime<Molly>, file| rt.find(&rt.state.rail_diffs.file_key(file).unwrap());
            top = head(&rt, 0).unwrap().1;
            for next in 1..4 {
                rt.update(|s, tx| {
                    s.toggle_reviewed(next - 1, tx);
                });
                // Long enough for lines that close up to be done with it.
                for _ in 0..60 {
                    rt.frame(0.016);
                }
                let at = head(&rt, next).map(|at| at.1);
                // Near the end there's nothing left to scroll, so the head stays lower down.
                if at.is_none_or(|at| at < top - 0.5) || (lines == 60 && at != Some(top)) {
                    off.push((lines, next, at));
                }
            }
        }
        assert_eq!(off, [], "a file's head is at the top, at {top}, with its first line under it");
    }

    #[test]
    fn files_nobody_reads_come_last_and_stay_closed() {
        let mut s = hermetic();
        crate::scene_changes(&mut s);
        let root = s.workspace_root().unwrap();
        let file = |path: &str| FileDiff::from_texts(path, "a\n", "b\n");
        let files = ["Cargo.lock", "a.rs", "app/yarn.lock", "b.rs"].map(file).to_vec();
        s.rail_diffs.set_files(Vec::new());
        s.land_changes(s.rail_req, &root, "main".into(), files.clone(), 4, vec![]);
        let order = |s: &Molly| s.rail_diffs.files().iter().map(|f| f.path().to_owned()).collect::<Vec<_>>();
        assert_eq!(order(&s), ["a.rs", "b.rs", "Cargo.lock", "app/yarn.lock"]);
        // The same read again changes nothing: what's picked and unfolded stays.
        s.rail_diffs.set_collapsed(2, true);
        s.rail_diffs.cursor_to_file(1);
        s.land_changes(s.rail_req, &root, "main".into(), files, 4, vec![]);
        assert!(s.rail_diffs.cursor().is_some_and(|c| c.file == 1));
        // Going on from the last file read leads to a lock file, which waits to be opened.
        let tx = &mut Tx::default();
        s.toggle_reviewed(0, tx);
        s.toggle_reviewed(1, tx);
        assert!(s.rail_diffs.collapsed(2));
    }

    #[test]
    fn a_mode_is_said_in_words() {
        use rune_kit::diff::mode_words;
        assert_eq!(["100755", "100600"].map(|to| mode_words("100644", to)), ["Can now be run", "Permissions changed"]);
        assert_eq!(mode_words("100755", "100644"), "Can’t be run any more");
    }

    #[test]
    fn a_closed_file_opens_anywhere_on_its_row() {
        let mut s = hermetic();
        crate::review_scene::large(&mut s);
        let mut rt = rune::Runtime::new(s, view, (1240.0, 780.0), rune::Env::new(false, 1.0));
        rt.frame(0.016);
        let row =
            rt.elements().into_iter().filter(|e| e.key.as_deref() == Some("path")).nth(2).expect("a third file").rect;
        rt.pointer_down(row[0] + 2.0, row[1] + 4.0);
        rt.pointer_up(row[0] + 2.0, row[1] + 4.0);
        rt.frame(0.016);
        let open: Vec<usize> = (0..60).filter(|&i| !rt.state.rail_diffs.collapsed(i)).collect();
        assert_eq!(open.len(), 1, "{open:?}");
        assert!(rt.state.rail_diffs.files()[59].path() == "package-lock.json");
    }

    #[test]
    fn what_waits_for_the_pointer_can_be_reached_with_tab() {
        let mut s = hermetic();
        crate::review_scene::scene(&mut s);
        let mut rt = rune::Runtime::new(s, view, (1240.0, 780.0), rune::Env::new(false, 1.0));
        rt.on_key = Some(crate::shell::on_key);
        rt.frame(0.016);
        let mut seen = std::collections::HashSet::new();
        for _ in 0..80 {
            press(&mut rt, rune::Key::Tab, rune::Mods::default());
            if let Some(e) = rt.elements().into_iter().find(|e| e.focused) {
                seen.extend(e.key);
            }
        }
        for key in [SUMMARY, "toggle", "discard-file", "reviewed-0", "All"] {
            assert!(seen.contains(key), "{key} isn't in {seen:?}");
        }
    }

    #[test]
    fn every_folded_row_starts_where_the_code_does() {
        let text = |a: &str, b: &str| {
            (0..200)
                .map(|l| match l {
                    10 => format!("{a}\n"),
                    150 => format!("{b}\n"),
                    _ => format!("line {l}\n"),
                })
                .collect::<String>()
        };
        let mut s = hermetic();
        crate::scene_changes(&mut s);
        land(&mut s, vec![FileDiff::from_texts("src/a.rs", &text("old", "old"), &text("new", "new"))]);
        let mut rt = rune::Runtime::new(s, view, (1200.0, 1400.0), rune::Env::new(false, 1.0));
        for _ in 0..60 {
            rt.frame(0.016);
        }
        let left = |words: &str| {
            rt.elements()
                .iter()
                .find(|e| e.text.as_deref().is_some_and(|t| t == words))
                .unwrap_or_else(|| panic!("{words} is drawn"))
                .rect[0]
        };
        // The one in the middle opens both ways, with a key for each.
        assert_eq!(left("7 unchanged lines"), left("133 unchanged lines"));
    }

    #[test]
    fn a_files_name_stands_by_its_own_code() {
        let mut s = hermetic();
        crate::scene_changes(&mut s);
        land(
            &mut s,
            ["one", "two", "three"]
                .map(|n| FileDiff::from_texts(format!("{n}.rs"), "", &format!("first {n}\nlast {n}\n")))
                .to_vec(),
        );
        let mut rt = rune::Runtime::new(s, view, (1200.0, 900.0), rune::Env::new(false, 1.0));
        for _ in 0..60 {
            rt.frame(0.016);
        }
        let place = |rt: &rune::Runtime<Molly>, words: &str| {
            rt.elements()
                .iter()
                .find(|e| e.text.as_deref() == Some(words))
                .unwrap_or_else(|| panic!("{words} is drawn"))
                .rect
        };
        let [above, name, below] = ["last one", "two.rs", "first two"].map(|words| place(&rt, words));
        let (before, after) = (name[1] - above[1] - above[3], below[1] - name[1] - name[3]);
        assert!(before >= 2.0 * after, "{before} above it, {after} below");
        // Closed files are a list, each as far from the next.
        for f in 0..3 {
            rt.state.rail_diffs.set_collapsed(f, true);
        }
        rt.invalidate();
        for _ in 0..60 {
            rt.frame(0.016);
        }
        let [a, b, c] = ["one.rs", "two.rs", "three.rs"].map(|words| place(&rt, words)[1]);
        assert_eq!((b - a, c - b), (32.0, 32.0));
    }

    #[test]
    fn a_commit_without_a_branch_isnt_called_head() {
        let mut s = hermetic();
        crate::scene_changes(&mut s);
        let root = s.workspace_root().unwrap();
        s.land_changes(s.rail_req, &root, "HEAD".into(), vec![file(0, "new\n")], 1, vec![]);
        let mut rt = rune::Runtime::new(s, view, (1200.0, 700.0), rune::Env::new(false, 1.0));
        rt.frame(0.0);
        let said = |words: &str| rt.elements().iter().any(|e| e.text.as_deref() == Some(words));
        assert!(said("No branch") && !said("HEAD"));
    }

    #[test]
    fn the_list_of_files_stays_in_the_panel() {
        let mut s = hermetic();
        crate::review_scene::scene(&mut s);
        let mut rt = rune::Runtime::new(s, view, (1240.0, 780.0), rune::Env::new(false, 1.0));
        for _ in 0..30 {
            rt.frame(0.016);
        }
        assert!(rt.find(crate::git_actions::BUTTON_KEY).is_some(), "Commit stands after the word that opens it");
        click(&mut rt, SUMMARY);
        for _ in 0..60 {
            rt.frame(0.016);
        }
        let (list, head) =
            (crate::tests::rect_of(&rt, "changes-files-menu"), crate::tests::rect_of(&rt, "changes-head"));
        assert!(list[0] >= head[0] && list[0] + list[2] <= head[0] + head[2], "{list:?} in {head:?}");
    }

    #[test]
    fn a_double_click_ticks_one_file() {
        let mut s = hermetic();
        crate::scene_changes(&mut s);
        let long = (0..60).map(|l| format!("line {l}\n")).collect::<String>();
        land(&mut s, (0..4).map(|i| file(i, &long)).collect());
        let mut rt = rune::Runtime::new(s, view, (1200.0, 700.0), rune::Env::new(false, 1.0));
        for _ in 0..60 {
            rt.frame(0.016);
        }
        let [x, y, w, h] = crate::tests::rect_of(&rt, &tick_key(&rt.state, 0));
        let mut press = |after: usize| {
            for _ in 0..after {
                rt.frame(0.016);
            }
            rt.pointer_move(x + w / 2.0, y + h / 2.0);
            rt.pointer_down(x + w / 2.0, y + h / 2.0);
            rt.pointer_up(x + w / 2.0, y + h / 2.0);
            rt.frame(0.0);
            rt.state.reviewed_count()
        };
        // The next file's tick is under the pointer by the second press.
        assert_eq!([press(0), press(12), press(60)], [1, 1, 2]);
    }

    #[test]
    fn the_last_tick_leaves_every_file_folded() {
        let mut s = hermetic();
        crate::scene_changes(&mut s);
        land(&mut s, (0..6).map(|i| file(i, "new\n")).collect());
        s.rail_diffs.set_all_collapsed(true);
        for i in [3, 4, 5, 0, 1, 2] {
            s.toggle_reviewed(i, &mut Tx::default());
        }
        assert_eq!(s.reviewed_count(), 6);
        assert!((0..6).all(|i| s.rail_diffs.collapsed(i)));
    }

    #[test]
    fn the_list_finds_and_opens_a_file() {
        let mut s = hermetic();
        crate::scene_changes(&mut s);
        land(&mut s, (0..40).map(|i| file(i, "new\n")).collect());
        let mut rt = rune::Runtime::new(s, view, (1200.0, 700.0), rune::Env::new(false, 1.0));
        rt.on_key = Some(crate::shell::on_key);
        rt.frame(0.016);
        click(&mut rt, SUMMARY);
        rt.update(|s, _| s.reviewed.find = TextEdit::new("37"));
        rt.frame(0.016);
        assert!(rt.find("changes-file-37").is_some() && rt.find("changes-file-3").is_none());
        click(&mut rt, "changes-file-37");
        for _ in 0..3 {
            rt.frame(0.5);
        }
        assert!(rt.state.overlay.is_none() && !rt.state.rail_diffs.collapsed(37));
        // The keyboard is on the diff: v ticks the file that was opened, not one off screen.
        assert_eq!(rt.state.rail_diffs.files().len(), 40);
        press(&mut rt, rune::Key::Text("v".into()), rune::Mods::default());
        assert!(rt.state.is_reviewed(37) && rt.state.reviewed_count() == 1);
    }

    /// J, K and V do what they say with Caps Lock on, and on a keyboard that types another script,
    /// where the key with a J on it types о.
    #[test]
    fn the_letters_in_changes_work_whatever_the_keyboard_types() {
        use rune::{Key, KeyEvent, Mods, PhysicalKeyCode as At};
        let window = || {
            let mut s = hermetic();
            crate::scene_changes(&mut s);
            land(&mut s, (0..40).map(|i| file(i, "new\n")).collect());
            let mut rt = rune::Runtime::new(s, view, (1200.0, 700.0), rune::Env::new(false, 1.0));
            rt.on_key = Some(crate::shell::on_key);
            rt.frame(0.016);
            rt.update(|_, tx| tx.focus("changes-diff", false));
            rt.frame(0.016);
            rt
        };
        for (types, at) in [("v", At::KeyV), ("V", At::KeyV), ("м", At::KeyV), ("ω", At::KeyV)] {
            let mut rt = window();
            let base = types.to_lowercase().chars().next();
            rt.key_with(KeyEvent { key: Key::Text(types.into()), mods: Mods::default() }, at, base);
            rt.frame(0.016);
            assert_eq!(rt.state.reviewed_count(), 1, "{types} from {at:?} marks the file as reviewed");
        }
        for (types, at) in [("j", At::KeyJ), ("J", At::KeyJ), ("о", At::KeyJ), ("ξ", At::KeyJ)] {
            let mut rt = window();
            for _ in 0..3 {
                let base = types.to_lowercase().chars().next();
                rt.key_with(KeyEvent { key: Key::Text(types.into()), mods: Mods::default() }, at, base);
                rt.frame(0.5);
            }
            assert_ne!(rt.state.rail_diffs.visible_file(), 0, "{types} from {at:?} goes to the next change");
        }
    }

    #[test]
    fn a_files_counts_follow_what_lands() {
        let mut s = hermetic();
        crate::scene_changes(&mut s);
        for new in ["new\n", "one\ntwo\nthree\n"] {
            land(&mut s, (0..3).map(|i| file(i, new)).collect());
            for (i, f) in s.rail_diffs.files().iter().enumerate() {
                assert_eq!(s.rail_diffs.counts(i), (f.additions(), f.deletions()));
            }
            assert_eq!(s.rail_diffs.counts(0).0, new.lines().count());
        }
    }
}
