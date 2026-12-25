//! Discarding one change, or one file, from the Changes tab. What's there is saved first, as a
//! checkpoint is, so Undo (⌘Z) brings it back, whatever else has changed in the file since.
//! Only the files a discard is about are read or written, so its cost doesn't grow with the
//! project.

use std::ops::Range;

use super::*;
use rune_kit::diff::{FileDiff, FileStatus, LineKind, change_lines};

/// Discards older than this many keep no copy: there's no Undo for them any more.
const KEPT: usize = 200;

/// One run of changed lines as it was on screen.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct Change {
    /// The numbers its first removed and first added line have, or would have.
    at: (u32, u32),
    /// Each line, whether it was added, and its words without a line ending.
    lines: Vec<(bool, String)>,
}

impl Change {
    /// The change around line `line` of `file`'s hunk `hunk`.
    pub(crate) fn of(file: &FileDiff, hunk: usize, line: usize) -> Option<Change> {
        use rune_kit::diff::Side;
        let hunk = file.hunks.get(hunk)?;
        let run = change_lines(hunk, line);
        if run.is_empty() {
            return None;
        }
        let before = |side| hunk.lines[..run.start].iter().filter(|l| l.number(side).is_some()).count() as u32;
        let at = (hunk.first(Side::Old) + before(Side::Old), hunk.first(Side::New) + before(Side::New));
        let lines = hunk.lines[run].iter().map(|l| (l.kind == LineKind::Added, l.text.clone())).collect();
        Some(Change { at, lines })
    }
}

/// What to discard: a whole file, or one change in it.
#[derive(Clone, Debug)]
pub(crate) struct Discard {
    /// The folder Changes shows, and the checkpoint it's compared with (`None`: the last commit).
    pub(super) dir: String,
    pub(super) base: Option<String>,
    /// The file's path, and the one it had before a move, from the repository's root.
    pub(super) path: String,
    pub(super) old_path: Option<String>,
    pub(super) change: Option<Change>,
}

/// A discard that can be brought back.
#[derive(Clone, Debug, PartialEq)]
pub struct Discarded {
    top: String,
    before: String,
    after: String,
    /// What was staged, when the discard changed that too.
    staged: Option<String>,
    paths: Vec<String>,
    /// Those the outer repository tracked, which may be in a repository of their own.
    tracked: Vec<String>,
}

/// Which of `paths` are files that `top`'s repository tracks: staged, or in the last commit.
fn tracked(top: &str, paths: &[String]) -> Vec<String> {
    let list = |args: &[&str]| {
        let args: Vec<&str> = args.iter().copied().chain(paths.iter().map(String::as_str)).collect();
        git(top, &args).unwrap_or_default()
    };
    let known = list(&["--literal-pathspecs", "ls-files", "--stage", "-z", "--"])
        + &list(&["--literal-pathspecs", "ls-tree", "-z", "HEAD", "--"]);
    // A folder is `040000`, and a repository `160000`.
    let files: HashSet<&str> = known
        .split('\0')
        .filter(|e| e.starts_with("10") || e.starts_with("12"))
        .filter_map(|e| Some(e.split_once('\t')?.1))
        .collect();
    paths.iter().filter(|p| files.contains(p.as_str())).cloned().collect()
}

/// `paths` as they are on disk now, over what's staged for everything else, as a tree.
/// A path Git ignores is read too, so nothing is discarded without a copy.
fn tree_with(top: &str, paths: &[String]) -> Result<String, String> {
    let idx = TempIndex::new(Some(top))?;
    let there = |p: &&String| Path::new(top).join(p).symlink_metadata().is_ok_and(|m| !m.is_dir());
    let (here, gone): (Vec<&String>, Vec<&String>) = paths.iter().partition(there);
    // Gone first: a folder's old files make way for a file with its name.
    for (list, how) in [(gone, "--force-remove"), (here, "--add")] {
        if !list.is_empty() {
            let mut args = vec!["update-index", how];
            if how == "--add" {
                args.push("--replace");
            }
            args.extend(["-z", "--stdin"]);
            git_with(Path::new(top), &args, Some(&idx.path), Some(&nul_list(&list)))?;
        }
    }
    // A conflict leaves several versions of a file staged, which no tree can hold.
    let conflicts = git_with(Path::new(top), &["ls-files", "--unmerged", "-z"], Some(&idx.path), None)?;
    if !conflicts.is_empty() {
        let mut stuck: Vec<&str> = conflicts.split('\0').filter_map(|e| Some(e.split_once('\t')?.1)).collect();
        stuck.dedup();
        git_with(
            Path::new(top),
            &["update-index", "--force-remove", "-z", "--stdin"],
            Some(&idx.path),
            Some(&nul_list(&stuck)),
        )?;
        let back: Vec<&str> = stuck.into_iter().filter(|p| there(&&(*p).to_owned())).collect();
        git_with(Path::new(top), &["update-index", "--add", "-z", "--stdin"], Some(&idx.path), Some(&nul_list(&back)))?;
    }
    Ok(git_with(Path::new(top), &["write-tree"], Some(&idx.path), None)?.trim().to_owned())
}

/// Whether `paths` are still as `tree` has them. Asked right before they're written: something else
/// may be writing them too, and what came since has no copy.
pub(super) fn still(dir: &str, tree: &str, paths: &[String]) -> Result<bool, String> {
    let top = toplevel(dir)?.to_string_lossy().into_owned();
    Ok(differing(&top, tree, &tree_with(&top, paths)?, paths)?.is_empty())
}

/// The tree a diff was read against.
fn base_tree(top: &str, base: Option<&str>) -> Result<String, String> {
    match base {
        Some(commit) => {
            exists(top, commit)?;
            Ok(commit.to_owned())
        }
        None => match git(top, &["rev-parse", "-q", "--verify", "HEAD^{tree}"]) {
            Ok(tree) => Ok(tree.trim().to_owned()),
            // Before the first commit there's nothing to compare with.
            Err(_) => git_with(Path::new(top), &["mktree"], None, Some(b"")).map(|t| t.trim().to_owned()),
        },
    }
}

fn differing(top: &str, from: &str, to: &str, paths: &[String]) -> Result<Vec<(bool, String)>, String> {
    Ok(changed(top, from, to)?.into_iter().filter(|(_, p)| paths.contains(p)).collect())
}

/// A patch from tree `from` to tree `to` for `paths`, byte for byte.
fn patch(top: &str, from: &str, to: &str, paths: &[String], binary: bool, moved: bool) -> Result<Vec<u8>, String> {
    let mut cmd = crate::agent::git_command();
    cmd.args([
        "-c",
        "diff.suppressBlankEmpty=false",
        "--literal-pathspecs",
        "diff",
        "--no-color",
        "--no-ext-diff",
        "--no-textconv",
        if moved { "-M" } else { "--no-renames" },
        "--no-relative",
        "--src-prefix=a/",
        "--dst-prefix=b/",
        "-U3",
    ]);
    if binary {
        cmd.arg("--binary");
    }
    cmd.args([from, to, "--"]).args(paths).current_dir(top).env("GIT_OPTIONAL_LOCKS", "0").env_remove("GIT_INDEX_FILE");
    let out = crate::git_process::run(&mut cmd)?;
    if out.status.success() { Ok(out.stdout) } else { Err("Couldn’t read the Git patch.".into()) }
}

/// From a one-file patch, the patch holding only `wanted`: the file's other changes become
/// unchanged lines, so taking it out leaves them alone. `None` when the change isn't there, or is
/// there more than once and none is where it was on screen.
fn only(patch: &[u8], wanted: &Change) -> Option<Vec<u8>> {
    let mut lines = patch.split_inclusive(|b| *b == b'\n').peekable();
    let mut head = Vec::new();
    while let Some(line) = lines.next_if(|l| !l.starts_with(b"@@ ")) {
        // Taken out of the file where it is now, whatever it was called before.
        if let Some(rest) = line.strip_prefix(b"+++ ") {
            let at = usize::from(rest.starts_with(b"\""));
            head.extend_from_slice(b"--- ");
            head.extend_from_slice(&rest[..at]);
            head.push(b'a');
            head.extend_from_slice(&rest[at + 1..]);
            head.extend_from_slice(line);
        }
    }
    // Each hunk: where it starts on both sides, and its lines, each with a `\ No newline` after it.
    struct Hunk<'a> {
        at: (u32, u32),
        lines: Vec<(u8, Vec<&'a [u8]>)>,
    }
    let mut hunks: Vec<Hunk> = Vec::new();
    for line in lines {
        if let Some(rest) = line.strip_prefix(b"@@ ") {
            let mut sides = rest.split(|b| *b == b' ').take(2).map(|side| {
                let mut n = std::str::from_utf8(&side[1..]).ok()?.split(',').map(|n| n.parse::<u32>().ok());
                let (start, count) = (n.next()??, n.next().unwrap_or(Some(1))?);
                Some(if count == 0 { start + 1 } else { start.max(1) })
            });
            hunks.push(Hunk { at: (sides.next()??, sides.next()??), lines: Vec::new() });
        } else if line.first() == Some(&b'\\') {
            hunks.last_mut()?.lines.last_mut()?.1.push(line);
        } else {
            let kind = *line.first().filter(|b| b" +-".contains(b))?;
            hunks.last_mut()?.lines.push((kind, vec![line]));
        }
    }
    let same = |line: &(u8, Vec<&[u8]>), (added, said): &(bool, String)| {
        let text = &line.1[0][1..];
        let text = text.strip_suffix(b"\n").unwrap_or(text);
        let text = text.strip_suffix(b"\r").unwrap_or(text);
        (line.0 == b'+') == *added && String::from_utf8_lossy(text) == said.strip_suffix('\r').unwrap_or(said)
    };
    let mut found: Vec<(usize, Range<usize>, (u32, u32))> = Vec::new();
    for (h, hunk) in hunks.iter().enumerate() {
        let (mut at, mut i) = (hunk.at, 0);
        while i < hunk.lines.len() {
            if hunk.lines[i].0 == b' ' {
                at = (at.0 + 1, at.1 + 1);
                i += 1;
                continue;
            }
            let end = hunk.lines[i..].iter().position(|l| l.0 == b' ').map_or(hunk.lines.len(), |n| i + n);
            let run = &hunk.lines[i..end];
            if run.len() == wanted.lines.len() && run.iter().zip(&wanted.lines).all(|(l, w)| same(l, w)) {
                found.push((h, i..end, at));
            }
            let added = run.iter().filter(|l| l.0 == b'+').count() as u32;
            at = (at.0 + run.len() as u32 - added, at.1 + added);
            i = end;
        }
    }
    let one = found.iter().find(|(_, _, at)| *at == wanted.at).or(match found.as_slice() {
        [one] => Some(one),
        _ => None,
    })?;
    let (hunk, run) = (&hunks[one.0], &one.1);
    let (mut body, mut old, mut new) = (Vec::new(), 0, 0);
    for (i, (kind, parts)) in hunk.lines.iter().enumerate() {
        let kind = match kind {
            _ if run.contains(&i) => *kind,
            // Another change stays: what it added is simply there, what it removed is not.
            b'-' => continue,
            _ => b' ',
        };
        old += u32::from(kind != b'+');
        new += u32::from(kind != b'-');
        body.push(kind);
        body.extend_from_slice(&parts[0][1..]);
        for rest in &parts[1..] {
            body.extend_from_slice(rest);
        }
    }
    let start = |count: u32| if count == 0 { hunk.at.1 - 1 } else { hunk.at.1 };
    head.extend(format!("@@ -{},{old} +{},{new} @@\n", start(old), start(new)).bytes());
    head.extend(body);
    Some(head)
}

/// Discards `d`, saving what was there under `prefix` first.
pub(super) fn discard(d: &Discard, prefix: &str) -> Result<Discarded, String> {
    let top = toplevel(&d.dir)?.to_string_lossy().into_owned();
    let paths: Vec<String> = std::iter::once(&d.path)
        .chain(d.old_path.as_ref().filter(|old| **old != d.path && d.change.is_none()))
        .cloned()
        .collect();
    // Its files are in its own Git, so there would be no copy of them here to bring back.
    // A file this repository tracks is brought back from here, whatever else is around it.
    let tracked = tracked(&top, &paths);
    let own = || match paths.iter().find_map(|p| in_repository(Path::new(&top), p, &tracked)) {
        Some(repository) => Err(format!(
            "{} is a repository of its own. Discard its changes there.",
            quote(repository.trim_end_matches('/'))
        )),
        None => Ok(()),
    };
    own()?;
    let base = base_tree(&top, d.base.as_deref())?;
    let now = tree_with(&top, &paths)?;
    let gone = || format!("{} changed since it was shown.", quote(&d.path));
    let to_base = differing(&top, &now, &base, &paths)?;
    if to_base.is_empty() {
        return Err(gone());
    }
    // What was staged of it, to stage again with Undo. A change leaves what was staged apart from
    // the file alone.
    let staged = d
        .base
        .is_none()
        .then(|| git(&top, &["write-tree"]).ok())
        .flatten()
        .map(|t| t.trim().to_owned())
        .filter(|staged| d.change.is_none() || differing(&top, staged, &now, &paths).is_ok_and(|d| d.is_empty()))
        .filter(|staged| differing(&top, staged, &base, &paths).is_ok_and(|d| !d.is_empty()));
    let before = save(&top, prefix, &now)?;
    if !still(&top, &now, &paths)? {
        return Err(gone());
    }
    let done = match &d.change {
        None => apply(&top, &base, &to_base, &tracked).map_err(|e| taken(&top, &d.path).unwrap_or(e)),
        Some(change) => {
            let both: Vec<String> = d.old_path.iter().chain(&paths).cloned().collect();
            let one = only(&patch(&top, &base, &now, &both, false, d.old_path.is_some())?, change).ok_or_else(gone)?;
            own()?;
            git_with(Path::new(&top), &["apply", "-R", "--whitespace=nowarn", "-"], None, Some(&one))
                .map(|_| ())
                .map_err(|_| gone())
        }
    };
    // Even one that stopped partway can be taken back.
    let after = tree_with(&top, &paths)?;
    if let Err(e) = done {
        // Only what this wrote is put back. Git takes a change whole or not at all, and a file that
        // is neither as it was nor as it was to be has something newer in it.
        if d.change.is_none() {
            let newer = differing(&top, &after, &base, &paths)?;
            let ours: Vec<_> = differing(&top, &after, &now, &paths)?
                .into_iter()
                .filter(|(_, p)| !newer.iter().any(|(_, n)| n == p))
                .collect();
            if !ours.is_empty() {
                apply(&top, &now, &ours, &tracked)?;
            }
        }
        return Err(e);
    }
    // A discarded change that was staged would otherwise go into the next commit.
    let staged = match staged {
        Some(tree) => {
            stage(&top, &base, &paths);
            Some(save(&top, prefix, &tree)?)
        }
        None => None,
    };
    let after = save(&top, prefix, &after)?;
    prune(&top, prefix);
    Ok(Discarded { top, before, after, staged, paths, tracked })
}

/// What to say when something new, which Changes shows too, is where a deleted file was.
fn taken(top: &str, path: &str) -> Option<String> {
    let mut args = vec!["--literal-pathspecs", "ls-files", "--cached", "--others", "--exclude-standard", "-z", "--"];
    args.extend(Path::new(path).ancestors().filter_map(Path::to_str).filter(|p| !p.is_empty()));
    let listed = git(top, &args).ok()?;
    let other = listed.split('\0').find(|p| {
        *p != path
            && Path::new(top).join(p).symlink_metadata().is_ok_and(|m| !m.is_dir())
            && (within(p, path) || within(path, p))
    })?;
    Some(format!("{} is in its place now. Discard that first.", quote(other)))
}

/// Stages `paths` as `tree` has them. Best effort: another Git command may hold the index.
fn stage(top: &str, tree: &str, paths: &[String]) {
    let mut args = vec!["--literal-pathspecs", "reset", "-q", tree, "--"];
    args.extend(paths.iter().map(String::as_str));
    let _ = git(top, &args);
}

/// Brings a discard back. A file that changed since keeps those changes too, where they don't
/// touch the same lines.
fn bring_back(d: &Discarded) -> Result<(), String> {
    exists(&d.top, &d.before)?;
    exists(&d.top, &d.after)?;
    let own = || match d.paths.iter().find(|p| in_repository(Path::new(&d.top), p, &d.tracked).is_some()) {
        Some(path) => Err(format!("{} changed in the same place since.", quote(path))),
        None => Ok(()),
    };
    own()?;
    let now = tree_with(&d.top, &d.paths)?;
    if differing(&d.top, &now, &d.after, &d.paths)?.is_empty() {
        let changes = differing(&d.top, &now, &d.before, &d.paths)?;
        if !still(&d.top, &now, &d.paths)? {
            return Err(format!("{} is being changed right now.", quote(&d.paths[0])));
        }
        apply(&d.top, &d.before, &changes, &d.tracked)?;
        if let Some(staged) = &d.staged {
            stage(&d.top, staged, &d.paths);
        }
        return Ok(());
    }
    let patch = patch(&d.top, &d.after, &d.before, &d.paths, true, false)?;
    own()?;
    git_with(Path::new(&d.top), &["apply", "--whitespace=nowarn", "-"], None, Some(&patch))
        .map(|_| ())
        .map_err(|_| format!("{} changed in the same place since.", quote(&d.paths[0])))
}

/// Drops the copies of discards too old to undo.
fn prune(top: &str, prefix: &str) {
    let Ok(refs) = git(top, &["for-each-ref", "--sort=-creatordate", "--format=%(refname)", &format!("{prefix}/")])
    else {
        return;
    };
    let script: String = refs.lines().skip(KEPT).map(|r| format!("delete {r}\n")).collect();
    if !script.is_empty() {
        let _ = git_with(Path::new(top), &["update-ref", "--stdin"], None, Some(script.as_bytes()));
    }
}

/// Presses closer than this many seconds are one: a double click, or a held key.
const APART: f64 = 0.5;

/// Whether a press now, by the window's clock ([`rune::Tx::clock`]), is one of its own, and not the
/// rest of a double click that began on what was here before. `last` is when the one before it came.
pub(crate) fn on_its_own(last: &mut Option<f64>, now: f64) -> bool {
    last.replace(now).is_none_or(|last| now - last >= APART)
}

/// A file's own name, for a sentence.
fn name(path: &str) -> &str {
    path.rsplit('/').next().unwrap_or(path)
}

/// Changes just after one was discarded, for `--scene`.
pub(crate) fn scene(s: &mut Molly) {
    crate::review_scene::scene(s);
    let paths = vec!["src/cart/totals.ts".to_owned()];
    s.remember_undo(crate::chat_org::Undo::Discard(Box::new(Discarded {
        top: String::new(),
        before: String::new(),
        after: String::new(),
        staged: None,
        paths,
        tracked: Vec::new(),
    })));
    s.checkpoints.undo_here = true;
}

impl Molly {
    /// Whether one change of this file can be discarded by itself. An added or deleted file is
    /// one change: the key on its head discards it.
    pub(crate) fn has_parts(&self, file: usize) -> bool {
        self.rail_diffs
            .files()
            .get(file)
            .is_some_and(|f| matches!(f.status, FileStatus::Modified | FileStatus::Renamed) && !f.binary)
    }

    /// A press on a key that discards. What it discards goes, and what comes next slides under the
    /// pointer, so the rest of a double click or a held key does nothing.
    pub(crate) fn press_discard(&mut self, file: usize, line: Option<(usize, usize)>, now: f64) {
        if on_its_own(&mut self.checkpoints.discard_pressed, now) {
            self.discard_change(file, line);
        }
    }

    /// Discards a file's changes, or the one change around a line of it (its hunk, and its index
    /// there).
    pub(crate) fn discard_change(&mut self, file: usize, line: Option<(usize, usize)>) {
        let Some(f) = self.rail_diffs.files().get(file) else { return };
        let change = match line {
            None => None,
            Some((hunk, line)) => match Change::of(f, hunk, line) {
                Some(c) => Some(c),
                None => return,
            },
        };
        let Some(dir) = self.auto_refresh.root.clone() else { return };
        let old_path = f.old_path.clone().filter(|_| f.status == FileStatus::Renamed);
        self.checkpoints.discards.push_back(Discard {
            dir,
            base: self.checkpoints.shown.clone(),
            path: f.path().to_owned(),
            old_path,
            change,
        });
        self.discard_next();
    }

    /// Starts the next discard asked for, once the one before it is done.
    pub(super) fn discard_next(&mut self) {
        if self.checkpoints.discarding {
            return;
        }
        let Some(d) = self.checkpoints.discards.pop_front() else { return };
        if self.folder_busy(&d.dir) {
            self.checkpoints.discards.clear();
            self.notify("Wait for the agent to finish, then discard the change.");
            return;
        }
        self.checkpoints.discarding = true;
        self.checkpoints.restoring = Some(d.dir.clone());
        let prefix = self.discard_prefix();
        let started = self.try_spawn_job(move || {
            let done = discard(&d, &prefix);
            Box::new(move |s: &mut Molly| {
                match done {
                    Ok(back) => {
                        let what = if d.change.is_some() { "a change in" } else { "the changes to" };
                        let (undo, words) = (
                            crate::chat_org::Undo::Discard(Box::new(back)),
                            format!("Discarded {what} {}", name(&d.path)),
                        );
                        if s.changes_visible() {
                            // The change goes in plain sight, and its Undo is in the same head.
                            s.remember_undo(undo);
                            // An Undo still showing would now take back this instead of what it names.
                            if s.toast.as_ref().is_some_and(|t| t.undo) {
                                s.toast = None;
                            }
                            s.checkpoints.undo_here = true;
                            s.say(words);
                        } else {
                            s.push_undo(undo, words);
                        }
                    }
                    Err(e) => s.notify(format!("Couldn’t discard it. {e}")),
                }
                s.discard_done();
            })
        });
        if !started {
            self.discard_unstarted();
        }
    }

    fn discard_unstarted(&mut self) {
        self.checkpoints.discards.clear();
        self.checkpoints.discarding = false;
        self.restoring_done();
        self.notify("Molly couldn't start a background task.");
    }

    fn discard_done(&mut self) {
        self.checkpoints.discarding = false;
        self.restoring_done();
        self.refresh_rail_diff();
        self.discard_next();
    }

    /// The file whose discard ⌘Z brings back now, while its Undo shows in the head of Changes.
    pub(crate) fn discard_to_undo(&self) -> Option<&str> {
        match self.undo_stack.last() {
            Some(crate::chat_org::Undo::Discard(back)) if self.checkpoints.undo_here => Some(name(&back.paths[0])),
            _ => None,
        }
    }

    /// ⌘Z after a discard.
    pub(crate) fn bring_back(&mut self, back: Discarded) {
        if self.folder_busy(&back.top) {
            self.remember_undo(crate::chat_org::Undo::Discard(Box::new(back)));
            self.notify("Wait for the agent to finish, then undo the discard.");
            return;
        }
        self.checkpoints.discarding = true;
        self.checkpoints.restoring = Some(back.top.clone());
        let started = self.try_spawn_job(move || {
            let done = bring_back(&back);
            Box::new(move |s: &mut Molly| {
                match done {
                    Ok(()) => s.say(format!("Brought back {}", name(&back.paths[0]))),
                    Err(e) => {
                        s.notify(format!("Couldn’t bring it back. {e}"));
                        s.remember_undo(crate::chat_org::Undo::Discard(Box::new(back)));
                    }
                }
                s.discard_done();
            })
        });
        if !started {
            self.discard_unstarted();
        }
    }

    /// Whether files under `dir` are being worked on: by an agent, or by a restore.
    fn folder_busy(&self, dir: &str) -> bool {
        self.checkpoints.restoring.is_some()
            || self.threads.iter().any(|t| {
                (self.agents.is_running(t.id) || t.preparing.is_some())
                    && t.cwd.as_deref().is_some_and(|c| overlaps(c, dir))
            })
    }
}

#[cfg(test)]
#[path = "discard_tests.rs"]
mod tests;
