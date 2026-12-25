//! Changes with only the keyboard: what can be reached, and where focus is after each press.

use rune::{Env, Key, Mods, Runtime};
use rune_kit::diff::{DiffLine, FileDiff, LineRef, Side};

use crate::review_scene;
use crate::state::Molly;
use crate::tests::{hermetic, press};

fn runtime(scene: fn(&mut Molly)) -> Runtime<Molly> {
    let mut s = hermetic();
    scene(&mut s);
    let mut rt = Runtime::new(s, crate::shell::view, (1240.0, 780.0), Env::new(false, 1.0));
    rt.on_key = Some(crate::shell::on_key);
    rt.set_system_reduced_motion(true);
    settle(&mut rt);
    rt
}

fn settle(rt: &mut Runtime<Molly>) {
    for _ in 0..8 {
        rt.frame(0.1);
    }
}

fn key(rt: &mut Runtime<Molly>, key: Key) {
    press(rt, key, Mods::default());
    settle(rt);
}

fn space() -> Key {
    Key::Text(" ".into())
}

/// The path of what has focus, and where it is.
fn focused(rt: &Runtime<Molly>) -> (String, [f32; 4]) {
    rt.elements().into_iter().find(|e| e.focused).map(|e| (e.path.to_string(), e.rect)).unwrap_or_default()
}

/// Presses Tab until focus is on what `end` ends the path of.
fn tab_to(rt: &mut Runtime<Molly>, end: &str) {
    for _ in 0..80 {
        press(rt, Key::Tab, Mods::default());
        if focused(rt).0.ends_with(end) {
            return;
        }
    }
    panic!("Tab doesn't get to {end}");
}

/// Changes is read again, with `change` made to it since.
fn land(s: &mut Molly, change: impl FnOnce(&mut Vec<FileDiff>)) {
    let mut files = s.rail_diffs.files().to_vec();
    change(&mut files);
    let (dir, n) = (s.workspace_root().unwrap(), files.len());
    s.land_changes(s.rail_req, &dir, s.rail_branch.clone(), files, n, Vec::new());
}

fn at(file: usize, side: Side, line: u32) -> Option<DiffLine> {
    Some(DiffLine { file, at: LineRef::new(side, line) })
}

fn all_open(s: &mut Molly) {
    review_scene::large(s);
    s.rail_diffs.set_all_collapsed(false);
}

/// Three hundred lines, two of them changed.
fn far_apart(s: &mut Molly) {
    review_scene::scene(s);
    let text = |word: &str| {
        (1..=300)
            .map(|l| if l == 101 || l == 201 { format!("{word}\n") } else { format!("line {l}\n") })
            .collect::<String>()
    };
    land(s, |files| *files = vec![FileDiff::from_texts("a.rs", &text("old"), &text("new"))]);
}

/// Focus went from the tick to Discard beside it, so a second Space discarded the file.
#[test]
fn ticking_files_with_space_goes_from_tick_to_tick() {
    for scene in [review_scene::scene, all_open] {
        let mut rt = runtime(scene);
        tab_to(&mut rt, "/reviewed-0");
        for next in 1..4 {
            key(&mut rt, space());
            let (path, [_, y, _, h]) = focused(&rt);
            assert!(path.ends_with(&format!("/reviewed-{next}")), "{path}");
            assert!(y >= 100.0 && y + h <= 772.0, "in view, not at {y}");
            assert_eq!(rt.state.reviewed_count(), next);
        }
    }
    // The last one keeps the keyboard, and Space takes its tick away again.
    let mut rt = runtime(review_scene::scene);
    for i in [0, 1, 2] {
        rt.update(move |s, tx| {
            s.toggle_reviewed(i, tx);
        });
    }
    settle(&mut rt);
    rt.update(|_, tx| tx.focus("reviewed-3", true));
    settle(&mut rt);
    for count in [4, 3] {
        key(&mut rt, space());
        assert_eq!(rt.state.reviewed_count(), count);
        assert!(focused(&rt).0.ends_with("/reviewed-3"));
    }
    // An agent's edit takes a tick away under the keyboard.
    rt.update(|s, tx| {
        s.toggle_reviewed(3, tx);
    });
    rt.update(|_, tx| tx.focus("reviewed-3", true));
    settle(&mut rt);
    rt.update(|s, _| land(s, |files| files[3] = FileDiff::from_texts("src/old-sale.ts", "a\n", "b\n")));
    settle(&mut rt);
    assert_eq!(rt.state.reviewed_count(), 3);
    assert!(focused(&rt).0.ends_with("/reviewed-3"), "{:?}", focused(&rt));
}

#[test]
fn the_line_cursor_and_the_selection_stay_when_changes_is_read_again() {
    let mut s = hermetic();
    review_scene::scene(&mut s);
    let one = |path: &str, text: &str| FileDiff::from_texts(path, "", text);
    s.rail_diffs.set_cursor(at(1, Side::New, 8));
    let lines =
        rune_kit::diff::LineRange { file: 1, start: LineRef::new(Side::New, 6), end: LineRef::new(Side::New, 8) };
    s.rail_diffs.set_selection(Some(lines));
    // Another file changes, and one comes before it.
    land(&mut s, |files| files[2] = one("src/discounts.ts", "x\n"));
    assert_eq!((s.rail_diffs.cursor(), s.rail_diffs.selection()), (at(1, Side::New, 8), Some(lines)));
    land(&mut s, |files| files.insert(0, one("A.md", "x\n")));
    assert_eq!(s.rail_diffs.cursor(), at(2, Side::New, 8));
    assert_eq!(s.rail_diffs.selection(), Some(rune_kit::diff::LineRange { file: 2, ..lines }));

    // Lines come before the one it's on, which goes further down.
    let was = "}\na\n}\nb\n}\nc\n";
    land(&mut s, |files| *files = vec![one("a.rs", was), one("b.rs", "last\n")]);
    s.rail_diffs.set_cursor(at(0, Side::New, 5));
    land(&mut s, |files| files[0] = one("a.rs", &format!("new\nnew\n{was}")));
    assert_eq!(s.rail_diffs.cursor(), at(0, Side::New, 7));
    // Its line goes: the one in its place. Its file goes: the one in its place.
    land(&mut s, |files| files[0] = one("a.rs", "new\nnew\n}\na\n}\nb\nc\n"));
    assert_eq!(s.rail_diffs.cursor(), at(0, Side::New, 7));
    land(&mut s, |files| drop(files.remove(0)));
    assert_eq!(s.rail_diffs.cursor(), at(0, Side::New, 1));

    // Git lists a file twice that was taken out of it but is still there: as deleted, and as added.
    let mut gone = FileDiff::from_texts("b.rs", "last\n", "");
    gone.status = rune_kit::diff::FileStatus::Deleted;
    gone.new_path = None;
    let mut added = one("b.rs", "last\n");
    added.status = rune_kit::diff::FileStatus::Added;
    land(&mut s, |files| *files = vec![gone, added]);
    s.rail_diffs.set_cursor(at(1, Side::New, 1));
    land(&mut s, |files| files.push(one("z.rs", "x\n")));
    assert_eq!(s.rail_diffs.cursor(), at(1, Side::New, 1));
}

#[test]
fn opening_folded_lines_with_the_keyboard_goes_on_to_them() {
    // Eighty-odd lines in steps of twenty: the button stays while there are more, in view.
    let mut rt = runtime(far_apart);
    tab_to(&mut rt, "/expand/Down");
    let mut steps = 0;
    while !focused(&rt).0.ends_with("/changes-diff") {
        steps += 1;
        assert!(steps < 9);
        key(&mut rt, Key::Enter);
        let (path, [_, y, _, h]) = focused(&rt);
        assert!(y >= 100.0 && y + h <= 772.0, "{path} at {y}");
    }
    assert!(steps > 1);
    let first = 101 + 3 + 20 * (steps - 1) + 1;
    assert_eq!(rt.state.rail_diffs.cursor(), at(0, Side::New, first), "the first line that opened");
}

#[test]
fn all_the_folded_lines_can_be_opened_at_once_with_the_keyboard() {
    let mut rt = runtime(far_apart);
    tab_to(&mut rt, "/inner/all");
    key(&mut rt, space());
    assert_eq!(rt.state.rail_diffs.cursor(), at(0, Side::New, 1));
    assert_eq!(rt.state.rail_diffs.hidden(0, 0), Some(0));
}

/// Only the rows near what shows are built, and Tab left the panel after the last of them.
#[test]
fn tab_reaches_every_file_of_a_long_change() {
    let mut rt = runtime(all_open);
    tab_to(&mut rt, "/changes-diff");
    let mut seen = std::collections::BTreeSet::new();
    for _ in 0..600 {
        press(&mut rt, Key::Tab, Mods::default());
        rt.frame(0.1);
        let (path, [_, y, _, h]) = focused(&rt);
        let Some((_, rest)) = path.split_once("/rows/df") else {
            if path.contains("changes-diff/sticky") {
                continue;
            }
            break;
        };
        assert!(y >= 100.0 && y + h <= 772.0, "{path} at {y}");
        seen.insert(rest.split(['/', '.']).next().unwrap().parse::<usize>().unwrap());
    }
    assert_eq!(seen.into_iter().collect::<Vec<_>>(), (0..60).collect::<Vec<_>>());
    assert!(!focused(&rt).0.contains("changes-diff"), "and then leaves");
}

#[test]
fn folding_a_file_from_the_head_held_at_the_top_keeps_the_keyboard_on_it() {
    let mut rt = runtime(all_open);
    rt.update(|s, tx| {
        s.rail_diffs.scroll_to_line(3, LineRef::new(Side::New, 9), tx);
    });
    settle(&mut rt);
    let file = rt.state.rail_diffs.visible_file();
    rt.update(|_, tx| tx.focus("sticky", true));
    settle(&mut rt);
    assert!(focused(&rt).0.ends_with("/sticky/inner/toggle"));
    for folded in [true, false] {
        key(&mut rt, Key::Enter);
        assert_eq!(rt.state.rail_diffs.collapsed(file), folded);
        assert!(focused(&rt).0.ends_with(&format!("/df{file}/inner/toggle")), "{:?}", focused(&rt));
    }
}

#[test]
fn focus_can_leave_changes_immediately_after_tab_lands_inside() {
    let mut rt = runtime(all_open);
    tab_to(&mut rt, "/reviewed-1");
    press(&mut rt, Key::Tab, Mods::default());
    assert!(focused(&rt).0.contains("/rows/"));
    // Something else takes focus, with no key or press for it.
    rt.update(|_, tx| tx.focus("changes-summary", true));
    rt.frame(0.0);
    crate::tests::snap_window(&mut rt, "tab-focus-leaves");
    assert!(focused(&rt).0.ends_with("/changes-summary"), "{:?}", focused(&rt));
}
