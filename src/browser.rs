//! The in-app browser: Chromium (CEF) running in its own process (`crates/browser-engine`), drawn
//! into the rail through `browser-pane` (vendored from opencode-rune). This file owns the engine's
//! lifecycle and answers what pages ask of Molly: dialogs, permissions, sign-ins, menus, pop-ups,
//! other-app links, downloads and copies. `browser_view.rs` draws it.

use std::path::{Path, PathBuf};

use browser_pane::{
    BrowserHost, ContextMenuCommand, EngineStatus, Fault, PageContextMenu, PermissionDecision, PermissionStore,
    PreviewSpec, ZoomStore,
};
use rune::{Ime, Key, KeyEvent, TextEdit, Tx};

use crate::state::{Molly, RailTab, Route};
use crate::thread::{Item, ToolState};

/// The page's element: focus goes here when the page takes the keyboard.
pub const SURFACE_KEY: &str = "browser-surface";
pub const ADDRESS_KEY: &str = "browser-address";
pub const FIND_KEY: &str = "browser-find";
pub const PROMPT_KEY: &str = "browser-prompt-text";
pub const AUTH_USER_KEY: &str = "browser-auth-user";
pub const NOTE_KEY: &str = "browser-note";
/// The chat composer's field: page context lands there.
pub const COMPOSER_KEY: &str = "composer-input";

/// Most tabs Molly keeps open: each is a Chromium renderer.
pub const MAX_TABS: usize = 12;
pub const TAB_LIMIT: &str = "Close a browser tab before opening another.";

/// A page's right-click menu, open where it was asked for (page points).
pub struct Menu {
    pub tab: u64,
    pub menu: PageContextMenu,
}

pub struct Browser {
    pub host: BrowserHost,
    /// Molly's tabs, in strip order.
    pub tabs: Vec<u64>,
    /// The tab on screen; `None` is the start page (a new tab before its first address).
    pub active: Option<u64>,
    pub address: TextEdit,
    /// What the address field last took from the page, so a page's own navigation replaces the
    /// field's text only while the person isn't typing in it.
    pub address_from_page: String,
    pub address_focused: bool,
    pub menu: Option<Menu>,
    pub find: TextEdit,
    pub find_open: bool,
    pub prompt_text: TextEdit,
    pub prompt_for: Option<(u64, u64)>,
    pub auth_user: TextEdit,
    pub auth_pass: TextEdit,
    pub auth_for: Option<(u64, u64)>,
    /// A page asked to open a link in another app (`mailto:`, `zoommtg:`): it waits for a yes.
    pub app_link: Option<(u64, String)>,
    /// The files on this computer that tabs show, where the person knows them.
    files: std::collections::BTreeMap<u64, OnDisk>,
    /// Comments on pages for the chat.
    pub notes: crate::browser_notes::Notes,
    /// A note on the start page (the tab limit).
    pub status: Option<String>,
    /// The engine's folder and profile are set once (`setup`), before any page opens.
    homed: bool,
    /// Whether the browser showed at the last poll: showing it warms the engine.
    was_shown: bool,
    /// Tabs that are part of something else on screen (designs on a board), drawn beside the
    /// Browser's own.
    pub beside: Vec<u64>,
    /// One of those has the keyboard, so the tab on screen doesn't take it.
    pub typing_beside: bool,
    /// The person cancelled the setup: showing the browser doesn't start it again by itself.
    setup_cancelled: bool,
    #[cfg(windows)]
    drawing: DrawingState,
}

/// A file on this computer that a tab shows.
struct OnDisk {
    /// Where the person has it, even when the tab shows a copy.
    path: String,
    /// When it and what it loads had last changed, as the tab shows them.
    changed: Vec<Option<std::time::SystemTime>>,
}

impl OnDisk {
    fn new(path: &str) -> Self {
        OnDisk { changed: changed(path), path: path.to_owned() }
    }
}

#[cfg(windows)]
#[derive(Default)]
struct DrawingState {
    waiting: Option<(u64, rune::time::Instant)>,
    failed: bool,
}

#[cfg(windows)]
impl DrawingState {
    const TIMEOUT: std::time::Duration = std::time::Duration::from_secs(15);

    fn observe(&mut self, pending: Option<u64>, now: rune::time::Instant) -> Option<std::time::Duration> {
        let Some(id) = pending.filter(|_| !self.failed) else {
            self.waiting = None;
            return None;
        };
        if self.waiting.is_none_or(|(old, _)| old != id) {
            self.waiting = Some((id, now + Self::TIMEOUT));
        }
        let left = self.waiting.unwrap().1.saturating_duration_since(now);
        Some(left)
    }
}

impl Default for Browser {
    fn default() -> Self {
        Self {
            host: BrowserHost::new(),
            tabs: Vec::new(),
            active: None,
            address: TextEdit::new(""),
            address_from_page: String::new(),
            address_focused: false,
            menu: None,
            find: TextEdit::new(""),
            find_open: false,
            prompt_text: TextEdit::new(""),
            prompt_for: None,
            auth_user: TextEdit::new(""),
            auth_pass: secret(),
            auth_for: None,
            app_link: None,
            files: Default::default(),
            notes: Default::default(),
            status: None,
            homed: false,
            was_shown: false,
            beside: Vec::new(),
            typing_beside: false,
            setup_cancelled: false,
            #[cfg(windows)]
            drawing: DrawingState::default(),
        }
    }
}

/// An empty field whose text never shows, copies or stays in memory after it's cleared.
fn secret() -> TextEdit {
    let mut edit = TextEdit::new("");
    edit.set_secure(true);
    edit
}

/// Chords Molly keeps while a page has the keyboard (the page never sees them).
fn molly_shortcut(ev: &KeyEvent) -> bool {
    let Key::Command(c) = ev.key else { return false };
    if ev.mods.alt {
        return c.eq_ignore_ascii_case(&'i');
    }
    matches!(
        c.to_ascii_lowercase(),
        'k' | ',' | 'n' | '/' | 'b' | 't' | 'w' | 'l' | 'r' | 'f' | '.' | '[' | ']' | '{' | '}'
    )
}

/// Where the engine keeps its versions, profile and sockets: Molly's own folders
/// (`RUNE_DIRS_ROOT` moves them with the rest of Molly's data).
fn engine_dirs() -> Option<rune::dirs::AppDirs> {
    rune::dirs::AppDirs::new(crate::store::APP_ID)
}

/// A JSON file in Molly's data folder that the pane reads and writes whole (site zoom levels,
/// site permissions).
fn kept_file(name: &str) -> Option<PathBuf> {
    Some(engine_dirs()?.data().join("browser").join(name))
}

fn read_kept(path: &Path) -> Option<String> {
    std::fs::read_to_string(path).ok()
}

fn write_kept(path: &Path, text: &str) {
    let _ = crate::store::write_atomic(path, text.as_bytes());
}

/// `~/Downloads/<name>`, numbered when the name is taken (`name (2).ext`).
fn download_path(name: &str) -> Option<PathBuf> {
    download_path_in(engine_dirs()?.downloads()?, name)
}

fn download_path_in(dir: &Path, name: &str) -> Option<PathBuf> {
    std::fs::create_dir_all(dir).ok()?;
    let clean: String = name
        .chars()
        .map(|ch| if matches!(ch, '/' | '\\' | ':' | '\0') || ch.is_control() { '_' } else { ch })
        .collect();
    let clean = clean.trim().trim_start_matches('.').to_owned();
    let clean = if clean.is_empty() { "download".to_owned() } else { clean };
    let first = dir.join(&clean);
    if !first.exists() {
        return Some(first);
    }
    let (stem, ext) = match clean.rsplit_once('.') {
        Some((s, e)) if !s.is_empty() => (s.to_owned(), format!(".{e}")),
        _ => (clean.clone(), String::new()),
    };
    (2..1000).map(|n| dir.join(format!("{stem} ({n}){ext}"))).find(|p| !p.exists())
}

/// Opens `url` with the desktop's default app for it (the default browser for web pages).
pub fn open_external(url: &str) {
    crate::desktop::open(url);
}

/// What one [`Browser::step`] leaves for the window: a redraw, a timer, copies, a notice.
#[derive(Default)]
pub struct Step {
    pub changed: bool,
    pub wake: Option<std::time::Duration>,
    pub copy_texts: Vec<String>,
    pub copy_images: Vec<rune::ClipboardImage>,
    pub toast: Option<String>,
    /// What the comments on the page left to do.
    pub notes: crate::browser_notes::Out,
}

/// A short, readable name for what the engine is doing, for the pane's empty states.
pub enum Phase {
    /// The page draws.
    Page,
    Starting,
    Downloading {
        done: u64,
        total: Option<u64>,
    },
    Verifying,
    Paused(String),
    NotInstalled,
    Unsupported,
    /// Why it failed: the view words it for people (`browser_view::failure`).
    Failed(Fault),
}

impl Browser {
    /// Once, with the window's waker: where the engine lives, what Molly keeps from it, and the
    /// chords that stay Molly's.
    pub fn setup(&mut self, waker: rune::Waker) {
        if !self.homed {
            self.homed = true;
            if let Some(dirs) = engine_dirs() {
                browser_pane::installer::set_home(dirs);
            }
            if let Some(path) = kept_file("site-zoom.json") {
                let (r, w) = (path.clone(), path);
                self.host.remember_site_zoom(ZoomStore {
                    read: Box::new(move || read_kept(&r)),
                    write: Box::new(move |levels| write_kept(&w, &levels)),
                });
            }
            if let Some(path) = kept_file("site-permissions.json") {
                let (r, w) = (path.clone(), path);
                self.host.remember_site_permissions(PermissionStore {
                    read: Box::new(move || read_kept(&r)),
                    write: Box::new(move |json| write_kept(&w, &json)),
                });
            }
        }
        self.host.set_waker(waker);
        self.host.set_shell_shortcut(molly_shortcut);
        // A last tab closed leaves the engine up for a minute, so the next page skips its start.
        self.host.set_keep_engine(true);
    }

    pub fn phase(&self) -> Phase {
        #[cfg(windows)]
        if self.drawing.failed {
            return Phase::Failed(Fault::Drawing);
        }
        match self.host.status() {
            EngineStatus::Ready => Phase::Page,
            EngineStatus::Unchecked | EngineStatus::Installed | EngineStatus::Connecting => Phase::Starting,
            EngineStatus::Downloading { downloaded_bytes, total_bytes } => {
                Phase::Downloading { done: downloaded_bytes, total: total_bytes }
            }
            EngineStatus::Verifying => Phase::Verifying,
            EngineStatus::Paused(reason) => Phase::Paused(reason.describe().to_owned()),
            EngineStatus::NotInstalled => Phase::NotInstalled,
            EngineStatus::Unsupported => Phase::Unsupported,
            // No source in this build at all reads as not installed; a source with nothing for
            // this Mac is a failure with its own words and the Mac's browser as the next step.
            EngineStatus::Failed(f)
                if matches!(f.fault, Fault::NotPublished) && !BrowserHost::engine_downloadable() =>
            {
                Phase::NotInstalled
            }
            EngineStatus::Failed(f) => Phase::Failed(f.fault),
        }
    }

    /// Stops the browser's download. "Set up the browser" goes on from what it has.
    pub fn cancel_setup(&mut self) {
        self.setup_cancelled = true;
        self.host.cancel_install();
    }

    pub fn active_tab(&self) -> Option<&browser_pane::BrowserTab> {
        self.host.tab(self.active?)
    }

    pub fn submit_address(&mut self) {
        let raw = self.address.text.clone();
        if let Some(why) = browser_pane::refusal(&browser_pane::resolve_address(&raw), &[]) {
            self.status = Some(why.agent_message(false).to_owned());
            return;
        }
        self.go(&raw);
    }

    /// Opens `raw` (an address, a host, or words to search for) in the tab on screen, or in a new
    /// tab from the start page.
    pub fn go(&mut self, raw: &str) {
        let raw = raw.trim();
        if raw.is_empty() {
            return;
        }
        self.clear_status();
        let url = browser_pane::resolve_address(raw);
        #[cfg(windows)]
        if matches!(self.phase(), Phase::Failed(Fault::Drawing)) {
            if url.starts_with("http://") || url.starts_with("https://") {
                open_external(&url);
            }
            return;
        }
        match self.active.filter(|id| self.host.tab(*id).is_some()) {
            Some(id) => self.host.navigate(id, &url),
            None if self.at_capacity() => {
                self.status = Some(TAB_LIMIT.into());
                return;
            }
            None => {
                let id = self.host.open_tab(&url);
                self.adopt(id, None);
            }
        }
        self.address = TextEdit::new(url.clone());
        self.address_from_page = url;
        self.menu = None;
    }

    /// Puts a tab the host opened into Molly's strip, after `beside` when given, and shows it.
    fn adopt(&mut self, id: u64, beside: Option<u64>) {
        if self.tabs.contains(&id) {
            self.active = Some(id);
            return;
        }
        let at = beside.and_then(|b| self.tabs.iter().position(|&t| t == b)).map_or(self.tabs.len(), |i| i + 1);
        self.tabs.insert(at, id);
        self.active = Some(id);
        self.clear_status();
    }

    pub fn at_capacity(&self) -> bool {
        self.tabs.len() >= MAX_TABS
    }

    fn clear_status(&mut self) {
        self.status = None;
    }

    pub fn open_beside(&mut self, url: &str, beside: u64) -> bool {
        if self.at_capacity() {
            return false;
        }
        let id = self.host.open_tab(url);
        self.adopt(id, Some(beside));
        true
    }

    /// Opens a closed tab's page again, at the end of the strip.
    pub fn open_again(&mut self, url: &str) -> Option<u64> {
        if self.at_capacity() {
            return None;
        }
        let id = self.host.open_tab(url);
        self.adopt(id, None);
        self.sync_address(true);
        Some(id)
    }

    /// Opens a file on this computer in a tab of its own, or loads it again where it's already open.
    fn open_file(&mut self, file: PreviewSpec, path: &str) -> bool {
        if let Some(open) = self.tabs.iter().copied().find(|&t| self.file_in(t) == Some(path)) {
            self.load_file(open, file, path);
            self.select(open);
            return true;
        }
        if self.at_capacity() {
            return false;
        }
        let id = self.host.open_preview_tab(&crate::desktop::file_url(path), file, false);
        self.files.insert(id, OnDisk::new(path));
        self.adopt(id, None);
        self.sync_address(true);
        true
    }

    /// Shows the file as it is now. The engine reads one only as its tab opens.
    fn load_file(&mut self, tab: u64, file: PreviewSpec, path: &str) {
        self.host.reopen_tab_as_preview(tab, &crate::desktop::file_url(path), file);
        self.files.insert(tab, OnDisk::new(path));
    }

    /// Loads the files that changed since their tab showed them, as when the agent works on one.
    pub fn refresh_files(&mut self) {
        let tabs = self
            .tabs
            .iter()
            .filter(|&&tab| self.file_in(tab).is_some_and(|path| self.files[&tab].changed != changed(path)));
        for (tab, path) in tabs.map(|&tab| (tab, self.files[&tab].path.clone())).collect::<Vec<_>>() {
            if let Some(file) = preview(&path) {
                self.load_file(tab, file, &path);
            }
        }
    }

    /// The file `tab` shows, until it goes to another page.
    fn file_in(&self, tab: u64) -> Option<&str> {
        let path = self.files.get(&tab)?.path.as_str();
        let at = self.host.tab(tab).filter(|t| t.preview_spec.is_some())?;
        let name = |url: &str| url.rsplit('/').next().map(str::to_owned);
        (name(&at.url) == name(&crate::desktop::file_url(path))).then_some(path)
    }

    /// Where `tab` is, for its address field: a file shown from a copy is where the person has it.
    pub fn address_of(&self, tab: &browser_pane::BrowserTab) -> String {
        self.file_in(tab.id).map_or_else(|| tab.url.clone(), crate::desktop::file_url)
    }

    /// What `tab` is called in the strip.
    pub fn name_of(&self, tab: &browser_pane::BrowserTab) -> String {
        let file = self.file_in(tab.id).filter(|_| tab.title.is_empty() || tab.title.contains('/'));
        file.map_or_else(|| tab.label(), crate::media::name)
    }

    /// Whether a page can open here now, with nothing to download first.
    fn set_up(&self) -> bool {
        self.homed && browser_pane::installer::installed().is_some() && crate::browser_view::unready(self).is_none()
    }

    pub fn new_tab(&mut self) -> bool {
        if self.at_capacity() {
            return false;
        }
        self.clear_status();
        self.active = None;
        self.address = TextEdit::new("");
        self.address_from_page.clear();
        self.menu = None;
        self.find_open = false;
        true
    }

    pub fn select(&mut self, id: u64) {
        if self.tabs.contains(&id) {
            self.clear_status();
            let switched = self.active != Some(id);
            self.active = Some(id);
            self.menu = None;
            self.sync_address(switched || !self.address_focused);
        }
    }

    pub fn close(&mut self, id: u64) {
        let Some(i) = self.tabs.iter().position(|&t| t == id) else { return };
        self.tabs.remove(i);
        let url = self.host.tab(id).map(|t| t.url.clone()).unwrap_or_default();
        self.notes.close_tab(id, &url);
        self.host.close_tab(id);
        self.files.remove(&id);
        if self.menu.as_ref().is_some_and(|m| m.tab == id) {
            self.menu = None;
        }
        if self.app_link.as_ref().is_some_and(|(t, _)| *t == id) {
            self.app_link = None;
        }
        if self.active == Some(id) {
            self.active = self.tabs.get(i).or_else(|| self.tabs.get(i.wrapping_sub(1))).copied();
            self.sync_address(true);
        }
    }

    /// Shows the next (`forward`) or previous tab, wrapping around.
    pub fn cycle(&mut self, forward: bool) {
        let Some(at) = self.active.and_then(|a| self.tabs.iter().position(|&t| t == a)) else { return };
        let Some(next) = crate::navigation::adjacent(Some(at), self.tabs.len(), forward) else { return };
        self.select(self.tabs[next]);
    }

    pub fn back(&mut self) {
        if let Some(id) = self.active {
            self.host.back(id);
        }
    }

    pub fn forward(&mut self) {
        if let Some(id) = self.active {
            self.host.forward(id);
        }
    }

    /// Reloads the page, or stops it while it loads.
    pub fn reload_or_stop(&mut self, ignore_cache: bool) {
        let Some(id) = self.active else { return };
        if self.host.tab(id).is_some_and(|t| t.loading) {
            self.host.stop(id);
        } else if let Some((path, file)) = self.file_in(id).and_then(|path| Some((path.to_owned(), preview(path)?))) {
            self.load_file(id, file, &path);
        } else if ignore_cache {
            self.host.reload_ignore_cache(id);
        } else {
            self.host.reload(id);
        }
    }

    /// Keeps the address field on the page's URL, unless the person is typing in it.
    fn sync_address(&mut self, force: bool) {
        let url = self.active_tab().map(|t| self.address_of(t)).unwrap_or_default();
        let url = if url == "about:blank" { String::new() } else { url };
        if force || (!self.address_focused && url != self.address_from_page) {
            self.address = TextEdit::new(url.clone());
            self.address_from_page = url;
        }
    }

    pub fn find_step(&mut self, forward: bool) {
        let Some(id) = self.active else { return };
        let query = self.find.text.clone();
        if query.is_empty() {
            self.host.stop_find(id, false);
            return;
        }
        let next = self.host.tab(id).is_some_and(|t| t.find.query() == query && t.find.matches().is_some());
        self.host.find(id, &query, forward, false, next, true);
    }

    pub fn close_find(&mut self) {
        self.find_open = false;
        if let Some(id) = self.active {
            self.host.stop_find(id, false);
        }
    }

    /// Answers the page's open right-click menu: `None` closes it.
    pub fn menu_action(&mut self, command: Option<ContextMenuCommand>) {
        if let Some(m) = self.menu.take() {
            self.host.run_context_menu_action(m.tab, m.menu.id, command);
        }
    }

    pub fn answer_dialog(&mut self, tab: u64, id: u64, accept: bool, stop: bool) {
        let text = if self.prompt_for == Some((tab, id)) { self.prompt_text.text.clone() } else { String::new() };
        self.host.answer_dialog(tab, id, accept, text, stop);
        self.prompt_for = None;
        self.prompt_text = TextEdit::new("");
    }

    pub fn answer_permission(&mut self, tab: u64, id: u64, decision: PermissionDecision) {
        self.host.answer_permission(tab, id, decision);
    }

    pub fn answer_auth(&mut self, tab: u64, id: u64, sign_in: bool) {
        let credentials = sign_in.then(|| (self.auth_user.text.clone(), self.auth_pass.text.clone()));
        self.host.answer_auth(tab, id, credentials);
        self.auth_for = None;
        self.auth_user = TextEdit::new("");
        self.auth_pass = secret();
    }

    /// Opens the pop-up the page wasn't allowed to open on its own, in a new tab.
    pub fn open_blocked_popup(&mut self, tab: u64) {
        if self.at_capacity() {
            return;
        }
        if let Some(url) = self.host.take_blocked_popup_url(tab) {
            self.open_beside(&url, tab);
        }
    }

    /// Every frame: the engine's news, the prompts' timers, and what pages asked for.
    pub fn poll(&mut self, shown: bool, tx: &mut Tx) -> (bool, Option<String>, crate::browser_notes::Out) {
        let out = self.step(shown);
        if let Some(wait) = out.wake {
            tx.wake_after(wait);
        }
        for text in out.copy_texts {
            tx.copy(text);
        }
        for image in out.copy_images {
            tx.copy_rich(rune::ClipboardContent::default().with_image(image));
        }
        (out.changed, out.toast, out.notes)
    }

    /// [`Browser::poll`]'s work, with what it leaves for the window returned instead of done.
    pub fn step(&mut self, shown: bool) -> Step {
        let mut out = Step::default();
        let toast = &mut out.toast;
        let now = rune::time::Instant::now();
        // The engine starts as the browser first shows, so the first page doesn't wait for it: the
        // installed one, or (from a build that names a download) a download with its progress on
        // screen. Without either, the pane says so before the first address. Never in tests or
        // snapshots.
        if shown && !self.was_shown && self.tabs.is_empty() && self.homed && !cfg!(test) && !rune::is_headless() {
            if BrowserHost::engine_downloadable() && browser_pane::installer::installed().is_none() {
                if !self.setup_cancelled {
                    self.host.start_install();
                }
            } else {
                self.host.prepare(std::time::Duration::from_secs(60));
            }
        }
        self.was_shown = shown;
        let (quiet, _, _) = self.host.quiet_snapshot();
        let mut changed = !quiet && self.host.poll();
        #[cfg(windows)]
        let drawing_wake = {
            let status = self.host.status();
            let drawing = status == EngineStatus::Ready || (status.is_hung() && self.drawing.waiting.is_some());
            let pending = (shown && drawing)
                .then(|| self.active_tab())
                .flatten()
                .filter(|tab| tab.has_engine_tab() && !tab.surface.has_frame())
                .map(|tab| tab.id);
            let wake = self.drawing.observe(pending, now);
            let stopped = self.active_tab().is_some_and(|tab| tab.has_engine_tab())
                && matches!(status,
                EngineStatus::Failed(f) if matches!(f.fault, Fault::Stopped { .. } | Fault::Exited(_) | Fault::Drawing));
            if !self.drawing.failed && (stopped || wake.is_some_and(|wait| wait.is_zero())) {
                self.drawing.waiting = None;
                self.drawing.failed = !self.host.retry_windows_drawing();
                changed = true;
                None
            } else {
                wake
            }
        };
        let (tick, wake) = self.host.prompt_tick_or_wake(now);
        if tick {
            let (c, next) = self.host.tick_prompts(now);
            changed |= c;
            out.wake = next.map(|at| at.saturating_duration_since(now));
        } else if let Some(at) = wake {
            out.wake = Some(at.saturating_duration_since(now));
        }
        #[cfg(windows)]
        if let Some(wait) = drawing_wake {
            out.wake = Some(out.wake.map_or(wait, |current| current.min(wait)));
        }
        // A cursor change held back while the page scrolls shows once the scroll settles.
        if let Some(at) = self.host.scroll_cursor_wake_at() {
            let wait = at.saturating_duration_since(now);
            out.wake = Some(out.wake.map_or(wait, |w| w.min(wait)));
        }
        let mut notes = self.step_notes();
        changed |= notes.changed;
        if notes.toast.is_some() {
            *toast = notes.toast.take();
        }
        if let Some(wait) = notes.wake {
            out.wake = Some(out.wake.map_or(wait, |w| w.min(wait)));
        }
        out.notes = notes;

        if self.host.has_closed_tabs() {
            let closed: Vec<u64> = self.host.drain_closed_tabs().map(|(id, _)| id).collect();
            for id in closed {
                self.close(id);
            }
            changed = true;
        }
        if self.host.has_popup_opens() {
            let popups: Vec<_> = self.host.drain_popup_opens().collect();
            for p in popups {
                // A design opens nothing, whatever its page asks for.
                if !self.owns(p.opener_tab_id) {
                    continue;
                }
                let keep = self.active;
                if !self.open_beside(&p.url, p.opener_tab_id) {
                    *toast = Some(TAB_LIMIT.into());
                    continue;
                }
                if p.background {
                    self.active = keep;
                }
            }
            changed = true;
        }
        if self.host.has_download_only_tabs() {
            let tabs: Vec<u64> = self.host.drain_download_only_tabs().collect();
            for id in tabs {
                self.close(id);
            }
            changed = true;
        }
        if self.host.has_app_links() {
            let links: Vec<_> = self.host.drain_app_links().collect();
            self.offer_app_link(links, cfg!(windows));
            changed = true;
        }
        while let Some(req) = self.host.pop_download_save_request() {
            match download_path(&req.name) {
                Some(path) => {
                    let name = path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
                    self.host.answer_download_save(req.tab_id, req.id, Some(path.to_string_lossy().into_owned()));
                    *toast = Some(format!("Saving {name} to Downloads"));
                }
                None => {
                    self.host.answer_download_save(req.tab_id, req.id, None);
                    *toast = Some("Molly couldn't find your Downloads folder.".to_owned());
                }
            }
            changed = true;
        }
        if self.host.has_context_menus() {
            let menus: Vec<_> = self.host.drain_context_menus().collect();
            for (tab, menu) in menus {
                // A menu still open closes before the next one shows.
                self.menu_action(None);
                if shown && Some(tab) == self.active {
                    self.menu = Some(Menu { tab, menu });
                } else {
                    self.host.run_context_menu_action(tab, menu.id, None);
                }
            }
            changed = true;
        }
        if self.host.has_copied_texts() {
            out.copy_texts.extend(self.host.drain_copied_texts());
        }
        if self.host.has_copied_images() {
            for item in self.host.drain_copied_images().collect::<Vec<_>>() {
                let image = item
                    .ok()
                    .and_then(|png| base64::Engine::decode(&base64::engine::general_purpose::STANDARD, png).ok())
                    .and_then(rune::ClipboardImage::from_png);
                match image {
                    Some(image) => out.copy_images.push(image),
                    None => out.toast = Some("Molly couldn't copy that image.".to_owned()),
                }
            }
        }

        // A page's prompt or sign-in starts with the page's own default text, empty fields.
        if let Some(t) = self.active_tab() {
            let dialog = t.prompts.dialog.open().map(|d| (t.id, d.id, d.default_text.clone()));
            let auth = t.prompts.auth.active().map(|q| (t.id, q.challenge.id));
            if let Some((tab, id, default)) = dialog.filter(|(tab, id, _)| self.prompt_for != Some((*tab, *id))) {
                self.prompt_for = Some((tab, id));
                self.prompt_text = TextEdit::new(default);
                changed = true;
            }
            if let Some(key) = auth.filter(|key| self.auth_for != Some(*key)) {
                self.auth_for = Some(key);
                self.auth_user = TextEdit::new("");
                self.auth_pass = secret();
                changed = true;
            }
        }

        self.show_tabs(shown);
        if shown
            && !self.typing_beside
            && let Some(id) = self.active
        {
            changed |= self.host.focus_tab(id);
        }
        let before = self.address_from_page.clone();
        self.sync_address(false);
        out.changed = changed | (before != self.address_from_page);
        out
    }

    /// Offers the last link that one of the tabs wants to open in another app. On Windows only one
    /// that [`open_external`] opens there.
    fn offer_app_link(&mut self, links: Vec<(u64, String)>, windows: bool) {
        use browser_pane::policy::{AppSchemeSource, is_confirmed_app_scheme_url};
        let opens = |url: &str| !windows || is_confirmed_app_scheme_url(url, AppSchemeSource::Page);
        if let Some(link) = links.into_iter().rfind(|(tab, url)| self.owns(*tab) && opens(url)) {
            self.app_link = Some(link);
        }
    }

    /// Whether `tab` is one of the strip's, not a page that runs for something else.
    fn owns(&self, tab: u64) -> bool {
        self.tabs.contains(&tab) && self.host.tab(tab).is_some()
    }

    /// Only the tab on screen, and the ones `beside` it, render at full speed; the rest wait,
    /// frozen, until they show.
    fn show_tabs(&mut self, shown: bool) {
        let visible: Vec<u64> = self.active.filter(|_| shown).into_iter().chain(self.beside.iter().copied()).collect();
        self.host.set_visible_tabs(&visible);
    }

    /// IME composition for the page that has the keyboard.
    pub fn ime(&mut self, ime: &Ime) -> bool {
        let Some(id) = self.host.focused_surface_tab_id(SURFACE_KEY) else { return false };
        let blocked =
            self.host.tab(id).is_none_or(|t| t.prompts.dialog.open().is_some() || t.prompts.auth.active().is_some());
        !blocked && self.host.send_tab_ime_needs_dispatch(id, ime) && self.host.send_tab_ime(id, ime)
    }

    /// The app quits: pages end, and the engine's download (if one runs) closes its files.
    pub fn shutdown(&mut self) {
        self.host.quit();
        browser_pane::installer::quit();
        browser_pane::installer::quit_wait();
    }
}

/// Loads a page of this computer's own in the packaged browser, for the scripts that check a packaged Molly.
pub fn verify_bundled_browser(port: u16) -> Result<(), String> {
    use std::sync::Arc;
    use std::time::{Duration, Instant};

    if std::env::var_os("RUNE_DIRS_ROOT").is_none() || BrowserHost::engine_downloadable() {
        return Err("needs a scratch data root and no configured engine download".into());
    }
    let mut browser = Browser::default();
    browser.setup(Arc::new(|| {}));
    let url = format!("http://127.0.0.1:{port}/");
    browser.go(&url);
    let deadline = Instant::now() + Duration::from_secs(30);
    let result = loop {
        browser.step(true);
        if browser.active_tab().is_some_and(|t| t.title == "Molly offline browser smoke" && !t.loading) {
            break Ok(());
        }
        if let Phase::Failed(why) = browser.phase() {
            break Err(why.to_string());
        }
        if Instant::now() >= deadline {
            break Err(format!("timed out loading the page: {:?}", browser.host.status()));
        }
        std::thread::sleep(Duration::from_millis(10));
    };
    browser.shutdown();
    result
}

/// How a tab shows the file at `path`: from its own folder, so a page reads what lies beside it and
/// nothing else on this computer. `None` for one it can't show whole: a page with parts from the
/// web, which it goes without, a film the engine has no decoder for, or another kind of file.
fn preview(path: &str) -> Option<PreviewSpec> {
    let file = Path::new(path);
    let (kind, _) = browser_pane::policy::preview::mime_for_path(path);
    let page = match kind {
        "text/html" => {
            Some(std::fs::read_to_string(file).ok().filter(|html| crate::design::source::outside(html).is_empty())?)
        }
        "video/webm" | "video/ogg" | "audio/mpeg" | "audio/wav" => None,
        _ => return None,
    };
    let safe = |folder: &Path| {
        let home = crate::github_clone::home_dir().map(|h| h.to_string_lossy().into_owned());
        browser_pane::policy::resolve_safe_local_workspace_root(&folder.to_string_lossy(), home.as_deref())
    };
    let root = safe(file.parent()?).or_else(|| safe(&copied(file, &page?, &pages_dir()?)?))?;
    Some(PreviewSpec::Local { root, document: file.file_name()?.to_str()?.to_owned() })
}

/// When the file at `path`, and what a page there loads from beside it, last changed.
fn changed(path: &str) -> Vec<Option<std::time::SystemTime>> {
    let at = |file: &Path| std::fs::metadata(file).and_then(|m| m.modified()).ok();
    let file = Path::new(path);
    let html = Some(file)
        .filter(|f| crate::board::design::is_page_file(f))
        .and_then(|f| std::fs::read_to_string(f).ok())
        .unwrap_or_default();
    let beside = crate::design::source::beside(&html);
    std::iter::once(at(file)).chain(beside.iter().map(|name| at(&file.with_file_name(name)))).collect()
}

/// Copies a page that needs nothing beside it into a folder of its own under `dir`. Its own folder
/// can be one no page should read: a chat without a project works in the home folder.
fn copied(file: &Path, html: &str, dir: &Path) -> Option<PathBuf> {
    use std::hash::{Hash, Hasher};
    if !crate::design::source::beside(html).is_empty() {
        return None;
    }
    let mut name = std::hash::DefaultHasher::new();
    file.hash(&mut name);
    let dir = dir.join(format!("{:016x}", name.finish()));
    std::fs::create_dir_all(&dir).ok()?;
    std::fs::write(dir.join(file.file_name()?), html).ok()?;
    Some(dir)
}

/// Where those copies are, for as long as the system keeps them.
fn pages_dir() -> Option<PathBuf> {
    rune::dirs::AppDirs::new(crate::store::APP_ID).map(|d| d.cache().join("pages"))
}

/// The pages the agent made or changed in a chat on this computer, the last first, each as often as
/// it did.
fn pages_made(t: &crate::thread::Thread) -> impl Iterator<Item = String> + '_ {
    t.items.iter().rev().filter(|_| t.host.is_none()).flat_map(|item| {
        let Item::Tool { name, summary, state: ToolState::Done, diffs, .. } = item else { return Vec::new() };
        let made = crate::agent::page_made(name, summary, diffs).into_iter();
        made.chain(diffs.iter().map(|d| d.path.as_str()).filter(|p| crate::board::design::is_page_file(p.as_ref())))
            .map(|page| crate::shown::resolve(page, t.cwd.as_deref()).to_string_lossy().into_owned())
            .collect()
    })
}

impl Molly {
    /// Opens a page or a recording on this computer beside the chat, or in the computer's own app
    /// for it when Molly's browser isn't set up or can't show it whole.
    pub fn open_file(&mut self, path: &str, tx: &mut Tx) {
        if !Path::new(path).is_file() {
            return self.notify(crate::pages::attachments::FILE_GONE);
        }
        let Some(file) = self.browser.set_up().then_some(path).and_then(preview) else {
            if tx.open_path(path).is_err() {
                return self.notify(format!("Couldn’t open {}.", crate::media::name(path)));
            }
            if !crate::board::design::is_page_file(path.as_ref()) {
                return;
            }
            let page = path.to_owned();
            self.try_spawn_job(move || {
                let opens = crate::desktop::opens("text/html");
                Box::new(move |s: &mut Molly| {
                    if !opens {
                        s.read_page_instead(&page);
                    }
                })
            });
            return;
        };
        self.route = crate::state::Route::Chat;
        self.show_browser();
        if !self.browser.open_file(file, path) {
            self.notify(TAB_LIMIT);
        }
    }

    /// No app here opens web pages. Molly's own browser can be set up where the page will be; without
    /// one to download, what's in the page is better than nothing at all.
    pub(crate) fn read_page_instead(&mut self, path: &str) {
        self.route = Route::Chat;
        if let Some(file) = BrowserHost::engine_downloadable().then_some(path).and_then(preview) {
            self.show_browser();
            if !self.browser.open_file(file, path) {
                self.notify(TAB_LIMIT);
            }
            return;
        }
        if !self.rail.is_open() {
            self.rail.toggle();
        }
        self.rail_tab = RailTab::Files;
        self.sync_files();
        self.open_rail_file_at(path, None);
        self.notify("No app on this computer opens web pages, so this is its code. Install a web browser to see it.");
    }

    /// The page or file open beside the chat, by its path on this computer.
    pub(crate) fn beside(&self) -> Option<&str> {
        if self.was_beside.is_some() {
            return self.was_beside.as_deref();
        }
        if !self.rail.is_open() || self.current_thread().is_some_and(|t| t.host.is_some()) {
            return None;
        }
        match self.rail_tab {
            RailTab::Browser => self.browser.active.and_then(|tab| self.browser.file_in(tab)),
            RailTab::Files => self.rail_preview.as_ref().map(|file| file.path.as_str()),
            _ => None,
        }
    }

    /// Puts back what was beside the chat when Molly closed, if it's still there.
    pub fn reopen_beside(&mut self) {
        let Some(path) = self.was_beside.take().filter(|path| self.rail.is_open() && Path::new(path).is_file()) else {
            return;
        };
        match self.rail_tab {
            RailTab::Browser if self.browser.set_up() => {
                if let Some(file) = preview(&path) {
                    self.browser.open_file(file, &path);
                }
            }
            RailTab::Files => self.open_rail_file(&path),
            _ => {}
        }
    }

    /// The pages the agent made or changed in this chat, the last one first.
    pub(crate) fn chat_pages(&self) -> Vec<String> {
        const MOST: usize = 5;
        let mut pages = Vec::new();
        for page in self.current_thread().into_iter().flat_map(pages_made) {
            if !pages.contains(&page) {
                pages.push(page);
            }
            if pages.len() == MOST {
                break;
            }
        }
        pages
    }

    /// `path` is a page the agent made or changed in that chat.
    pub(crate) fn made_page(&self, chat: usize, path: &Path) -> bool {
        self.threads.iter().filter(|t| t.id == chat).flat_map(pages_made).any(|page| Path::new(&page) == path)
    }

    /// Whether the browser is on screen: the chat's rail is open on its Browser tab.
    pub fn browser_shown(&self) -> bool {
        matches!(self.route, Route::Chat)
            && self.rail.is_open()
            && self.rail_tab == RailTab::Browser
            && !self.onboarding.is_open()
    }

    pub fn poll_browser(&mut self, tx: &mut Tx) -> bool {
        let shown = self.browser_shown();
        self.sync_notes();
        let (mut changed, toast, notes) = self.browser.poll(shown, tx);
        changed |= self.poll_browser_agent();
        changed |= self.poll_designs(shown, tx);
        changed |= self.land_notes(notes, tx);
        if let Some(message) = toast {
            self.notify(message);
        }
        changed
    }

    /// Moves the designs along. They run in the Browser's engine, in tabs it doesn't show.
    fn poll_designs(&mut self, browser_shown: bool, tx: &mut Tx) -> bool {
        let on_screen = self.board_showing();
        // Someone who cancelled the browser's setup isn't given it by a design either.
        self.designs.live.held = self.browser.setup_cancelled && matches!(self.browser.phase(), Phase::NotInstalled);
        let out = self.designs.live.step(&mut self.browser.host, &self.designs.store, on_screen, self.ui_scale);
        (self.browser.beside, self.browser.typing_beside) =
            (self.designs.live.visible(), self.designs.live.has_keyboard());
        self.browser.show_tabs(browser_shown);
        if let Some(wait) = out.wake {
            tx.wake_after(wait);
        }
        let changed = out.changed || !out.events.is_empty();
        self.design_events(out.events, tx);
        changed
    }

    /// Browser chords while the browser shows (`molly_shortcut` keeps them from the page).
    pub fn browser_key(&mut self, ev: &KeyEvent, tx: &mut Tx) -> bool {
        if !self.browser_shown() || self.overlay.is_some() {
            return false;
        }
        let b = &mut self.browser;
        if ev.key == Key::Escape && b.menu.is_some() {
            b.menu_action(None);
            return true;
        }
        if ev.key == Key::Escape && self.notes_key(ev, tx) {
            return true;
        }
        let b = &mut self.browser;
        if ev.key == Key::Escape && b.find_open {
            b.close_find();
            tx.focus(SURFACE_KEY, false);
            return true;
        }
        let Key::Command(c) = ev.key else { return false };
        // ⌃ beside ⌘ is a different chord on a Mac; elsewhere Ctrl is the command key itself.
        if ev.mods.alt || (cfg!(target_os = "macos") && ev.mods.ctrl) {
            return false;
        }
        match (c.to_ascii_lowercase(), ev.mods.shift) {
            ('t', false) => {
                if b.new_tab() {
                    tx.focus(ADDRESS_KEY, false);
                } else {
                    self.notify(TAB_LIMIT);
                }
            }
            ('w', false) => match b.active {
                Some(id) => b.close(id),
                None => return false,
            },
            ('l', false) => tx.focus(ADDRESS_KEY, false),
            ('r', shifted) => b.reload_or_stop(shifted),
            ('f', false) if b.active.is_some() => {
                b.find_open = true;
                tx.focus(FIND_KEY, false);
            }
            ('[', false) => b.back(),
            (']', false) => b.forward(),
            ('[' | '{', true) => b.cycle(false),
            (']' | '}', true) => b.cycle(true),
            _ => return false,
        }
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_page_s_link_is_offered_where_it_opens() {
        let offered = |links: &[&str], windows: bool| {
            let mut browser = Browser::default();
            let _messages = browser.host.capture_sent();
            let tab = browser.host.open_tab("https://example.test");
            browser.tabs.push(tab);
            browser.offer_app_link(links.iter().map(|url| (tab, url.to_string())).collect(), windows);
            browser.app_link.map(|(_, url)| url)
        };
        let (mail, game) = ("mailto:ann@example.com?subject=Hello", "steam://run/1");
        for windows in [true, false] {
            assert_eq!(offered(&[mail], windows).as_deref(), Some(mail));
        }
        assert_eq!(offered(&[game], true), None);
        assert_eq!(offered(&[game], false).as_deref(), Some(game));
        assert_eq!(offered(&[mail, game], true).as_deref(), Some(mail));
        assert_eq!(offered(&[mail, game], false).as_deref(), Some(game));
    }

    #[cfg(windows)]
    #[test]
    fn missing_first_frame_times_out_once_and_a_frame_cancels_it() {
        let mut browser = Browser::default();
        let _messages = browser.host.capture_sent();
        browser.host.set_mock_status(EngineStatus::Ready);
        let id = browser.host.open_tab("https://example.test");
        browser.active = Some(id);
        browser.host.tab(id).unwrap().surface.clear();
        assert!(browser.step(true).wake.is_some(), "a missing first frame must arm a wake");

        let now = rune::time::Instant::now();
        let mut state = DrawingState::default();
        assert_eq!(state.observe(Some(7), now), Some(DrawingState::TIMEOUT));
        assert_eq!(state.observe(None, now + DrawingState::TIMEOUT), None);
        assert!(!state.failed);
        let restarted = now + DrawingState::TIMEOUT;
        assert_eq!(state.observe(Some(8), restarted), Some(DrawingState::TIMEOUT));
        assert_eq!(state.observe(Some(8), restarted + DrawingState::TIMEOUT), Some(std::time::Duration::ZERO));
        state.failed = true;
        assert_eq!(state.observe(Some(9), restarted + DrawingState::TIMEOUT), None);
    }

    #[test]
    fn a_full_tab_strip_preserves_every_page() {
        let mut s = crate::tests::hermetic();
        s.browser.tabs = (1..=MAX_TABS as u64).collect();
        s.browser.active = Some(4);
        let before = s.browser.tabs.clone();
        assert!(!s.browser.new_tab());
        assert!(!s.browser.open_beside("https://example.invalid", 4));
        s.open_in_browser("https://example.invalid");
        assert_eq!(s.browser.active, Some(4));
        assert_eq!(s.browser.tabs, before);
        assert!(s.toast.is_some());
    }

    #[test]
    fn cycling_to_a_tab_with_the_same_url_replaces_the_previous_tabs_address_draft() {
        let mut b = Browser::default();
        let url = "https://example.invalid/";
        b.go(url);
        let first = b.active.unwrap();
        assert!(b.open_beside(url, first));
        let second = b.active.unwrap();
        b.select(first);
        b.address_focused = true;
        b.address = TextEdit::new("unfinished search");
        b.step(true);
        assert_eq!(b.address.text, "unfinished search");
        b.cycle(true);
        assert_eq!(b.active, Some(second));
        assert_eq!(b.address.text, url);
    }

    #[test]
    fn a_page_that_isnt_a_tab_of_the_strip_opens_nothing() {
        let mut b = Browser::default();
        b.go("https://example.invalid/");
        let (tab, viewport) = (b.active.unwrap(), (390.0, 844.0));
        let spec = browser_pane::PreviewSpec::Artifact { artifact_id: "art_1".into(), path: "index.html".into() };
        let design = b.host.open_preview_beside("artifact://art_1/index.html", spec, viewport, 2.0);
        // Pop-ups and app links are taken only from tabs it owns.
        assert!(b.owns(tab) && !b.owns(design));
        assert_eq!(b.host.focused_tab_id(), Some(tab));
        b.close(design);
        assert!(b.host.tab(design).is_some());
    }

    #[test]
    fn a_file_opens_from_its_own_folder_unless_the_pane_would_show_it_broken() {
        let dir = std::env::temp_dir().join(format!("molly-open-file-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let file = |name: &str, body: &str| {
            std::fs::write(dir.join(name), body).unwrap();
            dir.join(name).to_string_lossy().into_owned()
        };
        let sale = file("bake sale.html", "<link rel=stylesheet href=sale.css><h1>Bake sale</h1>");
        let Some(spec @ PreviewSpec::Local { .. }) = preview(&sale) else { panic!("{sale} opens here") };
        let PreviewSpec::Local { root, document } = &spec else { unreachable!() };
        assert_eq!(
            (Path::new(root).canonicalize().unwrap(), document.as_str()),
            (dir.canonicalize().unwrap(), "bake sale.html")
        );
        assert!(preview(&file("song.mp3", "")).is_some());
        // These open whole somewhere else.
        assert_eq!(preview(&file("web.html", "<script src='https://cdn.example.com/a.js'></script>")), None);
        assert_eq!(preview(&file("menu.pdf", "%PDF")), None);
        assert_eq!(preview(&file("clip.mp4", "")), None);
        assert_eq!(preview(&dir.join("gone.html").to_string_lossy()), None);
        // A page alone in a folder no page should read opens from a copy, on its own there.
        let from = Path::new("/home/ada/tea.html");
        let copy = copied(from, "<h1>Tea</h1>", &dir.join("pages")).unwrap();
        assert_eq!(copied(from, "<h1>Green tea</h1>", &dir.join("pages")), Some(copy.clone()));
        let files: Vec<_> = std::fs::read_dir(&copy).unwrap().map(|f| f.unwrap().path()).collect();
        assert_eq!(files, [copy.join("tea.html")]);
        assert_eq!(std::fs::read_to_string(&files[0]).unwrap(), "<h1>Green tea</h1>");
        assert_eq!(copied(from, "<img src=cup.png>", &dir.join("pages")), None, "it would lose its picture");

        let mut b = Browser::default();
        assert!(b.open_file(spec.clone(), &sale));
        assert!(b.open_file(spec, &sale));
        assert_eq!(b.tabs.len(), 1, "the same page opens where it already is");
        // The page shows what the agent changed, in it or in what it loads.
        let shown = |b: &Browser| b.files.values().next().unwrap().changed.clone();
        let (tab, first) = (b.active.unwrap(), shown(&b));
        b.host.set_mock_loading(tab, false);
        b.refresh_files();
        assert!(!b.active_tab().unwrap().loading, "nothing changed");
        file("sale.css", "h1 { color: teal }");
        b.refresh_files();
        assert!(b.active_tab().unwrap().loading && shown(&b) != first);
        let tab = b.active_tab().unwrap();
        assert!(tab.preview_spec.is_some() && tab.refusal.is_none());
        assert!(b.address.text.ends_with("/bake%20sale.html"), "{}", b.address.text);
        assert_eq!(b.name_of(tab), "bake sale.html");
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn what_was_beside_the_chat_is_there_when_molly_opens_again() {
        let dir = std::env::temp_dir().join(format!("molly-beside-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let page = dir.join("tea.html").to_string_lossy().into_owned();
        std::fs::write(&page, "<h1>Tea</h1>").unwrap();
        let mut s = crate::tests::hermetic();
        s.browser.open_file(preview(&page).unwrap(), &page);
        s.show_browser();
        assert_eq!(crate::store::ui_prefs(&s).beside.as_deref(), Some(page.as_str()));
        s.rail.toggle();
        assert_eq!(crate::store::ui_prefs(&s).beside, None, "a closed panel stays closed");

        let opened = |path: &str, tab: RailTab| {
            let mut s = crate::tests::hermetic();
            s.rail.toggle();
            s.rail_tab = tab;
            s.was_beside = Some(path.to_owned());
            assert_eq!(s.beside(), Some(path), "kept until it's open");
            s.reopen_beside();
            assert_eq!(s.was_beside, None);
            s
        };
        assert_eq!(opened(&page, RailTab::Files).beside(), Some(page.as_str()));
        // With no browser set up yet, Molly opens without a word about it.
        let s = opened(&page, RailTab::Browser);
        assert!(s.browser.tabs.is_empty() && s.toast.is_none());
        assert_eq!(opened(&dir.join("gone.html").to_string_lossy(), RailTab::Files).beside(), None);
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn downloads_never_overwrite_or_escape_the_folder() {
        let dir = std::env::temp_dir().join(format!("molly-dl-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let first = download_path_in(&dir, "../report.pdf").unwrap();
        assert_eq!(first.parent().unwrap(), dir);
        assert_eq!(first.file_name().unwrap(), "_report.pdf");
        std::fs::write(&first, b"x").unwrap();
        let second = download_path_in(&dir, "../report.pdf").unwrap();
        assert_eq!(second.file_name().unwrap(), "_report (2).pdf");
        assert_eq!(download_path_in(&dir, "").unwrap().file_name().unwrap(), "download");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn molly_keeps_its_chords_from_pages() {
        let cmd = |c| KeyEvent { key: Key::Command(c), mods: rune::Mods { cmd: true, ..Default::default() } };
        assert!(molly_shortcut(&cmd('l')));
        assert!(molly_shortcut(&cmd('t')));
        assert!(molly_shortcut(&cmd('.')), "⌘. stops the agent from a page too");
        assert!(!molly_shortcut(&cmd('c')));
        assert!(!molly_shortcut(&cmd('v')));
        assert!(!molly_shortcut(&cmd('a')));
    }

    /// Molly with its browser connected to a stand-in engine: the engine's end, and the folder to remove.
    #[cfg(unix)]
    fn connected_browser(
        name: &str,
    ) -> (Molly, std::io::BufReader<std::os::unix::net::UnixStream>, std::path::PathBuf) {
        use std::io::{BufReader, Write};
        use std::os::unix::fs::DirBuilderExt;
        use std::os::unix::net::UnixListener;
        use std::time::Duration;

        let dir = std::env::temp_dir().join(format!("molly-{name}-{}", std::process::id()));
        std::fs::DirBuilder::new().mode(0o700).create(&dir).unwrap();
        let socket = dir.join("engine.sock");
        let listener = UnixListener::bind(&socket).unwrap();
        let mut s = crate::tests::hermetic();
        s.rail.toggle();
        s.rail_tab = RailTab::Browser;
        s.browser.host = BrowserHost::with_socket(socket);
        s.browser.host.set_profile_dir(dir.join("profile"));
        s.browser.host.prepare(Duration::from_secs(10));
        listener.set_nonblocking(true).unwrap();
        let deadline = std::time::Instant::now() + Duration::from_secs(4);
        let mut engine = loop {
            match listener.accept() {
                Ok((engine, _)) => break engine,
                Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => {
                    assert!(
                        std::time::Instant::now() < deadline,
                        "no fixture engine connection: {:?}",
                        s.browser.host.status()
                    );
                    std::thread::sleep(Duration::from_millis(5));
                }
                Err(e) => panic!("could not accept the fixture connection: {e}"),
            }
        };
        engine.set_nonblocking(false).unwrap();
        engine.set_read_timeout(Some(Duration::from_secs(4))).unwrap();
        writeln!(engine, r#"{{"type":"ready","chromium_major":140,"pid":0}}"#).unwrap();
        let engine = BufReader::new(engine);
        let deadline = std::time::Instant::now() + Duration::from_secs(4);
        while !s.browser.host.has_live_sidecar() {
            assert!(std::time::Instant::now() < deadline, "no fixture engine connection");
            std::thread::sleep(Duration::from_millis(5));
        }
        (s, engine, dir)
    }

    #[cfg(unix)]
    #[test]
    fn quitting_tells_the_engine_before_it_returns() {
        use std::io::BufRead;

        let (mut s, mut engine, dir) = connected_browser("quit");
        s.browser.shutdown();
        // Only what has arrived by now counts: the app exits next, and its threads with it.
        engine.get_ref().set_nonblocking(true).unwrap();
        let mut last = String::new();
        loop {
            let mut line = String::new();
            match engine.read_line(&mut line) {
                Ok(n) if n > 0 => last = line,
                _ => break,
            }
        }
        std::fs::remove_dir_all(dir).unwrap();
        assert!(
            matches!(serde_json::from_str(&last), Ok(browser_pane::protocol::HostMsg::Shutdown)),
            "the last thing it heard: {last}"
        );
    }

    #[cfg(unix)]
    #[test]
    fn shifted_browser_reload_bypasses_cache() {
        use std::io::BufRead;

        let (mut s, mut engine, dir) = connected_browser("reload");
        s.browser.host.poll();
        s.browser.go("http://localhost:46321/");
        let tab = s.browser.active.unwrap();
        s.browser.host.set_mock_loading(tab, false);
        let mut rt = rune::Runtime::new(s, |_, _| rune::el(), (560.0, 480.0), rune::Env::new(false, 1.0));
        rt.on_key = Some(crate::shell::on_key);
        rt.frame(0.0);
        let mut reloads = Vec::new();
        for shift in [false, true] {
            crate::tests::press(&mut rt, Key::Command('r'), rune::Mods { cmd: true, shift, ..Default::default() });
            loop {
                let mut line = String::new();
                assert_ne!(engine.read_line(&mut line).unwrap(), 0);
                if let browser_pane::protocol::HostMsg::Reload { tab_id, ignore_cache } =
                    serde_json::from_str(&line).unwrap()
                {
                    assert_eq!(tab_id, tab);
                    reloads.push(ignore_cache);
                    break;
                }
            }
        }
        rt.state.browser.shutdown();
        std::fs::remove_dir_all(dir).unwrap();
        assert_eq!(reloads, [false, true]);
    }

    #[test]
    fn a_new_browser_starts_on_the_start_page_without_an_engine() {
        let b = Browser::default();
        assert!(b.tabs.is_empty());
        assert!(b.active.is_none());
        assert!(!b.host.has_live_sidecar());
    }

    /// Molly's browser against the installed engine: a page loads and draws, the address field
    /// follows it, find counts matches, and closing the tab ends it. Needs the engine
    /// (`crates/browser-engine/scripts/install-local.sh`):
    /// `cargo test real_page -- --ignored`.
    #[test]
    #[ignore]
    fn a_real_page_loads_draws_and_closes() {
        use std::sync::Arc;
        use std::sync::atomic::{AtomicBool, Ordering};
        use std::time::{Duration, Instant};

        let _engine = crate::tests::BROWSER_ENGINE.lock().unwrap_or_else(|e| e.into_inner());
        let profile = std::env::temp_dir().join(format!("molly-browser-test-{}", std::process::id()));
        let mut b = Browser::default();
        b.setup(Arc::new(|| {}));
        b.host.set_profile_dir(profile.clone());
        let site = crate::tests::live_page();
        b.go(&site);
        let id = b.active.expect("a tab opened");
        assert_eq!(b.tabs, vec![id]);
        let drew = Arc::new(AtomicBool::new(false));
        let mark = drew.clone();
        b.host.tab(id).unwrap().surface.set_waker(Arc::new(move || mark.store(true, Ordering::Relaxed)));

        let until = |b: &mut Browser, what: &str, done: &dyn Fn(&Browser) -> bool| {
            let deadline = Instant::now() + Duration::from_secs(45);
            while !done(b) {
                b.step(true);
                assert!(Instant::now() < deadline, "timed out waiting for {what}: {:?}", b.host.status());
                std::thread::sleep(Duration::from_millis(10));
            }
        };
        until(&mut b, "the page", &|b| b.active_tab().is_some_and(|t| t.title == "Example Domain" && !t.loading));
        until(&mut b, "a frame", &|_| drew.load(Ordering::Relaxed));
        assert!(matches!(b.phase(), Phase::Page));
        assert_eq!(b.address.text, format!("http://{site}/"));

        b.find = TextEdit::new("Example");
        b.find_open = true;
        b.find_step(true);
        until(&mut b, "find's matches", &|b| {
            b.active_tab().is_some_and(|t| t.find.matches().is_some_and(|(_, n)| n >= 1))
        });
        b.close_find();

        b.close(id);
        assert!(b.tabs.is_empty() && b.active.is_none());
        b.host.shutdown_sidecar();
        let _ = std::fs::remove_dir_all(&profile);
    }

    /// The download path, as someone without the engine meets it: `package-molly.sh` packages the
    /// engine and prints the two variables (a debug build reads them at run time); with them and a
    /// short `RUNE_DIRS_ROOT` that holds no engine, opening a page downloads, checks, unpacks and
    /// starts the engine, then loads the page. Run it alone (the engine's folder is set once per
    /// process): `cargo test fresh_install -- --ignored`.
    #[test]
    #[ignore]
    fn a_fresh_install_downloads_the_engine_then_loads_the_page() {
        use std::sync::Arc;
        use std::time::{Duration, Instant};

        assert!(
            std::env::var_os("MOLLY_BROWSER_ENGINE_SOURCE").is_some() && std::env::var_os("RUNE_DIRS_ROOT").is_some(),
            "set MOLLY_BROWSER_ENGINE_SOURCE, MOLLY_BROWSER_ENGINE_TRUST and RUNE_DIRS_ROOT"
        );
        let mut b = Browser::default();
        b.setup(Arc::new(|| {}));
        let root = browser_pane::installer::engines_root();
        assert!(browser_pane::installer::installed().is_none(), "{} already holds an engine", root.display());

        b.go(&crate::tests::live_page());
        let (mut downloaded, mut verified) = (false, false);
        let deadline = Instant::now() + Duration::from_secs(180);
        while !b.active_tab().is_some_and(|t| t.title == "Example Domain" && !t.loading) {
            b.step(true);
            match b.phase() {
                Phase::Downloading { .. } => downloaded = true,
                Phase::Verifying => verified = true,
                Phase::Failed(why) => panic!("the install failed: {why}"),
                _ => {}
            }
            assert!(Instant::now() < deadline, "timed out: {:?}", b.host.status());
            std::thread::sleep(Duration::from_millis(10));
        }
        assert!(downloaded && verified, "the engine never downloaded");
        let installed = browser_pane::installer::installed().expect("the engine is installed");
        // Its program sits deeper in a macOS app than in a plain folder.
        let marker = installed
            .bin
            .ancestors()
            .find_map(|dir| std::fs::read_to_string(dir.join("trust")).ok())
            .expect("the version's trust marker");
        assert!(marker.starts_with("sha256:"), "{marker}");
        b.shutdown();
    }
}
