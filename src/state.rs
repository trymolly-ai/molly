//! Central application state for Molly (routes, settings, overlays, composer, threads,
//! projects, detected providers, workspace tools, and toasts).
//! Zero mock data in default state—every project, chat, and task is user-created.

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};

use rune::TextEdit;
use rune_kit::shell::PaneState;
use serde::{Deserialize, Serialize};

use crate::agent::{self, models::ModelOption};
pub use crate::just_now::{Gone, JustNow};
use crate::store::Store;
use crate::thread::{Item, NoticeAction};
pub use crate::thread::{Thread, ThreadStatus};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Route {
    Chat,
    PullRequests,
    Settings(SettingsSection),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SettingsSection {
    General,
    Appearance,
    Chats,
    Shortcuts,
    Providers,
    Mcp,
    Models,
    Worktrees,
    Archived,
    BringIn,
}

impl SettingsSection {
    /// The pages the sidebar lists.
    pub const PAGES: &'static [SettingsSection] = &[
        SettingsSection::General,
        SettingsSection::Appearance,
        SettingsSection::Chats,
        SettingsSection::Providers,
        SettingsSection::Shortcuts,
    ];

    /// Every page, each one followed by those that open from it ([`Self::home`]).
    pub const ALL: &'static [SettingsSection] = &[
        SettingsSection::General,
        SettingsSection::Appearance,
        SettingsSection::Chats,
        SettingsSection::BringIn,
        SettingsSection::Worktrees,
        SettingsSection::Archived,
        SettingsSection::Providers,
        SettingsSection::Models,
        SettingsSection::Mcp,
        SettingsSection::Shortcuts,
    ];

    /// The listed page a longer list opens from, or the page itself.
    pub fn home(self) -> SettingsSection {
        match self {
            SettingsSection::Models | SettingsSection::Mcp => SettingsSection::Providers,
            SettingsSection::BringIn | SettingsSection::Worktrees | SettingsSection::Archived => SettingsSection::Chats,
            page => page,
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            SettingsSection::General => "General",
            SettingsSection::Appearance => "Appearance",
            SettingsSection::Chats => "Chats",
            SettingsSection::Shortcuts => "Shortcuts",
            SettingsSection::Providers => "Agents",
            SettingsSection::Mcp => "MCP servers",
            SettingsSection::Models => "Models",
            SettingsSection::Worktrees => "Own copies",
            SettingsSection::Archived => "Archived chats",
            SettingsSection::BringIn => "Bring in chats",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum ColorMode {
    System,
    Light,
    Dark,
}

impl ColorMode {
    pub fn index(self) -> usize {
        match self {
            ColorMode::System => 0,
            ColorMode::Light => 1,
            ColorMode::Dark => 2,
        }
    }

    pub fn from_index(i: usize) -> ColorMode {
        match i {
            1 => ColorMode::Light,
            2 => ColorMode::Dark,
            _ => ColorMode::System,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum EnvMode {
    Local,
    Worktree,
}

impl EnvMode {
    pub fn label(self) -> &'static str {
        match self {
            EnvMode::Local => "Project folder",
            EnvMode::Worktree => "Own copy",
        }
    }

    pub fn description(self) -> &'static str {
        match self {
            EnvMode::Local => "Works on the files themselves",
            EnvMode::Worktree => "Its own folder and Git branch (a worktree), so chats don’t change each other’s files",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum InteractionMode {
    Chat,
    Plan,
}

impl InteractionMode {
    pub fn label(self) -> &'static str {
        match self {
            InteractionMode::Chat => "Chat",
            InteractionMode::Plan => "Plan",
        }
    }

    pub fn toggle(self) -> InteractionMode {
        match self {
            InteractionMode::Chat => InteractionMode::Plan,
            InteractionMode::Plan => InteractionMode::Chat,
        }
    }
}

impl Molly {
    /// The next mode: the agent's own, in its order, when the chat has them; else Chat ↔ Plan.
    pub fn next_mode(&mut self) {
        let mut name = self.mode.toggle().label().to_owned();
        let own = self
            .current_thread()
            .filter(|t| !crate::agent::composer_drives_mode(&t.provider))
            .and_then(|t| t.control(crate::thread::ControlKind::Mode).map(|m| (t.id, m)))
            .and_then(|(tid, m)| {
                let i = m.choices.iter().position(|c| c.value == m.current)?;
                let next = m.choices.get((i + 1) % m.choices.len())?;
                name.clone_from(&next.name);
                Some((tid, m.id.clone(), next.value.clone()))
            });
        match own {
            Some((tid, id, value)) => self.set_agent_control(tid, &id, &value),
            None => self.mode = self.mode.toggle(),
        }
        self.say(format!("{name} mode"));
    }
}

/// From the most careful to the least.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
pub enum Permission {
    Supervised,
    AcceptEdits,
    /// Claude Code's own mode: it checks each action. Runs as Supervised where a model lacks it
    /// (`Molly::permission_for`).
    Auto,
    FullAccess,
}

impl Permission {
    pub const ALL: &'static [Permission] =
        &[Permission::Supervised, Permission::AcceptEdits, Permission::Auto, Permission::FullAccess];

    pub fn label(self) -> &'static str {
        match self {
            Permission::Supervised => "Asks first",
            Permission::AcceptEdits => "Asks for commands",
            Permission::Auto => "Claude checks",
            Permission::FullAccess => "Never asks",
        }
    }

    pub fn description(self) -> &'static str {
        match self {
            Permission::Supervised => "Ask before editing files or running commands",
            Permission::AcceptEdits => "Apply edits automatically, ask before commands",
            Permission::Auto => "Claude checks each action itself and blocks risky ones",
            Permission::FullAccess => "Run edits and commands without asking",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum RailTab {
    Changes,
    Browser,
    Files,
    Terminal,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum PrFilter {
    All,
    ReviewRequested,
    Assigned,
    Created,
}

impl PrFilter {
    pub fn label(self) -> &'static str {
        match self {
            PrFilter::All => "All",
            PrFilter::ReviewRequested => "Needs review",
            PrFilter::Assigned => "Assigned",
            PrFilter::Created => "Created",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum ChatSort {
    RecentlyActive,
    NewestFirst,
}

impl ChatSort {
    pub fn label(self) -> &'static str {
        match self {
            ChatSort::RecentlyActive => "Recently active",
            ChatSort::NewestFirst => "Newest first",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ComposerMenuKind {
    Model,
    Reasoning,
    /// How the agent works: Molly's Chat and Plan, or the agent's own modes when it has them.
    Mode,
    Environment,
    Permission,
    /// The plus: attach a file, and what else can be switched on for the next message.
    Add,
    /// The chat's drafts, behind their count.
    Drafts,
    /// A tile in the box, opened to read and edit it.
    Chip(ChipRef),
}

/// Which chip above the composer is open: a piece of page context or an attached file, by
/// its place in the strip.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ChipRef {
    Context(usize),
    File(usize),
    /// Context that went with the open chat's message at `item`, to look at.
    Sent {
        item: usize,
        n: usize,
    },
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Overlay {
    AddAccount(&'static str),
    /// Setting up an agent from a chat box with nobody to send to (`onboarding/sheet.rs`), and
    /// whether that box's message goes with its last key.
    Agents {
        send: bool,
    },
    CommandPalette,
    Workflows,
    EditWorkflow(usize),
    RemoveWorkflow(usize),
    ComposerMenu(ComposerMenuKind),
    /// The other ways to answer what an agent asks (`pages/choices.rs`).
    Answers(crate::pages::choices::At),
    ThreadMenu,
    /// What else there is for the one file the panel shows, and the way to its other tools.
    FileMenu,
    PrActions,
    SidebarSortMenu,
    /// Add project: Open folder or Clone from GitHub, anchored to the control (by key) that opened it.
    AddProjectMenu(&'static str),
    ChangesScope,
    /// Sign in to GitHub (`github_sign_in.rs`).
    GitHubSignIn,
    /// Create pull request (`pr_create.rs`).
    CreatePr,
    /// Put a project on GitHub (`put_on_github.rs`).
    PutOnGitHub,
    /// The files in Changes, to go to one.
    ChangedFiles,
    /// How the open pull request merges.
    MergeMethod,
    /// A setting's values, from its row in Settings (`pages/settings/choice.rs`).
    SettingMenu(crate::pages::settings::Choice),
    WhenAgentsAskMenu,
    /// One of Customize background's menus (`pages/backdrop_preview.rs`).
    BackdropMenu(crate::backdrop::Choice),
    HelpMenu,
    ConfirmDelete(usize),
    /// Archiving `Molly::archive_pending` (`chat_org::request_archive`).
    ConfirmArchive,
    /// Quitting while the last changes can't be saved (`Molly::may_quit`).
    ConfirmQuit,
    ConfirmRemoveWorktree(usize),
    /// Before an agent first runs in a folder (`trust.rs`).
    TrustFolder,
    /// What goes in the commit being written in the head of Changes (`git_actions.rs`).
    CommitFiles,
    /// A sidebar row's right-click menu, at `Molly::menu_at` (`overlays/row_menus.rs`).
    RowMenu(crate::row_actions::RowTarget),
    /// What the board's plus adds, the chats it can show, and the menu at `Molly::menu_at` for
    /// what was right-clicked there (`overlays/board_menus.rs`).
    BoardAdd,
    BoardChats,
    BoardMenu,
    /// How far the board is zoomed, and how what's selected on it looks.
    BoardZoom,
    BoardStyle,
    /// A design's size and its page's own values.
    BoardAdjust,
    /// The colour of the element picked in a design, the rest of how it looks, and what can be
    /// done with it whole.
    BoardColor,
    BoardLook,
    BoardPart,
    /// The pages a design showed before.
    BoardVersions,
    /// What only a design has.
    BoardMore,
    /// Snooze times for a chat (and the chats selected with it), at `Molly::menu_at`.
    /// How long to snooze a chat, where its menu was.
    SnoozeMenu(usize),
    HeaderSnoozeMenu(usize),
    /// Deleting the chats selected with this one.
    ConfirmDeleteChats(usize),
    ConfirmRemoveProject(usize),
    /// A check's CI log (`pr_detail::CiLog`).
    CiLog,
    /// Clone a GitHub repository into a local folder and open it as a project (`overlays/clone_repo.rs`).
    CloneRepo,
    /// A newer Molly: its download, and Install and restart (`overlays/update.rs`).
    Update,
    /// Choosing a profile picture, anchored to the picture (by key) that opened it
    /// (`overlays/profile_picture.rs`).
    ProfilePicture(&'static str),
}

const NO_FOLDER_PICKER: &str = "Couldn’t show the folder picker";

pub struct Toast {
    pub message: String,
    /// The toast offers Undo for the last undoable change (`chat_org.rs`).
    pub undo: bool,
    /// The chat this toast is about (a chat off screen finished or needs you).
    pub open_chat: Option<usize>,
    /// The toast's own next step beside Dismiss.
    pub offer: Option<ToastOffer>,
}

/// A toast's own next step (`overlays/toast.rs`).
#[derive(Clone, Debug, PartialEq)]
pub enum ToastOffer {
    /// Molly quit unexpectedly last time: Show crash log (the newest log) and Report a problem.
    Crash(Option<PathBuf>),
    /// A newer release is out: View update opens the update window.
    ViewUpdate,
    /// The update downloaded: Install opens the update window, which restarts only when asked.
    InstallUpdate,
    /// The update check failed: Try again.
    RetryUpdate,
}

pub struct TreeNode {
    /// Bit d means the branch at depth d continues past this subtree.
    pub following: u16,
    pub name: String,
    pub path: String,
    pub depth: usize,
    pub is_dir: bool,
    pub expanded: bool,
    /// A row that says why an open folder shows nothing ("Empty folder"): not a file, nothing
    /// to open.
    pub note: Option<&'static str>,
}

// The virtual list can start mid-branch. Cache sibling continuations once per tree update.
fn mark_tree_branches(rows: &mut [TreeNode]) {
    let mut following = 0;
    for row in rows.iter_mut().rev() {
        let bit = 1u16 << row.depth;
        following &= bit | (bit - 1);
        row.following = following;
        following |= bit;
    }
}

pub struct ProviderInfo {
    pub id: &'static str,
    pub name: &'static str,
    pub binary: &'static str,
    /// Where the binary was found (`PATH`, then the usual install folders).
    pub path: Option<PathBuf>,
    pub installed: bool,
    pub enabled: bool,
    /// Turned off in an earlier run but not found yet (it may be on the login shell's `PATH`,
    /// read later): it stays off once found.
    pub off_when_found: bool,
}

/// One agent account: a label and the config folder its sign-in lives in (`accounts.rs`).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Account {
    pub id: String,
    pub label: String,
    pub dir: String,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum SendShortcut {
    #[default]
    EnterSends,
    CmdEnterSends,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum FollowupBehavior {
    #[default]
    Queue,
    Steer,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
pub enum Contrast {
    #[default]
    Standard,
    High,
    Maximum,
}

/// The colours a changed line is drawn in. Green and red look alike to many color-blind people;
/// blue and orange don't.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum ChangedLines {
    #[default]
    GreenRed,
    BlueOrange,
}

impl Contrast {
    pub(crate) const OPTIONS: [Self; 3] = [Self::Standard, Self::High, Self::Maximum];

    pub(crate) fn label(self) -> &'static str {
        match self {
            Self::Standard => "Standard",
            Self::High => "High",
            Self::Maximum => "Maximum",
        }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum GlassOpacity {
    Low,
    #[default]
    Standard,
    High,
    Opaque,
}

impl GlassOpacity {
    pub(crate) const OPTIONS: [Self; 4] = [Self::Low, Self::Standard, Self::High, Self::Opaque];

    pub(crate) fn label(self) -> &'static str {
        match self {
            Self::Low => "Low",
            Self::Standard => "Standard",
            Self::High => "High",
            Self::Opaque => "Opaque",
        }
    }
}

impl FollowupBehavior {
    pub fn label(self) -> &'static str {
        match self {
            Self::Queue => "Wait their turn",
            Self::Steer => "Go in right away",
        }
    }

    pub(crate) fn opposite(self) -> Self {
        match self {
            Self::Queue => Self::Steer,
            Self::Steer => Self::Queue,
        }
    }
}

/// Interactive settings, saved with the workspace. Older keys are ignored on load.
#[derive(Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct SettingsState {
    pub color_mode: ColorMode,
    pub contrast: Contrast,
    pub changed_lines: ChangedLines,
    pub interface_scale: Option<u16>,
    pub glass_opacity: GlassOpacity,
    /// The one theme of older saves (`Molly::adopt_single_theme`).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub active_theme: Option<String>,
    /// The downloaded theme of the light and of the dark mode, by id. Molly's own where there's none.
    pub themes: [Option<String>; 2],
    pub send_shortcut: SendShortcut,
    /// The shortcuts changed in Settings (`keymap.rs`).
    pub keys: crate::keymap::Keymap,
    pub followup_behavior: FollowupBehavior,
    /// Every chat a usage limit stops waits for the reset and goes on by itself (`limits.rs`).
    pub resume_after_limit: bool,
    pub resize_image_attachments: bool,
    pub rich_text_composer: bool,
    /// Agents can make designs on the board, asked for with `/design` (`skills::DESIGN`).
    pub design: bool,
    /// The window ground shows a blurred view of the desktop (`glass.rs`), where the system can.
    pub glass: bool,
    /// Windows show macOS's close, minimise and zoom buttons (`window_buttons.rs`).
    pub window_buttons: bool,
    pub default_env: EnvMode,
    pub open_links_in_molly: bool,
    pub activity_toasts: bool,
    pub download_updates: bool,
    pub assistant_streaming: bool,
    pub provider_update_checks: bool,
    pub diff_line_wrap: bool,
    /// A commit is pushed too.
    pub push_after_commit: bool,
    pub confirm_delete: bool,
    pub confirm_archive: bool,
    pub use_24h_time: bool,
    /// Email addresses are blurred until they're pressed (`streamer.rs`).
    pub streamer_mode: bool,
    /// The step the first run is on (`onboarding.rs`); `None` once it's done, and for every
    /// workspace from before it.
    #[serde(default, deserialize_with = "crate::onboarding::saved")]
    pub onboarding: Option<crate::onboarding::Step>,
    /// The profile picture (`profile_picture.rs`).
    #[serde(default, deserialize_with = "crate::profile_picture::saved")]
    pub profile_picture: crate::profile_picture::Picture,
    /// Binaries the person picked for agents, by agent id; used instead of the one found.
    pub provider_paths: std::collections::BTreeMap<String, String>,
    /// Per-agent config folder for a second account (`accounts.rs`); empty is its own.
    /// Kept only to move older saves into `provider_accounts`.
    #[serde(default)]
    pub provider_account_dirs: std::collections::BTreeMap<String, String>,
    /// The labelled accounts each agent can run as (`accounts.rs`).
    #[serde(default)]
    pub provider_accounts: std::collections::BTreeMap<String, Vec<Account>>,
    /// The account each agent runs as, by account id; absent is its own default.
    #[serde(default)]
    pub active_account: std::collections::BTreeMap<String, String>,
    /// Extra environment each agent runs with (API keys, base URLs), by agent id.
    #[serde(default)]
    pub provider_env: std::collections::BTreeMap<String, Vec<(String, String)>>,
    /// Codex reasoning summaries: `auto`, `concise`, `detailed` or `none`.
    pub codex_summary: String,
    /// Codex answer length (`low`, `medium`, `high`); empty leaves it to Codex.
    pub codex_verbosity: String,
    /// Codex web search (`disabled`, `cached`, `indexed`, `live`); empty leaves it to Codex.
    pub codex_web_search: String,
    /// Tokens a chat may fill before its agent summarizes it, by `provider:model`; a model
    /// with none is on Auto.
    #[serde(default)]
    pub context_limits: std::collections::BTreeMap<String, u64>,
    /// One limit for every Codex model, as Molly kept it before. Only read, to move it into `context_limits`.
    #[serde(skip_serializing)]
    pub codex_auto_compact: Option<u64>,
    pub codex_tiers: std::collections::BTreeMap<String, String>,
    /// Models kept at the top of the picker, by `provider:model`.
    #[serde(default)]
    pub pinned_models: Vec<String>,
    /// Default parent folder for repositories cloned from GitHub (`github_clone.rs`).
    #[serde(default)]
    pub clone_dir: String,
    /// The picture behind the chat and how it's drawn (`backdrop.rs`).
    #[serde(default)]
    pub backdrop: crate::backdrop::Settings,
    /// Each theme's prepared picture for `backdrop`, light then dark, kept across launches so
    /// the background draws on the first frame.
    #[serde(default)]
    pub backdrop_prepared: [Option<crate::backdrop::Prepared>; 2],
}

impl Default for SettingsState {
    fn default() -> Self {
        Self {
            color_mode: ColorMode::System,
            contrast: Contrast::default(),
            changed_lines: ChangedLines::default(),
            interface_scale: None,
            glass_opacity: GlassOpacity::default(),
            active_theme: None,
            themes: [None, None],
            send_shortcut: SendShortcut::default(),
            keys: Default::default(),
            followup_behavior: FollowupBehavior::default(),
            resume_after_limit: false,
            resize_image_attachments: true,
            rich_text_composer: false,
            design: false,
            glass: true,
            window_buttons: true,
            default_env: EnvMode::Local,
            open_links_in_molly: false,
            activity_toasts: true,
            download_updates: true,
            assistant_streaming: true,
            provider_update_checks: true,
            diff_line_wrap: false,
            push_after_commit: false,
            confirm_delete: true,
            confirm_archive: false,
            use_24h_time: false,
            streamer_mode: true,
            onboarding: None,
            profile_picture: Default::default(),
            provider_paths: Default::default(),
            provider_account_dirs: Default::default(),
            provider_accounts: Default::default(),
            active_account: Default::default(),
            provider_env: Default::default(),
            codex_summary: "auto".to_owned(),
            codex_verbosity: String::new(),
            codex_web_search: String::new(),
            context_limits: Default::default(),
            codex_auto_compact: None,
            codex_tiers: Default::default(),
            pinned_models: Vec::new(),
            clone_dir: String::new(),
            backdrop: Default::default(),
            backdrop_prepared: [None, None],
        }
    }
}

#[derive(Serialize, Deserialize)]
pub struct Project {
    pub id: usize,
    pub name: String,
    pub path: String,
}

pub(crate) fn detect_providers() -> Vec<ProviderInfo> {
    providers(agent::tool_finder())
}

fn providers(find_binary: impl Fn(&str) -> Option<PathBuf>) -> Vec<ProviderInfo> {
    agent::PROVIDERS
        .iter()
        .map(|spec| {
            let path = find_binary(spec.binary);
            let installed = path.is_some();
            ProviderInfo {
                id: spec.id,
                name: spec.name,
                binary: spec.binary,
                path,
                installed,
                enabled: installed,
                off_when_found: false,
            }
        })
        .collect()
}

/// Folders and files the tree and file index leave out: VCS data, build output, OS litter.
pub fn hidden_from_tree(name: &str) -> bool {
    matches!(name, ".git" | "target" | "node_modules" | ".DS_Store")
}

/// Most rows the tree holds (a huge expanded folder stops here).
pub const TREE_LIMIT: usize = 2000;

fn collect_tree(
    dir: &Path,
    depth: usize,
    expanded: &HashSet<String>,
    out: &mut Vec<TreeNode>,
    issue: &mut Option<&'static str>,
) {
    if depth > 12 {
        *issue = Some("This folder goes deeper than Molly shows. Search to find the rest.");
        return;
    }
    // An open folder that shows nothing says so under it, instead of looking like it didn't open.
    let note = |out: &mut Vec<TreeNode>, why: &'static str| {
        out.push(TreeNode {
            following: 0,
            name: why.to_owned(),
            path: format!("{}\0{why}", dir.display()),
            depth,
            is_dir: false,
            expanded: false,
            note: Some(why),
        })
    };
    let Ok(rd) = std::fs::read_dir(dir) else {
        if depth == 0 {
            *issue = Some("Can’t read this folder. Check its location and permissions.");
        } else {
            note(out, "Can’t open this folder");
        }
        return;
    };
    let mut items: Vec<(String, PathBuf, bool)> = rd
        .flatten()
        .filter_map(|e| {
            let name = e.file_name().to_string_lossy().into_owned();
            if hidden_from_tree(&name) {
                return None;
            }
            let p = e.path();
            let is_dir = e.file_type().map_or_else(|_| p.is_dir(), |ty| ty.is_dir() || (ty.is_symlink() && p.is_dir()));
            Some((name, p, is_dir))
        })
        .collect();
    items.sort_by_cached_key(|(name, _, folder)| (!*folder, name.to_lowercase()));
    if items.is_empty() && depth > 0 {
        note(out, "Empty folder");
    }
    for (name, p, is_dir) in items {
        if out.len() >= TREE_LIMIT {
            break;
        }
        let path_str = p.to_string_lossy().into_owned();
        let is_exp = is_dir && expanded.contains(&path_str);
        out.push(TreeNode { following: 0, name, path: path_str.clone(), depth, is_dir, expanded: is_exp, note: None });
        if is_exp {
            collect_tree(&p, depth + 1, expanded, out, issue);
        }
    }
}

/// How far the words that began a chat are on their way out of the box.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Leaving {
    Sent,
    /// The page they move across is being made, which can take a slow computer longer than the move.
    Drawing(f64),
    Moving(f64),
}

/// What the page and the keyboard were on when the shortcuts were asked for.
struct ShortcutsFrom {
    route: Route,
    writing: bool,
    sidebar: bool,
}

pub struct Molly {
    pub route: Route,
    pub last_non_settings_route: Route,
    /// The settings page showing was opened from the app, not from another settings page.
    pub settings_direct: bool,
    /// Where the shortcuts were asked for, to go back to.
    shortcuts_from: Option<ShortcutsFrom>,
    pub sidebar: PaneState,
    pub viewport: std::cell::Cell<(f32, f32)>,
    /// The computer's own settings ask every app for more contrast.
    pub(crate) system_contrast: std::cell::Cell<bool>,
    /// Each window's top line, and the buttons it makes room for (`window_buttons.rs`).
    pub window_buttons: crate::window_buttons::WindowButtons,
    /// Reduce motion as the last frame saw it, for the background's clock (`backdrop.rs`).
    pub reduced_motion_seen: std::cell::Cell<bool>,
    pub streamer: crate::streamer::Streamer,
    /// The chat background's moving parts (`backdrop.rs::Live`).
    pub backdrop_live: crate::backdrop::Live,
    /// Customize background, while it's open (`pages/backdrop_preview.rs`).
    pub backdrop_preview: Option<crate::pages::backdrop_preview::Preview>,
    // A narrow window has its own visibility choice. Never persist it over the desktop preference.
    pub compact_sidebar: std::cell::Cell<Option<bool>>,
    pub rail: PaneState,
    /// The rail was just opened or shut with its key, and the pointer still rests there.
    pub rail_pressed: bool,
    /// Key of the pane resize handle currently being dragged, if any.
    pub resizing: Option<String>,
    pub rail_tab: RailTab,
    pub overlay: Option<Overlay>,
    #[cfg(target_os = "linux")]
    pub native_popup: Option<(Option<String>, rune::PopupMenuRequest)>,
    pub toast: Option<Toast>,
    pub alerts: crate::alerts::Alerts,
    pub copy_back: crate::copy_back::CopyBack,
    /// Words picked in a chat, to ask about (`ask_words.rs`).
    pub picked: Option<crate::ask_words::Picked>,
    pub settings: SettingsState,
    pub profile_name: TextEdit,
    pub settings_search: TextEdit,
    pub search: crate::transcript::Search,
    pub palette_query: TextEdit,
    /// The palette row Up/Down highlight and Enter runs, counted over its runnable rows.
    pub palette_sel: usize,
    /// The row an arrow went to, by its key: it stays the one as others move around it.
    pub palette_on: Option<String>,
    /// Local filters stay separate from the sidebar search.
    pub settings_shortcuts_query: TextEdit,
    /// The shortcut in Settings waiting for its new keys (`keymap.rs`).
    pub changing_keys: Option<crate::keymap::Changing>,
    pub settings_models_query: TextEdit,
    pub model_groups: HashSet<&'static str>,
    pub settings_archive_query: TextEdit,
    /// Bringing in chats from Claude Code and Codex (`bring_in/`).
    pub bring_in: crate::bring_in::BringIn,
    pub pr_search: TextEdit,
    pub pr_filter: PrFilter,
    /// Pull requests read with `gh`, per project and filter.
    pub prs: crate::pull_requests::PrState,
    /// The pull request open on the page, and every one read so far (`pr_detail.rs`).
    pub pr_detail: crate::pr_detail::DetailState,
    pub expanded_workflow: Option<usize>,
    pub workflow_editor: crate::workflow::Editor,
    /// Unsaved edits of other chats' workflows, by chat.
    pub workflow_drafts: std::collections::HashMap<usize, crate::workflow::Editor>,
    /// Legacy schedules stay inert and round-trip unchanged.
    pub saved_tasks: Vec<serde_json::Value>,
    pub next_task_id: usize,
    /// "Open folder" was asked for; `poll` shows the system folder picker.
    pub pick_folder: bool,
    pub projects: Vec<Project>,
    pub removed_projects: Vec<Project>,
    /// Which projects' folders are away with their drive (`project_folders.rs`).
    pub project_folders: crate::project_folders::ProjectFolders,
    pub active_project: Option<usize>,
    pub next_project_id: usize,
    pub threads: Vec<Thread>,
    pub active_thread: Option<usize>,
    /// The chat a message just began, which comes in with a motion of its own, and the frame time
    /// from when that shows.
    pub begun: Option<(usize, Option<f64>)>,
    /// The chat in `begun` was split off another, so nothing of it was on the page before.
    pub forked: bool,
    /// The words that began it, while they're on their way out of the box.
    pub leaving: Option<Leaving>,
    pub next_thread_id: usize,
    pub chat_sort: ChatSort,
    pub chat_pinned_only: bool,
    pub renaming_thread: Option<usize>,
    /// A control to focus once it's on screen (`poll`): the rename field as it opens.
    pub pending_focus: Option<&'static str>,
    /// What takes the place of the button just pressed. It's brought in view, and only the keyboard
    /// goes on to it (`poll`): left alone it would land on the next row, whose own button would
    /// answer the next Enter.
    pub next_focus: Option<String>,
    /// Whether the last key pressed was Tab, and whether it brought the keyboard to the message box:
    /// then ⇧Tab goes back from an empty one instead of turning Plan on.
    pub tab_pressed: bool,
    pub tabbed_to_box: bool,
    /// Chats chosen with ⌘-click or ⇧-click, and the last one clicked (`chat_org.rs`).
    pub selected_chats: std::collections::BTreeSet<usize>,
    pub select_anchor: Option<usize>,
    /// Changes ⌘Z can take back, latest last.
    pub undo_stack: Vec<crate::chat_org::Undo>,
    /// Chats whose title is being written (`titles.rs`).
    pub titling: std::collections::HashSet<usize>,
    /// Whether the sidebar's Snoozed and Settled lists are open.
    pub show_snoozed: bool,
    pub show_settled: bool,
    /// Projects whose chats are folded away in the sidebar.
    pub collapsed_projects: HashSet<usize>,
    /// Each project's own logo once looked for (`project_icon.rs`); `None` is no logo.
    pub project_icons: HashMap<usize, Option<String>>,
    pub project_icon_asked: HashSet<usize>,
    /// The branch each project's folder is on, reread with its folder check (`project_folders.rs`).
    pub project_branches: HashMap<usize, String>,
    /// Chats whose rows are in sight in the sidebar, as last drawn (`sidebar::out_of_sight`).
    pub chat_rows_seen: HashSet<usize>,
    /// The loading logo of each project that has one, kept so its decode isn't dropped, and the
    /// ones that finished (`project_icon.rs`).
    pub project_icon_images: HashMap<usize, rune::Image>,
    pub project_icon_ready: HashSet<usize>,
    /// Chats whose subagent chats are shown under them in the sidebar (this session only).
    pub expanded_chats: HashSet<usize>,
    /// Where the open right-click menu was asked for, in window points.
    pub menu_at: (f32, f32),
    /// Text going to the clipboard on the next `poll`.
    pub pending_copy: Option<String>,
    /// A picture going there the same way.
    pub pending_picture: Option<rune::ClipboardImage>,
    /// The chat whose transcript is scrolled up from its latest message (shows Jump to latest).
    pub timeline_scrolled_up: Option<usize>,
    /// A chat and how many of its items were there when its end, or its last answer, was last on the page.
    pub timeline_read: std::cell::Cell<(usize, usize)>,
    /// Where chats were left (`pages/resume.rs`).
    pub resume: crate::pages::resume::Resume,
    /// The rows of a long chat that are on the page (`pages/place.rs`).
    pub rows_seen: Option<(usize, std::ops::Range<usize>)>,
    /// Finding words in a chat (`pages/find.rs`).
    pub find: Option<crate::pages::find::Find>,
    /// The chat's menu asked for the field.
    pub find_asked: bool,
    /// The line beside a chat that the pointer is on (`pages/place.rs`).
    pub line_pointed: Option<(usize, usize)>,
    /// The bright line beside a chat: the chat, and the line it's drawn on.
    pub line_here: Option<(usize, usize)>,
    /// How the work in the chats on screen shows as it goes on.
    pub trail: crate::pages::trail::Shown,
    /// What the strips over chat boxes last showed (`pages::progress`).
    pub progress: crate::pages::progress::Shown,
    /// The window is too narrow for both, so the open workspace tools lie over the chat.
    pub rail_over_chat: std::cell::Cell<bool>,
    /// Whether the window has room for the tools beside the chat, as it was last drawn.
    pub rail_fits: std::cell::Cell<bool>,
    /// How the tools stand to that room (`shell.rs`, `keep_rail_beside`).
    pub rail_place: crate::shell::RailPlace,
    /// Web links a background job opened, routed by `open_link` on the next `poll`.
    pub pending_links: Vec<String>,
    /// The chats the archive confirmation is asking about.
    pub archive_pending: Vec<usize>,
    /// The project being renamed on its sidebar row, and the field's text.
    pub renaming_project: Option<usize>,
    pub project_rename: TextEdit,
    pub rename_input: TextEdit,
    pub composer: TextEdit,
    /// The note field of the open context chip.
    pub chip_note: TextEdit,
    /// The highlighted row of the `/` command list and of the `@` file list.
    pub command_sel: usize,
    pub mention_sel: usize,
    /// Esc closed the `/` or `@` list; typing opens it again.
    pub command_off: bool,
    pub mention_off: bool,
    /// The skills and custom commands the `/` list offers beside the agent's own.
    pub skills: crate::skills::Book,
    /// Files going out with the next message.
    pub composer_files: Vec<crate::thread::Attachment>,
    /// Pictures still being prepared for the draft in the box (`Draft::preparing`).
    pub(crate) preparing_attachments: Vec<uuid::Uuid>,
    pub missing_attachments: HashSet<String>,
    /// Pictures let go of, each with the first full save made since. Until that's on disk, a failed
    /// save can bring back what had them. None while that save is still to come (`drafts.rs`).
    pub(crate) discarded: HashMap<String, Option<u64>>,
    /// Parts of web pages going out with the next message, as chips.
    pub composer_context: Vec<crate::thread::ContextRef>,
    /// The chat whose draft the composer holds (`None`: a new chat); see `drafts.rs`.
    pub draft_thread: Option<usize>,
    /// Other chats' unsent drafts.
    pub drafts: HashMap<Option<usize>, crate::drafts::Draft>,
    /// The drafts waiting on either side of each chat's box.
    pub(crate) shelves: HashMap<Option<usize>, crate::drafts::Shelf>,
    /// The new chat's board, until its first message makes the chat (`board/mod.rs`).
    pub new_board: crate::board::model::Board,
    /// Each board's view, selection and Undo while Molly runs.
    pub(crate) boards: HashMap<crate::board::BoardKey, crate::board::BoardUi>,
    /// Which of the files on boards are there (`board/cards/files.rs`).
    pub(crate) board_files: crate::board::cards::files::Disk,
    /// What was last copied from a board: its words as the clipboard has them, and the cards.
    pub(crate) board_clip: Option<(String, Vec<crate::board::model::Card>, crate::board::BoardKey)>,
    /// How far down the board on screen the chat box begins, once it's laid out there.
    pub(crate) board_clear: Option<f32>,
    /// A file drag is over the composer.
    pub composer_drop_hover: bool,
    pub(crate) tiles: crate::pages::attachments::Tiles,
    pub(crate) send_hold: crate::pages::send_button::Hold,
    pub env_mode: EnvMode,
    pub mode: InteractionMode,
    /// When agents ask, in chats yet to start (`asks.rs`).
    pub permission: Permission,
    /// Picked on New chat, for the chat about to start.
    pub(crate) new_chat_asks: Option<Permission>,
    pub selected_model: Option<String>,
    pub selected_model_provider: Option<String>,
    /// The model that names chats (Regenerate title); `None` uses each chat's own model.
    pub title_model: Option<String>,
    pub title_model_provider: Option<String>,
    /// Points at the model picker after a sign-in, until dismissed.
    pub model_hint: bool,
    pub models: Vec<ModelOption>,
    /// Agents whose own model list replaced Molly's fallback.
    pub model_probes: HashMap<&'static str, u64>,
    pub model_probe_failures: HashSet<&'static str>,
    /// Commands reported from a neutral probe, available to every project.
    pub agent_commands: HashMap<&'static str, Vec<crate::thread::SlashCommand>>,
    /// Commands reported within a project, keyed by provider and project folder.
    pub trust: crate::trust::Trust,
    pub project_commands: HashMap<&'static str, HashMap<String, Vec<crate::thread::SlashCommand>>>,
    /// Agents being asked now, and when and where each was last asked.
    pub command_probes: HashSet<&'static str>,
    /// A command list just arrived, so the menu draws again.
    pub commands_arrived: bool,
    pub command_probed: HashMap<&'static str, (std::time::Instant, String)>,
    /// When each agent's session-less check last ran: models and sign-in are
    /// read again after a while, not at every window focus.
    pub acp_probed: HashMap<&'static str, std::time::Instant>,
    pub models_reported: HashSet<&'static str>,
    /// Claude models asked how much context they hold since Molly opened.
    pub context_asked: HashSet<String>,
    /// The reasoning level asked for, as agents name it; each turn uses the nearest level the
    /// model takes (`Molly::turn_effort`).
    pub effort: String,
    pub model_search: TextEdit,
    /// How tall the model list was dragged.
    pub model_list_height: Option<f32>,
    pub picker: crate::overlays::model_picker::Picker,
    pub project_filter: TextEdit,
    pub model_cursor: Option<crate::overlays::model_picker::Spot>,
    /// Run models that have a faster speed tier on it (Claude fast mode, Codex "Fast").
    pub fast: bool,
    /// Let models that can turn thinking off think (Claude Code).
    pub thinking: bool,
    /// Run Ultracode (multi-agent workflows at any reasoning level) on models that offer it.
    pub ultracode: bool,
    /// The agent whose settings show in Settings › Agents, held steady across sign-in checks.
    pub provider_focus: Option<&'static str>,
    pub revealed_env: Option<(&'static str, String)>,
    /// The agents whose accounts and environment are open in Settings › Agents.
    pub show_pairing: bool,
    /// The part of a settings page that waits behind a press is open: what's under Molly's version
    /// on General, adding a theme on Appearance. Another page starts with it closed.
    pub settings_rest: bool,
    /// Settings › Models chooses the model for chat titles, not the one for new chats.
    pub models_for_titles: bool,
    /// The custom binary path being typed in Settings, per agent.
    pub path_edits: HashMap<&'static str, TextEdit>,
    pub account_form: crate::accounts::Form,
    pub account_login: Option<crate::accounts::Login>,
    /// The account being renamed, and its name field.
    pub renaming_account: Option<(String, TextEdit)>,
    /// The variable name and value being typed for an agent, per agent.
    pub env_edits: HashMap<&'static str, (TextEdit, TextEdit)>,
    /// The agent whose variable form was given a name no variable can have.
    pub env_refused: Option<&'static str>,
    // Workspace rail: Changes, Files, Browser, Terminal
    pub rail_branch: String,
    /// The Changes tab's diffs, one per changed file.
    pub rail_diffs: rune_kit::diff::DiffState,
    /// The files in Changes ticked as read.
    pub reviewed: crate::reviewed::Reviewed,
    /// A comment being written on lines of the Changes diff.
    pub diff_note: Option<crate::rail::DiffNote>,
    /// The file viewer's line layout, for the comment `+` on its numbers (`files_note.rs`).
    pub files_diff: rune_kit::diff::DiffState,
    /// The line (from 0) under the pointer in the file viewer, and a comment being written.
    pub file_note: Option<crate::files_note::FileNote>,
    /// The latest rail refresh and preview requests.
    pub rail_req: u64,
    pub rail_preview_req: u64,
    /// Changes and the Git button kept current with work outside Molly (`rail_jobs.rs`).
    pub auto_refresh: crate::rail_jobs::AutoRefresh,
    /// The Terminal tab's shells, one per workspace folder.
    pub shells: Vec<crate::terminal::Shell>,
    #[cfg(unix)]
    pub(crate) terminal_stops: Vec<std::sync::mpsc::Receiver<()>>,
    /// Each folder's terminal tab on screen.
    pub term_active: HashMap<String, u64>,
    /// The rail tab last scrolled into view in its strip.
    pub tab_revealed: Option<String>,
    /// Folders whose first terminal has started (closing every tab then leaves it closed).
    pub term_started: HashSet<String>,
    pub next_shell_id: u64,
    pub term_focused: bool,
    /// Bumped whenever a shell's screen changes, so the view draws it again.
    pub term_epoch: u64,
    /// Text a terminal program asked to copy (OSC 52), copied on the next poll.
    pub term_clipboard: Option<String>,
    /// The folder whose shell failed to start, and why.
    pub term_error: Option<(String, String)>,
    /// The terminal's grid as last laid out, and the theme it was drawn in.
    pub term_fit: std::cell::Cell<Option<crate::terminal::Fit>>,
    pub term_dark: std::cell::Cell<bool>,
    /// Wheel travel not yet a whole line.
    pub term_scroll: f32,
    /// A press is held on the terminal (so a move is a drag, not just motion).
    pub term_dragging: bool,
    pub diff_find: crate::diff_find::DiffFind,
    /// Find over the terminal tab on screen: its field, whether the bar shows, and the next
    /// match to visit.
    pub term_find: TextEdit,
    pub term_find_open: bool,
    pub term_find_at: usize,
    /// External control of the terminal from `molly terminal ...` (`terminal_control.rs`).
    pub term_control: Option<crate::terminal_control::Control>,
    /// The link field above the composer, while it's open, and when links are next reread.
    pub linking: bool,
    pub link_input: TextEdit,
    pub links_at: i64,
    pub elapsed_at: Option<i64>,
    /// When a time on a chat's row next changes.
    pub times_change: Option<i64>,
    /// When Molly last looked for chats whose limit reset, and the time it starts none before.
    pub resume_clock: (Option<i64>, i64),
    /// Subagent calls waiting on their child chat's answer, by child thread.
    pub delegated: std::collections::HashMap<usize, Vec<crate::browser_agent::Call>>,
    /// A CI log read from a pull request's check, shown in its dialog.
    pub ci_log: Option<crate::pr_detail::CiLog>,
    /// Chats opened in their own windows, by window key.
    pub detached: std::collections::HashMap<String, usize>,
    /// What each of those windows is named after, and whether its addresses were hidden then.
    pub window_titles: std::collections::HashMap<String, (String, bool)>,
    /// The main window has been asked for a transparent surface (`glass.rs`).
    pub glass_applied: bool,
    pub(crate) vsx_themes: crate::vsx_themes::Themes,
    /// The chats docked side by side in the main sheet, and a drag over them (`panes.rs`).
    pub panes: crate::panes::Panes,
    /// This Mac's identity for pairing, and the machines paired with it (`hosts.rs`).
    pub host_id: crate::hosts::HostId,
    pub hosts: Vec<crate::hosts::PairedHost>,
    /// The pairing fields in Settings: the other machine's address and the code it shows.
    pub pairing: crate::hosts::Pairing,
    pub host_address: TextEdit,
    pub host_code: TextEdit,
    /// Each detached chat window's own composer text, by window key.
    pub window_text: std::collections::HashMap<String, TextEdit>,
    /// Where the pointer is over the terminal, and the link ⌘ lights up under it.
    pub term_hover_at: Option<(f32, f32)>,
    /// The toast on screen and when it first showed (frame clock), for plain ones that leave on
    /// their own; the pointer resting on it holds it.
    pub toast_since: Option<(String, f64)>,
    pub toast_hover: bool,
    pub term_link: Option<crate::terminal::TermLink>,
    /// Display pixels per point, from the last poll.
    pub ui_scale: f32,
    pub jobs: crate::jobs::Jobs,
    pub(crate) math: rune_kit::math::Client,
    /// Decodes the pictures shown in popovers (a screenshot you marked up).
    pub images: rune::ImageCache,
    /// Pictures from files still loading, held until a view draws them (`pictures.rs`).
    pub pictures: crate::pictures::Pictures,
    /// The drawings on the boards, ready to draw.
    pub(crate) drawings: crate::board::cards::art::Drawings,
    /// The live pages on the boards (`design/`).
    pub(crate) designs: crate::design::Designs,
    /// The chat background being prepared, and why the last try failed (`backdrop.rs`).
    pub backdrop_job: crate::backdrop::Job,
    /// The settings each theme's background was last prepared from (or failed for), so an
    /// unchanged setting never prepares twice in a run.
    pub backdrop_stamps: [Option<u64>; 2],
    /// The picture shown before the latest was prepared, drawn until the new one decodes.
    pub backdrop_shown_last: [Option<crate::backdrop::Prepared>; 2],
    /// The background settings the last frame drew from (`backdrop.rs::layers`).
    pub backdrop_drawn: std::cell::RefCell<Option<crate::backdrop::Settings>>,
    /// The grips on the sidebars' seams (`grip.rs`).
    pub grips: crate::grip::Grips,
    /// The new theme opening over the old one (`theme_reveal.rs`).
    pub theme_reveal: crate::theme_reveal::ThemeReveal,
    pub chat_numbers: crate::chat_numbers::Numbers,
    pub pressed: crate::second_press::Pressed,
    /// The card open over a chat's context ring (`context_card.rs`).
    pub context_card: crate::context_card::ContextCard,
    /// The reasoning icon turning from one level into the next (`effort_glyph.rs`).
    pub effort_glyphs: crate::effort_glyph::Glyphs,
    /// Keys that answer with their own icon.
    pub morphs: crate::icon_morph::Morphs,
    /// The first run, while it's open.
    pub onboarding: crate::onboarding::Onboarding,
    /// The profile picture's picker, while it's open.
    pub picture: crate::profile_picture::Picker,
    /// What the next `poll` tells a screen reader.
    pub said: Option<String>,
    /// The page a screen reader was last told of, and whether it was a board (`tell_place`).
    place_told: Option<(Route, bool)>,
    /// The linked pull request whose failed checks are being asked to run again, by its URL.
    pub rerunning: Option<String>,
    pub browser: crate::browser::Browser,
    /// Local servers listed on the browser's start page (`dev_servers.rs`).
    pub dev_servers: crate::dev_servers::DevServers,
    /// Agent control of the browser: the bridge, consents and the running call.
    pub browser_agent: crate::browser_agent::AgentBrowser,
    pub files_filter: TextEdit,
    pub expanded_dirs: HashSet<String>,
    pub rail_tree: Vec<TreeNode>,
    pub rail_preview: Option<crate::files::Preview>,
    /// What was open beside the chat when Molly closed, until it's open again.
    pub was_beside: Option<String>,
    /// The file an answer opened the panel for, which then has the panel to itself (`file_alone`).
    pub rail_alone: Option<String>,
    /// The open file has a line a link pointed at, not yet scrolled into view.
    pub rail_reveal_line: bool,
    /// The tree beside an open file (it fills the tab when no file is open).
    pub files_tree_open: bool,
    pub browsing_compact_tree: bool,
    /// Every file under the folder in view (relative paths), for the filter.
    pub files_index: crate::files::FileIndex,
    pub files_index_req: u64,
    pub files_indexing: bool,
    pub files_index_issue: Option<&'static str>,
    pub files_watch: crate::files::FilesWatch,
    pub tree_issue: Option<&'static str>,
    tree_revision: u64,
    pub tree_read: Option<u64>,
    /// The folder in view has been read at least once.
    pub tree_known: bool,
    /// The folder the tree was last read from.
    pub rail_tree_root: Option<String>,
    pub providers: Vec<ProviderInfo>,
    /// What each agent's own status command last said about its sign-in (agent setup).
    pub agent_auth: HashMap<&'static str, crate::pages::welcome::AgentAuth>,
    /// How many times each agent was asked whether it is signed in.
    pub sign_in_checks: HashMap<&'static str, u64>,
    /// The account each agent's status command named ("Signed in as …"), by agent id.
    pub agent_accounts: HashMap<&'static str, String>,
    /// Tool rows the user expanded to read their output.
    pub expanded_tools: HashSet<String>,
    pub just_now: Vec<JustNow>,
    /// The archived chat that Settings › Archived chats has open to read.
    pub reading: Option<usize>,
    /// MCP servers passed to ACP agents' sessions.
    pub mcp_servers: Vec<crate::mcp::McpServer>,
    pub mcp_form: crate::mcp::McpForm,
    /// The add-a-server form is open.
    pub mcp_adding: bool,
    /// Forms being filled in, by `forms::draft_key`.
    pub form_drafts: HashMap<String, crate::agent::forms::FormDraft>,
    /// The request each waiting chat asks first, so a new one knows to grow in.
    pub asking: Vec<(usize, String)>,
    /// What each waiting chat asks now, by chat.
    pub asked_now: HashMap<usize, crate::pages::ask::Now>,
    /// What each chat asked, the request and which of its questions, as what's in its box was begun.
    pub written_for: HashMap<usize, Option<(String, usize)>>,
    /// Where each chat's person is in what its agent asks.
    pub asks: HashMap<usize, crate::pages::ask::View>,
    pub agents: agent::Hub,
    pub agent_watch: crate::agent_watch::AgentWatch,
    /// On-disk persistence; `None` for headless runs and tests.
    pub store: Option<Store>,
    pub legacy_import: Option<String>,
    /// A newer Molly release, offered in the sidebar footer.
    pub update: Option<crate::updates::Update>,
    pub update_download: crate::update_install::Download,
    /// Install was pressed with chats still working: the update window names them first.
    pub update_confirm: bool,
    /// The new version is in place: the next poll restarts Molly.
    pub update_relaunch: bool,
    /// The download's bytes at the last redraw.
    pub update_seen: u64,
    /// Check for updates was asked for and hasn't answered yet.
    pub update_checking: bool,
    /// The check was asked for in Settings, so its own button answers.
    pub update_asked_here: bool,
    /// How update checks ask GitHub (tests put in their own answer).
    pub update_fetch: crate::updates::Fetch,
    /// Per-turn checkpoints of chats' folders (`checkpoints.rs`).
    pub checkpoints: crate::checkpoints::Checkpoints,
    /// Worktree statuses and cleanup (`worktrees.rs`).
    pub worktrees: crate::worktrees::Worktrees,
    /// The Changes head's Git button (`git_actions.rs`).
    pub git: crate::git_actions::GitActions,
    /// The Create pull request dialog (`pr_create.rs`).
    pub pr_create: crate::pr_create::PrCreate,
    pub put_on_github: crate::put_on_github::PutOnGitHub,
    /// When the button that opens a dialog which sends to GitHub, or the dialog's own, was last pressed,
    /// by the window's clock. One lies where the other was, so a double click would send.
    pub send_pressed: Option<f64>,
    pub github_sign_in: crate::github_sign_in::SignIn,
    /// Clone from GitHub dialog state (`github_clone.rs`).
    pub clone_repo: crate::github_clone::CloneState,
    /// The packaged app's open-source licences (`licences.rs`); `None` outside `Molly.app`.
    pub notices: Option<std::path::PathBuf>,
}

impl Default for Molly {
    fn default() -> Self {
        Molly {
            route: Route::Chat,
            last_non_settings_route: Route::Chat,
            settings_direct: false,
            shortcuts_from: None,
            viewport: std::cell::Cell::default(),
            system_contrast: std::cell::Cell::default(),
            window_buttons: Default::default(),
            reduced_motion_seen: std::cell::Cell::new(false),
            streamer: Default::default(),
            backdrop_live: Default::default(),
            backdrop_preview: None,
            compact_sidebar: std::cell::Cell::new(None),
            sidebar: PaneState::new(240.0).range(crate::theme::SIDEBAR_MIN_W, crate::theme::SIDEBAR_MAX_W),
            rail: PaneState::new(520.0).range(crate::theme::RAIL_MIN_W, crate::theme::RAIL_MAX_W).collapsed(),
            rail_pressed: false,
            resizing: None,
            rail_tab: RailTab::Changes,
            overlay: None,
            #[cfg(target_os = "linux")]
            native_popup: None,
            toast: None,
            alerts: Default::default(),
            copy_back: Default::default(),
            picked: None,
            settings: SettingsState::default(),
            profile_name: TextEdit::new(""),
            settings_search: TextEdit::new(""),
            search: Default::default(),
            palette_query: TextEdit::new(""),
            palette_sel: 0,
            palette_on: None,
            settings_shortcuts_query: TextEdit::new(""),
            changing_keys: None,
            settings_models_query: TextEdit::new(""),
            model_groups: HashSet::new(),
            settings_archive_query: TextEdit::new(""),
            bring_in: Default::default(),
            pr_search: TextEdit::new(""),
            pr_filter: PrFilter::All,
            prs: Default::default(),
            pr_detail: Default::default(),
            expanded_workflow: None,
            workflow_editor: Default::default(),
            workflow_drafts: Default::default(),
            saved_tasks: Vec::new(),
            next_task_id: 1,
            pick_folder: false,
            projects: Vec::new(),
            removed_projects: Vec::new(),
            project_folders: Default::default(),
            active_project: None,
            next_project_id: 1,
            threads: Vec::new(),
            active_thread: None,
            begun: None,
            forked: false,
            leaving: None,
            next_thread_id: 1,
            chat_sort: ChatSort::RecentlyActive,
            chat_pinned_only: false,
            renaming_thread: None,
            pending_focus: None,
            next_focus: None,
            tab_pressed: false,
            tabbed_to_box: false,
            menu_at: (0.0, 0.0),
            selected_chats: Default::default(),
            select_anchor: None,
            undo_stack: Vec::new(),
            titling: Default::default(),
            show_snoozed: false,
            show_settled: false,
            collapsed_projects: HashSet::new(),
            project_icons: HashMap::new(),
            project_branches: HashMap::new(),
            chat_rows_seen: HashSet::new(),
            project_icon_asked: HashSet::new(),
            project_icon_images: HashMap::new(),
            project_icon_ready: HashSet::new(),
            expanded_chats: HashSet::new(),
            pending_copy: None,
            pending_picture: None,
            timeline_scrolled_up: None,
            timeline_read: Default::default(),
            resume: Default::default(),
            rows_seen: None,
            find: None,
            find_asked: false,
            line_pointed: None,
            line_here: None,
            trail: Default::default(),
            progress: Default::default(),
            rail_over_chat: Default::default(),
            rail_fits: std::cell::Cell::new(true),
            rail_place: Default::default(),
            pending_links: Vec::new(),
            archive_pending: Vec::new(),
            renaming_project: None,
            project_rename: TextEdit::new(""),
            rename_input: TextEdit::new(""),
            composer: TextEdit::new(""),
            chip_note: TextEdit::new(""),
            command_sel: 0,
            mention_sel: 0,
            command_off: false,
            mention_off: false,
            // Tests read no real home; their own skills are set on the state.
            skills: if cfg!(test) {
                Default::default()
            } else {
                crate::skills::Book::load(rune::dirs::home().as_deref())
            },
            composer_files: Vec::new(),
            preparing_attachments: Vec::new(),
            missing_attachments: HashSet::new(),
            discarded: HashMap::new(),
            composer_context: Vec::new(),
            draft_thread: None,
            drafts: HashMap::new(),
            shelves: HashMap::new(),
            new_board: Default::default(),
            boards: HashMap::new(),
            board_files: Default::default(),
            board_clip: None,
            board_clear: None,
            composer_drop_hover: false,
            tiles: Default::default(),
            send_hold: Default::default(),
            env_mode: EnvMode::Local,
            mode: InteractionMode::Chat,
            permission: Permission::Supervised,
            new_chat_asks: None,
            selected_model: None,
            selected_model_provider: None,
            title_model: None,
            title_model_provider: None,
            model_hint: false,
            models: agent::models::discover(rune::dirs::home().as_deref()),
            model_probes: HashMap::new(),
            model_probe_failures: HashSet::new(),
            agent_commands: HashMap::new(),
            trust: Default::default(),
            project_commands: HashMap::new(),
            command_probes: HashSet::new(),
            commands_arrived: false,
            command_probed: HashMap::new(),
            acp_probed: HashMap::new(),
            models_reported: HashSet::new(),
            context_asked: HashSet::new(),
            effort: "high".to_owned(),
            model_search: TextEdit::new(""),
            model_list_height: None,
            picker: Default::default(),
            project_filter: TextEdit::new(""),
            model_cursor: None,
            fast: false,
            thinking: true,
            ultracode: false,
            provider_focus: None,
            revealed_env: None,
            show_pairing: false,
            settings_rest: false,
            models_for_titles: false,
            path_edits: HashMap::new(),
            account_form: Default::default(),
            account_login: None,
            renaming_account: None,
            env_edits: HashMap::new(),
            env_refused: None,
            rail_branch: String::new(),
            rail_diffs: Default::default(),
            reviewed: Default::default(),
            diff_note: None,
            files_diff: Default::default(),
            file_note: None,
            rail_req: 0,
            rail_preview_req: 0,
            auto_refresh: Default::default(),
            shells: Vec::new(),
            #[cfg(unix)]
            terminal_stops: Vec::new(),
            term_active: HashMap::new(),
            tab_revealed: None,
            term_started: HashSet::new(),
            next_shell_id: 1,
            term_focused: false,
            term_epoch: 0,
            term_clipboard: None,
            term_error: None,
            term_fit: std::cell::Cell::new(None),
            term_dark: std::cell::Cell::new(false),
            term_scroll: 0.0,
            term_dragging: false,
            diff_find: Default::default(),
            term_find: TextEdit::new(""),
            term_find_open: false,
            term_find_at: 0,
            term_control: None,
            linking: false,
            link_input: TextEdit::new(""),
            links_at: 0,
            elapsed_at: None,
            times_change: None,
            resume_clock: (None, 0),
            delegated: std::collections::HashMap::new(),
            ci_log: None,
            detached: std::collections::HashMap::new(),
            window_titles: Default::default(),
            glass_applied: false,
            vsx_themes: Default::default(),
            panes: Default::default(),
            host_id: crate::hosts::HostId::this_mac(),
            hosts: Vec::new(),
            pairing: Default::default(),
            host_address: TextEdit::new(""),
            host_code: TextEdit::new(""),
            window_text: std::collections::HashMap::new(),
            term_hover_at: None,
            toast_since: None,
            toast_hover: false,
            term_link: None,
            ui_scale: 2.0,
            jobs: crate::jobs::Jobs::default(),
            math: rune_kit::math::Client::default(),
            images: rune::ImageCache::new(std::sync::Arc::new(|| {})),
            pictures: Default::default(),
            drawings: Default::default(),
            designs: Default::default(),
            backdrop_job: Default::default(),
            backdrop_stamps: [None, None],
            backdrop_shown_last: [None, None],
            backdrop_drawn: std::cell::RefCell::new(None),
            grips: Default::default(),
            theme_reveal: Default::default(),
            chat_numbers: Default::default(),
            pressed: Default::default(),
            context_card: Default::default(),
            effort_glyphs: Default::default(),
            morphs: Default::default(),
            onboarding: Default::default(),
            picture: Default::default(),
            said: None,
            place_told: None,
            rerunning: None,
            browser: crate::browser::Browser::default(),
            dev_servers: Default::default(),
            browser_agent: crate::browser_agent::AgentBrowser::default(),
            files_filter: TextEdit::new(""),
            expanded_dirs: HashSet::new(),
            rail_tree: Vec::new(),
            rail_preview: None,
            was_beside: None,
            rail_alone: None,
            rail_reveal_line: false,
            files_tree_open: true,
            browsing_compact_tree: false,
            files_index: Default::default(),
            files_index_req: 0,
            files_indexing: false,
            files_index_issue: None,
            files_watch: Default::default(),
            tree_issue: None,
            tree_revision: 0,
            tree_read: None,
            tree_known: false,
            rail_tree_root: None,
            // Tests say which agents there are. Looking takes Windows a while, and they make thousands of these.
            providers: if cfg!(test) {
                providers(|_| None)
            } else {
                crate::start_times::look(detect_providers, || providers(|_| None))
            },
            agent_auth: HashMap::new(),
            sign_in_checks: HashMap::new(),
            agent_accounts: HashMap::new(),
            expanded_tools: HashSet::new(),
            just_now: Vec::new(),
            reading: None,
            mcp_servers: Vec::new(),
            mcp_form: crate::mcp::McpForm::default(),
            mcp_adding: false,
            form_drafts: HashMap::new(),
            asks: HashMap::new(),
            asking: Vec::new(),
            asked_now: HashMap::new(),
            written_for: HashMap::new(),
            agents: agent::Hub::default(),
            agent_watch: Default::default(),
            store: None,
            legacy_import: None,
            update: None,
            update_download: Default::default(),
            update_confirm: false,
            update_relaunch: false,
            update_seen: 0,
            update_checking: false,
            update_asked_here: false,
            update_fetch: crate::updates::default_fetch(),
            checkpoints: Default::default(),
            worktrees: Default::default(),
            git: Default::default(),
            pr_create: Default::default(),
            put_on_github: Default::default(),
            send_pressed: None,
            github_sign_in: Default::default(),
            clone_repo: Default::default(),
            notices: crate::licences::bundled(),
        }
    }
}

impl Molly {
    /// Overlap disk recovery with native startup. The first editable frame owns the
    /// complete workspace, even when the OS couldn't start the reader thread.
    pub fn start_loading() -> impl FnOnce() -> Self {
        let headless = rune::is_headless();
        let read = if headless {
            None
        } else {
            std::thread::Builder::new().name("molly-restore".into()).spawn(Store::open).ok()
        };
        move || {
            let mut s = Self::default();
            if headless {
                // Scenes may send messages; never open a store or start a real agent.
                for p in &mut s.providers {
                    p.path = None;
                }
                return s;
            }
            let opened = match read {
                Some(worker) => worker.join().unwrap_or_else(|error| std::panic::resume_unwind(error)),
                None => Store::open(),
            };
            if let Some((store, loaded)) = opened {
                s.restore_workspace(store, loaded);
            }
            s
        }
    }

    pub(crate) fn restore_workspace(&mut self, mut store: Store, loaded: crate::store::Loaded) {
        let backfilled = loaded.backfilled;
        let fresh = loaded.is_fresh();
        self.apply_workspace(loaded);
        if fresh {
            self.settings.onboarding = Some(crate::onboarding::Step::Welcome);
        }
        store.mark_loaded(self, backfilled);
        for t in &mut self.threads {
            if t.settle_live_items() {
                t.touch();
            }
        }
        let protected = store.write_protected();
        self.store = Some(store);
        if !protected {
            self.resume_onboarding();
        }
    }

    #[cfg(all(test, unix))]
    pub(crate) fn restore_for_test(&mut self, store: Store, loaded: crate::store::Loaded) {
        self.restore_workspace(store, loaded);
    }

    pub(crate) fn apply_workspace(&mut self, loaded: crate::store::Loaded) {
        let unreadable = loaded.unreadable_timelines().clone();
        let mended = loaded.mended().clone();
        let mut ws = loaded.workspace;
        let mut timelines = loaded.timelines;
        self.legacy_import = ws.legacy_import;
        self.settings = ws.settings;
        self.settings.backdrop.introduce();
        match loaded.themes {
            Ok(installed) => self.vsx_themes.installed = installed,
            Err(error) => self.vsx_themes.library_error = Some(error),
        }
        self.adopt_single_theme();
        self.rail_diffs.set_wrap(self.settings.diff_line_wrap);
        if let Some(name) = ws.profile_name {
            self.profile_name = TextEdit::new(name);
        }
        self.projects = ws.projects;
        self.removed_projects = ws.removed_projects;
        self.project_folders =
            crate::project_folders::ProjectFolders::opened(ws.left_projects, ws.project_drives, &self.projects);
        self.threads = ws.threads;
        self.next_project_id = self.free_project_id(ws.next_project_id);
        for t in &mut self.threads {
            // Older workspaces also cached the active id here, even after a failed resume.
            t.sessions.remove(&crate::accounts::session_key(&t.provider, t.account.as_deref()));
            // Chats saved before each kept its own account ran as the one in use.
            if t.account.is_none() && t.session_id.is_some() {
                t.account = Some(self.settings.active_account.get(&t.provider).cloned().unwrap_or_default());
                if let Some((key, _)) = t.ran.as_mut().filter(|(key, _)| *key == t.provider) {
                    *key = crate::accounts::session_key(&t.provider, t.account.as_deref());
                }
            }
            t.items = timelines.remove(&t.id).unwrap_or_default();
            t.mend_title();
            t.rev = 1;
            if let Some(forms) = ws.form_edits.remove(&t.id) {
                agent::forms::recover(t, forms);
            }
            if let Some(text) = ws.window_drafts.remove(&t.id) {
                self.window_text.insert(format!("chat-{}", t.id), TextEdit::new(text));
            }
            if let Some((len, partial)) = ws.interrupted.remove(&t.id).filter(|_| t.host.is_none())
                && len == t.items.len()
            {
                t.streaming = partial;
                t.settle_turn();
                let project = self.projects.iter().find(|p| Some(p.id) == t.project);
                let path = t.cwd.as_deref().or(project.map(|p| p.path.as_str()));
                let folder = match (path, project) {
                    (Some(f), _) if rune::dirs::home().is_some_and(|home| home == Path::new(f)) => {
                        "your home folder".to_owned()
                    }
                    (_, Some(p)) if t.worktree_branch.is_some() => format!("this chat’s own copy of {}", p.name),
                    (Some(f), Some(p)) if p.path == f => p.name.clone(),
                    (Some(f), _) => Path::new(f)
                        .file_name()
                        .map_or_else(|| f.to_owned(), |name| name.to_string_lossy().into_owned()),
                    _ => "this chat’s folder".to_owned(),
                };
                t.push(Item::Notice {
                    text: format!(
                        "{} Part of it may already be done, so look in {folder} before you send it again.",
                        crate::trouble::CLOSED
                    ),
                    error: true,
                    action: Some(NoticeAction::SendAgain),
                });
            }
            if mended.contains(&t.id) {
                // A message on its way when Molly stopped may be among those the damage took.
                let going: Vec<_> = t.held.iter().chain(&t.queued).filter(|p| !p.workflow).cloned().collect();
                for p in going {
                    let there = t.items.iter().any(|i| matches!(i, Item::User { text, .. } if !text.trim().is_empty() && p.text.contains(text.trim())));
                    if !there {
                        t.push(Item::User {
                            text: p.text,
                            attachments: p.files,
                            context: Vec::new(),
                            checkpoint: None,
                        });
                    }
                }
                t.push(Item::Notice {
                    text: format!("Part of this chat was damaged on disk, so some messages are missing. The damaged file is kept as threads/{}.json.bad.", t.id),
                    error: true, action: None,
                });
                t.unread = true;
            }
            t.interrupt_workflow();
            // A message that may have run stays as it is while the history can't say so.
            if t.archived && !unreadable.contains(&t.id) {
                t.pause_queue();
            }
            t.held.retain(|p| !p.workflow);
            t.queued.retain(|p| !p.workflow);
            if t.held.is_empty() {
                t.clear_checkpoint_failure();
            }
        }
        self.next_thread_id =
            crate::store::available_ids(ws.next_thread_id, crate::store::chat_ids(&self.threads)).next().unwrap();
        self.saved_tasks = ws.tasks;
        self.worktrees.leftovers = ws.leftover_worktrees;
        self.mcp_servers = ws.mcp_servers;
        self.next_task_id = ws.next_task_id;
        self.active_thread = ws.active_thread.filter(|id| self.threads.iter().any(|t| t.id == *id && !t.archived));

        let ui = ws.ui;
        self.load_trust(ui.trusted);
        self.sidebar = PaneState::new(240.0)
            .range(crate::theme::SIDEBAR_MIN_W, crate::theme::SIDEBAR_MAX_W)
            .with_width(ui.sidebar_width);
        if !ui.sidebar_open {
            self.sidebar = self.sidebar.collapsed();
        }
        self.rail =
            PaneState::new(520.0).range(crate::theme::RAIL_MIN_W, crate::theme::RAIL_MAX_W).with_width(ui.rail_width);
        self.model_list_height = ui.model_menu_height.filter(|h| h.is_finite() && *h > 0.0);
        if !ui.rail_open {
            self.rail = self.rail.collapsed();
        }
        self.rail_tab = ui.rail_tab;
        self.was_beside = ui.beside;
        self.chat_sort = ui.chat_sort;
        self.chat_pinned_only = ui.chat_pinned_only;
        self.collapsed_projects = ui.collapsed_projects.into_iter().collect();
        self.env_mode = ui.env_mode;
        self.mode = ui.mode;
        self.permission = ui.permission;
        self.settle_asks();
        self.effort = ui.effort.to_ascii_lowercase();
        self.fast = ui.fast;
        self.thinking = ui.thinking;
        self.ultracode = ui.ultracode;
        for spec in agent::PROVIDERS {
            if let Some(list) = ui.agent_commands.get(spec.id).filter(|l| !l.is_empty()) {
                self.agent_commands.insert(spec.id, list.clone());
            }
            if let Some(projects) = ui.project_commands.get(spec.id) {
                self.project_commands.insert(spec.id, projects.clone());
            }
        }
        let mut catalog = ui.agent_models;
        // Older releases guessed this flag from model names and reasoning support.
        for m in catalog.iter_mut().filter(|m| m.provider == "claude") {
            m.ultracode = false;
        }
        for spec in agent::PROVIDERS {
            let saved: Vec<_> = catalog.extract_if(.., |m| m.provider == spec.id).collect();
            if !saved.is_empty() {
                self.set_agent_models(spec.id, saved);
            }
        }
        // One limit for all of an agent's models is now each model's own.
        for (agent, limit) in [("claude", ui.auto_compact), ("codex", self.settings.codex_auto_compact.take())] {
            let Some(limit) = limit else { continue };
            let keys: Vec<_> = self.models.iter().filter(|m| m.provider == agent).map(Self::context_key).collect();
            for key in keys {
                self.settings.context_limits.entry(key).or_insert(limit);
            }
        }
        self.selected_model_provider = ui.selected_model_provider;
        self.selected_model =
            ui.selected_model.filter(|id| self.find_model_for(self.selected_model_provider.as_deref(), id).is_some());
        self.title_model_provider = ui.title_model_provider;
        self.title_model =
            ui.title_model.filter(|id| self.find_model_for(self.title_model_provider.as_deref(), id).is_some());
        for p in &mut self.providers {
            if ui.disabled_providers.iter().any(|d| d == p.id) {
                p.enabled = false;
                p.off_when_found = !p.installed;
            }
        }
        if let Some(pid) = ws.active_project.filter(|id| self.projects.iter().any(|p| p.id == *id)) {
            self.select_project(Some(pid));
        }
        if let Some(id) = ws.host_id {
            self.host_id = id;
        }
        self.hosts = ws.hosts;
        // An older save's single account folder becomes a labelled account.
        for (provider, dir) in std::mem::take(&mut self.settings.provider_account_dirs) {
            if dir.trim().is_empty() {
                continue;
            }
            let list = self.settings.provider_accounts.entry(provider).or_default();
            if !list.iter().any(|a| a.dir == dir) {
                list.push(crate::state::Account {
                    id: format!("migrated-{dir}"),
                    label: "Second account".to_owned(),
                    dir,
                });
            }
        }
        self.new_board = ws.new_board;
        self.new_board.tidy();
        self.window_text.extend(
            ws.design_wishes
                .into_iter()
                .filter(|(key, _)| crate::board::cards::design::wish_of(key).is_some())
                .map(|(key, text)| (key, TextEdit::new(text))),
        );
        for t in &mut self.threads {
            t.board.tidy();
        }
        crate::board::unfinished::finish(self, ws.unfinished);
        self.shelves = crate::drafts::shelves_from(ws.shelves);
        ws.drafts.extend(ws.half_written.take_comments());
        self.restore_drafts(ws.drafts);
        crate::half_written::restore(self, ws.half_written);
        self.checkpoints.underway = ws.restoring;
        self.checkpoints.unfinished = ws.restoring_next;
        self.restore_panes(ui.split);
        self.restore_sign_ins(&ws.agent_sign_ins);
        // A file from outside any project isn't kept, so without a folder there is nothing to show.
        if matches!(self.rail_tab, RailTab::Files | RailTab::Changes)
            && self.current_project().is_none()
            && self.workspace_root().is_none()
        {
            self.rail = self.rail.collapsed();
        }
        if self.rail.is_open() {
            self.rail_place = crate::shell::RailPlace::Beside;
        }
    }

    /// The app is quitting: save everything now and stop every agent.
    pub fn shutdown(&mut self) {
        for undo in std::mem::take(&mut self.undo_stack) {
            if let Some(draft) = undo.draft() {
                for path in draft.image_paths() {
                    self.discard_unused_image(&path);
                }
            }
        }
        self.forget_board_steps();
        self.retire_form_drafts();
        for id in self.agents.pending_threads() {
            self.hold_pending_turns(id);
        }
        self.close_open_turns();
        self.persist_now();
        if let Some(store) = &self.store {
            store.flush();
        }
        self.poll_discarded_images();
        self.agents.shutdown();
        self.stop_terminals();
        self.term_control = None;
        self.browser_agent.bridge = None;
        self.browser.shutdown();
    }

    /// Keeps what a turn cut short by quitting produced: the reply so far, and a notice that
    /// the turn stopped (or that held messages never went) with a way to send again.
    fn close_open_turns(&mut self) {
        for t in &mut self.threads {
            if t.remote.is_some() {
                continue;
            }
            let running = self.agents.is_running(t.id);
            if !running
                && t.preparing.is_none()
                && (t.held.is_empty() || t.waiting_for_folder() || t.waiting_for_checkpoint())
            {
                continue;
            }
            t.interrupt_workflow();
            if t.archived {
                t.pause_queue();
            }
            t.held.retain(|p| !p.workflow);
            t.flush_streams();
            let asking = t.attention() == Some(crate::activity::Attention::Input);
            t.settle_live_items();
            // Held messages stay on the chat: they go when Molly opens again (`resume_held`).
            let held = !t.held.is_empty();
            t.preparing = None;
            let text = if running {
                let name = agent::provider_name(&t.provider);
                if asking {
                    "Molly closed before you answered.".to_owned()
                } else {
                    format!("Molly closed before {name} finished.")
                }
            } else if held {
                crate::thread::NOT_SENT_YET.to_owned()
            } else {
                t.touch();
                continue;
            };
            t.push(Item::Notice { text, error: false, action: Some(NoticeAction::SendAgain) });
            t.status = ThreadStatus::Idle;
        }
    }

    /// Reattaches to host runs and separates uncertain delivery from locally held messages.
    pub fn recover_held(&mut self) {
        let remote: Vec<_> = self.threads.iter().filter(|t| !t.archived && t.remote.is_some()).map(|t| t.id).collect();
        for id in remote {
            self.reconnect(id);
        }
        let store = self.store.as_ref();
        // A message that may have run stays as it is while its chat's history can't say so.
        let writable = |id| !store.is_some_and(|store| store.timeline_write_protected(id));
        for t in self.threads.iter_mut().filter(|t| !t.archived && t.host.is_none() && writable(t.id)) {
            t.review_dispatched();
            t.held.append(&mut t.queued);
            for prompt in &mut t.held {
                prompt.recovering = true;
                // Older workspaces only used held for local setup.
                if prompt.delivery == crate::thread::PromptDelivery::Legacy {
                    prompt.delivery = crate::thread::PromptDelivery::Unsent;
                }
            }
        }
    }

    pub fn resume_held(&mut self) {
        self.recover_held();
        self.resume_unsent();
    }

    pub(crate) fn resume_unsent(&mut self) {
        self.resume_unsent_in(|_| true);
    }

    fn resume_unsent_in(&mut self, wanted: impl Fn(usize) -> bool) {
        if self.store.as_ref().is_some_and(Store::write_protected) {
            return;
        }
        let waiting: Vec<_> = self
            .threads
            .iter()
            .filter(|t| {
                wanted(t.id)
                    && !t.archived
                    && t.host.is_none()
                    && !t.held.is_empty()
                    && !t.waiting_for_folder()
                    && !t.waiting_for_checkpoint()
                    && !self.store.as_ref().is_some_and(|store| store.timeline_write_protected(t.id))
                    && !self.turn_running(t.id)
                    && (t.worktree_pending
                        || self.turn_provider(t).and_then(|provider| self.provider_bin(provider)).is_some())
            })
            .map(|t| t.id)
            .collect();
        for id in waiting {
            self.send_held(id);
        }
    }

    pub(crate) fn persist_turn_intent(&mut self) -> std::sync::mpsc::Receiver<bool> {
        self.persist_now();
        if let Some(store) = &self.store {
            return store.barrier();
        }
        let (done, saved) = std::sync::mpsc::channel();
        let _ = done.send(cfg!(test) || rune::is_headless());
        saved
    }

    /// Queues saves for whatever changed; called once per frame from `poll`.
    /// Saves everything at most twice a second, and what changed in between within a moment.
    pub fn persist(&mut self) {
        if let Some(mut store) = self.store.take() {
            let save = store.sync_soon(self);
            self.store = Some(store);
            self.discard_after(save);
        }
    }

    /// Whether quitting now keeps everything. When the disk won't take the last changes, it asks
    /// first (`dialogs::confirm_quit`).
    pub(crate) fn may_quit(&mut self) -> bool {
        // One that only reads has said so all along, beside every box.
        if self.store.as_ref().is_none_or(Store::write_protected) {
            return true;
        }
        self.persist_now();
        let saved = self.store.as_mut().is_none_or(Store::saved);
        if !saved {
            self.overlay = Some(Overlay::ConfirmQuit);
        }
        saved
    }

    /// Notices when saving starts or stops working. A question about quitting without saving goes
    /// once there's nothing left to lose.
    pub(crate) fn check_storage(&mut self) -> bool {
        let Some(store) = &mut self.store else { return false };
        let changed = store.check_health();
        if changed && !store.failed && self.overlay == Some(Overlay::ConfirmQuit) {
            self.overlay = None;
        }
        // What the disk wouldn't take never went to its agent. It goes after what the chat is at now.
        if !store.failed && !self.agents.unsaved.is_empty() {
            let ready: Vec<_> = self.agents.unsaved.iter().copied().filter(|id| !self.turn_running(*id)).collect();
            for id in &ready {
                self.agents.unsaved.remove(id);
            }
            self.resume_unsent_in(|id| ready.contains(&id));
        }
        changed
    }

    /// Saves what changed right away (the app is quitting).
    pub fn persist_now(&mut self) {
        if let Some(mut store) = self.store.take() {
            let save = store.sync(self);
            self.store = Some(store);
            self.discard_after(save);
        }
    }

    pub fn reveal_storage(&mut self) {
        let Some(path) = self.storage_location() else { return };
        self.spawn_job(move || {
            let opened = crate::desktop::open_and_wait(&path);
            Box::new(move |s| {
                if !opened {
                    s.notify("Couldn’t open the workspace folder. Check its permissions.");
                }
            })
        });
    }

    pub fn storage_location(&self) -> Option<String> {
        self.store.as_ref().map(|st| st.root().to_string_lossy().into_owned())
    }

    /// The folder the workspace tools show: the active chat's worktree, else the project.
    /// `None` while it is away with its drive.
    pub fn workspace_root(&self) -> Option<String> {
        if self.tools_away().is_some() { None } else { self.tools_folder() }
    }

    pub(crate) fn tools_folder(&self) -> Option<String> {
        if let Some(t) = self.current_thread().filter(|t| t.in_worktree()) {
            // Never expose a different checkout to tools while this one is unavailable.
            if t.worktree_pending || t.worktree_parked {
                return None;
            }
            return t.cwd.clone().filter(|p| self.project_folders.there(p));
        }
        self.current_project().map(|p| p.path.clone())
    }

    pub fn is_dark(&self, system_dark: bool) -> bool {
        self.mode_is_dark(self.settings.color_mode, system_dark)
    }

    pub(crate) fn mode_is_dark(&self, mode: ColorMode, system_dark: bool) -> bool {
        match mode {
            ColorMode::System => system_dark,
            ColorMode::Light => false,
            ColorMode::Dark => true,
        }
    }

    pub(crate) fn set_color_mode(&mut self, mode: ColorMode) {
        self.settings.color_mode = mode;
    }

    pub fn profile_display_name(&self) -> String {
        let trimmed = self.profile_name.text.trim();
        if trimmed.is_empty() { "Molly".to_owned() } else { trimmed.to_owned() }
    }

    /// A toast that always shows: something failed, or a step the person has to take first.
    pub fn notify(&mut self, msg: impl Into<String>) {
        self.toast = Some(Toast { message: msg.into(), undo: false, open_chat: None, offer: None });
    }

    /// Something was done and the screen already shows it, so only a screen reader needs words.
    /// Reach for this before a toast.
    pub fn say(&mut self, words: impl Into<String>) {
        self.said = Some(words.into());
    }

    /// Names the page a key opened. The keyboard often stays where it was, or in the message box
    /// under a board, so nothing else would say that the page changed. A chat's box says its own.
    pub fn tell_place(&mut self) {
        let place = (self.route, self.board_showing());
        let Some((from, board)) = self.place_told.replace(place).filter(|told| *told != place) else { return };
        let name = match (self.route, from) {
            (Route::Settings(section), Route::Settings(_)) => section.label().to_owned(),
            (Route::Settings(section), _) => format!("Settings, {}", section.label()),
            (Route::PullRequests, _) => "Pull requests".into(),
            (Route::Chat, _) if place.1 => "Board".into(),
            (Route::Chat, _) if board => "Chat".into(),
            (Route::Chat, _) => return,
        };
        self.said.get_or_insert(name);
    }

    /// News of something done out of sight. It respects the same setting as updates from other
    /// chats.
    pub fn notify_activity(&mut self, msg: impl Into<String>) {
        if self.settings.activity_toasts {
            self.notify(msg);
        }
    }

    /// A toast for a change ⌘Z (or its Undo) can take back.
    pub fn notify_undo(&mut self, message: impl Into<String>) {
        self.toast = Some(Toast { message: message.into(), undo: true, open_chat: None, offer: None });
    }

    pub fn current_thread(&self) -> Option<&Thread> {
        let id = self.active_thread?;
        self.threads.iter().find(|t| t.id == id && !t.archived)
    }

    /// The contrast to draw in: the one chosen, or High while the computer asks for more.
    pub(crate) fn contrast(&self) -> Contrast {
        self.settings.contrast.max(if self.system_contrast.get() { Contrast::High } else { Contrast::Standard })
    }

    pub fn current_project(&self) -> Option<&Project> {
        let id = self.active_project?;
        self.projects.iter().find(|p| p.id == id)
    }

    pub fn toggle_overlay(&mut self, ov: Overlay) {
        if self.overlay == Some(ov) {
            self.overlay = None;
        } else {
            if ov == Overlay::ComposerMenu(ComposerMenuKind::Environment) {
                self.project_filter = TextEdit::new("");
            }
            self.overlay = Some(ov);
        }
    }

    pub fn open_settings(&mut self, section: SettingsSection) {
        self.close_sidebar_drawer();
        self.settings_direct = !matches!(self.route, Route::Settings(_));
        if self.settings_direct {
            self.last_non_settings_route = self.route;
        }
        self.revealed_env = None;
        self.settings_rest = false;
        self.models_for_titles = false;
        self.shortcuts_from = None;
        self.just_now.clear();
        self.env_refused = None;
        self.reading = None;
        self.route = Route::Settings(section);
        self.overlay = None;
        self.renaming_thread = None;
        if self.compact_sidebar.get().is_none() && !self.sidebar.is_open() {
            self.sidebar.toggle();
        }
        if section == SettingsSection::BringIn {
            self.look_for_chats();
        }
        // Providers says who is signed out before a chat ever needs them.
        if section == SettingsSection::Providers {
            // With nothing installed there's no list to scan, so the first agent starts open.
            if self.provider_focus.is_none() && self.providers.iter().all(|p| p.path.is_none()) {
                self.provider_focus = self.providers.first().map(|p| p.id);
            }
            self.check_agents();
        }
    }

    /// Where the arrow on a settings page goes: the page it opened from, or the app.
    pub fn settings_back(&self) -> Option<SettingsSection> {
        let Route::Settings(section) = self.route else { return None };
        Some(section.home()).filter(|home| *home != section && !self.settings_direct)
    }

    /// The archived chat on screen, to be read. Restored or deleted, it's gone from there.
    pub fn archived_chat_read(&self) -> Option<&Thread> {
        let id = self.reading.filter(|_| self.route == Route::Settings(SettingsSection::Archived))?;
        self.threads.iter().find(|t| t.id == id && t.archived)
    }

    /// Opens an archived chat to read. It stays archived.
    pub fn read_archived(&mut self, id: usize) {
        self.reading = Some(id);
        self.next_focus = Some(crate::pages::settings::archived::RESTORE.to_owned());
    }

    pub fn leave_settings_page(&mut self) {
        if self.leave_shortcuts() {
            return;
        }
        if self.archived_chat_read().is_some() {
            self.next_focus = self.reading.take().map(|id| format!("archived-open-{id}"));
            return;
        }
        let Route::Settings(section) = self.route else { return };
        match self.settings_back() {
            Some(home) => {
                self.open_settings(home);
                self.pending_focus = Some(crate::pages::settings::link_key(section));
            }
            None => self.leave_settings(),
        }
    }

    pub fn toggle_settings(&mut self) {
        if matches!(self.route, Route::Settings(_)) {
            self.leave_settings()
        } else {
            self.open_settings(SettingsSection::General)
        }
    }

    pub fn leave_settings(&mut self) {
        self.revealed_env = None;
        self.settings_search.clear();
        self.route = self.last_non_settings_route;
    }

    /// A fresh chat in the composer, ready to type. It starts where Settings › Chats › Start new
    /// chats in says: a Local or Worktree pick in the composer is for one draft only.
    pub fn needs_worktree_project(&self) -> bool {
        self.current_thread().is_none() && self.env_mode == EnvMode::Worktree && self.current_project().is_none()
    }

    pub fn choose_chat_project(&mut self) {
        if self.projects.is_empty() {
            self.open_add_project();
        } else {
            self.project_filter = TextEdit::new("");
            self.overlay = Some(Overlay::ComposerMenu(ComposerMenuKind::Environment));
        }
    }

    pub fn start_new_chat(&mut self) {
        self.close_sidebar_drawer();
        self.backdrop_preview = None;
        self.route = Route::Chat;
        self.active_thread = None;
        self.overlay = None;
        self.renaming_thread = None;
        self.env_mode = self.settings.default_env;
        self.focus_composer_soon();
    }

    /// The composer takes keyboard focus once the next change is on screen.
    pub fn focus_composer_soon(&mut self) {
        self.pending_focus = Some(crate::browser::COMPOSER_KEY);
    }

    /// ⌘L: shows the chat and puts the cursor in its composer.
    pub fn focus_composer(&mut self) {
        self.route = Route::Chat;
        self.overlay = None;
        self.focus_composer_soon();
    }

    /// Opens a chip above the box in its popover: a context chip's note takes the keyboard.
    pub fn open_chip(&mut self, chip: ChipRef) {
        if let ChipRef::Context(n) = chip {
            let Some(ctx) = self.composer_context.get(n) else { return };
            self.chip_note = TextEdit::new(ctx.note.clone());
            self.pending_focus = Some("chip-note");
        }
        self.overlay = Some(Overlay::ComposerMenu(ComposerMenuKind::Chip(chip)));
    }

    /// Keeps the open context chip's note as typed.
    pub fn sync_chip_note(&mut self) {
        if let Some(Overlay::ComposerMenu(ComposerMenuKind::Chip(ChipRef::Context(n)))) = self.overlay {
            let note = self.chip_note.text.trim().to_owned();
            if let Some(ctx) = self.composer_context.get_mut(n) {
                ctx.note = note;
            }
        }
    }

    /// Closes a composer menu and hands the keyboard back to the composer, so typing goes on
    /// where it left off.
    pub fn close_composer_menu(&mut self) {
        // A list opened from a board's one line leaves it one line.
        let line =
            matches!(self.overlay, Some(Overlay::ComposerMenu(ComposerMenuKind::Permission | ComposerMenuKind::Mode)))
                && self.board_showing()
                && self.boards.get(&self.board_key()).is_some_and(|ui| !ui.held)
                && self.box_is_empty();
        self.overlay = None;
        if line {
            self.pending_focus = Some(crate::board::input::CANVAS);
            return;
        }
        self.focus_composer_soon();
    }

    pub fn open_palette(&mut self) {
        self.search = Default::default();
        self.palette_query.clear();
        self.palette_sel = 0;
        self.palette_on = None;
        self.overlay = Some(Overlay::CommandPalette);
    }

    /// ⌘/: Settings › Shortcuts with its search ready. Once more, and it's back to where that was.
    pub fn open_shortcuts(&mut self) {
        if self.leave_shortcuts() {
            return;
        }
        let from = (self.route != Route::Settings(SettingsSection::Shortcuts)).then(|| ShortcutsFrom {
            route: self.route,
            writing: self.composer.focused,
            sidebar: self.sidebar.is_open(),
        });
        self.settings_shortcuts_query.clear();
        self.open_settings(SettingsSection::Shortcuts);
        self.shortcuts_from = from;
        self.pending_focus = Some("settings-shortcuts-search");
    }

    /// Whether the shortcuts on screen were asked for from somewhere else.
    pub fn shortcuts_asked_for(&self) -> bool {
        self.shortcuts_from.is_some() && self.route == Route::Settings(SettingsSection::Shortcuts)
    }

    /// From the shortcuts back to where they were asked for, when they were.
    pub fn leave_shortcuts(&mut self) -> bool {
        if self.overlay.is_some() || !self.shortcuts_asked_for() {
            return false;
        }
        let Some(from) = self.shortcuts_from.take() else { return false };
        if let Route::Settings(section) = from.route {
            self.open_settings(section)
        } else {
            self.leave_settings()
        }
        if self.sidebar.is_open() != from.sidebar {
            self.sidebar.toggle();
        }
        if from.writing {
            self.focus_composer_soon();
        }
        true
    }

    /// "Open folder": the system folder picker shows on the next `poll`.
    pub fn open_add_project(&mut self) {
        self.overlay = None;
        self.pick_folder = true;
    }

    /// Renames a chat in the chat header: opens it if it isn't the one on screen, then puts
    /// its title in a field, selected, ready to type over.
    pub fn begin_rename(&mut self, id: usize) {
        let Some(title) = self.threads.iter().find(|t| t.id == id).map(|t| t.title.clone()) else {
            return;
        };
        if self.active_thread != Some(id) || self.route != Route::Chat {
            self.open_chat(id);
        }
        self.renaming_thread = Some(id);
        self.rename_input = TextEdit::new(title);
        // Keep the beginning visible even when the selected title is wider than the field.
        self.rename_input.set_selection(self.rename_input.text.len(), 0);
        self.pending_focus = Some(RENAME_FIELD);
        self.overlay = None;
    }
}

/// The chat header's rename field.
pub const RENAME_FIELD: &str = "rename-input";

impl Molly {
    /// Opens a web link where Settings › General › Open links in Molly says: a new tab in the
    /// Browser beside the chat, or the system browser. Other schemes always leave Molly.
    pub fn open_link(&mut self, url: &str, tx: &mut rune::Tx) {
        let web = url.starts_with("https://") || url.starts_with("http://");
        if web && self.settings.open_links_in_molly {
            self.route = Route::Chat;
            self.open_in_browser(url);
        } else {
            let _ = tx.open_url(url);
        }
    }

    /// `open_link` for a background job, which has no `Tx`: opened on the next `poll`.
    pub fn open_link_later(&mut self, url: String) {
        self.pending_links.push(url);
    }

    /// Opens the links `open_link_later` queued.
    pub fn open_pending_links(&mut self, tx: &mut rune::Tx) {
        for url in std::mem::take(&mut self.pending_links) {
            self.open_link(&url, tx);
        }
    }

    pub fn commit_rename(&mut self) {
        let Some(id) = self.renaming_thread.take() else {
            return;
        };
        let next = self.rename_input.text.trim().to_owned();
        if !next.is_empty()
            && let Some(t) = self.threads.iter_mut().find(|t| t.id == id).filter(|t| t.title != next)
        {
            t.title = next;
            t.touch();
        }
    }

    pub fn cancel_rename(&mut self) {
        self.renaming_thread = None;
    }

    /// Archives one chat without a toast or an undo step; its title, if it was there.
    pub(crate) fn archive_quietly(&mut self, id: usize) -> Option<String> {
        self.cancel_delegate(id, "The subagent was archived.");
        self.hold_pending_turns(id);
        self.agents.close(id);
        let title = {
            let t = self.threads.iter_mut().find(|t| t.id == id)?;
            t.settle_turn();
            t.reconnect = None;
            t.status = ThreadStatus::Idle;
            t.archived = true;
            t.pause_queue();
            if let Some(w) = &mut t.workflow
                && (w.waiting
                    || matches!(
                        w.phase,
                        crate::workflow::Phase::Scheduled(_)
                            | crate::workflow::Phase::Running
                            | crate::workflow::Phase::Joining
                    ))
            {
                w.phase = crate::workflow::Phase::Interrupted;
                w.waiting = false;
                w.why = Some("The chat was archived.");
            }
            t.pinned = false;
            t.title.clone()
        };
        if self.active_thread == Some(id) {
            self.active_thread = self.threads.iter().find(|t| !t.archived).map(|t| t.id);
        }
        self.overlay = None;
        self.renaming_thread = None;
        self.end_tasks_of(id);
        self.park_worktree(id);
        Some(title)
    }

    pub fn restore_thread(&mut self, id: usize) {
        if let Some(t) = self.threads.iter_mut().find(|t| t.id == id) {
            t.archived = false;
            let project = t.project;
            self.active_thread = Some(id);
            if project != self.active_project {
                self.select_project(project);
            }
            self.toast = None;
            self.say("Chat restored");
            if self.route == Route::Settings(SettingsSection::Archived) {
                self.just_now.push(JustNow::ChatRestored(id));
                self.next_focus = Some(format!("open-restored-{id}"));
            }
            self.restore_worktree(id);
        }
    }

    pub fn request_delete_thread(&mut self, id: usize) {
        self.overlay = None;
        if self.settings.confirm_delete {
            self.overlay = Some(Overlay::ConfirmDelete(id));
        } else {
            self.delete_thread(id);
        }
    }

    pub fn request_delete_chats(&mut self, id: usize) {
        if self.settings.confirm_delete {
            self.overlay = Some(Overlay::ConfirmDeleteChats(id));
        } else {
            self.delete_chats(&self.chat_targets(id));
        }
    }

    pub fn delete_chats(&mut self, ids: &[usize]) {
        self.overlay = None;
        if self.store.as_ref().is_some_and(Store::write_protected) {
            return self.notify("Molly can’t save right now, so chats can’t be deleted.");
        }
        let mut pictures = crate::drafts::Pictures::default();
        for &id in ids {
            self.remove_thread(id, &mut pictures);
        }
        self.discard_after_save(pictures);
        self.park_leftovers(ids);
        self.selected_chats.clear();
    }

    pub fn delete_thread(&mut self, id: usize) {
        self.overlay = None;
        if self.store.as_ref().is_some_and(Store::write_protected) {
            return self.notify("Molly can’t save right now, so chats can’t be deleted.");
        }
        let mut pictures = crate::drafts::Pictures::default();
        self.remove_thread(id, &mut pictures);
        self.discard_after_save(pictures);
        self.park_leftovers(&[id]);
    }

    fn remove_thread(&mut self, id: usize, pictures: &mut crate::drafts::Pictures) {
        self.cancel_worktree(id);
        self.cancel_delegate(id, "The subagent's chat was deleted.");
        self.agents.close(id);
        self.browser_agent.forget_chat(id, &mut self.browser.pages);
        self.drop_checkpoints(id);
        let shown: Vec<String> = self
            .threads
            .iter()
            .filter(|t| t.id == id)
            .flat_map(|t| t.items.iter())
            .filter_map(|i| match i {
                Item::Shown { what: crate::thread::ShownKind::Image, target, .. } => Some(target.clone()),
                _ => None,
            })
            .chain(self.board(Some(id)).into_iter().flat_map(crate::drafts::board_image_paths))
            .collect();
        let mut images: Vec<_> =
            self.threads.iter().filter(|t| t.id == id).flat_map(crate::drafts::thread_image_paths).collect();
        let leftover = self.threads.iter().find(|t| t.id == id).and_then(crate::worktrees::Leftover::of);
        self.worktrees.leftovers.extend(leftover);
        self.leave_asks(id);
        self.threads.retain(|t| t.id != id);
        self.end_tasks_of(id);
        self.discard_workflow_edits(id);
        if let Some(ui) = self.boards.remove(&Some(id)) {
            images.extend(ui.history.steps().flat_map(|step| crate::drafts::card_image_paths(step.remembered())));
        }
        if let Some(draft) = self.drafts.remove(&Some(id)) {
            images.extend(draft.image_paths());
        }
        if let Some(shelf) = self.shelves.remove(&Some(id)) {
            images.extend(shelf.drafts().flat_map(crate::drafts::Draft::image_paths));
        }
        if self.draft_thread == Some(id) {
            self.composer.clear();
            self.clear_composer_attachments();
        }
        pictures.sent.extend(images);
        pictures.shown.extend(shown);
        if self.active_thread == Some(id) {
            let replacement = self.threads.iter().find(|t| !t.archived).map(|t| (t.id, t.project));
            self.active_thread = replacement.map(|(id, _)| id);
            if let Some((_, project)) = replacement.filter(|(_, project)| *project != self.active_project) {
                self.select_project(project);
            }
        }
        self.overlay = None;
        self.renaming_thread = None;
        self.say("Chat deleted");
    }

    /// Shows the system folder picker if "Open folder" was asked for (run from `poll`, which
    /// has the `Tx` a dialog needs, so every "Open folder" control stays a plain action).
    pub fn ask_for_folder(&mut self, tx: &mut rune::Tx) {
        if !std::mem::take(&mut self.pick_folder) {
            return;
        }
        // What the last try said is about that one.
        self.toast.take_if(|toast| toast.message.starts_with(NO_FOLDER_PICKER));
        let options = rune::FileDialogOptions { title: "Open folder".into(), ..Default::default() };
        tx.open_folder(options, |s: &mut Molly, picked, _| match picked {
            Ok(Some(path)) => s.open_project_folder(&path),
            Ok(None) => {}
            Err(e) => {
                s.pick_folder_without_portal("Open folder", e.to_string(), |s, path| s.open_project_folder(&path))
            }
        });
    }

    /// The system folder picker couldn't show (`why`). A Linux desktop with no XDG portal picks
    /// with zenity or kdialog instead, and with neither a notice names what to install.
    pub fn pick_folder_without_portal(
        &mut self,
        title: &'static str,
        why: String,
        then: impl FnOnce(&mut Molly, PathBuf) + Send + 'static,
    ) {
        if cfg!(any(test, target_os = "macos", windows)) {
            self.notify(format!("{NO_FOLDER_PICKER}: {why}"));
            return;
        }
        self.spawn_job(move || {
            let picked = crate::desktop::pick_folder_by_tool(title);
            Box::new(move |s: &mut Molly| match picked {
                Some(Some(path)) => then(s, path),
                Some(None) => {}
                None => s.notify(format!(
                    "{NO_FOLDER_PICKER}. Install xdg-desktop-portal, zenity or kdialog, then try again."
                )),
            })
        });
    }

    /// Asks where to save a file, then goes on with where, or with nothing when it isn't to be
    /// saved after all. `name` ends in the file's kind, and a name without one gets it.
    pub fn ask_where_to_save(
        title: &'static str,
        name: String,
        tx: &mut rune::Tx,
        then: impl FnOnce(&mut Molly, Option<PathBuf>) + Send + 'static,
    ) {
        let options =
            rune::FileDialogOptions { title: title.into(), file_name: Some(name.clone()), ..Default::default() };
        tx.save_file(options, move |s: &mut Molly, picked, _| {
            let kind = Path::new(&name).extension().unwrap_or_default().to_owned();
            let why = match picked {
                Ok(path) => return then(s, path.map(|path| crate::desktop::of_kind(path, &kind))),
                Err(e) => e.to_string(),
            };
            if cfg!(any(test, target_os = "macos", windows)) {
                then(s, None);
                return s.notify(format!("Couldn’t open the save panel. {why}"));
            }
            // A Linux desktop with no XDG portal.
            s.spawn_job(move || {
                let picked = crate::desktop::save_by_tool(title, &name);
                Box::new(move |s: &mut Molly| {
                    let shown = picked.is_some();
                    then(s, picked.flatten().map(|path| crate::desktop::of_kind(path, &kind)));
                    if !shown { s.notify("Couldn’t open the save panel. Install xdg-desktop-portal, zenity or kdialog, then try again."); }
                })
            });
        });
    }

    fn free_project_id(&self, next: usize) -> usize {
        let used = crate::store::project_ids(&self.projects, &self.removed_projects, &self.threads);
        crate::store::available_ids(next, used).next().unwrap()
    }

    pub(crate) fn allocate_chat_id(&mut self) -> usize {
        let unindexed = self.store.iter().flat_map(Store::unindexed_chats).copied();
        let used = crate::store::chat_ids(&self.threads).chain(unindexed);
        let id = crate::store::available_ids(self.next_thread_id, used).next().unwrap();
        self.next_thread_id = id + 1;
        id
    }

    /// Opens `path` as a project: selects it if it's already one, else adds it.
    pub fn open_project_folder(&mut self, path: &Path) {
        if !path.is_dir() {
            self.notify(crate::project_folders::cannot_open(path));
            return;
        }
        let path = path.to_string_lossy().into_owned();
        self.folder_is_there(&path);
        if let Some(id) = self.projects.iter().find(|p| p.path == path).map(|p| p.id) {
            self.project_folders.forget(id);
            self.select_project(Some(id));
            return;
        }
        let (id, name) = match self.project_moved_to(&path) {
            Some(project) => project,
            None => self.list_project(path),
        };
        self.select_project(Some(id));
        self.say(format!("Opened {name}"));
    }

    /// Adds a folder that isn't listed to the projects, as it was if it has been one before.
    pub(crate) fn list_project(&mut self, path: String) -> (usize, String) {
        let project = if let Some(at) = self.removed_projects.iter().position(|p| p.path == path) {
            self.removed_projects.remove(at)
        } else {
            let name = Path::new(&path).file_name().and_then(|s| s.to_str()).unwrap_or(&path).to_owned();
            let id = self.free_project_id(self.next_project_id);
            self.next_project_id = id + 1;
            Project { id, name, path }
        };
        let (id, name) = (project.id, project.name.clone());
        self.projects.push(project);
        self.project_folders.forget(id);
        (id, name)
    }

    pub fn select_project(&mut self, project_id: Option<usize>) {
        // Choosing the project already open (the sidebar row also folds its chats) leaves the
        // rail as it is: reloading its files and changes would blank it for a moment.
        if project_id.is_some()
            && self.active_project == project_id
            && self.rail_tree_root == self.tools_folder()
            && self.rail_tree_root.is_some()
        {
            return;
        }
        if self.active_project != project_id {
            self.close_pr();
        }
        self.active_project = project_id;
        self.rail_diffs.set_files(Vec::new());
        crate::rail::leave_diff_note(self);
        self.change_files_root();
        self.refresh_rail_diff();
    }

    pub fn rebuild_rail_tree(&mut self) {
        let root = self.workspace_root();
        if self.rail_tree_root != root {
            self.rail_tree.clear();
            self.tree_issue = None;
            self.tree_read = None;
            self.tree_known = false;
            self.rail_tree_root = root.clone();
        }
        if let Some(root) = root {
            self.read_tree(root, 0, 0);
        }
    }

    /// A subtree read inserts after its folder. A root read replaces the visible rows.
    /// While one read is pending, coalesce further edits into a single refresh of the latest tree.
    fn read_tree(&mut self, path: String, depth: usize, start: usize) {
        self.tree_revision += 1;
        if self.tree_read.is_some() {
            return;
        }
        let req = self.tree_revision;
        self.tree_read = Some(req);
        let expanded = self.expanded_dirs.clone();
        if !self.try_spawn_job(move || {
            let mut rows = Vec::new();
            let mut issue = None;
            collect_tree(Path::new(&path), depth, &expanded, &mut rows, &mut issue);
            Box::new(move |s| {
                if s.tree_read != Some(req) {
                    return;
                }
                s.tree_read = None;
                if s.tree_revision != req {
                    s.rebuild_rail_tree();
                    return;
                }
                if depth == 0 {
                    s.rail_tree = rows;
                } else {
                    let tail = s.rail_tree.split_off(start);
                    s.rail_tree.extend(rows.into_iter().take(TREE_LIMIT - start));
                    s.rail_tree.extend(tail.into_iter().take(TREE_LIMIT - s.rail_tree.len()));
                }
                mark_tree_branches(&mut s.rail_tree);
                s.tree_issue = issue;
                s.tree_known = true;
            })
        }) {
            self.tree_read = None;
            self.tree_issue = Some("Couldn’t read this folder. Refresh files to try again.");
        }
    }

    pub fn toggle_tree_dir(&mut self, dir_path: &str) {
        if self.rail_tree_root != self.workspace_root() {
            return;
        }
        let Some(i) = self.rail_tree.iter().position(|n| n.is_dir && n.path == dir_path) else { return };
        let depth = self.rail_tree[i].depth;
        let expand = !self.expanded_dirs.remove(dir_path);
        if expand {
            self.expanded_dirs.insert(dir_path.to_owned());
        }
        self.rail_tree[i].expanded = expand;
        let capped = self.rail_tree.len() == TREE_LIMIT;
        let start = i + 1;
        if !expand {
            let count = self.rail_tree[start..].iter().take_while(|n| n.depth > depth).count();
            self.rail_tree.drain(start..start + count);
        }
        if self.tree_read.is_some() || self.tree_issue.is_some() || (!expand && capped) {
            self.rebuild_rail_tree();
        } else if expand {
            self.read_tree(dir_path.to_owned(), depth + 1, start);
        }
    }
}

#[cfg(test)]
mod tests {
    use std::path::Path;

    #[test]
    fn restoring_and_deleting_an_active_chat_keep_its_project_in_view() {
        let mut s = crate::tests::hermetic();
        for (id, path) in [(1, "/first"), (2, "/second")] {
            s.projects.push(super::Project { id, name: path.into(), path: path.into() });
            s.threads.push(super::Thread::new(id, path.into(), Some(id)));
        }
        s.open_chat(1);
        s.threads[1].archived = true;
        s.open_settings(super::SettingsSection::Archived);
        s.restore_thread(2);
        s.leave_settings();
        let restored = (s.active_thread, s.workspace_root());
        s.delete_thread(2);
        assert_eq!(
            (restored, (s.active_thread, s.workspace_root())),
            ((Some(2), Some("/second".into())), (Some(1), Some("/first".into())),)
        );
    }

    fn touch_exe(path: &Path) {
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, "#!/bin/sh\n").unwrap();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o755)).unwrap();
        }
    }

    /// From Finder, `PATH` is minimal: agents under nvm and OpenCode's own folder still show.
    #[test]
    fn detects_agents_in_version_manager_folders() {
        let home = std::env::temp_dir().join(format!("molly-test-home-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&home);
        // Windows starts an agent's `.cmd` or `.exe`, never a bare script.
        let exe = |name: &str| if cfg!(windows) { format!("{name}.cmd") } else { name.to_owned() };
        touch_exe(&home.join(".nvm/versions/node/v22.1.0/bin").join(exe("codex")));
        touch_exe(&home.join(".opencode/bin").join(exe("opencode")));
        let found = crate::agent::with_test_env(None, "/usr/bin:/bin", Some(&home), super::detect_providers);
        let path = |id: &str| found.iter().find(|p| p.id == id).and_then(|p| p.path.clone());
        // Homebrew's folders come before home's: a machine with the agent there finds that one.
        let brewed =
            |bin: &str| ["/opt/homebrew/bin", "/usr/local/bin"].iter().any(|d| Path::new(d).join(bin).is_file());
        if !brewed("codex") {
            assert_eq!(path("codex"), Some(home.join(".nvm/versions/node/v22.1.0/bin").join(exe("codex"))));
        }
        if !brewed("opencode") {
            assert_eq!(path("opencode"), Some(home.join(".opencode/bin").join(exe("opencode"))));
        }
        assert!(found.iter().filter(|p| p.id == "codex" || p.id == "opencode").all(|p| p.installed));
        // The login shell's `PATH` comes first once it's read.
        touch_exe(&home.join("login").join(exe("codex")));
        let login = home.join("login").to_string_lossy().into_owned();
        let found = crate::agent::with_test_env(Some(&login), "/usr/bin:/bin", Some(&home), super::detect_providers);
        assert_eq!(
            found.iter().find(|p| p.id == "codex").and_then(|p| p.path.clone()),
            Some(home.join("login").join(exe("codex")))
        );
        let _ = std::fs::remove_dir_all(&home);
    }

    /// An uninstalled agent can leave a link to nothing behind (`~/.opencode/bin/opencode`):
    /// that agent isn't installed.
    #[test]
    #[cfg(unix)]
    fn a_broken_link_is_not_an_installed_agent() {
        let home = std::env::temp_dir().join(format!("molly-test-broken-link-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&home);
        std::fs::create_dir_all(home.join(".opencode/bin")).unwrap();
        std::os::unix::fs::symlink(home.join("gone/opencode"), home.join(".opencode/bin/opencode")).unwrap();
        let found = crate::agent::with_test_env(None, "/usr/bin:/bin", Some(&home), super::detect_providers);
        let opencode = found.iter().find(|p| p.id == "opencode").unwrap();
        let brewed = ["/opt/homebrew/bin", "/usr/local/bin"].iter().any(|d| Path::new(d).join("opencode").is_file());
        if !brewed {
            assert!(!opencode.installed && opencode.path.is_none(), "{:?}", opencode.path);
        }
        assert_ne!(opencode.path, Some(home.join(".opencode/bin/opencode")));
        let _ = std::fs::remove_dir_all(&home);
    }
}
