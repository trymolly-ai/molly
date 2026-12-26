//! The rows of a change: what folding one file costs beside many others, and that every row keeps
//! a name of its own while a file is edited in place or its patch counts lines twice.

use rune::{Cx, Env, Key, KeyEvent, Mods, Runtime};
use rune_kit::Kit;
use rune_kit::diff::{DiffOptions, DiffState, DiffView, FileDiff, LineRef, Side};

type Changes = Runtime<DiffState>;

fn open(changes: DiffState) -> Changes {
    let view = |s: &DiffState, _: &mut Cx<DiffState>| {
        DiffView::new(|s: &DiffState| s, |s: &mut DiffState| s).build(s, &Kit::neutral(true))
    };
    let mut rt = Runtime::new(changes, view, (900.0, 2_000.0), Env::new(true, 1.0));
    settle(&mut rt);
    rt
}

fn settle(rt: &mut Changes) {
    for _ in 0..4 {
        rt.update(|_, _| {});
        rt.frame(0.5);
    }
}

/// The names of the rows on screen, from the top.
fn rows(rt: &Changes) -> Vec<String> {
    let mut rows = Vec::new();
    for e in rt.elements() {
        if let Some((_, rest)) = e.path.split_once("/rows/") {
            let name = rest.split('/').next().unwrap_or_default().to_owned();
            if name.starts_with("df") && !rows.contains(&name) {
                rows.push(name);
            }
        }
    }
    rows
}

fn press(rt: &mut Changes, key: Key) {
    rt.key(KeyEvent { key, mods: Mods::default() });
    settle(rt);
}

#[test]
fn folding_one_file_does_nothing_for_each_line_of_the_others() {
    let asked = |files: usize| {
        let text = |new: bool| (0..100).map(|n| format!("line {n} {}\n", new && n % 2 == 0)).collect::<String>();
        let one = |f: usize| FileDiff::from_texts(format!("{f}.rs"), &text(false), &text(true));
        let mut changes = DiffState::new((0..files).map(one).collect());
        let from = crate::speed_tests::ALLOCS.get().0;
        changes.set_collapsed(0, true);
        crate::speed_tests::ALLOCS.get().0 - from
    };
    // The list of rows itself grows a few times more. What grows with the lines is thousands.
    let (few, many) = (asked(2), asked(100));
    assert!(many < few + 50, "folding a file asks for memory {few} times beside 1 other and {many} times beside 99");
}

#[test]
fn a_file_edited_in_place_keeps_its_field_as_lines_come_and_go() {
    let file = |name: &str| FileDiff::from_texts(name, "one\ntwo\nthree\n", "one\n2\nthree\n");
    let mut changes = DiffState::new(vec![file("a.rs"), file("b.rs")]);
    assert!(changes.start_edit(1, 2, DiffOptions::default()));
    let mut rt = open(changes);
    assert_eq!(
        rows(&rt),
        ["df0", "df0.c1", "df0.o2", "df0.n2", "df0.c3", "df1", "df1.c1", "df1.o2", "df1.edit", "df1.c3"]
    );
    rt.update(|s, tx| tx.focus(format!("{}/field", s.edit_key().unwrap()), false));
    settle(&mut rt);
    press(&mut rt, Key::Text("x".into()));
    assert_eq!(rt.state.edit_text().as_deref(), Some("one\nx2\nthree\n"), "the field takes what's typed");
    press(&mut rt, Key::Enter);
    assert_eq!(rt.state.edit_text().as_deref(), Some("one\nx\n2\nthree\n"));
    assert_eq!(rt.state.edit_line(), Some(LineRef::new(Side::New, 3)));
    assert_eq!(rows(&rt)[5..], ["df1", "df1.c1", "df1.o2", "df1.n2", "df1.edit", "df1.c3"]);
    // The caret goes to an unchanged line, and the one it left has its own name again.
    press(&mut rt, Key::Down);
    press(&mut rt, Key::Text("!".into()));
    assert_eq!(rt.state.edit_text().as_deref(), Some("one\nx\n2\n!three\n"), "the field still has the keyboard");
    assert!(rows(&rt).iter().filter(|r| *r == "df1.edit").count() == 1 && !rows(&rt).contains(&"df0.edit".into()));
    rt.update(|s, _| s.set_collapsed(0, true));
    settle(&mut rt);
    press(&mut rt, Key::Text("?".into()));
    assert_eq!(rt.state.edit_text().as_deref(), Some("one\nx\n2\n!?three\n"), "also once a file above is folded");
    rt.update(|s, _| {
        s.stop_edit();
    });
    settle(&mut rt);
    assert!(!rows(&rt).iter().any(|r| r.ends_with(".edit")));
}

#[test]
fn a_patch_that_counts_its_lines_twice_still_shows_every_one() {
    let patch = "diff --git a/a.rs b/a.rs\n--- a/a.rs\n+++ b/a.rs\n\
        @@ -1,2 +1,2 @@\n one\n-two\n+2\n@@ -1,2 +1,2 @@\n uno\n-dos\n+due\n\
        diff --git a/b.rs b/b.rs\n--- a/b.rs\n+++ b/b.rs\n@@ -1,1 +1,1 @@\n-b\n+B\n";
    let changes = DiffState::new(rune_kit::diff::parse(patch));
    let mut rt = open(changes);
    let all = ["df0", "df0.c1", "df0.o2", "df0.n2", "df0.c1#1", "df0.o2#1", "df0.n2#1", "df1", "df1.o1", "df1.n1"];
    let named = |rt: &Changes| rows(rt).into_iter().filter(|r| !r.contains(".g")).collect::<Vec<_>>();
    assert_eq!(named(&rt), all);
    let shown = |rt: &Changes, word: &str| rt.elements().iter().any(|e| e.text.as_deref() == Some(word));
    assert!(["one", "uno", "dos", "due", "B"].iter().all(|word| shown(&rt, word)));
    rt.update(|s, _| s.set_collapsed(0, true));
    settle(&mut rt);
    assert_eq!(named(&rt), ["df0", "df1", "df1.o1", "df1.n1"]);
    rt.update(|s, _| s.set_collapsed(0, false));
    settle(&mut rt);
    assert_eq!(named(&rt), all, "each has the name it had");
}

#[test]
fn folding_keeps_the_place_after_another_file_came_in_at_the_top() {
    let file = |name: &str| {
        let text = |new: bool| (0..60).map(|n| format!("{name} {n} {}\n", new && n % 2 == 0)).collect::<String>();
        FileDiff::from_texts(name, &text(false), &text(true))
    };
    let mut rt = open(DiffState::new(["b.rs", "c.rs", "d.rs", "e.rs"].map(file).into()));
    rt.set_viewport((900.0, 300.0), 1.0);
    rt.update(|s, _| s.set_files(["a.rs", "b.rs", "c.rs", "d.rs", "e.rs"].map(file).into()));
    settle(&mut rt);
    rt.update(|s, tx| s.scroll_to_line(2, LineRef::new(Side::New, 40), tx));
    settle(&mut rt);
    let at = |rt: &Changes| (rt.state.visible_file(), rows(rt).contains(&"df1.n41".to_owned()));
    assert_eq!(at(&rt), (2, true), "c.rs, which keeps the number it had: {:?}", rows(&rt));
    rt.update(|s, tx| {
        s.set_collapsed(0, true);
        // Before anything is drawn again, the next file is still counted from c.rs.
        s.next_file(true, tx);
    });
    settle(&mut rt);
    assert_eq!(rt.state.files()[rt.state.visible_file()].path(), "d.rs");
}
