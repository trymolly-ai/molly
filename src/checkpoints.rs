//! Per-turn checkpoints. Before a turn starts, the chat's folder (its worktree, else its
//! project) is saved as a commit under `refs/molly/checkpoints/<store>/<thread>/<commit>`,
//! written through a temporary index, so the user's index, HEAD, branch and stash never change.
//! Each message keeps its checkpoint and the folder it was taken in. The Changes tab can show
//! what changed since the latest one, and a message's Restore files puts that folder's files
//! back as they were before it, after saving the current state, with Undo.
//!
//! Every git call here covers the chat's folder only (`-- .`), so a project inside a larger
//! repository never snapshots or restores files outside it.
//!
//! A repository inside the folder (a submodule, or one the agent made) is recorded only by its
//! commit, as Git does. Its files have no copy here, so a restore leaves it alone and says so.

use std::collections::{HashMap, HashSet};
use std::ffi::OsString;
use std::fs::File;
use std::io::{self, Read as _};
use std::path::{Path, PathBuf};

use self::adding::Allow;
use crate::state::{Molly, Toast};
use crate::thread::{
    Checkpoint, Item, NoticeAction, Prompt, Thread, Touched, title_from_prompt, with_context, with_pictures,
};

pub(crate) mod adding;
pub(crate) mod cut_off;
pub(crate) mod discard;

const REF_ROOT: &str = "refs/molly/checkpoints";
/// How long a restore waits for its own note to be saved. It goes on without one after that.
const SAVE_WAIT: std::time::Duration = std::time::Duration::from_secs(2);

enum CheckpointFailureChoice {
    Retry,
    Bypass,
    Discard,
}

fn discard_checkpoint_user_message(t: &mut Thread, prompt: &Prompt, notice: usize) {
    let before = &t.items[..notice];
    let item = match prompt.checkpoint_message {
        Some(ordinal) => before
            .iter()
            .enumerate()
            .filter(|(_, item)| matches!(item, Item::User { .. }))
            .nth(ordinal)
            .map(|(index, _)| index),
        None if prompt.workflow => t
            .workflow
            .as_ref()
            .map(|w| w.start)
            .filter(|&index| matches!(before.get(index), Some(Item::User { text, .. }) if *text == prompt.text)),
        None => before.iter().rposition(|item| {
            matches!(item, Item::User { text, attachments, context, .. }
            if with_pictures(attachments, context) == prompt.files && with_context(text, context) == prompt.text)
        }),
    };
    let Some(index) = item else {
        t.notice("Message discarded. It wasn’t sent.", false);
        return;
    };
    let ordinal = before[..index].iter().filter(|item| matches!(item, Item::User { .. })).count();
    let is_other_message = |p: &Prompt| p.checkpoint_message != Some(ordinal) && p.provider_message != Some(ordinal);
    t.held.retain(is_other_message);
    t.queued.retain(is_other_message);
    if t.items[index + 1..]
        .iter()
        .take_while(|item| !matches!(item, Item::User { .. }))
        .any(|item| matches!(item, Item::Assistant { .. } | Item::Thought { .. } | Item::Tool { .. }))
    {
        t.notice("Retry discarded. The original message was kept.", false);
        return;
    }
    let Item::User { text, .. } = &t.items[index] else { unreachable!() };
    let retitle = t.title == title_from_prompt(text);
    // Keep timeline indices stable; only the ordinals that count user messages change.
    t.items[index] = Item::Notice { text: "Message discarded. It wasn’t sent.".into(), error: false, action: None };
    for prompt in t.held.iter_mut().chain(&mut t.queued) {
        for position in [&mut prompt.checkpoint_message, &mut prompt.provider_message] {
            if let Some(current) = position.as_mut().filter(|n| **n > ordinal) {
                *current -= 1;
            }
        }
    }
    let mut newer = 0;
    for item in &mut t.items[index + 1..] {
        match item {
            Item::User { .. } => newer += 1,
            Item::Notice { action, .. } => match action {
                Some(NoticeAction::ProviderUnavailable { newer_messages }) if *newer_messages > newer => {
                    *newer_messages -= 1
                }
                Some(NoticeAction::ProviderUnavailable { newer_messages }) if *newer_messages == newer => {
                    *action = None
                }
                Some(NoticeAction::SendAgain) if newer == 0 => *action = None,
                _ => {}
            },
            _ => {}
        }
    }
    if retitle {
        t.title = title_from_prompt(
            t.items
                .iter()
                .find_map(|item| match item {
                    Item::User { text, .. } => Some(text.as_str()),
                    _ => None,
                })
                .unwrap_or_default(),
        );
    }
    t.touch();
}

#[derive(Default)]
pub struct Checkpoints {
    /// User messages (thread, item index) already checkpointed or tried, so a folder that isn't
    /// a repository isn't asked again when the same message is sent again.
    tried: HashSet<(usize, usize)>,
    /// What ends the checkpoint a chat's new turn waits for.
    saving: HashMap<usize, crate::git_process::Cancel>,
    /// Folders too large to save in the time there is. Later messages wait less, until Retry.
    too_large: HashSet<String>,
    /// The person picked "Last message" in the Changes tab (shown while the chat has a checkpoint).
    pub turn_scope: bool,
    /// The checkpoint the Changes tab's diffs were last read against (`None`: everything).
    pub(crate) shown: Option<String>,
    /// The last restore, for its toast's Undo. Dropped once a turn starts in its folder.
    undo: Option<Undo>,
    /// The folder a restore or Undo is rewriting right now.
    pub(crate) restoring: Option<String>,
    /// The same, saved: the next launch finishes what Molly was closed under.
    pub(crate) underway: Option<cut_off::Underway>,
    /// Those of other folders that still wait to be finished, saved too.
    pub(crate) unfinished: Vec<cut_off::Underway>,
    /// Git can't run right now, so they aren't tried again until the next message or launch.
    no_git: bool,
    /// Chats whose new turn waits for that to finish.
    pub(crate) waiting: Vec<usize>,
    /// Changes to discard after the one being discarded now.
    discards: std::collections::VecDeque<discard::Discard>,
    /// A discard, or bringing one back, is rewriting its files right now.
    discarding: bool,
    /// Undo for the last discard shows in the head of Changes, for as long as it stays open.
    pub(crate) undo_here: bool,
    /// When a discard was last asked for, by the window's clock.
    discard_pressed: Option<f64>,
}

impl Checkpoints {
    pub(crate) fn notice_removed(&mut self, thread_id: usize, index: usize) {
        self.tried = std::mem::take(&mut self.tried)
            .into_iter()
            .map(|(id, item)| (id, item - usize::from(id == thread_id && item > index)))
            .collect();
    }
}

struct Undo {
    thread: usize,
    dir: String,
    /// The folder as it was before the restore.
    before: String,
    /// What the restore left in `paths`; Undo goes ahead only while they still match it.
    expect: String,
    /// The files the restore changed (from the repository root); Undo touches only these.
    paths: Vec<String>,
    message: String,
    /// The timeline notice the restore added, removed again by Undo.
    notice: Option<String>,
}

/// What a restore did.
pub struct Restored {
    before: String,
    expect: String,
    paths: Vec<String>,
    /// Says which repositories inside the folder were left alone, if any differ.
    nested: Option<String>,
    /// It stopped partway with this error (Undo still puts back what it changed).
    error: Option<String>,
}

// ---------------------------------------------------------------------------------------------
// Git

fn git_with(dir: &Path, args: &[&str], index: Option<&Path>, input: Option<&[u8]>) -> Result<String, String> {
    run_git(dir, args, index, input).and_then(|(ok, out, err)| if ok { Ok(out) } else { Err(err) })
}

/// Runs git; returns whether it succeeded, its output and its first error line.
fn run_git(
    dir: &Path,
    args: &[&str],
    index: Option<&Path>,
    input: Option<&[u8]>,
) -> Result<(bool, String, String), String> {
    let mut cmd = git_in(dir, args, index);
    // Writing every file of a large project takes a while, and stopping there leaves half.
    let limit = if args.first() == Some(&"checkout-index") {
        crate::git_process::COPY_LIMIT
    } else {
        crate::git_process::TIMEOUT
    };
    let (deadline, began) = (std::time::Instant::now() + limit, std::time::SystemTime::now());
    let run = |cmd: &mut std::process::Command| crate::git_process::run_until(cmd, input, None, deadline);
    let out = match index {
        Some(index) if args.first() != Some(&"checkout-index") => over_again(index, || run(&mut cmd))?,
        _ => run(&mut cmd)?,
    };
    if index.is_none() && crate::git_process::crashed(out.status) {
        crate::git_process::unlock(dir, began);
    }
    Ok(said(&out))
}

/// Git that reads files into an `index` of Molly's own, which can start over when it crashed on
/// one that was being written. The crash leaves the index locked.
fn over_again(
    index: &Path,
    mut run: impl FnMut() -> Result<std::process::Output, String>,
) -> Result<std::process::Output, String> {
    let mut out = run()?;
    for _ in 1..crate::git_process::TRIES {
        if !crate::git_process::crashed(out.status) {
            break;
        }
        let _ = std::fs::remove_file(index_lock(index));
        out = run()?;
    }
    Ok(out)
}

fn git_in(dir: &Path, args: &[&str], index: Option<&Path>) -> std::process::Command {
    let mut cmd = crate::agent::git_command();
    // Line endings follow the repository's own setting, as `git checkout` does: on Windows,
    // where `core.autocrlf` is on by default, a file Git checked out with CRLF comes back CRLF.
    cmd.args(args)
        .current_dir(dir)
        // Reads never take the user's index lock.
        .env("GIT_OPTIONAL_LOCKS", "0")
        .env("LC_ALL", "C")
        // Checkpoints are Molly's own commits: they never need the person's identity.
        .env("GIT_AUTHOR_NAME", "Molly")
        .env("GIT_AUTHOR_EMAIL", "molly@localhost")
        .env("GIT_COMMITTER_NAME", "Molly")
        .env("GIT_COMMITTER_EMAIL", "molly@localhost");
    match index {
        Some(i) => cmd.env("GIT_INDEX_FILE", i),
        None => cmd.env_remove("GIT_INDEX_FILE"),
    };
    cmd
}

fn said(out: &std::process::Output) -> (bool, String, String) {
    let err = String::from_utf8_lossy(&out.stderr);
    let err = err.lines().find(|l| !l.trim().is_empty()).unwrap_or("git failed").trim();
    let err = crate::git_actions::no_sign_in(err);
    (out.status.success(), String::from_utf8_lossy(&out.stdout).into_owned(), err)
}

fn git(dir: &str, args: &[&str]) -> Result<String, String> {
    git_with(Path::new(dir), args, None, None)
}

/// Paths as git reads them from stdin with `-z`.
fn nul_list<S: AsRef<str>>(paths: &[S]) -> Vec<u8> {
    let mut list = Vec::new();
    for p in paths {
        list.extend_from_slice(p.as_ref().as_bytes());
        list.push(0);
    }
    list
}

fn index_lock(index: &Path) -> PathBuf {
    let mut lock = index.as_os_str().to_owned();
    lock.push(".lock");
    lock.into()
}

/// An index file of Molly's own, removed when dropped.
struct TempIndex {
    path: PathBuf,
    /// When the repository's own index was written and how long it is, if there is one.
    real: Option<(std::time::SystemTime, u64)>,
}

impl TempIndex {
    /// A fresh path (no file yet). With `dir`, a copy of that folder's real index, so `git add`
    /// reuses its file stats while still rechecking entries as new as the real index.
    fn new(dir: Option<&str>) -> Result<TempIndex, String> {
        static NEXT: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
        let n = NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        let path = std::env::temp_dir().join(format!("molly-index-{}-{n}", std::process::id()));
        let _ = std::fs::remove_file(&path);
        let mut idx = TempIndex { path, real: None };
        if let Some(dir) = dir {
            let real = git(dir, &["rev-parse", "--git-path", "index"])?;
            let real = Path::new(dir).join(crate::agent::git_path_line(&real));
            match File::open(&real) {
                Ok(mut source) => {
                    let (mtime, len) =
                        source.metadata().and_then(|m| Ok((m.modified()?, m.len()))).map_err(|e| e.to_string())?;
                    idx.real = Some((mtime, len));
                    let mut copy = File::create(&idx.path).map_err(|e| e.to_string())?;
                    io::copy(&mut source, &mut copy)
                        .and_then(|_| copy.set_modified(mtime))
                        .map_err(|e| e.to_string())?;
                }
                Err(e) if e.kind() == io::ErrorKind::NotFound => {}
                Err(e) => return Err(e.to_string()),
            }
        }
        Ok(idx)
    }
}

impl Drop for TempIndex {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.path);
        let _ = std::fs::remove_file(index_lock(&self.path));
    }
}

fn toplevel(dir: &str) -> Result<PathBuf, String> {
    Ok(PathBuf::from(crate::agent::git_path_line(&git(dir, &["rev-parse", "--show-toplevel"])?)))
}

/// The files `commit` holds under the folder, from the repository root.
fn tree_paths(dir: &str, commit: &str) -> Result<Vec<String>, String> {
    let out = git(dir, &["ls-tree", "-r", "-z", "--name-only", "--full-name", commit, "--", "."])?;
    Ok(out.split('\0').filter(|p| !p.is_empty()).map(str::to_owned).collect())
}

/// Whether `path` is `folder` or inside it (both from the repository root).
fn within(path: &str, folder: &str) -> bool {
    path.strip_prefix(folder).is_some_and(|rest| rest.is_empty() || rest.starts_with('/'))
}

/// Whether `folder` is a repository, or something keeps Molly from seeing that it isn't: Git takes a
/// folder whose `.git` it can't read for a plain one. An empty `.git`, or one with something else in
/// it, is no repository. One that Git is still making is.
fn has_git(folder: &Path) -> bool {
    let missing = |e: io::Error| matches!(e.kind(), io::ErrorKind::NotFound | io::ErrorKind::NotADirectory);
    let there = |path: &Path| path.symlink_metadata().map_or_else(|e| !missing(e), |_| true);
    let git = folder.join(".git");
    if !there(&git) {
        return false;
    }
    match git.metadata() {
        Ok(m) if m.is_dir() => ["HEAD", "objects", "refs"].iter().any(|part| there(&git.join(part))),
        Ok(m) if m.is_file() => {
            let mut start = Vec::new();
            let read = File::open(&git).and_then(|f| f.take(7).read_to_end(&mut start));
            read.is_err() || start == b"gitdir:"
        }
        // A link may lead to a drive that isn't there right now.
        _ => true,
    }
}

/// The repository of its own that `path` (from the repository root) is or is in right now. Git
/// doesn't always say: files the outer repository tracks stay plain files to it. A link to a
/// repository is only a link.
fn own_repository<'a>(top: &Path, path: &'a str) -> Option<&'a str> {
    in_repository(top, path, &[])
}

/// The same, where the folders above a file in `picked` don't count: the person chose that very file.
fn in_repository<'a>(top: &Path, path: &'a str, picked: &[String]) -> Option<&'a str> {
    let only_itself = picked.iter().any(|p| p == path);
    let own = |f: &&Path| *f != Path::new("") && has_git(&top.join(f)) && !top.join(f).is_symlink();
    let folders = Path::new(path).ancestors().take(if only_itself { 1 } else { usize::MAX }).filter(own);
    folders.last().and_then(Path::to_str)
}

/// Takes what's in a repository of its own out of `changes` and adds that to `nested`. Returns
/// whether it also took something from a folder that Molly can't look into, which may not be one.
fn set_aside(top: &Path, changes: &mut Vec<(bool, String)>, nested: &mut Vec<String>) -> bool {
    let mut unseen = false;
    changes.retain(|(_, path)| {
        let Some(repository) = own_repository(top, path) else { return true };
        if top.join(repository).join(".git").metadata().is_err() {
            unseen = true;
        } else if !nested.iter().any(|n| n == repository) {
            nested.push(repository.to_owned());
        }
        false
    });
    unseen
}

/// Records the repositories under the folder that have no commit yet, which `git add` refuses,
/// the way it records the others (their commit stands in as an empty file's id). Returns
/// whether there were any.
fn add_unborn(dir: &str, index: &Path) -> Result<bool, String> {
    let top = toplevel(dir)?;
    let new = git_with(
        Path::new(dir),
        &["ls-files", "--others", "--exclude-standard", "--full-name", "-z", "--", "."],
        Some(index),
        None,
    )?;
    let mut any = false;
    // Only a repository is listed as a folder.
    for path in new.split('\0').filter_map(|p| p.strip_suffix('/')) {
        if git_with(&top.join(path), &["rev-parse", "-q", "--verify", "HEAD^{commit}"], None, None).is_err() {
            let id = git_with(&top, &["hash-object", "--stdin"], None, Some(b""))?;
            let entry = format!("160000,{},{path}", id.trim());
            git_with(&top, &["update-index", "--add", "--replace", "--cacheinfo", &entry], Some(index), None)?;
            any = true;
        }
    }
    Ok(any)
}

/// The folder's files as they are now (tracked and untracked, ignored ones left out), as a
/// tree. `keep` (paths from the repository root) goes in even when ignored, if it's on disk, so
/// a restore never overwrites or deletes a file that has no copy.
fn write_tree(dir: &str, keep: &[String], allow: &Allow) -> Result<String, String> {
    let idx = adding::index_of(dir, allow)?;
    if !keep.is_empty() {
        let top = toplevel(dir)?;
        let staged = git_with(&top, &["ls-files", "--stage", "-z"], Some(&idx.path), None)?;
        let nested: Vec<&str> = staged
            .split('\0')
            .filter(|e| e.starts_with("160000 "))
            .filter_map(|e| Some(e.split_once('\t')?.1))
            .collect();
        // Git refuses the whole list over one path in a nested repository or behind a link.
        // A restore writes to neither.
        let behind_link =
            |p: &str| Path::new(p).ancestors().skip(1).any(|a| a != Path::new("") && top.join(a).is_symlink());
        let kept: Vec<&str> = keep
            .iter()
            .map(String::as_str)
            .filter(|p| top.join(p).symlink_metadata().is_ok_and(|m| !m.is_dir()))
            .filter(|p| !nested.iter().any(|n| within(p, n)) && !behind_link(p))
            .collect();
        // Of those, the ones git ignores (paths already in the index aren't listed).
        let (_, out, err) = run_git(&top, &["check-ignore", "--stdin", "-z"], Some(&idx.path), Some(&nul_list(&kept)))?;
        if err.starts_with("fatal:") {
            return Err(err);
        }
        let ignored: Vec<&str> = out.split('\0').filter(|p| !p.is_empty()).collect();
        if !ignored.is_empty() {
            let args = ["--literal-pathspecs", "add", "-f", "--pathspec-from-file=-", "--pathspec-file-nul"];
            allow.add(&top, &args, &idx.path, Some(&nul_list(&ignored)))?;
        }
    }
    Ok(git_with(Path::new(dir), &["write-tree"], Some(&idx.path), None)?.trim().to_owned())
}

/// Saves `tree` as a checkpoint commit (parent HEAD when there is one) under `prefix`, named by
/// its id so two saves never overwrite each other's ref. Returns the commit.
fn save(dir: &str, prefix: &str, tree: &str) -> Result<String, String> {
    let commit = commit(dir, tree)?;
    git(dir, &["update-ref", &format!("{prefix}/{commit}"), &commit])?;
    Ok(commit)
}

fn commit(dir: &str, tree: &str) -> Result<String, String> {
    let head = git(dir, &["rev-parse", "-q", "--verify", "HEAD^{commit}"]).ok().map(|h| h.trim().to_owned());
    let mut args = vec!["commit-tree", tree, "-m", "Molly checkpoint"];
    if let Some(h) = head.as_deref() {
        args.extend(["-p", h]);
    }
    Ok(git(dir, &args)?.trim().to_owned())
}

/// Saves the folder's files as a checkpoint and returns its commit. Errors when the folder
/// isn't in a Git repository.
pub fn snapshot(dir: &str, prefix: &str, allow: &Allow) -> Result<String, String> {
    save(dir, prefix, &write_tree(dir, &[], allow)?)
}

fn capture_checkpoint(dir: &str, prefix: &str, allow: &Allow) -> Result<Option<String>, String> {
    let folder = Path::new(dir);
    // Without Git nobody says that a folder isn't a repository.
    let no_git = || std::env::var_os("GIT_DIR").is_none() && git(dir, &["--version"]).is_err();
    let plain = |e: &str| {
        let said = e.starts_with("fatal: not a git repository (or any of the parent directories): .git");
        (said || no_git())
            && real_folder(folder, folder.canonicalize(), said).is_some_and(|dir| {
                dir.ancestors()
                    .all(|p| matches!(p.join(".git").symlink_metadata(), Err(e) if e.kind() == io::ErrorKind::NotFound))
            })
    };
    match snapshot(dir, prefix, allow) {
        Ok(commit) => Ok(Some(commit)),
        Err(e) if plain(&e) => Ok(None),
        Err(e) => Err(e),
    }
}

/// Where `dir` is with every link followed, which is what the system `said`. Some virtual drives on
/// Windows can't say: then it's `dir` as written, unless a link on the way could lead to a
/// repository that Git hasn't `looked` for.
fn real_folder(dir: &Path, said: io::Result<PathBuf>, looked: bool) -> Option<PathBuf> {
    let linked = || dir.ancestors().any(Path::is_symlink);
    said.ok().or_else(|| (dir.is_dir() && (looked || !linked())).then(|| dir.to_owned()))
}

fn exists(dir: &str, commit: &str) -> Result<(), String> {
    git(dir, &["cat-file", "-e", &format!("{commit}^{{commit}}")])
        .map(|_| ())
        .map_err(|_| "The checkpoint is gone.".to_owned())
}

/// A file longer than this isn't compared.
const COMPARED: u64 = 1024 * 1024;

/// What changed in the text file `path` since `commit`, or nothing when that can't be told: the
/// checkpoint doesn't have the file (a new or an ignored one), or it isn't plain text.
fn compare_file(dir: &str, commit: &str, path: &Path) -> Option<crate::thread::FileDiff> {
    let within = path.strip_prefix(dir).ok()?;
    if within.components().any(|c| !matches!(c, std::path::Component::Normal(_)))
        || std::fs::metadata(path).ok()?.len() > COMPARED
    {
        return None;
    }
    let name = within.to_str()?;
    let name = if cfg!(windows) { name.replace('\\', "/") } else { name.to_owned() };
    let before = format!("{commit}:./{name}");
    if git(dir, &["cat-file", "-s", &before]).ok()?.trim().parse::<u64>().ok()? > COMPARED {
        return None;
    }
    let old = git(dir, &["cat-file", "blob", &before]).ok()?;
    let new = std::fs::read_to_string(path).ok()?;
    // Git LFS keeps a note in the file's place.
    if old.contains(['\0', '\u{fffd}']) || new.contains('\0') || old.starts_with("version https://git-lfs") {
        return None;
    }
    let diff = crate::agent::diff::file_diff(&name, &old, &new);
    (diff.stats() != (0, 0)).then_some(diff)
}

/// More changed files than this say that something else happened, such as another branch checked out.
const TOUCHED: usize = 100;

/// The files under `dir` that differ from `commit`, by their path from `dir`, and when that was saved.
fn touched_since(dir: &str, commit: &str) -> Result<(u64, Vec<Touched>), String> {
    let saved = git(dir, &["show", "-s", "--format=%ct", commit])?.trim().parse().map_err(|_| "no time")?;
    let now = write_tree(dir, &[], &Allow::short())?;
    let out = git(
        dir,
        &[
            "diff",
            "--relative",
            "--raw",
            "--numstat",
            "--no-renames",
            "--no-ext-diff",
            "--no-textconv",
            "--ignore-submodules=none",
            "-z",
            commit,
            &now,
            "--",
            ".",
        ],
    )?;
    let mut files: Vec<Touched> = Vec::new();
    let mut parts = out.split('\0').filter(|p| !p.is_empty());
    while let Some(part) = parts.next() {
        // First `:<mode> <mode> <id> <id> <status>` and the path of each, then `<added>\t<removed>\t<path>`.
        if let Some(entry) = part.strip_prefix(':') {
            let Some(path) = parts.next() else { break };
            if entry.split(' ').take(2).any(|mode| mode == "160000") {
                continue;
            }
            files.push(Touched {
                path: path.to_owned(),
                lines: None,
                new: entry.ends_with('A'),
                gone: entry.ends_with('D'),
            });
        } else if let [added, removed, path] = part.splitn(3, '\t').collect::<Vec<_>>()[..]
            && let Some(file) = files.iter_mut().find(|f| f.path == path)
        {
            file.lines = added.parse().ok().zip(removed.parse().ok());
        }
    }
    Ok((saved, files))
}

/// The branch, and what changed in the folder since `commit`, as diff files.
pub(crate) fn read_turn(
    dir: &str,
    commit: &str,
    deadline: std::time::Instant,
) -> Result<(String, crate::patch_preview::Preview), String> {
    let branch = git(dir, &["rev-parse", "--abbrev-ref", "HEAD"]).map(|b| b.trim().to_owned()).unwrap_or_default();
    let now = write_tree(dir, &[], &Allow::short())?;
    let preview = crate::patch_preview::tracked(dir, &[commit, &now], &["."], deadline)?;
    Ok((branch, preview))
}

/// Files under the folder that differ from `from` to `to`, as (missing in `to`, path from the
/// repository root, whatever the user's `diff.relative`), then the nested repositories that
/// differ. Files in or in place of one of those aren't listed: neither side has all of them.
fn compare(dir: &str, from: &str, to: &str) -> Result<(Vec<(bool, String)>, Vec<String>), String> {
    let out = git(
        dir,
        &["diff", "--no-relative", "--raw", "--ignore-submodules=none", "--no-renames", "-z", from, to, "--", "."],
    )?;
    let mut parts = out.split('\0').filter(|p| !p.is_empty());
    let (mut files, mut nested) = (Vec::new(), Vec::new());
    // `:<mode> <mode> <id> <id> <status>`, then the path.
    while let (Some(entry), Some(path)) = (parts.next(), parts.next()) {
        if entry.trim_start_matches(':').split(' ').take(2).any(|mode| mode == "160000") {
            nested.push(path.to_owned());
        } else {
            files.push((entry.ends_with('D'), path.to_owned()));
        }
    }
    files.retain(|(_, p)| !nested.iter().any(|n| within(p, n) || within(n, p)));
    Ok((files, nested))
}

fn changed(dir: &str, from: &str, to: &str) -> Result<Vec<(bool, String)>, String> {
    compare(dir, from, to).map(|(files, _)| files)
}

/// What a restore says about the nested repositories it left alone.
fn left_alone(top: &Path, nested: &[String]) -> Option<String> {
    let (here, gone): (Vec<&str>, Vec<&str>) = nested.iter().map(String::as_str).partition(|n| has_git(&top.join(n)));
    let say = |paths: &[&str], one: &str, many: &str| match paths {
        [] => None,
        [path] => Some(format!("{path} {one}")),
        [path, rest @ ..] => Some(format!("{path} and {} more {many}", rest.len())),
    };
    let said: Vec<String> = [
        say(
            &here,
            "is its own Git repository, so it was left as it is.",
            "are their own Git repositories, so they were left as they are.",
        ),
        say(
            &gone,
            "was its own Git repository, so there’s no copy of its files to restore.",
            "were their own Git repositories, so there’s no copy of their files to restore.",
        ),
    ]
    .into_iter()
    .flatten()
    .collect();
    (!said.is_empty()).then(|| said.join(" "))
}

/// Makes `changes` on disk: files missing from `source` are removed, the rest written from it.
/// Nothing in a repository of its own is touched, whatever `changes` says, but for what's `picked`.
fn apply(dir: &str, source: &str, changes: &[(bool, String)], picked: &[String]) -> Result<(), String> {
    let top = toplevel(dir)?;
    let own = |path: &String| in_repository(&top, path, picked).is_some();
    if changes.iter().any(|(_, path)| own(path)) {
        return Err(WRITING.to_owned());
    }
    // Compared in one form: Windows writes a canonical path as `\\?\C:\…` and git as `C:/…`.
    let canon = |p: &Path| std::fs::canonicalize(p).unwrap_or_else(|_| p.to_path_buf());
    let (root, top_real) = (canon(Path::new(dir)), canon(&top));
    // Removals first, so a file can take the place of a folder that goes.
    for (_, path) in changes.iter().filter(|(gone, _)| *gone) {
        let full = top.join(path);
        // Asked again, since the ones before it can take a while.
        if own(path) {
            return Err(WRITING.to_owned());
        }
        if let Err(e) = std::fs::remove_file(&full)
            && e.kind() != io::ErrorKind::NotFound
        {
            return Err(format!("Couldn’t remove {}: {e}", quote(path)));
        }
        let mut parent = full.parent().map(canon);
        // Folders left empty go too, up to (never including) the chat's folder.
        while let Some(p) = parent.filter(|p| p.starts_with(&root) && *p != root && *p != top_real) {
            if std::fs::remove_dir(&p).is_err() {
                break;
            }
            parent = p.parent().map(Path::to_path_buf);
        }
    }
    // What's still in a file's place has no copy (ignored files, say), and git would delete it.
    let blocked = |p: &str| {
        top.join(p).symlink_metadata().is_ok_and(|m| m.is_dir())
            || Path::new(p)
                .ancestors()
                .skip(1)
                .any(|a| a != Path::new("") && top.join(a).symlink_metadata().is_ok_and(|m| !m.is_dir()))
    };
    let (blocked, wanted): (Vec<&str>, Vec<&str>) =
        changes.iter().filter(|(gone, _)| !gone).map(|(_, p)| p.as_str()).partition(|p| blocked(p));
    if !wanted.is_empty() {
        let idx = TempIndex::new(None)?;
        git_with(&top, &["read-tree", source], Some(&idx.path), None)?;
        if changes.iter().any(|(gone, path)| !gone && own(path)) {
            return Err(WRITING.to_owned());
        }
        git_with(&top, &["checkout-index", "-f", "-z", "--stdin"], Some(&idx.path), Some(&nul_list(&wanted)))?;
    }
    match blocked.first() {
        Some(path) => Err(format!("Files that Git ignores are in the way of {}.", quote(path))),
        None => Ok(()),
    }
}

/// Puts the folder's files back as they were in `target`; other ignored files stay. The
/// current state is saved under `prefix` first, for Undo. `None` when nothing differs.
pub fn restore(dir: &str, prefix: &str, target: &str) -> Result<Option<Restored>, String> {
    exists(dir, target)?;
    let now = write_tree(dir, &tree_paths(dir, target)?, &Allow::default())?;
    let (mut changes, mut nested) = compare(dir, &now, target)?;
    let top = toplevel(dir)?;
    let unseen = set_aside(&top, &mut changes, &mut nested).then(|| SOME_LEFT.to_owned());
    let nested = left_alone(&top, &nested);
    if changes.is_empty() {
        return Ok((nested.is_some() || unseen.is_some()).then(|| Restored {
            before: String::new(),
            expect: String::new(),
            paths: Vec::new(),
            nested,
            error: unseen,
        }));
    }
    let before = save(dir, prefix, &now)?;
    let paths: Vec<String> = changes.iter().map(|(_, p)| p.clone()).collect();
    if !discard::still(dir, &now, &paths)? {
        return Err(WRITING.to_owned());
    }
    git(dir, &["update-ref", &cut_off::mark(prefix), &before])?;
    let done = finish(dir, &before, target, &changes, paths, nested);
    let _ = git(dir, &["update-ref", "-d", &cut_off::mark(prefix)]);
    done.map(|done| Some(Restored { error: done.error.or(unseen), ..done }))
}

/// What going back says when something else writes the files in the same moment.
const WRITING: &str = "Its files are being changed right now.";

/// Writes `changes` from `target`, and says how `paths` differ from `before` after that.
fn finish(
    dir: &str,
    before: &str,
    target: &str,
    changes: &[(bool, String)],
    paths: Vec<String>,
    nested: Option<String>,
) -> Result<Restored, String> {
    let mut error = apply(dir, target, changes, &[]).err();
    let recorded = |e| {
        let why = error.as_deref().unwrap_or("Couldn’t verify the restore.");
        format!("{why} Couldn’t record the resulting files for Undo: {e} The pre-restore checkpoint is {before}.")
    };
    let expect = write_tree(dir, &paths, &Allow::default()).map_err(recorded)?;
    let intended: HashSet<&str> = paths.iter().map(String::as_str).collect();
    let mismatch = error.is_none()
        && changed(dir, &expect, target).map_err(recorded)?.iter().any(|(_, p)| intended.contains(p.as_str()));
    let paths = changed(dir, before, &expect)
        .map_err(recorded)?
        .into_iter()
        .map(|(_, p)| p)
        .filter(|p| intended.contains(p.as_str()))
        .collect();
    if mismatch {
        error = Some(SOME_LEFT.to_owned());
    }
    Ok(Restored { before: before.to_owned(), expect, paths, nested, error })
}

/// What going back says when it had to leave some files.
const SOME_LEFT: &str = "Some files still differ from the checkpoint.";

/// The files an Undo left where they are, since they're in what became a repository of its own, or
/// something else is in their place.
#[derive(Debug, Default, PartialEq)]
struct Left {
    paths: Vec<String>,
    /// What to say about that, if there are any.
    said: Option<String>,
}

impl Left {
    /// Takes those files out of `changes`.
    fn out_of(top: &Path, changes: &mut Vec<(bool, String)>) -> Left {
        let all = changes.clone();
        let mut nested = Vec::new();
        let unseen = set_aside(top, changes, &mut nested).then(|| "Couldn't restore every file.".to_owned());
        let said: Vec<String> = unseen.into_iter().chain(left_alone(top, &nested)).collect();
        let stay: HashSet<&String> = changes.iter().map(|(_, p)| p).collect();
        Left {
            paths: all.iter().map(|(_, p)| p).filter(|p| !stay.contains(p)).cloned().collect(),
            said: (!said.is_empty()).then(|| said.join(" ")),
        }
    }
}

/// What an Undo did.
#[derive(Debug, Default, PartialEq)]
struct Undone {
    /// Why not all is back. What's in `left` can still be undone then.
    error: Option<String>,
    left: Left,
}

/// Puts back the files a restore changed, only while they are still as it left them. Fails when
/// nothing was touched.
fn undo(dir: &str, prefix: &str, before: &str, expect: &str, paths: &[String]) -> Result<Undone, String> {
    put_back(dir, prefix, before, Some(expect), paths, false)
}

/// Whether something else is where the file `path` goes: a folder, a file with its name in other case
/// on a disk that takes them for the same, or a file in place of its folder. What `goes` first isn't:
/// that's in lower case, and `apply` still looks on a disk that keeps such names apart.
fn in_the_way(top: &Path, path: &str, goes: &HashSet<String>) -> bool {
    fn all_go(top: &Path, folder: &Path, goes: &HashSet<String>) -> bool {
        let Ok(inside) = std::fs::read_dir(folder) else { return false };
        let mut some = false;
        for entry in inside {
            some = true;
            let Ok((path, kind)) = entry.and_then(|e| Ok((e.path(), e.file_type()?))) else { return false };
            // Git writes paths with `/`, also on Windows.
            let slashes = |p: &str| if cfg!(windows) { p.replace('\\', "/") } else { p.to_owned() };
            let name = path.strip_prefix(top).ok().and_then(Path::to_str).map(|p| slashes(p).to_lowercase());
            let went = if kind.is_dir() { all_go(top, &path, goes) } else { name.is_some_and(|n| goes.contains(&n)) };
            if !went {
                return false;
            }
        }
        // Only a folder whose files go is taken away with them.
        some
    }
    let is_file = |p: &Path| top.join(p).symlink_metadata().is_ok_and(|m| !m.is_dir());
    let mut folders = Path::new(path).ancestors().skip(1).filter(|a| *a != Path::new(""));
    if let Some(file) = folders.find(|a| is_file(a)) {
        return !file.to_str().is_some_and(|f| goes.contains(&f.to_lowercase()));
    }
    let full = top.join(path);
    match full.symlink_metadata() {
        Ok(m) if m.is_dir() => !all_go(top, &full, goes),
        Ok(_) => !goes.contains(&path.to_lowercase()),
        Err(_) => false,
    }
}

/// Whether `path` or a folder it's in is there by a name in other case. Git may go on calling it `path`.
/// `lists` keeps the names in each folder, so that one with many files is read once.
fn in_other_case(top: &Path, path: &str, lists: &mut HashMap<PathBuf, Option<HashSet<OsString>>>) -> bool {
    let mut listed = |p: &Path| {
        let folder = p.parent()?;
        let names = lists.entry(folder.to_owned()).or_insert_with(|| {
            let inside = std::fs::read_dir(top.join(folder)).ok()?;
            Some(inside.flatten().map(|e| e.file_name()).collect())
        });
        Some(names.as_ref()?.contains(p.file_name()?))
    };
    let mut parts = Path::new(path).ancestors().filter(|p| *p != Path::new(""));
    parts.any(|p| top.join(p).symlink_metadata().is_ok() && listed(p) == Some(false))
}

/// An Undo, or with `again` the rest of one that was cut off. A file that's neither as the restore
/// left it (`expect`) nor back already is never written over, nor is what stands in a file's place:
/// that stops a new Undo before it begins, and the rest of one goes on without it and says so.
fn put_back(
    dir: &str,
    prefix: &str,
    before: &str,
    expect: Option<&str>,
    paths: &[String],
    again: bool,
) -> Result<Undone, String> {
    exists(dir, before)?;
    let top = toplevel(dir)?;
    let mut here: Vec<(bool, String)> = paths.iter().map(|p| (false, p.clone())).collect();
    let mut left = Left::out_of(&top, &mut here);
    if here.is_empty() {
        return Ok(Undone { error: None, left });
    }
    let paths: &[String] = &here.into_iter().map(|(_, p)| p).collect::<Vec<_>>();
    let now = write_tree(dir, paths, &Allow::default())?;
    let ours: HashSet<&str> = paths.iter().map(String::as_str).collect();
    let only = |list: Vec<(bool, String)>| -> Vec<(bool, String)> {
        list.into_iter().filter(|(_, p)| ours.contains(p.as_str())).collect()
    };
    let mut changes = only(changed(dir, &now, before)?);
    let as_left: HashSet<String> = match expect {
        Some(expect) => {
            let moved: HashSet<String> = changed(dir, &now, expect)?.into_iter().map(|(_, p)| p).collect();
            paths.iter().filter(|p| !moved.contains(*p)).cloned().collect()
        }
        None => HashSet::new(),
    };
    // Git takes a file away before it writes the new one, so one that's gone was cut off there.
    let gone = |p: &str| top.join(p).symlink_metadata().is_err_and(|e| e.kind() == io::ErrorKind::NotFound);
    let mut stay: Vec<String> = Vec::new();
    changes.retain(|(_, p)| {
        let goes_on = as_left.contains(p) || (again && expect.is_some() && gone(p));
        if !goes_on {
            stay.push(p.clone());
        }
        goes_on
    });
    // What's in a file's place can hide it from Git, so it's looked for from the files themselves.
    let set = |paths: Vec<String>| paths.into_iter().collect::<HashSet<String>>();
    let (had, has) = (set(tree_paths(dir, before)?), set(tree_paths(dir, &now)?));
    let goes: HashSet<String> = changes.iter().filter(|(gone, _)| *gone).map(|(_, p)| p.to_lowercase()).collect();
    let taken = |p: &&String| had.contains(*p) && !has.contains(*p) && in_the_way(&top, p, &goes);
    let taken: HashSet<String> = paths.iter().filter(taken).cloned().collect();
    changes.retain(|(_, p)| !taken.contains(p));
    if !again && !(stay.is_empty() && taken.is_empty()) {
        return Err("Its files changed since then.".to_owned());
    }
    // Once that's moved away, or has its name again, they can be undone after all.
    let mut lists = HashMap::new();
    let mut later: Vec<String> = stay.iter().filter(|p| in_other_case(&top, p, &mut lists)).cloned().collect();
    later.extend(taken.iter().cloned());
    stay.extend(taken);
    let mark = cut_off::mark(prefix);
    git(dir, &["update-ref", &mark, &commit(dir, &now)?])?;
    let touched: Vec<String> = changes.iter().map(|(_, p)| p.clone()).collect();
    let done = discard::still(dir, &now, &touched)
        .and_then(|still| if still { Ok(apply(dir, before, &changes, &[])) } else { Err(WRITING.to_owned()) });
    let _ = git(dir, &["update-ref", "-d", &mark]);
    let mut error = done?.err();
    if error.is_some() {
        left.paths.clear();
    } else if !stay.is_empty() {
        error = Some(format!("{SOME_LEFT} The pre-restore checkpoint is {before}."));
        // Not a file with newer work: that would hold up the others at every press.
        left.paths.extend(later);
    }
    Ok(Undone { error, left })
}

/// Deletes the checkpoint refs under `prefix` in `dir`'s repository.
fn delete_refs(dir: &str, prefix: &str) {
    let Ok(refs) = git(dir, &["for-each-ref", "--format=%(refname)", &format!("{prefix}/")]) else {
        return;
    };
    let script: String = refs.lines().filter(|r| !r.is_empty()).map(|r| format!("delete {r}\n")).collect();
    if !script.is_empty() {
        let _ = git_with(Path::new(dir), &["update-ref", "--stdin"], None, Some(script.as_bytes()));
    }
}

const ANOTHER_CHAT: &str = "Another chat is working in this folder. Stop it before restoring files.";

/// Whether one folder holds the other (or they're the same).
fn overlaps(a: &str, b: &str) -> bool {
    let contains = |a: &Path, b: &Path| a.starts_with(b) || b.starts_with(a);
    let (a, b) = (Path::new(a), Path::new(b));
    contains(a, b)
        || match (std::fs::canonicalize(a), std::fs::canonicalize(b)) {
            (Ok(a), Ok(b)) => contains(&a, &b),
            _ => false,
        }
}

// ---------------------------------------------------------------------------------------------
// Molly

/// A message short enough to quote in a notice.
fn quote(text: &str) -> String {
    crate::overlays::toast::short_title(text.lines().next().unwrap_or(""))
}

impl Molly {
    /// Where a chat's checkpoint refs live: under this Molly's data folder's own name, so two
    /// Mollys (a dev run beside the app) sharing a repository and chat ids never touch each
    /// other's refs.
    pub(crate) fn ref_prefix(&self, thread_id: usize) -> String {
        format!("{}/{thread_id}", self.ref_store())
    }

    /// Where discarded changes are kept: they belong to a folder, not to a chat.
    fn discard_prefix(&self) -> String {
        format!("{}/discarded", self.ref_store())
    }

    fn ref_store(&self) -> String {
        let store = self.store.as_ref().map_or_else(
            || "local".to_owned(),
            |s| {
                // FNV-1a: stable across runs and Rust versions.
                let h = s
                    .root()
                    .to_string_lossy()
                    .bytes()
                    .fold(0xcbf2_9ce4_8422_2325_u64, |h, b| (h ^ u64::from(b)).wrapping_mul(0x100_0000_01b3));
                format!("{:08x}", h as u32)
            },
        );
        format!("{REF_ROOT}/{store}")
    }

    /// The folder a chat's checkpoints cover: its worktree, else its project. `None` for a chat
    /// outside any project, or when that folder is gone. A worktree chat never falls back to
    /// its project folder.
    pub fn chat_folder(&self, thread_id: usize) -> Option<String> {
        if self.chat_away(Some(thread_id)).is_some() {
            return None;
        }
        let t = self.threads.iter().find(|t| t.id == thread_id)?;
        let dir = if t.worktree_branch.is_some() {
            t.cwd.clone()
        } else {
            t.project.and_then(|id| self.projects.iter().find(|p| p.id == id)).map(|p| p.path.clone())
        };
        dir.filter(|p| self.project_folders.there(p))
    }

    /// Holds a new turn's prompt until the chat's folder is checkpointed; returns the prompt when
    /// it can go now (a follow-up to a running turn, a message already checkpointed or tried, or
    /// a chat outside any project).
    pub(crate) fn checkpoint_first(&mut self, thread_id: usize, prompt: Prompt) -> Option<Prompt> {
        // A turn in the restored folder ends the restore's Undo.
        self.expire_undo(thread_id);
        if self.agents.is_running(thread_id) {
            return Some(prompt);
        }
        let Some(dir) = self.chat_folder(thread_id) else {
            return Some(prompt);
        };
        // A folder that was away when Molly started may be back.
        if self.unfinished_in(&dir) {
            self.finish_restore();
        }
        // Files are being put back in this folder: the turn waits for that.
        if self.files_come_back(&dir) {
            if let Some(t) = self.threads.iter_mut().find(|t| t.id == thread_id) {
                t.preparing = Some("Putting your files back".into());
                t.held.push(prompt);
            }
            self.checkpoints.waiting.push(thread_id);
            self.refresh_thread_status(thread_id);
            return None;
        }
        if prompt.skip_checkpoint {
            return Some(prompt);
        }
        let Some(t) = self.threads.iter().find(|t| t.id == thread_id) else {
            return Some(prompt);
        };
        let mut messages = t.items.iter().enumerate().filter(|(_, i)| matches!(i, Item::User { .. }));
        let item = match prompt.checkpoint_message {
            Some(message) => messages.nth(message),
            None => messages.next_back(),
        };
        let Some((item, _)) = item else {
            return Some(prompt);
        };
        if matches!(&t.items[item], Item::User { checkpoint: Some(_), .. })
            || self.checkpoints.tried.contains(&(thread_id, item))
        {
            return Some(prompt);
        }
        let mut generation = 0;
        if let Some(t) = self.threads.iter_mut().find(|t| t.id == thread_id) {
            t.preparing = Some("Saving your files as they are".into());
            t.held.insert(0, prompt);
            generation = t.prep_gen;
        }
        self.refresh_thread_status(thread_id);
        let prefix = self.ref_prefix(thread_id);
        let allow = if self.checkpoints.too_large.contains(&dir) { Allow::short() } else { Allow::default() };
        self.checkpoints.saving.insert(thread_id, allow.cancel.clone());
        if !self.try_spawn_job(move || {
            let made = capture_checkpoint(&dir, &prefix, &allow);
            Box::new(move |s: &mut Molly| s.checkpoint_ready(thread_id, item, generation, dir, prefix, made))
        }) {
            self.checkpoint_failed(thread_id, generation, "Molly couldn’t start the checkpoint task.".to_owned());
        }
        None
    }

    /// The checkpoint is saved (or the folder isn't a repository): record it on the message and
    /// send what waited, unless Stop cancelled the turn meanwhile (`generation` is behind).
    fn checkpoint_ready(
        &mut self,
        thread_id: usize,
        item: usize,
        generation: u64,
        dir: String,
        prefix: String,
        commit: Result<Option<String>, String>,
    ) {
        if commit.as_ref().is_err_and(|e| e == crate::git_process::TOO_LONG) {
            self.checkpoints.too_large.insert(dir.clone());
        }
        let Some(t) = self.threads.iter_mut().find(|t| t.id == thread_id) else {
            // The chat was deleted meanwhile: its checkpoint goes too.
            if let Ok(Some(c)) = commit {
                self.spawn_job(move || {
                    let _ = git(&dir, &["update-ref", "-d", &format!("{prefix}/{c}")]);
                    Box::new(|_: &mut Molly| {})
                });
            }
            return;
        };
        match commit {
            Ok(Some(commit)) => {
                if let Some(Item::User { checkpoint, .. }) = t.items.get_mut(item) {
                    *checkpoint = Some(Checkpoint { commit, dir });
                    t.touch();
                }
            }
            Ok(None) => {
                self.checkpoints.tried.insert((thread_id, item));
            }
            Err(e) => {
                self.checkpoint_failed(thread_id, generation, e);
                return;
            }
        }
        if t.prep_gen != generation {
            return;
        }
        t.preparing = None;
        self.send_held(thread_id);
        self.refresh_thread_status(thread_id);
    }

    /// Stop, while a turn waits for its checkpoint.
    pub(crate) fn stop_saving(&mut self, thread_id: usize) {
        if let Some(cancel) = self.checkpoints.saving.remove(&thread_id) {
            cancel.cancel();
        }
    }

    fn checkpoint_failed(&mut self, thread_id: usize, generation: u64, error: String) {
        let Some(t) = self.threads.iter_mut().find(|t| t.id == thread_id && t.prep_gen == generation) else {
            return;
        };
        t.preparing = None;
        if !t.archived && !t.held.is_empty() {
            t.push(Item::Notice {
                text: format!("Couldn’t save a checkpoint. Your message wasn’t sent. {error}"),
                error: true,
                action: Some(NoticeAction::CheckpointFailed),
            });
            self.persist_turn_intent();
        }
        self.refresh_thread_status(thread_id);
    }

    pub(crate) fn retry_checkpoint(&mut self, thread_id: usize, notice: usize) {
        self.resolve_checkpoint_failure(thread_id, notice, CheckpointFailureChoice::Retry);
    }

    pub(crate) fn send_without_checkpoint(&mut self, thread_id: usize, notice: usize) {
        self.resolve_checkpoint_failure(thread_id, notice, CheckpointFailureChoice::Bypass);
    }

    pub(crate) fn discard_checkpoint_message(&mut self, thread_id: usize, notice: usize) {
        self.resolve_checkpoint_failure(thread_id, notice, CheckpointFailureChoice::Discard);
    }

    fn resolve_checkpoint_failure(&mut self, thread_id: usize, notice: usize, choice: CheckpointFailureChoice) {
        if self.turn_running(thread_id) {
            return;
        }
        let Some(t) = self.threads.iter_mut().find(|t| t.id == thread_id && !t.archived && !t.held.is_empty()) else {
            return;
        };
        let Some(Item::Notice { action: action @ Some(NoticeAction::CheckpointFailed), .. }) = t.items.get_mut(notice)
        else {
            return;
        };
        *action = None;
        if matches!(choice, CheckpointFailureChoice::Retry) {
            self.checkpoints.too_large.clear();
        }
        match choice {
            CheckpointFailureChoice::Discard => {
                let discarded = t.held.remove(0);
                discard_checkpoint_user_message(t, &discarded, notice);
                t.interrupt_workflow();
                t.queue_access = None;
                self.cancel_delegate(thread_id, "The subagent’s message was discarded before it was sent.");
                self.persist_now();
            }
            CheckpointFailureChoice::Retry | CheckpointFailureChoice::Bypass => {
                t.held[0].skip_checkpoint = matches!(choice, CheckpointFailureChoice::Bypass);
                t.touch();
            }
        }
        self.send_held(thread_id);
        self.refresh_thread_status(thread_id);
    }

    /// Sends the messages that waited for setup, unless the chat was archived meanwhile: then
    /// they stay unsent, with a way to send them once it's back.
    pub(crate) fn send_held(&mut self, thread_id: usize) {
        let Some(t) = self.threads.iter_mut().find(|t| t.id == thread_id) else {
            return;
        };
        if t.archived {
            if !t.held.is_empty() {
                t.held.clear();
                t.push(Item::Notice {
                    text: "Not sent because the chat was archived.".into(),
                    error: false,
                    action: Some(NoticeAction::SendAgain),
                });
            }
            return;
        }
        if t.worktree_pending
            && t.host.is_none()
            && t.delegated_from.is_none()
            && !t.held.is_empty()
            && !t.waiting_for_folder()
            && !t.waiting_for_checkpoint()
        {
            self.begin_worktree(thread_id);
            return;
        }
        for _ in 0..t.held.len() {
            let Some(t) = self.threads.iter_mut().find(|t| {
                t.id == thread_id && !t.held.is_empty() && t.preparing.is_none() && !t.waiting_for_checkpoint()
            }) else {
                break;
            };
            let prompt = t.held.remove(0);
            self.dispatch_turn(thread_id, prompt);
            if self.store.as_ref().is_some_and(|store| store.failed) {
                break;
            }
        }
    }

    /// No agent says what a command changed. Once a turn that ran one ends, the checkpoint before it does,
    /// unless another chat worked in the folder meanwhile: then nothing says whose a change is.
    pub(crate) fn tell_touched(&mut self, thread_id: usize) {
        let Some(dir) = self.chat_folder(thread_id) else { return };
        let Some(t) = self.threads.iter().find(|t| t.id == thread_id && t.host.is_none()) else { return };
        let Some(Item::User { checkpoint: Some(cp), .. }) =
            t.items.iter().rev().find(|i| matches!(i, Item::User { .. }))
        else {
            return;
        };
        if cp.dir != dir || !crate::pages::changed::ran_commands(t) {
            return;
        }
        let mut others = 0;
        for other in
            self.threads.iter().filter(|o| o.id != thread_id && o.host.is_none() && o.delegated_from != Some(thread_id))
        {
            let project = || self.projects.iter().find(|p| Some(p.id) == other.project).map(|p| p.path.as_str());
            if !other.cwd.as_deref().or_else(project).is_some_and(|c| overlaps(c, &dir)) {
                continue;
            }
            if self.agents.is_running(other.id) {
                return;
            }
            others = others.max(other.updated_at);
        }
        let inside = t.cwd.as_ref().is_none_or(|cwd| *cwd == dir);
        let commit = cp.commit.clone();
        self.try_spawn_job(move || {
            let found = touched_since(&dir, &commit)
                .ok()
                .filter(|(saved, files)| others < *saved && !files.is_empty() && files.len() <= TOUCHED);
            Box::new(move |s: &mut Molly| {
                let Some((_, mut files)) = found else { return };
                let Some(t) = s.threads.iter_mut().find(|t| t.id == thread_id) else { return };
                if !inside {
                    for file in &mut files {
                        file.path = Path::new(&dir).join(&file.path).to_string_lossy().into_owned();
                    }
                }
                t.touched.insert(commit, files);
                t.touch();
                if s.active_thread == Some(thread_id) {
                    s.refresh_git();
                }
            })
        });
    }

    /// Some agents only name a file they wrote over. Once their turn ends, the checkpoint before it
    /// says what changed there, so the step and the answer's list can.
    pub(crate) fn tell_written(&mut self, thread_id: usize) {
        let Some(dir) = self.chat_folder(thread_id) else { return };
        let Some(t) = self.threads.iter().find(|t| t.id == thread_id && t.host.is_none()) else { return };
        let Some(Item::User { checkpoint: Some(cp), .. }) =
            t.items.iter().rev().find(|i| matches!(i, Item::User { .. }))
        else {
            return;
        };
        if cp.dir != dir {
            return;
        }
        let cwd = t.cwd.clone().unwrap_or_else(|| dir.clone());
        let written: Vec<_> = crate::pages::changed::untold(t)
            .into_iter()
            .filter_map(|(at, path)| match &t.items[at] {
                Item::Tool { id, .. } => Some((at, id.clone(), crate::shown::resolve(&path, Some(&cwd)), path)),
                _ => None,
            })
            .collect();
        if written.is_empty() {
            return;
        }
        let commit = cp.commit.clone();
        self.try_spawn_job(move || {
            let found: Vec<_> = written
                .into_iter()
                .filter_map(|(at, id, file, path)| {
                    compare_file(&dir, &commit, &file).map(|diff| (at, id, crate::thread::FileDiff { path, ..diff }))
                })
                .collect();
            Box::new(move |s: &mut Molly| {
                let Some(t) = s.threads.iter_mut().find(|t| t.id == thread_id).filter(|_| !found.is_empty()) else {
                    return;
                };
                for (at, step, diff) in found {
                    if let Some(Item::Tool { id, diffs, .. }) = t.items.get_mut(at)
                        && *id == step
                        && diffs.is_empty()
                    {
                        diffs.push(diff);
                    }
                }
                t.touch();
            })
        });
    }

    /// The checkpoint before the active chat's latest message, when the Changes tab shows the
    /// folder it was taken in.
    pub fn latest_checkpoint(&self) -> Option<String> {
        let t = self.current_thread()?;
        let cp = t.items.iter().rev().find_map(|i| match i {
            Item::User { checkpoint, .. } => Some(checkpoint.as_ref()),
            _ => None,
        })??;
        let dir = self.chat_folder(t.id)?;
        (cp.dir == dir && self.workspace_root().as_deref() == Some(dir.as_str())).then(|| cp.commit.clone())
    }

    /// The checkpoint the Changes tab should diff against (`None`: everything). While a commit is
    /// written the tab shows what can go in, and not what an earlier commit took.
    pub fn turn_target(&self) -> Option<String> {
        if self.checkpoints.turn_scope && !self.writing_commit() { self.latest_checkpoint() } else { None }
    }

    /// Picks what the Changes tab shows: the last message's changes, or all of them.
    pub fn set_turn_scope(&mut self, turn: bool) {
        self.checkpoints.turn_scope = turn;
        self.refresh_rail_diff();
    }

    /// Shows what the last message changed, beside the chat.
    pub fn review_turn_changes(&mut self) {
        self.route = crate::state::Route::Chat;
        if !self.rail.is_open() {
            self.rail.toggle();
        }
        self.rail_tab = crate::state::RailTab::Changes;
        self.set_turn_scope(true);
    }

    /// Rereads the Changes tab when what it should show changed (another chat, a new turn).
    pub fn sync_turn_diff(&mut self) -> bool {
        if !self.changes_visible() || self.tools_away().is_some() {
            return false;
        }
        let changed_folder = self.auto_refresh.root != self.workspace_root();
        if !changed_folder && self.turn_target() == self.checkpoints.shown {
            return false;
        }
        self.refresh_rail_diff();
        true
    }

    /// Why the files in `dir` can't be restored now: an agent works there, its chat is setting
    /// up, or files are already being restored.
    fn restore_blocked(&self, thread_id: usize, dir: &str) -> Option<&'static str> {
        if self.checkpoints.restoring.is_some() {
            return Some("Files are already being restored.");
        }
        for t in self.threads.iter().filter(|t| self.agents.is_running(t.id) || t.preparing.is_some()) {
            if t.id == thread_id {
                return Some("Stop the agent before restoring files.");
            }
            if t.cwd.as_deref().is_some_and(|c| overlaps(c, dir)) {
                return Some(ANOTHER_CHAT);
            }
        }
        None
    }

    /// Whether the checkout is busy, for a message whose files can be restored.
    pub fn restore_action(&self, thread_id: usize, item: usize) -> Option<bool> {
        let t = self.threads.iter().find(|t| t.id == thread_id && !t.archived)?;
        let Some(Item::User { checkpoint: Some(cp), .. }) = t.items.get(item) else {
            return None;
        };
        let dir = self.chat_folder(thread_id)?;
        if cp.dir != dir {
            return None;
        }
        Some(self.restore_blocked(thread_id, &dir).is_some())
    }

    /// Restores the files to before the message at `item`, saving the current ones first so
    /// the toast can undo it.
    pub fn restore_message(&mut self, thread_id: usize, item: usize) {
        let Some(dir) = self.chat_folder(thread_id) else {
            return;
        };
        let Some((commit, text)) =
            self.threads.iter().find(|t| t.id == thread_id).and_then(|t| match t.items.get(item) {
                Some(Item::User { checkpoint: Some(c), text, attachments, .. }) if c.dir == dir => Some((
                    c.commit.clone(),
                    if text.is_empty() {
                        attachments.first().map(|a| a.name.clone()).unwrap_or_default()
                    } else {
                        text.clone()
                    },
                )),
                _ => None,
            })
        else {
            return;
        };
        if let Some(why) = self.restore_blocked(thread_id, &dir) {
            self.notify(why);
            return;
        }
        self.overlay = None;
        // A new restore replaces the last one's Undo.
        self.checkpoints.undo = None;
        let prefix = self.ref_prefix(thread_id);
        let prompt = quote(&text);
        let work = cut_off::Underway::restore(thread_id, dir.clone(), commit.clone(), prompt.clone());
        let saved = self.restore_begins(work);
        self.spawn_job(move || {
            let _ = saved.recv_timeout(SAVE_WAIT);
            let done = restore(&dir, &prefix, &commit);
            Box::new(move |s: &mut Molly| {
                match done {
                    Ok(None) => s.notify("Files already match how they were before this message."),
                    Ok(Some(r)) => s.restored(thread_id, dir, &prompt, r),
                    Err(e) => {
                        s.notify(format!("Couldn't restore the files. {e}"));
                        s.refresh_rail_diff();
                    }
                }
                s.restoring_done();
            })
        });
    }

    fn restored(&mut self, thread_id: usize, dir: String, prompt: &str, r: Restored) {
        let n = r.paths.len();
        let mut notice = None;
        let message = match r.error {
            None if n == 0 => format!("No files to restore. {}", r.nested.unwrap_or_default()),
            None => {
                let mut text = format!("Files restored to before “{prompt}”.");
                let mut said = if n == 1 { "1 file restored".to_owned() } else { format!("{n} files restored") };
                if let Some(nested) = r.nested {
                    text.push(' ');
                    text.push_str(&nested);
                    said.push_str(". ");
                    said.push_str(&nested);
                }
                if let Some(t) = self.threads.iter_mut().find(|t| t.id == thread_id) {
                    t.notice(text.clone(), false);
                    notice = Some(text);
                }
                said
            }
            Some(e) => format!("Couldn't restore every file. {e}"),
        };
        self.checkpoints.undo = (n != 0).then(|| Undo {
            thread: thread_id,
            dir,
            before: r.before,
            expect: r.expect,
            paths: r.paths,
            message: message.clone(),
            notice,
        });
        self.toast = Some(Toast { message, undo: false, open_chat: None, offer: None });
        self.refresh_rail_diff();
    }

    /// A restore or Undo finished: turns that waited for it go out.
    pub(crate) fn restoring_done(&mut self) {
        let done = self.checkpoints.restoring.take();
        // What another folder still waits for stays, and a discard finishes no restore.
        if !std::mem::take(&mut self.checkpoints.discarding)
            && self.checkpoints.underway.as_ref().is_some_and(|work| Some(&work.dir) == done.as_ref())
        {
            self.checkpoints.underway = None;
        }
        let waiting = std::mem::take(&mut self.checkpoints.waiting);
        for t in self.threads.iter_mut().filter(|t| waiting.contains(&t.id)) {
            t.preparing = None;
        }
        self.finish_restore();
        for id in waiting {
            self.send_held(id);
            self.refresh_thread_status(id);
        }
    }

    /// Git can't run now: files that are to come back wait, and turns that waited for them go out.
    fn restoring_waits(&mut self) {
        self.checkpoints.restoring = None;
        self.checkpoints.no_git = true;
        self.restoring_done();
        self.checkpoints.no_git = false;
    }

    /// A turn starting in the restored folder ends the restore's Undo, so Undo never reverts
    /// later work.
    fn expire_undo(&mut self, thread_id: usize) {
        let Some(u) = &self.checkpoints.undo else {
            return;
        };
        let cwd = self.threads.iter().find(|t| t.id == thread_id).and_then(|t| t.cwd.as_deref());
        if u.thread == thread_id || cwd.is_some_and(|c| overlaps(c, &u.dir)) {
            // The chat says it from here on.
            if self.toast.as_ref().is_some_and(|t| self.restore_undo_on(t)) {
                self.toast = None;
            }
            self.checkpoints.undo = None;
        }
    }

    /// The toast on screen is a restore's, so its action is Undo.
    pub fn restore_undo_on(&self, toast: &Toast) -> bool {
        !toast.undo
            && toast.open_chat.is_none()
            && self.checkpoints.undo.as_ref().is_some_and(|u| u.message == toast.message)
    }

    /// Whether item `at` of `t` tells of a restore the line on the chat box still tells of, with its
    /// Undo. The chat leaves it out until then, so it's said in one place.
    pub(crate) fn told_on_box(&self, t: &crate::thread::Thread, at: usize) -> bool {
        let Some(Undo { thread, notice: Some(notice), .. }) = &self.checkpoints.undo else { return false };
        *thread == t.id
            && self.toast.as_ref().is_some_and(|toast| self.restore_undo_on(toast))
            && matches!(&t.items[at], Item::Notice { text, .. } if text == notice)
            && !t.items[at + 1..].iter().any(|i| matches!(i, Item::Notice { text, .. } if text == notice))
    }

    /// Puts back the files a restore changed, and takes its notice out of the chat.
    pub fn undo_restore(&mut self) {
        self.toast = None;
        let Some(mut u) = self.checkpoints.undo.take() else {
            return;
        };
        if let Some(why) = self.restore_blocked(u.thread, &u.dir) {
            self.notify(why);
            return;
        }
        let saved = self.restore_begins(cut_off::Underway::undo(&u));
        let prefix = self.ref_prefix(u.thread);
        self.spawn_job(move || {
            let _ = saved.recv_timeout(SAVE_WAIT);
            let done = undo(&u.dir, &prefix, &u.before, &u.expect, &u.paths);
            Box::new(move |s: &mut Molly| {
                match done {
                    Ok(done) => s.undo_ended(u, done),
                    // Nothing happened, so it can be tried again.
                    Err(e) => {
                        u.message = format!("Couldn't undo the restore. {e}");
                        s.undo_stays(u);
                    }
                }
            })
        });
    }

    /// Says what the Undo `u` did. What it left can still be undone, once nothing keeps it from that.
    fn undo_ended(&mut self, mut u: Undo, done: Undone) {
        match (done.error, done.left.said) {
            (Some(e), _) if done.left.paths.is_empty() => {
                self.restoring_done();
                self.notify(format!("Couldn't undo the restore. {e}"));
            }
            (Some(e), _) => {
                (u.paths, u.message) = (done.left.paths, format!("Couldn't undo the restore. {e}"));
                self.undo_stays(u);
            }
            (None, Some(said)) => {
                (u.paths, u.message) = (done.left.paths, said);
                self.undo_stays(u);
            }
            (None, None) => {
                self.restoring_done();
                self.restore_undone(u.thread, u.notice);
            }
        }
        self.refresh_rail_diff();
    }

    /// Shows `u`'s message with its Undo, unless a turn that waited goes out now: that ends it.
    fn undo_stays(&mut self, u: Undo) {
        let message = u.message.clone();
        self.checkpoints.undo = Some(u);
        self.restoring_done();
        self.notify(message);
    }

    fn restore_undone(&mut self, thread_id: usize, notice: Option<String>) {
        if let (Some(t), Some(text)) = (self.threads.iter_mut().find(|t| t.id == thread_id), notice)
            && let Some(at) = t.items.iter().rposition(|i| matches!(i, Item::Notice { text: n, .. } if *n == text))
        {
            t.items.remove(at);
            t.touch();
        }
        self.say("Restore undone");
        self.refresh_rail_diff();
    }

    /// Removes a deleted chat's checkpoint refs (best effort, in the background).
    pub fn drop_checkpoints(&mut self, thread_id: usize) {
        let Some(t) = self.threads.iter().find(|t| t.id == thread_id) else {
            return;
        };
        let mut dirs: Vec<String> = t
            .items
            .iter()
            .filter_map(|i| match i {
                Item::User { checkpoint: Some(c), .. } if !c.dir.is_empty() => Some(c.dir.clone()),
                _ => None,
            })
            .collect();
        let has = !dirs.is_empty();
        dirs.extend(t.project.and_then(|id| self.projects.iter().find(|p| p.id == id)).map(|p| p.path.clone()));
        dirs.sort();
        dirs.dedup();
        dirs.retain(|d| Path::new(d).is_dir());
        self.checkpoints.tried.retain(|(t, _)| *t != thread_id);
        self.checkpoints.waiting.retain(|t| *t != thread_id);
        if self.checkpoints.undo.as_ref().is_some_and(|u| u.thread == thread_id) {
            self.checkpoints.undo = None;
        }
        if !has || dirs.is_empty() {
            return;
        }
        let prefix = self.ref_prefix(thread_id);
        self.spawn_job(move || {
            for d in &dirs {
                delete_refs(d, &prefix);
            }
            Box::new(|_: &mut Molly| {})
        });
    }
}

/// Fixture for `--scene changes-turn`: a chat whose last message has a checkpoint, with the
/// Changes tab showing that message's changes. Call after the Changes fixture (project 900).
pub fn scene(s: &mut Molly) {
    use crate::thread::Thread;
    let mut t = Thread::new(1, "Greet people by name".into(), Some(900));
    t.cwd = s.projects.iter().find(|p| p.id == 900).map(|p| p.path.clone());
    let checkpoint = Checkpoint { commit: "0".repeat(40), dir: t.cwd.clone().unwrap_or_default() };
    t.push(Item::User {
        text: "Make the greeting friendlier and add a farewell helper.".into(),
        attachments: Vec::new(),
        context: Vec::new(),
        checkpoint: Some(checkpoint),
    });
    t.push(Item::Assistant {
        text: "Done: `greet` falls back to “there”, and `farewell` lives in `src/farewell.rs`.".into(),
    });
    s.threads.push(t);
    s.next_thread_id = 2;
    s.active_thread = Some(1);
    s.checkpoints.turn_scope = true;
    s.checkpoints.shown = s.turn_target();
}

#[cfg(test)]
mod tests {
    use super::*;
    use rune_kit::diff::FileStatus;

    pub(super) struct Repo(pub(super) PathBuf);

    impl Drop for Repo {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    impl Repo {
        pub(super) fn empty(name: &str) -> Repo {
            let dir = std::env::temp_dir().join(format!("molly-checkpoints-{name}-{}", std::process::id()));
            let _ = std::fs::remove_dir_all(&dir);
            std::fs::create_dir_all(&dir).unwrap();
            Repo(dir)
        }

        /// Git makes the first of these, and the rest are written as that one is: starting Git takes
        /// far longer than writing a few files, on Macs and Windows above all.
        pub(super) fn new(name: &str) -> Repo {
            static FIRST: std::sync::OnceLock<Vec<(PathBuf, Option<Vec<u8>>)>> = std::sync::OnceLock::new();
            let first = FIRST.get_or_init(|| {
                let r = Self::made(&format!("first-{}", uuid::Uuid::now_v7()));
                let (mut all, mut folders) = (Vec::new(), vec![r.0.clone()]);
                while let Some(folder) = folders.pop() {
                    for entry in std::fs::read_dir(folder).unwrap() {
                        let path = entry.unwrap().path();
                        let body = path.is_file().then(|| std::fs::read(&path).unwrap());
                        all.push((path.strip_prefix(&r.0).unwrap().to_owned(), body));
                        if path.is_dir() {
                            folders.push(path);
                        }
                    }
                }
                all
            });
            let r = Self::empty(name);
            for (path, body) in first {
                match body {
                    Some(body) => std::fs::write(r.0.join(path), body).unwrap(),
                    None => std::fs::create_dir(r.0.join(path)).unwrap(),
                }
            }
            // These are other files than the ones its index knows, with the same in them.
            r.run(&["update-index", "-q", "--refresh"]);
            r
        }

        fn made(name: &str) -> Repo {
            let r = Self::empty(name);
            r.run(&["init", "-q", "-b", "main", "--template="]);
            r.run(&["config", "user.email", "molly@example.invalid"]);
            r.run(&["config", "user.name", "Molly"]);
            r.run(&["config", "commit.gpgsign", "false"]);
            // The same bytes on every system (Git for Windows converts line endings by default).
            r.run(&["config", "core.autocrlf", "false"]);
            r.write(".gitignore", "*.log\n");
            r.write("kept.txt", "one\ntwo\n");
            r.run(&["add", "."]);
            r.run(&["commit", "-q", "-m", "start"]);
            r
        }

        pub(super) fn d(&self) -> &str {
            self.0.to_str().unwrap()
        }

        pub(super) fn run(&self, args: &[&str]) -> String {
            git(self.d(), args).unwrap_or_else(|e| panic!("git {args:?}: {e}"))
        }

        pub(super) fn write(&self, path: &str, body: &str) {
            let p = self.0.join(path);
            std::fs::create_dir_all(p.parent().unwrap()).unwrap();
            std::fs::write(p, body).unwrap();
        }

        pub(super) fn read(&self, path: &str) -> Option<String> {
            std::fs::read_to_string(self.0.join(path)).ok()
        }
    }

    pub(super) const PREFIX: &str = "refs/molly/checkpoints/local/7";

    #[cfg(unix)]
    #[test]
    fn a_folder_its_drive_cant_resolve_is_taken_as_written_unless_a_link_could_hide_a_repository() {
        let r = Repo::empty("unresolved");
        // A Mac's temporary folder is itself behind a link: /var leads to /private/var.
        let root = r.0.canonicalize().unwrap();
        let (plain, link) = (root.join("plain"), root.join("link"));
        std::fs::create_dir_all(plain.join("in")).unwrap();
        std::os::unix::fs::symlink(&plain, &link).unwrap();
        let cant = || Err(io::Error::other("this drive can't say"));
        for looked in [true, false] {
            assert_eq!(real_folder(&plain, cant(), looked), Some(plain.clone()));
            assert_eq!(real_folder(&link, Ok(plain.clone()), looked), Some(plain.clone()));
            assert_eq!(real_folder(&root.join("gone"), cant(), looked), None);
        }
        assert_eq!(real_folder(&link.join("in"), cant(), true), Some(link.join("in")), "Git has looked there");
        assert_eq!(real_folder(&link.join("in"), cant(), false), None);
    }

    /// A folder of its own with `script` as its `git`, ready to run.
    #[cfg(unix)]
    pub(super) fn stand_in_git(script: &str) -> Repo {
        use std::os::unix::fs::PermissionsExt;
        let bin = Repo::empty(&format!("git-{}", uuid::Uuid::now_v7()));
        bin.write("git", script);
        std::fs::set_permissions(bin.0.join("git"), std::fs::Permissions::from_mode(0o755)).unwrap();
        // Another test that starts a program just now holds on to the new file for a moment.
        while std::process::Command::new(bin.0.join("git"))
            .arg("--version")
            .output()
            .is_err_and(|e| e.kind() == io::ErrorKind::ExecutableFileBusy)
        {
            std::thread::sleep(std::time::Duration::from_millis(5));
        }
        bin
    }

    /// `capture_checkpoint` where `git` is `script`, ahead of the computer's own.
    #[cfg(unix)]
    fn captured_with(script: &str, dir: &Path) -> Result<Option<String>, String> {
        let bin = stand_in_git(script);
        crate::agent::with_test_paths(Some(bin.d()), "/usr/bin:/bin", || {
            capture_checkpoint(dir.to_str().unwrap(), PREFIX, &Allow::default())
        })
    }

    #[cfg(unix)]
    #[test]
    fn a_checkpoint_that_fails_never_shows_a_password() {
        let r = Repo::new("password");
        let git =
            "#!/bin/sh\necho \"fatal: unable to access 'https://me:TOK/EN123@example.com/a/': no\" >&2\nexit 128\n";
        assert_eq!(captured_with(git, &r.0), Err("fatal: unable to access 'https://example.com/a/': no".into()));
    }

    /// Git that isn't there, and what a Mac without Apple's developer tools has in its place.
    #[cfg(unix)]
    const NO_GIT: [&str; 2] = [
        "#!/nonexistent/git\n",
        "#!/bin/sh\necho 'xcode-select: note: No developer tools were found, requesting install.' >&2\nexit 1\n",
    ];

    #[cfg(unix)]
    #[test]
    fn a_plain_folder_needs_no_git_to_send_a_message() {
        let plain = Repo::empty("plain");
        plain.write("in/menu.txt", "tea\n");
        let link = Repo::empty("plain-link");
        std::os::unix::fs::symlink(&plain.0, link.0.join("to")).unwrap();
        for git in NO_GIT {
            assert_eq!(captured_with(git, &plain.0), Ok(None));
            assert_eq!(captured_with(git, &link.0.join("to/in")), Ok(None), "a link on the way, as /var is on a Mac");
            assert!(captured_with(git, &plain.0.join("gone")).is_err(), "a folder that isn't there");
        }
    }

    #[cfg(unix)]
    #[test]
    fn a_repository_is_never_taken_for_a_plain_folder() {
        let r = Repo::new("captured");
        r.write("deep/er/a.txt", "a\n");
        r.run(&["worktree", "add", "-q", "copy"]);
        assert!(r.0.join("copy/.git").is_file());
        let linked = Repo::empty("linked");
        std::os::unix::fs::symlink(r.0.join("deep/er"), linked.0.join("to")).unwrap();
        for dir in [r.0.clone(), r.0.join("deep/er"), r.0.join("copy"), linked.0.join("to")] {
            let saved = capture_checkpoint(dir.to_str().unwrap(), PREFIX, &Allow::default());
            assert!(matches!(saved, Ok(Some(_))), "{}: {saved:?}", dir.display());
            for git in NO_GIT {
                assert!(captured_with(git, &dir).is_err(), "{} has something to save", dir.display());
            }
        }

        let bare = Repo::empty("bare");
        bare.run(&["init", "-q", "--bare"]);
        let said = capture_checkpoint(bare.d(), PREFIX, &Allow::default()).unwrap_err();
        // An older Git doesn't know the setting that has it say the second.
        let says = ["must be run in a work tree", "cannot use bare repository"];
        assert!(says.iter().any(|words| said.contains(words)), "{said}");

        // As Git sees a folder whose repository `GIT_DIR` says is elsewhere.
        let away = Repo::empty("away");
        away.write("a.txt", "a\n");
        let elsewhere = format!(
            "#!/bin/sh\nPATH=/usr/bin:/bin:/usr/local/bin:/opt/homebrew/bin GIT_DIR='{}/.git' exec git \"$@\"\n",
            r.d()
        );
        let saved = captured_with(&elsewhere, &away.0);
        assert!(matches!(saved, Ok(Some(_))), "{saved:?}");
    }

    #[test]
    fn snapshot_rechecks_racy_index_entries() {
        use std::fs::{File, FileTimes};
        use std::time::{Duration, UNIX_EPOCH};

        let r = Repo::new("racy-index");
        r.run(&["config", "core.trustctime", "false"]);
        let stamp = FileTimes::new().set_modified(UNIX_EPOCH + Duration::from_secs(1_000_000_000));
        let stamp_file =
            |path: &str| File::options().write(true).open(r.0.join(path)).unwrap().set_times(stamp).unwrap();
        stamp_file("kept.txt");
        r.run(&["add", "kept.txt"]);
        stamp_file(".git/index");
        r.write("kept.txt", "one\nTWO\n");
        stamp_file("kept.txt");
        assert!(r.run(&["diff", "--name-only"]).contains("kept.txt"));
        let index = std::fs::read(r.0.join(".git/index")).unwrap();
        let cp = snapshot(r.d(), PREFIX, &Allow::default()).unwrap();
        assert_eq!(r.run(&["show", &format!("{cp}:kept.txt")]), "one\nTWO\n");
        assert_eq!(std::fs::read(r.0.join(".git/index")).unwrap(), index);
    }

    /// What changed in the folder since `commit`, counted.
    fn differs(r: &Repo, commit: &str) -> usize {
        changed(r.d(), &write_tree(r.d(), &[], &Allow::default()).unwrap(), commit).unwrap().len()
    }

    #[test]
    fn a_crlf_file_comes_back_crlf_where_git_converts_line_endings() {
        // Git for Windows' default: CRLF on disk, LF in the repository.
        let r = Repo::new("crlf");
        // The person's own git, as they commit with it.
        let own = |args: &[&str]| {
            assert!(
                crate::agent::git_command().args(args).current_dir(&r.0).output().unwrap().status.success(),
                "git {args:?}"
            )
        };
        own(&["config", "core.autocrlf", "true"]);
        r.write("win.txt", "one\r\ntwo\r\n");
        own(&["add", "win.txt"]);
        own(&["commit", "-q", "-m", "crlf"]);
        // Past git's same-second check, so its index vouches for the file without reading it.
        std::thread::sleep(std::time::Duration::from_millis(1100));
        own(&["status", "--porcelain"]);
        let cp = snapshot(r.d(), PREFIX, &Allow::default()).unwrap();
        r.write("win.txt", "one\r\nthree\r\n");
        restore(r.d(), PREFIX, &cp).unwrap().expect("files differ");
        assert_eq!(
            r.read("win.txt").as_deref(),
            Some("one\r\ntwo\r\n"),
            "the file Git checked out comes back as it was"
        );
    }

    #[test]
    fn snapshot_diff_restore_and_undo_leave_the_index_alone() {
        let r = Repo::new("unit");
        // A staged file, an edit, an untracked file and an ignored one.
        r.write("staged.txt", "staged\n");
        r.run(&["add", "staged.txt"]);
        r.write("kept.txt", "one\nTWO\n");
        r.write("notes/todo.md", "a\n");
        r.write("build.log", "noise\n");
        let index_before = std::fs::read(r.0.join(".git/index")).unwrap();
        let head_before = r.run(&["rev-parse", "HEAD"]);

        let cp = snapshot(r.d(), PREFIX, &Allow::default()).unwrap();
        assert_eq!(std::fs::read(r.0.join(".git/index")).unwrap(), index_before, "the index is untouched");
        assert_eq!(r.run(&["rev-parse", "HEAD"]), head_before);
        assert_eq!(r.run(&["symbolic-ref", "HEAD"]).trim(), "refs/heads/main");
        assert!(r.run(&["stash", "list"]).is_empty());
        assert_eq!(r.run(&["rev-parse", &format!("{PREFIX}/{cp}")]).trim(), cp, "the ref is named by its commit");
        let files = r.run(&["ls-tree", "-r", "--name-only", &cp]);
        assert!(files.lines().any(|f| f == "notes/todo.md"), "untracked files are saved: {files}");
        assert!(files.lines().any(|f| f == "staged.txt"));
        assert!(!files.contains("build.log"), "ignored files are left out");
        assert_eq!(r.run(&["show", &format!("{cp}:kept.txt")]), "one\nTWO\n");

        // The agent's turn: an edit, a new file, a removed one.
        r.write("kept.txt", "one\nthree\n");
        r.write("src/new.rs", "fn main() {}\n");
        std::fs::remove_file(r.0.join("notes/todo.md")).unwrap();
        let (branch, preview) = read_turn(r.d(), &cp, std::time::Instant::now() + crate::git_process::TIMEOUT).unwrap();
        let diff = preview.files;
        assert_eq!(branch, "main");
        let status = |p: &str| diff.iter().find(|f| f.path() == p).map(|f| f.status);
        assert_eq!(status("kept.txt"), Some(FileStatus::Modified));
        assert_eq!(status("src/new.rs"), Some(FileStatus::Added));
        assert_eq!(status("notes/todo.md"), Some(FileStatus::Deleted));
        assert_eq!(diff.len(), 3, "staged.txt didn't change this turn");

        // Restore: back to before the turn; ignored files stay.
        let done = restore(r.d(), PREFIX, &cp).unwrap().expect("files differ");
        assert_eq!((done.paths.len(), done.error.as_deref()), (3, None));
        assert_eq!(r.read("kept.txt").as_deref(), Some("one\nTWO\n"));
        assert_eq!(r.read("notes/todo.md").as_deref(), Some("a\n"));
        assert!(r.read("src/new.rs").is_none() && !r.0.join("src").exists(), "new files and their folders go");
        assert_eq!(r.read("build.log").as_deref(), Some("noise\n"));
        assert_eq!(std::fs::read(r.0.join(".git/index")).unwrap(), index_before);
        assert_eq!(differs(&r, &cp), 0);
        assert!(restore(r.d(), PREFIX, &cp).unwrap().is_none(), "nothing left to restore");

        // Undo: the turn's files come back.
        undo(r.d(), PREFIX, &done.before, &done.expect, &done.paths).unwrap();
        assert_eq!(r.read("kept.txt").as_deref(), Some("one\nthree\n"));
        assert_eq!(r.read("src/new.rs").as_deref(), Some("fn main() {}\n"));
        assert!(r.read("notes/todo.md").is_none());
        assert_eq!(r.run(&["rev-parse", "HEAD"]), head_before);

        // Deleting the chat removes its refs, and only its own.
        snapshot(r.d(), "refs/molly/checkpoints/other/7", &Allow::default()).unwrap();
        assert_eq!(r.run(&["for-each-ref", PREFIX]).lines().count(), 2);
        delete_refs(r.d(), PREFIX);
        assert_eq!(r.run(&["for-each-ref", "refs/molly/"]).lines().count(), 1, "another Molly's refs stay");
    }

    /// Undo puts back only what the restore changed, and only while it's as the restore left it.
    #[test]
    fn undo_never_reverts_later_work() {
        let r = Repo::new("later");
        let cp = snapshot(r.d(), PREFIX, &Allow::default()).unwrap();
        r.write("kept.txt", "turn\n");
        let done = restore(r.d(), PREFIX, &cp).unwrap().unwrap();
        assert_eq!(r.read("kept.txt").as_deref(), Some("one\ntwo\n"));
        // Later work: an unrelated new file, then an edit to a restored one.
        r.write("mine.txt", "mine\n");
        r.write("kept.txt", "edited after\n");
        assert_eq!(
            undo(r.d(), PREFIX, &done.before, &done.expect, &done.paths),
            Err("Its files changed since then.".to_owned())
        );
        assert_eq!(r.read("kept.txt").as_deref(), Some("edited after\n"), "nothing reverted");
        // Without the edit, Undo goes ahead and leaves the new file alone.
        r.write("kept.txt", "one\ntwo\n");
        undo(r.d(), PREFIX, &done.before, &done.expect, &done.paths).unwrap();
        assert_eq!(r.read("kept.txt").as_deref(), Some("turn\n"));
        assert_eq!(r.read("mine.txt").as_deref(), Some("mine\n"));
    }

    /// A turn that starts ignoring a file the checkpoint holds: restoring and undoing never
    /// lose it.
    #[test]
    fn restore_and_undo_keep_files_that_became_ignored() {
        let r = Repo::new("ignored");
        r.write(".env", "SECRET=1\n");
        let cp = snapshot(r.d(), PREFIX, &Allow::default()).unwrap();
        // The turn ignores .env; the user changes it afterwards.
        r.write(".gitignore", "*.log\n.env\n");
        r.write(".env", "SECRET=2\n");
        let done = restore(r.d(), PREFIX, &cp).unwrap().unwrap();
        assert_eq!(r.read(".gitignore").as_deref(), Some("*.log\n"));
        assert_eq!(r.read(".env").as_deref(), Some("SECRET=1\n"));
        let saved = r.run(&["show", &format!("{}:.env", done.before)]);
        assert_eq!(saved, "SECRET=2\n", "the overwritten version was saved first");
        undo(r.d(), PREFIX, &done.before, &done.expect, &done.paths).unwrap();
        assert_eq!(r.read(".env").as_deref(), Some("SECRET=2\n"), "Undo brings it back instead of deleting it");
        assert_eq!(r.read(".gitignore").as_deref(), Some("*.log\n.env\n"));
    }

    /// A project in a subfolder, with `diff.relative` on: paths stay right.
    #[test]
    fn a_subfolder_restores_at_the_right_paths() {
        let r = Repo::new("subdir");
        r.run(&["config", "diff.relative", "true"]);
        r.write("app/a.txt", "a\n");
        r.write("outside.txt", "x\n");
        let sub = r.0.join("app");
        let d = sub.to_str().unwrap();
        let cp = snapshot(d, PREFIX, &Allow::default()).unwrap();
        r.write("app/a.txt", "changed\n");
        r.write("app/b.txt", "new\n");
        r.write("outside.txt", "y\n");
        let done = restore(d, PREFIX, &cp).unwrap().unwrap();
        assert_eq!(done.paths, vec!["app/a.txt".to_owned(), "app/b.txt".to_owned()]);
        assert_eq!(r.read("app/a.txt").as_deref(), Some("a\n"));
        assert!(r.read("app/b.txt").is_none());
        assert!(r.read("a.txt").is_none(), "nothing written at the repository root");
        assert_eq!(r.read("outside.txt").as_deref(), Some("y\n"), "files outside the folder stay");
    }

    #[test]
    #[cfg(unix)]
    fn a_repository_with_trailing_space_in_its_name_can_restore() {
        let mut r = Repo::new("trailing-space");
        let renamed = r.0.with_file_name(format!("{} ", r.0.file_name().unwrap().to_string_lossy()));
        std::fs::rename(&r.0, &renamed).unwrap();
        r.0 = renamed;
        let cp = snapshot(r.d(), PREFIX, &Allow::default()).unwrap();
        r.write("kept.txt", "changed\n");
        restore(r.d(), PREFIX, &cp).unwrap().unwrap();
        assert_eq!(r.read("kept.txt").as_deref(), Some("one\ntwo\n"));
    }

    #[test]
    fn a_folder_outside_git_has_no_checkpoint() {
        let dir = std::env::temp_dir().join(format!("molly-checkpoints-plain-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let _cleanup = Repo(dir.clone());
        // A temp folder may sit inside a repository on some machines; only check when it doesn't.
        if git(dir.to_str().unwrap(), &["rev-parse", "--show-toplevel"]).is_err() {
            assert!(snapshot(dir.to_str().unwrap(), PREFIX, &Allow::default()).is_err());
        }
    }

    fn app(r: &Repo) -> rune::Runtime<Molly> {
        use rune::{Env, Runtime};
        let mut s = crate::tests::hermetic();
        s.projects.push(crate::state::Project { id: 1, name: "fixture".into(), path: r.d().to_owned() });
        s.select_project(Some(1));
        s.rail.toggle();
        s.rail_tab = crate::state::RailTab::Changes;
        let mut rt = Runtime::new(s, crate::shell::view, (1240.0, 780.0), Env::new(false, 1.0));
        rt.frame(0.0);
        rt
    }

    fn click(rt: &mut rune::Runtime<Molly>, key: &str) {
        rt.invalidate();
        rt.frame(0.0);
        let (x, y) = rt.find(key).unwrap_or_else(|| panic!("{key} should be on screen"));
        rt.pointer_down(x, y);
        rt.pointer_up(x, y);
        rt.frame(0.0);
    }

    #[test]
    fn an_answer_leads_to_its_changes_until_they_are_committed() {
        let r = Repo::new("review");
        let mut rt = app(&r);
        rt.update(|s, _| {
            s.rail.toggle();
            let mut t = crate::thread::Thread::new(1, "Greet".into(), Some(1));
            let user = Item::User {
                text: "Greet them".into(),
                attachments: Vec::new(),
                context: Vec::new(),
                checkpoint: None,
            };
            t.push(user);
            t.push(Item::Tool {
                id: "a".into(),
                name: "Write".into(),
                summary: "hello.txt".into(),
                state: crate::thread::ToolState::Done,
                output: String::new(),
                diffs: Vec::new(),
                steps: Vec::new(),
            });
            t.push(Item::Assistant { text: "Done.".into() });
            s.threads.push(t);
            s.active_thread = Some(1);
        });
        std::fs::write(r.0.join("hello.txt"), "hello").unwrap();
        let read = |rt: &mut rune::Runtime<Molly>| {
            rt.update(|s, _| s.refresh_git());
            for _ in 0..400 {
                rt.update(|s, _| {
                    s.drain_jobs();
                });
                if !rt.state.git_reading() {
                    break;
                }
                std::thread::sleep(std::time::Duration::from_millis(5));
            }
            rt.frame(0.0);
        };
        read(&mut rt);
        click(&mut rt, "msg-2-review");
        assert!(
            rt.state.changes_visible() && rt.state.checkpoints.turn_scope,
            "it opens on what the last message changed"
        );
        git(r.d(), &["add", "."]).unwrap();
        git(r.d(), &["-c", "commit.gpgsign=false", "commit", "-q", "-m", "greet"]).unwrap();
        read(&mut rt);
        assert!(rt.find("msg-2-review").is_none(), "nothing left to review");
    }

    #[test]
    fn a_file_written_whole_says_what_changed_in_it() {
        let r = Repo::new("written");
        let commit = snapshot(r.d(), PREFIX, &Allow::default()).unwrap();
        let mut rt = app(&r);
        r.write("kept.txt", "one\n2\nthree\n");
        r.write("twice.log", "ignored");
        r.write("new.txt", "new\n");
        rt.update(|s, _| {
            let mut t = crate::thread::Thread::new(1, "Write".into(), Some(1));
            t.cwd = Some(r.d().to_owned());
            t.push(Item::User {
                text: "Write them".into(),
                attachments: Vec::new(),
                context: Vec::new(),
                checkpoint: Some(Checkpoint { commit, dir: r.d().to_owned() }),
            });
            for (id, path) in [("a", "kept.txt"), ("b", "twice.log"), ("c", "new.txt"), ("d", "../out.txt")] {
                t.push(Item::Tool {
                    id: id.into(),
                    name: "Write".into(),
                    summary: path.into(),
                    state: crate::thread::ToolState::Done,
                    output: String::new(),
                    diffs: Vec::new(),
                    steps: Vec::new(),
                });
            }
            t.push(Item::Assistant { text: "Done.".into() });
            s.threads.push(t);
            s.active_thread = Some(1);
            s.agents.fake_busy(1, "opencode");
            s.apply_agent_event(crate::agent::AgentMsg {
                thread_id: 1,
                generation: 0,
                event: crate::agent::AgentEvent::Idle { through: 0 },
            });
        });
        assert!(!rt.state.turn_running(1));
        let counts = |s: &Molly| {
            s.threads[0]
                .items
                .iter()
                .filter_map(|i| match i {
                    Item::Tool { diffs, .. } => Some(diffs.first().map(|d| d.stats())),
                    _ => None,
                })
                .collect::<Vec<_>>()
        };
        for _ in 0..400 {
            rt.update(|s, _| {
                s.drain_jobs();
            });
            if counts(&rt.state)[0].is_some() {
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(5));
        }
        assert_eq!(counts(&rt.state), [Some((2, 1)), None, None, None], "what a checkpoint doesn't have stays unknown");
    }

    #[test]
    fn files_a_command_changed_are_listed_under_the_answer() {
        let r = Repo::new("touched");
        r.write("old.txt", "old\n");
        r.write("sub/deep.txt", "a\nb\n");
        let commit = snapshot(r.d(), PREFIX, &Allow::default()).unwrap();
        r.write("kept.txt", "one\n2\n");
        r.write("sub/deep.txt", "a\n");
        r.write("new.md", "new\n");
        r.write("noise.log", "ignored");
        std::fs::remove_file(r.0.join("old.txt")).unwrap();
        let after = |command: &str, busy: bool| {
            let mut rt = app(&r);
            rt.update(|s, _| {
                let chat = |id: usize| {
                    let mut t = crate::thread::Thread::new(id, "Write".into(), Some(1));
                    t.cwd = Some(r.d().to_owned());
                    t.push(Item::User {
                        text: "Write them".into(),
                        attachments: Vec::new(),
                        context: Vec::new(),
                        checkpoint: Some(Checkpoint { commit: commit.clone(), dir: r.d().to_owned() }),
                    });
                    t
                };
                let mut t = chat(1);
                t.push(Item::Tool {
                    id: "a".into(),
                    name: command.into(),
                    summary: "./change.sh".into(),
                    state: crate::thread::ToolState::Done,
                    output: String::new(),
                    diffs: Vec::new(),
                    steps: Vec::new(),
                });
                t.push(Item::Assistant { text: "Done.".into() });
                s.threads.push(t);
                s.threads.push(chat(2));
                s.threads[1].updated_at = 0;
                s.active_thread = Some(1);
                if busy {
                    s.agents.fake_busy(2, "claude");
                }
                s.agents.fake_busy(1, "opencode");
                s.apply_agent_event(crate::agent::AgentMsg {
                    thread_id: 1,
                    generation: 0,
                    event: crate::agent::AgentEvent::Idle { through: 0 },
                });
            });
            for _ in 0..400 {
                rt.update(|s, _| {
                    s.drain_jobs();
                });
                if !rt.state.threads[0].touched.is_empty() && !rt.state.git_reading() {
                    break;
                }
                std::thread::sleep(std::time::Duration::from_millis(1));
            }
            rt.frame(0.0);
            rt
        };
        let rt = after("Bash", false);
        let file = |path: &str, lines, new, gone| Touched { path: path.into(), lines: Some(lines), new, gone };
        assert_eq!(
            rt.state.threads[0].touched[&commit],
            [
                file("kept.txt", (1, 1), false, false),
                file("new.md", (1, 0), true, false),
                file("old.txt", (0, 1), false, true),
                file("sub/deep.txt", (0, 1), false, false),
            ]
        );
        let listed = |rt: &rune::Runtime<Molly>| {
            rt.elements()
                .into_iter()
                .filter_map(|e| e.label)
                .filter(|l| l.starts_with("Open ") && l.contains('.'))
                .collect::<Vec<_>>()
        };
        assert_eq!(
            listed(&rt),
            ["Open kept.txt", "Open new.md", "Open sub/deep.txt"],
            "there's nothing to open of a deleted one"
        );
        assert!(rt.find("msg-2-review").is_some());
        assert!(listed(&after("Read", false)).is_empty(), "reading changes nothing");
        assert!(listed(&after("Bash", true)).is_empty(), "another chat works in the folder");
    }

    /// `git init` in `path`, with its files committed when `commit` is set.
    pub(super) fn nest(r: &Repo, path: &str, commit: bool) {
        let dir = r.0.join(path);
        let dir = dir.to_str().unwrap();
        git(dir, &["init", "-q", "-b", "main"]).unwrap();
        if commit {
            git(dir, &["add", "."]).unwrap();
            git(dir, &["-c", "commit.gpgsign=false", "commit", "-q", "-m", "nested"]).unwrap();
        }
    }

    /// The turn made a repository of its own in the folder (a scaffold, a clone): the rest is
    /// restored and it stays, since the checkpoint has no copy of its files.
    #[test]
    fn a_nested_repository_stays_and_the_rest_is_restored() {
        for commit in [true, false] {
            let r = Repo::new(&format!("nested-{commit}"));
            let cp = snapshot(r.d(), PREFIX, &Allow::default()).unwrap();
            r.write("a.txt", "new\n");
            r.write("kept.txt", "changed\n");
            r.write("site/index.html", "<p>\n");
            nest(&r, "site", commit);
            let done = restore(r.d(), PREFIX, &cp).unwrap().expect("files differ");
            assert_eq!(done.error, None);
            assert!(r.read("a.txt").is_none());
            assert_eq!(r.read("kept.txt").as_deref(), Some("one\ntwo\n"));
            assert_eq!(r.read("site/index.html").as_deref(), Some("<p>\n"));
            assert!(r.0.join("site/.git").is_dir());
            undo(r.d(), PREFIX, &done.before, &done.expect, &done.paths).unwrap();
            assert_eq!(r.read("a.txt").as_deref(), Some("new\n"));
            assert_eq!(r.read("kept.txt").as_deref(), Some("changed\n"));
        }
    }

    /// A repository with no commit yet doesn't stop the next message's checkpoint.
    #[test]
    fn a_nested_repository_without_commits_does_not_block_a_checkpoint() {
        let r = Repo::new("nested-unborn");
        r.write("deep/site/index.html", "<p>\n");
        nest(&r, "deep/site", false);
        r.write("other.txt", "x\n");
        let cp = snapshot(r.d(), PREFIX, &Allow::default()).unwrap();
        assert_eq!(r.run(&["show", &format!("{cp}:other.txt")]), "x\n");
    }

    /// The turn turned a folder the checkpoint holds into a repository: its newer files have no
    /// copy, so they're never overwritten.
    #[test]
    fn restoring_never_overwrites_files_inside_a_nested_repository() {
        for commit in [true, false] {
            let r = Repo::new(&format!("became-nested-{commit}"));
            r.write("site/index.html", "old\n");
            let cp = snapshot(r.d(), PREFIX, &Allow::default()).unwrap();
            nest(&r, "site", commit);
            r.write("site/index.html", "newer\n");
            r.write("kept.txt", "changed\n");
            let done = restore(r.d(), PREFIX, &cp).unwrap().expect("files differ");
            assert_eq!(done.error, None);
            assert_eq!(r.read("site/index.html").as_deref(), Some("newer\n"));
            assert_eq!(r.read("kept.txt").as_deref(), Some("one\ntwo\n"));
        }
    }

    /// Git lists the files of such a folder as plain ones when the outer repository tracks them, and
    /// while it can't read the folder's `.git`.
    #[test]
    fn a_nested_repository_that_git_takes_for_a_plain_folder_is_left_alone() {
        for tracked in [true, false] {
            let r = Repo::new(&format!("plain-nested-{tracked}"));
            r.write("site/index.html", "old\n");
            r.write("site/gone.txt", "old\n");
            if tracked {
                r.run(&["add", "site"]);
                r.run(&["commit", "-qm", "track it"]);
            }
            let cp = snapshot(r.d(), PREFIX, &Allow::default()).unwrap();
            nest(&r, "site", true);
            if !tracked {
                std::fs::rename(r.0.join("site/.git/HEAD"), r.0.join("site/.git/HEAD.away")).unwrap();
            }
            r.write("site/index.html", "newer\n");
            r.write("site/new.txt", "new\n");
            std::fs::remove_file(r.0.join("site/gone.txt")).unwrap();
            let same = |r: &Repo| {
                assert_eq!(r.read("site/index.html").as_deref(), Some("newer\n"));
                assert_eq!(r.read("site/new.txt").as_deref(), Some("new\n"));
                assert_eq!(r.read("site/gone.txt"), None);
            };
            let now = write_tree(r.d(), &[], &Allow::default()).unwrap();
            let listed = changed(r.d(), &now, &cp).unwrap();
            assert_eq!(listed.len(), 3, "Git says nothing of a repository: {listed:?}");
            assert!(apply(r.d(), &cp, &listed, &[]).is_err());
            same(&r);

            r.write("kept.txt", "changed\n");
            let done = restore(r.d(), PREFIX, &cp).unwrap().expect("files differ");
            assert_eq!((done.error, done.paths), (None, vec!["kept.txt".to_owned()]));
            assert_eq!(done.nested.as_deref(), Some("site is its own Git repository, so it was left as it is."));
            assert_eq!(r.read("kept.txt").as_deref(), Some("one\ntwo\n"));
            same(&r);
        }
    }

    #[cfg(unix)]
    #[test]
    fn a_link_to_a_repository_is_restored_like_any_file() {
        let (r, other) = (Repo::new("nested-link"), Repo::new("nested-link-other"));
        std::os::unix::fs::symlink(&other.0, r.0.join("link")).unwrap();
        let cp = snapshot(r.d(), PREFIX, &Allow::default()).unwrap();
        std::fs::remove_file(r.0.join("link")).unwrap();
        r.write("link/a.txt", "in its place\n");
        let done = restore(r.d(), PREFIX, &cp).unwrap().expect("files differ");
        assert_eq!((done.error, done.nested), (None, None));
        assert_eq!(std::fs::read_link(r.0.join("link")).unwrap(), other.0);
        undo(r.d(), PREFIX, &done.before, &done.expect, &done.paths).unwrap();
        assert_eq!(r.read("link/a.txt").as_deref(), Some("in its place\n"));
    }

    /// One of the folders a restore wrote in became a repository before its Undo.
    #[test]
    fn undo_leaves_a_nested_repository_and_puts_the_rest_back() {
        let r = Repo::new("undo-nested");
        r.write("site/index.html", "old\n");
        let cp = snapshot(r.d(), PREFIX, &Allow::default()).unwrap();
        r.write("site/index.html", "newer\n");
        r.write("kept.txt", "changed\n");
        let done = restore(r.d(), PREFIX, &cp).unwrap().expect("files differ");
        nest(&r, "site", true);
        let go = |paths: &[String]| undo(r.d(), PREFIX, &done.before, &done.expect, paths);
        let site = vec!["site/index.html".to_owned()];
        let said = Some("site is its own Git repository, so it was left as it is.".to_owned());
        let left = Undone { error: None, left: Left { paths: site.clone(), said } };
        assert_eq!(go(&site).as_ref(), Ok(&left));
        assert_eq!(r.read("kept.txt").as_deref(), Some("one\ntwo\n"));
        assert_eq!(go(&done.paths), Ok(left));
        assert_eq!(r.read("kept.txt").as_deref(), Some("changed\n"));
        assert_eq!(r.read("site/index.html").as_deref(), Some("old\n"));
    }

    /// Changes one file, deletes one and adds one in `sub`, and changes one beside it. Then restores
    /// and undoes that. Returns whether the files in `sub` went along; the one beside always does.
    #[cfg(unix)]
    fn there_and_back(dir: &Path, sub: &str, between: impl FnOnce()) -> (bool, Option<String>) {
        let (went, nested) = all_there_and_back(dir, &[sub], between);
        (went[0], nested)
    }

    /// The same with several folders at once, each of which goes along or stays as a whole.
    #[cfg(unix)]
    fn all_there_and_back(dir: &Path, subs: &[&str], between: impl FnOnce()) -> (Vec<bool>, Option<String>) {
        let write = |path: &str, said: &str| {
            let path = dir.join(path);
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            std::fs::write(path, said).unwrap();
        };
        let see = || {
            let read = |p: String| std::fs::read_to_string(dir.join(p)).ok();
            let files = |sub: &&str| ["a", "b", "c"].map(|f| read(format!("{sub}/{f}.txt")));
            (subs.iter().map(files).collect::<Vec<_>>(), read("beside.txt".into()))
        };
        for sub in subs {
            for file in ["a", "b"] {
                write(&format!("{sub}/{file}.txt"), "old");
            }
        }
        write("beside.txt", "old");
        between();
        let d = dir.to_str().unwrap();
        let (cp, old) = (snapshot(d, PREFIX, &Allow::default()).unwrap(), see());
        for sub in subs {
            write(&format!("{sub}/a.txt"), "new");
            write(&format!("{sub}/c.txt"), "new");
            std::fs::remove_file(dir.join(sub).join("b.txt")).unwrap();
        }
        write("beside.txt", "new");
        let new = see();
        let done = restore(d, PREFIX, &cp).unwrap().unwrap();
        assert_eq!(done.error, None, "{dir:?}");
        let went = see();
        assert_eq!(went.1, old.1);
        let along: Vec<bool> = (0..subs.len()).map(|n| went.0[n] == old.0[n]).collect();
        assert!((0..subs.len()).all(|n| along[n] || went.0[n] == new.0[n]), "{went:?}");
        assert_eq!(undo(d, PREFIX, &done.before, &done.expect, &done.paths), Ok(Undone::default()));
        assert_eq!(see(), new);
        (along, done.nested)
    }

    #[cfg(unix)]
    #[test]
    fn only_a_git_that_is_or_may_be_a_repository_keeps_a_folder_from_being_restored() {
        use std::os::unix::fs::PermissionsExt;
        let mode = |path: PathBuf, mode| std::fs::set_permissions(path, PermissionsExt::from_mode(mode));
        // What each folder gets at its `.git`, by the folder's name, and whether it still goes along.
        type Make = fn(&Repo, &str);
        let kinds: [(&str, bool, Make); 9] = [
            ("empty-folder", true, |r, git| std::fs::create_dir(r.0.join(git)).unwrap()),
            ("folder-with-a-note", true, |r, git| r.write(&format!("{git}/readme"), "x")),
            ("empty-file", true, |r, git| r.write(git, "")),
            ("other-text", true, |r, git| r.write(git, "hello")),
            ("worktree-that-is-away", false, |r, git| r.write(git, "gitdir: /nowhere/.git/worktrees/x\n")),
            ("git-init-only-head-yet", false, |r, git| r.write(&format!("{git}/HEAD"), "ref: refs/heads/main\n")),
            ("git-init-only-objects-yet", false, |r, git| {
                std::fs::create_dir_all(r.0.join(git).join("objects")).unwrap()
            }),
            ("unreadable-folder", false, |r, git| nest(r, git.strip_suffix("/.git").unwrap(), true)),
            ("repository", false, |r, git| nest(r, git.strip_suffix("/.git").unwrap(), true)),
        ];
        let names = kinds.map(|(name, ..)| name);
        for tracked in [false, true] {
            let r = Repo::new(&format!("git-kinds-{tracked}"));
            let unreadable = r.0.join("unreadable-folder/.git");
            // All at once: what one is doesn't change what happens to another.
            let (went, nested) = all_there_and_back(&r.0, &names, || {
                if tracked {
                    r.run(&["add", "."]);
                    r.run(&["commit", "-qm", "track them"]);
                }
                for (name, _, make) in &kinds {
                    make(&r, &format!("{name}/.git"));
                }
                mode(unreadable.clone(), 0).unwrap();
            });
            let _ = mode(unreadable.clone(), 0o755);
            for ((name, goes, _), went) in kinds.iter().zip(went) {
                assert_eq!(went, *goes, "{name}, tracked: {tracked}");
            }
            // Git itself has one entry for the last kind, which didn't change.
            let mut stay: Vec<&str> = kinds
                .iter()
                .filter(|(name, goes, _)| !goes && (tracked || *name != "repository"))
                .map(|k| k.0)
                .collect();
            stay.sort_unstable();
            let said = format!(
                "{} and {} more are their own Git repositories, so they were left as they are.",
                stay[0],
                stay.len() - 1
            );
            assert_eq!(nested, Some(said), "tracked: {tracked}");
        }
    }

    #[cfg(unix)]
    #[test]
    fn projects_of_every_kind_are_restored_and_undone() {
        use std::os::unix::fs::symlink;
        let (r, out) = (Repo::new("kinds"), Repo::empty("kinds-out"));
        let all = |dir: &Path| assert_eq!(there_and_back(dir, "s", || {}), (true, None), "{dir:?}");
        all(&r.0);
        let (beside, inside) = (out.0.join("worktree"), r.0.join("copies/one"));
        for (branch, dir) in [("x", &beside), ("y", &inside)] {
            r.run(&["worktree", "add", "-q", dir.to_str().unwrap(), "-b", branch]);
            all(dir);
        }
        all(&r.0);
        let lib = Repo::new("kinds-lib");
        r.run(&["-c", "protocol.file.allow=always", "submodule", "add", "-q", lib.d(), "lib"]);
        all(&r.0.join("lib"));
        all(&r.0);
        all(&r.0.join("deep/project"));
        symlink(r.0.join("deep"), out.0.join("deep")).unwrap();
        symlink(&r.0, out.0.join("root")).unwrap();
        all(&out.0.join("deep/project"));
        all(&out.0.join("root"));
        r.write("code/one/f.txt", "x\n");
        nest(&r, "code/one", true);
        all(&r.0.join("code/one"));
        all(&r.0);
    }

    /// What Molly can't look into may be a repository: a folder it can't open, and a `.git` that
    /// leads to a drive that's away. It doesn't say that it is one, and restores the rest.
    #[cfg(unix)]
    #[test]
    fn a_folder_that_cannot_be_looked_into_does_not_stop_the_rest() {
        use std::os::unix::fs::{PermissionsExt, symlink};
        for (closed, beside) in [(true, true), (true, false), (false, true), (false, false)] {
            let r = Repo::new(&format!("unseen-{closed}-{beside}"));
            r.write("s/a.txt", "old\n");
            let cp = snapshot(r.d(), PREFIX, &Allow::default()).unwrap();
            r.write("s/a.txt", "new\n");
            if beside {
                r.write("kept.txt", "changed\n");
            }
            let mode = |mode| std::fs::set_permissions(r.0.join("s"), PermissionsExt::from_mode(mode)).unwrap();
            if closed {
                mode(0);
            } else {
                symlink("/nowhere", r.0.join("s/.git")).unwrap();
            }
            let done = restore(r.d(), PREFIX, &cp);
            mode(0o755);
            let done = done.unwrap().unwrap();
            assert_eq!((done.nested, done.error.as_deref()), (None, Some(SOME_LEFT)));
            assert_eq!(done.paths.len(), usize::from(beside));
            assert_eq!(r.read("s/a.txt").as_deref(), Some("new\n"));
            assert_eq!(r.read("kept.txt").as_deref(), Some("one\ntwo\n"));
        }
    }

    /// A restore of `site/index.html`, `site/added.txt` (gone again) and `kept.txt`, its Undo on screen.
    fn restored_in_app(name: &str) -> (Repo, Molly) {
        let (r, mut s) = (Repo::new(name), crate::tests::hermetic());
        restored_in(&r, &mut s);
        (r, s)
    }

    pub(super) fn restored_in(r: &Repo, s: &mut Molly) {
        r.write("site/index.html", "old\n");
        s.threads.push(Thread::new(7, "Chat".into(), None));
        let cp = snapshot(r.d(), &s.ref_prefix(7), &Allow::default()).unwrap();
        for file in ["site/index.html", "site/added.txt", "kept.txt"] {
            r.write(file, "work\n");
        }
        let done = restore(r.d(), &s.ref_prefix(7), &cp).unwrap().unwrap();
        s.restored(7, r.d().to_owned(), "Tidy up", done);
    }

    /// What the restore's files say, what's on screen, and whether Undo is there.
    pub(super) fn after_undo(r: &Repo, s: &mut Molly) -> ([Option<String>; 3], Option<String>, bool) {
        s.undo_restore();
        let files = ["site/index.html", "site/added.txt", "kept.txt"].map(|f| r.read(f));
        let toast = s.toast.as_ref();
        (files, toast.map(|t| t.message.clone()), toast.is_some_and(|t| s.restore_undo_on(t)))
    }

    pub(super) const SITE_LEFT: &str = "site is its own Git repository, so it was left as it is.";

    #[test]
    fn what_an_undo_left_can_be_undone_later() {
        let said = |text: &str| Some(text.to_owned());
        for newer in [false, true] {
            let (r, mut s) = restored_in_app(&format!("undo-later-{newer}"));
            nest(&r, "site", true);
            // Pressed again while it's still a repository, it does nothing more.
            for _ in 0..2 {
                let there = [said("old\n"), None, said("work\n")];
                assert_eq!(after_undo(&r, &mut s), (there, said(SITE_LEFT), true));
            }
            assert_eq!(s.threads[0].items.len(), 1, "the chat still tells of the restore");
            std::fs::rename(r.0.join("site/.git"), r.0.join("away")).unwrap();
            // Newer work in what came back stays, and in what was left it's never overwritten.
            r.write("kept.txt", "newest\n");
            if newer {
                r.write("site/index.html", "newer\n");
                let refused = said("Couldn't undo the restore. Its files changed since then.");
                let there = [said("newer\n"), None, said("newest\n")];
                assert_eq!(after_undo(&r, &mut s), (there, refused, true));
                s.expire_undo(7);
                assert!(s.checkpoints.undo.is_none(), "a new turn ends it");
            } else {
                let there = [said("work\n"), said("work\n"), said("newest\n")];
                assert_eq!(after_undo(&r, &mut s), (there, None, false));
                assert!(s.threads[0].items.is_empty() && s.checkpoints.undo.is_none());
            }
        }
    }

    #[cfg(unix)]
    #[test]
    fn an_undo_does_not_call_a_folder_it_cannot_look_into_a_repository() {
        let (r, mut s) = restored_in_app("undo-unseen");
        std::os::unix::fs::symlink("/nowhere", r.0.join("site/.git")).unwrap();
        let (files, said, offered) = after_undo(&r, &mut s);
        assert_eq!(files, [Some("old\n".to_owned()), None, Some("work\n".to_owned())]);
        assert_eq!((said.as_deref(), offered), (Some("Couldn't restore every file."), true));
    }

    /// Molly was closed during the Undo, before it wrote anything.
    #[test]
    fn an_undo_that_the_next_launch_finishes_says_the_same() {
        let (r, mut s) = restored_in_app("undo-launch");
        let u = s.checkpoints.undo.take().unwrap();
        s.toast = None;
        let mark = cut_off::mark(&s.ref_prefix(7));
        let now = commit(r.d(), &write_tree(r.d(), &u.paths, &Allow::default()).unwrap()).unwrap();
        r.run(&["update-ref", &mark, &now]);
        s.checkpoints.underway = Some(cut_off::Underway::undo(&u));
        nest(&r, "site", true);
        s.finish_restore();
        let toast = s.toast.as_ref().unwrap();
        assert_eq!((toast.message.as_str(), s.restore_undo_on(toast)), (SITE_LEFT, true));
        assert_eq!(
            (r.read("site/index.html").as_deref(), r.read("kept.txt").as_deref()),
            (Some("old\n"), Some("work\n"))
        );
        std::fs::rename(r.0.join("site/.git"), r.0.join("away")).unwrap();
        let there = ["work\n"; 3].map(|f| Some(f.to_owned()));
        assert_eq!(after_undo(&r, &mut s), (there, None, false));
        assert!(s.threads[0].items.is_empty());
    }

    /// The reverse: files that were in a nested repository when the checkpoint was taken.
    #[test]
    fn files_left_by_a_nested_repository_are_not_deleted() {
        let r = Repo::new("was-nested");
        r.write("site/index.html", "<p>\n");
        nest(&r, "site", true);
        let cp = snapshot(r.d(), PREFIX, &Allow::default()).unwrap();
        std::fs::remove_dir_all(r.0.join("site/.git")).unwrap();
        r.write("kept.txt", "changed\n");
        restore(r.d(), PREFIX, &cp).unwrap().expect("files differ");
        assert_eq!(r.read("site/index.html").as_deref(), Some("<p>\n"));
        assert_eq!(r.read("kept.txt").as_deref(), Some("one\ntwo\n"));
    }

    /// An ignored file is still saved before it's overwritten when a nested repository took the
    /// place of files the checkpoint holds.
    #[test]
    fn a_nested_repository_does_not_stop_ignored_files_being_saved() {
        let r = Repo::new("nested-ignored");
        r.write(".env", "SECRET=1\n");
        r.write(".aaa/index.html", "old\n");
        let cp = snapshot(r.d(), PREFIX, &Allow::default()).unwrap();
        nest(&r, ".aaa", true);
        r.write(".gitignore", "*.log\n.env\n");
        r.write(".env", "SECRET=2\n");
        let done = restore(r.d(), PREFIX, &cp).unwrap().expect("files differ");
        assert_eq!(r.read(".env").as_deref(), Some("SECRET=1\n"));
        assert_eq!(r.run(&["show", &format!("{}:.env", done.before)]), "SECRET=2\n");
    }

    /// A folder took a file's place and holds something Git ignores: it isn't deleted to make
    /// room for the file.
    #[test]
    fn a_folder_with_ignored_files_is_not_replaced_by_a_file() {
        let r = Repo::new("file-to-folder");
        r.write("notes", "a file\n");
        let cp = snapshot(r.d(), PREFIX, &Allow::default()).unwrap();
        std::fs::remove_file(r.0.join("notes")).unwrap();
        r.write("notes/keep.log", "only copy\n");
        r.write("kept.txt", "changed\n");
        let done = restore(r.d(), PREFIX, &cp).unwrap().expect("files differ");
        assert_eq!(r.read("notes/keep.log").as_deref(), Some("only copy\n"));
        assert!(done.error.as_deref().is_some_and(|e| e.contains("notes")), "{:?}", done.error);
        assert_eq!(r.read("kept.txt").as_deref(), Some("one\ntwo\n"), "the rest is restored");
    }

    /// What the restore itself put in a file's place, or in its folder's, goes first. So it's never in
    /// the way of the Undo.
    #[test]
    fn a_file_and_a_folder_that_took_turns_are_restored_and_undone() {
        let odd = if cfg!(windows) { "notes/a b" } else { "notes/a\\b" };
        for (n, (old, new)) in
            [(odd, "notes"), ("notes", odd), ("Notes/in/x", "notes"), ("notes", "Notes/in/x")].into_iter().enumerate()
        {
            let r = Repo::new(&format!("took-turns-{n}"));
            r.write(old, "old\n");
            let cp = snapshot(r.d(), PREFIX, &Allow::default()).unwrap();
            let first = r.0.join(old.split('/').next().unwrap());
            if first.is_dir() { std::fs::remove_dir_all(first) } else { std::fs::remove_file(first) }.unwrap();
            r.write(new, "new\n");
            let done = restore(r.d(), PREFIX, &cp).unwrap().unwrap();
            assert_eq!((r.read(old).as_deref(), done.error.as_deref()), (Some("old\n"), None), "{old} for {new}");
            assert_eq!(undo(r.d(), PREFIX, &done.before, &done.expect, &done.paths), Ok(Undone::default()));
            assert_eq!(r.read(new).as_deref(), Some("new\n"), "{new} for {old}");
        }
    }

    #[test]
    fn the_chat_says_which_repository_a_restore_left_alone() {
        let r = Repo::new("nested-app");
        let cp = snapshot(r.d(), PREFIX, &Allow::default()).unwrap();
        r.write("site/index.html", "<p>\n");
        nest(&r, "site", true);
        r.write("kept.txt", "changed\n");
        let mut rt = app(&r);
        let mut t = crate::thread::Thread::new(7, "Here".into(), Some(1));
        t.push(Item::User {
            text: "Make a site".into(),
            attachments: Vec::new(),
            context: Vec::new(),
            checkpoint: Some(Checkpoint { commit: cp, dir: r.d().to_owned() }),
        });
        rt.state.threads.push(t);
        rt.state.active_thread = Some(7);
        rt.state.restore_message(7, 0);
        let left = "site is its own Git repository, so it was left as it is.";
        assert_eq!(rt.state.toast.as_ref().unwrap().message, format!("1 file restored. {left}"));
        assert!(matches!(rt.state.threads[0].items.last(), Some(Item::Notice { text, .. }) if text.ends_with(left)));

        // Only that folder differs now.
        rt.state.restore_message(7, 0);
        assert_eq!(rt.state.toast.as_ref().unwrap().message, format!("No files to restore. {left}"));
    }

    #[cfg(unix)]
    #[test]
    fn a_removal_failure_reports_partial_restore_and_can_undo_it() {
        use std::os::unix::fs::PermissionsExt;

        let r = Repo::new("partial-removal");
        let cp = snapshot(r.d(), PREFIX, &Allow::default()).unwrap();
        r.write("a-new.txt", "removed before the failure");
        r.write("z-locked/extra.txt", "cannot remove");
        r.write("kept.txt", "changed after the checkpoint");
        let mut rt = app(&r);
        let mut t = crate::thread::Thread::new(7, "Here".into(), Some(1));
        t.push(Item::User {
            text: "Change files".into(),
            attachments: Vec::new(),
            context: Vec::new(),
            checkpoint: Some(Checkpoint { commit: cp, dir: r.d().to_owned() }),
        });
        rt.state.threads.push(t);
        rt.state.active_thread = Some(7);

        let locked = r.0.join("z-locked");
        std::fs::set_permissions(&locked, std::fs::Permissions::from_mode(0o555)).unwrap();
        rt.state.restore_message(7, 0);
        std::fs::set_permissions(&locked, std::fs::Permissions::from_mode(0o755)).unwrap();

        let toast = rt.state.toast.as_ref().unwrap();
        assert!(toast.message.starts_with("Couldn't restore every file."), "{}", toast.message);
        assert!(toast.message.contains("z-locked/extra.txt"), "{}", toast.message);
        assert!(rt.state.restore_undo_on(toast));
        assert!(r.read("a-new.txt").is_none());
        assert_eq!(r.read("z-locked/extra.txt").as_deref(), Some("cannot remove"));
        assert_eq!(r.read("kept.txt").as_deref(), Some("changed after the checkpoint"));
        assert!(
            !rt.state.threads[0]
                .items
                .iter()
                .any(|i| matches!(i, Item::Notice { text, .. } if text.starts_with("Files restored")))
        );

        rt.state.undo_restore();
        assert_eq!(r.read("a-new.txt").as_deref(), Some("removed before the failure"));
        assert_eq!(r.read("z-locked/extra.txt").as_deref(), Some("cannot remove"));
    }

    fn send_with_test_provider(rt: &mut rune::Runtime<Molly>, store: &Repo, message: &str) -> usize {
        rt.state.store = Some(crate::store::Store::open_at(store.0.clone()).0);
        crate::tests::turn_on(rt.state.providers.iter_mut().find(|p| p.id == "claude").unwrap());
        rt.state.composer.text = message.into();
        rt.state.send_composer();
        rt.state.active_thread.unwrap()
    }

    fn checkpoint_without_running_agent(rt: &mut rune::Runtime<Molly>, store: &Repo, message: &str) -> usize {
        let id = send_with_test_provider(rt, store, message);
        rt.state.hold_pending_turns(id);
        rt.state.threads.iter_mut().find(|t| t.id == id).unwrap().held.clear();
        rt.state.refresh_thread_status(id);
        id
    }

    #[test]
    fn checkpoint_failure_holds_the_message_until_an_explicit_choice() {
        for bypass in [false, true] {
            let r = Repo::new(if bypass { "bypass-checkpoint" } else { "retry-checkpoint" });
            let store = Repo::empty("failed-checkpoint-store");
            r.write(".git/refs/molly", "blocks the checkpoint ref");
            let mut rt = app(&r);
            let tid = send_with_test_provider(&mut rt, &store, "Keep this message");
            assert!(rt.state.agents.pending_delivery().is_empty());
            assert!(rt.state.threads[0].waiting_for_checkpoint());
            assert_eq!(rt.state.threads[0].held[0].text, "Keep this message");
            let failure = rt.state.threads[0]
                .items
                .iter()
                .position(|i| {
                    matches!(i, Item::Notice { action: Some(NoticeAction::CheckpointFailed), error: true, .. })
                })
                .unwrap();
            rt.state.resume_held();
            assert!(rt.state.agents.pending_delivery().is_empty());

            if bypass {
                rt.state.send_without_checkpoint(tid, failure);
            } else {
                rt.state.retry_checkpoint(tid, failure);
                assert!(rt.state.agents.pending_delivery().is_empty(), "a failed retry must still hold the message");
                std::fs::remove_file(r.0.join(".git/refs/molly")).unwrap();
                let retry = rt.state.threads[0].items.len() - 1;
                rt.state.retry_checkpoint(tid, retry);
            }
            assert!(rt.state.threads[0].held.is_empty());
            assert!(!rt.state.threads[0].waiting_for_checkpoint());
            assert_eq!(rt.state.latest_checkpoint().is_some(), !bypass);
            assert_eq!(rt.state.agents.pending_delivery()[&tid][0].text, "Keep this message");
        }
    }

    #[test]
    fn discarding_a_failed_checkpoint_message_unblocks_the_next_message() {
        let r = Repo::new("discard-checkpoint");
        let store = Repo::empty("discard-checkpoint-store");
        r.write(".git/refs/molly", "blocks the checkpoint ref");
        let mut rt = app(&r);
        let id = send_with_test_provider(&mut rt, &store, "Discard this");
        let notice = rt.state.threads[0]
            .items
            .iter()
            .position(|i| matches!(i, Item::Notice { action: Some(NoticeAction::CheckpointFailed), .. }))
            .unwrap();
        rt.state.send_to_chat(id, "Keep this".into(), vec![], vec![]);
        assert_eq!(rt.state.threads[0].held.len(), 2);
        rt.state.discard_checkpoint_message(id, notice + 1);
        assert_eq!(rt.state.threads[0].held.len(), 2);
        std::fs::remove_file(r.0.join(".git/refs/molly")).unwrap();
        // The other choices are under the line's arrow.
        click(&mut rt, &format!("run-{notice}"));
        rt.settle_all();
        click(&mut rt, &format!("notice-checkpoint-discard-{notice}"));
        assert!(rt.state.threads[0].held.is_empty());
        assert!(!rt.state.threads[0].waiting_for_checkpoint());
        let pending = rt.state.agents.pending_delivery();
        assert_eq!(pending[&id].len(), 1);
        assert_eq!(pending[&id][0].text, "Keep this");
        rt.state.discard_checkpoint_message(id, notice);
        assert_eq!(rt.state.agents.pending_delivery()[&id].len(), 1);
        let t = &rt.state.threads[0];
        assert!(matches!(t.items[0], Item::Notice { action: None, .. }));
        assert!(matches!(t.items.last(), Some(Item::User { checkpoint: Some(_), .. })));
        for resumed in [false, true] {
            let seed = crate::handoff::seed(t, "claude", resumed);
            assert!(seed.contains("User: Keep this"));
            assert!(!seed.contains("Discard this"));
        }
        rt.state.threads[0].push(Item::Assistant { text: "x".repeat(161_000) });
        let summary = crate::handoff::seed(&rt.state.threads[0], "claude", false);
        assert!(summary.contains("First request:\nUser: Keep this"));
        assert!(!summary.contains("Discard this"), "the chat title must not leak discarded text either");
    }

    #[test]
    fn discarding_a_failed_message_drops_held_and_queued_retries_of_that_message() {
        let r = Repo::new("discard-duplicate-checkpoint");
        let store = Repo::empty("discard-duplicate-checkpoint-store");
        r.write(".git/refs/molly", "blocks the checkpoint ref");
        let mut rt = app(&r);
        let id = send_with_test_provider(&mut rt, &store, "Discard this");
        let notice = rt.state.threads[0].items.len() - 1;
        let retry_notice = notice + 1;
        rt.state.threads[0].push(Item::Notice {
            text: "Retry".into(),
            error: true,
            action: Some(NoticeAction::SendAgain),
        });
        rt.state.send_again(id, retry_notice);
        let t = &mut rt.state.threads[0];
        assert_eq!(t.held.len(), 1, "it is already waiting, so sending again adds no copy");
        // Workspaces saved by older versions can hold copies.
        t.held.push(t.held[0].clone());
        assert_eq!(t.held[1].checkpoint_message, Some(0));
        let mut queued_retry = t.held[1].clone();
        queued_retry.provider_message = queued_retry.checkpoint_message.take();
        t.queued.push(queued_retry);
        rt.state.send_to_chat(id, "Keep this".into(), vec![], vec![]);
        std::fs::remove_file(r.0.join(".git/refs/molly")).unwrap();
        rt.state.discard_checkpoint_message(id, notice);
        let t = &rt.state.threads[0];
        assert!(t.held.is_empty());
        assert!(t.queued.is_empty());
        let pending = rt.state.agents.pending_delivery();
        assert_eq!(pending[&id].len(), 1);
        assert_eq!(pending[&id][0].text, "Keep this");
        assert!(matches!(t.items.last(), Some(Item::User { checkpoint: Some(_), .. })));
    }

    #[test]
    fn discarding_a_failed_retry_preserves_the_original_message_and_reply() {
        let r = Repo::new("discard-answered-retry");
        r.write(".git/refs/molly", "blocks the checkpoint ref");
        let mut rt = app(&r);
        crate::tests::turn_on(rt.state.providers.iter_mut().find(|p| p.id == "claude").unwrap());
        let mut t = Thread::new(1, "Already sent".into(), Some(1));
        t.provider = "claude".into();
        t.cwd = Some(r.d().to_owned());
        let original =
            Item::User { text: "Already sent".into(), attachments: vec![], context: vec![], checkpoint: None };
        let reply = Item::Assistant { text: "An answer to the original".into() };
        t.push(original.clone());
        t.push(reply.clone());
        t.push(Item::Notice { text: "Retry".into(), error: true, action: Some(NoticeAction::SendAgain) });
        rt.state.threads.push(t);
        rt.state.send_again(1, 2);
        let t = &rt.state.threads[0];
        assert!(t.waiting_for_checkpoint());
        assert_eq!(t.held[0].checkpoint_message, Some(0));
        let failure = t.items.len() - 1;
        rt.state.discard_checkpoint_message(1, failure);
        let t = &rt.state.threads[0];
        assert!(!t.waiting_for_checkpoint());
        assert!(t.held.is_empty());
        assert!(rt.state.agents.pending_delivery().is_empty());
        assert_eq!(&t.items[..2], &[original, reply]);
        assert_eq!(t.title, "Already sent");
    }

    #[test]
    fn discarding_retargets_other_provider_retries_and_revokes_its_own() {
        let mut t = Thread::new(1, "Chat".into(), None);
        let user =
            |text: &str| Item::User { text: text.into(), attachments: vec![], context: vec![], checkpoint: None };
        let retry = |newer_messages| Item::Notice {
            text: "Retry".into(),
            error: true,
            action: Some(NoticeAction::ProviderUnavailable { newer_messages }),
        };
        t.items =
            vec![user("Earlier prompt"), user("Discard this"), retry(1), retry(0), user("Later prompt"), retry(0)];
        let mut discarded = Prompt::new("Discard this", vec![]);
        discarded.checkpoint_message = Some(1);
        let mut later = Prompt::new("Later prompt", vec![]);
        later.checkpoint_message = Some(2);
        later.provider_message = Some(2);
        t.held.push(later);
        discard_checkpoint_user_message(&mut t, &discarded, 2);
        assert!(matches!(
            t.items[2],
            Item::Notice { action: Some(NoticeAction::ProviderUnavailable { newer_messages: 0 }), .. }
        ));
        assert!(matches!(t.items[3], Item::Notice { action: None, .. }));
        assert!(matches!(
            t.items[5],
            Item::Notice { action: Some(NoticeAction::ProviderUnavailable { newer_messages: 0 }), .. }
        ));
        assert_eq!(t.held[0].provider_message, Some(1));
        assert_eq!(t.held[0].checkpoint_message, Some(1));
    }

    #[test]
    fn discarding_a_workflow_step_pauses_it_for_retry() {
        use crate::workflow::{Phase, Workflow};

        let r = Repo::new("discard-workflow");
        let store = Repo::empty("discard-workflow-store");
        r.write(".git/refs/molly", "blocks the checkpoint ref");
        let mut rt = app(&r);
        rt.state.store = Some(crate::store::Store::open_at(store.0.clone()).0);
        crate::tests::turn_on(rt.state.providers.iter_mut().find(|p| p.id == "claude").unwrap());
        let mut t = crate::thread::Thread::new(1, "Workflow chat".into(), Some(1));
        t.provider = "claude".into();
        t.cwd = Some(r.d().to_owned());
        t.workflow = Some(Workflow {
            steps: vec!["Run this step".into()],
            review: true,
            interval: None,
            phase: Phase::Ready,
            cursor: 0,
            completed: 0,
            provider: t.provider.clone(),
            model: None,
            ..Default::default()
        });
        rt.state.threads.push(t);
        rt.state.run_step(1);
        let t = &rt.state.threads[0];
        assert_eq!(t.workflow.as_ref().unwrap().phase, Phase::Running);
        assert!(t.waiting_for_checkpoint());
        assert_eq!(t.held[0].checkpoint_message, Some(0));
        let notice = t.items.len() - 1;
        rt.state.discard_checkpoint_message(1, notice);
        let w = rt.state.threads[0].workflow.as_ref().unwrap();
        assert_eq!(w.phase, Phase::Interrupted);
        assert_eq!(w.cursor, 0);
        assert!(rt.state.agents.pending_delivery().is_empty());
        std::fs::remove_file(r.0.join(".git/refs/molly")).unwrap();
        rt.state.run_step(1);
        assert_eq!(rt.state.agents.pending_delivery()[&1][0].text, "Run this step");
    }

    #[test]
    fn discarding_a_subagent_message_releases_the_parent_waiter() {
        let r = Repo::new("discard-subagent");
        r.write(".git/refs/molly", "blocks the checkpoint ref");
        let mut rt = app(&r);
        crate::tests::turn_on(rt.state.providers.iter_mut().find(|p| p.id == "claude").unwrap());
        let mut parent = crate::thread::Thread::new(1, "Parent chat".into(), Some(1));
        parent.provider = "claude".into();
        parent.cwd = Some(r.d().to_owned());
        rt.state.threads.push(parent);
        rt.state.next_thread_id = 2;
        let (call, answers) =
            crate::browser_agent::Call::new(1, "delegate_task", serde_json::json!({"prompt": "Discard this task"}));
        rt.state.start_delegate(call);
        let child = &rt.state.threads[0];
        assert!(child.waiting_for_checkpoint());
        assert_eq!(child.held[0].checkpoint_message, Some(0));
        assert!(rt.state.delegated.contains_key(&2));
        assert!(matches!(answers.try_recv(), Err(std::sync::mpsc::TryRecvError::Empty)));
        let notice = child.items.len() - 1;
        rt.state.discard_checkpoint_message(2, notice);
        assert!(!rt.state.delegated.contains_key(&2));
        let reason = answers.try_recv().unwrap().unwrap_err();
        assert!(reason.contains("discarded before it was sent"));
        assert_eq!(rt.state.threads[0].delegate_result, Some(Err(reason)));
        assert!(rt.state.agents.pending_delivery().is_empty());
    }

    #[test]
    fn a_deferred_provider_send_checkpoints_the_right_message_at_send_time() {
        let r = Repo::new("deferred-provider");
        let store = Repo::empty("deferred-provider-store");
        let mut rt = app(&r);
        rt.state.store = Some(crate::store::Store::open_at(store.0.clone()).0);
        rt.state.composer.text = "First deferred message".into();
        rt.state.send_composer();
        let tid = rt.state.active_thread.unwrap();
        rt.state.send_to_chat(tid, "Second deferred message".into(), vec![], vec![]);
        assert!(rt.state.threads[0].items.iter().all(|i| !matches!(i, Item::User { checkpoint: Some(_), .. })));
        let notice = rt.state.threads[0]
            .items
            .iter()
            .position(|i| matches!(i, Item::Notice { action: Some(NoticeAction::ProviderUnavailable { .. }), .. }))
            .unwrap();
        r.write("kept.txt", "edited while waiting for a provider");
        crate::tests::turn_on(rt.state.providers.iter_mut().find(|p| p.id == "claude").unwrap());
        rt.state.send_again(tid, notice);
        let mut user_items = rt.state.threads[0].items.iter().filter(|i| matches!(i, Item::User { .. }));
        assert!(matches!(user_items.next(), Some(Item::User { checkpoint: Some(cp), .. })
            if r.run(&["show", &format!("{}:kept.txt", cp.commit)]) == "edited while waiting for a provider"));
        assert!(matches!(user_items.next(), Some(Item::User { checkpoint: None, .. })));
    }

    #[test]
    fn no_repository_does_not_block_the_message() {
        let r = Repo::empty("no-repo");
        let store = Repo::empty("no-repo-store");
        let mut rt = app(&r);
        let tid = send_with_test_provider(&mut rt, &store, "Ask from a plain folder");
        assert!(rt.state.threads[0].held.is_empty());
        assert!(!rt.state.threads[0].waiting_for_checkpoint());
        assert!(rt.state.latest_checkpoint().is_none());
        assert_eq!(rt.state.agents.pending_delivery()[&tid][0].text, "Ask from a plain folder");
    }

    /// A chat in a repository: sending checkpoints the message, the Changes tab can show only
    /// the last message's changes, and Restore files puts the files back at once, with Undo.
    #[test]
    fn turns_are_checkpointed_shown_and_restored_in_the_app() {
        let r = Repo::new("app");
        let store = Repo::empty("app-store");
        let mut rt = app(&r);

        // Work from before the chat is part of the checkpoint taken when the message is sent.
        r.write("early.txt", "before the chat\n");
        let tid = checkpoint_without_running_agent(&mut rt, &store, "Change kept.txt");
        let cp = rt.state.latest_checkpoint().expect("the message has a checkpoint");
        assert_eq!(r.run(&["rev-parse", &format!("{}/{cp}", rt.state.ref_prefix(tid))]).trim(), cp);
        assert!(matches!(&rt.state.threads[0].items[0], Item::User { checkpoint: Some(c), .. } if c.dir == r.d()));
        assert!(rt.state.threads[0].preparing.is_none() && rt.state.threads[0].held.is_empty());

        // The turn edits a file; All changes shows it too, Last message shows only it.
        r.write("kept.txt", "one\nthree\n");
        r.write("other.txt", "later\n");
        rt.state.refresh_rail_diff();
        rt.invalidate();
        rt.frame(0.0);
        assert_eq!(rt.state.rail_diffs.files().len(), 3);
        click(&mut rt, "changes-scope");
        click(&mut rt, "changes-scope-turn");
        assert!(rt.state.checkpoints.turn_scope);
        let paths: Vec<&str> = rt.state.rail_diffs.files().iter().map(|f| f.path()).collect();
        assert_eq!(paths.len(), 2, "{paths:?}");

        // While a commit is written it shows all that can go in, and after that the message's changes again.
        rt.state.refresh_git();
        rt.update(|s, tx| {
            s.git_step(tx);
            s.sync_turn_diff();
        });
        assert!(rt.state.writing_commit());
        assert_eq!(rt.state.rail_diffs.files().len(), 3);
        rt.frame(0.0);
        click(&mut rt, "git-commit-close");
        rt.state.sync_turn_diff();
        assert!(!rt.state.writing_commit() && rt.state.rail_diffs.files().len() == 2);
        rt.invalidate();
        rt.frame(0.0);
        click(&mut rt, "changes-scope");
        click(&mut rt, "changes-scope-all");
        assert!(!rt.state.checkpoints.turn_scope);

        // The latest message shows Restore files at rest, and restores without asking.
        assert_eq!(rt.state.restore_action(tid, 0), Some(false));
        click(&mut rt, "msg-0-restore");
        assert_eq!(rt.state.overlay, None, "no confirmation: the toast has Undo");
        assert_eq!(r.read("kept.txt").as_deref(), Some("one\ntwo\n"));
        assert!(r.read("other.txt").is_none());
        let notice = "Files restored to before “Change kept.txt”.";
        assert!(matches!(rt.state.threads[0].items.last(), Some(Item::Notice { text, .. }) if text == notice));
        assert_eq!(rt.state.toast.as_ref().map(|t| t.message.as_str()), Some("2 files restored"));

        // The box says it, so the chat doesn't until that's gone.
        let says =
            |rt: &rune::Runtime<Molly>, words: &str| rt.elements().iter().any(|e| e.text.as_deref() == Some(words));
        rt.frame(0.0);
        assert!(says(&rt, "2 files restored") && !says(&rt, notice));
        let on_box = rt.state.toast.take();
        rt.invalidate();
        rt.frame(0.0);
        assert!(says(&rt, notice), "closed, it's kept in the chat");
        rt.state.toast = on_box;
        rt.invalidate();
        rt.frame(0.0);
        // The box takes what's pressed on it, so it has to be down at the foot of the chat by now.
        rt.frame(1.0);
        rt.frame(0.0);

        // Undo puts the turn's files back and takes the notice out again.
        rt.frame(0.0);
        rt.settle_all();
        rt.frame(0.0);
        click(&mut rt, "toast-undo");
        assert_eq!(r.read("kept.txt").as_deref(), Some("one\nthree\n"));
        assert_eq!(r.read("other.txt").as_deref(), Some("later\n"));
        assert!(!rt.state.threads[0].items.iter().any(|i| matches!(i, Item::Notice { text, .. } if text == notice)));

        // Restoring again, then a new message: its turn ends the Undo.
        click(&mut rt, "msg-0-restore");
        assert!(rt.state.toast.as_ref().is_some_and(|t| rt.state.restore_undo_on(t)));
        rt.state.composer.text = "Next".into();
        rt.state.send_composer();
        assert!(rt.state.checkpoints.undo.is_none(), "a new turn ends the restore's Undo");
        assert!(!rt.state.told_on_box(&rt.state.threads[0], 1), "the chat says it from here on");
        assert!(rt.state.toast.as_ref().is_none_or(|t| !rt.state.restore_undo_on(t)));

        // While the chat is setting up, Restore stays visible but refuses.
        rt.state.threads[0].preparing = Some("Working".into());
        assert_eq!(rt.state.restore_action(tid, 0), Some(true));
        rt.state.restore_message(tid, 0);
        assert_eq!(rt.state.toast.as_ref().map(|t| t.message.as_str()), Some("Stop the agent before restoring files."));
        rt.state.threads[0].preparing = None;

        // Deleting the chat removes its refs.
        rt.state.delete_thread(tid);
        assert!(r.run(&["for-each-ref", "refs/molly/"]).is_empty());
    }

    #[test]
    fn a_turn_waiting_for_restore_expires_its_undo() {
        let r = Repo::new("undo-waiting-turn");
        let store = Repo::empty("undo-waiting-turn-store");
        let mut rt = app(&r);
        let tid = checkpoint_without_running_agent(&mut rt, &store, "Checkpoint this folder");
        r.write("kept.txt", "changed\n");

        rt.state.defer_jobs();
        rt.state.restore_message(tid, 0);
        let mut other = crate::thread::Thread::new(2, "Other chat".into(), Some(1));
        other.cwd = Some(r.d().to_owned());
        rt.state.threads.push(other);
        rt.state.dispatch_turn(2, Prompt::new("Continue working", Vec::new()));
        assert_eq!(rt.state.checkpoints.waiting, [2]);
        rt.state.finish_jobs();

        assert_eq!(r.read("kept.txt").as_deref(), Some("one\ntwo\n"));
        assert!(rt.state.checkpoints.waiting.is_empty());
        assert!(rt.state.checkpoints.undo.is_none(), "a turn released by the restore must expire its Undo");
        assert!(rt.state.toast.as_ref().is_none_or(|t| !rt.state.restore_undo_on(t)));
    }

    /// A checkpoint that lands after its chat was archived sends nothing; one whose chat was
    /// deleted takes its ref with it.
    #[test]
    #[cfg(unix)]
    fn a_turn_through_a_symlink_waits_for_restore() {
        let r = Repo::new("restore-alias");
        let store = Repo::empty("restore-alias-store");
        let mut alias = r.0.as_os_str().to_os_string();
        alias.push("-alias");
        let alias = PathBuf::from(alias);
        std::os::unix::fs::symlink(&r.0, &alias).unwrap();

        let mut rt = app(&r);
        let tid = checkpoint_without_running_agent(&mut rt, &store, "Checkpoint this folder");
        r.write("kept.txt", "changed\n");
        rt.state.defer_jobs();
        rt.state.restore_message(tid, 0);

        rt.state.open_project_folder(&alias);
        let mut other = crate::thread::Thread::new(tid + 1, "Other chat".into(), rt.state.active_project);
        other.cwd = Some(alias.to_string_lossy().into_owned());
        rt.state.threads.push(other);
        rt.state.dispatch_turn(tid + 1, Prompt::new("Continue working", Vec::new()));
        let waiting = rt.state.checkpoints.waiting.clone();
        rt.state.finish_jobs();
        std::fs::remove_file(&alias).unwrap();

        assert_eq!(waiting, [tid + 1]);
        assert_eq!(r.read("kept.txt").as_deref(), Some("one\ntwo\n"));
        assert!(rt.state.checkpoints.undo.is_none());
    }

    #[test]
    fn a_checkpoint_landing_late_never_starts_a_hidden_turn() {
        let r = Repo::new("late");
        let mut rt = app(&r);
        let mut t = crate::thread::Thread::new(3, "Later".into(), Some(1));
        t.cwd = Some(r.d().to_owned());
        t.push(Item::User { text: "go".into(), attachments: Vec::new(), context: Vec::new(), checkpoint: None });
        t.preparing = Some("Saving your files as they are".into());
        t.held.push(Prompt::new("go", Vec::new()));
        t.archived = true;
        rt.state.threads.push(t);
        let prefix = rt.state.ref_prefix(3);
        let commit = snapshot(r.d(), &prefix, &Allow::default()).unwrap();
        rt.state.checkpoint_ready(3, 0, 0, r.d().to_owned(), prefix.clone(), Ok(Some(commit.clone())));
        let t = rt.state.threads.iter().find(|t| t.id == 3).unwrap();
        assert!(t.held.is_empty() && t.preparing.is_none());
        assert!(
            matches!(t.items.last(), Some(Item::Notice { action: Some(NoticeAction::SendAgain), .. })),
            "unsent, with Send message again"
        );

        rt.state.threads.retain(|t| t.id != 3);
        rt.state.checkpoint_ready(3, 0, 0, r.d().to_owned(), prefix.clone(), Ok(Some(commit)));
        assert!(r.run(&["for-each-ref", &prefix]).is_empty(), "a deleted chat's late checkpoint goes");
    }

    #[test]
    fn checkpoints_saved_before_their_folder_was_recorded_still_load() {
        let old: Item = serde_json::from_str(r#"{"kind":"user","text":"a","checkpoint":"abc"}"#).unwrap();
        assert!(
            matches!(old, Item::User { checkpoint: Some(Checkpoint { ref commit, ref dir }), .. } if commit == "abc" && dir.is_empty())
        );
        let new = Item::User {
            text: "a".into(),
            attachments: Vec::new(),
            context: Vec::new(),
            checkpoint: Some(Checkpoint { commit: "abc".into(), dir: "/p".into() }),
        };
        assert_eq!(serde_json::from_str::<Item>(&serde_json::to_string(&new).unwrap()).unwrap(), new);
    }

    /// With activity notifications off, a chat off screen and a confirmation stay quiet, but a
    /// failed restore still says so.
    #[test]
    fn a_failed_restore_shows_with_activity_notifications_off() {
        let r = Repo::new("quiet");
        let mut rt = app(&r);
        rt.state.settings.activity_toasts = false;
        let mut t = crate::thread::Thread::new(6, "Here".into(), Some(1));
        t.cwd = Some(r.d().to_owned());
        let missing = "0".repeat(40);
        t.push(Item::User {
            text: "hi".into(),
            attachments: Vec::new(),
            context: Vec::new(),
            checkpoint: Some(Checkpoint { commit: missing, dir: r.d().to_owned() }),
        });
        rt.state.threads.push(t);
        rt.state.threads.push(crate::thread::Thread::new(7, "Elsewhere".into(), Some(1)));
        rt.state.active_thread = Some(6);
        rt.state.notify_chat(7, "is ready");
        rt.state.notify_activity("Cloned molly");
        assert!(rt.state.toast.is_none());
        rt.state.restore_message(6, 0);
        let toast = rt.state.toast.as_ref().map(|t| t.message.as_str()).unwrap_or_default();
        assert!(toast.starts_with("Couldn't restore the files."), "{toast:?}");
    }

    #[test]
    fn a_busy_checkout_keeps_restore_visible_but_disabled() {
        let r = Repo::new("restore-busy");
        let store = Repo::empty("restore-busy-store");
        for (theme, mode) in [("light", crate::state::ColorMode::Light), ("dark", crate::state::ColorMode::Dark)] {
            let mut rt = app(&r);
            rt.state.settings.color_mode = mode;
            checkpoint_without_running_agent(&mut rt, &store, "Change kept.txt");
            rt.state.threads[0].preparing = Some("Working".into());
            rt.state.toast = None;
            r.write("kept.txt", "not restored\n");
            rt.invalidate();
            rt.frame(0.016);
            assert!(rt.find("msg-0-restore").is_some());
            click(&mut rt, "msg-0-restore");
            assert_eq!(r.read("kept.txt").as_deref(), Some("not restored\n"));
            assert!(rt.state.toast.is_none());
            crate::tests::snap_window(&mut rt, &format!("restore-busy-{theme}"));
            rt.state.threads[0].preparing = None;
            rt.invalidate();
            rt.frame(0.016);
            click(&mut rt, "msg-0-restore");
            assert!(rt.state.checkpoints.undo.is_some());
        }
    }

    /// A worktree chat whose worktree is gone never restores into the project folder.
    #[test]
    fn a_missing_worktree_offers_no_restore() {
        let r = Repo::new("wt-gone");
        let mut rt = app(&r);
        let wt = r.0.join("wt-missing").to_string_lossy().into_owned();
        let mut t = crate::thread::Thread::new(5, "Worktree chat".into(), Some(1));
        t.cwd = Some(wt.clone());
        t.worktree_branch = Some("molly/x".into());
        let commit = snapshot(r.d(), PREFIX, &Allow::default()).unwrap();
        t.push(Item::User {
            text: "hi".into(),
            attachments: Vec::new(),
            context: Vec::new(),
            checkpoint: Some(Checkpoint { commit: commit.clone(), dir: wt }),
        });
        rt.state.threads.push(t);
        assert_eq!(rt.state.chat_folder(5), None, "no fall back to the project folder");
        assert_eq!(rt.state.restore_action(5, 0), None);
        // A checkpoint taken elsewhere than the chat's folder now doesn't restore either.
        let t = rt.state.threads.iter_mut().find(|t| t.id == 5).unwrap();
        t.worktree_branch = None;
        t.cwd = Some(r.d().to_owned());
        assert_eq!(rt.state.chat_folder(5).as_deref(), Some(r.d()));
        assert_eq!(rt.state.restore_action(5, 0), None);
        r.write("kept.txt", "changed\n");
        rt.state.restore_message(5, 0);
        assert_eq!(r.read("kept.txt").as_deref(), Some("changed\n"));
    }
}
