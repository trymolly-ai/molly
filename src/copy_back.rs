//! Brings the work in a chat's own copy into the project folder, from the chat box. What
//! isn't committed is committed under the chat's name. The project's newest commits are merged into
//! the copy first, so a conflict stays there, undone, for the agent to sort out. The project only
//! ever moves forward to a finished result, and Undo takes it back.

use std::collections::HashMap;

use rune::{El, row, text};
use rune_kit::Kit;

use crate::git_actions::{COMMIT_LIMIT, commit, dirty_files, git, in_progress, plural, run_until};
use crate::git_process::Cancel;
use crate::state::{Molly, Project};
use crate::streamer::{self, one_line};
use crate::theme;

/// What a copy has that the project folder doesn't.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Work {
    /// Files that would change in the project, or that aren't committed yet.
    pub files: usize,
    /// The project folder's branch, where it goes.
    pub into: String,
}

/// Work that was added, for Undo.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Added {
    repo: String,
    into: String,
    before: String,
    after: String,
}

#[derive(Debug, PartialEq, Eq)]
enum Stopped {
    /// The project changed the same lines of these files.
    Clash(Vec<String>),
    Failed(String),
}

impl From<String> for Stopped {
    fn from(why: String) -> Self {
        Stopped::Failed(why)
    }
}

#[derive(Default)]
pub struct CopyBack {
    /// What each chat's copy has, as last read. No entry when there's nothing to add.
    work: HashMap<usize, Work>,
    /// The chat whose copy was read last: another one on screen is read at once.
    looked: Option<usize>,
    req: u64,
    /// The chat being added or taken back, and the word for that.
    busy: Option<(usize, &'static str)>,
    /// Files the last try couldn't merge, by chat.
    clash: HashMap<usize, Vec<String>>,
    /// Why the last try didn't work.
    trouble: Option<(usize, String)>,
    /// What each chat added last, until its agent works again or the project moves on.
    added: HashMap<usize, Added>,
}

fn head(dir: &str) -> Option<String> {
    git(dir, &["rev-parse", "-q", "--verify", "HEAD^{commit}"])
}

fn branch(dir: &str) -> Option<String> {
    git(dir, &["symbolic-ref", "--short", "-q", "HEAD"])
}

fn names(out: &str) -> Vec<String> {
    out.split('\0').filter(|p| !p.is_empty()).map(str::to_owned).collect()
}

/// The files a commit of everything would take.
fn uncommitted(copy: &str) -> Option<Vec<String>> {
    let out = git(copy, &["-c", "status.renames=false", "status", "--porcelain", "-z", "--untracked-files=all"])?;
    Some(dirty_files(&out).into_iter().map(|f| f.path).collect())
}

/// Reads what `copy` would add to `repo`. `None` when that's nothing, or can't be told.
fn read(copy: &str, repo: &str) -> Option<Work> {
    let into = branch(repo)?;
    let (mine, theirs) = (head(copy)?, head(repo)?);
    if in_progress(copy) {
        return None;
    }
    let mut files = names(&git(copy, &["diff", "--name-only", "-z", &format!("{theirs}...{mine}")])?);
    // Merged some other way already (a squashed pull request): merging again would change nothing.
    // Git before 2.38 can't say, and offers it.
    let tree = || git(copy, &["rev-parse", &format!("{theirs}^{{tree}}")]);
    if !files.is_empty()
        && git(copy, &["merge-tree", "--write-tree", &theirs, &mine]).is_some_and(|t| Some(t) == tree())
    {
        files.clear();
    }
    files.extend(uncommitted(copy)?);
    files.sort_unstable();
    files.dedup();
    (!files.is_empty()).then_some(Work { files: files.len(), into })
}

fn bring(copy: &str, repo: &str, into: &str, title: &str, project: &str) -> Result<Added, Stopped> {
    if branch(repo).as_deref() != Some(into) {
        return Err(format!("{project} isn’t on {into} any more.").into());
    }
    if in_progress(repo) {
        return Err(format!("Finish the merge or rebase in {project} first.").into());
    }
    if uncommitted(copy).is_some_and(|files| !files.is_empty()) {
        commit(copy, title, None, &Cancel::default())?;
    }
    let before = head(repo).ok_or_else(|| "The project has no commits yet.".to_owned())?;
    if git(copy, &["merge-base", "--is-ancestor", &before, "HEAD"]).is_none() {
        let merged = run_until(
            copy,
            &["-c", "merge.autoStash=false", "merge", "-q", "-m", &format!("Merge {into}"), &before],
            None,
            COMMIT_LIMIT,
        );
        if let Err(why) = merged {
            let clash = names(&git(copy, &["diff", "--name-only", "--diff-filter=U", "-z"]).unwrap_or_default());
            // Nothing to undo when it never began.
            let _ = run_until(copy, &["merge", "--abort"], None, COMMIT_LIMIT);
            return Err(if clash.is_empty() { Stopped::Failed(why) } else { Stopped::Clash(clash) });
        }
    }
    let after = head(copy).ok_or_else(|| "The copy has no commits.".to_owned())?;
    // Git refuses when it would lose something in the project that isn't committed.
    run_until(repo, &["-c", "merge.autoStash=false", "merge", "-q", "--ff-only", &after], None, COMMIT_LIMIT).map_err(
        |why| {
            if why.contains("would be overwritten") {
                format!("{project} has changes to the same files that aren’t committed. Commit them, then try again.")
            } else {
                why
            }
        },
    )?;
    Ok(Added { repo: repo.to_owned(), into: into.to_owned(), before, after })
}

fn moved_on(added: &Added) -> bool {
    branch(&added.repo).as_ref() != Some(&added.into) || head(&added.repo).as_ref() != Some(&added.after)
}

/// Takes the project back to where it was, keeping what isn't committed there.
fn take_back(added: &Added) -> Result<(), String> {
    if moved_on(added) {
        return Err("The project has moved on since.".to_owned());
    }
    run_until(&added.repo, &["reset", "-q", "--keep", &added.before], None, COMMIT_LIMIT).map(|_| ()).map_err(|why| {
        if why.contains("not uptodate") || why.contains("would be overwritten") {
            "The same files have changed since, and those changes aren’t committed.".to_owned()
        } else {
            why
        }
    })
}

impl Molly {
    /// The open chat's copy and its project folder, while both can be used.
    fn copy_and_project(&self) -> Option<(usize, String, &Project)> {
        let t = self
            .current_thread()
            .filter(|t| t.host.is_none() && t.worktree_branch.is_some() && !t.worktree_pending && !t.worktree_parked)?;
        let copy = self.workspace_root()?;
        let project = self.projects.iter().find(|p| Some(p.id) == t.project)?;
        (copy != project.path && self.project_folders.there(&project.path)).then_some((t.id, copy, project))
    }

    /// Another chat came on screen: its copy is read once here, and then with every git read.
    pub(crate) fn sync_copy_back(&mut self) {
        if let Some(id) = self.active_thread.filter(|id| self.turn_running(*id)) {
            self.copy_back.added.remove(&id);
            self.copy_back.trouble = None;
        }
        let shown = self.active_thread.filter(|_| self.route == crate::state::Route::Chat);
        if shown != self.copy_back.looked {
            self.copy_back.looked = shown;
            self.read_copy();
        }
    }

    pub(crate) fn read_copy(&mut self) {
        self.copy_back.req += 1;
        let req = self.copy_back.req;
        let Some((id, copy, project)) = self.copy_and_project() else { return };
        let repo = project.path.clone();
        let added = self.copy_back.added.get(&id).cloned();
        self.try_spawn_job(move || {
            let work = read(&copy, &repo);
            let stale = added.filter(moved_on);
            Box::new(move |s: &mut Molly| {
                if s.copy_back.req != req {
                    return;
                }
                if stale.is_some() && s.copy_back.added.get(&id) == stale.as_ref() {
                    s.copy_back.added.remove(&id);
                }
                match work {
                    Some(work) => {
                        s.copy_back.work.insert(id, work);
                    }
                    None => {
                        s.copy_back.work.remove(&id);
                    }
                }
            })
        });
    }

    /// What the open chat's copy can add to its project now: never while its agent still works.
    fn work_to_bring(&self) -> Option<(usize, &Work, &Project)> {
        let (id, _, project) = self.copy_and_project()?;
        if self.turn_running(id) || self.worktrees.removing.contains(&id) {
            return None;
        }
        Some((id, self.copy_back.work.get(&id)?, project))
    }

    /// The project's name, while the open chat's copy has something for it.
    pub(crate) fn can_copy_back(&self) -> Option<String> {
        self.work_to_bring().filter(|_| self.copy_back.busy.is_none()).map(|(_, _, project)| project.name.clone())
    }

    pub(crate) fn add_copy(&mut self) {
        if self.copy_back.busy.is_some() {
            return;
        }
        let Some((id, work, project)) = self.work_to_bring() else { return };
        let (into, name, repo) = (work.into.clone(), project.name.clone(), project.path.clone());
        let Some((_, copy, _)) = self.copy_and_project() else { return };
        let title = self.threads.iter().find(|t| t.id == id).map(|t| t.title.clone()).unwrap_or_default();
        self.copy_back.busy = Some((id, "Adding"));
        self.copy_back.trouble = None;
        self.copy_back.clash.remove(&id);
        self.spawn_job(move || {
            let done = bring(&copy, &repo, &into, &title, &name);
            Box::new(move |s: &mut Molly| {
                s.copy_back.busy = None;
                match done {
                    Ok(added) => {
                        s.copy_back.work.remove(&id);
                        s.copy_back.added.insert(id, added);
                        // The same button takes it back now, which a double press didn't ask for.
                        s.pressed.asks_anew();
                    }
                    Err(Stopped::Clash(files)) => {
                        s.copy_back.clash.insert(id, files);
                    }
                    Err(Stopped::Failed(why)) => s.copy_back.trouble = Some((id, why)),
                }
                s.refresh_outside_changes();
            })
        });
    }

    fn take_back(&mut self, id: usize) {
        if self.copy_back.busy.is_some() {
            return;
        }
        let Some(added) = self.copy_back.added.remove(&id) else { return };
        let copy = self.copy_and_project().map(|(_, copy, _)| copy);
        self.copy_back.busy = Some((id, "Undoing"));
        self.copy_back.trouble = None;
        self.spawn_job(move || {
            // Read along with it, so the button never leaves and keeps the keyboard.
            let done = take_back(&added).map(|()| copy.and_then(|copy| read(&copy, &added.repo)));
            Box::new(move |s: &mut Molly| {
                s.copy_back.busy = None;
                match done {
                    Ok(work) => {
                        s.copy_back.work.extend(work.map(|work| (id, work)));
                    }
                    Err(why) => {
                        s.copy_back.trouble = Some((id, format!("Couldn’t undo it. {why}")));
                        s.copy_back.added.insert(id, added);
                    }
                }
                s.refresh_outside_changes();
                // That waits for a git read under way, which can still see the work as added.
                s.read_copy();
            })
        });
    }

    /// Has the chat's own agent merge the project, where both changed the same lines.
    fn ask_to_combine(&mut self, id: usize) {
        let Some((_, work, _)) = self.work_to_bring().filter(|(open, ..)| *open == id) else { return };
        let into = work.into.clone();
        let Some(files) = self.copy_back.clash.remove(&id) else { return };
        let files = files.iter().map(|f| format!("`{f}`")).collect::<Vec<_>>().join(", ");
        self.send_to_chat(id, format!("Merge `{into}` into your branch. It changed the same lines as you in {files}. Keep what both sides meant, check it still works, then commit the merge."), Vec::new(), Vec::new());
    }
}

/// The word on the button that adds the open chat's work, when there is any and nothing clashed.
pub(crate) fn add_word(s: &Molly) -> Option<String> {
    let (id, _, project) = s.work_to_bring()?;
    (!s.copy_back.clash.contains_key(&id)).then(|| format!("Add to {}", project.name))
}

enum Now {
    Busy(&'static str),
    Add(String),
    Added,
}

fn now(s: &Molly) -> Option<(usize, Now)> {
    let id = s.active_thread?;
    if let Some((_, word)) = s.copy_back.busy.filter(|(busy, _)| *busy == id) {
        return Some((id, Now::Busy(word)));
    }
    if let Some(word) = add_word(s) {
        return Some((id, Now::Add(word)));
    }
    (s.copy_back.added.contains_key(&id) && !s.turn_running(id)).then_some((id, Now::Added))
}

/// Whether the box says what to do with the copy where it says "Own copy" otherwise.
pub(crate) fn speaks(s: &Molly) -> bool {
    now(s).is_some()
}

/// "Own copy" in the box, turned into what to do with it: add its work, then undo that. One place
/// says it from start to end. It takes about `room`, as `said` counts it, and comes with its width.
pub(crate) fn control(
    s: &Molly,
    room: f32,
    said: impl Fn(&str) -> f32,
    k: &Kit,
    mc: &theme::MollyColors,
) -> Option<(El, f32)> {
    let (id, now) = now(s)?;
    let font = k.ty.ui_compact;
    let base = row()
        .key("copy-back")
        .role("button")
        .focusable(true)
        .h(28.0)
        .px(theme::GUTTER)
        .gap(6.0)
        .shrink_by(0.0)
        .center_y();
    let (words, button) = match now {
        Now::Busy(word) => (
            word.to_owned(),
            base.label(word).busy(true).aria_disabled(true).child(text(word).font(font).color(mc.text_muted)),
        ),
        Now::Add(full) => {
            let work = s.copy_back.work.get(&id)?;
            let help = format!("Commit {} and add to {}", plural(work.files, "changed file"), work.into);
            let word = if said(&full) + 16.0 <= room { full.clone() } else { "Add".to_owned() };
            (
                word.clone(),
                base.label(streamer::plain(&full))
                    .help(streamer::plain(&help))
                    .hover(mc.hover)
                    .press(mc.press)
                    .on_press(|s: &mut Molly| s.add_copy())
                    .child(one_line(word).font(font).color(mc.text)),
            )
        }
        Now::Added => {
            let both = said("Added Undo") + 22.0 <= room;
            (
                if both { "Added Undo." } else { "Undo" }.to_owned(),
                base.label("Added. Undo")
                    .help("Take it out of the project again")
                    .hover(mc.hover)
                    .press(mc.press)
                    .on_press(move |s: &mut Molly| s.take_back(id))
                    .children(both.then(|| text("Added").font(font).color(mc.text_muted)))
                    .child(text("Undo").font(font).color(mc.text)),
            )
        }
    };
    Some((button, said(&words) + 16.0))
}

/// The line behind the box when it couldn't be added, and what to do when both changed the same lines.
pub(crate) fn line(s: &Molly, k: &Kit, mc: &theme::MollyColors) -> Option<El> {
    // The copy can wait until its chat can go on.
    if let Some(waits) = crate::trust::line(s, k, mc) {
        return Some(waits);
    }
    let id = s.active_thread?;
    let shelf = |says: El| {
        row()
            .key("copy-line")
            .role("status")
            .w_full()
            .min_h(28.0)
            .pl(theme::GUTTER)
            .gap(theme::GUTTER)
            .center_y()
            .child(says.font(k.ty.ui).color(mc.text).min_w(0.0).grow(1.0))
    };
    if let Some((_, why)) = s.copy_back.trouble.as_ref().filter(|(stuck, _)| *stuck == id) {
        return Some(shelf(streamer::prose(text(why.clone()).wrap(), "copy-trouble", why)).py(4.0));
    }
    let (_, _, project) = s.work_to_bring()?;
    let files = s.copy_back.clash.get(&id)?;
    let what = match &files[..] {
        [one] => one.rsplit('/').next().unwrap_or(one).to_owned(),
        many => plural(many.len(), "file"),
    };
    let help = format!("Nothing was added yet.\n{}", files.join("\n"));
    Some(
        shelf(one_line(format!("{what} also changed in {}", project.name)).help(streamer::plain(&help))).child(
            crate::overlays::dialogs::quiet_labeled("copy-combine", "Ask agent to combine", k, mc, move |s| {
                s.ask_to_combine(id)
            })
            .shrink_by(0.0),
        ),
    )
}

/// A chat whose copy has work to add (`clash`: that the project changed too).
pub(crate) fn scene(s: &mut Molly, clash: bool) {
    crate::pages::composer_scenes::worktree(s);
    // A real folder: one that's gone has nothing to add.
    let folder = env!("CARGO_MANIFEST_DIR");
    s.projects = vec![crate::state::Project { id: 1, name: "website".into(), path: format!("{folder}/src") }];
    s.active_project = Some(1);
    let t = &mut s.threads[0];
    (t.project, t.cwd) = (Some(1), Some(folder.to_owned()));
    let id = t.id;
    s.copy_back.looked = Some(id);
    s.copy_back.work.insert(id, Work { files: 3, into: "main".into() });
    if clash {
        s.copy_back.clash.insert(id, vec!["src/checkout/total.rs".into()]);
    }
}

#[cfg(test)]
mod tests {
    use std::path::PathBuf;

    use super::*;
    use crate::thread::Thread;

    struct Repo(PathBuf);

    impl Drop for Repo {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    impl Repo {
        /// A project on `main`, and a chat's copy of it on `molly/chat`.
        fn new(name: &str) -> Repo {
            let root = std::env::temp_dir().join(format!("molly-bring-{name}-{}", std::process::id()));
            let _ = std::fs::remove_dir_all(&root);
            std::fs::create_dir_all(root.join("project")).unwrap();
            let r = Repo(root);
            for args in [
                &["init", "-q", "-b", "main"][..],
                &["config", "user.email", "molly@example.invalid"],
                &["config", "user.name", "Molly"],
                &["config", "commit.gpgsign", "false"],
                &["config", "core.autocrlf", "false"],
                &["config", "core.hooksPath", "/dev/null"],
            ] {
                r.sh("project", args);
            }
            r.write("project/a.txt", "one\n");
            r.save("project", "start");
            let copy = r.at("copy");
            r.sh("project", &["worktree", "add", "-q", "-b", "molly/chat", &copy]);
            r
        }

        fn at(&self, dir: &str) -> String {
            self.0.join(dir).to_string_lossy().into_owned()
        }
        fn write(&self, path: &str, body: &str) {
            std::fs::write(self.0.join(path), body).unwrap();
        }
        fn read(&self, path: &str) -> String {
            std::fs::read_to_string(self.0.join(path)).unwrap_or_default()
        }
        fn save(&self, dir: &str, message: &str) {
            self.sh(dir, &["add", "-A"]);
            self.sh(dir, &["commit", "-q", "-m", message]);
        }
        fn sh(&self, dir: &str, args: &[&str]) -> String {
            let out = crate::desktop::command("git").args(args).current_dir(self.0.join(dir)).output().unwrap();
            assert!(out.status.success(), "git {args:?}: {}", String::from_utf8_lossy(&out.stderr));
            String::from_utf8_lossy(&out.stdout).trim().to_owned()
        }
        fn look(&self) -> Option<Work> {
            read(&self.at("copy"), &self.at("project"))
        }
        fn bring(&self) -> Result<Added, Stopped> {
            bring(&self.at("copy"), &self.at("project"), "main", "Fix the login", "Tidewater")
        }
    }

    #[test]
    fn uncommitted_and_committed_work_arrives_and_can_be_taken_back() {
        let r = Repo::new("clean");
        assert_eq!(r.look(), None, "a fresh copy has nothing to add");
        r.write("copy/a.txt", "two\n");
        r.save("copy", "By the agent");
        r.write("copy/a.txt", "three\n");
        r.write("copy/new file.txt", "new\n");
        assert_eq!(r.look(), Some(Work { files: 2, into: "main".into() }), "a file is counted once");
        // The project moves on, and someone is halfway through a file there.
        r.write("project/b.txt", "b\n");
        r.save("project", "Meanwhile");
        r.write("project/b.txt", "half written\n");
        let before = r.sh("project", &["rev-parse", "HEAD"]);

        let added = r.bring().unwrap();
        assert_eq!((r.read("project/a.txt").as_str(), r.read("project/new file.txt").as_str()), ("three\n", "new\n"));
        assert_eq!(r.read("project/b.txt"), "half written\n");
        assert!(r.sh("project", &["log", "--format=%s"]).contains("Fix the login"), "committed under the chat's name");
        assert_eq!(r.look(), None);

        take_back(&added).unwrap();
        assert_eq!(r.sh("project", &["rev-parse", "HEAD"]), before);
        assert_eq!((r.read("project/a.txt").as_str(), r.read("project/b.txt").as_str()), ("one\n", "half written\n"));
        assert_eq!(r.look().map(|w| w.files), Some(2), "the copy still has it");
    }

    /// One the agent cloned into the copy, say. A commit leaves it out, so it's nothing to add.
    #[test]
    fn a_repository_inside_the_copy_stays_there() {
        let r = Repo::new("inner");
        r.sh("copy", &["init", "-q", "cloned"]);
        r.write("copy/cloned/b.txt", "b\n");
        assert_eq!(r.look(), None);
        r.write("copy/a.txt", "two\n");
        r.sh("copy", &["commit", "-qam", "By the agent"]);
        assert_eq!(r.look().map(|w| w.files), Some(1));
        r.bring().unwrap();
        assert_eq!(r.read("project/a.txt"), "two\n");
        assert_eq!(r.look(), None, "not offered for ever");
        assert_eq!(r.read("copy/cloned/b.txt"), "b\n");
    }

    #[test]
    fn a_clash_leaves_both_folders_as_they_were() {
        let r = Repo::new("clash");
        r.write("copy/a.txt", "from the chat\n");
        r.write("project/a.txt", "from the project\n");
        r.save("project", "Meanwhile");
        let before = r.sh("project", &["rev-parse", "HEAD"]);
        assert_eq!(r.bring(), Err(Stopped::Clash(vec!["a.txt".into()])));
        assert_eq!(r.sh("project", &["rev-parse", "HEAD"]), before);
        assert_eq!(
            (r.read("project/a.txt").as_str(), r.read("copy/a.txt").as_str()),
            ("from the project\n", "from the chat\n")
        );
        assert!(!in_progress(&r.at("copy")) && !in_progress(&r.at("project")));
        assert!(r.look().is_some(), "still there to add");
    }

    #[test]
    fn unsaved_work_in_the_project_is_never_overwritten() {
        let r = Repo::new("dirty");
        r.write("copy/a.txt", "from the chat\n");
        r.write("project/a.txt", "half written\n");
        let Err(Stopped::Failed(why)) = r.bring() else { panic!("it went over someone's work") };
        assert!(why.contains("aren’t committed"), "{why}");
        assert_eq!(r.read("project/a.txt"), "half written\n");

        r.sh("project", &["checkout", "-q", "a.txt"]);
        let added = r.bring().unwrap();
        r.write("project/a.txt", "half written again\n");
        let why = take_back(&added).unwrap_err();
        assert!(why.contains("aren’t committed"), "{why}");
        assert_eq!(r.read("project/a.txt"), "half written again\n");

        r.write("project/c.txt", "c\n");
        r.save("project", "After");
        assert!(take_back(&added).is_err(), "newer commits aren't thrown away");
        assert_eq!(r.read("project/c.txt"), "c\n");
    }

    #[test]
    fn work_merged_as_one_commit_elsewhere_isnt_offered_again() {
        let r = Repo::new("squash");
        r.write("copy/a.txt", "two\n");
        r.save("copy", "By the agent");
        r.write("project/a.txt", "two\n");
        r.save("project", "The same, squashed");
        let git = r.sh("project", &["--version"]);
        let minor = git.split('.').nth(1).and_then(|n| n.parse::<u32>().ok()).unwrap_or(0);
        if git.contains("version 2.") && minor < 38 {
            return;
        }
        assert_eq!(r.look(), None);
    }

    /// The project and the chat with its copy, open.
    fn app(r: &Repo) -> Molly {
        let mut s = crate::tests::hermetic();
        s.projects = vec![crate::state::Project { id: 1, name: "Tidewater".into(), path: r.at("project") }];
        s.active_project = Some(1);
        let mut t = Thread::new(1, "Fix the login".into(), Some(1));
        t.cwd = Some(r.at("copy"));
        t.worktree_branch = Some("molly/chat".into());
        s.threads.push(t);
        s.active_thread = Some(1);
        s
    }

    fn settle(s: &mut Molly, act: impl FnOnce(&mut Molly)) {
        s.defer_jobs();
        act(s);
        s.finish_jobs();
    }

    #[test]
    fn the_box_adds_it_and_takes_it_back() {
        let r = Repo::new("app");
        r.write("copy/a.txt", "two\n");
        let mut s = app(&r);
        settle(&mut s, Molly::sync_copy_back);
        assert_eq!(s.can_copy_back().as_deref(), Some("Tidewater"));
        s.agents.fake_busy(1, "claude");
        assert_eq!(s.can_copy_back(), None, "not while the agent still changes it");
        s.agents.close(1);
        settle(&mut s, Molly::add_copy);
        assert_eq!(r.read("project/a.txt"), "two\n");
        assert!(matches!(now(&s), Some((1, Now::Added))) && s.toast.is_none());
        assert_eq!(s.can_copy_back(), None);
        // Git is still being read after the add.
        s.defer_jobs();
        s.refresh_git();
        assert!(s.git_reading());
        settle(&mut s, |s| s.take_back(1));
        assert_eq!(r.read("project/a.txt"), "one\n");
        assert!(matches!(now(&s), Some((1, Now::Add(_)))), "offered again");

        // The next message ends the chance to undo.
        settle(&mut s, Molly::add_copy);
        s.agents.fake_busy(1, "claude");
        s.sync_copy_back();
        s.agents.close(1);
        assert!(now(&s).is_none());
    }

    #[test]
    fn a_double_press_adds_it_and_leaves_it_there() {
        let r = Repo::new("double");
        r.write("copy/a.txt", "two\n");
        let mut s = app(&r);
        crate::tests::agents_on(&mut s);
        settle(&mut s, Molly::sync_copy_back);
        s.defer_jobs();
        let mut rt = rune::Runtime::new(s, crate::shell::view, (1100.0, 700.0), rune::Env::new(false, 1.0));
        rt.poll = Some(|s, _, tx| crate::second_press::tick(s, tx));
        let pass = |rt: &mut rune::Runtime<Molly>, frames: usize| {
            for _ in 0..frames {
                rt.frame(1.0 / 60.0);
            }
        };
        pass(&mut rt, 60);
        let (x, y) = rt.find("copy-back").unwrap();
        for wait in [0, 60] {
            rt.pointer_down(x, y);
            pass(&mut rt, 4);
            rt.pointer_up(x, y);
            rt.frame(0.0);
            rt.update(|s, _| {
                s.finish_jobs();
                s.defer_jobs();
            });
            pass(&mut rt, 6 + wait);
        }
        assert!(matches!(now(&rt.state), Some((1, Now::Added))));
        assert_eq!(r.read("project/a.txt"), "two\n");
        // A press of its own takes it back.
        rt.pointer_down(x, y);
        pass(&mut rt, 4);
        rt.pointer_up(x, y);
        rt.frame(0.0);
        rt.update(|s, _| {
            s.finish_first_job();
            // The reads that follow are still under way.
            s.defer_jobs();
        });
        assert_eq!(r.read("project/a.txt"), "one\n");
        pass(&mut rt, 2);
        let focused = rt.elements().into_iter().find(|e| e.focused).and_then(|e| e.key);
        assert_eq!(focused.as_deref(), Some("copy-back"), "the keyboard stays on the button");
    }

    #[test]
    fn a_clash_offers_the_agent_and_forgets_it_once_asked() {
        let r = Repo::new("ask");
        r.write("copy/a.txt", "from the chat\n");
        r.write("project/a.txt", "from the project\n");
        r.save("project", "Meanwhile");
        let mut s = app(&r);
        settle(&mut s, Molly::sync_copy_back);
        settle(&mut s, Molly::add_copy);
        settle(&mut s, Molly::read_copy);
        assert!(s.toast.is_none(), "the line over the box says it");
        assert_eq!(s.copy_back.clash[&1], ["a.txt"]);
        s.ask_to_combine(1);
        assert!(s.copy_back.clash.is_empty());
        let asked = s.threads[0].items.iter().any(|i| matches!(i, crate::thread::Item::User { text, .. } if text.contains("Merge `main`") && text.contains("`a.txt`")));
        assert!(asked);
    }

    #[test]
    fn it_can_be_reached_at_every_width() {
        for width in [420.0, 700.0, 1240.0] {
            let mut s = crate::tests::hermetic();
            scene(&mut s, false);
            let mut rt = rune::Runtime::new(s, crate::shell::view, (width, 780.0), rune::Env::new(true, 1.0));
            rt.frame(0.0);
            rt.settle_all();
            let rect = |rt: &rune::Runtime<Molly>, key: &str| {
                rt.elements().into_iter().find(|e| e.key.as_deref() == Some(key)).map(|e| e.rect)
            };
            let (before, add) = (rect(&rt, "composer-add").unwrap(), rect(&rt, "copy-back").unwrap());
            let send = rect(&rt, "composer-send").unwrap();
            let next = rect(&rt, "permission").or_else(|| rect(&rt, "composer-model")).unwrap();
            assert!(
                before[0] + before[2] <= add[0] && add[0] + add[2] <= next[0] && send[0] + send[2] <= width,
                "{width}: {add:?} {next:?} {send:?}"
            );
            assert!(rect(&rt, "composer-env").is_none(), "one place says it");
            // Where the chat works is behind the plus meanwhile.
            crate::tests::click(&mut rt, "composer-add");
            assert!(rect(&rt, "composer-env").is_some(), "{width}");
        }
    }

    #[test]
    fn a_clash_has_a_line_of_its_own_at_every_width() {
        for width in [420.0, 700.0, 1240.0] {
            let mut s = crate::tests::hermetic();
            scene(&mut s, true);
            let mut rt = rune::Runtime::new(s, crate::shell::view, (width, 780.0), rune::Env::new(true, 1.0));
            rt.frame(0.0);
            rt.settle_all();
            let rect = |key: &str| rt.elements().into_iter().find(|e| e.key.as_deref() == Some(key)).map(|e| e.rect);
            let (line, ask) = (rect("copy-line").unwrap(), rect("copy-combine").unwrap());
            assert!(line[0] < ask[0] && ask[0] + ask[2] <= line[0] + line[2] + 0.5, "{width}: {line:?} {ask:?}");
            assert!(rect("copy-back").is_none());
        }
    }
}
