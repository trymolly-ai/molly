//! Whether each project's folder is there. One that was deleted leaves the sidebar by itself. One
//! whose drive is unplugged stays, with its chats, and works again once the drive is back. Looks
//! run off the UI thread and never overlap, and a drive that doesn't answer holds up only its own
//! projects.

pub(crate) mod scenes;

use std::cell::RefCell;
use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::ffi::OsString;
use std::io::ErrorKind;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::{Duration, Instant};

use crate::state::{Molly, Project, Route};
use crate::thread::{Item, NoticeAction, Prompt, Thread};

const WAKE: rune::WakeKey = rune::WakeKey::new(0x5c4e_d022);
/// How often folders are looked at while the window can be seen, in seconds. Coming back to it
/// and the terminal going quiet look at once.
const EVERY: f64 = 4.0;
/// The same while one is away, so it's back soon after its drive.
const AWAY_EVERY: f64 = 2.0;
/// How long one folder may take before its drive counts as not answering. One that was asleep
/// needs a few seconds to start.
const PATIENCE: Duration = Duration::from_secs(8);
/// How long a look may have waited for a folder before a send no longer waits for it too.
const SLOW: Duration = Duration::from_secs(1);
/// Ends the notice of a message that goes out by itself once the drive is back.
const WAITS: &str = "Your message waits until then.";

/// Why a folder that may well still exist can't be used.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Away {
    Unplugged,
    /// Its drive is connected, and doesn't answer.
    Silent,
    /// The system keeps Molly out.
    Refused,
}

impl Away {
    /// What is the matter, for the project's row.
    pub fn why(self) -> &'static str {
        match self {
            Away::Unplugged => "The drive with this project isn’t connected",
            Away::Silent => "The drive with this project isn’t answering",
            Away::Refused => "Molly isn’t allowed to open this project’s folder",
        }
    }

    /// What to do about it, wherever the folder is needed.
    pub fn ask(self) -> &'static str {
        match self {
            Away::Unplugged => "Connect the drive with this project to continue.",
            Away::Silent => "The drive with this project isn’t answering. Check its connection to continue.",
            Away::Refused if cfg!(target_os = "macos") => {
                "Allow Molly to open this project’s folder in System Settings to continue."
            }
            Away::Refused => "Allow Molly to open this project’s folder to continue.",
        }
    }
}

/// What a look at a folder came to.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Found {
    There,
    /// Deleted, or not a folder any more, on a drive that is there.
    Gone,
    Away(Away),
    /// Some other trouble, which says nothing about the folder.
    Unsure,
}

/// A folder that drives appear in.
struct Place {
    at: PathBuf,
    /// Nothing else is kept there, so whatever isn't a drive is what one left behind.
    only_drives: bool,
}

/// The drives connected now, and where others would be.
pub struct Drives {
    places: Vec<Place>,
    /// Where a drive belongs whether or not it is connected.
    listed: Vec<PathBuf>,
    mounted: Vec<PathBuf>,
}

impl Drives {
    /// Read from the system's own list, which never waits for a drive.
    pub fn here() -> Drives {
        let places: &[(&str, bool)] = if cfg!(target_os = "macos") {
            &[("/Volumes", true)]
        } else if cfg!(target_os = "linux") {
            &[("/media", true), ("/run/media", true), ("/mnt", false)]
        } else {
            &[]
        };
        Drives {
            places: places.iter().map(|(at, only_drives)| Place { at: at.into(), only_drives: *only_drives }).collect(),
            listed: system::listed(),
            mounted: system::mounted(),
        }
    }

    /// The connected drive `folder` is on, by its path alone. `None` on the startup disk.
    fn under(&self, folder: &Path) -> Option<PathBuf> {
        system::root(folder).or_else(|| deepest(&self.mounted, folder))
    }

    /// The drive `folder` belongs to, and whether it is connected. `None` on the startup disk.
    fn of(&self, folder: &Path) -> Option<(PathBuf, bool)> {
        if let Some(root) = system::root(folder) {
            let here = root.is_dir();
            return Some((root, here));
        }
        let depth = |at: &PathBuf| at.components().count();
        match (deepest(&self.mounted, folder), deepest(&self.listed, folder)) {
            (on, Some(at)) if on.as_ref().is_none_or(|on| depth(&at) > depth(on)) => return Some((at, false)),
            (Some(on), _) => return Some((on, true)),
            _ => {}
        }
        self.places.iter().find_map(|place| {
            let name = folder.strip_prefix(&place.at).ok()?.components().next()?;
            // Where people also keep folders of their own, one with something in it is theirs.
            let own = || {
                folder
                    .ancestors()
                    .take_while(|at| *at != place.at)
                    .find(|at| at.is_dir())
                    .is_some_and(|at| at == folder || !is_empty(at))
            };
            (place.only_drives || !own()).then(|| (place.at.join(name), on_another_drive(folder, &place.at)))
        })
    }
}

fn deepest(of: &[PathBuf], folder: &Path) -> Option<PathBuf> {
    // The startup disk is mounted at the root, which everything is under.
    of.iter()
        .filter(|at| at.parent().is_some() && folder.starts_with(at))
        .max_by_key(|at| at.components().count())
        .cloned()
}

/// Whether something is mounted between `place` and `folder`. The system's list can spell a drive's
/// name another way than a project's path does: in other capitals, or its accents apart.
fn on_another_drive(folder: &Path, place: &Path) -> bool {
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        let drive = |at: &Path| std::fs::metadata(at).ok().map(|m| m.dev());
        let on = folder.ancestors().take_while(|at| *at != place).find_map(drive);
        on.is_some() && on != drive(place)
    }
    #[cfg(not(unix))]
    {
        let _ = (folder, place);
        false
    }
}

fn is_empty(folder: &Path) -> bool {
    std::fs::read_dir(folder).is_ok_and(|mut entries| entries.next().is_none())
}

/// Looks for a folder. `was_on` is the drive it was last seen on, for one that isn't where drives
/// usually are. Can wait for as long as a drive takes to answer.
pub fn find(folder: &Path, was_on: Option<&Path>, drives: impl Fn() -> Drives) -> Found {
    match std::fs::metadata(folder) {
        // A drive can leave the empty folder it appeared in behind.
        Ok(m) if m.is_dir() => {
            let left_behind = matches!(drives().of(&resolved(folder)), Some((_, false))) && is_empty(folder);
            if left_behind { Found::Away(Away::Unplugged) } else { Found::There }
        }
        Ok(_) => Found::Gone,
        Err(e) if matches!(e.kind(), ErrorKind::NotFound | ErrorKind::NotADirectory) => {
            let connected = || {
                let drives = drives();
                match drives.of(&resolved(folder)) {
                    Some((_, here)) => here,
                    None => was_on.is_none_or(|on| drives.mounted.iter().any(|at| at == on)),
                }
            };
            // Its drive has to be there before and after another look at the folder. One plugged in
            // or out in the middle of this is never taken for a deleted folder.
            if !connected() {
                return Found::Away(Away::Unplugged);
            }
            if folder.is_dir() {
                return Found::There;
            }
            if connected() { Found::Gone } else { Found::Away(Away::Unplugged) }
        }
        Err(e) if e.kind() == ErrorKind::PermissionDenied => Found::Away(Away::Refused),
        Err(_) if was_on.is_some() || drives().of(folder).is_some() || drives().of(&resolved(folder)).is_some() => {
            Found::Away(Away::Silent)
        }
        Err(_) => Found::Unsure,
    }
}

/// What to say when `dir` can't be worked in, for a job about to run something there.
pub(crate) fn missing(dir: &str) -> Option<&'static str> {
    match find(Path::new(dir), None, Drives::here) {
        Found::There => None,
        Found::Away(away) => Some(away.ask()),
        Found::Gone | Found::Unsure => Some("The project folder is missing."),
    }
}

/// Whether the chat keeps a message that goes out once its folder is back.
pub(crate) fn keeps_message(t: &Thread) -> bool {
    !t.held.is_empty() && t.items.iter().any(waits)
}

fn waits(item: &Item) -> bool {
    matches!(item, Item::Notice { text, action: Some(NoticeAction::FolderMissing | NoticeAction::WorktreeFailed), .. } if text.ends_with(WAITS))
}

/// A project's tooltip: its folder, and what is the matter with it.
pub(crate) fn help(s: &Molly, project: &Project) -> String {
    match s.project_away(project.id) {
        Some(away) => format!("{}\n{}", project.path, away.why()),
        None => project.path.clone(),
    }
}

/// Why a folder that isn't there can't be opened as a project.
pub(crate) fn cannot_open(folder: &Path) -> &'static str {
    match find(folder, None, Drives::here) {
        Found::Away(Away::Refused) => "Molly isn’t allowed to open that folder.",
        Found::Away(_) => "Connect the drive with that folder to open it.",
        _ => "That folder no longer exists.",
    }
}

/// `folder` with every link on the way followed, however far it leads. What isn't there stays as
/// it is written.
fn resolved(folder: &Path) -> PathBuf {
    let parts =
        |path: &Path| path.components().rev().map(|part| part.as_os_str().to_owned()).collect::<Vec<OsString>>();
    let (mut at, mut left, mut links) = (PathBuf::new(), parts(folder), 0);
    while let Some(part) = left.pop() {
        if part == ".." {
            at.pop();
            continue;
        }
        let next = at.join(&part);
        match std::fs::read_link(&next) {
            // One that starts at the root starts over: joining it lets go of what came before.
            Ok(to) if links < 40 => {
                links += 1;
                left.extend(parts(&to));
            }
            _ => at = next,
        }
    }
    at
}

#[cfg(unix)]
mod system {
    use std::path::{Path, PathBuf};

    pub fn root(_: &Path) -> Option<PathBuf> {
        None
    }

    #[cfg(target_os = "macos")]
    pub fn mounted() -> Vec<PathBuf> {
        use std::os::unix::ffi::OsStrExt;
        // SAFETY: with no buffer it only counts.
        let count = unsafe { libc::getfsstat(std::ptr::null_mut(), 0, libc::MNT_NOWAIT) };
        // A few to spare, for one that arrives in between.
        let mut list: Vec<libc::statfs> = Vec::with_capacity(count.max(0) as usize + 8);
        let bytes = list.capacity() * std::mem::size_of::<libc::statfs>();
        // SAFETY: it writes at most `bytes`, and says how many it filled in.
        let count = unsafe { libc::getfsstat(list.as_mut_ptr(), bytes as libc::c_int, libc::MNT_NOWAIT) };
        // SAFETY: those are filled in, and there is room for no more than the capacity.
        unsafe { list.set_len((count.max(0) as usize).min(list.capacity())) };
        list.iter()
            .map(|m| {
                // SAFETY: the system ends the name with a zero within its field.
                let name = unsafe { std::ffi::CStr::from_ptr(m.f_mntonname.as_ptr()) };
                PathBuf::from(std::ffi::OsStr::from_bytes(name.to_bytes()))
            })
            .collect()
    }

    #[cfg(not(target_os = "macos"))]
    pub fn mounted() -> Vec<PathBuf> {
        let list = std::fs::read_to_string("/proc/self/mountinfo").unwrap_or_default();
        super::mount_points(&list)
    }

    #[cfg(target_os = "macos")]
    pub fn listed() -> Vec<PathBuf> {
        Vec::new()
    }

    #[cfg(not(target_os = "macos"))]
    pub fn listed() -> Vec<PathBuf> {
        super::fstab_points(&std::fs::read_to_string("/etc/fstab").unwrap_or_default())
    }
}

#[cfg(windows)]
mod system {
    use std::path::{Component, Path, PathBuf, Prefix};

    /// `D:\` or `\\server\share\`. The drive Windows is on is always there.
    pub fn root(folder: &Path) -> Option<PathBuf> {
        let Some(Component::Prefix(prefix)) = folder.components().next() else { return None };
        if let Prefix::Disk(letter) | Prefix::VerbatimDisk(letter) = prefix.kind() {
            let system = std::env::var("SystemDrive").unwrap_or_else(|_| "C:".into());
            if system.as_bytes().first().is_some_and(|s| s.eq_ignore_ascii_case(&letter)) {
                return None;
            }
        }
        let mut root = PathBuf::from(prefix.as_os_str());
        root.push("\\");
        Some(root)
    }

    pub fn mounted() -> Vec<PathBuf> {
        Vec::new()
    }

    pub fn listed() -> Vec<PathBuf> {
        Vec::new()
    }
}

/// Where Linux says drives are now. An automounter stands at its place whether or not the drive
/// behind it is connected.
#[cfg(any(test, not(any(target_os = "macos", windows))))]
fn mount_points(mountinfo: &str) -> Vec<PathBuf> {
    mountinfo
        .lines()
        .filter_map(|line| {
            let (mount, kind) = line.split_once(" - ")?;
            (kind.split(' ').next()? != "autofs").then(|| unescaped(mount.split(' ').nth(4)?)).flatten()
        })
        .collect()
}

/// Where Linux is told to put drives, connected or not.
#[cfg(any(test, not(any(target_os = "macos", windows))))]
fn fstab_points(fstab: &str) -> Vec<PathBuf> {
    fstab
        .lines()
        .filter(|line| !line.trim_start().starts_with('#'))
        .filter_map(|line| unescaped(line.split_whitespace().nth(1)?))
        .filter(|at| at.has_root())
        .collect()
}

/// A path as both lists write one: a space is `\040`.
#[cfg(any(test, not(any(target_os = "macos", windows))))]
fn unescaped(path: &str) -> Option<PathBuf> {
    let (mut out, mut rest) = (Vec::new(), path.as_bytes());
    while let Some((&byte, after)) = rest.split_first() {
        let code = after
            .get(..3)
            .filter(|_| byte == b'\\')
            .and_then(|code| u8::from_str_radix(std::str::from_utf8(code).ok()?, 8).ok());
        out.push(code.unwrap_or(byte));
        rest = if code.is_some() { &after[3..] } else { after };
    }
    String::from_utf8(out).ok().map(PathBuf::from)
}

/// One project to look for.
struct Ask {
    id: usize,
    path: String,
    was_on: Option<PathBuf>,
}

struct Seen {
    id: usize,
    path: String,
    found: Found,
    /// The branch its folder is on, for the chats under it in the sidebar.
    branch: Option<String>,
    drive: Option<PathBuf>,
}

impl Ask {
    fn look(&self, drives: impl Fn() -> Drives) -> Seen {
        let found = find(Path::new(&self.path), self.was_on.as_deref(), &drives);
        let there = found == Found::There;
        Seen {
            id: self.id,
            path: self.path.clone(),
            found,
            branch: there.then(|| crate::workspace_agent::branch_of(&self.path)).flatten(),
            drive: there.then(|| drives().under(Path::new(&self.path))).flatten(),
        }
    }
}

/// What a look has found so far, shared with its thread.
#[derive(Default)]
struct Desk {
    seen: Vec<Seen>,
    /// The one it is at, and since when.
    at: Option<(usize, Instant)>,
    /// Another look took over the rest.
    relieved: bool,
    done: bool,
}

struct Look {
    asks: Arc<Vec<Ask>>,
    desk: Arc<Mutex<Desk>>,
}

impl Look {
    fn desk(&self) -> MutexGuard<'_, Desk> {
        self.desk.lock().unwrap_or_else(|e| e.into_inner())
    }

    fn run(&self, drives: impl Fn() -> Drives) {
        for (i, ask) in self.asks.iter().enumerate() {
            {
                let mut desk = self.desk();
                if desk.relieved {
                    break;
                }
                desk.at = Some((i, Instant::now()));
            }
            let seen = ask.look(&drives);
            self.desk().seen.push(seen);
        }
        self.desk().done = true;
    }

    /// The one it is at, when that has taken longer than a drive that works would.
    fn stuck_at(&self, patience: Duration) -> Option<&Ask> {
        let at = {
            let desk = self.desk();
            desk.at.filter(|(_, since)| !desk.done && since.elapsed() > patience)?.0
        };
        self.asks.get(at)
    }

    /// It is stuck at `path`, or at another folder on the same drive.
    fn holds_up(&self, path: &str, drives: &Drives, patience: Duration) -> bool {
        self.stuck_at(patience).is_some_and(|ask| {
            let on = |path: &str| drives.under(Path::new(path));
            ask.path == path || on(path).is_some_and(|drive| on(&ask.path) == Some(drive))
        })
    }
}

/// The folders that were there when they were last asked about. The chat asks many times a letter,
/// and a slow drive takes its time over each answer. One that isn't there is asked for every time,
/// so a folder that was only just made is never missed.
#[derive(Default)]
struct Known {
    /// Folders are looked at again and again, so an answer is never old. Without that, nothing is
    /// kept.
    kept: bool,
    folders: HashMap<String, Use>,
    /// Those a look found gone.
    gone: Arc<Mutex<Vec<String>>>,
}

struct Use {
    /// Asked about since the last look.
    asked: bool,
    /// Held by a look that still waits for its drive.
    looking: Arc<()>,
}

impl Known {
    fn there(&mut self, dir: &str) -> bool {
        if let Some(known) = self.folders.get_mut(dir) {
            known.asked = true;
            return true;
        }
        let there = Path::new(dir).is_dir();
        if there && self.kept {
            self.folders.insert(dir.to_owned(), Use { asked: true, looking: Arc::default() });
        }
        there
    }

    /// The folders that looks have found gone.
    fn land(&mut self) -> Vec<String> {
        let mut gone = std::mem::take(&mut *self.gone.lock().unwrap_or_else(|e| e.into_inner()));
        gone.retain(|dir| self.folders.remove(dir).is_some());
        gone
    }

    /// The folders in use, each to be looked at by itself: a drive that doesn't answer holds up
    /// only its own.
    fn look(&mut self) -> Vec<impl FnOnce() -> bool + Send + 'static> {
        self.kept = true;
        self.folders.retain(|_, known| std::mem::take(&mut known.asked));
        let free = self.folders.iter().filter(|(_, known)| Arc::strong_count(&known.looking) == 1);
        free.map(|(dir, known)| {
            let (dir, gone, looking) = (dir.clone(), self.gone.clone(), known.looking.clone());
            move || {
                let left = !Path::new(&dir).is_dir();
                if left {
                    gone.lock().unwrap_or_else(|e| e.into_inner()).push(dir);
                }
                drop(looking);
                left
            }
        })
        .collect()
    }

    fn forget(&mut self) {
        (self.kept, self.folders) = Default::default();
    }
}

#[derive(Default)]
pub struct ProjectFolders {
    known: RefCell<Known>,
    away: HashMap<usize, Away>,
    /// Removed projects that left because their folder was gone. They come back with it. One
    /// taken away by hand isn't in here.
    pub(crate) left: BTreeSet<usize>,
    /// The drive each folder was last seen on. Saved, for one that isn't where drives usually are.
    pub(crate) drives: BTreeMap<String, PathBuf>,
    /// When folders were last looked at (frame clock). `None` looks at once.
    last: Option<f64>,
    looking: Option<Look>,
    /// Looks still waiting for a drive to answer.
    stuck: Vec<Look>,
}

impl ProjectFolders {
    /// As a saved workspace opens. A drive that isn't connected is known from the system's list
    /// alone, so nothing waits for it or takes its projects for missing meanwhile.
    pub(crate) fn opened(left: BTreeSet<usize>, mut was_on: BTreeMap<String, PathBuf>, projects: &[Project]) -> Self {
        was_on.retain(|path, _| projects.iter().any(|p| p.path == *path));
        let drives = Drives::here();
        let unplugged = |p: &&Project| {
            let folder = Path::new(&p.path);
            let expected = deepest(&drives.listed, folder).is_some()
                || drives.places.iter().any(|place| place.only_drives && folder.starts_with(&place.at));
            // What is connected isn't touched here.
            expected && drives.under(folder).is_none() && matches!(drives.of(&resolved(folder)), Some((_, false)))
        };
        let away = projects.iter().filter(unplugged).map(|p| (p.id, Away::Unplugged)).collect();
        ProjectFolders { left, away, drives: was_on, ..Default::default() }
    }

    /// Whether `dir` can be worked in. For a project on a drive the last look says: asking the
    /// drive here could hold the window up.
    pub(crate) fn there(&self, dir: &str) -> bool {
        self.drives.contains_key(dir) || self.known.borrow_mut().there(dir)
    }

    /// Looks again on the next poll.
    pub(crate) fn look_soon(&mut self) {
        self.last = None;
    }

    /// The project was opened from its folder just now, or taken away by hand.
    pub(crate) fn forget(&mut self, id: usize) {
        self.left.remove(&id);
        self.away.remove(&id);
    }
}

impl Molly {
    /// Why a project's folder can't be used now, when it only is away.
    pub fn project_away(&self, id: usize) -> Option<Away> {
        self.project_folders.away.get(&id).copied()
    }

    /// The same for the folder chat `id` works in, or a new chat would.
    pub fn chat_away(&self, id: Option<usize>) -> Option<Away> {
        if self.project_folders.away.is_empty() {
            return None;
        }
        self.project_away(self.chat_place(id)?.0?)
    }

    /// The same for the folder the workspace tools show.
    pub fn tools_away(&self) -> Option<Away> {
        let worktree = self.current_thread().filter(|t| t.in_worktree()).and_then(|t| t.project);
        self.project_away(worktree.or(self.active_project)?)
    }

    /// The project whose folder chat `id` needs, and that folder. A chat moved somewhere else
    /// needs only that place; a worktree keeps its history in the project's own folder.
    fn chat_place(&self, id: Option<usize>) -> Option<(Option<usize>, String)> {
        let of = |pid: usize| self.projects.iter().find(|p| p.id == pid).map(|p| (Some(p.id), p.path.clone()));
        let Some(t) = id.and_then(|id| self.threads.iter().find(|t| t.id == id)) else {
            return of(self.active_project?);
        };
        if t.host.is_some() {
            return None;
        }
        match t.cwd.as_deref().filter(|_| !t.in_worktree()) {
            Some(cwd) => {
                let project = self.projects.iter().find(|p| Path::new(cwd).starts_with(&p.path));
                Some((project.map(|p| p.id), cwd.to_owned()))
            }
            None => of(t.project?),
        }
    }

    /// What to do before chat `id` (a new one with `None`) can go on, while its folder is away.
    /// Notices a drive that was unplugged since the last look.
    pub(crate) fn waits_for_drive(&mut self, id: Option<usize>) -> Option<&'static str> {
        self.waits_for_one_of(id, Drives::here)
    }

    fn waits_for_one_of(&mut self, id: Option<usize>, drives: impl Fn() -> Drives) -> Option<&'static str> {
        if let Some(away) = self.chat_away(id) {
            return Some(away.ask());
        }
        let (project, folder) = self.chat_place(id)?;
        let folders = &self.project_folders;
        if folders.looking.iter().any(|look| look.holds_up(&folder, &drives(), SLOW)) {
            return Some(Away::Silent.ask());
        }
        let found = find(Path::new(&folder), folders.drives.get(&folder).map(PathBuf::as_path), &drives);
        // `there` answers for what is on a drive, and this one was deleted.
        if found == Found::Gone {
            self.project_folders.drives.remove(&folder);
            self.project_folders.known.get_mut().folders.remove(&folder);
        }
        let Found::Away(away) = found else { return None };
        if let Some(id) = project {
            self.project_folders.away.insert(id, away);
            self.project_folders.look_soon();
        }
        Some(away.ask())
    }

    /// Keeps a message that something other than the chat box sends while its folder is away, and
    /// says so in the chat. Gives it back when it can go.
    pub(crate) fn hold_for_drive(&mut self, id: usize, prompt: Prompt) -> Option<Prompt> {
        // Nothing looks for a folder outside every project, so the chat asks for another instead.
        if self.chat_place(Some(id)).is_none_or(|(project, _)| project.is_none()) {
            return Some(prompt);
        }
        let Some(ask) = self.waits_for_drive(Some(id)) else { return Some(prompt) };
        self.cancel_delegate(id, "The subagent’s folder isn’t available.");
        if let Some(t) = self.threads.iter_mut().find(|t| t.id == id) {
            let action = if t.in_worktree() { NoticeAction::WorktreeFailed } else { NoticeAction::FolderMissing };
            t.push(Item::Notice { text: format!("{ask} {WAITS}"), error: true, action: Some(action) });
            t.held.push(prompt);
        }
        self.refresh_thread_status(id);
        None
    }

    /// Run on every poll. Nothing is scheduled while the window can't be seen: it looks as it
    /// comes back instead. True when a look changed something.
    pub fn poll_project_folders(&mut self, now: f64, tx: &mut rune::Tx) -> bool {
        if cfg!(test) || rune::is_headless() {
            return false;
        }
        let changed = self.land_looks(PATIENCE) | self.land_known();
        let nothing = self.projects.is_empty() && self.project_folders.left.is_empty();
        if nothing || !tx.window_visible() {
            self.project_folders.last = None;
            // Nothing looks meanwhile, so whoever asks gets the disk's own answer.
            self.project_folders.known.get_mut().forget();
            tx.cancel_wake(WAKE);
            return changed;
        }
        let every = if self.project_folders.away.is_empty() { EVERY } else { AWAY_EVERY };
        let due = self.project_folders.last.is_none_or(|last| now - last >= every);
        if due && self.project_folders.looking.is_none() {
            self.project_folders.last = Some(now);
            self.start_look();
            self.look_at_known();
        }
        // One on its way is asked now and then whether it is stuck.
        let looking = self.project_folders.looking.is_some();
        let wait = if looking { 1.0 } else { self.project_folders.last.map_or(every, |last| every - (now - last)) };
        tx.wake_after_key(WAKE, Duration::from_secs_f64(wait.max(0.1)));
        changed
    }

    fn start_look(&mut self) {
        let (asks, _) = self.folders_to_look_for(&Drives::here());
        if asks.is_empty() {
            return;
        }
        let look = Look { asks: Arc::new(asks), desk: Arc::default() };
        let theirs = Look { asks: look.asks.clone(), desk: look.desk.clone() };
        let (_, waker) = self.jobs.sender();
        let started = std::thread::Builder::new().name("molly-folders".into()).spawn(move || {
            theirs.run(Drives::here);
            if let Some(wake) = waker {
                wake();
            }
        });
        if started.is_ok() {
            self.project_folders.looking = Some(look);
        }
    }

    fn land_known(&mut self) -> bool {
        let gone = self.project_folders.known.get_mut().land();
        for dir in &gone {
            // A terminal that was tried there meanwhile starts by itself once the folder is back.
            self.term_error.take_if(|(at, _)| at == dir);
            if !self.shells.iter().any(|shell| shell.cwd == *dir) {
                self.term_started.remove(dir);
            }
        }
        !gone.is_empty()
    }

    fn look_at_known(&mut self) {
        let (_, waker) = self.jobs.sender();
        for look in self.project_folders.known.get_mut().look() {
            let waker = waker.clone();
            let started = std::thread::Builder::new().name("molly-folder".into()).spawn(move || {
                if look()
                    && let Some(wake) = waker
                {
                    wake();
                }
            });
            if started.is_err() {
                self.project_folders.known.get_mut().forget();
                return;
            }
        }
    }

    /// The projects to look for, and those on a drive another look still waits for.
    fn folders_to_look_for(&self, drives: &Drives) -> (Vec<Ask>, Vec<usize>) {
        let folders = &self.project_folders;
        let back = self.removed_projects.iter().filter(|p| folders.left.contains(&p.id));
        let (mut asks, mut waiting) = (Vec::new(), Vec::new());
        for p in self.projects.iter().chain(back) {
            if folders.stuck.iter().any(|look| look.holds_up(&p.path, drives, Duration::ZERO)) {
                // Anywhere else it may be the system asking the person whether Molly may look.
                if drives.under(Path::new(&p.path)).is_some() {
                    waiting.push(p.id);
                }
            } else {
                asks.push(Ask { id: p.id, path: p.path.clone(), was_on: folders.drives.get(&p.path).cloned() });
            }
        }
        (asks, waiting)
    }

    /// Takes in what looks have found. One stuck on a drive is left to wait there, and the next
    /// goes on without it.
    fn land_looks(&mut self, patience: Duration) -> bool {
        let folders = &mut self.project_folders;
        let mut seen = Vec::new();
        folders.stuck.retain(|look| {
            let mut desk = look.desk();
            seen.append(&mut desk.seen);
            !desk.done
        });
        let mut waiting = Vec::new();
        if let Some(look) = folders.looking.take() {
            let stuck = look.stuck_at(patience).is_some();
            let mut desk = look.desk();
            seen.append(&mut desk.seen);
            desk.relieved = stuck;
            let done = desk.done;
            drop(desk);
            if stuck && !done {
                folders.stuck.push(look);
                folders.look_soon();
                waiting = self.folders_to_look_for(&Drives::here()).1;
            } else if !done {
                folders.looking = Some(look);
            }
        }
        let mut changed = false;
        for id in waiting {
            changed |= self.folder_is_away(id, Away::Silent);
        }
        for seen in seen {
            changed |= self.folder_seen(seen);
        }
        changed
    }

    fn folder_seen(&mut self, seen: Seen) -> bool {
        let Seen { id, path, found, branch, drive } = seen;
        if !self.projects.iter().any(|p| p.id == id && p.path == path) {
            return found == Found::There && self.project_returns(id, &path);
        }
        match found {
            Found::There => {
                match drive {
                    Some(drive) => {
                        self.project_folders.drives.insert(path, drive);
                    }
                    None => {
                        self.project_folders.drives.remove(&path);
                    }
                }
                let same = self.project_branches.get(&id) == branch.as_ref();
                match branch {
                    Some(branch) => {
                        self.project_branches.insert(id, branch);
                    }
                    None => {
                        self.project_branches.remove(&id);
                    }
                }
                let back = self.project_folders.away.remove(&id).is_some();
                if back {
                    self.folder_is_back(id);
                }
                self.send_waiting(id, back) || back || !same
            }
            Found::Gone => {
                self.project_leaves(id);
                true
            }
            Found::Away(away) => self.folder_is_away(id, away),
            Found::Unsure => false,
        }
    }

    fn folder_is_away(&mut self, id: usize, away: Away) -> bool {
        if !self.projects.iter().any(|p| p.id == id) {
            return false;
        }
        let was = self.project_folders.away.insert(id, away);
        if was.is_none() && self.active_project == Some(id) {
            self.say(away.why());
        }
        was != Some(away)
    }

    /// Everything about the project is as it was, but for what was looked for in vain meanwhile.
    fn folder_is_back(&mut self, id: usize) {
        let Some((name, path)) = self.projects.iter().find(|p| p.id == id).map(|p| (p.name.clone(), p.path.clone()))
        else {
            return;
        };
        if self.project_icons.get(&id).is_none_or(Option::is_none) {
            self.project_icon_asked.remove(&id);
        }
        self.term_error.take_if(|(dir, _)| *dir == path);
        if !self.shells.iter().any(|shell| shell.cwd == path) {
            self.term_started.remove(&path);
        }
        if self.active_project == Some(id) {
            self.say(format!("{name} can be used again"));
            self.refresh_outside_changes();
            if self.route == Route::PullRequests {
                self.refresh_pull_requests();
            }
        }
    }

    /// The messages that waited for this project's folder go out. The drive may have come back
    /// while Molly was closed: then nothing was away (`back`), and they still wait.
    fn send_waiting(&mut self, id: usize, back: bool) -> bool {
        let ready = |t: &Thread| {
            back || !t.held.is_empty()
                && self.draft_protection(Some(t.id)).is_none()
                && self.turn_provider(t).and_then(|provider| self.provider_bin(provider)).is_some()
        };
        let waiting: Vec<usize> = self
            .threads
            .iter()
            .filter(|t| !t.archived && t.delegated_from.is_none() && ready(t) && t.items.iter().any(waits))
            .filter(|t| self.chat_place(Some(t.id)).is_some_and(|(project, _)| project == Some(id)))
            .map(|t| t.id)
            .collect();
        for &id in &waiting {
            let Some(t) = self.threads.iter_mut().find(|t| t.id == id) else { continue };
            for item in t.items.iter_mut().filter(|item| waits(item)) {
                *item =
                    Item::Notice { text: "The project’s folder is there again.".into(), error: false, action: None };
            }
            t.touch();
            self.send_held(id);
            self.refresh_thread_status(id);
        }
        !waiting.is_empty()
    }

    /// The folder was deleted outside Molly.
    fn project_leaves(&mut self, id: usize) {
        let Some(i) = self.projects.iter().position(|p| p.id == id) else { return };
        let project = self.projects.remove(i);
        self.project_icon_asked.remove(&id);
        self.project_icons.remove(&id);
        self.project_icon_images.remove(&id);
        self.project_folders.away.remove(&id);
        self.project_folders.drives.remove(&project.path);
        if self.active_project == Some(id) {
            self.select_project(None);
        }
        if self.renaming_project == Some(id) {
            self.renaming_project = None;
        }
        self.project_folders.left.insert(id);
        self.removed_projects.push(project);
    }

    /// The folder of a project that left by itself is there again.
    fn project_returns(&mut self, id: usize, path: &str) -> bool {
        if !self.project_folders.left.remove(&id) {
            return false;
        }
        let Some(at) = self.removed_projects.iter().position(|p| p.id == id && p.path == path) else { return false };
        let project = self.removed_projects.remove(at);
        self.projects.push(project);
        true
    }

    /// One whole look, as if the drives were these.
    #[cfg(test)]
    pub(crate) fn look_at_projects(&mut self, drives: impl Fn() -> Drives) {
        let (asks, _) = self.folders_to_look_for(&drives());
        let look = Look { asks: Arc::new(asks), desk: Arc::default() };
        look.run(drives);
        self.project_folders.looking = Some(look);
        self.land_looks(PATIENCE);
    }
}

#[cfg(test)]
mod tests;
