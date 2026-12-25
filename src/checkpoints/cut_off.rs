//! A restore, or its Undo, that Molly was closed under: some files are back and some aren't,
//! and nothing on screen says so. What it was doing is saved before it starts, and the next
//! launch finishes it.

use super::*;

/// A restore or Undo that is rewriting files.
#[derive(Clone, Debug, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct Underway {
    pub(super) thread: usize,
    pub(super) dir: String,
    /// The checkpoint the files are to match.
    pub(super) to: String,
    /// The only files it's about, from the repository's root. Empty: every file that differs.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub(super) paths: Vec<String>,
    pub(super) step: Step,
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

/// Goes on from where it was cut off: files still as they were get their turn. One that's
/// neither as it was nor half written has been changed by someone since, and stays. `None`
/// when it hadn't begun. An Undo also returns what it left in repositories.
fn go_on(work: &Underway, prefix: &str) -> Result<Option<(Restored, Left)>, String> {
    let (dir, mark) = (work.dir.as_str(), mark(prefix));
    let Ok(before) =
        git(dir, &["rev-parse", "-q", "--verify", &format!("{mark}^{{commit}}")]).map(|c| c.trim().to_owned())
    else {
        return Ok(None);
    };
    exists(dir, &work.to)?;
    let (mut wanted, mut nested) = compare(dir, &before, &work.to)?;
    let top = toplevel(dir)?;
    let about: HashSet<&String> = work.paths.iter().collect();
    wanted.retain(|(_, p)| about.is_empty() || about.contains(p));
    let mut left = Left::default();
    let mut unseen = false;
    match work.step {
        Step::Undo(_) => left = Left::out_of(&top, &mut wanted),
        Step::Restore(_) => unseen = set_aside(&top, &mut wanted, &mut nested),
    }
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
    Ok(Some((done, left)))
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
        self.checkpoints.restoring = Some(work.dir.clone());
        self.checkpoints.underway = Some(work);
        self.persist_turn_intent()
    }

    /// Finishes what the last run of Molly was closed under.
    pub(crate) fn finish_restore(&mut self) {
        // Another Molly has these chats open, and may be at it right now.
        if self.store.as_ref().is_some_and(crate::store::Store::write_protected) {
            return;
        }
        let Some(work) = self.checkpoints.underway.clone() else { return };
        // On a drive that isn't there, it waits for a launch that finds it.
        if !Path::new(&work.dir).is_dir() {
            return;
        }
        self.checkpoints.restoring = Some(work.dir.clone());
        let prefix = self.ref_prefix(work.thread);
        self.spawn_job(move || {
            let done = go_on(&work, &prefix);
            let _ = git(&work.dir, &["update-ref", "-d", &mark(&prefix)]);
            Box::new(move |s: &mut Molly| {
                match (done, work.step) {
                    (Ok(None), _) => {}
                    (Ok(Some((r, _))), Step::Restore(prompt)) => s.restored(work.thread, work.dir, &prompt, r),
                    (Ok(Some((r, left))), Step::Undo(notice)) => {
                        // What it left is still as it was when the Undo began.
                        let (thread, dir, paths) = (work.thread, work.dir, Vec::new());
                        let (before, expect, message) = (work.to, r.before, String::new());
                        let u = Undo { thread, dir, before, expect, paths, message, notice };
                        s.undo_ended(u, Undone { error: r.error, left });
                    }
                    (Err(e), Step::Undo(_)) => s.notify(format!("Couldn't undo the restore. {e}")),
                    (Err(e), Step::Restore(_)) => s.notify(format!("Couldn't restore the files. {e}")),
                }
                // Last, so an Undo it offers ends with the first message that waited.
                s.restoring_done();
            })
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
        let work =
            Underway { thread: 7, dir: r.d().into(), to: target, paths: Vec::new(), step: Step::Restore("x".into()) };
        assert!(go_on(&work, PREFIX).unwrap().is_none(), "it hadn't begun");
        cut_off(&r, PREFIX);
        let (done, _) = go_on(&work, PREFIX).unwrap().unwrap();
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
        let work =
            Underway { thread: 7, dir: r.d().into(), to: target, paths: Vec::new(), step: Step::Restore("x".into()) };
        let (done, _) = go_on(&work, PREFIX).unwrap().unwrap();
        assert_eq!((done.error, done.paths), (None, vec!["kept.txt".to_owned()]));
        assert!(done.nested.is_some());
        assert_eq!(r.read("site/index.html").as_deref(), Some("newer\n"));
        assert_eq!(r.read("kept.txt").as_deref(), Some("one\ntwo\n"));
        // An Undo says which files it left.
        let work = Underway { step: Step::Undo(None), ..work };
        let (done, left) = go_on(&work, PREFIX).unwrap().unwrap();
        assert_eq!((done.error, left.paths), (None, vec!["site/index.html".to_owned()]));
        assert!(left.said.is_some());
        assert_eq!(r.read("site/index.html").as_deref(), Some("newer\n"));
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
        let work = Underway {
            thread: 7,
            dir: r.d().into(),
            to: target,
            paths: Vec::new(),
            step: Step::Restore("Tidy up".into()),
        };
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
