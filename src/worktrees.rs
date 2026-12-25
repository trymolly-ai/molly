//! Worktree cleanup. Archiving a chat removes its worktree when it has no changes, no ignored
//! files worth keeping and no commits outside a branch (never `--force`) and keeps the branch;
//! using the chat again re-creates it from that branch before the turn. Deleting a chat removes
//! its worktree by the same checks, and one that stays is still listed. Settings › Own copies
//! lists each worktree's status with Open chat and Remove worktree. Launch clears git's records of Molly's own
//! worktree folders that are gone. Branches are never deleted; git always runs on a job.

use std::collections::{HashMap, HashSet};
use std::path::Path;
use std::sync::mpsc::{Receiver, RecvTimeoutError};
use std::time::{Duration, Instant};

use crate::streamer::{self, one_line, text};
use rune::{El, col, icon, row};
use rune_kit::Kit;
use serde::{Deserialize, Serialize};

use crate::agent::conn::Ending;
use crate::git_process::{self, Cancel};
use crate::jobs::Apply;
use crate::overlays::dialogs;
use crate::overlays::dialogs::action_btn as button;
use crate::pages::empty::empty;
use crate::pages::settings::{just_done, list_row, row_action, setting_group};
use crate::state::{EnvMode, JustNow, Molly, Overlay, Route, SettingsSection, Toast};
use crate::theme;
use crate::thread::{Item, NoticeAction};
use crate::trust::GitStep;

mod underway;
use underway::Underway;

/// Ignored folders that a build or install makes again, so losing them loses nothing.
const REGENERABLE: [&str; 8] =
    ["node_modules", "target", "dist", "build", ".next", ".turbo", "__pycache__", ".DS_Store"];

/// What a worktree's folder holds, read on a job.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Status {
    Clean,
    /// Something that would be lost with it.
    Holds(Contents),
    /// The folder is gone.
    Missing,
    Unreadable,
}

/// What removing a worktree would delete for good (paths from its root).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Contents {
    /// Changed or untracked files.
    pub changed: Vec<String>,
    /// Commits only the worktree's detached HEAD holds.
    pub commits: Vec<String>,
    /// Files and folders git ignores that nothing would make again (a `.env`, a local
    /// database). Folders end in `/`.
    pub ignored: Vec<String>,
}

impl Contents {
    /// Each kind of thing it holds, counted.
    fn counts(&self) -> Vec<String> {
        let folder = self.ignored.iter().any(|p| p.ends_with('/'));
        [
            (self.changed.len(), "changed file"),
            (self.commits.len(), "loose commit"),
            (self.ignored.len(), if folder { "ignored item" } else { "ignored file" }),
        ]
        .into_iter()
        .filter(|(n, _)| *n > 0)
        .map(|(n, what)| counted(n, what))
        .collect()
    }

    /// Whether an agent's or your own work is in it, and not only files that Git ignores.
    fn has_work(&self) -> bool {
        !self.changed.is_empty() || !self.commits.is_empty()
    }

    /// What the remove dialog lists, a line for each kind.
    fn losses(&self) -> Vec<String> {
        let mut lines = Vec::new();
        if !self.changed.is_empty() {
            lines.push(format!("{}: {}", counted(self.changed.len(), "changed file"), some_of(&self.changed)));
        }
        if !self.commits.is_empty() {
            lines.push(format!(
                "{} that {} on a branch",
                counted(self.commits.len(), "commit"),
                if self.commits.len() == 1 { "isn’t" } else { "aren’t" }
            ));
        }
        if !self.ignored.is_empty() {
            lines.push(format!("Files that Git ignores: {}", some_of(&self.ignored)));
        }
        lines
    }
}

fn counted(n: usize, what: &str) -> String {
    format!("{n} {what}{}", if n == 1 { "" } else { "s" })
}

/// "a", "a and b", "a, b and c".
fn listing(names: &[&str]) -> String {
    match names {
        [] => String::new(),
        [one] => (*one).to_owned(),
        [first @ .., last] => format!("{} and {last}", first.join(", ")),
    }
}

/// Up to three of the paths, and how many more there are.
fn some_of(paths: &[String]) -> String {
    let mut names: Vec<&str> = paths.iter().take(3).map(String::as_str).collect();
    let more = format!("{} more", paths.len().saturating_sub(3));
    if paths.len() > 3 {
        names.push(&more);
    }
    listing(&names)
}

impl Status {
    pub fn label(&self) -> String {
        match self {
            Status::Clean => "No changes".to_owned(),
            Status::Holds(contents) => contents.counts().join(", "),
            Status::Missing => "Folder missing".to_owned(),
            Status::Unreadable => "Can’t verify changes. Check folder access and Git.".to_owned(),
        }
    }
}

/// The one action a worktree toast offers.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ToastAction {
    OpenWorktrees,
    /// Re-create this chat's worktree.
    Undo(usize),
}

/// The worktree of a deleted chat, until its folder is gone. It's saved with the chat's removal,
/// so a folder that stays (it holds work, or Molly quit first) can still be found in Settings.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Leftover {
    /// The deleted chat's id, which no other chat gets.
    pub id: usize,
    pub title: String,
    pub path: String,
    #[serde(default)]
    pub branch: String,
}

impl Leftover {
    /// What `t` leaves on disk when it's deleted.
    pub(crate) fn of(t: &crate::thread::Thread) -> Option<Leftover> {
        if t.worktree_parked || t.host.is_some() {
            return None;
        }
        Some(Leftover { id: t.id, title: t.title.clone(), path: t.cwd.clone()?, branch: t.worktree_branch.clone()? })
    }
}

#[derive(Default)]
pub struct Worktrees {
    /// Each listed worktree's status, by the id of the chat it was made for.
    pub status: HashMap<usize, Status>,
    /// Worktrees whose chats were deleted.
    pub leftovers: Vec<Leftover>,
    /// The Worktrees page is on screen (statuses are read as it opens).
    pub shown: bool,
    read_generation: u64,
    /// The action for the toast showing this message.
    pub toast: Option<(String, ToastAction)>,
    /// Git owns these folders until the removal or archive job returns.
    pub removing: HashSet<usize>,
    preparing: HashMap<usize, Cancel>,
}

fn git(dir: &str, args: &[&str]) -> Result<String, String> {
    // Status reads never take the user's index lock.
    let out =
        git_process::run(crate::agent::git_command().arg("-C").arg(dir).args(args).env("GIT_OPTIONAL_LOCKS", "0"))?;
    git_result(out)
}

fn git_result(out: std::process::Output) -> Result<String, String> {
    if out.status.success() {
        Ok(String::from_utf8_lossy(&out.stdout).into_owned())
    } else {
        Err(String::from_utf8_lossy(&out.stderr).trim().to_owned())
    }
}

pub fn read_status(path: &str) -> Status {
    match std::fs::metadata(path) {
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Status::Missing,
        Ok(m) if m.is_dir() => {}
        _ => return Status::Unreadable,
    }
    let contents = || {
        Ok::<_, String>(Contents {
            changed: changed_files(path)?,
            commits: loose_commits(path)?,
            ignored: ignored_files(path)?,
        })
    };
    match contents() {
        Ok(contents) if contents == Contents::default() => Status::Clean,
        Ok(contents) => Status::Holds(contents),
        Err(_) => Status::Unreadable,
    }
}

/// Changed and untracked files, whatever the user's settings hide from `git status`.
fn changed_files(path: &str) -> Result<Vec<String>, String> {
    let read = |untracked| {
        git(path, &["-c", "core.quotePath=false", "status", "--porcelain", "--ignore-submodules=none", untracked])
    };
    // Too many new files to list one by one: their folders will do.
    let out = read("--untracked-files=all").or_else(|_| read("--untracked-files=normal"))?;
    Ok(out.lines().filter_map(|l| l.get(3..)).map(str::to_owned).collect())
}

/// Commits the worktree's detached HEAD reaches and no branch or tag does. Only the worktree
/// names them, so they go with it.
fn loose_commits(path: &str) -> Result<Vec<String>, String> {
    match git(path, &["symbolic-ref", "-q", "HEAD"]) {
        Ok(_) => Ok(Vec::new()),
        Err(e) if e.is_empty() => unreferenced(path, "HEAD"),
        Err(e) => Err(e),
    }
}

fn unreferenced(dir: &str, commit: &str) -> Result<Vec<String>, String> {
    let out = git(dir, &["rev-list", commit, "--not", "--branches", "--tags", "--remotes"])?;
    Ok(out.lines().map(str::to_owned).collect())
}

/// The branch checked out in the folder, which the agent may have switched.
pub(crate) fn current_branch(path: &str) -> Option<String> {
    git(path, &["symbolic-ref", "-q", "HEAD"]).ok()?.trim_end().strip_prefix("refs/heads/").map(str::to_owned)
}

/// Ignored files and folders in the worktree that nothing would make again; `git worktree
/// remove` deletes them without asking.
fn ignored_files(path: &str) -> Result<Vec<String>, String> {
    let out = git(path, &["ls-files", "--others", "--ignored", "--exclude-standard", "--directory", "-z"])?;
    let mut files: Vec<String> = Vec::new();
    for p in out.split('\0').filter(|p| !p.is_empty() && !p.split('/').any(|part| REGENERABLE.contains(&part))) {
        // Git can list a folder and then what's in it.
        if !files.last().is_some_and(|last| last.ends_with('/') && p.starts_with(last.as_str())) {
            files.push(p.to_owned());
        }
    }
    Ok(files)
}

/// `git worktree remove`, with `--force` only when the user agreed to lose changes. Git
/// refuses to remove a main working tree, so this only ever removes a linked worktree.
pub fn remove(path: &str, force: bool) -> Result<(), String> {
    // Build output alone can take minutes to delete.
    let deadline = Instant::now() + git_process::COPY_LIMIT;
    // Only one with nothing to lose is noted: that one can be made whole again.
    if force {
        return remove_until(path, true, None, deadline).map_err(|(e, _)| e);
    }
    let mut underway = Underway::begin(Path::new(path), None, deadline)?;
    underway.removing().map_err(|e| e.to_string())?;
    let removed = remove_until(path, false, Some(&underway), deadline);
    if let Err((_, true)) = removed {
        put_back(path, path);
    }
    underway.done();
    removed.map_err(|(e, _)| e)
}

/// An error says whether some of the folder may be gone already.
fn remove_until(path: &str, force: bool, underway: Option<&Underway>, deadline: Instant) -> Result<(), (String, bool)> {
    let run = |from: &str, args: &[&str]| {
        let mut git = crate::agent::git_command();
        // Named, since Git takes a folder without a `.git` for a repository only when told to.
        git.arg("-C").arg(from).arg("--git-dir").arg(from).args(args);
        let held = underway.map(Underway::held).transpose().map_err(|e| (e.to_string(), false))?;
        let out = match held {
            Some(held) => git_process::run_holding(&mut git, held, None, deadline),
            None => git_process::run_until(&mut git, None, None, deadline),
        };
        git_result(out.map_err(|e| (e, true))?).map(|_| ()).map_err(|e| {
            let part = e.contains("failed to delete");
            (e, part)
        })
    };
    // Git makes its own check for changes, which must see new files too.
    let mut args = vec!["-c", "status.showUntrackedFiles=normal", "worktree", "remove"];
    if force {
        args.push("--force");
    }
    args.push(path);
    // Run from the repository's own git folder: Windows won't delete a folder a process works
    // in, and `git -C <worktree>` would be working in the very folder it removes.
    let from = git(path, &["rev-parse", "--path-format=absolute", "--git-common-dir"])
        .map(|dir| crate::agent::git_path_line(&dir).to_owned())
        .unwrap_or_else(|_| path.to_owned());
    let mut removed = run(&from, &args);
    // On Windows something that just ended in the folder (an agent, a shell) can hold it a
    // moment longer: git then leaves the emptied folder behind, or deletes nothing yet.
    let dir = Path::new(path);
    let tries = if cfg!(windows) { 10 } else { 0 };
    for _ in 0..tries {
        if !dir.exists() {
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(500));
        if std::fs::read_dir(dir).is_ok_and(|mut d| d.next().is_none()) {
            let _ = std::fs::remove_dir(dir);
        } else if !force && read_status(path) == Status::Clean {
            removed = run(&from, &args);
        } else {
            break;
        }
    }
    if !dir.exists() {
        return Ok(());
    }
    // Nothing of the copy is left. An app that works in the folder, such as an editor the agent
    // opened, still holds it on Windows, and the copy can come back in it.
    if std::fs::read_dir(dir).is_ok_and(|mut d| d.next().is_none()) {
        return Ok(());
    }
    removed
}

/// Fills a folder whose removal was cut off with the files that went. It was clean, so the
/// last commit has them all; what is there stays as it is.
fn put_back(repo: &str, path: &str) {
    // The link to the repository can be among them.
    if !Path::new(path).join(".git").exists() {
        let _ = git(repo, &["worktree", "repair", path]);
        if !Path::new(path).join(".git").exists() {
            return;
        }
    }
    let _ = git_process::run_until(
        crate::agent::git_command().arg("-C").arg(path).args(["checkout-index", "--all", "--quiet"]),
        None,
        None,
        Instant::now() + git_process::COPY_LIMIT,
    );
}

/// Whether Git was cut off while it filled this folder: it writes the index last, and only then
/// unlocks it. Anything else there is someone's.
fn half_made(path: &str) -> bool {
    let link = Path::new(path).join(".git");
    if !link.exists() {
        return std::fs::read_dir(path).is_ok_and(|mut d| d.next().is_none());
    }
    git(path, &["rev-parse", "--absolute-git-dir"]).is_ok_and(|dir| {
        let record = Path::new(crate::agent::git_path_line(&dir));
        record.join("locked").exists() && !record.join("index").exists()
    })
}

/// Molly was cut off while Git worked in this folder. Git may have gone on alone; if it was cut
/// off too, a folder half removed is whole again after this. One half made is made again when
/// its chat needs it.
fn finish_cut_off(repos: &[String], path: &str) {
    let Ok(underway) = Underway::begin(Path::new(path), None, Instant::now() + git_process::COPY_LIMIT) else { return };
    if underway.half_removed && Path::new(path).is_dir() {
        for repo in repos {
            put_back(repo, path);
            if Path::new(path).join(".git").exists() {
                break;
            }
        }
    }
    underway.done();
}

/// Clears git's record of a worktree folder that's gone; only that one, never other worktrees
/// (on a drive that isn't mounted, say). A record that alone names some commits stays. Returns
/// the branch the folder was on, which its agent may have switched.
fn forget(repo: &str, path: &str) -> Option<String> {
    if !matches!(Path::new(path).try_exists(), Ok(false)) {
        return None;
    }
    let on = recorded(repo, path);
    if !matches!(&on, Some(Head::Commit(c)) if !unreferenced(repo, c).is_ok_and(|c| c.is_empty())) {
        let _ = git(repo, &["worktree", "remove", "--force", path]);
    }
    match on {
        Some(Head::Branch(branch)) => Some(branch),
        _ => None,
    }
}

enum Head {
    Branch(String),
    Commit(String),
}

/// Where a worktree is, by git's own record of it, which outlives the folder.
fn recorded(repo: &str, path: &str) -> Option<Head> {
    let list = git(repo, &["worktree", "list", "--porcelain", "-z"]).ok()?;
    // The folder is gone, so only its parent can be resolved.
    let real = |p: &str| Some(Path::new(p).parent()?.canonicalize().ok()?.join(Path::new(p).file_name()?));
    let same = |listed: &str| listed == path || real(listed).is_some_and(|l| Some(l) == real(path));
    list.split("\0\0").find_map(|record| {
        let mut fields = record.split('\0');
        same(fields.next()?.strip_prefix("worktree ")?).then_some(())?;
        let commit = fields.next()?.strip_prefix("HEAD ")?;
        fields.find_map(|f| match f.strip_prefix("branch refs/heads/") {
            Some(branch) => Some(Head::Branch(branch.to_owned())),
            None => (f == "detached").then(|| Head::Commit(commit.to_owned())),
        })
    })
}

/// Returns whether this checkout reused an existing branch instead of creating one.
pub(crate) fn checkout(
    repo: &str,
    path: &Path,
    branch: &str,
    create_branch: bool,
    cancel: Option<&Cancel>,
    deadline: Instant,
) -> Result<bool, String> {
    let parent = path.parent().ok_or("There’s no folder to put it in.")?;
    std::fs::create_dir_all(parent).map_err(|e| format!("Molly can’t make a folder for it. {e}"))?;
    let underway = Underway::begin(path, cancel, deadline)?;
    let made = checkout_underway(repo, path, branch, create_branch, &underway, cancel, deadline);
    underway.done();
    made
}

fn checkout_underway(
    repo: &str,
    path: &Path,
    branch: &str,
    create_branch: bool,
    underway: &Underway,
    cancel: Option<&Cancel>,
    deadline: Instant,
) -> Result<bool, String> {
    let run = |args: &[&str], dir: &str| {
        git_process::run_holding(
            crate::agent::git_command().arg("-C").arg(dir).args(args),
            underway.held().map_err(|e| e.to_string())?,
            cancel,
            deadline,
        )
    };
    let parent = path.parent().ok_or("There’s no folder to put it in.")?;
    let expected = parent
        .canonicalize()
        .map_err(|e| format!("Molly can’t open the folder it goes in. {e}"))?
        .join(path.file_name().ok_or("There’s no folder to put it in.")?);
    let target = path.to_str().ok_or("Its folder’s name has characters Molly can’t use.")?;
    let reference = format!("refs/heads/{branch}");
    let list = git_result(run(&["worktree", "list", "--porcelain", "-z"], repo)?)?;
    let mut records = list.split("\0\0").filter_map(|record| {
        let mut fields = record.split('\0');
        let listed = fields.next()?.strip_prefix("worktree ")?;
        let head = fields.next()?.strip_prefix("HEAD ")?;
        let branch = fields.find_map(|field| field.strip_prefix("branch "));
        Some((listed, head, branch))
    });
    let there = || match std::fs::symlink_metadata(path) {
        Ok(metadata) => Ok(Some(metadata)),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(e) => Err(format!("Molly can’t look in its folder. {e}")),
    };
    let mut occupied = there()?;
    if let Some((_, head, found_branch)) = records.find(|(listed, ..)| {
        let listed = Path::new(listed);
        listed == path
            || listed
                .parent()
                .and_then(|parent| parent.canonicalize().ok())
                .zip(listed.file_name())
                .is_some_and(|(parent, name)| parent.join(name) == expected)
    }) {
        // Nobody has worked in half a folder, and an agent would take the rest for deleted.
        // Twice, since Git leaves one it was cut off in locked.
        let forget = || run(&["worktree", "remove", "--force", "--force", target], repo).and_then(git_result);
        let mut forgotten = false;
        if occupied.as_ref().is_some_and(|m| m.is_dir())
            && found_branch == Some(reference.as_str())
            && half_made(target)
        {
            forgotten = forget().is_ok();
            if there()?.is_some() {
                std::fs::remove_dir_all(path)
                    .map_err(|e| format!("Molly couldn’t clear the unfinished copy: {target}. {e}"))?;
            }
            occupied = None;
        }
        if found_branch.is_none() && occupied.is_none() {
            let loose =
                git_result(run(&["rev-list", "--count", head, "--not", "--branches", "--tags", "--remotes"], repo)?)?;
            if loose.trim() != "0" {
                return Err(format!(
                    "Its last commits aren’t on a branch. To keep them, make a branch at {}, then try again.",
                    head.get(..10).unwrap_or(head)
                ));
            }
        } else if found_branch != Some(reference.as_str()) {
            return Err(format!("Its folder is on another branch now: {target}"));
        }
        if let Some(metadata) = &occupied {
            let root = git_result(run(&["rev-parse", "--show-toplevel"], target)?)?;
            let root = Path::new(crate::agent::git_path_line(&root));
            let common = |dir| {
                git_result(run(&["rev-parse", "--path-format=absolute", "--git-common-dir"], dir)?).and_then(|out| {
                    Path::new(crate::agent::git_path_line(&out)).canonicalize().map_err(|e| e.to_string())
                })
            };
            if metadata.is_dir()
                && root.canonicalize().is_ok_and(|root| root == expected)
                && common(repo)? == common(target)?
                && git_result(run(&["symbolic-ref", "HEAD"], target)?)?.trim_end() == reference
            {
                return Ok(true);
            }
            return Err(format!("Something else is in its folder. Move that away, then try again: {target}"));
        }
        if !forgotten {
            forget()?;
        }
    }
    let branch_status = run(&["show-ref", "--verify", "--quiet", &reference], repo)?;
    let exists = match branch_status.status.code() {
        Some(0) => true,
        Some(1) => false,
        _ => {
            return Err(git_result(branch_status)
                .err()
                .filter(|e| !e.is_empty())
                .unwrap_or_else(|| "Git couldn’t check its branch.".into()));
        }
    };
    if occupied
        .is_some_and(|m| !m.is_dir() || !std::fs::read_dir(path).is_ok_and(|mut entries| entries.next().is_none()))
    {
        return Err(format!("Something else is in its folder. Move that away, then try again: {target}"));
    }
    if exists {
        git_result(run(&["worktree", "add", "--", target, branch], repo)?)?;
        Ok(true)
    } else if !create_branch {
        Err(format!("Its branch, {branch}, no longer exists."))
    } else {
        git_result(run(&["worktree", "add", "-b", branch, "--", target], repo)?)?;
        Ok(false)
    }
}

/// Checks out an existing branch again without replacing unrelated folders.
#[cfg(test)]
fn recreate(repo: &str, path: &str, branch: &str) -> Result<(), String> {
    recreate_until(repo, path, branch, None)
}

fn recreate_until(repo: &str, path: &str, branch: &str, cancel: Option<&Cancel>) -> Result<(), String> {
    checkout(repo, Path::new(path), branch, false, cancel, Instant::now() + git_process::COPY_LIMIT).map(|_| ())
}

#[derive(Debug, PartialEq, Eq)]
pub enum Parked {
    /// Removed (or already gone); the branch stays.
    Removed,
    /// Kept because of what it holds.
    Kept(Status),
    /// Git wouldn't remove it for another reason (a locked worktree): left alone.
    Failed,
}

/// Removes a worktree with nothing to lose; keeps one with changes or ignored files.
pub fn park(path: &str) -> Parked {
    match read_status(path) {
        Status::Missing => Parked::Removed,
        Status::Unreadable => Parked::Failed,
        Status::Clean => match remove(path, false) {
            Ok(()) => Parked::Removed,
            Err(_) => match read_status(path) {
                st @ Status::Holds(_) => Parked::Kept(st),
                _ => Parked::Failed,
            },
        },
        st => Parked::Kept(st),
    }
}

/// Whether any of `folders` is `path` or inside it.
fn in_use(path: &str, folders: &[String]) -> bool {
    let real = |p: &str| Path::new(p).canonicalize().unwrap_or_else(|_| Path::new(p).to_path_buf());
    let path = real(path);
    folders.iter().any(|f| real(f).starts_with(&path))
}

/// What stayed of a deleted chat. `title` is quoted already.
fn kept_message(title: &str, status: &Status) -> String {
    let what = if matches!(status, Status::Holds(contents) if !contents.has_work()) {
        "files that Git ignores"
    } else {
        "work"
    };
    format!("Kept the {what} of {title}.")
}

fn wait_for_checkout_intent(saved: Receiver<bool>, cancel: &Cancel) -> Result<(), String> {
    let deadline = Instant::now() + Duration::from_secs(2);
    loop {
        if cancel.cancelled() {
            return Err("Making the copy was canceled.".into());
        }
        let remaining = deadline.saturating_duration_since(Instant::now());
        match saved.recv_timeout(remaining.min(Duration::from_millis(25))) {
            Ok(true) => return Ok(()),
            Err(RecvTimeoutError::Timeout) if !remaining.is_zero() => continue,
            _ => return Err("Molly couldn’t save this chat first, so it didn’t start.".into()),
        }
    }
}

fn quoted(title: &str) -> String {
    format!("“{}”", crate::overlays::toast::short_title(title))
}

/// Whether the branch has work that neither the project's main branch nor its folder has.
fn not_in_project(path: &str, branch: &str) -> bool {
    let revision = format!("refs/heads/{branch}");
    let base = git(path, &["symbolic-ref", "-q", "refs/remotes/origin/HEAD"])
        .ok()
        .map(|r| r.trim().to_owned())
        .or_else(|| {
            ["refs/heads/main", "refs/heads/master"]
                .into_iter()
                .find(|r| git(path, &["show-ref", "--verify", "--quiet", r]).is_ok())
                .map(str::to_owned)
        });
    // What the project's own folder is on, which may be ahead of what was pushed.
    let folder = "main-worktree/HEAD".to_owned();
    let has = |place: &String| {
        if git(path, &["merge-base", "--is-ancestor", &revision, place]).is_ok() {
            return true;
        }
        // Squashed into it: merging would change nothing. Git before 2.38 can't say.
        let tree = git(path, &["rev-parse", &format!("{place}^{{tree}}")]);
        git(path, &["merge-tree", "--write-tree", place, &revision])
            .is_ok_and(|merged| tree.is_ok_and(|tree| merged == tree))
    };
    let there: Vec<String> =
        base.into_iter().chain([folder]).filter(|r| git(path, &["rev-parse", "-q", "--verify", r]).is_ok()).collect();
    !there.is_empty() && !there.iter().any(has)
}

impl Molly {
    pub(crate) fn cancel_worktree(&self, id: usize) {
        if let Some(cancel) = self.worktrees.preparing.get(&id) {
            cancel.cancel();
        }
    }

    fn spawn_checkout(&mut self, id: usize, work: impl FnOnce(&Cancel) -> Apply + Send + 'static) -> bool {
        let cancel = Cancel::default();
        self.worktrees.preparing.insert(id, cancel.clone());
        if self.try_spawn_job(move || {
            let apply = work(&cancel);
            Box::new(move |s| {
                s.worktrees.preparing.remove(&id);
                apply(s);
            })
        }) {
            true
        } else {
            self.worktrees.preparing.remove(&id);
            false
        }
    }

    /// A worktree that was ready only after its chat was deleted.
    pub(crate) fn park_deleted_chat_worktree(&mut self, path: String) {
        let id = self.allocate_chat_id();
        let title = Path::new(&path).file_name().map_or_else(|| path.clone(), |n| n.to_string_lossy().into_owned());
        self.worktrees.leftovers.push(Leftover { id, title, path, branch: String::new() });
        self.park_leftovers(&[id]);
    }

    /// Where the chats and projects still here work on this machine.
    fn folders_in_use(&self) -> Vec<String> {
        self.threads
            .iter()
            .filter(|t| t.host.is_none() && !t.worktree_parked)
            .filter_map(|t| t.cwd.clone())
            .chain(self.projects.iter().map(|p| p.path.clone()))
            .collect()
    }

    /// Chats `ids` were deleted: removes the worktrees they left, on a job, each only when
    /// archiving would and nothing else works there. The rest stay listed in Settings.
    pub(crate) fn park_leftovers(&mut self, ids: &[usize]) {
        // Git may still be archiving or removing one: that job comes back here.
        let waiting: Vec<(usize, String)> = self
            .worktrees
            .leftovers
            .iter()
            .filter(|w| ids.contains(&w.id) && !self.worktrees.removing.contains(&w.id))
            .map(|w| (w.id, w.path.clone()))
            .collect();
        if waiting.is_empty() {
            return;
        }
        let started: Vec<usize> = waiting.iter().map(|(id, _)| *id).collect();
        self.worktrees.removing.extend(started.iter().copied());
        let used = self.folders_in_use();
        let endings: Vec<_> = started.iter().flat_map(|id| self.agents.take_endings(*id)).collect();
        if !self.try_spawn_job(move || {
            // What an agent still writes counts too.
            endings.into_iter().for_each(Ending::wait);
            let parked: Vec<(usize, Option<String>, Option<Parked>, bool)> = waiting
                .into_iter()
                .map(|(id, path)| {
                    let branch = current_branch(&path);
                    let missing = branch.as_deref().is_some_and(|branch| not_in_project(&path, branch));
                    (id, branch, (!in_use(&path, &used)).then(|| park(&path)), missing)
                })
                .collect();
            Box::new(move |s: &mut Molly| s.leftovers_parked(parked))
        }) {
            for id in &started {
                self.worktrees.removing.remove(id);
            }
        }
    }

    /// `None` for a worktree that wasn't tried, since a chat or project works there.
    fn leftovers_parked(&mut self, parked: Vec<(usize, Option<String>, Option<Parked>, bool)>) {
        let mut kept: Vec<String> = Vec::new();
        let mut listed = false;
        for (id, branch, parked, missing) in parked {
            self.worktrees.removing.remove(&id);
            let Some(at) = self.worktrees.leftovers.iter().position(|w| w.id == id) else { continue };
            if let Some(branch) = branch {
                self.worktrees.leftovers[at].branch = branch;
            }
            let title = quoted(&self.worktrees.leftovers[at].title);
            match parked {
                Some(Parked::Removed) => {
                    let gone = self.worktrees.leftovers.remove(at);
                    self.worktrees.status.remove(&id);
                    self.close_terminals_of_copy(&gone.path);
                    // Its commits are safe there, but nothing in Molly leads to them any more.
                    if missing {
                        kept.push(format!("Kept the work of {title} on its branch, {}.", gone.branch));
                    }
                }
                Some(Parked::Kept(status)) => {
                    listed = true;
                    kept.push(kept_message(&title, &status));
                    self.worktrees.status.insert(id, status);
                }
                Some(Parked::Failed) => {
                    listed = true;
                    kept.push(format!("Git couldn’t remove the copy for {title}. Check its status in Settings."));
                }
                None => {}
            }
        }
        if self.worktrees.shown {
            self.read_worktree_statuses();
        }
        let message = match kept.as_slice() {
            [] => return,
            [one] => one.clone(),
            many => format!("Kept the work of {} chats.", many.len()),
        };
        self.worktree_toast(message, listed.then_some(ToastAction::OpenWorktrees));
    }

    fn worktree_toast(&mut self, message: String, action: Option<ToastAction>) {
        self.toast = Some(Toast { message: message.clone(), undo: false, open_chat: None, offer: None });
        self.worktrees.toast = action.map(|a| (message, a));
    }

    /// The worktree action for the toast on screen, if it's one of ours.
    pub fn worktree_toast_action(&self) -> Option<ToastAction> {
        let (message, action) = self.worktrees.toast.as_ref()?;
        if *action == ToastAction::OpenWorktrees && self.route == Route::Settings(SettingsSection::Worktrees) {
            return None;
        }
        (self.toast.as_ref()?.message == *message).then_some(*action)
    }

    pub fn open_worktrees(&mut self) {
        self.toast = None;
        self.open_settings(SettingsSection::Worktrees);
    }

    /// The project folder a chat's worktree was made from.
    fn worktree_repo(&self, id: usize) -> Option<String> {
        let project = self.threads.iter().find(|t| t.id == id)?.project?;
        self.projects.iter().find(|p| p.id == project).map(|p| p.path.clone())
    }

    /// New chats and resumed drafts enter through the same checkout gate.
    pub(crate) fn begin_worktree(&mut self, id: usize) {
        if !self.threads.iter().any(|t| t.id == id && t.worktree_pending && t.preparing.is_none()) {
            return;
        }
        if let Some(away) = self.chat_away(Some(id)) {
            return self.notify(away.ask());
        }
        self.start_worktree_job(id, self.worktree_repo(id));
    }

    pub(crate) fn start_worktree_job(&mut self, id: usize, repo: Option<String>) {
        match self.copy_is_trusted(id, &repo) {
            GitStep::Go => {}
            GitStep::Unreadable => {
                let generation = self.threads.iter().find(|t| t.id == id).map_or(0, |t| t.prep_gen);
                return self.worktree_ready(id, generation, Err(crate::trust::UNREADABLE.into()));
            }
            GitStep::Waits => {
                if let Some(t) = self.threads.iter_mut().find(|t| t.id == id) {
                    t.preparing = None;
                }
                return self.refresh_thread_status(id);
            }
        }
        let Some(t) = self.threads.iter_mut().find(|t| t.id == id) else { return };
        t.preparing = Some("Making its own copy".into());
        if self.worktrees.preparing.contains_key(&id) {
            self.refresh_thread_status(id);
            return;
        }
        let generation = t.prep_gen;
        let title = t.worktree_title.get_or_insert_with(|| t.title.clone()).clone();
        self.refresh_thread_status(id);
        let saved = self.persist_turn_intent();
        if !self.spawn_checkout(id, move |cancel| {
            let made = wait_for_checkout_intent(saved, cancel)
                .and_then(|()| repo.ok_or_else(|| "This project is no longer open.".to_owned()))
                .and_then(|root| crate::agent::create_worktree(&root, id, &title, cancel));
            Box::new(move |s: &mut Molly| {
                let retry = s.threads.iter().any(|t| {
                    t.id == id && t.prep_gen != generation && t.worktree_pending && !t.archived && !t.held.is_empty()
                });
                if retry {
                    if let Some(t) = s.threads.iter_mut().find(|t| t.id == id) {
                        t.preparing = None;
                    }
                    s.begin_worktree(id);
                } else {
                    let stale = !s.threads.iter().any(|t| t.id == id && t.prep_gen == generation);
                    let made = made.and_then(|(path, branch, reused)| {
                        if stale && reused {
                            Err("The copy that was already there was left as it is.".into())
                        } else {
                            Ok((path, branch))
                        }
                    });
                    s.worktree_ready(id, generation, made);
                }
            })
        }) {
            self.worktree_ready(id, generation, Err("Molly couldn’t start Git.".into()));
        }
    }

    /// Archiving: removes the chat's worktree on a job if it's clean. One with work stays with its chat.
    pub fn park_worktree(&mut self, id: usize) {
        let Some(t) = self.threads.iter().find(|t| t.id == id) else {
            return;
        };
        let Some(branch) = t.worktree_branch.clone() else { return };
        if t.worktree_parked || t.preparing.is_some() {
            return;
        }
        let Some(path) = t.cwd.clone() else {
            return;
        };
        if !self.worktrees.removing.insert(id) {
            return;
        }
        let endings = self.agents.take_endings(id);
        self.spawn_job(move || {
            // What its agent still writes counts too.
            endings.into_iter().for_each(Ending::wait);
            let branch = current_branch(&path).unwrap_or(branch);
            let missing = not_in_project(&path, &branch);
            let parked = park(&path);
            Box::new(move |s: &mut Molly| {
                s.finish_removal(id);
                if !s.threads.iter().any(|t| t.id == id) {
                    // Deleted while git was busy.
                    return s.park_leftovers(&[id]);
                }
                s.worktree_parked(id, branch, parked, missing);
                s.resume_after_removal(id);
            })
        });
    }

    /// Closes the terminals of a copy that's gone. No chat leads to them any more, so what runs
    /// there couldn't be seen or stopped. One whose folder is still there stays, unless nothing of
    /// the copy is left in it: on Windows a terminal holds the folder it works in.
    fn close_terminals_of_copy(&mut self, copy: &str) {
        let empty = std::fs::read_dir(copy).is_ok_and(|mut left| left.next().is_none());
        let gone =
            |dir: &str| Path::new(dir).starts_with(copy) && (empty || matches!(Path::new(dir).try_exists(), Ok(false)));
        let left: Vec<u64> = self.shells.iter().filter(|shell| gone(&shell.cwd)).map(|shell| shell.id).collect();
        for id in left {
            self.close_terminal(id);
        }
        // Back with its chat, the copy gets a first terminal again.
        self.term_started.retain(|dir| !gone(dir));
    }

    fn worktree_parked(&mut self, id: usize, branch: String, parked: Parked, missing: bool) {
        let Some(t) = self.threads.iter_mut().find(|t| t.id == id) else {
            return;
        };
        let missing = match parked {
            Parked::Removed => {
                t.worktree_parked = true;
                // It comes back on the branch it was left on.
                t.worktree_branch = Some(branch);
                self.worktrees.status.remove(&id);
                if let Some(path) = t.cwd.clone() {
                    self.close_terminals_of_copy(&path);
                }
                missing
            }
            Parked::Kept(st) => {
                let work = matches!(&st, Status::Holds(contents) if contents.has_work());
                self.worktrees.status.insert(id, st);
                work || missing
            }
            Parked::Failed => {
                let title = quoted(&t.title);
                return self.worktree_toast(
                    format!("Git couldn’t remove the copy for {title}. Check its status in Settings."),
                    Some(ToastAction::OpenWorktrees),
                );
            }
        };
        let Some(t) = self.threads.iter().find(|t| t.id == id) else { return };
        if !t.archived {
            // Undo landed while git was busy: put it back.
            if t.worktree_parked {
                self.restore_worktree(id);
            }
        } else if missing {
            self.say_work_is_missing(id);
        }
    }

    /// An archived chat took work along that the project doesn't have: its notice says so, and Undo
    /// stays beside it.
    fn say_work_is_missing(&mut self, id: usize) {
        let Some(t) = self.threads.iter().find(|t| t.id == id) else { return };
        let project =
            t.project.and_then(|p| self.projects.iter().find(|q| q.id == p)).map_or("the project", |p| p.name.as_str());
        let title = crate::overlays::toast::short_title(&t.title);
        let together = match self.undo_stack.last() {
            Some(crate::chat_org::Undo::Archive(chats)) if chats.iter().any(|&(chat, _)| chat == id) => chats.len(),
            _ => 0,
        };
        let says = if together > 1 {
            format!(" Some of their work isn’t in {project} yet.")
        } else {
            format!(" Its work isn’t in {project} yet.")
        };
        if together > 0
            && let Some(toast) = self.toast.as_mut().filter(|t| t.undo && t.message.starts_with("Archived "))
        {
            // Once, however many of them have some. One you just archived needs no name.
            if together == 1 {
                toast.message = format!("Archived.{says}");
            } else if !toast.message.ends_with("yet.") {
                toast.message.push('.');
                toast.message.push_str(&says);
            }
        } else if self.toast.is_none() {
            let message = format!("Archived “{title}”.{says}");
            if together > 0 {
                self.notify_undo(message);
            } else {
                self.notify(message);
            }
        }
    }

    /// The chat's worktree must be re-created before its agent can work: Molly removed it, or
    /// its folder is gone while the branch is still the chat's.
    pub fn worktree_needs_restore(&self, id: usize) -> bool {
        self.threads.iter().find(|t| t.id == id).is_some_and(|t| {
            t.worktree_branch.is_some()
                && t.preparing.is_none()
                && (t.worktree_parked || t.cwd.as_deref().is_some_and(|c| !Path::new(c).is_dir()))
        })
    }

    /// Re-creates the chat's worktree from its branch on a job. Messages sent meanwhile wait
    /// (`preparing`) and go out once it's back.
    pub fn restore_worktree(&mut self, id: usize) {
        if self.worktrees.removing.contains(&id)
            || self.worktrees.preparing.contains_key(&id)
            || !self.worktree_needs_restore(id)
        {
            return;
        }
        if let Some(away) = self.chat_away(Some(id)) {
            return self.notify(away.ask());
        }
        let repo = self.worktree_repo(id);
        match self.restore_is_trusted(id, &repo) {
            GitStep::Go => {}
            GitStep::Waits => return,
            GitStep::Unreadable => {
                let Some(t) = self.threads.iter().find(|t| t.id == id) else { return };
                let (generation, path) = (t.prep_gen, t.cwd.clone().unwrap_or_default());
                return self.worktree_restored(id, generation, path, Err(crate::trust::UNREADABLE.into()));
            }
        }
        let Some(t) = self.threads.iter_mut().find(|t| t.id == id) else {
            return;
        };
        let (Some(path), Some(branch)) = (t.cwd.clone(), t.worktree_branch.clone()) else {
            return;
        };
        t.worktree_parked = true;
        t.preparing = Some("Bringing back its own copy".into());
        t.touch();
        let generation = t.prep_gen;
        let job_path = path.clone();
        // Saved first: cut off halfway, the folder is there and says nothing of what's missing.
        let saved = self.persist_turn_intent();
        if !self.spawn_checkout(id, move |cancel| {
            let made = match repo {
                Some(repo) => wait_for_checkout_intent(saved, cancel).and_then(|()| {
                    // The agent may have switched it, and the folder can go without Molly's doing.
                    let on = if Path::new(&job_path).exists() { None } else { recorded(&repo, &job_path) };
                    let branch = match on {
                        Some(Head::Branch(on)) => on,
                        _ => branch,
                    };
                    recreate_until(&repo, &job_path, &branch, Some(cancel)).map(|()| branch)
                }),
                None => Err("Its project isn't open in Molly.".to_owned()),
            };
            Box::new(move |s: &mut Molly| s.worktree_restored(id, generation, job_path, made))
        }) {
            self.worktree_restored(id, generation, path, Err("Molly couldn’t start Git.".into()));
        }
    }

    /// The worktree is back: send what waited. If it couldn't be made, nothing is sent: the
    /// messages wait and the chat says so, with Try again and Work in the project folder.
    /// After Stop (`generation` behind) a restored worktree is kept and nothing is sent.
    fn worktree_restored(&mut self, id: usize, generation: u64, path: String, made: Result<String, String>) {
        let Some(t) = self.threads.iter_mut().find(|t| t.id == id) else {
            if made.is_ok() {
                self.park_deleted_chat_worktree(path);
            }
            return;
        };
        if t.prep_gen != generation {
            let archived = t.archived;
            let waiting = !t.held.is_empty();
            if let Ok(branch) = made {
                t.worktree_parked = false;
                t.worktree_branch = Some(branch);
                t.touch();
                if archived {
                    self.park_worktree(id);
                }
            }
            if !archived && waiting {
                if self.worktree_needs_restore(id) {
                    self.restore_worktree(id);
                } else {
                    self.send_held(id);
                }
            }
            self.refresh_thread_status(id);
            return;
        }
        t.preparing = None;
        match made {
            Ok(branch) => {
                t.worktree_parked = false;
                t.worktree_branch = Some(branch);
                t.touch();
                if t.archived {
                    self.park_worktree(id);
                } else {
                    if self.worktrees.shown {
                        self.read_worktree_statuses();
                    }
                    self.send_held(id);
                }
            }
            Err(e) => {
                let branch = t.worktree_branch.clone().unwrap_or_default();
                let text =
                    format!("Couldn't restore its own copy on {branch}. {}", crate::git_actions::first_error(&e));
                t.push(Item::Notice { text, error: true, action: Some(NoticeAction::WorktreeFailed) });
            }
        }
        self.refresh_thread_status(id);
    }

    /// Clears the notice's buttons once one is used.
    pub(crate) fn settle_worktree_notice(&mut self, id: usize, notice: usize) -> bool {
        let Some(t) = self.threads.iter_mut().find(|t| t.id == id) else { return false };
        let Some(Item::Notice { action: action @ Some(NoticeAction::WorktreeFailed), .. }) = t.items.get_mut(notice)
        else {
            return false;
        };
        *action = None;
        t.touch();
        true
    }

    /// The failure notice's Try again.
    pub fn retry_worktree(&mut self, id: usize, notice: usize) {
        if let Some(ask) = self.waits_for_drive(Some(id)) {
            return self.notify(ask);
        }
        if !self.settle_worktree_notice(id, notice) {
            return;
        }
        if self.threads.iter().any(|t| t.id == id && t.worktree_pending) {
            self.begin_worktree(id);
        } else if self.worktree_needs_restore(id) {
            self.restore_worktree(id);
        } else {
            // It's back already (a restore that was stopped finished late).
            self.send_held(id);
            self.refresh_thread_status(id);
        }
    }

    /// The failure notice's Work in the project folder: the chat leaves its branch for the
    /// project folder (never anywhere else), and what waited goes there.
    pub fn work_in_project(&mut self, id: usize, notice: usize) {
        if self.worktrees.removing.contains(&id) {
            return;
        }
        if let Some(ask) = self.waits_for_drive(Some(id)) {
            return self.notify(ask);
        }
        let Some(repo) = self.worktree_repo(id).filter(|p| Path::new(p).is_dir()) else {
            self.notify("Open the chat's project in Molly first.");
            return;
        };
        if !self.settle_worktree_notice(id, notice) {
            return;
        }
        let Some(key) = self.threads.iter().find(|t| t.id == id).map(|t| self.thread_key(t)) else { return };
        let Some(t) = self.threads.iter_mut().find(|t| t.id == id) else {
            return;
        };
        t.worktree_branch = None;
        t.worktree_pending = false;
        t.worktree_title = None;
        t.worktree_parked = false;
        t.move_to(repo, key);
        t.notice("This chat works in the project folder now.", false);
        self.send_held(id);
        self.refresh_thread_status(id);
    }

    fn finish_removal(&mut self, id: usize) {
        self.worktrees.removing.remove(&id);
        if let Some(t) = self.threads.iter_mut().find(|t| t.id == id) {
            t.preparing = None;
        }
    }

    fn resume_after_removal(&mut self, id: usize) {
        if self.threads.iter().any(|t| t.id == id && t.preparing.is_none() && !t.held.is_empty()) {
            self.send_held(id);
        }
        self.refresh_thread_status(id);
    }

    pub fn remove_worktree(&mut self, id: usize) {
        self.remove_checkout(id, None);
    }

    pub fn force_remove_worktree(&mut self, id: usize) {
        self.overlay = None;
        if let Some(status @ Status::Holds(_)) = self.worktrees.status.get(&id) {
            self.remove_checkout(id, Some(status.clone()));
        }
    }

    fn remove_checkout(&mut self, id: usize, confirmed: Option<Status>) {
        if self.turn_running(id) {
            self.notify("Finish or stop the current turn before removing its copy.");
            return;
        }
        let chat = self.threads.iter().any(|t| t.id == id);
        let Some(path) = self
            .threads
            .iter()
            .find(|t| t.id == id && t.worktree_branch.is_some())
            .and_then(|t| t.cwd.clone())
            .or_else(|| self.worktrees.leftovers.iter().find(|w| w.id == id).map(|w| w.path.clone()))
        else {
            return;
        };
        // A deleted chat's folder may be there because another chat works in it.
        let used = if chat { Vec::new() } else { self.folders_in_use() };
        if !self.worktrees.removing.insert(id) {
            return;
        }
        // The chat's agent works in that folder: it ends first (it starts again when needed),
        // since Windows won't delete a folder a process is using.
        self.agents.close(id);
        let endings = self.agents.take_endings(id);
        self.spawn_job(move || {
            endings.into_iter().for_each(Ending::wait);
            let status = read_status(&path);
            let branch = current_branch(&path);
            let removed: Option<Result<(), String>> = match confirmed {
                _ if in_use(&path, &used) => Some(Err("Another chat or project uses this folder.".into())),
                Some(previous) if previous != status => {
                    Some(Err("The copy changed. Review its status and try again.".into()))
                }
                Some(_) => Some(remove(&path, true)),
                None => match status {
                    Status::Clean => Some(remove(&path, false)),
                    Status::Missing => Some(Ok(())),
                    Status::Unreadable => Some(Err(status.label())),
                    Status::Holds(_) => None,
                },
            };
            Box::new(move |s: &mut Molly| {
                s.finish_removal(id);
                if chat && removed != Some(Ok(())) && !s.threads.iter().any(|t| t.id == id) {
                    // Deleted while git was busy.
                    return s.park_leftovers(&[id]);
                }
                match removed {
                    Some(Ok(())) => s.worktree_removed(id, branch, status == Status::Clean),
                    Some(Err(e)) => {
                        s.worktrees.status.insert(id, status);
                        let e = crate::git_actions::no_sign_in(&e);
                        s.worktree_toast(format!("Couldn't remove the copy. {e}"), None);
                    }
                    None => {
                        s.worktrees.status.insert(id, status);
                        s.overlay = Some(Overlay::ConfirmRemoveWorktree(id));
                    }
                }
                s.resume_after_removal(id);
            })
        });
    }

    /// The chat drops out of the list and keeps its branch for when it's used again.
    fn worktree_removed(&mut self, id: usize, branch: Option<String>, undoable: bool) {
        self.agents.close(id);
        let Some(t) = self.threads.iter_mut().find(|t| t.id == id) else {
            if let Some(at) = self.worktrees.leftovers.iter().position(|w| w.id == id) {
                let gone = self.worktrees.leftovers.remove(at);
                self.worktrees.status.remove(&id);
                self.close_terminals_of_copy(&gone.path);
                self.removed_copy(id, format!("Removed the copy for {}.", quoted(&gone.title)), false);
            }
            return;
        };
        t.settle_turn();
        t.worktree_parked = true;
        if branch.is_some() {
            t.worktree_branch = branch;
        }
        let message = format!("Removed the copy for {}.", quoted(&t.title));
        if let Some(path) = t.cwd.clone() {
            self.close_terminals_of_copy(&path);
        }
        self.worktrees.status.remove(&id);
        self.refresh_thread_status(id);
        self.removed_copy(id, message, undoable);
    }

    /// Says a copy is gone. In its list the row does that, so there it's only spoken.
    fn removed_copy(&mut self, id: usize, message: String, undoable: bool) {
        if self.route == Route::Settings(SettingsSection::Worktrees) {
            self.toast = None;
            self.say(message);
            if undoable {
                self.just_now.push(JustNow::CopyRemoved(id));
                self.next_focus = Some(format!("worktree-undo-{id}"));
            }
        } else {
            self.worktree_toast(message, undoable.then_some(ToastAction::Undo(id)));
        }
    }

    pub fn undo_remove_worktree(&mut self, id: usize) {
        self.toast = None;
        self.just_now.retain(|now| *now != JustNow::CopyRemoved(id));
        self.next_focus = Some(format!("worktree-remove-{id}"));
        self.restore_worktree(id);
    }

    /// Reads the statuses for Settings › Own copies when it opens. Returns whether it did.
    pub fn sync_worktrees(&mut self) -> bool {
        let shown = self.route == Route::Settings(SettingsSection::Worktrees);
        if shown == self.worktrees.shown {
            return false;
        }
        self.worktrees.shown = shown;
        if shown {
            self.read_worktree_statuses();
        }
        shown
    }

    fn read_worktree_statuses(&mut self) {
        self.worktrees.read_generation += 1;
        let generation = self.worktrees.read_generation;
        self.worktrees.status.clear();
        let paths: Vec<(usize, String)> = listed(self)
            .filter_map(|t| Some((t.id, t.cwd.clone()?)))
            .chain(self.worktrees.leftovers.iter().map(|w| (w.id, w.path.clone())))
            .collect();
        if paths.is_empty() {
            return;
        }
        self.spawn_job(move || {
            let read: Vec<(usize, Status)> = paths.iter().map(|(id, p)| (*id, read_status(p))).collect();
            Box::new(move |s: &mut Molly| {
                if generation == s.worktrees.read_generation {
                    for (id, status) in read {
                        s.worktrees.status.entry(id).or_insert(status);
                    }
                }
            })
        });
    }

    /// On launch: clears git's records of Molly's own worktree folders that are gone. Other
    /// worktrees in the repository are left alone.
    pub fn prune_worktrees(&mut self) {
        let made: Vec<(String, String)> = self
            .threads
            .iter()
            .filter(|t| t.worktree_branch.is_some())
            .filter_map(|t| Some((self.worktree_repo(t.id)?, t.cwd.clone()?)))
            .collect();
        // Any project may be the one: Git leaves the others alone.
        let repos: Vec<String> = self.projects.iter().map(|p| p.path.clone()).collect();
        let folders: Vec<String> = made
            .iter()
            .map(|(_, path)| path.clone())
            .chain(self.worktrees.leftovers.iter().map(|w| w.path.clone()))
            .collect();
        if folders.is_empty() {
            return;
        }
        self.spawn_job(move || {
            for path in folders.iter().filter(|path| underway::left_by(Path::new(path))) {
                finish_cut_off(&repos, path);
            }
            // Asked here: a repository's drive may take long to answer.
            let on: Vec<(String, String)> = made
                .into_iter()
                .filter(|(repo, _)| Path::new(repo).is_dir())
                .filter_map(|(repo, path)| Some((forget(&repo, &path)?, path)))
                .collect();
            // It comes back on the branch the work is on.
            Box::new(move |s: &mut Molly| {
                for (branch, path) in on {
                    for t in s.threads.iter_mut().filter(|t| {
                        t.cwd.as_deref() == Some(&path) && t.worktree_branch.as_ref().is_some_and(|b| *b != branch)
                    }) {
                        t.worktree_branch = Some(branch.clone());
                        t.touch();
                    }
                }
            })
        });
    }
}

/// The worktree in `copy` belongs to the repository in `repo`, which was somewhere else when the
/// two were linked, in `was`. Git loses the way from the worktree, not the one to it.
fn lost_its_repo_to(copy: &Path, repo: &Path, was: &Path) -> bool {
    let read = |path: &Path| std::fs::read_to_string(path).ok();
    let real = |path: &Path| std::fs::canonicalize(path).unwrap_or_else(|_| path.to_path_buf());
    let link = copy.join(".git");
    let Some(text) = read(&link) else { return false };
    let Some(record) = text.strip_prefix("gitdir: ").map(|line| Path::new(crate::agent::git_path_line(line))) else {
        return false;
    };
    let Some(name) = record.file_name() else { return false };
    let led = |place: std::path::PathBuf| crate::trust::led(place, copy, Some(was));
    let missing = |path: &Path| led(copy.join(path)).is_some_and(|path| matches!(path.try_exists(), Ok(false)));
    let known = repo.join(".git/worktrees").join(name);
    missing(record)
        && read(&known.join("gitdir"))
            .and_then(|at| led(known.join(crate::agent::git_path_line(&at))))
            .is_some_and(|at| real(&at) == real(&link))
}

impl Molly {
    /// The project that was moved or renamed to `path` outside Molly, listed again with its chats.
    /// Only a chat's own copy can tell, by its record in the repository there.
    pub(crate) fn project_moved_to(&mut self, path: &str) -> Option<(usize, String)> {
        let repo = Path::new(path);
        let gone = |id| {
            self.removed_projects
                .iter()
                .position(|p| Some(p.id) == id && matches!(Path::new(&p.path).try_exists(), Ok(false)))
        };
        let at = self.threads.iter().filter(|t| t.worktree_branch.is_some() && t.host.is_none()).find_map(|t| {
            gone(t.project).filter(|&at| {
                let was = Path::new(&self.removed_projects[at].path);
                t.cwd.as_ref().is_some_and(|copy| lost_its_repo_to(Path::new(copy), repo, was))
            })
        })?;
        let mut project = self.removed_projects.remove(at);
        let folder = |path: &str| Path::new(path).file_name().and_then(|name| name.to_str()).map(str::to_owned);
        if folder(&project.path).as_ref() == Some(&project.name) {
            project.name = folder(path).unwrap_or(project.name);
        }
        project.path = path.to_owned();
        let found = (project.id, project.name.clone());
        self.project_folders.forget(project.id);
        self.projects.push(project);
        let repo = path.to_owned();
        self.spawn_job(move || {
            let mended = git(&repo, &["worktree", "repair"]);
            Box::new(move |s: &mut Molly| match mended {
                Ok(_) => s.refresh_outside_changes(),
                Err(e) => {
                    let e = crate::git_actions::no_sign_in(&e);
                    s.notify(format!("Couldn’t connect the project’s own copies to it again. {e}"));
                }
            })
        });
        Some(found)
    }
}

/// How many worktrees Molly keeps for chats, deleted ones' too.
pub fn count(s: &Molly) -> usize {
    listed(s).count() + s.worktrees.leftovers.len()
}

/// Chats with a worktree on disk (or one that went missing), newest first.
fn listed(s: &Molly) -> impl Iterator<Item = &crate::thread::Thread> {
    s.threads.iter().filter(|t| t.worktree_branch.is_some() && !t.worktree_parked)
}

/// Opens the chat a copy belongs to, back from the archive if it's there.
pub fn open_chat_of(s: &mut Molly, id: usize) {
    if s.threads.iter().any(|t| t.id == id && t.archived) {
        s.restore_thread(id);
    }
    s.leave_settings();
    s.open_chat(id);
}

/// Where copy `id` is, if it's still there.
pub fn folder_of(s: &Molly, id: usize) -> Option<String> {
    let chat = listed(s).find(|t| t.id == id).and_then(|t| t.cwd.clone());
    chat.or_else(|| s.worktrees.leftovers.iter().find(|w| w.id == id).map(|w| w.path.clone()))
}

/// Nothing is using copy `id`, and its state is known.
pub fn may_remove(s: &Molly, id: usize) -> bool {
    folder_of(s, id).is_some()
        && !s.turn_running(id)
        && !s.worktrees.removing.contains(&id)
        && s.worktrees.status.get(&id) != Some(&Status::Unreadable)
}

/// Settings › Own copies.
pub fn section(s: &Molly, k: &Kit, dark: bool) -> Vec<El> {
    let mc = theme::colors(dark);
    // One just removed keeps its place, to say so and to take it back from.
    let removed = |id: usize| s.just_now.contains(&JustNow::CopyRemoved(id));
    let chats: Vec<_> = s
        .threads
        .iter()
        .filter(|t| t.worktree_branch.is_some() && (!t.worktree_parked || t.preparing.is_some() || removed(t.id)))
        .collect();
    let leftovers = &s.worktrees.leftovers;
    if chats.is_empty() && leftovers.is_empty() {
        let start = button(
            "worktree-start-chat".into(),
            "Start a chat in its own copy".into(),
            true,
            k,
            &mc,
            |s: &mut Molly| {
                s.leave_settings();
                s.start_new_chat();
                s.env_mode = EnvMode::Worktree;
            },
        );
        return vec![empty("In its own copy, a chat changes nothing in your project’s folder", None, Some(start), k)];
    }
    // A deleted chat's row opens its folder, since there's no chat to open.
    let entry = |id: usize, title: &str, branch: String, folder: Option<String>, chat: bool| -> El {
        let back = s.threads.iter().any(|t| t.id == id && t.worktree_parked && t.preparing.is_some());
        if back || removed(id) {
            let undo = (!back).then(|| {
                row_action(format!("worktree-undo-{id}"), "Undo", k, &mc, move |s| s.undo_remove_worktree(id))
                    .label("Undo removing the copy")
            });
            return just_done(title, if back { "Restoring" } else { "Removed" }, undo, k, &mc);
        }
        let gone = folder.is_none();
        let status = match s.worktrees.status.get(&id) {
            Some(status) => status.label(),
            None if gone => "Folder unavailable".to_owned(),
            None => "Checking changes".to_owned(),
        };
        let what = if chat { "Open chat" } else { crate::desktop::REVEAL };
        // What removing it would lose, then its branch.
        let holds = [status.clone(), branch.clone()]
            .into_iter()
            .filter(|said| !said.is_empty())
            .collect::<Vec<_>>()
            .join(" · ");
        let open =
            crate::tips::when_cut(row().key(format!("worktree-open-{id}")), "words/title", streamer::plain(title))
                .role("button")
                .label(streamer::plain(&format!("{what}: {title}, {branch}, {status}")))
                .focusable(true)
                .grow(1.0)
                .min_w(0.0)
                .center_y()
                .gap(theme::GUTTER)
                // The fill reaches past the words, which stay on the page's line.
                .px(theme::GUTTER)
                .ml(-theme::GUTTER)
                .py(4.0)
                .my(-4.0)
                .radius(theme::RADIUS_ROW)
                .hover(mc.hover)
                .press(mc.press)
                .on_press(move |s: &mut Molly| {
                    if !chat {
                        if let Some(folder) = &folder {
                            s.reveal_in_finder(folder);
                        }
                        return;
                    }
                    open_chat_of(s, id);
                })
                .child(
                    col()
                        .key("words")
                        .grow(1.0)
                        .min_w(0.0)
                        .gap(theme::ITEM_GAP)
                        .child(one_line(title.to_owned()).key("title").font(k.ty.ui).color(mc.text).min_w(0.0))
                        .child(one_line(holds).font(k.ty.small).color(mc.text_muted).min_w(0.0)),
                )
                .child(icon(&crate::icons::CHEVRON_RIGHT, 12.0).color(mc.text_muted));
        let key = format!("worktree-remove-{id}");
        let remove = if gone {
            text("Open to restore").font(k.ty.small).color(mc.text_muted)
        } else if s.turn_running(id) {
            text("In use by agent").font(k.ty.small).color(mc.text_muted)
        } else if s.worktrees.status.get(&id) == Some(&Status::Unreadable) {
            button(key, "Check again".into(), false, k, &mc, Molly::read_worktree_statuses)
        } else if s.worktrees.removing.contains(&id) {
            crate::git_actions::steady_button(key, "Removing".into(), "Removing", "Remove copy", k, &mc)
                .busy(true)
                .aria_disabled(true)
        } else {
            // In sight on every row: it's what this page is for, and the list is short.
            row_action(key, "Remove", k, &mc, move |s| s.remove_worktree(id))
                .label(streamer::plain(&format!("Remove the copy for {title}")))
                .help("Remove the copy and keep its branch")
        };
        list_row().min_h(theme::SETTINGS_ROW).gap(theme::GUTTER).child(open).child(remove).on_secondary_press(
            move |s: &mut Molly, p, _| s.open_row_menu(crate::row_actions::RowTarget::Copy(id), p.x, p.y),
        )
    };
    let mut groups = Vec::new();
    if !chats.is_empty() {
        let rows = chats
            .iter()
            .map(|t| entry(t.id, &t.title, t.worktree_branch.clone().unwrap_or_default(), t.cwd.clone(), true))
            .collect();
        // One list is what the page says it is; two need telling apart.
        let title = if leftovers.is_empty() { "" } else { "Chats in their own copy" };
        groups.push(setting_group(title, rows, k));
    }
    if !leftovers.is_empty() {
        let rows =
            leftovers.iter().map(|w| entry(w.id, &w.title, w.branch.clone(), Some(w.path.clone()), false)).collect();
        groups.push(setting_group("From deleted chats", rows, k));
    }
    groups
}

/// Asks before removing a worktree that has changes.
pub fn confirm_remove(s: &Molly, id: usize, k: &Kit, dark: bool) -> El {
    let mc = theme::colors(dark);
    let t = s.threads.iter().find(|t| t.id == id);
    let title = t
        .map(|t| t.title.as_str())
        .or_else(|| s.worktrees.leftovers.iter().find(|w| w.id == id).map(|w| w.title.as_str()))
        .map_or_else(|| "this chat".to_owned(), quoted);
    let lost = match s.worktrees.status.get(&id) {
        Some(Status::Holds(contents)) => contents.losses(),
        _ => vec!["Its changes".to_owned()],
    };
    let line = |s: String| text(s).font(k.ty.ui).color(k.c.text_muted).wrap();
    let body = col()
        .w_full()
        .gap(8.0)
        .child(line("This deletes, with no undo:".to_owned()))
        .children(lost.into_iter().map(|l| text(l).font(k.ty.ui).color(mc.text).wrap()))
        .child(line("Commits on a branch are kept.".to_owned()));
    let footer = row()
        .gap(8.0)
        .child(dialogs::secondary_btn("confirm-wt-cancel", "Cancel", k, &mc, |s| s.overlay = None))
        .child(dialogs::primary_btn("confirm-wt-remove", "Remove copy", true, k, &mc, move |s| {
            s.force_remove_worktree(id)
        }));
    dialogs::question(
        "dialog-confirm-remove-worktree",
        format!("Remove the copy for {title}?"),
        420.0,
        k,
        &mc,
        body,
        footer,
    )
}

/// Settings › Own copies with two worktree chats, one clean and one with changes
/// (`--scene settings-worktrees`; fixture only).
pub fn scene(s: &mut Molly, light: bool) {
    if light {
        s.settings.color_mode = crate::state::ColorMode::Light;
    }
    let home = rune::dirs::home().map(|h| h.to_string_lossy().into_owned()).unwrap_or_default();
    s.projects.push(crate::state::Project { id: 900, name: "molly".into(), path: format!("{home}/code/molly") });
    for (id, title, leaf, status) in [
        (1, "Fix the login redirect", "fix-the-login-redirect-1", Status::Clean),
        (
            2,
            "Tidy the settings page",
            "tidy-the-settings-page-2",
            Status::Holds(Contents {
                changed: ["src/settings.rs", "src/theme.rs", "notes.md"].map(str::to_owned).to_vec(),
                ..Contents::default()
            }),
        ),
        (3, "Speed up the test suite", "speed-up-the-test-suite-3", Status::Clean),
    ] {
        let mut t = crate::thread::Thread::new(id, title.into(), Some(900));
        t.cwd = Some(format!("{home}/.molly/worktrees/molly/{leaf}"));
        t.worktree_branch = Some(format!("molly/{leaf}"));
        s.threads.push(t);
        s.worktrees.status.insert(id, status);
    }
    s.open_settings(SettingsSection::Worktrees);
    s.worktrees.shown = true;
    // Just removed, so its row has the way back.
    s.worktree_removed(3, None, true);
}

/// A worktree chat whose worktree couldn't come back, its message waiting
/// (`--scene worktree-failed`, `light-worktree-failed`; fixture only).
pub fn failed_scene(s: &mut Molly, light: bool) {
    if light {
        s.settings.color_mode = crate::state::ColorMode::Light;
    }
    let home = rune::dirs::home().map(|h| h.to_string_lossy().into_owned()).unwrap_or_default();
    s.projects.push(crate::state::Project { id: 900, name: "molly".into(), path: format!("{home}/code/molly") });
    let mut t = crate::thread::Thread::new(1, "Fix the login redirect".into(), Some(900));
    let leaf = "fix-the-login-redirect-1";
    t.cwd = Some(format!("{home}/.molly/worktrees/molly/{leaf}"));
    t.worktree_branch = Some(format!("molly/{leaf}"));
    t.worktree_parked = true;
    let text = "Send people back to the page they came from after they sign in.";
    t.push(Item::User { text: text.into(), attachments: Vec::new(), context: Vec::new(), checkpoint: None });
    t.held.push(crate::thread::Prompt::new(text, Vec::new()));
    t.push(Item::Notice {
        text: format!("Couldn't restore its own copy on molly/{leaf}. Invalid reference: molly/{leaf}"),
        error: true,
        action: Some(NoticeAction::WorktreeFailed),
    });
    s.threads.push(t);
    s.active_thread = Some(1);
    s.route = Route::Chat;
}

#[cfg(test)]
mod tests {
    use std::path::{Path, PathBuf};

    use rune::{Env, Runtime};

    use super::{Contents, Parked, Status, ToastAction, park, read_status, recreate};
    use crate::shell::view;
    use crate::state::{Molly, Overlay, Project, Route, SettingsSection};
    use crate::thread::{Item, NoticeAction, Thread};

    struct Scratch(PathBuf);

    impl Drop for Scratch {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    fn sh(dir: &Path, args: &[&str]) {
        let out = crate::desktop::command("git")
            .arg("-C")
            .arg(dir)
            .args(["-c", "user.email=t@example.com", "-c", "user.name=t"])
            .args(args)
            .output()
            .unwrap();
        assert!(out.status.success(), "git {args:?}: {}", String::from_utf8_lossy(&out.stderr));
    }

    /// A repo with one commit and a worktree on `molly/wt`.
    fn repo(name: &str) -> (Scratch, PathBuf, PathBuf) {
        let root = std::env::temp_dir().join(format!("molly-test-wt-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let repo = root.join("repo");
        std::fs::create_dir_all(&repo).unwrap();
        sh(&repo, &["init", "-q", "-b", "main"]);
        std::fs::write(repo.join("a.txt"), "a\n").unwrap();
        sh(&repo, &["add", "."]);
        sh(&repo, &["commit", "-q", "-m", "init"]);
        let wt = root.join("wt");
        sh(&repo, &["worktree", "add", "-q", "-b", "molly/wt", wt.to_str().unwrap()]);
        (Scratch(root), repo, wt)
    }

    fn branch_exists(repo: &Path) -> bool {
        crate::desktop::command("git")
            .arg("-C")
            .arg(repo)
            .args(["rev-parse", "--verify", "-q", "refs/heads/molly/wt"])
            .stdout(std::process::Stdio::null())
            .status()
            .unwrap()
            .success()
    }

    #[test]
    fn a_worktree_created_after_its_chat_was_deleted_is_parked() {
        let (_g, repo, wt) = repo("deleted-while-creating");
        let mut s = crate::tests::hermetic();
        let mut t = crate::thread::Thread::new(1, "Creating".into(), None);
        t.worktree_pending = true;
        t.preparing = Some("Making its own copy".into());
        s.threads.push(t);
        s.defer_jobs();
        s.delete_thread(1);
        s.worktree_ready(1, 0, Ok((wt.to_string_lossy().into_owned(), "molly/wt".into())));
        s.finish_jobs();
        assert!(!wt.exists(), "the clean worktree must not outlive the deleted chat");
        assert!(branch_exists(&repo));
    }

    #[test]
    fn a_worktree_created_after_its_chat_was_archived_is_parked() {
        let (_g, repo, wt) = repo("archived-while-creating");
        let mut s = crate::tests::hermetic();
        let mut t = crate::thread::Thread::new(1, "Creating".into(), None);
        t.worktree_pending = true;
        t.preparing = Some("Making its own copy".into());
        s.threads.push(t);
        s.archive_chats(&[1]);
        s.worktree_ready(1, 0, Ok((wt.to_string_lossy().into_owned(), "molly/wt".into())));
        assert!(s.threads[0].archived && s.threads[0].worktree_parked);
        assert!(!wt.exists());
        assert!(branch_exists(&repo));
    }

    /// As when an app works in the folder on Windows: all that is in it can go, and it can't.
    #[cfg(unix)]
    #[test]
    fn a_copy_whose_folder_is_held_open_is_removed_and_comes_back_in_it() {
        use std::os::unix::fs::PermissionsExt;
        let (_g, repo, wt) = repo("held-open");
        let held = wt.parent().unwrap().join("held");
        std::fs::create_dir(&held).unwrap();
        let copy = held.join("wt");
        sh(&repo, &["worktree", "move", wt.to_str().unwrap(), copy.to_str().unwrap()]);
        let mode = |mode| std::fs::set_permissions(&held, std::fs::Permissions::from_mode(mode)).unwrap();
        let mut s = crate::tests::hermetic();
        s.projects = vec![Project { id: 1, name: "repo".into(), path: repo.to_string_lossy().into_owned() }];
        let mut t = Thread::new(1, "Release notes".into(), Some(1));
        t.cwd = Some(copy.to_string_lossy().into_owned());
        t.worktree_branch = Some("molly/wt".into());
        s.threads.push(t);
        s.open_chat(1);
        s.new_terminal();
        assert_eq!(s.chat_shells(1).len(), 1);
        s.defer_jobs();
        // Molly's own note beside the folder, which this parent wouldn't take now.
        std::fs::write(held.join(".wt.underway"), "").unwrap();
        mode(0o555);
        s.archive_chats(&[1]);
        s.finish_jobs();
        mode(0o755);
        assert!(s.threads[0].worktree_parked, "{:?}", s.toast.as_ref().map(|t| &t.message));
        assert_eq!(std::fs::read_dir(&copy).unwrap().count(), 0, "its folder stays, empty");
        assert!(s.shells.is_empty(), "and no terminal goes on there unseen");
        recreate(repo.to_str().unwrap(), copy.to_str().unwrap(), "molly/wt").unwrap();
        assert!(copy.join("a.txt").exists());
    }

    #[test]
    fn archiving_reports_commits_kept_on_the_worktree_branch() {
        let (_g, root, wt) = repo("archive-commits");
        for (theme, mode) in [("light", crate::state::ColorMode::Light), ("dark", crate::state::ColorMode::Dark)] {
            if !wt.exists() {
                recreate(root.to_str().unwrap(), wt.to_str().unwrap(), "molly/wt").unwrap();
            }
            std::fs::write(wt.join(format!("{theme}.txt")), "work\n").unwrap();
            sh(&wt, &["add", "."]);
            sh(&wt, &["commit", "-q", "-m", "Keep this commit"]);
            let mut s = crate::tests::hermetic();
            s.settings.color_mode = mode;
            let mut t = crate::thread::Thread::new(1, "Release notes".into(), None);
            t.cwd = Some(wt.to_string_lossy().into_owned());
            t.worktree_branch = Some("molly/wt".into());
            s.threads.push(t);
            s.defer_jobs();
            s.archive_chats(&[1]);
            s.finish_jobs();
            let toast = s.toast.as_ref().unwrap();
            assert_eq!(toast.message, "Archived. Its work isn’t in the project yet.");
            assert!(toast.undo);
            assert!(!wt.exists());
            assert!(branch_exists(&root));
            let mut rt = rune::Runtime::new(s, crate::shell::view, (1240.0, 780.0), rune::Env::new(false, 1.0));
            rt.frame(0.0);
            crate::tests::snap_window(&mut rt, &format!("archive-kept-branch-{theme}"));
        }
    }

    /// Leaves the worktree as `git worktree add` does when the computer stops under it.
    fn cut_off_making(repo: &Path, wt: &Path) {
        let record = repo.join(".git/worktrees/wt");
        std::fs::rename(record.join("index"), record.join("index.lock")).unwrap();
        std::fs::write(record.join("locked"), "initializing").unwrap();
        std::fs::remove_file(wt.join("a.txt")).unwrap();
    }

    #[test]
    fn a_copy_cut_off_while_it_was_made_is_made_again_whole() {
        let (_g, repo, wt) = repo("half-made");
        let again = || recreate(repo.to_str().unwrap(), wt.to_str().unwrap(), "molly/wt");
        cut_off_making(&repo, &wt);
        again().unwrap();
        assert_eq!((wt.join("a.txt").exists(), read_status(wt.to_str().unwrap())), (true, Status::Clean));
        assert_eq!(std::fs::read_dir(wt.parent().unwrap()).unwrap().count(), 2, "nothing is left beside it");
        // Cut off before Git had put anything there, or even made the folder.
        cut_off_making(&repo, &wt);
        std::fs::remove_file(wt.join(".git")).unwrap();
        again().unwrap();
        cut_off_making(&repo, &wt);
        std::fs::remove_dir_all(&wt).unwrap();
        again().unwrap();
        assert_eq!((wt.join("a.txt").exists(), read_status(wt.to_str().unwrap())), (true, Status::Clean));
        // A whole one with work in it stays as it is, and so does anything else in its place.
        std::fs::write(wt.join("a.txt"), "work\n").unwrap();
        again().unwrap();
        assert_eq!(std::fs::read_to_string(wt.join("a.txt")).unwrap(), "work\n");
        std::fs::remove_file(wt.join(".git")).unwrap();
        assert!(again().is_err());
        assert_eq!(std::fs::read_to_string(wt.join("a.txt")).unwrap(), "work\n");
    }

    #[test]
    fn a_copy_cut_off_while_it_was_removed_is_whole_after_a_relaunch() {
        let (_g, repo, wt) = repo("half-removed");
        let mut rt = runtime(&repo, &wt, true);
        for link in [true, false] {
            let mut underway = super::Underway::begin(&wt, None, std::time::Instant::now()).unwrap();
            underway.removing().unwrap();
            drop(underway);
            std::fs::remove_file(wt.join("a.txt")).unwrap();
            if !link {
                std::fs::remove_file(wt.join(".git")).unwrap();
            }
            rt.state.prune_worktrees();
            assert_eq!((wt.join("a.txt").exists(), read_status(wt.to_str().unwrap())), (true, Status::Clean));
            assert_eq!(std::fs::read_dir(wt.parent().unwrap()).unwrap().count(), 2, "nothing is left beside it");
        }
        // Files someone deleted themselves stay deleted.
        std::fs::remove_file(wt.join("a.txt")).unwrap();
        rt.state.prune_worktrees();
        assert!(matches!(park(wt.to_str().unwrap()), Parked::Kept(_)) && !wt.join("a.txt").exists());
    }

    #[cfg(unix)]
    #[test]
    fn a_git_that_outlived_molly_is_waited_for() {
        use std::time::{Duration, Instant};
        let (_g, repo, wt) = repo("still-at-it");
        let underway = super::Underway::begin(&wt, None, Instant::now()).unwrap();
        let mut git = std::process::Command::new("sleep").arg("0.5").stdin(underway.held().unwrap()).spawn().unwrap();
        drop(underway);
        let since = Instant::now();
        assert!(super::Underway::begin(&wt, None, since).is_err());
        recreate(repo.to_str().unwrap(), wt.to_str().unwrap(), "molly/wt").unwrap();
        assert!(since.elapsed() > Duration::from_millis(400));
        git.wait().unwrap();
    }

    #[test]
    fn work_counts_as_in_the_project_however_it_got_there() {
        let (_g, repo, wt) = repo("in-project");
        let missing = || super::not_in_project(wt.to_str().unwrap(), "molly/wt");
        assert!(!missing(), "no work yet");
        std::fs::write(wt.join("b.txt"), "b\n").unwrap();
        sh(&wt, &["add", "."]);
        sh(&wt, &["commit", "-q", "-m", "work"]);
        assert!(missing());
        // Merged into the branch the project's folder is on, which isn't main.
        sh(&repo, &["checkout", "-q", "-b", "next"]);
        sh(&repo, &["merge", "-q", "--ff-only", "molly/wt"]);
        assert!(!missing());
        // Squashed into main, as a pull request can be.
        sh(&repo, &["checkout", "-q", "main"]);
        assert!(missing());
        sh(&repo, &["merge", "-q", "--squash", "molly/wt"]);
        sh(&repo, &["commit", "-q", "-m", "squashed"]);
        assert!(!missing());
    }

    #[test]
    fn a_clean_worktree_is_removed_and_its_branch_kept() {
        let (_g, repo, wt) = repo("clean");
        let wt = wt.to_str().unwrap();
        assert_eq!(read_status(wt), Status::Clean);
        assert_eq!(park(wt), Parked::Removed);
        assert!(!Path::new(wt).exists());
        assert!(branch_exists(&repo));
        assert_eq!(read_status(wt), Status::Missing);
    }

    /// Some keep a bare repository and only work in copies of it: `project/.bare`, and a `.git`
    /// file that names it.
    #[test]
    fn a_copy_of_a_bare_repository_is_made_and_removed() {
        let (scratch, repo, _) = repo("bare");
        let project = scratch.0.join("project");
        std::fs::create_dir_all(&project).unwrap();
        sh(&project, &["clone", "-q", "--bare", repo.to_str().unwrap(), ".bare"]);
        std::fs::write(project.join(".git"), "gitdir: ./.bare\n").unwrap();
        sh(&project, &["worktree", "add", "-q", "main"]);
        let main = project.join("main");
        let copy = scratch.0.join("copy");
        let deadline = std::time::Instant::now() + crate::git_process::COPY_LIMIT;
        assert_eq!(super::checkout(main.to_str().unwrap(), &copy, "molly/copy", true, None, deadline), Ok(false));
        assert!(copy.join("a.txt").exists());
        assert_eq!(park(copy.to_str().unwrap()), Parked::Removed);
        assert!(!copy.exists());
    }

    #[test]
    fn a_worktree_with_changes_is_kept() {
        let (_g, repo, wt) = repo("dirty");
        std::fs::write(wt.join("a.txt"), "changed\n").unwrap();
        std::fs::write(wt.join("new.txt"), "new\n").unwrap();
        let wt = wt.to_str().unwrap();
        let holds = Status::Holds(Contents { changed: vec!["a.txt".into(), "new.txt".into()], ..Contents::default() });
        assert_eq!(read_status(wt), holds);
        assert_eq!(park(wt), Parked::Kept(holds));
        assert!(Path::new(wt).join("new.txt").exists());
        assert!(branch_exists(&repo));
    }

    /// Ignored files nothing would make again (a `.env`) keep the worktree; build output doesn't.
    #[test]
    fn ignored_files_keep_a_worktree_but_build_output_does_not() {
        let (_g, repo, wt) = repo("ignored");
        std::fs::write(repo.join(".gitignore"), ".env\nnode_modules/\ntarget/\n").unwrap();
        sh(&repo, &["add", "."]);
        sh(&repo, &["commit", "-q", "-m", "ignore"]);
        sh(&wt, &["merge", "-q", "main"]);
        std::fs::create_dir_all(wt.join("node_modules/a")).unwrap();
        std::fs::write(wt.join("node_modules/a/i.js"), "x\n").unwrap();
        std::fs::create_dir_all(wt.join("target/debug")).unwrap();
        let w = wt.to_str().unwrap();
        assert_eq!(read_status(w), Status::Clean, "build output alone isn't worth keeping");
        assert_eq!(Status::Clean.label(), "No changes");
        std::fs::write(wt.join(".env"), "SECRET=1\n").unwrap();
        let holds = Status::Holds(Contents { ignored: vec![".env".into()], ..Contents::default() });
        assert_eq!(read_status(w), holds);
        assert_eq!(park(w), Parked::Kept(holds));
        assert!(wt.join(".env").exists(), "never removed with the .env inside");
    }

    #[test]
    fn a_removed_worktree_comes_back_from_its_branch() {
        let (_g, repo, wt) = repo("recreate");
        // A commit on the branch, then the worktree goes (by hand, so git still lists it).
        std::fs::write(wt.join("b.txt"), "b\n").unwrap();
        sh(&wt, &["add", "."]);
        sh(&wt, &["commit", "-q", "-m", "b"]);
        std::fs::remove_dir_all(&wt).unwrap();
        recreate(repo.to_str().unwrap(), wt.to_str().unwrap(), "molly/wt").unwrap();
        assert!(wt.join("b.txt").exists(), "the branch's commit is checked out again");
        assert_eq!(read_status(wt.to_str().unwrap()), Status::Clean);
    }

    fn runtime(repo: &Path, wt: &Path, archived: bool) -> Runtime<Molly> {
        let mut s = crate::tests::hermetic();
        s.projects.push(Project { id: 1, name: "repo".into(), path: repo.to_string_lossy().into_owned() });
        let mut t = Thread::new(7, "Fix the login redirect".into(), Some(1));
        t.cwd = Some(wt.to_string_lossy().into_owned());
        t.worktree_branch = Some("molly/wt".into());
        t.archived = archived;
        s.threads.push(t);
        let mut rt = Runtime::new(s, view, (1240.0, 780.0), Env::new(false, 1.0));
        rt.frame(0.0);
        rt
    }

    fn click(rt: &mut Runtime<Molly>, key: &str) {
        rt.invalidate();
        rt.frame(0.0);
        let (x, y) = rt.find(key).unwrap_or_else(|| panic!("{key} should be on screen"));
        rt.pointer_down(x, y);
        rt.pointer_up(x, y);
        rt.frame(0.0);
    }

    #[test]
    fn a_git_read_failure_never_means_missing_or_clean() {
        let dir = std::env::temp_dir().join(format!("molly-unreadable-tree-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.to_str().unwrap();
        assert_eq!(read_status(path), Status::Unreadable);
        assert_eq!(park(path), Parked::Failed);
        assert!(dir.exists());
        std::fs::remove_dir(&dir).unwrap();
        assert_eq!(read_status(path), Status::Missing);
    }

    #[test]
    fn settings_removes_a_clean_worktree_with_undo() {
        let (_g, repo, wt) = repo("settings-clean");
        let mut rt = runtime(&repo, &wt, false);
        rt.state.open_settings(SettingsSection::Worktrees);
        assert!(rt.state.sync_worktrees());
        assert_eq!(rt.state.worktrees.status.get(&7), Some(&Status::Clean));

        click(&mut rt, "worktree-remove-7");
        assert!(!wt.exists(), "removed at once");
        assert!(branch_exists(&repo));
        let t = rt.state.threads.iter().find(|t| t.id == 7).unwrap();
        assert!(t.worktree_parked && t.worktree_branch.as_deref() == Some("molly/wt"));
        assert!(rt.find("worktree-remove-7").is_none(), "there's nothing left to remove");
        assert!(rt.state.toast.is_none(), "its row says so, and no notice does");

        click(&mut rt, "worktree-undo-7");
        assert!(wt.is_dir(), "Undo re-creates it from the branch");
        assert!(!rt.state.threads.iter().find(|t| t.id == 7).unwrap().worktree_parked);
        rt.invalidate();
        rt.frame(0.0);
        assert!(rt.find("worktree-remove-7").is_some());
    }

    #[test]
    fn settings_reads_the_status_after_async_undo_restores_the_worktree() {
        let (_g, repo, wt) = repo("settings-async-undo");
        let mut rt = runtime(&repo, &wt, false);
        rt.state.open_settings(SettingsSection::Worktrees);
        assert!(rt.state.sync_worktrees());
        click(&mut rt, "worktree-remove-7");
        assert!(!wt.exists());

        rt.state.defer_jobs();
        click(&mut rt, "worktree-undo-7");
        assert!(rt.find("worktree-undo-7").is_none(), "it waits for the copy");
        rt.state.finish_jobs();
        rt.state.finish_jobs();
        assert!(wt.is_dir());
        assert_eq!(rt.state.worktrees.status.get(&7), Some(&Status::Clean));
    }

    #[test]
    fn leaving_own_copies_leaves_a_removed_one_be() {
        let (_g, repo, wt) = repo("settings-leave");
        let mut rt = runtime(&repo, &wt, false);
        rt.state.open_settings(SettingsSection::Worktrees);
        assert!(rt.state.sync_worktrees());
        click(&mut rt, "worktree-remove-7");
        assert!(rt.find("worktree-undo-7").is_some());

        rt.state.leave_settings();
        rt.state.sync_worktrees();
        rt.invalidate();
        rt.frame(0.0);
        assert!(rt.state.toast.is_none(), "no notice follows out of the page");
        rt.state.open_settings(SettingsSection::Worktrees);
        rt.invalidate();
        rt.frame(0.0);
        assert!(rt.find("worktree-undo-7").is_none(), "and the row is gone once the page is opened again");
    }

    #[test]
    fn settings_asks_before_removing_a_worktree_with_changes() {
        let (_g, repo, wt) = repo("settings-dirty");
        std::fs::write(wt.join("a.txt"), "changed\n").unwrap();
        let mut rt = runtime(&repo, &wt, false);
        rt.state.open_settings(SettingsSection::Worktrees);
        rt.state.sync_worktrees();

        click(&mut rt, "worktree-remove-7");
        assert!(wt.is_dir(), "nothing removed before the answer");
        assert_eq!(rt.state.overlay, Some(Overlay::ConfirmRemoveWorktree(7)));
        click(&mut rt, "confirm-wt-remove");
        assert!(!wt.exists());
        assert!(branch_exists(&repo));
        assert_eq!(rt.state.worktree_toast_action(), None, "no Undo once changes are gone");
    }

    #[test]
    fn archiving_parks_the_worktree_and_restoring_brings_it_back() {
        let (_g, repo, wt) = repo("archive");
        let mut rt = runtime(&repo, &wt, false);
        rt.state.archive_chats(&[7]);
        assert!(!wt.exists());
        assert!(rt.state.threads.iter().find(|t| t.id == 7).unwrap().worktree_parked);

        rt.state.restore_thread(7);
        assert!(wt.is_dir());
        let t = rt.state.threads.iter().find(|t| t.id == 7).unwrap();
        assert!(!t.worktree_parked && t.preparing.is_none());
        assert_eq!(t.worktree_branch.as_deref(), Some("molly/wt"));
    }

    #[test]
    fn a_worktree_restored_after_its_chat_was_deleted_or_archived_is_parked() {
        let mut states = Vec::new();
        for (name, delete) in [("restore-deleted", true), ("restore-archived", false)] {
            let (_g, repo, wt) = repo(name);
            let mut rt = runtime(&repo, &wt, false);
            rt.state.archive_chats(&[7]);
            assert!(!wt.exists());
            rt.state.defer_jobs();
            rt.state.restore_thread(7);
            if delete {
                rt.state.delete_thread(7);
            } else {
                rt.state.archive_chats(&[7]);
            }
            rt.state.finish_jobs();
            states.push((wt.exists(), branch_exists(&repo)));
        }
        assert_eq!(states, [(false, true), (false, true)]);
    }

    #[test]
    fn archiving_keeps_a_worktree_with_changes_and_its_undo() {
        let (_g, repo, wt) = repo("archive-dirty");
        std::fs::write(wt.join("new.txt"), "new\n").unwrap();
        let mut rt = runtime(&repo, &wt, false);
        rt.state.archive_chats(&[7]);
        assert!(wt.join("new.txt").exists());
        assert!(!rt.state.threads.iter().find(|t| t.id == 7).unwrap().worktree_parked);
        let toast = rt.state.toast.as_ref().unwrap();
        assert!(toast.message.contains("Its work isn’t in "), "{}", toast.message);
        rt.state.undo_last();
        assert!(wt.join("new.txt").exists() && !rt.state.threads.iter().find(|t| t.id == 7).unwrap().archived);
    }

    #[test]
    fn deleting_a_chat_removes_its_clean_worktree_and_keeps_the_branch() {
        for (name, archiving) in [("delete", false), ("delete-while-archiving", true)] {
            let (_g, repo, wt) = repo(name);
            let mut rt = runtime(&repo, &wt, false);
            rt.state.defer_jobs();
            if archiving {
                rt.state.archive_chats(&[7]);
            }
            rt.state.delete_thread(7);
            assert!(wt.is_dir(), "git runs on a job");
            assert_eq!(rt.state.worktrees.leftovers.len(), 1, "listed until the folder is gone");
            rt.state.finish_jobs();
            assert!(!wt.exists());
            assert!(branch_exists(&repo));
            assert!(rt.state.worktrees.leftovers.is_empty() && rt.state.worktrees.removing.is_empty());
        }
    }

    /// What runs in them has no page left to be seen or stopped on, and Molly has room for 16.
    #[test]
    fn the_terminals_of_a_copy_close_once_its_folder_is_gone_and_no_others_do() {
        let ways: [(&str, fn(&mut Molly)); 3] = [
            ("deleted", |s| s.delete_thread(7)),
            ("archived", |s| s.archive_chats(&[7])),
            ("removed", |s| s.remove_worktree(7)),
        ];
        for (how, end) in ways {
            for holds_work in [false, true] {
                let (_g, repo, wt) = repo(&format!("terminals-{how}-{holds_work}"));
                if holds_work {
                    std::fs::write(wt.join("new.txt"), "new\n").unwrap();
                }
                let mut rt = runtime(&repo, &wt, false);
                let s = &mut rt.state;
                s.threads.push(Thread::new(8, "In the project".into(), Some(1)));
                s.open_chat(8);
                s.new_terminal();
                let project = s.visible_shell().unwrap().id;
                s.open_chat(7);
                s.new_terminal();
                s.new_terminal();
                assert_eq!(s.chat_shells(7).len(), 2);

                end(s);

                assert_eq!(wt.exists(), holds_work, "{how}");
                let left = s.shells.iter().filter(|shell| Path::new(&shell.cwd) == wt).count();
                assert_eq!(left, if holds_work { 2 } else { 0 }, "{how}, holds work: {holds_work}");
                assert!(s.shells.iter().any(|shell| shell.id == project), "{how}: the project's own stays");
                assert_eq!(s.term_started.contains(wt.to_str().unwrap()), holds_work);
            }
        }
    }

    #[test]
    fn deleting_a_chat_says_which_branch_has_its_commits() {
        let (_g, repo, wt) = repo("delete-commits");
        std::fs::write(wt.join("b.txt"), "b\n").unwrap();
        sh(&wt, &["add", "."]);
        sh(&wt, &["commit", "-q", "-m", "work"]);
        let mut rt = runtime(&repo, &wt, false);
        rt.state.delete_thread(7);
        assert!(!wt.exists() && branch_exists(&repo));
        assert_eq!(
            rt.state.toast.as_ref().unwrap().message,
            "Kept the work of “Fix the login redirect” on its branch, molly/wt."
        );
        assert_eq!(rt.state.worktree_toast_action(), None, "Settings doesn't list it");
    }

    #[test]
    fn a_deleted_chats_worktree_with_work_stays_listed_after_a_relaunch() {
        let (g, repo, wt) = repo("delete-dirty");
        std::fs::write(wt.join("new.txt"), "new\n").unwrap();
        let mut rt = runtime(&repo, &wt, false);
        rt.state.delete_chats(&[7]);
        assert!(wt.join("new.txt").exists());
        assert_eq!(rt.state.toast.as_ref().unwrap().message, "Kept the work of “Fix the login redirect”.");
        assert_eq!(rt.state.worktree_toast_action(), Some(ToastAction::OpenWorktrees));
        rt.frame(0.0);
        rt.settle_all();
        click(&mut rt, "toast-open-worktrees");
        assert_eq!(rt.state.route, Route::Settings(SettingsSection::Worktrees));

        let root = g.0.join("data");
        let (mut store, _) = crate::store::Store::open_at(root.clone());
        store.sync(&rt.state);
        assert!(store.saved());
        drop(store);
        let mut s = crate::tests::hermetic();
        s.apply_workspace(crate::store::Store::open_at(root).1);
        let mut rt = Runtime::new(s, view, (1240.0, 780.0), Env::new(false, 1.0));
        rt.state.open_settings(SettingsSection::Worktrees);
        rt.state.sync_worktrees();
        assert!(matches!(rt.state.worktrees.status.get(&7), Some(Status::Holds(_))));

        // Removing it there asks first, like a chat's.
        click(&mut rt, "worktree-remove-7");
        assert!(wt.is_dir(), "nothing removed before the answer");
        click(&mut rt, "confirm-wt-remove");
        assert!(!wt.exists());
        assert!(branch_exists(&repo));
        assert!(rt.state.worktrees.leftovers.is_empty());
    }

    #[test]
    fn deleting_a_chat_keeps_commits_that_are_on_no_branch() {
        let (_g, repo, wt) = repo("delete-detached");
        sh(&wt, &["checkout", "-q", "--detach"]);
        sh(&wt, &["commit", "-q", "--allow-empty", "-m", "work"]);
        let mut rt = runtime(&repo, &wt, false);
        rt.state.delete_thread(7);
        assert!(wt.is_dir(), "the only copy of the commit stays");
        assert_eq!(rt.state.worktrees.leftovers.len(), 1);
    }

    #[test]
    fn deleting_a_chat_keeps_a_worktree_another_chat_works_in() {
        let (_g, repo, wt) = repo("delete-shared");
        let mut rt = runtime(&repo, &wt, false);
        let mut other = Thread::new(8, "Second look".into(), Some(1));
        let inside = wt.join("docs");
        std::fs::create_dir_all(&inside).unwrap();
        other.cwd = Some(inside.to_string_lossy().into_owned());
        rt.state.threads.push(other);
        rt.state.delete_thread(7);
        assert!(inside.is_dir());
        rt.state.remove_worktree(7);
        assert!(inside.is_dir(), "Settings doesn't take it away either");

        rt.state.threads.retain(|t| t.id != 8);
        rt.state.remove_worktree(7);
        assert!(!wt.exists());
        assert!(rt.state.worktrees.leftovers.is_empty());
    }

    /// The worktree can't come back (its branch was deleted): nothing runs in the project
    /// folder until the user picks it, and Try again stays possible.
    #[test]
    fn a_failed_restore_holds_the_message_until_the_user_decides() {
        let (_g, repo, wt) = repo("fail");
        let mut rt = runtime(&repo, &wt, false);
        rt.state.archive_chats(&[7]);
        sh(&repo, &["branch", "-D", "molly/wt"]);
        rt.state.open_chat(7);
        rt.state.composer.text = "hello".into();
        rt.state.send_composer();
        let t = rt.state.threads.iter().find(|t| t.id == 7).unwrap();
        assert_eq!(t.held.len(), 1, "the message waits");
        assert_eq!((t.worktree_branch.as_deref(), t.cwd.as_deref()), (Some("molly/wt"), wt.to_str()));
        let notice = t
            .items
            .iter()
            .rposition(|i| matches!(i, Item::Notice { action: Some(NoticeAction::WorktreeFailed), .. }))
            .expect("a notice says so");
        assert!(t.preparing.is_none());

        // Try again fails the same way and still sends nothing.
        click(&mut rt, &format!("notice-worktree-retry-{notice}"));
        let t = rt.state.threads.iter().find(|t| t.id == 7).unwrap();
        assert_eq!(t.held.len(), 1);
        let notice = t
            .items
            .iter()
            .rposition(|i| matches!(i, Item::Notice { action: Some(NoticeAction::WorktreeFailed), .. }))
            .unwrap();

        // Work in the project folder: the chat moves there and the message goes.
        // The other choices are under the line's arrow.
        let line =
            rt.state.threads.iter().find(|t| t.id == 7).unwrap().items.iter().position(crate::trouble::is).unwrap();
        click(&mut rt, &format!("run-{line}"));
        rt.settle_all();
        click(&mut rt, &format!("notice-worktree-project-{notice}"));
        let t = rt.state.threads.iter().find(|t| t.id == 7).unwrap();
        assert!(t.held.is_empty());
        assert_eq!((t.worktree_branch.as_deref(), t.cwd.as_deref()), (None, repo.to_str()));
        assert!(
            t.items.iter().all(|i| !matches!(i, Item::Notice { action: Some(NoticeAction::WorktreeFailed), .. })),
            "the buttons go once used"
        );
    }

    #[test]
    fn stopping_a_queued_restore_cancels_git_and_clears_preparation() {
        let (_g, repo, wt) = repo("cancel-queued-restore");
        let mut rt = runtime(&repo, &wt, false);
        rt.state.archive_chats(&[7]);
        assert!(!wt.exists());
        rt.state.open_chat(7);
        rt.state.defer_jobs();
        rt.state.composer.text = "hello".into();
        rt.state.send_composer();
        assert!(rt.state.worktrees.preparing.contains_key(&7));
        rt.state.stop_turn(7);
        rt.state.finish_jobs();
        let t = rt.state.threads.iter().find(|t| t.id == 7).unwrap();
        assert!(t.held.is_empty() && t.preparing.is_none() && t.worktree_parked);
        assert!(!wt.exists(), "the cancelled restore never checked out the branch");
        assert!(!rt.state.worktrees.preparing.contains_key(&7));
    }

    /// Stop while the worktree comes back, then send again before that restore finishes.
    #[test]
    fn a_restore_stopped_and_sent_again_still_sends() {
        let (_g, repo, wt) = repo("stopped-restore");
        let mut rt = runtime(&repo, &wt, false);
        rt.state.archive_chats(&[7]);
        rt.state.open_chat(7);
        rt.state.defer_jobs();
        rt.state.composer.text = "hello".into();
        rt.state.send_composer();
        assert!(rt.state.threads.iter().find(|t| t.id == 7).unwrap().preparing.is_some());
        rt.state.stop_turn(7);
        rt.state.composer.text = "hello again".into();
        rt.state.send_composer();
        rt.state.finish_jobs();
        assert!(wt.is_dir());
        let t = rt.state.threads.iter().find(|t| t.id == 7).unwrap();
        assert!(t.held.is_empty() && t.preparing.is_none() && !t.worktree_parked, "the message went");
        assert!(
            t.items.iter().all(|i| !matches!(i, Item::Notice { action: Some(NoticeAction::WorktreeFailed), .. })),
            "no failure shown"
        );
    }

    /// The dialog names everything that goes, not only the first kind it finds.
    #[test]
    fn the_remove_dialog_lists_everything_it_deletes() {
        let (_g, repo, wt) = repo("dialog");
        std::fs::write(repo.join(".git/info/exclude"), ".env\ndata/\n*.log\n").unwrap();
        sh(&wt, &["checkout", "-q", "--detach"]);
        sh(&wt, &["commit", "-q", "--allow-empty", "-m", "work"]);
        std::fs::create_dir_all(wt.join("site")).unwrap();
        std::fs::create_dir_all(wt.join("data")).unwrap();
        std::fs::create_dir_all(wt.join("logs")).unwrap();
        for path in ["a.txt", "site/1.txt", "site/2.txt", "site/3.txt", ".env", "data/db", "logs/x.log"] {
            std::fs::write(wt.join(path), "changed\n").unwrap();
        }
        let mut rt = runtime(&repo, &wt, false);
        rt.state.remove_worktree(7);
        assert_eq!(rt.state.overlay, Some(Overlay::ConfirmRemoveWorktree(7)));
        rt.invalidate();
        rt.frame(0.0);
        let shown = rt.accessibility_json().to_string();
        for line in [
            "4 changed files: a.txt, site/1.txt, site/2.txt and 1 more",
            "1 commit that isn’t on a branch",
            "Files that Git ignores: .env, data/ and logs/",
        ] {
            assert!(shown.contains(line), "{line} in {shown}");
        }
        crate::tests::snap_window(&mut rt, "worktree-remove-dialog");
        rt.state.overlay = None;
        rt.state.open_settings(SettingsSection::Worktrees);
        rt.state.sync_worktrees();
        rt.invalidate();
        rt.frame(0.0);
        crate::tests::snap_window(&mut rt, "worktree-holds-row");

        // Something new since the dialog opened: it isn't deleted unseen.
        std::fs::write(wt.join("later.txt"), "x\n").unwrap();
        rt.state.force_remove_worktree(7);
        assert!(wt.join("later.txt").exists());
        rt.state.remove_worktree(7);
        rt.state.force_remove_worktree(7);
        assert!(!wt.exists());
    }

    /// The agent left the worktree on commits no branch holds: removing it would drop them.
    #[test]
    fn archiving_keeps_commits_that_are_on_no_branch() {
        let (_g, repo, wt) = repo("detached");
        sh(&wt, &["checkout", "-q", "--detach"]);
        std::fs::write(wt.join("work.txt"), "work\n").unwrap();
        sh(&wt, &["add", "."]);
        sh(&wt, &["commit", "-q", "-m", "work"]);
        let mut rt = runtime(&repo, &wt, false);
        rt.state.archive_chats(&[7]);
        assert!(wt.join("work.txt").exists(), "the only copy of the commit stays");
        assert!(!rt.state.threads[0].worktree_parked);
        let toast = rt.state.toast.as_ref().unwrap();
        assert_eq!(toast.message, "Archived “Fix the login redirect”. Its work isn’t in repo yet.");

        // Settings asks first too, instead of removing it as if it were clean.
        rt.state.remove_worktree(7);
        assert!(wt.join("work.txt").exists());
        assert_eq!(rt.state.overlay, Some(Overlay::ConfirmRemoveWorktree(7)));

        // Once a branch holds them there is nothing to lose.
        rt.state.overlay = None;
        sh(&wt, &["branch", "kept"]);
        rt.state.archive_chats(&[7]);
        assert!(!wt.exists());
    }

    /// `status.showUntrackedFiles=no` hides new files from `git status` and from
    /// `git worktree remove`, which then deletes them.
    #[test]
    fn archiving_keeps_new_files_that_git_is_set_to_hide() {
        let (_g, repo, wt) = repo("hidden-untracked");
        sh(&repo, &["config", "status.showUntrackedFiles", "no"]);
        std::fs::write(wt.join("new.txt"), "new\n").unwrap();
        let mut rt = runtime(&repo, &wt, false);
        rt.state.archive_chats(&[7]);
        assert!(wt.join("new.txt").exists());
        assert!(!rt.state.threads[0].worktree_parked);
    }

    /// The agent switched branches: the chat comes back on that one, with its commits.
    #[test]
    fn undoing_an_archive_returns_to_the_branch_the_work_is_on() {
        let (_g, repo, wt) = repo("switched");
        sh(&wt, &["switch", "-q", "-c", "feature"]);
        std::fs::write(wt.join("work.txt"), "work\n").unwrap();
        sh(&wt, &["add", "."]);
        sh(&wt, &["commit", "-q", "-m", "work"]);
        let mut rt = runtime(&repo, &wt, false);
        rt.state.archive_chats(&[7]);
        assert!(!wt.exists());
        assert!(rt.state.undo_last());
        assert!(wt.join("work.txt").exists(), "the work is there again");
        assert_eq!(rt.state.threads[0].worktree_branch.as_deref(), Some("feature"));
    }

    #[test]
    fn a_renamed_project_comes_back_with_its_chats_and_their_copies() {
        let (_g, repo, wt) = repo("renamed");
        std::fs::write(wt.join("work.txt"), "work\n").unwrap();
        let mut rt = runtime(&repo, &wt, false);
        let id = rt.state.projects[0].id;
        rt.state.threads[0].project = Some(id);
        let moved = repo.with_file_name("renamed-now");
        std::fs::create_dir(&moved).unwrap();
        // A copy of the project is another project, for as long as the first is there.
        let twin = repo.with_file_name("twin");
        let copied =
            std::process::Command::new("cp").arg("-r").args([&repo, &twin]).status().is_ok_and(|s| s.success());
        assert!(copied || cfg!(windows));
        if copied {
            rt.state.open_project_folder(&twin);
            assert_eq!(rt.state.projects.len(), 2);
        }
        std::fs::remove_dir(&moved).unwrap();
        std::fs::rename(&repo, &moved).unwrap();
        rt.state.look_at_projects(crate::project_folders::Drives::here);
        assert!(rt.state.projects.iter().all(|p| p.id != id), "its folder is gone");
        assert!(super::git(wt.to_str().unwrap(), &["status"]).is_err());

        rt.state.open_project_folder(&moved);
        let project = rt.state.projects.iter().find(|p| p.id == id).expect("the same project");
        assert_eq!(project.path, moved.to_str().unwrap());
        assert_eq!(rt.state.active_project, Some(id));
        assert!(super::git(wt.to_str().unwrap(), &["status", "--porcelain"]).unwrap().contains("work.txt"));
    }

    /// Runs `f` where `git worktree <what>` fails with a password in what it says.
    #[cfg(unix)]
    fn failing(root: &Path, what: &str, f: impl FnOnce()) {
        use std::os::unix::fs::PermissionsExt;
        let paths = std::env::var("PATH").unwrap();
        let bin = root.join("bin");
        std::fs::create_dir_all(&bin).unwrap();
        let said = "fatal: unable to access 'https://me:TOK/EN123@example.com/a/': no";
        let script = format!(
            "#!/bin/sh\ncase \"$*\" in *'worktree {what}'*) echo \"{said}\" >&2; exit 128 ;; esac\nPATH='{paths}' exec git \"$@\"\n"
        );
        std::fs::write(bin.join("git"), script).unwrap();
        std::fs::set_permissions(bin.join("git"), std::fs::Permissions::from_mode(0o755)).unwrap();
        crate::agent::with_test_paths(bin.to_str(), &paths, f);
    }

    #[cfg(unix)]
    #[test]
    fn a_copy_that_cant_be_removed_or_connected_never_shows_a_password() {
        let shown = "fatal: unable to access 'https://example.com/a/': no";
        let (g, repo, wt) = repo("password");
        let mut rt = runtime(&repo, &wt, false);
        let toast = |s: &Molly| s.toast.as_ref().map(|t| t.message.clone()).unwrap_or_default();
        failing(&g.0, "remove", || rt.state.remove_worktree(7));
        assert_eq!(toast(&rt.state), format!("Couldn't remove the copy. {shown}"));
        assert!(wt.exists());

        rt.state.threads[0].project = Some(rt.state.projects[0].id);
        let moved = repo.with_file_name("moved");
        std::fs::rename(&repo, &moved).unwrap();
        rt.state.look_at_projects(crate::project_folders::Drives::here);
        failing(&g.0, "repair", || {
            rt.state.project_moved_to(moved.to_str().unwrap());
        });
        assert_eq!(toast(&rt.state), format!("Couldn’t connect the project’s own copies to it again. {shown}"));
    }

    /// Deleted by hand, or by an archive Molly was closed under.
    #[test]
    fn a_copy_whose_folder_went_comes_back_on_the_branch_its_agent_switched_to() {
        let (_g, repo, wt) = repo("switched-gone");
        sh(&wt, &["switch", "-q", "-c", "feature/two"]);
        std::fs::write(wt.join("work.txt"), "work\n").unwrap();
        sh(&wt, &["add", "."]);
        sh(&wt, &["commit", "-q", "-m", "work"]);
        for relaunched in [false, true] {
            let mut rt = runtime(&repo, &wt, false);
            std::fs::remove_dir_all(&wt).unwrap();
            if relaunched {
                rt.state.prune_worktrees();
            }
            rt.state.restore_worktree(7);
            assert!(wt.join("work.txt").exists(), "{:?}", rt.state.threads[0].items);
            assert_eq!(rt.state.threads[0].worktree_branch.as_deref(), Some("feature/two"));
        }
    }

    /// A missing folder's record in Git is the last thing that names its detached commits.
    #[test]
    fn launch_keeps_the_record_of_commits_that_are_on_no_branch() {
        let (_g, repo, wt) = repo("forget-detached");
        sh(&wt, &["checkout", "-q", "--detach"]);
        sh(&wt, &["commit", "-q", "--allow-empty", "-m", "work"]);
        std::fs::remove_dir_all(&wt).unwrap();
        let mut rt = runtime(&repo, &wt, false);
        rt.state.prune_worktrees();
        let listed = super::git(repo.to_str().unwrap(), &["worktree", "list", "--porcelain"]).unwrap();
        assert!(listed.contains("detached"), "{listed}");
        let error = recreate(repo.to_str().unwrap(), wt.to_str().unwrap(), "molly/wt").unwrap_err();
        assert!(error.contains("aren’t on a branch"), "{error}");

        // With a branch on them, the record goes and the worktree can come back.
        sh(&repo, &["branch", "kept", listed.split("HEAD ").nth(2).unwrap().split_whitespace().next().unwrap()]);
        rt.state.prune_worktrees();
        recreate(repo.to_str().unwrap(), wt.to_str().unwrap(), "molly/wt").unwrap();
    }

    proptest::proptest! {
        #![proptest_config(proptest::test_runner::Config::with_cases(48))]
        #[test]
        fn pending_git_job_never_releases_cancelled_prompts(
            ops in proptest::collection::vec(0..4u8, 1..40)
        ) {
            let mut s = crate::tests::hermetic();
            let mut t = Thread::new(7, "Branch".into(), None);
            t.worktree_branch = Some("molly/test".into());
            t.cwd = Some("/".into());
            s.threads.push(t);
            s.worktrees.removing.insert(7);
            let mut pending = Vec::new();
            for (n, op) in ops.into_iter().enumerate() {
                match op {
                    0 => { s.stop_turn(7); pending.clear(); }
                    1 => s.restore_worktree(7),
                    _ => {
                        pending.push(n.to_string());
                        s.dispatch_turn(7, crate::thread::Prompt::new(n.to_string(), vec![]));
                    }
                }
                let t = &s.threads[0];
                assert_eq!(t.held.iter().map(|p| &p.text).collect::<Vec<_>>(), pending.iter().collect::<Vec<_>>());
                assert_eq!(t.preparing.is_some(), !pending.is_empty());
                assert!(!s.agents.is_running(7));
            }
        }
    }

    #[test]
    fn send_during_removal_waits_for_git_and_stop_does_not_replay_it() {
        for archive in [true, false] {
            for cancel in [true, false] {
                let (_g, repo, wt) = repo("send-during-remove");
                let mut rt = runtime(&repo, &wt, false);
                let s = &mut rt.state;
                s.defer_jobs();
                if archive {
                    s.archive_chats(&[7]);
                } else {
                    s.remove_worktree(7);
                }
                s.open_chat(7);
                s.composer.text = "check the branch".into();
                s.send_composer();
                assert_eq!(s.threads[0].held.len(), 1);
                assert!(!s.agents.is_running(7));
                if cancel {
                    s.stop_turn(7);
                }
                s.finish_jobs();
                let t = &s.threads[0];
                assert!(t.held.is_empty() && t.preparing.is_none());
                assert_eq!(wt.is_dir(), archive || !cancel);
                assert_eq!(t.worktree_parked, !wt.is_dir());
                assert!(s.worktrees.removing.is_empty());
                assert_eq!(t.items.iter().filter(|i| matches!(i, Item::User { .. })).count(), 1);
            }
        }
    }

    #[test]
    fn a_turn_in_a_parked_chat_recreates_the_worktree_first() {
        let (_g, repo, wt) = repo("turn");
        let mut rt = runtime(&repo, &wt, false);
        rt.state.archive_chats(&[7]);
        assert!(!wt.exists());
        // Opened from its toast (no restore), then used.
        rt.state.open_chat(7);
        rt.state.composer.text = "hello".into();
        rt.state.send_composer();
        assert!(wt.is_dir(), "the worktree came back instead of the chat moving to the project folder");
        let t = rt.state.threads.iter().find(|t| t.id == 7).unwrap();
        assert_eq!(t.cwd.as_deref(), Some(wt.to_str().unwrap()));
        assert_eq!(t.worktree_branch.as_deref(), Some("molly/wt"));
    }

    /// Asked to end, an agent still writes what it was at. That is work in the copy like any other.
    #[test]
    #[cfg(unix)]
    fn what_an_agent_writes_as_it_ends_stays_in_its_copy() {
        use std::os::unix::fs::PermissionsExt;
        let ways: [(&str, fn(&mut Molly)); 3] = [
            ("deleted", |s| s.delete_thread(7)),
            ("archived", |s| s.archive_chats(&[7])),
            ("removed", |s| s.remove_worktree(7)),
        ];
        for (how, end) in ways {
            let (g, repo, wt) = repo(&format!("last-words-{how}"));
            let bin = g.0.join("claude");
            std::fs::write(
                &bin,
                r#"#!/bin/bash
trap 'sleep 0.3; echo done > last.txt; exit' TERM
while read -r line; do
  case "$line" in
    *'"subtype":"initialize"'*)
      echo '{"type":"control_response","response":{"subtype":"success","request_id":"molly-init","response":{"commands":[],"models":[]}}}';;
    *'"type":"user"'*)
      echo '{"type":"system","subtype":"init","session_id":"s"}'
      echo '{"type":"result","subtype":"success","is_error":false,"result":"ok"}';;
  esac
done
"#,
            )
            .unwrap();
            std::fs::set_permissions(&bin, std::fs::Permissions::from_mode(0o755)).unwrap();
            let mut rt = runtime(&repo, &wt, false);
            let s = &mut rt.state;
            let claude = s.providers.iter_mut().find(|p| p.id == "claude").unwrap();
            (claude.path, claude.installed, claude.enabled) = (Some(bin), true, true);
            s.threads.iter_mut().find(|t| t.id == 7).unwrap().provider = "claude".into();
            s.open_chat(7);
            s.send_to_chat(7, "hello".into(), Vec::new(), Vec::new());
            let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
            while !s.agents.has_conn(7) || s.turn_running(7) {
                assert!(std::time::Instant::now() < deadline, "the agent never answered");
                s.drain_agent_events();
                std::thread::sleep(std::time::Duration::from_millis(10));
            }

            end(s);

            assert!(wt.join("last.txt").is_file(), "{how}: what the agent wrote last is gone");
            assert!(s.worktrees.removing.is_empty());
        }
    }
}
