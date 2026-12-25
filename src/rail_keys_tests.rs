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
