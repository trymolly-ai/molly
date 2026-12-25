//! The Files tab against real temporary folders: what's on disk changes while a file is open,
//! a comment is half written, or the filter is in use.

use std::path::{Path, PathBuf};
use std::process::Command;

use rune::{Env, Runtime, TextEdit};
use rune_kit::diff::{LineRange, LineRef, Side};

use crate::files::PreviewState;
use crate::rail_jobs::CHANGES_EVERY;
use crate::state::{Molly, Project, RailTab};

/// A temporary folder removed when the test ends.
struct Scratch(PathBuf);

impl std::ops::Deref for Scratch {
    type Target = Path;
    fn deref(&self) -> &Path {
        &self.0
    }
}

impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn scratch(name: &str) -> Scratch {
    let dir = std::env::temp_dir().join(format!("molly-files-{name}-{}", uuid::Uuid::now_v7()));
    std::fs::create_dir_all(&dir).unwrap();
    Scratch(dir.canonicalize().unwrap())
}

fn write(path: &Path, text: &str) -> String {
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    std::fs::write(path, text).unwrap();
    path.to_string_lossy().into_owned()
}

fn git(dir: &Path, args: &[&str]) {
    let out = Command::new("git")
        .args([
            "-c",
            "user.email=molly@example.invalid",
            "-c",
            "user.name=Molly",
            "-c",
            "commit.gpgsign=false",
            "-c",
            "core.hooksPath=/dev/null",
        ])
        .args(["-c", "protocol.file.allow=always"])
        .args(args)
        .current_dir(dir)
        .output()
        .unwrap();
    assert!(out.status.success(), "git {args:?}: {}", String::from_utf8_lossy(&out.stderr));
}

/// Molly with each folder as a project, the first one open in the Files tab.
fn molly(folders: &[&Path]) -> Molly {
    let mut s = crate::tests::hermetic();
    for (i, dir) in folders.iter().enumerate() {
        s.projects.push(Project {
            id: i + 1,
            name: format!("Project {}", i + 1),
            path: dir.to_string_lossy().into_owned(),
        });
    }
    s.select_project(Some(1));
    s.rail_tab = RailTab::Files;
    if !s.rail.is_open() {
        s.rail.toggle();
    }
    s
}

fn window(s: Molly) -> Runtime<Molly> {
    let mut rt = Runtime::new(s, crate::shell::view, (1240.0, 780.0), Env::new(false, 1.0));
    rt.set_system_reduced_motion(true);
    rt.on_key = Some(crate::shell::on_key);
    rt.frame(0.016);
    rt
}

fn shows(rt: &mut Runtime<Molly>, text: &str) -> bool {
    rt.invalidate();
    rt.frame(0.016);
    rt.accessibility_json().to_string().contains(text)
}

fn click(rt: &mut Runtime<Molly>, key: &str) {
    rt.invalidate();
    rt.frame(0.016);
    let (x, y) = rt.find(key).unwrap_or_else(|| panic!("{key} should be on screen"));
    rt.pointer_down(x, y);
    rt.pointer_up(x, y);
    rt.frame(0.016);
}

/// What the timer does each time it comes due while Files shows.
fn tick(s: &mut Molly) {
    thread_local!(static NOW: std::cell::Cell<f64> = const { std::cell::Cell::new(0.0) });
    s.sync_auto_refresh(NOW.get());
    NOW.set(NOW.get() + CHANGES_EVERY);
    s.sync_auto_refresh(NOW.get());
    s.sync_files();
}

fn shown(s: &Molly) -> &str {
    &s.rail_preview.as_ref().expect("a file is open").edit.text
}

fn line(s: &Molly, n: u32) -> Option<&str> {
    s.files_diff.line_text(0, LineRef::new(Side::New, n))
}

/// Starts a comment on line `n` and types `words`.
fn comment(rt: &mut Runtime<Molly>, n: u32, words: &str) {
    rt.update(|s, tx| {
        s.open_file_note(LineRange::line(0, LineRef::new(Side::New, n)), tx);
        s.file_note.as_mut().expect("the box opens").edit = TextEdit::new(words);
    });
    rt.frame(0.016);
}

fn typed(s: &Molly) -> Option<&str> {
    s.file_note.as_ref().map(|n| n.edit.text.as_str())
}

fn found(s: &Molly, query: &str) -> Vec<String> {
    s.files_index.search_page(query).0.into_iter().map(str::to_owned).collect()
}

#[test]
fn an_open_file_follows_what_is_on_disk() {
    let dir = scratch("follow");
    let path = write(&dir.join("a.rs"), "one\ntwo\n");
    let mut s = molly(&[&dir]);
    s.open_rail_file(&path);
    assert_eq!(shown(&s), "one\ntwo\n");

    write(&dir.join("a.rs"), "zero\none\ntwo\n");
    tick(&mut s);
    assert_eq!(shown(&s), "zero\none\ntwo\n", "on the timer");
    assert_eq!(line(&s, 2), Some("one"));

    write(&dir.join("a.rs"), "after the window came back\n");
    s.window_activated();
    assert_eq!(shown(&s), "after the window came back\n");

    s.rail_tab = RailTab::Terminal;
    write(&dir.join("a.rs"), "while hidden\n");
    crate::rail::select_tool(&mut s, RailTab::Files);
    assert_eq!(shown(&s), "while hidden\n", "on coming back to the tab");

    std::fs::remove_file(dir.join("a.rs")).unwrap();
    tick(&mut s);
    assert!(matches!(s.rail_preview.as_ref().unwrap().state, PreviewState::Failed(_)), "deleted");
    write(&dir.join("a.rs"), "back\n");
    tick(&mut s);
    assert_eq!(shown(&s), "back\n");
}

#[test]
fn an_unchanged_file_keeps_its_selection_and_a_changed_one_keeps_it_when_the_lines_are_the_same() {
    let dir = scratch("selection");
    let path = write(&dir.join("a.rs"), "one\ntwo\nthree\n");
    let mut s = molly(&[&dir]);
    s.open_rail_file(&path);
    let two = LineRange::line(0, LineRef::new(Side::New, 2));
    s.files_diff.set_selection(Some(two));
    tick(&mut s);
    assert_eq!(s.files_diff.selection(), Some(two));
    write(&dir.join("a.rs"), "one\ntwo\nthree\nfour\n");
    tick(&mut s);
    assert_eq!((shown(&s), s.files_diff.selection()), ("one\ntwo\nthree\nfour\n", Some(two)));
    write(&dir.join("a.rs"), "one\nother\nthree\nfour\n");
    tick(&mut s);
    assert_eq!((line(&s, 2), s.files_diff.selection()), (Some("other"), None), "those lines are gone");
}

#[test]
fn a_refresh_keeps_the_place_in_a_long_file() {
    let dir = scratch("place");
    let text: String = (1..=900).map(|n| format!("row {n};\n")).collect();
    let path = write(&dir.join("a.txt"), &text);
    let mut s = molly(&[&dir]);
    s.open_rail_file_at(&path, Some(500));
    let mut rt = window(s);
    rt.update(|s, tx| s.reveal_rail_line(tx));
    for _ in 0..4 {
        rt.frame(0.016);
    }
    assert!(shows(&mut rt, "row 505;") && !shows(&mut rt, "row 5;"));
    write(&dir.join("a.txt"), &text.replace("row 900;", "the end;"));
    rt.update(|s, _| tick(s));
    for _ in 0..4 {
        rt.frame(0.016);
    }
    assert_eq!(line(&rt.state, 900), Some("the end;"));
    assert!(shows(&mut rt, "row 505;") && !shows(&mut rt, "row 5;"));
}

#[test]
fn a_comment_follows_its_lines_when_the_file_changes() {
    let dir = scratch("comment");
    let path = write(&dir.join("a.rs"), "one\ntwo\nthree\n");
    let mut s = molly(&[&dir]);
    s.open_rail_file(&path);
    let mut rt = window(s);
    comment(&mut rt, 2, "why two?");

    write(&dir.join("a.rs"), "zero\none\ntwo\nthree\n");
    rt.update(|s, _| tick(s));
    rt.frame(0.016);
    assert_eq!(typed(&rt.state), Some("why two?"));
    assert_eq!(rt.state.files_diff.annotations().first().map(|a| a.at.line), Some(3), "the box stays under its line");
    assert_eq!(rt.state.file_note.as_ref().unwrap().context.source, "L3", "and names the line it's on now");
    assert!(!shows(&mut rt, "Review your comment"));

    write(&dir.join("a.rs"), "zero\none\n2\nthree\n");
    rt.update(|s, _| tick(s));
    assert_eq!(typed(&rt.state), Some("why two?"));
    assert!(shows(&mut rt, "The code changed. Review your comment."));
    crate::tests::snap_window(&mut rt, "files-comment-changed");

    std::fs::remove_file(dir.join("a.rs")).unwrap();
    rt.update(|s, _| tick(s));
    assert!(shows(&mut rt, "why two?"), "still there to copy or send when the file is gone");
}

#[test]
fn a_half_written_comment_stays_with_its_file() {
    let dir = scratch("draft");
    let a = write(&dir.join("a.rs"), "one\ntwo\n");
    let b = write(&dir.join("b.rs"), "bee\n");
    let mut s = molly(&[&dir]);
    s.open_rail_file(&a);
    let mut rt = window(s);
    comment(&mut rt, 2, "why two?");
    rt.update(|s, _| s.open_rail_file(&b));
    rt.frame(0.016);
    assert_eq!(typed(&rt.state), None);
    assert!(rt.find("file-note").is_none(), "not on another file");
    rt.update(|s, _| s.open_rail_file(&a));
    rt.frame(0.016);
    assert_eq!(typed(&rt.state), Some("why two?"), "opening another file");
    assert!(rt.find("file-note").is_some());

    click(&mut rt, "files-close");
    assert!(rt.state.rail_preview.is_none());
    rt.update(|s, _| s.open_rail_file(&a));
    assert_eq!(typed(&rt.state), Some("why two?"), "closing the file");
    rt.update(|s, tx| s.open_file_note(LineRange::line(0, LineRef::new(Side::New, 1)), tx));
    assert_eq!(typed(&rt.state), Some("why two?"), "the + on another line moves the box");
    assert_eq!(rt.state.file_note.as_ref().unwrap().context.source, "L1");

    // Cancel is how it goes away; an empty box isn't kept.
    rt.update(|s, _| s.close_file_note());
    rt.update(|s, _| {
        s.open_rail_file(&b);
        s.open_rail_file(&a);
    });
    assert_eq!(typed(&rt.state), None);
    comment(&mut rt, 1, "");
    rt.update(|s, _| {
        s.open_rail_file(&b);
        s.open_rail_file(&a);
    });
    assert_eq!(typed(&rt.state), None);
}

#[test]
fn new_files_are_found_without_pressing_the_files_tab() {
    let dir = scratch("new");
    write(&dir.join("old.rs"), "");
    let mut s = molly(&[&dir]);
    s.sync_files();
    write(&dir.join("fresh.rs"), "");
    // The filter.
    s.files_filter = TextEdit::new("fresh");
    s.sync_files();
    assert_eq!(found(&s, "fresh"), ["fresh.rs"]);
    // An agent or a command made another one while the filter is in use.
    write(&dir.join("fresher.rs"), "");
    s.auto_refresh.shell_output = true;
    s.sync_auto_refresh(0.0);
    s.sync_auto_refresh(crate::rail_jobs::SHELL_QUIET);
    s.sync_files();
    assert_eq!(found(&s, "fresher"), ["fresher.rs"]);
    // An @ mention, with the rail closed.
    s.files_filter.clear();
    s.rail.toggle();
    s.sync_files();
    write(&dir.join("mention.rs"), "");
    s.composer = TextEdit::new("@ment");
    s.composer.set_caret(5);
    s.sync_files();
    assert_eq!(s.files_index.mentions("ment"), ["mention.rs"]);
}

#[test]
fn the_tree_follows_the_folder_without_flickering() {
    let dir = scratch("tree");
    let mut s = molly(&[&dir]);
    assert!(s.rail_tree.is_empty());
    s.defer_jobs();
    s.sync_auto_refresh(0.0);
    let mut rt = window(s);
    assert!(!shows(&mut rt, "Reading folder"), "an empty folder stays as it is while it's read again");
    let mut s = rt.state;
    s.finish_jobs();
    write(&dir.join("fresh.rs"), "");
    tick(&mut s);
    assert_eq!(s.rail_tree.iter().map(|n| n.name.as_str()).collect::<Vec<_>>(), ["fresh.rs"]);
}

#[test]
fn a_folder_another_repository_ignores_can_be_searched() {
    let dir = scratch("ignored");
    git(&dir, &["init", "-q"]);
    write(&dir.join(".gitignore"), "work/\n");
    write(&dir.join("work/app/src/main.rs"), "");
    let app = dir.join("work/app");
    let s = molly(&[&app]);
    assert_eq!(found(&s, "main"), ["src/main.rs"]);
}

#[test]
fn search_lists_files_that_exist_and_looks_inside_nested_repositories() {
    let dir = scratch("nested");
    let lib = scratch("lib");
    git(&lib, &["init", "-q"]);
    write(&lib.join("shared_sub.rs"), "");
    git(&lib, &["add", "."]);
    git(&lib, &["commit", "-qm", "lib"]);

    git(&dir, &["init", "-q"]);
    write(&dir.join("kept.rs"), "");
    write(&dir.join("removed.rs"), "");
    git(&dir, &["submodule", "--quiet", "add", lib.to_str().unwrap().trim_start_matches(r"\\?\"), "vendor/sub"]);
    git(&dir, &["add", "."]);
    git(&dir, &["commit", "-qm", "start"]);
    std::fs::remove_file(dir.join("removed.rs")).unwrap();
    write(&dir.join("nested/inner.rs"), "");
    git(&dir.join("nested"), &["init", "-q"]);

    let s = molly(&[&dir]);
    assert_eq!(found(&s, "removed"), [""; 0], "a deleted file");
    assert_eq!(found(&s, "nested"), ["nested/inner.rs"]);
    assert_eq!(found(&s, "vendor/sub"), ["vendor/sub/shared_sub.rs"]);
    assert_eq!(found(&s, "rs"), ["kept.rs", "nested/inner.rs", "vendor/sub/shared_sub.rs"]);
}

#[test]
fn a_file_opened_for_what_changed_marks_its_lines_and_starts_at_the_first() {
    let dir = scratch("changed");
    let text = |n: usize| if n == 4 || n == 150 { format!("new {n}\n") } else { format!("line {n}\n") };
    git(&dir, &["init", "-q"]);
    let path = write(&dir.join("a.rs"), &(1..=200).map(|n| format!("line {n}\n")).collect::<String>());
    git(&dir, &["add", "."]);
    git(&dir, &["commit", "-qm", "start"]);
    write(&dir.join("a.rs"), &(1..=200).filter(|n| *n != 100).map(text).collect::<String>());

    let mut s = molly(&[&dir]);
    let marked = |s: &Molly| s.rail_preview.as_ref().unwrap().marked().collect::<Vec<_>>();
    s.show_changed_file(&path, &mut rune::Tx::default());
    // Line 100 was taken out, so there's nothing of it to mark.
    assert_eq!(marked(&s), [4, 149]);
    assert!(s.files_diff.tinted(Some(4)) && !s.files_diff.tinted(Some(5)));
    assert_eq!(s.files_diff.selection(), None, "marked, not picked");

    // What the agent writes next is marked too.
    write(&dir.join("a.rs"), &format!("first\n{}", (1..=200).map(|n| format!("line {n}\n")).collect::<String>()));
    tick(&mut s);
    assert_eq!(marked(&s), [1]);
    assert!(s.files_diff.tinted(Some(1)) && !s.files_diff.tinted(Some(4)));

    // Opened to read, it's just the file. So is a new one, which would be marked all through.
    s.open_rail_file(&path);
    assert_eq!(marked(&s), [0; 0]);
    let fresh = write(&dir.join("fresh.rs"), "one\n");
    git(&dir, &["add", "."]);
    s.show_changed_file(&fresh, &mut rune::Tx::default());
    assert_eq!(marked(&s), [0; 0]);
}

#[test]
fn accented_names_are_found_however_they_are_stored() {
    let decomposed = "re\u{301}sume\u{301}.md";
    let index: crate::files::FileIndex =
        [decomposed.to_owned(), "Ü.txt".to_owned(), "한글.txt".to_owned()].into_iter().collect();
    assert_eq!(index.search_page("résumé").0, [decomposed]);
    assert_eq!(index.search_page("RÉS").0, [decomposed]);
    assert_eq!(index.search_page("u\u{308}").0, ["Ü.txt"]);
    assert_eq!(index.search_page("\u{1112}\u{1161}\u{11ab}").0, ["한글.txt"]);
}

#[test]
fn a_link_past_the_first_lines_opens_there() {
    let dir = scratch("far");
    let text: String = (1..=10_000).map(|n| format!("line {n}\n")).collect();
    let path = write(&dir.join("long.txt"), &text);
    let mut s = molly(&[&dir]);
    s.open_rail_file_at(&path, Some(7_000));
    assert_eq!(s.rail_preview.as_ref().unwrap().line, Some(7_000));
    assert_eq!(line(&s, 7_000), Some("line 7000"));
    assert_eq!(s.files_diff.selection(), Some(LineRange::line(0, LineRef::new(Side::New, 7_000))));
    let mut rt = window(s);
    rt.update(|s, tx| s.reveal_rail_line(tx));
    for _ in 0..4 {
        rt.frame(0.016);
    }
    assert!(shows(&mut rt, "Lines 5,500–8,499 of 10,000"));
    crate::tests::snap_window(&mut rt, "files-far-line");
    comment(&mut rt, 7_000, "here");
    let note = rt.state.file_note.as_ref().unwrap();
    assert_eq!((note.context.source.as_str(), note.context.body.as_str()), ("L7000", "long.txt\nline 7000"));
    // The last line, then one that isn't there.
    rt.update(|s, _| s.open_rail_file_at(&path, Some(10_000)));
    assert_eq!(line(&rt.state, 10_000), Some("line 10000"));
    rt.update(|s, _| s.open_rail_file_at(&path, Some(10_001)));
    assert_eq!(line(&rt.state, 1), Some("line 1"));
    assert!(shows(&mut rt, "No line 10,001 in this file"));
}

#[test]
fn a_long_file_shows_later_and_earlier_lines_and_keeps_the_comment() {
    let dir = scratch("parts");
    let text: String = (1..=7_000).map(|n| format!("line {n}\n")).collect();
    let path = write(&dir.join("long.txt"), &text);
    let mut s = molly(&[&dir]);
    s.open_rail_file(&path);
    let mut rt = window(s);
    assert!(rt.find("files-earlier").is_none(), "the file starts here");
    comment(&mut rt, 10, "here");

    click(&mut rt, "files-later");
    assert_eq!(line(&rt.state, 3_001), Some("line 3001"));
    assert_eq!(line(&rt.state, 3_000), Some("line 3000"), "the line it continues from stays");
    rt.update(|s, tx| s.reveal_rail_line(tx));
    for _ in 0..4 {
        rt.frame(0.016);
    }
    assert!(shows(&mut rt, "line 3000: line 3000"), "and is in view");
    assert_eq!(typed(&rt.state), Some("here"));
    assert!(shows(&mut rt, "Your comment is kept."));

    // A change on disk keeps the part that shows.
    write(&dir.join("long.txt"), &format!("{text}line 7001\n"));
    tick(&mut rt.state);
    assert_eq!(rt.state.rail_preview.as_ref().unwrap().total, Some(7_001));
    assert_eq!(line(&rt.state, 3_001), Some("line 3001"));

    for _ in 0..5 {
        rt.invalidate();
        rt.frame(0.016);
        if rt.find("files-later").is_some() {
            click(&mut rt, "files-later");
        }
    }
    assert_eq!(line(&rt.state, 7_001), Some("line 7001"));
    assert!(rt.find("files-later").is_none(), "the file ends here");
    for _ in 0..5 {
        rt.invalidate();
        rt.frame(0.016);
        if rt.find("files-earlier").is_some() {
            click(&mut rt, "files-earlier");
        }
    }
    assert_eq!(line(&rt.state, 1), Some("line 1"));
    assert!(rt.find("files-earlier").is_none());
    assert_eq!(typed(&rt.state), Some("here"));
    assert!(!rt.state.file_note_adrift(), "the comment is back under its line");
}

#[test]
fn a_line_past_the_size_limit_opens_too() {
    let dir = scratch("heavy");
    // 2,000 lines of 2 KB: line 1,900 is past the first 2 MB but not past the first 3,000 lines.
    let text: String = (1..=2_000).map(|n| format!("{n} {}\n", "x".repeat(2_000))).collect();
    let path = write(&dir.join("wide.txt"), &text);
    let mut s = molly(&[&dir]);
    s.open_rail_file_at(&path, Some(1_900));
    assert!(line(&s, 1_900).is_some_and(|l| l.starts_with("1900 ")));
    s.open_rail_file(&path);
    let last = shown(&s).lines().count() as u32;
    assert!(line(&s, last).is_some_and(|l| l.len() > 2_000), "no line is cut in half");
}

#[test]
fn the_note_over_a_partial_file_says_what_is_missing() {
    let dir = scratch("notes");
    let long = write(&dir.join("long.txt"), &"line\n".repeat(3_005));
    let wide = write(&dir.join("app.min.js"), &"x".repeat(30_000));
    let heavy = write(&dir.join("heavy.txt"), &format!("{}\n", "y".repeat(5_000)).repeat(1_000));
    let whole = write(&dir.join("whole.txt"), "line\n");
    let mut rt = window(molly(&[&dir]));
    for (path, note) in [(&long, "Lines 1–3,000 of 3,005"), (&wide, "Long lines are shortened"), (&heavy, " of 1,000")]
    {
        rt.update(|s, _| s.open_rail_file(path));
        assert!(shows(&mut rt, note), "{note}");
    }
    rt.update(|s, _| s.open_rail_file(&whole));
    rt.frame(0.016);
    assert!(rt.find("files-note").is_none());
}

#[test]
fn switching_projects_brings_back_the_open_file() {
    let (one, two) = (scratch("one"), scratch("two"));
    let a = write(&one.join("src/a.rs"), "one\ntwo\n");
    let b = write(&two.join("b.rs"), "bee\n");
    let mut s = molly(&[&one, &two]);
    s.open_rail_file_at(&a, Some(2));
    s.select_project(Some(2));
    assert!(s.rail_preview.is_none(), "another project's file isn't shown");
    s.open_rail_file(&b);
    s.select_project(Some(1));
    let p = s.rail_preview.as_ref().expect("the file is open again");
    assert_eq!(
        (p.path.as_str(), p.line, p.edit.text.as_str(), p.dir.as_str()),
        (a.as_str(), Some(2), "one\ntwo\n", "src")
    );
    // Closed, or gone, stays closed.
    s.rail_preview = None;
    std::fs::remove_file(&b).unwrap();
    s.select_project(Some(2));
    assert!(s.rail_preview.is_none());
    s.select_project(Some(1));
    assert!(s.rail_preview.is_none());
}

#[test]
fn closing_a_file_or_opening_one_from_the_narrow_tree_keeps_keyboard_focus() {
    let dir = scratch("focus");
    let path = write(&dir.join("a.rs"), "one\n");
    let mut s = molly(&[&dir]);
    s.open_rail_file(&path);
    let mut rt = window(s);
    click(&mut rt, "files-close");
    rt.frame(0.016);
    rt.update(|_, tx| assert!(tx.focus_within("files-filter"), "{:?}", tx.focused()));

    rt.update(|s, _| {
        s.open_rail_file(&path);
        s.browsing_compact_tree = true;
        s.open_rail_file(&path);
    });
    assert_eq!(rt.state.pending_focus, Some("files-tree-toggle"));
}

#[test]
fn a_picture_redraws_when_its_file_changes() {
    let dir = scratch("picture");
    let path = dir.join("one.png");
    let png = |side| {
        rune::ClipboardImage::from_rgba(side, side, &vec![200; (side * side * 4) as usize]).unwrap().png().to_vec()
    };
    std::fs::write(&path, png(2)).unwrap();
    let mut s = molly(&[&dir]);
    s.open_rail_file(path.to_str().unwrap());
    let drawn = |s: &Molly| {
        let p = s.rail_preview.as_ref().unwrap();
        let image = s.picture_version(p.image.as_ref().unwrap(), 256.0, p.version);
        for _ in 0..1000 {
            if image.is_ready() {
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(5));
        }
        (image.intrinsic_size(), image)
    };
    // The first picture stays alive, as it does while the viewer draws it.
    let (size, _first) = drawn(&s);
    assert_eq!(size, Some([2.0, 2.0]));
    std::fs::write(&path, png(6)).unwrap();
    tick(&mut s);
    assert_eq!(drawn(&s).0, Some([6.0, 6.0]));
}

#[test]
#[ignore = "manual Files timings"]
fn measure_listing_and_reading() {
    let dir = scratch("timings");
    for d in 0..300 {
        std::fs::create_dir_all(dir.join(format!("d{d}"))).unwrap();
        for f in 0..100 {
            std::fs::write(dir.join(format!("d{d}/f{f}.rs")), "").unwrap();
        }
    }
    let log = write(&dir.join("big.log"), &"a line of an ordinary log file\n".repeat(2_000_000));
    git(&dir, &["init", "-q"]);
    git(&dir, &["add", "."]);
    let mut s = molly(&[&dir]);
    for _ in 0..3 {
        let start = std::time::Instant::now();
        s.refresh_files_index();
        eprintln!("list {} files: {:?}", s.files_index.len(), start.elapsed());
        let start = std::time::Instant::now();
        let out = crate::agent::git_command()
            .args(["ls-files", "--cached", "--others", "--exclude-standard", "-z"])
            .current_dir(&*dir)
            .output()
            .unwrap();
        eprintln!("  of which git: {:?} ({} bytes)", start.elapsed(), out.stdout.len());
        let start = std::time::Instant::now();
        s.open_rail_file_at(&log, Some(1_900_000));
        eprintln!("open line 1,900,000 of 62 MB: {:?}", start.elapsed());
        assert_eq!(line(&s, 1_900_000), Some("a line of an ordinary log file"));
        let start = std::time::Instant::now();
        s.refresh_rail_preview();
        eprintln!("look again, unchanged: {:?}", start.elapsed());
    }
}

#[test]
fn the_filter_takes_words_apart_and_forgives_a_slip() {
    let index: crate::files::FileIndex = ["src/overlays/composer_menus.rs", "src/pages/composer.rs", "docs/menus.md"]
        .map(String::from)
        .into_iter()
        .collect();
    assert_eq!(index.search("menus composer").0, ["src/overlays/composer_menus.rs"]);
    assert_eq!(index.search("pages comp").0, ["src/pages/composer.rs"]);
    assert_eq!(index.search("composr"), (vec!["src/pages/composer.rs", "src/overlays/composer_menus.rs"], 2));
    assert_eq!(index.search("menu").1, 2, "what was typed comes before a guess");
    assert!(index.mentions("composr").is_empty(), "@ never guesses: Enter would put the file in the message");
}

#[test]
#[ignore = "manual file search benchmark"]
fn measure_a_guess_in_a_large_folder() {
    let index: crate::files::FileIndex =
        (0..crate::files::INDEX_LIMIT).map(|i| format!("src/part_{}/feature_{i:05}_view.rs", i % 90)).collect();
    for query in ["feature", "featrue", "nothing like it"] {
        let start = std::time::Instant::now();
        let found = index.search(query).1;
        eprintln!("{query}: {found} in {:?}", start.elapsed());
    }
}

#[test]
fn the_list_ends_as_far_from_the_panel_s_edge_as_it_starts_at_any_width() {
    let dir = scratch("widths");
    for n in 0..60 {
        write(&dir.join(format!("a-rather-long-name-for-one-file-{n}.rs")), "one\n");
    }
    let mut rt = Runtime::new(molly(&[&dir]), crate::shell::view, (1700.0, 780.0), Env::new(true, 1.0));
    for width in [360.0, 440.0, 460.0, 480.0, 700.0] {
        rt.update(move |s, _| s.rail.set_width(width));
        for _ in 0..12 {
            rt.frame(0.1);
        }
        let ends = |key: &str| {
            rt.elements()
                .into_iter()
                .find(|e| e.key.as_deref() == Some(key))
                .map(|e| [e.rect[0], e.rect[0] + e.rect[2]])
                .unwrap()
        };
        let (sheet, row) = (ends("rail-sheet"), ends("tree-node-0"));
        assert_eq!(row[0] - sheet[0], sheet[1] - row[1], "at {width}: {row:?} in {sheet:?}");
    }
}

/// The first file opened from the list left focus on the button that hides the panel.
#[test]
fn opening_a_file_from_the_keyboard_keeps_focus_by_the_list() {
    use rune::{Key, Mods};
    let dir = scratch("open-by-keys");
    write(&dir.join("a.rs"), "one\n");
    write(&dir.join("b.rs"), "two\n");
    let on = |rt: &mut Runtime<Molly>, key: &'static str| {
        let mut at = false;
        rt.update(|_, tx| at = tx.focus_within(key));
        at
    };
    for (width, row) in [(500.0, "files-tree-toggle"), (900.0, "tree-node-1")] {
        for open in [Key::Enter, Key::Text(" ".into())] {
            let mut s = molly(&[&dir]);
            s.rail.set_width(width);
            let mut rt = window(s);
            rt.set_viewport((1500.0, 780.0), 1.0);
            rt.update(|_, tx| tx.focus("files-filter", true));
            rt.frame(0.016);
            for key in [Key::Down, Key::Down, open] {
                crate::tests::press(&mut rt, key, Mods::default());
                rt.frame(0.016);
            }
            assert_eq!(rt.state.rail_preview.as_ref().map(|p| p.name.as_str()), Some("b.rs"));
            assert!(on(&mut rt, row), "{row} at {width}");
            if width < 600.0 {
                crate::tests::press(&mut rt, Key::Enter, Mods::default());
                rt.update(|_, tx| tx.focus("files-back-to-preview", true));
                rt.frame(0.016);
                crate::tests::press(&mut rt, Key::Enter, Mods::default());
                rt.frame(0.016);
                assert!(on(&mut rt, row), "back at the file");
            }
        }
        // A name typed to find it opens the first match, and the field keeps the keyboard.
        let mut s = molly(&[&dir]);
        s.rail.set_width(900.0);
        s.refresh_files_index();
        s.files_filter = TextEdit::new("b.rs");
        let mut rt = window(s);
        rt.set_viewport((1500.0, 780.0), 1.0);
        rt.update(|_, tx| tx.focus("files-filter", true));
        rt.frame(0.016);
        crate::tests::press(&mut rt, Key::Enter, Mods::default());
        rt.frame(0.016);
        assert!(rt.state.rail_preview.is_some() && on(&mut rt, "files-filter"));
    }
}

#[test]
fn the_line_cursor_stays_on_its_line_when_the_open_file_changes() {
    let dir = scratch("cursor");
    let path = write(&dir.join("a.rs"), "one\ntwo\nthree\n");
    let mut s = molly(&[&dir]);
    s.open_rail_file(&path);
    let at = |line| Some(rune_kit::diff::DiffLine { file: 0, at: LineRef::new(Side::New, line) });
    s.files_diff.set_cursor(at(2));
    write(&dir.join("a.rs"), "zero\none\ntwo\nthree\n");
    tick(&mut s);
    assert_eq!(s.files_diff.cursor(), at(3));
    write(&dir.join("a.rs"), "zero\none\nTWO\nthree\n");
    tick(&mut s);
    assert_eq!(s.files_diff.cursor(), at(3), "its own line written anew");
}

#[test]
fn the_line_cursor_isnt_moved_to_another_part_of_a_long_file() {
    let dir = scratch("cursor-parts");
    let path = write(&dir.join("long.txt"), &(1..=7_000).map(|n| format!("line {n}\n")).collect::<String>());
    let at = |line| Some(rune_kit::diff::DiffLine { file: 0, at: LineRef::new(Side::New, line) });
    for (line, kept) in [(10, None), (2_990, at(2_990))] {
        let mut s = molly(&[&dir]);
        s.open_rail_file(&path);
        s.files_diff.set_cursor(at(line));
        s.show_file_part(false);
        assert_eq!(s.files_diff.cursor(), kept, "from line {line}");
    }
}
