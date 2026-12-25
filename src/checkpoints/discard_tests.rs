use super::*;
use crate::checkpoints::tests::{Repo, nest};

const PREFIX: &str = "refs/molly/checkpoints/local/discarded";

/// What Changes shows for the folder: against `base`, or the last commit.
fn shown(dir: &str, base: Option<&str>) -> Vec<FileDiff> {
    crate::rail_jobs::read_changes(dir, base, std::time::Instant::now() + crate::git_process::TIMEOUT).unwrap().1
}

/// A discard of the file at `path`, or of the change in it that has a line saying `line`.
fn pick(r: &Repo, base: Option<&str>, path: &str, line: Option<&str>) -> Discard {
    let files = shown(r.d(), base);
    let f = files
        .iter()
        .find(|f| f.path() == path)
        .unwrap_or_else(|| panic!("{path} in {:?}", files.iter().map(FileDiff::path).collect::<Vec<_>>()));
    let change = line.map(|said| {
        let (h, i) = f
            .hunks
            .iter()
            .enumerate()
            .find_map(|(h, hunk)| {
                Some((h, hunk.lines.iter().position(|l| l.kind != LineKind::Context && l.text == said)?))
            })
            .unwrap_or_else(|| panic!("no changed line {said}"));
        Change::of(f, h, i).unwrap()
    });
    let old_path = f.old_path.clone().filter(|_| f.status == FileStatus::Renamed);
    Discard { dir: r.d().into(), base: base.map(Into::into), path: path.into(), old_path, change }
}

fn numbered(change: &[(usize, &str)]) -> String {
    (1..=30)
        .map(|n| match change.iter().find(|(at, _)| *at == n) {
            Some((_, said)) => (*said).to_owned(),
            None => format!("line {n}\n"),
        })
        .collect()
}

#[test]
fn one_change_goes_and_comes_back_and_the_rest_stay() {
    let r = Repo::new("discard-one");
    r.write("a.txt", &numbered(&[]));
    r.run(&["add", "."]);
    r.run(&["commit", "-qm", "lines"]);
    // Two in one hunk, one far below.
    let edited = numbered(&[(5, "five\nand a half\n"), (8, ""), (25, "twenty-five\n")]);
    r.write("a.txt", &edited);
    let back = discard(&pick(&r, None, "a.txt", Some("five")), PREFIX).unwrap();
    assert_eq!(r.read("a.txt").unwrap(), numbered(&[(8, ""), (25, "twenty-five\n")]));
    let removed = discard(&pick(&r, None, "a.txt", Some("line 8")), PREFIX).unwrap();
    assert_eq!(r.read("a.txt").unwrap(), numbered(&[(25, "twenty-five\n")]));
    bring_back(&removed).unwrap();
    bring_back(&back).unwrap();
    assert_eq!(r.read("a.txt").unwrap(), edited);
}

#[test]
fn a_change_moved_by_another_discard_is_still_found() {
    let r = Repo::new("discard-queue");
    r.write("a.txt", &numbered(&[]));
    r.run(&["add", "."]);
    r.run(&["commit", "-qm", "lines"]);
    r.write("a.txt", &numbered(&[(2, "two\nand\nmore\n"), (20, "twenty\n")]));
    // Both picked from the same picture of the file.
    let (first, second) = (pick(&r, None, "a.txt", Some("two")), pick(&r, None, "a.txt", Some("twenty")));
    discard(&first, PREFIX).unwrap();
    discard(&second, PREFIX).unwrap();
    assert_eq!(r.read("a.txt").unwrap(), numbered(&[]));
}

#[test]
fn a_change_that_is_no_longer_there_is_left_alone() {
    let r = Repo::new("discard-stale");
    r.write("a.txt", &numbered(&[]));
    r.run(&["add", "."]);
    r.run(&["commit", "-qm", "lines"]);
    r.write("a.txt", &numbered(&[(5, "five\n")]));
    let old = pick(&r, None, "a.txt", Some("five"));
    let newer = numbered(&[(5, "FIVE\n")]);
    r.write("a.txt", &newer);
    assert!(discard(&old, PREFIX).unwrap_err().contains("changed since"));
    assert_eq!(r.read("a.txt").unwrap(), newer);
}

#[test]
fn bringing_back_keeps_what_was_written_since() {
    let r = Repo::new("discard-later-work");
    r.write("a.txt", &numbered(&[]));
    r.run(&["add", "."]);
    r.run(&["commit", "-qm", "lines"]);
    r.write("a.txt", &numbered(&[(5, "five\n")]));
    let back = discard(&pick(&r, None, "a.txt", Some("five")), PREFIX).unwrap();
    r.write("a.txt", &numbered(&[(20, "later\n")]));
    bring_back(&back).unwrap();
    assert_eq!(r.read("a.txt").unwrap(), numbered(&[(5, "five\n"), (20, "later\n")]));
    // In the same place, the later words win and nothing is written.
    r.write("a.txt", &numbered(&[(5, "five\n")]));
    let back = discard(&pick(&r, None, "a.txt", Some("five")), PREFIX).unwrap();
    let later = numbered(&[(5, "something else\n")]);
    r.write("a.txt", &later);
    assert!(bring_back(&back).is_err());
    assert_eq!(r.read("a.txt").unwrap(), later);
}

#[test]
fn whole_files_go_and_come_back_whatever_happened_to_them() {
    let r = Repo::new("discard-files");
    let long = numbered(&[]);
    r.write("moved from.txt", &long);
    r.write("gone.txt", "gone\n");
    r.write("sub/kept.txt", "kept\n");
    std::fs::write(Path::new(r.d()).join("picture.bin"), [0, 159, 146, 150]).unwrap();
    r.run(&["add", "."]);
    r.run(&["commit", "-qm", "files"]);
    std::fs::remove_file(Path::new(r.d()).join("gone.txt")).unwrap();
    r.run(&["mv", "moved from.txt", "moved “to”.txt"]);
    r.write("moved “to”.txt", &numbered(&[(3, "three\n")]));
    r.write("new/deep/file.txt", "new\n");
    std::fs::write(Path::new(r.d()).join("picture.bin"), [0, 1, 2]).unwrap();
    let count = shown(r.d(), None).len();
    assert_eq!(count, 4);

    let mut backs = Vec::new();
    for path in ["gone.txt", "moved “to”.txt", "new/deep/file.txt", "picture.bin"] {
        backs.push(discard(&pick(&r, None, path, None), PREFIX).unwrap());
    }
    assert!(shown(r.d(), None).is_empty());
    assert_eq!(r.run(&["status", "--porcelain"]), "", "nothing discarded is left staged");
    assert_eq!(r.read("moved from.txt").unwrap(), long);
    assert!(!Path::new(r.d()).join("new").exists(), "folders left empty go too");
    for back in backs.iter().rev() {
        bring_back(back).unwrap();
    }
    assert_eq!(r.read("new/deep/file.txt").unwrap(), "new\n");
    assert_eq!(std::fs::read(Path::new(r.d()).join("picture.bin")).unwrap(), [0, 1, 2]);
    assert!(r.read("gone.txt").is_none() && r.read("moved from.txt").is_none());
    assert_eq!(r.read("moved “to”.txt").unwrap(), numbered(&[(3, "three\n")]));
}

#[test]
fn one_change_in_a_moved_file_leaves_it_moved() {
    let r = Repo::new("discard-moved");
    r.write("from.txt", &numbered(&[]));
    r.run(&["add", "."]);
    r.run(&["commit", "-qm", "files"]);
    r.run(&["mv", "from.txt", "to.txt"]);
    r.write("to.txt", &numbered(&[(3, "three\n"), (20, "twenty\n")]));
    discard(&pick(&r, None, "to.txt", Some("three")), PREFIX).unwrap();
    assert_eq!(r.read("to.txt").unwrap(), numbered(&[(20, "twenty\n")]));
    assert!(r.read("from.txt").is_none());
}

#[test]
fn line_endings_and_a_missing_last_one_survive() {
    let r = Repo::new("discard-endings");
    r.write("crlf.txt", "one\r\ntwo\r\nthree\r\n");
    r.write("end.txt", "one\ntwo");
    std::fs::write(Path::new(r.d()).join("latin.txt"), b"caf\xe9\nmid\nend\n").unwrap();
    r.run(&["add", "."]);
    r.run(&["commit", "-qm", "files"]);
    r.write("crlf.txt", "one\r\nTWO\r\nthree\r\n");
    r.write("end.txt", "one\ntwo\nthree");
    std::fs::write(Path::new(r.d()).join("latin.txt"), b"caf\xe8\nmid\nend\n").unwrap();
    let latin = String::from_utf8_lossy(b"caf\xe8").into_owned();
    for (path, line) in [("crlf.txt", "TWO"), ("end.txt", "three"), ("latin.txt", latin.as_str())] {
        discard(&pick(&r, None, path, Some(line)), PREFIX).unwrap();
    }
    assert_eq!(r.read("crlf.txt").unwrap(), "one\r\ntwo\r\nthree\r\n");
    assert_eq!(r.read("end.txt").unwrap(), "one\ntwo");
    assert_eq!(std::fs::read(Path::new(r.d()).join("latin.txt")).unwrap(), b"caf\xe9\nmid\nend\n");
}

#[test]
fn a_windows_checkout_keeps_its_line_endings() {
    let r = Repo::new("discard-autocrlf");
    r.run(&["config", "core.autocrlf", "true"]);
    r.write("a.txt", "one\r\ntwo\r\nthree\r\n");
    r.run(&["add", "."]);
    r.run(&["commit", "-qm", "files"]);
    r.write("a.txt", "one\r\nTWO\r\nthree\r\nfour\r\n");
    discard(&pick(&r, None, "a.txt", Some("TWO")), PREFIX).unwrap();
    assert_eq!(r.read("a.txt").unwrap(), "one\r\ntwo\r\nthree\r\nfour\r\n");
}

#[test]
fn since_the_last_message_earlier_work_stays() {
    let r = Repo::new("discard-turn");
    r.write("a.txt", &numbered(&[]));
    r.run(&["add", "."]);
    r.run(&["commit", "-qm", "lines"]);
    r.write("a.txt", &numbered(&[(3, "mine\n")]));
    r.write("notes.txt", "mine\n");
    let commit = snapshot(r.d(), "refs/molly/checkpoints/local/7", &Allow::default()).unwrap();
    r.write("a.txt", &numbered(&[(3, "mine\n"), (20, "the agent's\n")]));
    r.write("notes.txt", "mine\nthe agent's\n");
    discard(&pick(&r, Some(&commit), "a.txt", Some("the agent's")), PREFIX).unwrap();
    discard(&pick(&r, Some(&commit), "notes.txt", None), PREFIX).unwrap();
    assert_eq!(r.read("a.txt").unwrap(), numbered(&[(3, "mine\n")]));
    assert_eq!(r.read("notes.txt").unwrap(), "mine\n");
}

#[test]
fn a_folder_inside_a_repository_discards_the_right_file() {
    let r = Repo::new("discard-subfolder");
    r.write("app/a.txt", "one\n");
    r.write("a.txt", "outside\n");
    r.run(&["add", "."]);
    r.run(&["commit", "-qm", "files"]);
    r.write("app/a.txt", "two\n");
    r.write("app/new.txt", "new\n");
    r.write("new.txt", "outside\n");
    let dir = Path::new(r.d()).join("app").to_string_lossy().into_owned();
    let paths: Vec<String> = shown(&dir, None).iter().map(|f| f.path().to_owned()).collect();
    // The whole repository's, as a commit's are, and the two with one name aren't mixed up.
    assert_eq!(paths, ["app/a.txt", "app/new.txt", "new.txt"]);
    for path in paths.into_iter().take(2) {
        discard(&Discard { dir: dir.clone(), base: None, path, old_path: None, change: None }, PREFIX).unwrap();
    }
    assert_eq!(r.read("app/a.txt").unwrap(), "one\n");
    assert!(r.read("app/new.txt").is_none());
    assert_eq!(r.read("new.txt").unwrap(), "outside\n");
}

#[test]
fn what_was_staged_comes_back_staged() {
    let r = Repo::new("discard-staged");
    r.write("a.txt", "one\n");
    r.run(&["add", "."]);
    r.run(&["commit", "-qm", "files"]);
    r.write("a.txt", "staged\n");
    r.run(&["add", "a.txt"]);
    r.write("a.txt", "later\n");
    let back = discard(&pick(&r, None, "a.txt", None), PREFIX).unwrap();
    assert_eq!(r.read("a.txt").unwrap(), "one\n");
    assert_eq!(r.run(&["status", "--porcelain"]), "");
    bring_back(&back).unwrap();
    assert_eq!((r.read("a.txt").unwrap(), r.run(&["show", ":a.txt"])), ("later\n".into(), "staged\n".into()));
}

#[test]
fn old_copies_are_dropped() {
    let r = Repo::new("discard-prune");
    let head = r.run(&["rev-parse", "HEAD"]);
    for n in 0..KEPT + 5 {
        r.run(&["update-ref", &format!("{PREFIX}/{n}"), head.trim()]);
    }
    prune(r.d(), PREFIX);
    assert_eq!(r.run(&["for-each-ref", PREFIX]).lines().count(), KEPT);
}

#[test]
fn a_few_lines_between_changes_are_shown_and_each_change_still_goes_alone() {
    let r = Repo::new("discard-close");
    r.write("a.txt", &numbered(&[]));
    r.run(&["add", "."]);
    r.run(&["commit", "-qm", "lines"]);
    r.write("a.txt", &numbered(&[(3, "three\n"), (13, "thirteen\n"), (24, "far\n")]));
    let mut s = crate::tests::hermetic();
    s.projects.push(crate::state::Project { id: 1, name: "fixture".into(), path: r.d().to_owned() });
    s.active_project = Some(1);
    s.rail.toggle();
    s.rail_tab = crate::state::RailTab::Changes;
    s.refresh_rail_diff();
    let hunks = &s.rail_diffs.files()[0].hunks;
    assert_eq!(hunks.len(), 2, "3 lines left out are shown, 4 aren't");
    let at = hunks[0].lines.iter().position(|l| l.text == "thirteen").unwrap();
    s.discard_change(0, Some((0, at)));
    assert_eq!(r.read("a.txt").unwrap(), numbered(&[(3, "three\n"), (24, "far\n")]));
}

#[test]
fn discard_and_undo_in_the_app() {
    let r = Repo::new("discard-app");
    r.write("a.txt", &numbered(&[]));
    r.run(&["add", "."]);
    r.run(&["commit", "-qm", "lines"]);
    let edited = numbered(&[(5, "five\n"), (20, "twenty\n")]);
    r.write("a.txt", &edited);
    r.write("new.txt", "new\n");
    let mut s = crate::tests::hermetic();
    s.projects.push(crate::state::Project { id: 1, name: "fixture".into(), path: r.d().to_owned() });
    s.active_project = Some(1);
    s.rail.toggle();
    s.rail_tab = crate::state::RailTab::Changes;
    s.refresh_rail_diff();
    assert_eq!(s.rail_diffs.files().len(), 2);
    assert!(s.has_parts(0) && !s.has_parts(1));
    s.discard_change(1, None);
    let at = s.rail_diffs.files()[0].hunks[0].lines.iter().position(|l| l.text == "five").unwrap();
    s.discard_change(0, Some((0, at)));
    assert_eq!(r.read("a.txt").unwrap(), numbered(&[(20, "twenty\n")]));
    assert!(r.read("new.txt").is_none());
    // Its Undo is in the head of Changes, not in a toast over the code.
    assert_eq!((s.discard_to_undo(), s.said.as_deref()), (Some("a.txt"), Some("Discarded a change in a.txt")));
    assert!(s.toast.is_none());
    assert_eq!(s.rail_diffs.files().len(), 1);
    assert!(s.undo_last());
    assert_eq!(s.discard_to_undo(), Some("new.txt"), "the discard before it is next");
    assert!(s.undo_last());
    assert_eq!(s.discard_to_undo(), None);
    assert_eq!((r.read("a.txt").unwrap(), r.read("new.txt").unwrap()), (edited, "new\n".to_owned()));
    assert_eq!(s.rail_diffs.files().len(), 2);
    // Away from Changes a toast has the Undo, and the head doesn't keep offering an old one.
    s.discard_change(1, None);
    s.rail.toggle();
    s.sync_auto_refresh(1.0);
    assert_eq!(s.discard_to_undo(), None);
    assert!(s.undo_last());
    s.discard_change(1, None);
    assert!(s.toast.as_ref().is_some_and(|t| t.undo) && s.discard_to_undo().is_none());
    assert!(s.undo_last());
    s.rail.toggle();
    // Nothing is written under an agent at work.
    s.checkpoints.restoring = Some(r.d().to_owned());
    s.discard_change(0, None);
    assert!(s.toast.as_ref().unwrap().message.starts_with("Wait for the agent"));
}

/// Changes for the repository, with the keyboard on it.
fn by_keys(r: &Repo) -> rune::Runtime<Molly> {
    let mut s = crate::tests::hermetic();
    s.projects.push(crate::state::Project { id: 1, name: "fixture".into(), path: r.d().to_owned() });
    s.active_project = Some(1);
    s.rail.toggle();
    s.rail_tab = crate::state::RailTab::Changes;
    s.refresh_rail_diff();
    let mut rt = rune::Runtime::new(s, crate::shell::view, (1240.0, 780.0), rune::Env::new(false, 1.0));
    rt.on_key = Some(crate::shell::on_key);
    rt.set_system_reduced_motion(true);
    rt.frame(0.1);
    rt.update(|_, tx| tx.focus("changes-diff", true));
    rt.frame(0.1);
    rt
}

#[test]
fn backspace_discards_the_part_with_the_line_cursor_and_keeps_the_place() {
    use rune_kit::diff::{DiffLine, LineRef, Side};
    let r = Repo::new("discard-keys");
    r.write("a.txt", &numbered(&[]));
    r.run(&["add", "."]);
    r.run(&["commit", "-qm", "lines"]);
    r.write("a.txt", &numbered(&[(5, "five\n"), (20, "twenty\n")]));
    let mut rt = by_keys(&r);
    let on = |line| Some(DiffLine { file: 0, at: LineRef::new(Side::New, line) });
    rt.update(move |s, _| s.rail_diffs.set_cursor(on(20)));
    rt.frame(0.1);
    // Once more right after is the rest of the same press, and on an unchanged line it's nothing.
    for wait in [0.1, 1.0] {
        crate::tests::press(&mut rt, rune::Key::Backspace, rune::Mods::default());
        rt.frame(wait);
        assert_eq!(r.read("a.txt").unwrap(), numbered(&[(5, "five\n")]));
        rt.update(|_, tx| assert_eq!(tx.focused(), Some("changes-diff")));
        assert!(rt.state.rail_diffs.cursor().is_some(), "arrows go on from here");
    }
}

/// The cursor went on to another change by itself, and Backspace again discarded that one.
#[test]
fn backspace_again_never_discards_a_change_nobody_chose() {
    use rune_kit::diff::{DiffLine, LineRef, Side};
    let r = Repo::new("discard-again");
    let block = "alpha\nbeta\ngamma\n";
    for file in ["a.txt", "b.txt", "c.txt", "d.txt"] {
        r.write(file, &numbered(&[]));
    }
    r.run(&["add", "."]);
    r.run(&["commit", "-qm", "lines"]);
    // One change, then a file that starts with one; two the same; and nothing but changes left.
    r.write("a.txt", &numbered(&[(5, "five\n")]));
    r.write("b.txt", &numbered(&[(1, "one\n")]));
    r.write("c.txt", &numbered(&[(5, &format!("line 5\n{block}")), (20, &format!("line 20\n{block}"))]));
    r.write("d.txt", &numbered(&[(8, "same\n"), (10, "same\n")]));
    for (file, line) in [("a.txt", 5), ("c.txt", 7), ("d.txt", 8)] {
        for gone in ["a.txt", "b.txt", "c.txt", "d.txt"] {
            assert!(r.read(gone).is_some());
        }
        let mut rt = by_keys(&r);
        let at = rt.state.rail_diffs.file_index(file).unwrap();
        rt.update(move |s, _| {
            s.rail_diffs.set_cursor(Some(DiffLine { file: at, at: LineRef::new(Side::New, line) }));
        });
        rt.frame(0.1);
        let was = r.read(file).unwrap();
        crate::tests::press(&mut rt, rune::Key::Backspace, rune::Mods::default());
        rt.frame(1.0);
        let once = ["a.txt", "b.txt", "c.txt", "d.txt"].map(|f| r.read(f));
        assert_ne!(r.read(file).unwrap(), was, "{file}: what was chosen goes");
        crate::tests::press(&mut rt, rune::Key::Backspace, rune::Mods::default());
        rt.frame(1.0);
        assert_eq!(["a.txt", "b.txt", "c.txt", "d.txt"].map(|f| r.read(f)), once, "{file}: and nothing else");
    }
}

#[test]
fn folded_lines_opened_with_the_keyboard_are_gone_to_once_read() {
    let r = Repo::new("fold-keys");
    r.write("a.txt", &numbered(&[]));
    r.run(&["add", "."]);
    r.run(&["commit", "-qm", "lines"]);
    r.write("a.txt", &numbered(&[(5, "five\n"), (25, "twenty-five\n")]));
    let mut rt = by_keys(&r);
    for _ in 0..20 {
        crate::tests::press(&mut rt, rune::Key::Tab, rune::Mods::default());
        if rt.elements().iter().any(|e| e.focused && e.path.contains(".g1/")) {
            break;
        }
    }
    crate::tests::press(&mut rt, rune::Key::Enter, rune::Mods::default());
    rt.frame(0.1);
    rt.update(|_, tx| assert_eq!(tx.focused(), Some("changes-diff")));
    let hunk = &rt.state.rail_diffs.files()[0].hunks[0];
    assert_eq!(rt.state.rail_diffs.cursor().unwrap().at.line, hunk.new_start + hunk.new_count);
}

#[test]
fn a_double_click_discards_one_file() {
    let r = Repo::new("discard-twice");
    r.write("a.txt", "a\n");
    r.write("b.txt", "b\n");
    let mut s = crate::tests::hermetic();
    s.projects.push(crate::state::Project { id: 1, name: "fixture".into(), path: r.d().to_owned() });
    s.active_project = Some(1);
    s.rail.toggle();
    s.rail_tab = crate::state::RailTab::Changes;
    s.refresh_rail_diff();
    s.press_discard(0, None, 10.0);
    assert_eq!(s.rail_diffs.files().len(), 1, "the next file is where the first one was");
    s.press_discard(0, None, 10.2);
    s.press_discard(0, None, 10.6);
    assert_eq!((r.read("a.txt"), r.read("b.txt")), (None, Some("b\n".to_owned())));
    // A press on its own goes through.
    s.press_discard(0, None, 11.1);
    assert!(r.read("b.txt").is_none());
}

#[test]
#[cfg(unix)]
fn a_link_goes_and_comes_back_without_what_it_leads_to() {
    use std::os::unix::fs::{PermissionsExt, symlink};
    let r = Repo::new("discard-links");
    let at = |path: &str| Path::new(r.d()).join(path);
    let leads =
        |path: &str| std::fs::read_link(at(path)).map(|to| to.to_string_lossy().into_owned()).unwrap_or_default();
    let runs = |path: &str| std::fs::metadata(at(path)).unwrap().permissions().mode() & 0o111 != 0;
    r.write("real/a.txt", "a\n");
    r.write("b.txt", "b\n");
    r.write("run.sh", "echo\n");
    symlink("b.txt", at("old")).unwrap();
    r.run(&["add", "."]);
    r.run(&["commit", "-qm", "files"]);
    symlink("real", at("folder")).unwrap();
    symlink("nowhere", at("broken")).unwrap();
    std::fs::remove_file(at("old")).unwrap();
    symlink("real/a.txt", at("old")).unwrap();
    // A file that became a link, and one that can now be run.
    std::fs::remove_file(at("b.txt")).unwrap();
    symlink("run.sh", at("b.txt")).unwrap();
    std::fs::set_permissions(at("run.sh"), std::fs::Permissions::from_mode(0o755)).unwrap();

    let mut backs = Vec::new();
    for path in ["folder", "broken", "old", "b.txt", "run.sh"] {
        backs.push(
            discard(
                &Discard { dir: r.d().into(), base: None, path: path.into(), old_path: None, change: None },
                PREFIX,
            )
            .unwrap_or_else(|e| panic!("{path}: {e}")),
        );
    }
    assert_eq!(r.run(&["status", "--porcelain"]), "");
    assert_eq!(
        (r.read("real/a.txt").as_deref(), r.read("b.txt").as_deref(), r.read("run.sh").as_deref()),
        (Some("a\n"), Some("b\n"), Some("echo\n"))
    );
    assert!(leads("old") == "b.txt" && leads("b.txt").is_empty() && !runs("run.sh"));
    for back in backs.iter().rev() {
        bring_back(back).unwrap();
    }
    assert_eq!(["folder", "broken", "old", "b.txt"].map(leads), ["real", "nowhere", "real/a.txt", "run.sh"]);
    assert!(runs("run.sh"));
    assert_eq!(r.read("real/a.txt").as_deref(), Some("a\n"));
}

#[test]
fn a_repository_inside_the_folder_is_never_taken_away() {
    let r = Repo::new("discard-nested");
    r.write("a.txt", "a\n");
    r.run(&["add", "."]);
    r.run(&["commit", "-qm", "files"]);
    r.write("with/a.txt", "work\n");
    r.write("empty/a.txt", "work\n");
    let inside =
        |dir: &str, args: &[&str]| r.run(&[&["-C", dir, "-c", "user.name=t", "-c", "user.email=t@t"], args].concat());
    for dir in ["with", "empty"] {
        inside(dir, &["init", "-q"]);
    }
    inside("with", &["add", "."]);
    inside("with", &["commit", "-qm", "inside"]);
    r.write("with/later.txt", "not committed\n");
    let refused = |listed: &[&str], paths: [&str; 2]| {
        assert_eq!(shown(r.d(), None).iter().map(|f| f.path().to_owned()).collect::<Vec<_>>(), listed);
        for path in paths {
            let done = discard(
                &Discard { dir: r.d().into(), base: None, path: path.into(), old_path: None, change: None },
                PREFIX,
            );
            assert!(done.unwrap_err().contains("is a repository of its own"));
        }
    };
    refused(&[], ["empty/", "with/"]);
    // The same once Git tracks it here, as a submodule is, and it has moved on since.
    r.run(&["add", "with"]);
    r.run(&["commit", "-qm", "track it"]);
    inside("with", &["commit", "-qam", "later", "--allow-empty"]);
    r.write("with/a.txt", "work\n");
    refused(&["with"], ["with", "empty/"]);
    assert_eq!(r.read("with/later.txt").as_deref(), Some("not committed\n"));
    assert_eq!((r.read("with/a.txt").as_deref(), r.read("empty/a.txt").as_deref()), (Some("work\n"), Some("work\n")));
    assert!(r.read("with/.git/HEAD").is_some() && r.read("empty/.git/HEAD").is_some());
}

/// The outer repository has no say over a file it doesn't track there.
#[test]
fn a_file_in_a_repository_of_its_own_is_neither_discarded_nor_brought_back() {
    let r = Repo::new("discard-in-nested");
    r.write("site/a.txt", &numbered(&[]));
    let start = snapshot(r.d(), PREFIX, &Allow::default()).unwrap();
    let work = numbered(&[(5, "five\n")]);
    r.write("site/a.txt", &work);
    let at = |line| pick(&r, Some(&start), "site/a.txt", line);
    let (whole, change) = (at(None), at(Some("five")));
    let back = discard(&whole, PREFIX).unwrap();
    nest(&r, "site", true);
    // As the discard left it, and changed elsewhere since.
    for now in [numbered(&[]), numbered(&[(25, "twenty-five\n")])] {
        r.write("site/a.txt", &now);
        assert!(bring_back(&back).is_err());
        assert_eq!(r.read("site/a.txt").unwrap(), now);
    }
    r.write("site/a.txt", &work);
    for d in [&whole, &change] {
        assert_eq!(discard(d, PREFIX).unwrap_err(), "site is a repository of its own. Discard its changes there.");
        assert_eq!(r.read("site/a.txt").unwrap(), work);
    }
}

/// As in a vendored folder that kept its `.git`: the person picked a file that the outer
/// repository has.
#[test]
fn a_tracked_file_in_a_repository_of_its_own_is_discarded_and_brought_back() {
    let r = Repo::new("discard-tracked-nested");
    for file in ["site/a.txt", "site/gone.txt"] {
        r.write(file, &numbered(&[]));
    }
    r.run(&["add", "."]);
    r.run(&["commit", "-qm", "files"]);
    r.write("site/added.txt", "added\n");
    r.run(&["add", "site/added.txt"]);
    nest(&r, "site", true);
    let work = numbered(&[(5, "five\n")]);
    r.write("site/a.txt", &work);
    std::fs::remove_file(r.0.join("site/gone.txt")).unwrap();
    for (path, line, there, left) in [
        ("site/a.txt", None, Some(work.clone()), Some(numbered(&[]))),
        ("site/a.txt", Some("five"), Some(work.clone()), Some(numbered(&[]))),
        ("site/gone.txt", None, None, Some(numbered(&[]))),
        // Only staged: once it's discarded, nothing else says that it was tracked.
        ("site/added.txt", None, Some("added\n".to_owned()), None),
    ] {
        let back = discard(&pick(&r, None, path, line), PREFIX).unwrap();
        assert_eq!(r.read(path), left, "{path} {line:?}");
        bring_back(&back).unwrap();
        assert_eq!(r.read(path), there, "{path} {line:?}");
    }
    // Changed elsewhere since.
    let back = discard(&pick(&r, None, "site/a.txt", None), PREFIX).unwrap();
    r.write("site/a.txt", &numbered(&[(25, "twenty-five\n")]));
    bring_back(&back).unwrap();
    assert_eq!(r.read("site/a.txt").unwrap(), numbered(&[(5, "five\n"), (25, "twenty-five\n")]));
    assert!(r.read("site/.git/HEAD").is_some());
}

/// Its `.git` comes after everything was read, right before the files are written.
#[cfg(unix)]
#[test]
fn a_folder_that_becomes_a_repository_in_the_last_moment_is_left_alone() {
    let r = Repo::new("discard-late-nested");
    r.write("site/a.txt", "a\n");
    let start = snapshot(r.d(), PREFIX, &Allow::default()).unwrap();
    r.write("site/a.txt", "work\n");
    let at = |line| pick(&r, Some(&start), "site/a.txt", line);
    let (whole, change) = (at(None), at(Some("work")));
    let stays = |step: &str, said: &str, f: &dyn Fn() -> bool| {
        assert!(written_before(&r, "site/.git", "gitdir: elsewhere", step, f), "it says nothing");
        assert_eq!(r.read("site/a.txt").as_deref(), Some(said));
        std::fs::remove_file(r.0.join("site/.git")).unwrap();
    };
    let failed = |done: Result<Option<Restored>, String>| done.map_or(true, |r| r.unwrap().error.is_some());
    stays("read-tree", "work\n", &|| failed(restore(r.d(), PREFIX, &start)));
    stays("read-tree", "work\n", &|| discard(&whole, PREFIX).is_err());
    stays("update-ref", "work\n", &|| discard(&change, PREFIX).is_err());
    let back = restore(r.d(), PREFIX, &start).unwrap().unwrap();
    stays("read-tree", "a\n", &|| !matches!(undo(r.d(), PREFIX, &back.before, &back.expect, &back.paths), Ok(None)));
    r.write("site/a.txt", "work\n");
    let back = discard(&whole, PREFIX).unwrap();
    stays("read-tree", "a\n", &|| bring_back(&back).is_err());
}

/// A `git` that writes `path` just before the copy of it is kept, as an editor or an agent might.
#[cfg(unix)]
fn while_written<R>(r: &Repo, path: &str, f: impl FnOnce() -> R) -> R {
    written_before(r, path, "just now", "update-ref", f)
}

/// A `git` that writes `said` to `path` just before it's asked to `step`.
#[cfg(unix)]
fn written_before<R>(r: &Repo, path: &str, said: &str, step: &str, f: impl FnOnce() -> R) -> R {
    use std::os::unix::fs::PermissionsExt;
    let tools = Repo::empty("discard-tools");
    let paths = std::env::var("PATH").unwrap();
    tools.write(
        "git",
        &format!(
            "#!/bin/sh\n[ \"$1\" != {step} ] || printf '{said}\\n' > '{}/{path}'\nPATH='{paths}' exec git \"$@\"\n",
            r.d()
        ),
    );
    std::fs::set_permissions(Path::new(tools.d()).join("git"), std::fs::Permissions::from_mode(0o755)).unwrap();
    crate::agent::with_test_paths(Some(tools.d()), &paths, f)
}

/// Git crashes when a file gets shorter while it's read.
#[cfg(unix)]
#[test]
fn a_copy_is_made_even_when_git_crashes_at_first() {
    use std::os::unix::fs::PermissionsExt;
    let (r, tools) = (Repo::new("discard-crash"), Repo::empty("discard-crash-tools"));
    r.write("kept.txt", "mine\n");
    let paths = std::env::var("PATH").unwrap();
    tools.write("git", &format!("#!/bin/sh\n[ \"$1\" != add ] || [ -e '{0}/once' ] || {{ : > '{0}/once'; : > \"$GIT_INDEX_FILE.lock\"; kill -BUS $$; }}\nPATH='{paths}' exec git \"$@\"\n", tools.d()));
    std::fs::set_permissions(Path::new(tools.d()).join("git"), std::fs::Permissions::from_mode(0o755)).unwrap();
    let start =
        crate::agent::with_test_paths(Some(tools.d()), &paths, || snapshot(r.d(), PREFIX, &Allow::default())).unwrap();
    assert!(tools.read("once").is_some());
    r.write("kept.txt", "later\n");
    restore(r.d(), PREFIX, &start).unwrap();
    assert_eq!(r.read("kept.txt").unwrap(), "mine\n");
}

#[cfg(unix)]
#[test]
fn what_is_written_meanwhile_is_never_taken_away() {
    let r = Repo::new("discard-meanwhile");
    r.write("kept.txt", "mine\n");
    let whole = pick(&r, None, "kept.txt", None);
    let change = pick(&r, None, "kept.txt", Some("mine"));
    for d in [&whole, &change] {
        r.write("kept.txt", "mine\n");
        assert!(
            while_written(&r, "kept.txt", || discard(d, PREFIX)).unwrap_err().contains("changed since it was shown")
        );
        assert_eq!(r.read("kept.txt").unwrap(), "just now\n");
    }
    // Even in the last moment, when Git itself finds that the change is no longer there.
    r.write("kept.txt", "mine\n");
    assert!(written_before(&r, "kept.txt", "just now", "apply", || discard(&change, PREFIX)).is_err());
    assert_eq!(r.read("kept.txt").unwrap(), "just now\n");
    // Going back to a message, and undoing that, are as careful.
    r.write("kept.txt", "first\n");
    let start = snapshot(r.d(), PREFIX, &Allow::default()).unwrap();
    r.write("kept.txt", "later\n");
    assert!(while_written(&r, "kept.txt", || restore(r.d(), PREFIX, &start)).is_err());
    assert_eq!(r.read("kept.txt").unwrap(), "just now\n");
    r.write("kept.txt", "later\n");
    let back = restore(r.d(), PREFIX, &start).unwrap().unwrap();
    assert!(while_written(&r, "kept.txt", || undo(r.d(), PREFIX, &back.before, &back.expect, &back.paths)).is_err());
    assert_eq!(r.read("kept.txt").unwrap(), "just now\n");
}

#[test]
fn a_file_in_the_place_of_a_folder_is_discarded_first() {
    let r = Repo::new("discard-place");
    r.write("was/a.txt", "a\n");
    r.run(&["add", "."]);
    r.run(&["commit", "-qm", "files"]);
    std::fs::remove_dir_all(Path::new(r.d()).join("was")).unwrap();
    r.write("was", "a file\n");
    let gone = pick(&r, None, "was/a.txt", None);
    assert_eq!(discard(&gone, PREFIX).unwrap_err(), "was is in its place now. Discard that first.");
    assert_eq!(r.read("was").unwrap(), "a file\n");
    discard(&pick(&r, None, "was", None), PREFIX).unwrap();
    discard(&gone, PREFIX).unwrap();
    assert_eq!(r.read("was/a.txt").unwrap(), "a\n");
}
