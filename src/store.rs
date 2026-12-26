//! Local persistence: one `workspace.json` (settings, projects, thread list, tasks, window
//! prefs) plus one `threads/<id>.json` per timeline, under
//! `~/Library/Application Support/com.chloevpin.molly`.
//!
//! Each UI snapshot is one message. The writer merges the snapshots that wait for it, serializes
//! transcripts and publishes them with their workspace in a recoverable batch.
//! What changes in between waits in `latest.json` ([`latest`]), so it outlives Molly too.

mod commit;
mod latest;
mod legacy;
mod salvage;
use commit::Batch;
use latest::Latest;

use std::borrow::Cow;
use std::collections::{BTreeMap, HashMap, HashSet};
use std::io::{self, ErrorKind};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::mpsc::{self, Receiver, RecvTimeoutError, Sender};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use serde::{Deserialize, Serialize};

use crate::state::{ChatSort, EnvMode, InteractionMode, Molly, Permission, Project, RailTab, SettingsState};
use crate::thread::{Item, Thread, ThreadStatus};

pub const APP_ID: &str = "com.chloevpin.molly";
const WORKSPACE_FILE: &str = "workspace.json";
const WORKSPACE_BACKUP: &str = "workspace.json.bak";
const VERSION: u32 = 1;
/// Everything is saved at most this often.
const SYNC_EVERY: Duration = Duration::from_millis(500);
/// How often a chat's history may be saved sooner than that.
const LARGE_EVERY: Duration = Duration::from_millis(150);
/// The UI thread looks for what changed at most this often, and less often where a look is slow.
const LOOK_EVERY: Duration = Duration::from_millis(50);
/// How many times longer than a look took to leave before the next one.
const LOOK_REST: u32 = 100;
/// How long to wait for a Molly that is quitting to let go of its files.
const CLAIM_WAIT: Duration = Duration::from_secs(3);
/// How long quitting waits for a slow disk.
const QUIT_WAIT: Duration = Duration::from_secs(20);

/// Window and composer choices that outlive a session.
#[derive(Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct UiPrefs {
    pub sidebar_open: bool,
    pub sidebar_width: f32,
    pub split: Option<crate::panes::Node>,
    pub rail_open: bool,
    pub rail_width: f32,
    pub model_menu_height: Option<f32>,
    pub rail_tab: RailTab,
    /// The page or file open beside the chat ([`Molly::beside`]).
    #[serde(default)]
    pub beside: Option<String>,
    pub chat_sort: ChatSort,
    pub chat_pinned_only: bool,
    /// Projects whose chats are folded away in the sidebar.
    #[serde(default)]
    pub collapsed_projects: Vec<usize>,
    pub env_mode: EnvMode,
    pub mode: InteractionMode,
    pub permission: Permission,
    pub selected_model: Option<String>,
    pub selected_model_provider: Option<String>,
    /// The model that names chats (Regenerate title); `None` uses each chat's own model.
    #[serde(default)]
    pub title_model: Option<String>,
    pub title_model_provider: Option<String>,
    pub effort: String,
    pub fast: bool,
    pub thinking: bool,
    pub ultracode: bool,
    /// One limit for every Claude model, as Molly kept it before (`Molly::apply_workspace`).
    #[serde(default, skip_serializing)]
    pub auto_compact: Option<u64>,
    pub disabled_providers: Vec<String>,
    /// Model lists the agents reported last time, so pickers (and saved choices) survive a
    /// restart before any agent has started again.
    #[serde(default)]
    pub agent_models: Vec<crate::agent::models::ModelOption>,
    /// What each agent accepts after `/` in the neutral probe folder.
    #[serde(default, rename = "neutral_agent_commands")]
    pub agent_commands: BTreeMap<String, Vec<crate::thread::SlashCommand>>,
    /// Where agents may start. Molly before that question saved nothing here.
    #[serde(default, deserialize_with = "crate::trust::kept", skip_serializing_if = "Option::is_none")]
    pub trusted: Option<crate::trust::Kept>,
    #[serde(default)]
    pub project_commands: BTreeMap<String, std::collections::HashMap<String, Vec<crate::thread::SlashCommand>>>,
}

impl Default for UiPrefs {
    fn default() -> Self {
        UiPrefs {
            sidebar_open: true,
            sidebar_width: 240.0,
            split: None,
            rail_open: false,
            rail_width: 520.0,
            model_menu_height: None,
            rail_tab: RailTab::Changes,
            beside: None,
            chat_sort: ChatSort::RecentlyActive,
            chat_pinned_only: false,
            collapsed_projects: Vec::new(),
            env_mode: EnvMode::Local,
            mode: InteractionMode::Chat,
            permission: Permission::Supervised,
            selected_model: None,
            selected_model_provider: None,
            title_model: None,
            title_model_provider: None,
            effort: "high".to_owned(),
            fast: false,
            thinking: true,
            ultracode: false,
            auto_compact: None,
            disabled_providers: Vec::new(),
            agent_models: Vec::new(),
            agent_commands: Default::default(),
            trusted: None,
            project_commands: Default::default(),
        }
    }
}

#[derive(Serialize)]
struct WorkspaceOut<'a> {
    legacy_import: &'a Option<String>,
    version: u32,
    form_edits: BTreeMap<usize, crate::agent::forms::SavedForms>,
    settings: &'a SettingsState,
    profile_name: &'a str,
    projects: &'a [Project],
    removed_projects: &'a [Project],
    #[serde(skip_serializing_if = "std::collections::BTreeSet::is_empty")]
    left_projects: &'a std::collections::BTreeSet<usize>,
    #[serde(skip_serializing_if = "BTreeMap::is_empty")]
    project_drives: &'a BTreeMap<String, PathBuf>,
    active_project: Option<usize>,
    next_project_id: usize,
    threads: &'a [Thread],
    #[serde(skip_serializing_if = "BTreeMap::is_empty")]
    pending_delivery: BTreeMap<usize, Vec<&'a crate::thread::Prompt>>,
    active_thread: Option<usize>,
    next_thread_id: usize,
    tasks: &'a [serde_json::Value],
    next_task_id: usize,
    mcp_servers: &'a [crate::mcp::McpServer],
    host_id: &'a crate::hosts::HostId,
    hosts: &'a [crate::hosts::PairedHost],
    ui: UiPrefs,
    drafts: Vec<crate::drafts::Draft>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    shelves: Vec<&'a crate::drafts::Shelf>,
    #[serde(skip_serializing_if = "crate::board::model::Board::is_blank")]
    new_board: &'a crate::board::model::Board,
    window_drafts: BTreeMap<usize, &'a str>,
    #[serde(skip_serializing_if = "BTreeMap::is_empty")]
    design_wishes: BTreeMap<&'a str, &'a str>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    unfinished: Vec<crate::board::unfinished::Unfinished>,
    #[serde(skip_serializing_if = "crate::half_written::HalfWritten::is_empty")]
    half_written: crate::half_written::HalfWritten,
    #[serde(skip_serializing_if = "Option::is_none")]
    restoring: Option<&'a crate::checkpoints::cut_off::Underway>,
    #[serde(skip_serializing_if = "<[_]>::is_empty")]
    restoring_next: &'a [crate::checkpoints::cut_off::Underway],
    interrupted: BTreeMap<usize, (usize, &'a str)>,
    agent_sign_ins: BTreeMap<String, bool>,
    #[serde(skip_serializing_if = "<[_]>::is_empty")]
    leftover_worktrees: &'a [crate::worktrees::Leftover],
}

#[derive(Default, Serialize, Deserialize)]
#[serde(default)]
pub struct Workspace {
    pub legacy_import: Option<String>,
    pub version: u32,
    pub form_edits: BTreeMap<usize, crate::agent::forms::SavedForms>,
    pub settings: SettingsState,
    pub profile_name: Option<String>,
    pub projects: Vec<Project>,
    pub removed_projects: Vec<Project>,
    /// The removed ones that left because their folder was gone, and come back with it. Older
    /// files don't say, so theirs count as taken away by hand.
    pub left_projects: std::collections::BTreeSet<usize>,
    /// The drive each project was last seen on, for those that are on one.
    pub project_drives: BTreeMap<String, PathBuf>,
    pub active_project: Option<usize>,
    pub next_project_id: usize,
    pub threads: Vec<Thread>,
    pub(crate) pending_delivery: BTreeMap<usize, Vec<crate::thread::Prompt>>,
    pub active_thread: Option<usize>,
    pub next_thread_id: usize,
    /// Scheduled tasks from an earlier version, kept untouched (`Molly::saved_tasks`).
    pub tasks: Vec<serde_json::Value>,
    pub next_task_id: usize,
    pub mcp_servers: Vec<crate::mcp::McpServer>,
    /// This Mac's identity and the machines paired with it (absent in older files).
    #[serde(default)]
    pub host_id: Option<crate::hosts::HostId>,
    #[serde(default)]
    pub hosts: Vec<crate::hosts::PairedHost>,
    pub ui: UiPrefs,
    /// Unsent composer text and files, per chat (absent in older files).
    pub drafts: Vec<crate::drafts::Draft>,
    /// Each chat's other drafts, on either side of the one in its box (absent in older files).
    pub shelves: Vec<crate::drafts::Shelf>,
    /// The new chat's board (absent in older files).
    pub new_board: crate::board::model::Board,
    pub window_drafts: BTreeMap<usize, String>,
    /// What's written in designs nobody has made yet (absent in older files).
    pub design_wishes: BTreeMap<String, String>,
    /// What was still being written on boards (absent in older files, and once writing ends).
    pub(crate) unfinished: Vec<crate::board::unfinished::Unfinished>,
    /// What was still being written elsewhere (absent in older files, and when there's nothing).
    pub(crate) half_written: crate::half_written::HalfWritten,
    /// A restore that is rewriting files (absent in older files, and when there's none).
    pub(crate) restoring: Option<crate::checkpoints::cut_off::Underway>,
    /// Those of other folders that wait (absent in older files, and when there are none).
    pub(crate) restoring_next: Vec<crate::checkpoints::cut_off::Underway>,
    pub interrupted: BTreeMap<usize, (usize, String)>,
    /// Each agent's last sign-in answer, so the next launch starts on the right landing.
    pub agent_sign_ins: BTreeMap<String, bool>,
    /// Worktrees of deleted chats that are still on disk (absent in older files).
    pub leftover_worktrees: Vec<crate::worktrees::Leftover>,
}

enum ReadOnly {
    /// Another Molly has these files open and saves to them.
    InUse,
    Newer,
    DuplicateIds(String),
    Unreadable,
    PendingSave,
}

fn conflict<'a>(kind: &str, entries: impl Iterator<Item = (usize, &'a str)>) -> Option<ReadOnly> {
    let mut names = HashMap::new();
    for (id, name) in entries {
        if let Some(first) = names.insert(id, name) {
            let title =
                |s: &str| crate::overlays::toast::short_title(&s.split_whitespace().collect::<Vec<_>>().join(" "));
            let (a, b) = (title(first), title(name));
            let subject = if a.is_empty() || b.is_empty() || a == b {
                format!("Two {kind} records")
            } else {
                format!("“{a}” and “{b}”")
            };
            return Some(ReadOnly::DuplicateIds(format!(
                "{subject} share {kind} ID {id}, so Molly has stopped saving to protect them. Check your backup."
            )));
        }
    }
    None
}

impl Workspace {
    fn decode(bytes: &[u8]) -> Result<Self, ReadOnly> {
        serde_json::from_slice(bytes).map_err(|_| {
            // A new enum variant can stop decoding before serde reaches the version.
            #[derive(Deserialize)]
            struct Header {
                version: u64,
            }
            if serde_json::from_slice::<Header>(bytes).is_ok_and(|h| h.version > u64::from(VERSION)) {
                ReadOnly::Newer
            } else {
                ReadOnly::Unreadable
            }
        })
    }

    // A successful serde decode can still discard fields from a newer Molly on save.
    fn read_only(&self) -> Option<ReadOnly> {
        if self.version > VERSION {
            return Some(ReadOnly::Newer);
        }
        conflict("chat", self.threads.iter().map(|t| (t.id, t.title.as_str()))).or_else(|| {
            conflict("project", self.projects.iter().chain(&self.removed_projects).map(|p| (p.id, p.name.as_str())))
        })
    }

    // A single timeline cannot safely back two interactive rows. Keep the first
    // binding in memory only. All records stay in the protected original.
    fn unique_bindings(&mut self) {
        let mut chats = HashSet::new();
        self.threads.retain(|t| chats.insert(t.id));
        let mut projects = HashSet::new();
        self.projects.retain(|p| projects.insert(p.id));
        self.removed_projects.retain(|p| projects.insert(p.id));
    }

    fn writable(bytes: &[u8]) -> io::Result<Self> {
        let workspace: Self = serde_json::from_slice(bytes)?;
        if workspace.read_only().is_some() {
            return Err(io::Error::new(ErrorKind::InvalidData, "workspace cannot safely be saved"));
        }
        Ok(workspace)
    }
}

pub fn ui_prefs(s: &Molly) -> UiPrefs {
    UiPrefs {
        sidebar_open: s.sidebar.is_open(),
        sidebar_width: s.sidebar.width(),
        split: s.panes.tree.clone(),
        rail_open: s.rail.is_open() || s.rail_place == crate::shell::RailPlace::Aside,
        rail_width: s.rail.width(),
        model_menu_height: s.model_list_height,
        rail_tab: s.rail_tab,
        beside: s.beside().map(str::to_owned),
        chat_sort: s.chat_sort,
        chat_pinned_only: s.chat_pinned_only,
        collapsed_projects: {
            let mut folded: Vec<usize> = s.collapsed_projects.iter().copied().collect();
            folded.sort_unstable();
            folded
        },
        env_mode: s.env_mode,
        mode: s.mode,
        permission: s.permission,
        selected_model: s.selected_model.clone(),
        selected_model_provider: s.selected_model_provider.clone(),
        title_model: s.title_model.clone(),
        title_model_provider: s.title_model_provider.clone(),
        effort: s.effort.clone(),
        fast: s.fast,
        thinking: s.thinking,
        ultracode: s.ultracode,
        auto_compact: None,
        disabled_providers: s
            .providers
            .iter()
            .filter(|p| (p.installed || p.off_when_found) && !p.enabled)
            .map(|p| p.id.to_owned())
            .collect(),
        agent_models: s.models.iter().filter(|m| !m.auto && s.models_reported.contains(m.provider)).cloned().collect(),
        agent_commands: s.agent_commands.iter().map(|(id, list)| ((*id).to_owned(), list.clone())).collect(),
        trusted: s.trust.to_save(),
        project_commands: s
            .project_commands
            .iter()
            .map(|(id, projects)| ((*id).to_owned(), projects.clone()))
            .collect(),
    }
}

fn workspace_json(s: &Molly) -> String {
    serde_json::to_string_pretty(&workspace_out(s, &s.threads)).expect("workspace contains only JSON values")
}

/// The workspace as it's saved, listing `threads`.
fn workspace_out<'a>(s: &'a Molly, threads: &'a [Thread]) -> WorkspaceOut<'a> {
    let mut form_edits = BTreeMap::new();
    let mut window_drafts = BTreeMap::new();
    let mut interrupted = BTreeMap::new();
    for t in &s.threads {
        if t.remote.is_some() || !s.form_drafts.is_empty() {
            let edits = crate::agent::forms::snapshot(t, &s.form_drafts);
            if !edits.is_empty() {
                form_edits.insert(t.id, edits);
            }
        }
        if !s.window_text.is_empty()
            && let Some(edit) = s.window_text.get(&format!("chat-{}", t.id)).filter(|e| !e.text.is_empty())
        {
            window_drafts.insert(t.id, edit.text.as_str());
        }
        // The timeline is saved separately. A later final block invalidates this prefix.
        if t.host.is_none() && t.status != crate::thread::ThreadStatus::Idle && s.agents.is_running(t.id) {
            interrupted.insert(t.id, (t.items.len(), t.streaming.as_str()));
        }
    }
    WorkspaceOut {
        legacy_import: &s.legacy_import,
        form_edits,
        window_drafts,
        design_wishes: crate::board::design::wishes(s),
        unfinished: crate::board::unfinished::unfinished(s),
        half_written: crate::half_written::half_written(s),
        restoring: s.checkpoints.underway.as_ref(),
        restoring_next: &s.checkpoints.unfinished,
        interrupted,
        version: VERSION,
        settings: &s.settings,
        profile_name: &s.profile_name.text,
        projects: &s.projects,
        removed_projects: &s.removed_projects,
        left_projects: &s.project_folders.left,
        project_drives: &s.project_folders.drives,
        active_project: s.active_project,
        next_project_id: s.next_project_id,
        threads,
        pending_delivery: s.agents.pending_delivery(),
        active_thread: s.active_thread,
        next_thread_id: s.next_thread_id,
        tasks: &s.saved_tasks,
        next_task_id: s.next_task_id,
        mcp_servers: &s.mcp_servers,
        host_id: &s.host_id,
        hosts: &s.hosts,
        ui: ui_prefs(s),
        drafts: s.saved_drafts(),
        shelves: s.saved_shelves(),
        new_board: &s.new_board,
        agent_sign_ins: s.saved_sign_ins(),
        leftover_worktrees: &s.worktrees.leftovers,
    }
}

enum Job {
    Save(u64, Batch),
    /// What changed since the last `Save`.
    Latest(Latest),
    Flush(Sender<bool>),
    #[cfg(all(test, unix))]
    Pause(Receiver<()>),
}

pub struct Store {
    root: PathBuf,
    jobs: Sender<Job>,
    health: Receiver<bool>,
    pub failed: bool,
    recovery: LoadRecovery,
    alert_closed: bool,
    last_workspace: String,
    /// The number of the last full save handed to the writer, and of the last that is on disk.
    revision: u64,
    written_revision: Arc<AtomicU64>,
    saved_revs: HashMap<usize, u64>,
    last_sync: Option<Instant>,
    watch: latest::Watch,
    last_look: Option<Instant>,
    look_every: Duration,
    /// How long after the last save the next one is due, once something changed.
    save_after: Option<Duration>,
    /// Everything was handed to the writer once, so what changes since has a save to follow.
    handed_all: bool,
    /// What was last handed to the writer for each chat that's at work.
    handed: HashMap<usize, Vec<Arc<Item>>>,
    waker: Arc<std::sync::OnceLock<rune::Waker>>,
    /// When the app is woken next to look again.
    wake_at: Arc<Mutex<Option<Instant>>>,
    /// Held for as long as this Molly may save here.
    claim: Option<std::fs::File>,
}

pub struct Loaded {
    pub workspace: Workspace,
    pub timelines: HashMap<usize, Vec<Item>>,
    /// The file lacked a value that loading filled in (a task's `created_at`), so the first
    /// sync writes it back instead of picking a new one next launch.
    pub backfilled: bool,
    pub(crate) recovery: LoadRecovery,
    pub(crate) themes: Result<Vec<crate::vsx_themes::InstalledTheme>, String>,
}

impl Loaded {
    /// This is Molly's first launch: no workspace, no backup and nothing imported.
    pub(crate) fn is_fresh(&self) -> bool {
        self.recovery.fresh
    }

    /// Chats whose damaged history was read as far as it goes.
    pub(crate) fn mended(&self) -> &HashSet<usize> {
        &self.recovery.mended
    }

    /// Chats whose saved history can't be read, so nothing more is written to it.
    pub(crate) fn unreadable_timelines(&self) -> &HashSet<usize> {
        &self.recovery.unreadable_timelines
    }
}

#[derive(Default)]
pub(crate) struct LoadRecovery {
    legacy_failed: bool,
    /// The workspace file that couldn't be read or safely saved.
    file: Option<&'static str>,
    /// The chats whose history couldn't be read, for the alert.
    unreadable_titles: Vec<String>,
    read_only: Option<ReadOnly>,
    restored_backup: bool,
    /// Neither the workspace nor its backup could be read whole, or they were gone: how many chats
    /// were found.
    salvaged: Option<usize>,
    gone: bool,
    /// Chats that lost part of their history to a damaged file, and are told so (`apply_workspace`).
    mended: HashSet<usize>,
    unreadable_timelines: HashSet<usize>,
    unindexed: HashSet<usize>,
    /// Chats whose history is newer than its file, and those deleted since the last save.
    brought: HashSet<usize>,
    gone_chats: HashSet<usize>,
    /// What changed after the last save was kept, and isn't saved with the rest yet.
    unsaved: bool,
    /// Nothing was ever saved here: the first launch.
    fresh: bool,
}

impl Store {
    /// The store in the platform data folder (honouring `RUNE_DIRS_ROOT`), and whatever it
    /// held from the last run.
    pub fn open() -> Option<(Store, Loaded)> {
        let dirs = rune::dirs::AppDirs::new(APP_ID)?;
        let root = dirs.data().to_path_buf();
        let in_use = claim(&root, CLAIM_WAIT);
        let mut loaded = load_shared(&root, matches!(in_use, Claim::Taken));
        if loaded.recovery.read_only.is_none()
            && loaded.workspace.legacy_import.is_none()
            && let Some(source) = legacy::Source::discover(&dirs)
        {
            match legacy::import(&root, &source, &loaded) {
                Ok(false) => {}
                Ok(true) => loaded = load(&root),
                Err(error) => {
                    eprintln!("Could not import earlier Molly data: {error}");
                    // A failed promotion may already have published a recoverable batch.
                    loaded = load(&root);
                    loaded.recovery.legacy_failed = loaded.workspace.legacy_import.is_none();
                    loaded.recovery.fresh = false;
                }
            }
        }
        let (mut store, loaded) = Store::start(root, loaded);
        if let Claim::Held(file) = in_use {
            store.claim = Some(file);
        }
        Some((store, loaded))
    }

    pub(crate) fn open_at(root: PathBuf) -> (Store, Loaded) {
        let loaded = load(&root);
        Self::start(root, loaded)
    }

    fn start(root: PathBuf, loaded: Loaded) -> (Store, Loaded) {
        let (jobs, rx) = mpsc::channel();
        let (report, health) = mpsc::channel();
        let folder = root.clone();
        let waker = Arc::new(std::sync::OnceLock::new());
        let wake = waker.clone();
        let written_revision = Arc::new(AtomicU64::new(0));
        let written = written_revision.clone();
        if loaded.recovery.read_only.is_none() {
            std::thread::Builder::new()
                .name("molly-store".into())
                .spawn(move || writer(&folder, rx, report, &wake, &written))
                .expect("spawn store writer");
        }
        let gone = loaded.recovery.gone_chats.iter().copied();
        let saved_revs = loaded.workspace.threads.iter().map(|t| t.id).chain(gone).map(|id| (id, 0)).collect();
        let mut loaded = loaded;
        let (unreadable_timelines, mended, fresh) =
            (loaded.recovery.unreadable_timelines.clone(), loaded.recovery.mended.clone(), loaded.recovery.fresh);
        let store = Store {
            root,
            jobs,
            health,
            failed: false,
            recovery: std::mem::take(&mut loaded.recovery),
            alert_closed: false,
            last_workspace: String::new(),
            revision: 0,
            written_revision,
            saved_revs,
            last_sync: None,
            watch: Default::default(),
            last_look: None,
            look_every: LOOK_EVERY,
            save_after: None,
            handed_all: false,
            handed: HashMap::new(),
            waker,
            wake_at: Default::default(),
            claim: None,
        };
        loaded.recovery = LoadRecovery { unreadable_timelines, mended, fresh, ..Default::default() };
        (store, loaded)
    }

    pub fn root(&self) -> &Path {
        &self.root
    }

    pub(crate) fn unindexed_chats(&self) -> &HashSet<usize> {
        &self.recovery.unindexed
    }

    /// As a second Molly on the same files sees it (fixture scenes only).
    pub(crate) fn scene_in_use(&mut self) {
        self.recovery.read_only = Some(ReadOnly::InUse);
    }

    /// Whether some chats' histories can't be seen, so what looks unused may be theirs.
    pub(crate) fn has_hidden_history(&self) -> bool {
        let LoadRecovery { unreadable_timelines, unindexed, mended, .. } = &self.recovery;
        self.write_protected() || [unreadable_timelines, unindexed, mended].iter().any(|chats| !chats.is_empty())
    }

    pub fn write_protected(&self) -> bool {
        self.recovery.read_only.is_some()
    }

    pub(crate) fn timeline_write_protected(&self, thread_id: usize) -> bool {
        self.write_protected() || self.recovery.unreadable_timelines.contains(&thread_id)
    }

    pub(crate) fn needs_update(&self) -> bool {
        matches!(self.recovery.read_only, Some(ReadOnly::Newer))
    }

    /// Nothing is being saved: Molly mustn't here, or the last try failed.
    pub(crate) fn not_saving(&self) -> bool {
        self.write_protected() || self.failed
    }

    /// Closes what `alert` says of the last start. A save that fails is still said.
    pub(crate) fn close_alert(&mut self) {
        self.alert_closed = true;
    }

    /// What went wrong with the workspace, naming the file or chat it happened to.
    pub fn alert(&self) -> Option<Cow<'_, str>> {
        let file = self.recovery.file;
        if let Some(reason) = &self.recovery.read_only {
            return Some(match reason {
                ReadOnly::InUse => "Another Molly is open, so this one can’t save. Quit it, then reopen this one.".into(),
                ReadOnly::Newer => format!("{} was saved by a newer Molly, so this one won’t save over it. Update Molly, then open it again.",
                    file.unwrap_or("A file")).into(),
                ReadOnly::DuplicateIds(message) => message.as_str().into(),
                ReadOnly::PendingSave => "Molly didn’t finish its last save, so recent chats may be missing. It has stopped saving to protect your files.".into(),
                ReadOnly::Unreadable if self.recovery.restored_backup => format!("Molly couldn’t read {}, so it opened a backup. It has stopped saving to protect the original.",
                    file.unwrap_or(WORKSPACE_FILE)).into(),
                ReadOnly::Unreadable => match file {
                    Some(file) => format!("Molly couldn’t read {file}, so it has stopped saving to protect it.").into(),
                    None => "Molly couldn’t read its files, so it has stopped saving to protect them.".into(),
                },
            });
        }
        if self.failed {
            return Some(
                "Your latest changes aren’t saved. Check that the disk isn’t full. Molly keeps trying.".into(),
            );
        }
        if self.alert_closed {
            return None;
        }
        if self.recovery.legacy_failed {
            return Some("Earlier chats couldn’t be imported. Quit the older Molly and restart to retry. The original files are unchanged.".into());
        }
        if let Some(chats) = self.recovery.salvaged {
            let found = match chats {
                0 => "No chats could be read.".to_owned(),
                1 => "1 chat is back, but check your settings.".to_owned(),
                n => format!("{n} chats are back, but check your settings."),
            };
            return Some(
                if self.recovery.gone {
                    format!("Your chat list was missing. {found}")
                } else {
                    format!("Your chat list was damaged. {found}")
                }
                .into(),
            );
        }
        let titles = &self.recovery.unreadable_titles;
        let chats = match titles.as_slice() {
            [] => String::new(),
            [one] => format!("“{one}”"),
            [first, rest @ ..] => format!("“{first}” and {} more", rest.len()),
        };
        match (self.recovery.restored_backup, titles.is_empty()) {
            (true, true) => Some("Molly opened a backup of your chats. The damaged file is kept.".into()),
            (true, false) => Some(
                format!(
                    "Molly opened a backup of your chats, but couldn’t read some: {chats}. It won’t save over them."
                )
                .into(),
            ),
            (false, false) => Some(format!("Molly couldn’t read some chats: {chats}. It won’t save over them.").into()),
            (false, true) => None,
        }
    }

    pub fn set_waker(&mut self, waker: rune::Waker) {
        let _ = self.waker.set(waker);
    }

    /// `sync`, at most every `SYNC_EVERY`: streaming replies change a thread many times a
    /// second, and saving everything each frame would cost more than the frame. What changes in
    /// between is kept in a small file. A skipped check wakes the app once the window passes, so
    /// the last change still lands.
    ///
    /// Returns the number of the full save that has everything as it is now, unless it's still to come.
    pub fn sync_soon(&mut self, s: &Molly) -> Option<u64> {
        if self.write_protected() {
            return None;
        }
        let since = self.last_sync.map_or(SYNC_EVERY, |at| at.elapsed());
        // There's no save to follow yet, or a disk that won't take one, and so not this either. Only
        // what changed is handed over: the writer tries again by itself what didn't get through.
        if !self.handed_all || self.failed {
            self.save_after = None;
            let every = if self.failed { SYNC_EVERY } else { LARGE_EVERY };
            if since < every {
                self.wake_after(every - since);
                return None;
            }
            return self.sync(s);
        }
        if self.save_after.is_none_or(|every| since < every) {
            if let Some(looked) = self.last_look.map(|at| at.elapsed()).filter(|&d| d < self.look_every) {
                self.wake_after(self.look_every - looked);
                return None;
            }
            let started = Instant::now();
            let change = self.watch.change(s, &self.handed, &self.recovery.unreadable_timelines);
            self.look_every = (started.elapsed() * LOOK_REST).clamp(LOOK_EVERY, SYNC_EVERY);
            self.last_look = Some(Instant::now());
            match change {
                latest::Change::None => {}
                latest::Change::Small(latest) => {
                    let _ = self.jobs.send(Job::Latest(latest));
                    self.save_after.get_or_insert(SYNC_EVERY);
                }
                latest::Change::Large => self.save_after = Some(LARGE_EVERY),
            }
        }
        match self.save_after {
            Some(every) if since < every => {
                self.wake_after(every - since);
                None
            }
            Some(_) => self.sync(s),
            None => Some(self.revision),
        }
    }

    fn wake_after(&self, delay: Duration) {
        let Some(waker) = self.waker.get().cloned() else {
            return;
        };
        let at = Instant::now() + delay;
        let mut next = lock(&self.wake_at);
        if next.is_some_and(|next| next <= at) {
            return;
        }
        let wake_at = self.wake_at.clone();
        let spawned = std::thread::Builder::new().name("molly-store-wake".into()).spawn(move || {
            std::thread::sleep(delay);
            // One that comes sooner has taken this one's place.
            if lock(&wake_at).take_if(|next| *next == at).is_some() {
                waker();
            }
        });
        if spawned.is_ok() {
            *next = Some(at);
        }
    }

    /// Queues writes for whatever changed since the last call. Cheap when nothing did.
    /// Returns the number of the full save that has it all.
    pub fn sync(&mut self, s: &Molly) -> Option<u64> {
        if self.write_protected() {
            return None;
        }
        self.last_sync = Some(Instant::now());
        let due = self.save_after.take().is_some();
        let mut batch = Batch::default();
        for t in &s.threads {
            if self.saved_revs.get(&t.id) != Some(&t.rev) {
                if !self.recovery.unreadable_timelines.contains(&t.id) {
                    let items = copied(&t.items, self.handed.remove(&t.id).unwrap_or_default());
                    if t.status != ThreadStatus::Idle {
                        self.handed.insert(t.id, items.clone());
                    }
                    batch.changes.insert(t.id, Some(items));
                }
                self.saved_revs.insert(t.id, t.rev);
            } else if t.status == ThreadStatus::Idle {
                self.handed.remove(&t.id);
            }
        }
        if self.saved_revs.len() != s.threads.len() {
            let ids: std::collections::HashSet<_> = s.threads.iter().map(|t| t.id).collect();
            self.saved_revs.retain(|id, _| {
                if ids.contains(id) {
                    return true;
                }
                self.handed.remove(id);
                if !self.recovery.unreadable_timelines.contains(id) {
                    batch.changes.insert(*id, None);
                }
                false
            });
        }
        batch.workspace = workspace_json(s);
        // Also when what changed was changed back: a save clears what was kept of it.
        if !batch.changes.is_empty() || batch.workspace != self.last_workspace || due {
            self.watch.saved(s);
            self.handed_all = true;
            self.last_workspace.clone_from(&batch.workspace);
            self.revision += 1;
            if self.jobs.send(Job::Save(self.revision, batch)).is_err() {
                self.failed = true;
            }
        }
        Some(self.revision)
    }

    /// The number of the last full save that is on disk. What `latest.json` holds never counts.
    pub(crate) fn landed(&self) -> u64 {
        self.written_revision.load(Ordering::Acquire)
    }

    pub fn check_health(&mut self) -> bool {
        let before = self.failed;
        for ok in self.health.try_iter() {
            self.failed = !ok;
        }
        before != self.failed
    }

    /// Marks every loaded thread's timeline as already on disk, and the workspace too unless
    /// loading `backfilled` it.
    pub fn mark_loaded(&mut self, s: &Molly, backfilled: bool) {
        for t in &s.threads {
            self.saved_revs.insert(t.id, t.rev);
        }
        // A recovered partial reply still needs its first timeline write.
        for t in s.threads.iter().filter(|t| t.rev > 1 || self.recovery.brought.contains(&t.id)) {
            self.saved_revs.remove(&t.id);
        }
        self.last_workspace = if backfilled { String::new() } else { workspace_json(s) };
    }

    /// Waits until every queued write is on disk, or can't be. Only a disk that doesn't answer at
    /// all is given up on: whatever is still queued when Molly ends is lost.
    pub fn flush(&self) {
        let _ = self.barrier().recv_timeout(QUIT_WAIT);
    }

    /// `flush`, and whether everything is on disk now.
    pub fn saved(&mut self) -> bool {
        let saved = matches!(self.barrier().recv_timeout(QUIT_WAIT), Ok(true));
        self.failed = !saved;
        saved
    }

    #[cfg(all(test, unix))]
    pub(crate) fn pause_writer(&self) -> Sender<()> {
        let (release, paused) = mpsc::channel();
        self.jobs.send(Job::Pause(paused)).unwrap();
        release
    }

    pub fn barrier(&self) -> Receiver<bool> {
        let (tx, rx) = mpsc::channel();
        if self.write_protected() {
            let _ = tx.send(false);
        } else {
            let _ = self.jobs.send(Job::Flush(tx));
        }
        rx
    }
}

fn lock(at: &Mutex<Option<Instant>>) -> std::sync::MutexGuard<'_, Option<Instant>> {
    at.lock().unwrap_or_else(|poisoned| poisoned.into_inner())
}

impl Drop for Store {
    fn drop(&mut self) {
        self.flush();
    }
}

/// A chat's history for the writer. An answer adds to the end of it, so what's the same as in the
/// `last` copy is shared with that: copying a very long chat for each step took longer than a frame.
fn copied(items: &[Item], last: Vec<Arc<Item>>) -> Vec<Arc<Item>> {
    let mut last = last.into_iter();
    items
        .iter()
        .map(|item| last.next().filter(|was| **was == *item).unwrap_or_else(|| Arc::new(item.clone())))
        .collect()
}

fn timeline_path(root: &Path, id: usize) -> PathBuf {
    root.join("threads").join(format!("{id}.json"))
}

// Leave room for the saved successor. At the integer limit, reuse only verified gaps.
pub(crate) fn available_ids(next: usize, used: impl Iterator<Item = usize> + Clone) -> impl Iterator<Item = usize> {
    let start = next.max(used.clone().max().unwrap_or(0).saturating_add(1));
    (start..usize::MAX).chain((1..start).filter(move |id| !used.clone().any(|n| n == *id)))
}

pub(crate) fn project_ids<'a>(
    projects: &'a [Project],
    removed: &'a [Project],
    threads: &'a [Thread],
) -> impl Iterator<Item = usize> + Clone + 'a {
    projects.iter().chain(removed).map(|p| p.id).chain(threads.iter().filter_map(|t| t.project))
}

pub(crate) fn chat_ids(threads: &[Thread]) -> impl Iterator<Item = usize> + Clone + '_ {
    threads.iter().map(|t| t.id).chain(threads.iter().filter_map(|t| t.delegated_from))
}

fn timeline_ids(root: &Path) -> io::Result<HashSet<usize>> {
    let mut ids = HashSet::new();
    let entries = match std::fs::read_dir(root.join("threads")) {
        Ok(entries) => entries,
        Err(e) if e.kind() == ErrorKind::NotFound => return Ok(ids),
        Err(e) => return Err(e),
    };
    for entry in entries {
        let path = entry?.path();
        if path.extension().is_some_and(|s| s.eq_ignore_ascii_case("json"))
            && let Some(id) = path.file_stem().and_then(|s| s.to_str()).and_then(|s| s.parse::<usize>().ok())
        {
            ids.insert(id);
        }
    }
    Ok(ids)
}

/// Antigravity replaced Gemini CLI: Gemini chats carry on with Antigravity in a new
/// conversation (its sessions and model ids aren't Antigravity's), and a sign-in Gemini was
/// still waiting on is dropped, since Antigravity asks for its own. Returns whether any chat moved.
fn migrate_gemini(workspace: &mut Workspace, timelines: &mut HashMap<usize, Vec<Item>>) -> bool {
    let mut moved = false;
    for t in workspace.threads.iter_mut().filter(|t| t.provider == "gemini") {
        t.provider = "antigravity".to_owned();
        t.session_id = None;
        t.model = None;
        moved = true;
    }
    for items in timelines.values_mut() {
        items.retain(|i| !matches!(i, Item::SignIn { provider, done: false, .. } if provider == "gemini"));
    }
    moved
}

fn read_optional(path: &Path) -> io::Result<Option<Vec<u8>>> {
    match std::fs::read(path) {
        Ok(bytes) => Ok(Some(bytes)),
        Err(e) if e.kind() == ErrorKind::NotFound => match std::fs::symlink_metadata(path) {
            Err(missing) if missing.kind() == ErrorKind::NotFound => Ok(None),
            Err(e) => Err(e),
            Ok(_) => Err(e),
        },
        Err(e) => Err(e),
    }
}

/// How long to wait for a file that can't be read.
const PATIENCE: Duration = Duration::from_secs(1);

/// Another program, such as a virus scanner, can have a file for a moment just as Molly opens.
fn patiently<T>(read: impl Fn() -> io::Result<T>) -> io::Result<T> {
    let until = Instant::now() + PATIENCE;
    loop {
        match read() {
            Err(_) if Instant::now() < until => std::thread::sleep(Duration::from_millis(20)),
            done => return done,
        }
    }
}

/// Keeps a copy of a damaged file as it was, beside it.
pub(crate) fn preserve(path: &Path, bytes: &[u8]) -> io::Result<()> {
    use std::io::Write;
    for n in 0.. {
        let extension = if n == 0 { "json.bad".to_owned() } else { format!("json.bad.{n}") };
        let bad = path.with_extension(extension);
        match private_write_options().create_new(true).open(&bad) {
            Ok(mut file) => {
                let written = file.write_all(bytes);
                drop(file);
                if written.is_err() {
                    let _ = std::fs::remove_file(bad);
                }
                return written;
            }
            Err(e) if e.kind() == ErrorKind::AlreadyExists => {
                if std::fs::symlink_metadata(&bad).is_ok_and(|m| m.is_file())
                    && std::fs::read(&bad).is_ok_and(|old| *bytes == old)
                {
                    return Ok(());
                }
            }
            Err(e) => return Err(e),
        }
    }
    unreachable!()
}

enum Claim {
    Held(std::fs::File),
    Taken,
    /** The disk can't say, as some network ones can't. */
    Unknown,
}

/// Keeps a second Molly (another copy of the app, or one started from a terminal) from saving over
/// this one's work. The system lets go of the file when Molly ends, however it ends.
fn claim(root: &Path, wait: Duration) -> Claim {
    let file =
        std::fs::create_dir_all(root).and_then(|()| private_write_options().create(true).open(root.join("in-use")));
    let Ok(file) = file else { return Claim::Unknown };
    let until = Instant::now() + wait;
    loop {
        match file.try_lock() {
            Ok(()) => return Claim::Held(file),
            Err(std::fs::TryLockError::Error(_)) => return Claim::Unknown,
            Err(std::fs::TryLockError::WouldBlock) if Instant::now() >= until => return Claim::Taken,
            Err(std::fs::TryLockError::WouldBlock) => std::thread::sleep(Duration::from_millis(50)),
        }
    }
}

/// How many small histories are read at once, and up to what size one is small: a disk reads that much
/// in one go, so having many asked for keeps none waiting, and all of them take little memory.
const SMALL_READERS: usize = 32;
const SMALL: u64 = 128 * 1024;

type Timeline = io::Result<Option<Result<Vec<Item>, Vec<u8>>>>;

/// Each chat's history in the order of `ids`, from `staged` where that has one. A long history
/// shouldn't hold up the first frame. On a slow disk or a network drive nearly all of it is waiting,
/// so small ones are asked for many at a time, however few cores there are. A large one takes memory
/// and keeps the disk busy by itself: those come after, one for each core.
fn read_timelines(root: &Path, staged: Option<&Path>, ids: &[usize]) -> Vec<(usize, Timeline)> {
    let read = |id: usize, most: u64| -> Option<Timeline> {
        let bytes = match staged.map(|dir| read_up_to(&timeline_path(dir, id), most)) {
            None | Some(Some(Ok(None))) => read_up_to(&timeline_path(root, id), most)?,
            Some(found) => found?,
        };
        Some(bytes.map(|bytes| bytes.map(|bytes| serde_json::from_slice(&bytes).map_err(|_| bytes))))
    };
    let mut all = at_once(SMALL_READERS, ids, |id| read(id, SMALL));
    let large: Vec<usize> = ids.iter().zip(&all).filter(|(_, read)| read.is_none()).map(|(id, _)| *id).collect();
    let cores = std::thread::available_parallelism().map_or(4, |n| n.get()).clamp(1, 8);
    let mut large = at_once(cores, &large, |id| read(id, u64::MAX)).into_iter();
    for read in all.iter_mut().filter(|read| read.is_none()) {
        *read = large.next().flatten();
    }
    let mut all: Vec<_> = ids
        .iter()
        .copied()
        .zip(all.into_iter().map(|read| read.expect("read in the end, whatever its size")))
        .collect();
    // As `patiently` does, but all of them in the same time.
    let until = Instant::now() + PATIENCE;
    while all.iter().any(|(_, read)| read.is_err()) && Instant::now() < until {
        std::thread::sleep(Duration::from_millis(20));
        for (id, held) in all.iter_mut().filter(|(_, read)| read.is_err()) {
            *held = read(*id, u64::MAX).expect("read whatever its size");
        }
    }
    all
}

/// `read` for each of `ids`, on up to `threads` threads that each take the next one.
fn at_once<T: Send>(threads: usize, ids: &[usize], read: impl Fn(usize) -> T + Sync) -> Vec<T> {
    let next = std::sync::atomic::AtomicUsize::new(0);
    let work = || {
        let mut done = Vec::new();
        loop {
            let at = next.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
            let Some(&id) = ids.get(at) else { break };
            done.push((at, read(id)));
        }
        done
    };
    let mut done: Vec<(usize, T)> = std::thread::scope(|scope| {
        let threads: Vec<_> = (0..threads.min(ids.len())).map(|_| scope.spawn(work)).collect();
        threads.into_iter().flat_map(|t| t.join().unwrap_or_else(|e| std::panic::resume_unwind(e))).collect()
    });
    done.sort_unstable_by_key(|(at, _)| *at);
    done.into_iter().map(|(_, read)| read).collect()
}

/// `read_optional`, or `None` for a file larger than `most`, which is left unread.
fn read_up_to(path: &Path, most: u64) -> Option<io::Result<Option<Vec<u8>>>> {
    let Ok(mut file) = std::fs::File::open(path) else { return Some(read_optional(path)) };
    if file.metadata().is_ok_and(|m| m.len() > most) {
        return None;
    }
    let mut bytes = Vec::new();
    Some(io::Read::read_to_end(&mut file, &mut bytes).map(|_| Some(bytes)))
}

fn load(root: &Path) -> Loaded {
    load_shared(root, false)
}

/// Everything saved in `root`. While another Molly has it `in_use`, nothing there is touched.
fn load_shared(root: &Path, in_use: bool) -> Loaded {
    let path = root.join(WORKSPACE_FILE);
    let pending = root.join("pending-save");
    let marker = pending.join(WORKSPACE_FILE);
    let mut recovery = LoadRecovery::default();
    let mut overlay = false;
    let mut needs_save = false;
    let mut primary_damaged = false;
    let mut damaged_backup = None;
    let original = patiently(|| read_optional(&path));
    let preserve = |path: &Path, bytes: &[u8]| !in_use && preserve(path, bytes).is_ok();
    let mut primary = match &original {
        Ok(Some(bytes)) => match Workspace::decode(bytes) {
            Ok(workspace) => {
                recovery.read_only = workspace.read_only();
                recovery.file = recovery.read_only.is_some().then_some(WORKSPACE_FILE);
                Some(workspace)
            }
            Err(reason) => {
                primary_damaged = true;
                recovery.file = Some(WORKSPACE_FILE);
                if matches!(reason, ReadOnly::Newer)
                    || !preserve(&path, bytes)
                    || !matches!(std::fs::symlink_metadata(&marker), Err(e) if e.kind() == ErrorKind::NotFound)
                {
                    recovery.read_only = Some(reason);
                }
                None
            }
        },
        Ok(None) => None,
        Err(_) => {
            primary_damaged = true;
            recovery.file = Some(WORKSPACE_FILE);
            recovery.read_only = Some(ReadOnly::Unreadable);
            None
        }
    };
    if in_use {
        recovery.read_only = Some(ReadOnly::InUse);
    }
    let primary_readable = recovery.read_only.is_none();
    // Promotion refreshes the backup too. A rollback can leave a newer generation there.
    let backup = match patiently(|| read_optional(&root.join(WORKSPACE_BACKUP))) {
        Ok(Some(bytes)) if original.as_ref().is_ok_and(|v| v.as_ref() == Some(&bytes)) => None,
        Ok(Some(bytes)) => match Workspace::decode(&bytes) {
            Ok(workspace) => {
                recovery.read_only = recovery.read_only.or_else(|| workspace.read_only());
                Some(workspace)
            }
            // With a good workspace the next save writes a good backup. Without one, what can be
            // read of both is put together below.
            Err(ReadOnly::Unreadable) if primary_readable && preserve(&path, &bytes) => {
                damaged_backup = Some(bytes);
                None
            }
            Err(reason) => {
                recovery.read_only.get_or_insert(reason);
                None
            }
        },
        Ok(None) => None,
        Err(_) => {
            recovery.read_only.get_or_insert(ReadOnly::Unreadable);
            None
        }
    };
    if primary_readable && recovery.read_only.is_some() {
        recovery.file = Some(WORKSPACE_BACKUP);
    }
    if !primary_damaged && recovery.read_only.is_none() {
        match patiently(|| read_optional(&marker)) {
            Ok(Some(bytes)) => {
                if let Ok((staged, published)) = commit::Published::recover(root, &bytes) {
                    // A blocked promotion still leaves a verified published overlay to read.
                    overlay = published.promote(root).is_err();
                    if !overlay {
                        needs_save = commit::backup(root, &bytes).is_err();
                    }
                    primary = Some(staged);
                } else {
                    recovery.read_only = Some(ReadOnly::PendingSave);
                }
            }
            Ok(None) => {}
            Err(_) => recovery.read_only = Some(ReadOnly::PendingSave),
        }
    }
    if primary.is_none() {
        match backup {
            Some(workspace) => {
                primary = Some(workspace);
                recovery.restored_backup = true;
                needs_save = true;
            }
            None => {
                let timelines_exist = match std::fs::read_dir(root.join("threads")) {
                    Ok(mut entries) => entries.next().is_some(),
                    Err(e) => e.kind() != ErrorKind::NotFound,
                };
                if (timelines_exist || primary_damaged || damaged_backup.is_some()) && recovery.read_only.is_none() {
                    let files: Vec<&[u8]> =
                        original.iter().flatten().chain(&damaged_backup).map(Vec::as_slice).collect();
                    let found = salvage::workspace(root, &files);
                    recovery.salvaged = Some(found.threads.len());
                    recovery.gone = !primary_damaged && damaged_backup.is_none();
                    recovery.file = None;
                    needs_save = true;
                    primary = Some(found);
                }
            }
        }
    }
    let mut latest_items = BTreeMap::new();
    if primary_readable
        && !primary_damaged
        && !overlay
        && recovery.read_only.is_none()
        && !recovery.restored_backup
        && let (Ok(Some(saved)), Some(workspace)) = (&original, &mut primary)
    {
        // A save that was finished just now is a newer one, so this no longer follows it.
        match latest::read(root, saved) {
            Ok(mut found) => {
                if let Some(gone) = found.as_mut().and_then(|found| found.bring(workspace)) {
                    recovery.gone_chats = gone;
                    recovery.unsaved = true;
                    latest_items = found.map(|found| found.items).unwrap_or_default();
                    needs_save = true;
                } else {
                    latest::clear(root);
                }
            }
            // The next save would clear it, and the last changes with it.
            Err(_) => {
                recovery.read_only = Some(ReadOnly::Unreadable);
                recovery.file = Some(latest::LATEST_FILE);
            }
        }
    }
    recovery.fresh = primary.is_none() && recovery.read_only.is_none();
    let mut workspace = primary.unwrap_or_default();
    if recovery.read_only.is_some() {
        workspace.unique_bindings();
    }
    // A restored index can predate newer chat files. Their numbers still belong to them.
    match timeline_ids(root) {
        Ok(mut ids) => {
            for chat in &workspace.threads {
                ids.remove(&chat.id);
            }
            ids.retain(|id| !recovery.gone_chats.contains(id));
            recovery.unindexed = ids;
        }
        Err(_) => {
            recovery.read_only.get_or_insert(ReadOnly::Unreadable);
        }
    }
    for t in &mut workspace.threads {
        if let Some(mut pending) = workspace.pending_delivery.remove(&t.id) {
            t.queued.append(&mut pending);
        }
    }
    let ids: Vec<usize> = workspace.threads.iter().map(|t| t.id).collect();
    let read_timelines = read_timelines(root, overlay.then_some(pending.as_path()), &ids);
    let mut timelines = HashMap::new();
    for (id, result) in read_timelines {
        match result {
            Ok(Some(Ok(items))) => {
                timelines.insert(id, items);
            }
            Ok(None) => {}
            // A damaged file is set aside, and the chat goes on from what can be read of it.
            Ok(Some(Err(damaged)))
                if !overlay && recovery.read_only.is_none() && preserve(&timeline_path(root, id), &damaged) =>
            {
                timelines.insert(id, salvage::timeline(&damaged));
                recovery.mended.insert(id);
            }
            _ => {
                recovery.unreadable_timelines.insert(id);
                let title = workspace.threads.iter().find(|t| t.id == id).map(|t| t.title.as_str()).unwrap_or_default();
                recovery.unreadable_titles.push(crate::overlays::toast::short_title(title));
            }
        }
    }
    for (id, items) in latest_items {
        // Its newest words can't join it now, and the next save would clear them.
        if recovery.unreadable_timelines.contains(&id) {
            recovery.read_only = Some(ReadOnly::Unreadable);
            continue;
        }
        if !recovery.mended.contains(&id) && items.bring(timelines.entry(id).or_default()) {
            recovery.brought.insert(id);
        }
    }
    // A migrated chat is written back so the next launch doesn't move it again.
    let backfilled = migrate_gemini(&mut workspace, &mut timelines)
        || !workspace.interrupted.is_empty()
        || needs_save
        || damaged_backup.is_some();
    Loaded {
        workspace,
        timelines,
        backfilled,
        recovery,
        themes: crate::vsx_themes::load(&crate::vsx_themes::library_path(root)),
    }
}

fn writer(
    root: &Path,
    rx: Receiver<Job>,
    report: Sender<bool>,
    wake: &std::sync::OnceLock<rune::Waker>,
    written: &AtomicU64,
) {
    let mut batch = Batch::default();
    let mut revision = 0;
    let mut healthy = true;
    let mut retry = root.join("pending-save").join(WORKSPACE_FILE).exists();
    // The last save, for what changes since to follow. None while it isn't known to be on disk.
    let mut last: Option<latest::Save> = None;
    loop {
        let mut job = if retry {
            match rx.recv_timeout(Duration::from_secs(2)) {
                Ok(job) => Some(job),
                Err(RecvTimeoutError::Timeout) => None,
                Err(RecvTimeoutError::Disconnected) => return,
            }
        } else {
            let Ok(job) = rx.recv() else { return };
            Some(job)
        };
        // Whatever queued up during the last save goes in one.
        let mut barrier = None;
        let mut save = job.is_none();
        let mut latest: Option<Latest> = None;
        while let Some(next) = job {
            match next {
                Job::Save(next_revision, newer) => {
                    revision = next_revision;
                    // A save takes a while: what was changed before it is kept until it's done.
                    if let (Some(latest), Some(last)) = (latest.take(), last.as_ref().filter(|_| !save)) {
                        let _ = latest.write(root, last);
                    }
                    batch.merge(newer);
                    save = true;
                }
                Job::Latest(newer) => latest = Some(newer),
                Job::Flush(done) => {
                    barrier = Some(done);
                    save = true;
                    break;
                }
                #[cfg(all(test, unix))]
                Job::Pause(release) => {
                    let _ = release.recv();
                }
            }
            job = rx.try_recv().ok();
        }
        let done = save.then(|| {
            let saved = batch.save(root).is_ok();
            retry = !saved;
            if !saved {
                last = None;
            } else if !batch.workspace.is_empty() {
                latest::clear(root);
                last = latest::Save::of(root, batch.workspace.as_bytes()).ok();
                batch = Batch::default();
            }
            (saved, saved && written.swap(revision, Ordering::AcqRel) != revision)
        });
        // Failing at this loses nothing that a save doesn't still bring.
        if let (Some(latest), Some(last)) = (latest, &last) {
            let _ = latest.write(root, last);
        }
        // Only now, so whoever waits for the answer finds nothing still being written.
        if let Some((saved, landed)) = done {
            let notify = saved != healthy || barrier.is_some();
            if notify {
                healthy = saved;
                let _ = report.send(saved);
            }
            if let Some(barrier) = barrier {
                let _ = barrier.send(saved);
            }
            if (notify || landed)
                && let Some(wake) = wake.get()
            {
                wake();
            }
        }
    }
}

pub(crate) fn write_atomic(path: &Path, bytes: &[u8]) -> std::io::Result<()> {
    place(path, bytes, true)
}

/// Puts `bytes` at `path` whole or not at all. `durable` waits until they'd outlive a power cut too.
fn place(path: &Path, bytes: &[u8], durable: bool) -> std::io::Result<()> {
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir)?;
    }
    let tmp = path.with_extension("json.tmp");
    let written = private_write_options().create(true).truncate(true).open(&tmp).and_then(|mut file| {
        std::io::Write::write_all(&mut file, bytes)?;
        if durable { file.sync_all() } else { Ok(()) }
    });
    // Half a file only takes room on a disk that has none.
    if written.is_err() {
        let _ = std::fs::remove_file(&tmp);
    }
    written?;
    std::fs::rename(&tmp, path)
}

fn private_write_options() -> std::fs::OpenOptions {
    let mut options = std::fs::OpenOptions::new();
    options.write(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600);
    }
    options
}

#[cfg(test)]
#[path = "store_tests.rs"]
mod tests;
