//! Whether an agent may start in a folder. Molly asks once and remembers the answer for exactly
//! that folder. Until then what was sent waits. The answer is kept with Molly's own data, by the
//! folder's real path and what tells it apart from another one put in its place.

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use rune::{El, col, row};
use rune_kit::Kit;
use serde::{Deserialize, Serialize};

use crate::overlays::dialogs;
use crate::state::{Molly, Overlay, Route};
use crate::streamer::{one_line, text};
use crate::theme;
use crate::thread::{Item, Prompt, Thread};

/// A press or key meant for what was there before the question never answers it.
const TOO_SOON: Duration = Duration::from_millis(600);

/// Whether Git may make or bring back a copy.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum GitStep {
    Go,
    /// The question has it now.
    Waits,
    /// There's nothing to ask about, and that is no yes.
    Unreadable,
}

pub(crate) const UNREADABLE: &str = "Molly can’t open the project’s folder.";

/// Tells a file or folder apart from another one with its name.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
struct Mark {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    number: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    born: Option<u64>,
}

impl Mark {
    /// `None` when the system tells nothing that would.
    fn of(meta: &std::fs::Metadata) -> Option<Mark> {
        #[cfg(unix)]
        let number = Some(std::os::unix::fs::MetadataExt::ino(meta));
        #[cfg(not(unix))]
        let number = None;
        let born = meta
            .created()
            .ok()
            .and_then(|at| at.duration_since(std::time::UNIX_EPOCH).ok())
            .and_then(|at| u64::try_from(at.as_nanos()).ok());
        (number.is_some() || born.is_some()).then_some(Mark { number, born })
    }
}

/// A folder as it is now.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Folder {
    path: PathBuf,
    /// `None` where the system tells nothing about it. A yes then counts until Molly closes.
    mark: Option<Mark>,
    /// Its repository's, which another one put in the same folder doesn't share.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    repo: Option<Mark>,
}

/// Where a folder really is. Some drives on Windows can't say: then it's where it was found.
fn real(path: &Path) -> Option<PathBuf> {
    path.canonicalize().ok().or_else(|| path.is_dir().then(|| std::path::absolute(path).ok())?)
}

/// The folder a yes speaks of: the top of its repository, or the folder itself. A repository around
/// all of a person's own files says nothing about one folder among them.
fn top_of(path: &Path) -> Option<PathBuf> {
    let path = real(path)?;
    let home = rune::dirs::home().and_then(|home| home.canonicalize().ok());
    let around_home = |dir: &Path| home.as_ref().is_some_and(|home| home.starts_with(dir));
    let top = path.ancestors().find(|dir| std::fs::symlink_metadata(dir.join(".git")).is_ok());
    Some(top.filter(|top| !around_home(top)).unwrap_or(&path).to_path_buf())
}

#[cfg(test)]
thread_local! {
    /// Folders this test's system tells nothing about.
    static BLURRED: std::cell::RefCell<Vec<PathBuf>> = const { std::cell::RefCell::new(Vec::new()) };
}

impl Folder {
    fn read(path: &Path) -> Option<Folder> {
        let path = top_of(path)?;
        let mark = Mark::of(&std::fs::metadata(&path).ok().filter(std::fs::Metadata::is_dir)?);
        let (mark, repo) = match std::fs::symlink_metadata(path.join(".git")).map(|meta| Mark::of(&meta)) {
            Ok(Some(repo)) => (mark, Some(repo)),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => (mark, None),
            _ => (None, None),
        };
        #[cfg(test)]
        let mark = mark.filter(|_| !BLURRED.with_borrow(|blurred| blurred.contains(&path)));
        Some(Folder { path, mark, repo })
    }

    /// Whether a yes to `self` still speaks of `now`. A folder may become a repository later.
    fn covers(&self, now: &Folder) -> bool {
        self.path == now.path && self.mark == now.mark && (self.repo.is_none() || self.repo == now.repo)
    }
}

/// The folders people said yes to, as saved. Nothing saved yet means Molly never asked before.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Kept {
    folders: Vec<Folder>,
}

/// What can't be read trusts nothing, and spoils nothing else that is saved with it.
pub fn kept<'de, D: serde::Deserializer<'de>>(from: D) -> Result<Option<Kept>, D::Error> {
    let value = serde_json::Value::deserialize(from)?;
    let mut kept: Kept = serde_json::from_value(value).unwrap_or_default();
    kept.folders.retain(|folder| folder.mark.is_some());
    Ok(Some(kept))
}

/// Lets one agent start in one folder. Only this file makes them, and nothing starts without one.
pub struct Cleared(Option<PathBuf>);

impl Cleared {
    /// `molly host` serves the folder the person started it in, and says so as it starts.
    pub(crate) fn where_hosted(folder: &str) -> Cleared {
        Cleared(Some(folder.into()))
    }

    #[cfg(all(test, unix))]
    pub(crate) fn for_test() -> Cleared {
        Cleared(None)
    }

    /// Whether `cmd` starts where this was given for.
    pub(crate) fn fits(&self, cmd: &std::process::Command) -> bool {
        self.0.as_deref().map_or(cfg!(test), |folder| cmd.get_current_dir() == Some(folder))
    }
}

struct Question {
    folder: Folder,
    agent: String,
    opened: Instant,
}

/// What waits for a yes besides messages.
enum Then {
    SignIn { thread: usize, method: String },
    Copy { thread: usize, repo: Option<String> },
    Restore { thread: usize },
}

impl Then {
    fn thread(&self) -> usize {
        match self {
            Then::SignIn { thread, .. } | Then::Copy { thread, .. } | Then::Restore { thread } => *thread,
        }
    }
}

pub struct Trust {
    folders: Vec<Folder>,
    /// Where agents ran before Molly asked, until those folders have been read.
    ran: BTreeSet<PathBuf>,
    /// Molly has asked since it can: from then on only a yes counts.
    asks: bool,
    /// The chats with a message that waits, and whether the question was already shown for it.
    waiting: BTreeMap<usize, bool>,
    then: Vec<Then>,
    question: Option<Question>,
    /// Most tests are about something else.
    #[cfg(test)]
    pub(crate) everything: bool,
}

impl Default for Trust {
    fn default() -> Self {
        Trust {
            folders: Vec::new(),
            ran: BTreeSet::new(),
            asks: true,
            waiting: BTreeMap::new(),
            then: Vec::new(),
            question: None,
            #[cfg(test)]
            everything: true,
        }
    }
}

fn covered(folders: &[Folder], ran: &BTreeSet<PathBuf>, folder: &Path) -> bool {
    let Some(now) = Folder::read(folder) else { return false };
    // An agent reads its own settings from there wherever it works.
    let home = || rune::dirs::home().and_then(|home| home.canonicalize().ok());
    folders.iter().any(|f| f.covers(&now))
        || ran.contains(folder)
        || ran.contains(&now.path)
        || home().is_some_and(|home| home == now.path)
}

/// The folders that are trusted, for whoever starts Git.
#[derive(Clone, Default)]
struct Known {
    folders: Vec<Folder>,
    ran: BTreeSet<PathBuf>,
}

#[cfg(not(test))]
static KNOWN: std::sync::RwLock<Known> = std::sync::RwLock::new(Known { folders: Vec::new(), ran: BTreeSet::new() });

#[cfg(test)]
thread_local! {
    /// Each test runs its jobs on its own thread. Where nothing is said, everything is trusted.
    static KNOWN: std::cell::RefCell<Option<Known>> = const { std::cell::RefCell::new(None) };
}

/// Folders that had no repository until Molly made one, while it runs. Git goes on in them. For an
/// agent they need a yes like any other.
static MADE: std::sync::Mutex<Vec<Folder>> = std::sync::Mutex::new(Vec::new());

pub(crate) fn repository_made(dir: &Path) {
    MADE.lock().unwrap_or_else(|e| e.into_inner()).extend(Folder::read(dir));
}

/// Why Git didn't start.
pub(crate) const NO_GIT_YET: &str = "Git starts here once you trust this folder. Molly asks with your first message.";

/// Whether `cmd`, a Git or something that starts one, may run. A repository that isn't trusted yet
/// is only a folder to Molly.
pub(crate) fn lets_git_run(cmd: &std::process::Command) -> bool {
    #[cfg(test)]
    let Some(known) = KNOWN.with_borrow(Clone::clone) else { return true };
    #[cfg(not(test))]
    let known = KNOWN.read().unwrap_or_else(|e| e.into_inner()).clone();
    let args: Vec<&std::ffi::OsStr> = cmd.get_args().collect();
    // Where it ends up: each `-C` goes on from the one before.
    let mut at = cmd.get_current_dir().unwrap_or(Path::new(".")).to_path_buf();
    at.extend(args.windows(2).filter(|two| two[0] == "-C").map(|two| two[1]));
    let named = args.windows(2).filter(|two| two[0] == "--git-dir").map(|two| at.join(two[1]));
    let inline = args.iter().filter_map(|arg| arg.to_str()?.strip_prefix("--git-dir=")).map(|dir| at.join(dir));
    std::iter::once(at.clone()).chain(named).chain(inline).all(|dir| known.lets_git_into(&dir))
}

fn known() -> Known {
    #[cfg(test)]
    return KNOWN.with_borrow(Clone::clone).unwrap_or_default();
    #[cfg(not(test))]
    KNOWN.read().unwrap_or_else(|e| e.into_inner()).clone()
}

/// The folders with a yes, by their paths alone.
pub(crate) fn folders() -> Vec<PathBuf> {
    let known = known();
    known.folders.into_iter().map(|f| f.path).chain(known.ran).collect()
}

/// Trusts the folder at `path`, wherever it is, for this test.
#[cfg(all(test, windows))]
pub(crate) fn tests_trust(path: &str) {
    KNOWN.set(Some(Known { folders: vec![Folder { path: path.into(), mark: None, repo: None }], ..Known::default() }));
}

/// `place`, which Git's own files in `folder` name, if Molly may look there.
pub(crate) fn led(place: PathBuf, folder: &Path, project: Option<&Path>) -> Option<PathBuf> {
    known().led(place, folder, project)
}

impl Known {
    /// `place`, which Git's own files in `folder` name, if Molly may look there: on this computer, in
    /// that folder, in the `project` it's a copy of, or in a trusted one. Once `folder` has a yes, Git
    /// itself goes wherever they lead.
    fn led(&self, place: PathBuf, folder: &Path, project: Option<&Path>) -> Option<PathBuf> {
        let own = |dir| !crate::other_computers::outside(&place, Some(dir));
        let trusted = || {
            let mut trusted = self.folders.iter().map(|f| &f.path).chain(&self.ran);
            trusted.any(|dir| crate::other_computers::inside(&place, dir))
                || covered(&self.folders, &self.ran, folder)
                || self.kept_apart(&place)
        };
        (own(folder) || project.is_some_and(own) || trusted()).then_some(place)
    }

    /// Whether `place` is in the repository of a trusted folder that keeps it somewhere else, as a
    /// submodule or a copy does. Only that folder's own `.git` is read.
    fn kept_apart(&self, place: &Path) -> bool {
        let repository = |dir: &Path| {
            let link = named_in(&dir.join(".git"))?;
            let copies = link.parent().filter(|at| at.ends_with("worktrees")).and_then(Path::parent);
            Some(copies.map_or_else(|| link.clone(), Path::to_path_buf))
        };
        self.folders.iter().map(|f| &f.path).chain(&self.ran).any(|dir| {
            repository(dir).is_some_and(|repo| crate::other_computers::inside(place, &repo))
                && covered(&self.folders, &self.ran, dir)
        })
    }

    fn lets_git_into(&self, dir: &Path) -> bool {
        // Git can't start where there's nothing.
        let Some(dir) = real(dir) else { return true };
        // As Git tells.
        let there = |d: &Path, name| std::fs::symlink_metadata(d.join(name)).is_ok();
        let bare = |d: &Path| there(d, "HEAD") && (there(d, "objects") || there(d, "commondir"));
        let Some(root) = dir.ancestors().find(|d| std::fs::symlink_metadata(d.join(".git")).is_ok() || bare(d)) else {
            return true;
        };
        let home = rune::dirs::home().and_then(|home| home.canonicalize().ok());
        let own = || crate::agent::conn::ProbeDir::place().and_then(|place| place.canonicalize().ok());
        let made = || {
            let made = MADE.lock().unwrap_or_else(|e| e.into_inner());
            !made.is_empty() && Folder::read(&dir).is_some_and(|now| made.iter().any(|f| f.covers(&now)))
        };
        if home.is_some_and(|home| home.starts_with(root))
            || covered(&self.folders, &self.ran, &dir)
            || own().is_some_and(|own| dir.starts_with(own))
            || made()
        {
            return true;
        }
        let git = root.join(".git");
        let named = named_in(&git);
        let record = named.clone().and_then(|place| self.led(place, root, None));
        // Where Molly doesn't look, it can't tell whose this is.
        if named.is_some() && record.is_none() {
            return false;
        }
        let record = record.and_then(|path| path.canonicalize().ok());
        let common = record.as_ref().and_then(|_| self.copied_repository(root, None));
        // The one that holds the record comes first: another may be on a drive that doesn't answer.
        let mut near: Vec<&PathBuf> = self.folders.iter().map(|f| &f.path).chain(&self.ran).collect();
        near.sort_by_key(|f| !record.as_ref().is_some_and(|record| record.starts_with(f)));
        near.into_iter().filter(|f| covered(&self.folders, &self.ran, f)).filter_map(|f| self.repository(f)).any(
            |repo| {
                common.as_ref() == Some(&repo)
                    || (record.is_none() && bare(root) && root == repo)
                    || record.as_ref().is_some_and(|record| registered_submodule(root, record, &repo))
            },
        )
    }
}

fn registered_submodule(worktree: &Path, record: &Path, repo: &Path) -> bool {
    if !record.starts_with(repo.join("modules")) || record.join("commondir").exists() {
        return false;
    }
    let config = record.join("config");
    if !std::fs::symlink_metadata(&config).is_ok_and(|meta| meta.is_file()) {
        return false;
    }
    // Where the submodule's files are. Git for Windows doesn't open the long form of a path.
    let Ok(config) = config.strip_prefix(repo) else { return false };
    let Ok(out) = crate::agent::git_command()
        .current_dir(repo)
        .args(["config", "--no-includes", "--null", "--file"])
        .arg(config)
        .args(["--get", "core.worktree"])
        .output()
    else {
        return false;
    };
    out.status.success()
        && std::str::from_utf8(&out.stdout)
            .ok()
            .and_then(|value| value.strip_suffix('\0'))
            .and_then(|value| record.join(value).canonicalize().ok())
            .is_some_and(|path| path == worktree)
}

impl Trust {
    pub(crate) fn to_save(&self) -> Option<Kept> {
        let known = self.folders.iter().filter(|folder| folder.mark.is_some() && folder.path.to_str().is_some());
        self.asks.then(|| Kept { folders: known.cloned().collect() })
    }

    /// Whether agents may work in this folder: it or the top of its repository has a yes.
    pub(crate) fn covers(&self, folder: &Path) -> bool {
        #[cfg(test)]
        if self.everything {
            return true;
        }
        covered(&self.folders, &self.ran, folder)
    }

    fn add(&mut self, folder: Folder) {
        self.folders.retain(|f| f.path != folder.path);
        self.folders.push(folder);
        self.tell_git();
    }

    fn known(&self) -> Known {
        Known { folders: self.folders.clone(), ran: self.ran.clone() }
    }

    /// What Git would go by with `folder` trusted as well.
    fn known_with(&self, folder: &Folder) -> Known {
        let folders = self.folders.iter().chain([folder]).cloned().collect();
        Known { folders, ran: self.ran.clone() }
    }

    /// What Git, which runs on other threads, goes by from now on.
    fn tell_git(&self) {
        #[cfg(test)]
        if self.everything {
            return;
        }
        let known = self.known();
        #[cfg(test)]
        KNOWN.set(Some(known));
        #[cfg(not(test))]
        {
            *KNOWN.write().unwrap_or_else(|e| e.into_inner()) = known;
        }
    }
}

impl Known {
    /// The repository `dir` is in, by its files alone, without running Git.
    fn repository(&self, dir: &Path) -> Option<PathBuf> {
        let git = git_of(dir)?;
        if git.is_dir() {
            return git.canonicalize().ok();
        }
        // A submodule's, or one kept in another place, is whole by itself.
        self.copied_repository(dir, None).or_else(|| {
            self.led(named_in(&git)?, git.parent()?, None)?.canonicalize().ok().filter(|place| {
                place.join("HEAD").exists() && place.join("objects").is_dir() && !place.join("commondir").exists()
            })
        })
    }

    /// The repository that `dir` is a copy of, as Git makes them. `project` is the one Molly copied.
    fn copied_repository(&self, dir: &Path, project: Option<&Path>) -> Option<PathBuf> {
        let git = git_of(dir)?;
        let folder = git.parent()?;
        let led = |place| self.led(place, folder, project);
        let record = led(named_in(&git)?)?.canonicalize().ok()?;
        let common = std::fs::read_to_string(record.join("commondir")).ok()?;
        let common = led(record.join(common.trim_end_matches(['\r', '\n'])))?.canonicalize().ok()?;
        if record.parent()? != common.join("worktrees") {
            return None;
        }
        let backlink = std::fs::read_to_string(record.join("gitdir")).ok()?;
        let backlink = led(record.join(backlink.trim_end_matches(['\r', '\n'])))?;
        // Git keeps a link each way.
        (backlink.file_name()? == ".git" && backlink.parent()?.canonicalize().ok()? == folder).then_some(common)
    }
}

fn git_of(dir: &Path) -> Option<PathBuf> {
    dir.canonicalize().ok()?.ancestors().map(|d| d.join(".git")).find(|git| git.exists())
}

/// Where a `.git` that is a file says it leads.
fn named_in(git: &Path) -> Option<PathBuf> {
    let link = std::fs::read_to_string(git).ok()?;
    Some(git.parent()?.join(link.trim_end().strip_prefix("gitdir: ")?))
}

/// Whether an agent has worked in this chat from Molly. One that was only brought in still has
/// the conversation it came with.
fn agent_ran(t: &Thread) -> bool {
    let theirs = t.brought_from.as_ref().map(|from| &from.id);
    t.host.is_none() && t.session_id.iter().chain(t.sessions.values()).any(|id| Some(id) != theirs)
}

impl Molly {
    /// The folder whose answer counts for chat `t` when it works in `cwd`: a copy Molly made goes
    /// by the project it was made from.
    fn answers_for(&self, t: &Thread, cwd: Option<&str>) -> Option<PathBuf> {
        let project =
            t.project.and_then(|id| self.projects.iter().find(|p| p.id == id)).map(|p| PathBuf::from(&p.path));
        let cwd = cwd.map(PathBuf::from);
        if t.worktree_pending {
            return project;
        }
        if t.worktree_branch.is_some()
            && let (Some(project), Some(cwd)) = (&project, &cwd)
        {
            let known = self.trust.known();
            let copied = || known.copied_repository(cwd, Some(project));
            if !cwd.exists() || copied().is_some_and(|repo| Some(repo) == known.repository(project)) {
                return Some(project.clone());
            }
        }
        cwd.or(project)
    }

    /// The folder whose answer counts for a copy made of `repo`, which can be a chat's own copy.
    fn copied_from(&self, repo: &str) -> PathBuf {
        let copy = self.threads.iter().find(|t| t.worktree_branch.is_some() && t.cwd.as_deref() == Some(repo));
        copy.and_then(|t| self.answers_for(t, Some(repo))).unwrap_or_else(|| repo.into())
    }

    /// Lets chat `id`'s agent start in `cwd`, if its folder is trusted.
    pub(crate) fn cleared(&self, id: usize, cwd: &str) -> Option<Cleared> {
        let t = self.threads.iter().find(|t| t.id == id)?;
        self.trust.covers(&self.answers_for(t, Some(cwd))?).then(|| Cleared(Some(cwd.into())))
    }

    /// The folder chat `id` needs a yes for. One that isn't there has nothing to ask about.
    fn untrusted(&self, id: usize) -> Option<Folder> {
        let t = self.threads.iter().find(|t| t.id == id && t.host.is_none())?;
        let copied = self.trust.then.iter().find_map(|then| match then {
            Then::Copy { thread, repo: Some(repo) } if *thread == id => Some(self.copied_from(repo)),
            _ => None,
        });
        let folder = copied.or_else(|| self.answers_for(t, t.cwd.as_deref()))?;
        if self.trust.covers(&folder) { None } else { Folder::read(&folder) }
    }

    /// Keeps a message until its folder is trusted, whoever or whatever sent it. Gives it back
    /// when it can go.
    pub(crate) fn hold_for_trust(&mut self, id: usize, prompt: Prompt) -> Option<Prompt> {
        if self.untrusted(id).is_none() {
            self.trust.waiting.remove(&id);
            return Some(prompt);
        }
        if let Some(t) = self.threads.iter_mut().find(|t| t.id == id) {
            t.held.push(prompt);
            t.touch();
        }
        self.wait_for_trust(id);
        None
    }

    /// Chat `id` can't go on before a yes.
    pub(crate) fn wait_for_trust(&mut self, id: usize) {
        let new = self.trust.waiting.insert(id, false).is_none();
        self.refresh_thread_status(id);
        self.ask_for_trust();
        if new && self.trust.question.is_none() {
            self.notify_chat(id, "needs your answer");
        }
    }

    pub(crate) fn waits_for_trust(&self, id: usize) -> bool {
        self.trust.waiting.contains_key(&id)
            && self.threads.iter().any(|t| t.id == id && !t.archived && !t.held.is_empty())
    }

    /// A sign-in starts the agent too. Whether it may go on now.
    pub(crate) fn sign_in_is_trusted(&mut self, thread: usize, method: &str) -> bool {
        let Some(folder) = self.untrusted(thread) else { return true };
        self.trust.then.retain(|then| !matches!(then, Then::SignIn { .. }));
        self.trust.then.push(Then::SignIn { thread, method: method.to_owned() });
        self.open_question(folder, thread);
        false
    }

    /// Making a copy goes by the repository's own settings. Whether that may start now.
    pub(crate) fn copy_is_trusted(&mut self, thread: usize, repo: &Option<String>) -> GitStep {
        let Some(from) = repo.as_deref().map(|repo| self.copied_from(repo)) else { return GitStep::Go };
        self.git_step_is_trusted(&from, Then::Copy { thread, repo: repo.clone() })
    }

    /// The same for a copy that comes back.
    pub(crate) fn restore_is_trusted(&mut self, thread: usize, repo: &Option<String>) -> GitStep {
        let Some(from) = repo.as_ref().map(PathBuf::from) else { return GitStep::Go };
        self.git_step_is_trusted(&from, Then::Restore { thread })
    }

    /// With no message to wait, the question itself is all there is to see.
    fn git_step_is_trusted(&mut self, from: &Path, then: Then) -> GitStep {
        if self.trust.covers(from) {
            return GitStep::Go;
        }
        let Some(folder) = Folder::read(from) else { return GitStep::Unreadable };
        let id = then.thread();
        self.trust.then.retain(|then| matches!(then, Then::SignIn { .. }) || then.thread() != id);
        self.trust.then.push(then);
        if self.threads.iter().any(|t| t.id == id && !t.held.is_empty()) {
            self.wait_for_trust(id);
        } else {
            self.open_question(folder, id);
        }
        GitStep::Waits
    }

    /// The chat on screen that waits, or one it started.
    fn waiting_here(&self) -> Option<usize> {
        let open = self.active_thread?;
        let started = |id: &usize| self.threads.iter().any(|t| t.id == *id && t.delegated_from == Some(open));
        let waits = |id: &usize| self.waits_for_trust(*id);
        Some(open).filter(waits).or_else(|| self.trust.waiting.keys().copied().filter(waits).find(started))
    }

    /// Shows the question once for each message that waits, when its chat is on screen. Run on
    /// every poll too, since a chat can come on screen later.
    pub(crate) fn ask_for_trust(&mut self) -> bool {
        if self.trust.question.is_some() && self.overlay != Some(Overlay::TrustFolder) {
            // Closed some other way, which is no answer.
            self.trust.question = None;
            let mut then = std::mem::take(&mut self.trust.then);
            then.retain(|then| !matches!(then, Then::SignIn { .. }) && self.waits_for_trust(then.thread()));
            self.trust.then = then;
        }
        if self.overlay.is_some() || self.route != Route::Chat || self.onboarding.is_open() {
            return false;
        }
        let Some(id) = self.waiting_here().filter(|id| self.trust.waiting.get(id) == Some(&false)) else {
            return false;
        };
        self.review_trust(id);
        true
    }

    /// Opens the question for a chat that waits. If it was answered for another chat meanwhile,
    /// this one goes on.
    fn review_trust(&mut self, id: usize) {
        match self.untrusted(id) {
            Some(folder) => self.open_question(folder, id),
            None => self.go_on_trusted(),
        }
    }

    fn open_question(&mut self, folder: Folder, id: usize) {
        self.trust.waiting.entry(id).and_modify(|shown| *shown = true);
        let agent = self
            .threads
            .iter()
            .find(|t| t.id == id)
            .and_then(|t| self.turn_provider(t))
            .map_or("An agent", crate::agent::provider_name)
            .to_owned();
        self.trust.question = Some(Question { folder, agent, opened: Instant::now() });
        self.overlay = Some(Overlay::TrustFolder);
        self.pending_focus = Some("trust-no");
    }

    /// The one way to say yes. It counts for the folder the question named, as it was then.
    fn trust_folder(&mut self) {
        let Some(question) = self.trust.question.as_ref().filter(|q| q.opened.elapsed() >= TOO_SOON) else { return };
        let folder = question.folder.clone();
        let same = Folder::read(&folder.path).as_ref() == Some(&folder);
        // A yes sends what waited, and files that come back have to be there first.
        let known = self.trust.known_with(&folder);
        if same && let Some(why) = self.unfinished_blocked(|dir| known.lets_git_into(dir)) {
            return self.notify(why);
        }
        self.trust.question = None;
        self.overlay = None;
        if !same {
            // Something else is there now: that is another question.
            self.trust.waiting.values_mut().for_each(|shown| *shown = false);
            self.notify("The folder changed. Look at it again before you trust it.");
            return;
        }
        self.trust.add(folder);
        self.persist_now();
        self.refresh_outside_changes();
        // First, so what waited goes out once the files are back.
        self.finish_restore();
        self.go_on_trusted();
    }

    fn do_not_trust(&mut self) {
        if self.trust.question.as_ref().is_some_and(|q| q.opened.elapsed() >= TOO_SOON) {
            self.overlay = None;
            self.ask_for_trust();
        }
    }

    /// Everything that waited for a folder that is trusted now goes on.
    fn go_on_trusted(&mut self) {
        for then in std::mem::take(&mut self.trust.then) {
            if !self.threads.iter().any(|t| t.id == then.thread() && !t.archived) {
                continue;
            }
            match then {
                Then::SignIn { thread, method } if self.untrusted(thread).is_none() => self.sign_in(thread, &method),
                Then::Copy { thread, repo }
                    if repo.as_deref().is_some_and(|repo| self.trust.covers(&self.copied_from(repo))) =>
                {
                    self.start_worktree_job(thread, repo);
                }
                Then::Restore { thread } if self.untrusted(thread).is_none() => self.restore_worktree(thread),
                then => self.trust.then.push(then),
            }
        }
        let ready: Vec<usize> = self.trust.waiting.keys().copied().filter(|id| self.untrusted(*id).is_none()).collect();
        for id in ready {
            self.trust.waiting.remove(&id);
            self.send_held(id);
            self.refresh_thread_status(id);
        }
    }

    /// Drops the message that waits for a yes. Its words stay in the chat.
    fn cancel_untrusted(&mut self, id: usize) {
        self.trust.waiting.remove(&id);
        self.trust.then.retain(|then| then.thread() != id);
        if let Some(t) = self.threads.iter_mut().find(|t| t.id == id) {
            t.held.clear();
            t.interrupt_workflow();
            t.notice("Not sent.", false);
        }
        self.cancel_delegate(id, "The folder isn’t trusted, so the subagent didn’t start.");
        self.refresh_thread_status(id);
    }

    /// What was saved. Molly before this question ran agents without it: where they ran, they may
    /// go on. Each of those folders is read once, off the UI thread.
    pub(crate) fn load_trust(&mut self, kept: Option<Kept>) {
        if let Some(kept) = kept {
            (self.trust.folders, self.trust.asks) = (kept.folders, true);
            return self.trust.tell_git();
        }
        self.trust.asks = false;
        self.trust.ran = self
            .threads
            .iter()
            .filter(|t| agent_ran(t))
            .filter_map(|t| self.answers_for(t, t.cwd.as_deref()))
            .collect();
        self.trust.tell_git();
        let ran = self.trust.ran.clone();
        self.spawn_job(move || {
            let folders: Vec<Folder> =
                ran.iter().filter_map(|path| Folder::read(path)).filter(|f| f.mark.is_some()).collect();
            Box::new(move |s: &mut Molly| {
                folders.into_iter().for_each(|folder| s.trust.add(folder));
                s.trust.ran.clear();
                s.trust.asks = true;
                s.trust.tell_git();
            })
        });
    }
}

/// A folder's name or path as plain text, without what Windows puts before the long form.
fn shown(path: &str) -> String {
    let path = match path.strip_prefix(r"\\?\UNC\") {
        Some(shared) => format!(r"\\{shared}"),
        None => path.strip_prefix(r"\\?\").unwrap_or(path).to_owned(),
    };
    crate::workspace_agent::visible_text(&path, " ")
}

/// The question. The answer that changes nothing has the keyboard when it opens.
pub fn ask(s: &Molly, k: &Kit, dark: bool) -> El {
    let mc = theme::colors(dark);
    let Some(q) = &s.trust.question else { return col() };
    let path = q.folder.path.to_string_lossy();
    let name = q.folder.path.file_name().map_or_else(|| path.to_string(), |n| n.to_string_lossy().into_owned());
    let line = |s: String| text(s).font(k.ty.ui).color(k.c.text_muted).wrap();
    let body = col()
        .w_full()
        .gap(8.0)
        .child(text(shown(&crate::agent::tilde(&path))).font(k.ty.ui).color(mc.text).wrap())
        .child(line(format!(
            "{} is about to work in this folder. Programs in the folder can then run on your computer.",
            q.agent
        )))
        .child(line("Trust it only if you know who made what’s in it. Nothing starts until you do.".into()));
    let footer = row()
        .gap(8.0)
        .child(dialogs::secondary_btn("trust-no", "Don’t trust", k, &mc, Molly::do_not_trust))
        .child(dialogs::primary_btn("trust-yes", "Trust folder", false, k, &mc, Molly::trust_folder));
    dialogs::question("dialog-trust-folder", format!("Do you trust “{}”?", shown(&name)), 440.0, k, &mc, body, footer)
}

/// The line behind the chat box while a message waits for a yes.
pub(crate) fn line(s: &Molly, k: &Kit, mc: &theme::MollyColors) -> Option<El> {
    let id = s.waiting_here()?;
    let says = "Waiting until you trust this folder";
    Some(
        row()
            .key("trust-line")
            .role("status")
            .w_full()
            .min_h(28.0)
            .pl(theme::GUTTER)
            .gap(theme::GUTTER)
            .center_y()
            .child(one_line(says).font(k.ty.ui).color(mc.text).min_w(0.0).grow(1.0))
            .child(
                dialogs::quiet_labeled("trust-cancel", "Cancel message", k, mc, move |s| s.cancel_untrusted(id))
                    .shrink_by(0.0),
            )
            .child(
                dialogs::quiet_labeled("trust-review", "Review folder", k, mc, move |s| s.review_trust(id))
                    .shrink_by(0.0),
            ),
    )
}

/// The question over a first message (`--scene trust-folder`, and `trust-waits` once it's closed;
/// fixture only).
pub fn scene(s: &mut Molly, open: bool) {
    let home = rune::dirs::home().unwrap_or_default();
    let path = home.join("code/website");
    s.projects =
        vec![crate::state::Project { id: 1, name: "website".into(), path: path.to_string_lossy().into_owned() }];
    s.active_project = Some(1);
    let mut t = Thread::new(1, "Fix the login redirect".into(), Some(1));
    t.provider = "claude".into();
    t.cwd = Some(path.to_string_lossy().into_owned());
    let words = "Send people back to the page they came from after they sign in.";
    t.push(Item::User { text: words.into(), attachments: Vec::new(), context: Vec::new(), checkpoint: None });
    t.held.push(Prompt::new(words, Vec::new()));
    t.status = crate::state::ThreadStatus::Waiting;
    s.threads = vec![t];
    s.active_thread = Some(1);
    s.route = Route::Chat;
    s.trust.waiting.insert(1, true);
    if open {
        let folder = Folder { path, mark: None, repo: None };
        s.trust.question = Some(Question { folder, agent: "Claude Code".into(), opened: Instant::now() });
        s.overlay = Some(Overlay::TrustFolder);
    }
}

#[cfg(test)]
mod everywhere_tests;

#[cfg(all(test, unix))]
mod tests;
