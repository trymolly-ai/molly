//! A restore, or its Undo, that Molly was closed under: some files are back and some aren't,
//! and nothing on screen says so. What it was doing is saved before it starts, and the next
//! launch finishes it.

use super::*;

/// A restore or Undo that is rewriting files.
#[derive(Clone, Debug, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct Underway {
    pub(super) thread: usize,
    pub(super) dir: String,
    /// The checkpoint the files are to match. Empty for an Undo, which has it in `undo`: an older
    /// Molly would write over newer work, and stops when it finds no checkpoint here.
    pub(super) to: String,
    /// The only files an Undo is about, from the repository's root. A restore is about every file
    /// that differs.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub(super) paths: Vec<String>,
    /// What an Undo goes by. An older Molly didn't save it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    undo: Option<Undoing>,
    pub(super) step: Step,
}

#[derive(Clone, Debug, Default, PartialEq, serde::Serialize, serde::Deserialize)]
struct Undoing {
    /// The files from before the restore, which are to come back.
    before: String,
    /// The files as the restore left them. One that isn't like that anymore stays.
    expect: String,
}

impl Underway {
    pub(super) fn restore(thread: usize, dir: String, to: String, prompt: String) -> Underway {
        Underway { thread, dir, to, paths: Vec::new(), undo: None, step: Step::Restore(prompt) }
    }

    pub(super) fn undo(u: &Undo) -> Underway {
        Underway {
            thread: u.thread,
            dir: u.dir.clone(),
            to: String::new(),
            paths: u.paths.clone(),
            undo: Some(Undoing { before: u.before.clone(), expect: u.expect.clone() }),
            step: Step::Undo(u.notice.clone()),
        }
    }

    /// Whether the folder is there with its repository. Either may be away for now.
    fn is_there(&self) -> bool {
        let dir = Path::new(&self.dir);
        dir.is_dir() && (std::env::var_os("GIT_DIR").is_some() || dir.ancestors().any(|dir| dir.join(".git").exists()))
    }

    /// Whether Git may start there, too.
    fn may_run(&self) -> bool {
        self.is_there() && crate::trust::lets_git_run(crate::agent::git_command().current_dir(&self.dir))
    }

    /// The Undo again, for what it still has to leave.
    fn to_undo(&self, notice: &Option<String>) -> Undo {
        let Undoing { before, expect } = self.undo.clone().unwrap_or_default();
        let (dir, paths) = (self.dir.clone(), self.paths.clone());
        Undo { thread: self.thread, dir, before, expect, paths, message: String::new(), notice: notice.clone() }
    }
}

#[derive(Clone, Debug, PartialEq, serde::Serialize, serde::Deserialize)]
pub(super) enum Step {
    /// The message it restores to, quoted.
    Restore(String),
    /// The notice the restore left in the chat.
    Undo(Option<String>),
}

/// Holds the folder as it was, from before the first file is written until the last one is. The
/// folder's checkpoints are under `prefix`, so this is beside them.
pub(super) fn mark(prefix: &str) -> String {
    format!("{prefix}-restoring")
}

/// The folder as it was when the restore or Undo began to write, if it did.
fn begun(dir: &str, prefix: &str) -> Option<String> {
    let mark = format!("{}^{{commit}}", mark(prefix));
    git(dir, &["rev-parse", "-q", "--verify", &mark]).ok().map(|c| c.trim().to_owned())
}

/// Goes on with an Undo from where it was cut off. `None` when it hadn't begun.
fn go_on_undoing(work: &Underway, prefix: &str) -> Result<Option<Undone>, String> {
    if begun(&work.dir, prefix).is_none() {
        exists(&work.dir, work.undo.as_ref().map_or(&work.to, |undo| &undo.before))?;
        return Ok(None);
    }
    if let Some(Undoing { before, expect }) = &work.undo {
        return put_back(&work.dir, prefix, before, Some(expect), &work.paths, true).map(Some);
    }
    // An older Molly's: nothing tells what the restore left, so what isn't back stays, for good.
    let mut done = put_back(&work.dir, prefix, &work.to, None, &work.paths, true)?;
    if std::mem::take(&mut done.left).said.is_some() {
        done.error.get_or_insert_with(|| SOME_LEFT.to_owned());
    }
    Ok(Some(done))
}

/// Goes on with a restore from where it was cut off: files still as they were get their turn. One
/// that's neither as it was nor half written has been changed by someone since, and stays. `None`
/// when it hadn't begun.
fn go_on(work: &Underway, prefix: &str) -> Result<Option<Restored>, String> {
    let dir = work.dir.as_str();
    // Another repository in its place has neither.
    exists(dir, &work.to)?;
    let Some(before) = begun(dir, prefix) else { return Ok(None) };
    let (mut wanted, mut nested) = compare(dir, &before, &work.to)?;
    let top = toplevel(dir)?;
    let unseen = set_aside(&top, &mut wanted, &mut nested);
    let every: Vec<String> = wanted.iter().map(|(_, p)| p.clone()).collect();
    let now = write_tree(dir, &every, &Allow::default())?;
    let paths_of =
        |to: &str| changed(dir, &now, to).map(|c| c.into_iter().map(|(_, p)| p).collect::<HashSet<String>>());
    let (moved, short) = (paths_of(&before)?, paths_of(&work.to)?);
    // Undo is for what is or was put back, not for what someone wrote since.
    wanted.retain(|(_, p)| !moved.contains(p) || !short.contains(p) || half_written(&top, &work.to, p));
    let paths = wanted.iter().map(|(_, p)| p.clone()).collect();
    wanted.retain(|(_, p)| short.contains(p));
    let nested = left_alone(&top, &nested);
    let mut done = finish(dir, &before, &work.to, &wanted, paths, nested)?;
    if unseen {
        done.error.get_or_insert_with(|| SOME_LEFT.to_owned());
    }
    Ok(Some(done))
}

/// Whether the file holds only the beginning of what `commit` has for it. Git takes the old one
/// away first, so it can be missing too.
fn half_written(top: &Path, commit: &str, path: &str) -> bool {
    let here = match std::fs::read(top.join(path)) {
        Ok(here) => here,
        Err(e) => return e.kind() == io::ErrorKind::NotFound,
    };
    let whole = crate::git_process::run(crate::agent::git_command().arg("-C").arg(top).args([
        "cat-file",
        "--filters",
        &format!("{commit}:{path}"),
    ]));
    whole.is_ok_and(|out| out.status.success() && out.stdout.starts_with(&here))
}

impl Molly {
    /// Saves what is about to happen to the files, and returns what tells when it's on disk.
    pub(super) fn restore_begins(&mut self, work: Underway) -> std::sync::mpsc::Receiver<bool> {
        // Newer work in the same files is what counts, once it can run.
        let waits = |old: &Underway| !overlaps(&old.dir, &work.dir) || !old.may_run();
        self.checkpoints.unfinished.extend(self.checkpoints.underway.take());
        self.checkpoints.unfinished.retain(waits);
        self.checkpoints.restoring = Some(work.dir.clone());
        self.checkpoints.underway = Some(work);
        self.persist_turn_intent()
    }

    /// Whether something from an earlier launch still waits in `dir`. Only the paths are compared, so a
    /// message somewhere else never waits for a drive.
    pub(super) fn unfinished_in(&self, dir: &str) -> bool {
        let c = &self.checkpoints;
        let dir = Path::new(dir);
        c.unfinished.iter().chain(&c.underway).any(|w| dir.starts_with(&w.dir) || Path::new(&w.dir).starts_with(dir))
    }

    /// Why files that wait for a yes can't be put back right after it, which lets Git into the folders
    /// `may` tells: an agent works there, or in a folder around it.
    pub(crate) fn unfinished_blocked(&self, may: impl Fn(&Path) -> bool) -> Option<&'static str> {
        let c = &self.checkpoints;
        let next = |w: &&Underway| w.is_there() && !w.may_run() && may(Path::new(&w.dir));
        let mut next = c.unfinished.iter().chain(&c.underway).filter(next);
        next.any(|w| self.agents_in(&w.dir)).then_some(ANOTHER_CHAT)
    }

    /// Whether files in `dir` are being put back, or are next.
    pub(super) fn files_come_back(&self, dir: &str) -> bool {
        let c = &self.checkpoints;
        let next = c.unfinished.iter().chain(&c.underway).map(|work| work.dir.as_str());
        c.restoring.as_deref().is_some_and(|now| std::iter::once(now).chain(next).any(|d| overlaps(d, dir)))
    }

    /// Finishes what the last run of Molly was closed under: as it starts, or once it can.
    pub(crate) fn finish_restore(&mut self) {
        // Another Molly has these chats open, and may be at it right now.
        if self.store.as_ref().is_some_and(crate::store::Store::write_protected) {
            return;
        }
        if self.checkpoints.restoring.is_some() || self.checkpoints.no_git {
            return;
        }
        let mut all = std::mem::take(&mut self.checkpoints.unfinished);
        all.extend(self.checkpoints.underway.take());
        // On a drive that isn't there, it waits for a launch that finds it, and without a yes for one.
        // It never writes where an agent works.
        let ready = |w: &Underway| w.may_run() && !self.folder_busy(&w.dir);
        let next = all.iter().position(ready);
        self.checkpoints.underway = next.map(|at| all.remove(at)).or_else(|| all.pop());
        self.checkpoints.unfinished = all;
        let Some(work) = self.checkpoints.underway.clone().filter(|_| next.is_some()) else { return };
        self.checkpoints.restoring = Some(work.dir.clone());
        let prefix = self.ref_prefix(work.thread);
        self.spawn_job(move || {
            // Git can be missing for now, as while it's updated.
            if git(&work.dir, &["--version"]).is_err() {
                return Box::new(Molly::restoring_waits);
            }
            let went_on: Box<dyn FnOnce(&mut Molly) + Send> = match &work.step {
                Step::Restore(prompt) => {
                    let (done, prompt) = (go_on(&work, &prefix), prompt.clone());
                    let (thread, dir) = (work.thread, work.dir.clone());
                    Box::new(move |s| {
                        match done {
                            Ok(None) => {}
                            Ok(Some(r)) => s.restored(thread, dir, &prompt, r),
                            Err(e) => s.notify(format!("Couldn't restore the files. {e}")),
                        }
                        // Last, so an Undo it offers ends with the first message that waited.
                        s.restoring_done();
                    })
                }
                Step::Undo(notice) => {
                    let (done, u) = (go_on_undoing(&work, &prefix), work.to_undo(notice));
                    Box::new(move |s| match done {
                        Ok(None) => s.restoring_done(),
                        Ok(Some(done)) => s.undo_ended(u, done),
                        Err(e) => {
                            s.notify(format!("Couldn't undo the restore. {e}"));
                            s.restoring_done();
                        }
                    })
                }
            };
            let _ = git(&work.dir, &["update-ref", "-d", &mark(&prefix)]);
            went_on
        });
    }
}

#[cfg(test)]
mod tests {
    use super::super::tests::Repo;
    use super::*;

    const PREFIX: &str = "refs/molly/checkpoints/unit/7";

    /// Six files as the agent left them, and the checkpoint from before it.
    fn changed_repo(name: &str) -> (Repo, String) {
        let r = Repo::new(name);
        for file in ["back", "half", "none", "next", "mine"] {
            r.write(file, &format!("{file} before\n"));
        }
        let target = snapshot(r.d(), PREFIX, &Allow::default()).unwrap();
        for file in ["back", "half", "none", "next", "mine"] {
            r.write(file, &format!("{file} after\n"));
        }
        r.write("added", "added after\n");
        (r, target)
    }

    /// Molly was closed when one file was back, the next was half written, the one after that
    /// only taken away, and one was to follow. The person has changed one since.
    fn cut_off(r: &Repo, prefix: &str) -> String {
        let before = save(r.d(), prefix, &write_tree(r.d(), &[], &Allow::default()).unwrap()).unwrap();
        r.run(&["update-ref", &mark(prefix), &before]);
        std::fs::remove_file(r.0.join("added")).unwrap();
        r.write("back", "back before\n");
        r.write("half", "half bef");
        std::fs::remove_file(r.0.join("none")).unwrap();
        r.write("mine", "written since\n");
        before
    }

    fn whole(r: &Repo) {
        for file in ["back", "half", "none", "next"] {
            assert_eq!(r.read(file), Some(format!("{file} before\n")));
        }
        assert_eq!((r.read("added"), r.read("mine").as_deref()), (None, Some("written since\n")));
    }

    #[test]
    fn a_restore_cut_off_halfway_goes_on_and_can_still_be_undone() {
        let (r, target) = changed_repo("cut-off");
        let work = Underway::restore(7, r.d().into(), target, "x".into());
        assert!(go_on(&work, PREFIX).unwrap().is_none(), "it hadn't begun");
        cut_off(&r, PREFIX);
        let done = go_on(&work, PREFIX).unwrap().unwrap();
        whole(&r);
        undo(r.d(), PREFIX, &done.before, &done.expect, &done.paths).unwrap();
        assert_eq!(
            (r.read("half").as_deref(), r.read("added").as_deref(), r.read("mine").as_deref()),
            (Some("half after\n"), Some("added after\n"), Some("written since\n"))
        );
        assert!(r.run(&["for-each-ref", &mark(PREFIX)]).is_empty(), "nothing is under way after an Undo");
    }

    #[test]
    fn a_folder_that_became_a_repository_is_left_alone_when_a_restore_goes_on() {
        let r = Repo::new("cut-off-nested");
        r.write("site/index.html", "old\n");
        let target = snapshot(r.d(), PREFIX, &Allow::default()).unwrap();
        r.write("site/index.html", "newer\n");
        r.write("kept.txt", "changed\n");
        let before = save(r.d(), PREFIX, &write_tree(r.d(), &[], &Allow::default()).unwrap()).unwrap();
        r.run(&["update-ref", &mark(PREFIX), &before]);
        super::super::tests::nest(&r, "site", true);
        let work = Underway::restore(7, r.d().into(), target, "x".into());
        let done = go_on(&work, PREFIX).unwrap().unwrap();
        assert_eq!((done.error, done.paths), (None, vec!["kept.txt".to_owned()]));
        assert!(done.nested.is_some());
        assert_eq!(r.read("site/index.html").as_deref(), Some("newer\n"));
        assert_eq!(r.read("kept.txt").as_deref(), Some("one\ntwo\n"));
        // An Undo says which files it left.
        r.run(&["update-ref", &mark(PREFIX), &before]);
        let paths = ["site/index.html", "kept.txt"].map(str::to_owned).to_vec();
        let (before, expect) = (before, done.expect);
        let u = Undo { thread: 7, dir: r.d().into(), before, expect, paths, message: String::new(), notice: None };
        let done = go_on_undoing(&Underway::undo(&u), PREFIX).unwrap().unwrap();
        assert_eq!((done.error, done.left.paths), (None, vec!["site/index.html".to_owned()]));
        assert!(done.left.said.is_some());
        assert_eq!(r.read("site/index.html").as_deref(), Some("newer\n"));
        assert_eq!(r.read("kept.txt").as_deref(), Some("changed\n"));
    }

    /// The files a cut-off Undo is about, all as the restore left them: `kept.txt`, `site/added.txt`
    /// (gone) and `site/index.html`.
    type Files = [Option<&'static str>; 3];

    fn files(r: &Repo) -> [Option<String>; 3] {
        ["kept.txt", "site/added.txt", "site/index.html"].map(|f| r.read(f).map(|t| t.trim().replace('\n', " ")))
    }

    fn are(r: &Repo, want: Files, when: &str) {
        assert_eq!(files(r), want.map(|f| f.map(str::to_owned)), "{when}");
    }

    fn on_screen(s: &Molly) -> (Option<&str>, bool) {
        let toast = s.toast.as_ref();
        (toast.map(|t| t.message.as_str()), toast.is_some_and(|t| s.restore_undo_on(t)))
    }

    const CHANGED: &str = "Couldn't undo the restore. Its files changed since then.";

    /// `site` was a repository already when the Undo began, so the folder as it was then holds newer
    /// work, not what the restore left. Whether the outer project has `site` in Git or not.
    #[test]
    fn what_a_cut_off_undo_left_is_only_undone_later_while_it_is_as_the_restore_left_it() {
        for (tracked, newer) in [(true, true), (true, false), (false, true), (false, false)] {
            let case = format!("tracked {tracked}, newer {newer}");
            let (r, mut s) = (Repo::new(&format!("cut-off-undo-{tracked}-{newer}")), crate::tests::hermetic());
            if tracked {
                r.write("site/index.html", "old\n");
                r.run(&["add", "site"]);
                r.run(&["commit", "-qm", "site"]);
            }
            super::super::tests::restored_in(&r, &mut s);
            super::super::tests::nest(&r, "site", true);
            if newer {
                r.write("site/index.html", "newer\n");
            }
            let index = if newer { "newer" } else { "old" };
            // What an Undo does up to its first write.
            let u = s.checkpoints.undo.take().unwrap();
            s.toast = None;
            let now = write_tree(r.d(), &["kept.txt".to_owned()], &Allow::default()).unwrap();
            r.run(&["update-ref", &mark(&s.ref_prefix(7)), &commit(r.d(), &now).unwrap()]);
            s.checkpoints.underway = Some(Underway::undo(&u));
            s.finish_restore();
            are(&r, [Some("work"), None, Some(index)], &case);
            assert_eq!(on_screen(&s), (Some(super::super::tests::SITE_LEFT), true), "{case}");
            assert_eq!(s.threads[0].items.len(), 1, "the chat still tells of the restore: {case}");

            std::fs::rename(r.0.join("site/.git"), r.0.join("away")).unwrap();
            s.undo_restore();
            if newer {
                are(&r, [Some("work"), None, Some("newer")], &case);
                assert_eq!(on_screen(&s), (Some(CHANGED), true), "{case}");
            } else {
                are(&r, [Some("work"); 3], &case);
                assert_eq!((on_screen(&s), s.threads[0].items.len()), ((None, false), 0), "{case}");
            }
        }
    }

    /// What an older Molly saved of an Undo doesn't tell what the restore left, so nothing is written.
    #[test]
    fn an_older_mollys_cut_off_undo_is_refused_unless_all_is_back() {
        for (name, back, nested) in [("part", false, false), ("nested", true, true), ("whole", true, false)] {
            let (r, mut s) = (Repo::new(&format!("cut-off-older-{name}")), crate::tests::hermetic());
            super::super::tests::restored_in(&r, &mut s);
            let u = s.checkpoints.undo.take().unwrap();
            s.toast = None;
            let now = write_tree(r.d(), &u.paths, &Allow::default()).unwrap();
            r.run(&["update-ref", &mark(&s.ref_prefix(7)), &commit(r.d(), &now).unwrap()]);
            r.write("kept.txt", "work\n");
            if back {
                r.write("site/added.txt", "work\n");
                r.write("site/index.html", "work\n");
            }
            if nested {
                super::super::tests::nest(&r, "site", true);
            }
            let saved = serde_json::json!({
                "thread": 7, "dir": u.dir, "to": u.before, "paths": u.paths, "step": { "Undo": u.notice }
            });
            s.checkpoints.underway = Some(serde_json::from_value(saved).unwrap());
            let there = files(&r);
            s.finish_restore();
            assert_eq!(files(&r), there, "{name}");
            let (said, offered) = on_screen(&s);
            assert!(!offered && s.checkpoints.underway.is_none(), "{name}");
            if name == "whole" {
                assert!(said.is_none() && s.threads[0].items.is_empty(), "it's undone: {said:?}");
            } else {
                let said = said.unwrap();
                assert!(said.starts_with(&format!("Couldn't undo the restore. {SOME_LEFT}")), "{name}: {said}");
                assert_eq!(s.threads[0].items.len(), 1, "{name}");
            }
        }
    }

    /// An older Molly goes on with an Undo by the folder as it was when that began. It asks for the
    /// checkpoint in `to` first, and stops when there's none.
    #[test]
    fn an_older_molly_stops_at_a_cut_off_undo() {
        let (r, mut s) = (Repo::new("cut-off-newer"), crate::tests::hermetic());
        super::super::tests::restored_in(&r, &mut s);
        let work = Underway::undo(s.checkpoints.undo.as_ref().unwrap());
        let saved = serde_json::to_value(&work).unwrap();
        assert_eq!(saved["to"], "");
        assert!(exists(r.d(), "").is_err());
        assert_eq!(serde_json::from_value::<Underway>(saved).unwrap(), work);
    }

    /// Something else is where a file goes back: the same name in other case, a folder, a folder with
    /// a repository in it, or a file where its folder was. Pressed, Undo waits until that's gone. At the
    /// next launch it puts back the rest, and stays for that one.
    fn undo_with_something_in_a_files_place(launch: bool) {
        use super::super::tests::{nest, restored_in};
        // In two steps, since some disks do nothing when only the case changes.
        let moved = |r: &Repo, file: &str, to: &str| {
            std::fs::rename(r.0.join(file), r.0.join("between")).unwrap();
            std::fs::rename(r.0.join("between"), r.0.join(to)).unwrap();
        };
        type Change<'a> = &'a dyn Fn(&Repo);
        let cases: [(&str, Change, Change); 8] = [
            (
                "other case, in Git",
                &|r| {
                    r.write("site/Added.txt", "newer\n");
                    r.run(&["add", "site/Added.txt"]);
                },
                &|r| {
                    r.run(&["rm", "-q", "--cached", "site/Added.txt"]);
                    moved(r, "site/Added.txt", "away");
                },
            ),
            ("other case", &|r| r.write("site/Added.txt", "newer\n"), &|r| moved(r, "site/Added.txt", "away")),
            (
                "renamed to other case",
                &|r| {
                    moved(r, "site/index.html", "site/Index.html");
                    r.write("site/Index.html", "newer\n");
                },
                &|r| {
                    moved(r, "site/Index.html", "site/index.html");
                    r.write("site/index.html", "old\n");
                },
            ),
            ("folder", &|r| r.write("site/added.txt/new", "newer\n"), &|r| moved(r, "site/added.txt", "away")),
            ("empty folder", &|r| std::fs::create_dir(r.0.join("site/added.txt")).unwrap(), &|r| {
                moved(r, "site/added.txt", "away")
            }),
            ("ignored", &|r| r.write("site/added.txt/new.log", "newer\n"), &|r| moved(r, "site/added.txt", "away")),
            (
                "repository inside",
                &|r| {
                    r.write("site/added.txt/own/new", "newer\n");
                    nest(r, "site/added.txt/own", true);
                },
                &|r| moved(r, "site/added.txt", "away"),
            ),
            (
                "file for the folder",
                &|r| {
                    moved(r, "site", "aside");
                    r.write("site", "newer\n");
                },
                &|r| {
                    moved(r, "site", "away");
                    moved(r, "aside", "site");
                },
            ),
        ];
        for (n, (case, change, away)) in cases.into_iter().enumerate() {
            let when = format!("{case}, next launch {launch}");
            let (r, mut s) = (Repo::new(&format!("in-place-{n}-{launch}")), crate::tests::hermetic());
            if !r.0.join("KEPT.TXT").exists() && case.contains("other case") {
                // This disk keeps both, so nothing is in the way.
                continue;
            }
            restored_in(&r, &mut s);
            if launch {
                let u = s.checkpoints.undo.take().unwrap();
                s.toast = None;
                r.run(&["update-ref", &mark(&s.ref_prefix(7)), "HEAD"]);
                s.checkpoints.underway = Some(Underway::undo(&u));
            }
            change(&r);
            let new = [
                "site/Added.txt",
                "site/Index.html",
                "site/added.txt/new",
                "site/added.txt/new.log",
                "site/added.txt/own/new",
                "site",
            ];
            let newer = || new.map(|f| r.0.join(f).is_file() && r.read(f).as_deref() == Some("newer\n"));
            let there = newer();
            for _ in 0..2 {
                if s.checkpoints.underway.is_some() {
                    s.finish_restore()
                } else {
                    s.undo_restore()
                }
                let (said, offered) = on_screen(&s);
                let said = said.unwrap_or_else(|| panic!("{when}: Undo says all is back: {:?}", files(&r)));
                assert!(offered, "{when}: {said}");
                assert!(
                    said == CHANGED || launch && said.starts_with(&format!("Couldn't undo the restore. {SOME_LEFT}")),
                    "{when}: {said}"
                );
                assert_eq!(newer(), there, "{when}");
                assert_eq!(r.read("kept.txt").as_deref(), Some(if launch { "work\n" } else { "one\ntwo\n" }), "{when}");
                assert_eq!(s.threads[0].items.len(), 1, "the chat still tells of the restore: {when}");
            }
            away(&r);
            s.undo_restore();
            are(&r, [Some("work"); 3], &format!("{when}: {:?}", on_screen(&s)));
            assert_eq!((on_screen(&s), s.threads[0].items.len()), ((None, false), 0), "{when}");
        }
    }

    #[test]
    fn an_undo_waits_for_what_is_in_a_files_place() {
        undo_with_something_in_a_files_place(false);
    }

    #[test]
    fn an_undo_at_the_next_launch_brings_back_all_but_what_has_something_in_its_place() {
        undo_with_something_in_a_files_place(true);
    }

    /// One file has newer work and another a folder in its place. Undo stays for the second alone, or
    /// the first would hold it up at every press.
    #[test]
    fn newer_work_in_one_file_does_not_hold_up_the_undo_of_another() {
        use super::super::tests::restored_in;
        let (r, mut s) = (Repo::new("newer-and-in-place"), crate::tests::hermetic());
        restored_in(&r, &mut s);
        let u = s.checkpoints.undo.take().unwrap();
        s.toast = None;
        r.run(&["update-ref", &mark(&s.ref_prefix(7)), "HEAD"]);
        s.checkpoints.underway = Some(Underway::undo(&u));
        r.write("site/index.html", "newer\n");
        r.write("site/added.txt/new", "newer\n");
        s.finish_restore();
        assert!(on_screen(&s).1, "{:?}", on_screen(&s));
        std::fs::rename(r.0.join("site/added.txt"), r.0.join("away")).unwrap();
        s.undo_restore();
        assert_eq!(r.read("site/added.txt").as_deref(), Some("work\n"), "{:?}", on_screen(&s));
        assert_eq!(r.read("site/index.html").as_deref(), Some("newer\n"));
        assert_eq!(r.read("away/new").as_deref(), Some("newer\n"));
        assert_eq!(on_screen(&s), (None, false));
    }

    /// Molly as another process, for `an_undo_cut_off_by_a_kill_never_writes_over_newer_work`: it's
    /// killed while Git writes the files an Undo puts back.
    #[cfg(unix)]
    #[test]
    #[ignore = "started by an_undo_cut_off_by_a_kill_never_writes_over_newer_work"]
    fn a_molly_to_kill_in_an_undo() {
        let Some(root) = std::env::var_os("MOLLY_TEST_KILL_UNDO").map(PathBuf::from) else { return };
        let r = std::mem::ManuallyDrop::new(Repo(root.join("project")));
        let mut s = crate::tests::hermetic();
        s.store = Some(crate::store::Store::open_at(root.join("store")).0);
        super::super::tests::restored_in(&r, &mut s);
        // Git waits here when it gets to that file, and dies with Molly.
        let on = root.display();
        let wait = format!(
            "echo > '{on}/begun'; until test -e '{on}/killed'; do sleep 0.02; done; kill -9 $PPID; echo > '{on}/dead'"
        );
        r.run(&["config", "filter.wait.smudge", &wait]);
        s.undo_restore();
        println!("The Undo ended.");
    }

    #[cfg(unix)]
    #[test]
    fn an_undo_cut_off_by_a_kill_never_writes_over_newer_work() {
        use super::super::tests::SITE_LEFT;
        use std::time::{Duration, Instant};
        // The file Git is at when Molly is killed, what the person does then, and what the next
        // launch makes of it.
        let some_left = &format!("Couldn't undo the restore. {SOME_LEFT}");
        let done = [Some("work"); 3];
        let cases: [(&str, &str, Files, Option<&str>, bool); 6] = [
            ("site/added.txt", "nothing", done, None, false),
            ("site/index.html", "nothing", done, None, false),
            ("site/added.txt", "newer", [Some("work"), Some("work"), Some("newer")], Some(some_left), false),
            ("site/index.html", "newer", [Some("work"), Some("work"), Some("newer")], Some(some_left), false),
            ("site/added.txt", "nested", [Some("work"), None, Some("old")], Some(SITE_LEFT), true),
            ("site/added.txt", "nested newer", [Some("work"), None, Some("newer")], Some(SITE_LEFT), true),
        ];
        for (n, (at, then, want, says, offered)) in cases.into_iter().enumerate() {
            let case = format!("killed at {at}, then {then}");
            let root = Repo::empty(&format!("kill-undo-{n}"));
            // Moved in, so the folder the test makes goes with the rest.
            let r = std::mem::ManuallyDrop::new(Repo(root.0.join("project")));
            let made = std::mem::ManuallyDrop::new(Repo::new(&format!("kill-undo-made-{n}")));
            std::fs::rename(&made.0, &r.0).unwrap();
            r.write(".git/info/attributes", &format!("{at} filter=wait\n"));
            let mut molly = crate::desktop::command(std::env::current_exe().unwrap())
                .args(["--exact", "checkpoints::cut_off::tests::a_molly_to_kill_in_an_undo", "--ignored"])
                .env("MOLLY_TEST_KILL_UNDO", &root.0)
                .stdout(std::process::Stdio::null())
                .spawn()
                .unwrap();
            let wait_for = |file: &str| {
                let until = Instant::now() + Duration::from_secs(60);
                while !root.0.join(file).exists() {
                    assert!(Instant::now() < until, "{case}: no {file}");
                    std::thread::sleep(Duration::from_millis(5));
                }
            };
            wait_for("begun");
            molly.kill().unwrap();
            molly.wait().unwrap();
            root.write("killed", "");
            wait_for("dead");
            r.run(&["config", "--unset", "filter.wait.smudge"]);
            let index = if at == "site/index.html" { None } else { Some("old") };
            let added = (at == "site/index.html").then_some("work");
            are(&r, [Some("work"), added, index], &format!("{case}: cut off"));
            if then.contains("newer") {
                r.write("site/index.html", "newer\n");
            }
            if then.contains("nested") {
                super::super::tests::nest(&r, "site", true);
            }

            let mut s = crate::tests::hermetic();
            let (store, loaded) = crate::store::Store::open_at(root.0.join("store"));
            s.restore_workspace(store, loaded);
            s.finish_restore();
            are(&r, want, &case);
            let (said, undo) = on_screen(&s);
            assert_eq!(undo, offered, "{case}: {said:?}");
            assert!(says.is_none_or(|says| said.is_some_and(|said| said.starts_with(says))), "{case}: {said:?}");
            let told = s.threads[0]
                .items
                .iter()
                .any(|i| matches!(i, Item::Notice { text, .. } if text.contains("Files restored")));
            assert_eq!(told, says.is_some(), "{case}: the chat tells of the restore until it's undone");
            if offered {
                std::fs::rename(r.0.join("site/.git"), root.0.join("away")).unwrap();
                s.undo_restore();
                let newer = then.contains("newer");
                are(&r, if newer { want } else { done }, &format!("{case}: Undo pressed"));
                assert_eq!(on_screen(&s), if newer { (Some(CHANGED), true) } else { (None, false) }, "{case}");
            }
        }
    }

    #[test]
    fn the_next_launch_finishes_a_restore_and_says_so() {
        use crate::store::Store;
        let (r, target) = changed_repo("cut-off-launch");
        let folder = Repo::empty("cut-off-launch-store");
        let open = || {
            let mut s = crate::tests::hermetic();
            let (store, loaded) = Store::open_at(folder.0.clone());
            s.apply_workspace(loaded);
            s.store = Some(store);
            s
        };
        let mut s = open();
        s.projects.push(crate::state::Project { id: 1, name: "fixture".into(), path: r.d().to_owned() });
        s.threads.push(Thread::new(7, "Chat".into(), Some(1)));
        let work = Underway::restore(7, r.d().into(), target, "Tidy up".into());
        assert!(s.restore_begins(work).recv().unwrap(), "saved before a file changes");
        cut_off(&r, &s.ref_prefix(7));
        // Closed without a word.
        drop(s.store.take());

        let mut s = open();
        s.finish_restore();
        whole(&r);
        assert!(
            matches!(s.threads[0].items.last(), Some(Item::Notice { text, .. }) if text == "Files restored to before “Tidy up”."),
            "{:?}",
            s.threads[0].items
        );
        assert!(s.checkpoints.undo.is_some() && s.checkpoints.restoring.is_none() && s.checkpoints.underway.is_none());
        s.persist_now();
        s.store.as_ref().unwrap().flush();
        drop(s.store.take());
        assert!(open().checkpoints.underway.is_none(), "once is enough");
    }
}
