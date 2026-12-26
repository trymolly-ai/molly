//! The Browser beside a chat: its tabs, its address field, and what pages ask of Molly: dialogs,
//! permissions, sign-ins, menus, pop-ups, other-app links, downloads and copies. The pages
//! themselves, and the engine they run in, are `crates/browser`'s. `browser_view.rs` draws it all.

use std::path::{Path, PathBuf};

use ::browser::{
    DialogAnswer, Event, Home, MenuChoice, News, Pages, PermissionAnswer, SignIn, Source, State, Tab, Why, address,
    files,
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
    pub id: u64,
    pub menu: ::browser::Menu,
}

pub struct Browser {
    pub pages: Pages,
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
    /// The files on this computer that tabs show, where the person knows them.
    files: std::collections::BTreeMap<u64, OnDisk>,
    /// Comments on pages for the chat.
    pub notes: crate::browser_notes::Notes,
    /// A note about the address: why it isn't opened, or the tab limit.
    pub status: Option<String>,
    /// Whether the browser showed at the last poll: showing it warms the engine.
    was_shown: bool,
    /// Tabs that are part of something else on screen (designs on a board), drawn beside the
    /// Browser's own.
    pub beside: Vec<u64>,
    /// One of those has the keyboard, so the tab on screen doesn't take it.
    pub typing_beside: bool,
}

/// A file on this computer that a tab shows.
struct OnDisk {
    /// Where the person has it, even when the tab shows a copy.
    path: String,
    /// When it and what it loads had last changed, as the tab shows them.
    changed: Vec<Option<std::time::SystemTime>>,
    /// Why the browser can't show it as it is now. The tab still has it as it was before.
    outgrown: Option<String>,
}

impl OnDisk {
    fn new(path: &str) -> Self {
        OnDisk { changed: changed(path), path: path.to_owned(), outgrown: None }
    }
}

impl Default for Browser {
    fn default() -> Self {
        Self {
            pages: Pages::default(),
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
            files: Default::default(),
            notes: Default::default(),
            status: None,
            was_shown: false,
            beside: Vec::new(),
            typing_beside: false,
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

fn molly_dirs() -> Option<rune::dirs::AppDirs> {
    rune::dirs::AppDirs::new(crate::store::APP_ID)
}

/// `~/Downloads/<name>`, numbered when the name is taken (`name (2).ext`), also by a download that
/// has only just begun.
fn download_path(name: &str, taken: impl Fn(&Path) -> bool) -> Option<PathBuf> {
    download_path_in(molly_dirs()?.downloads()?, name, taken)
}

fn download_path_in(dir: &Path, name: &str, taken: impl Fn(&Path) -> bool) -> Option<PathBuf> {
    std::fs::create_dir_all(dir).ok()?;
    let shown = name.trim().trim_start_matches('.');
    let clean = if shown.is_empty() { "download".to_owned() } else { files::safe_name(shown) };
    let free = |path: &PathBuf| std::fs::symlink_metadata(path).is_err() && !taken(path);
    let first = dir.join(&clean);
    if free(&first) {
        return Some(first);
    }
    let (stem, ext) = match clean.rsplit_once('.') {
        Some((s, e)) if !s.is_empty() => (s.to_owned(), format!(".{e}")),
        _ => (clean.clone(), String::new()),
    };
    (2..1000).map(|n| dir.join(format!("{stem} ({n}){ext}"))).find(free)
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

impl Browser {
    /// Once, with the window's waker: from here on pages can open.
    pub fn setup(&mut self, waker: rune::Waker) {
        let Some(dirs) = molly_dirs() else { return };
        self.setup_in(Home { state: dirs.state().to_owned(), data: dirs.data().to_owned() }, waker);
    }

    pub(crate) fn setup_in(&mut self, home: Home, waker: rune::Waker) {
        self.pages.set_up(home, waker, molly_shortcut);
    }

    /// The Browser can't draw on this computer, so links open in the default browser.
    pub(crate) fn cant_draw(&self) -> bool {
        matches!(self.pages.state(), State::Failed(failure) if failure.why == Why::Drawing)
    }

    pub fn active_tab(&self) -> Option<&Tab> {
        self.pages.tab(self.active?)
    }

    pub fn submit_address(&mut self) {
        let raw = self.address.text.clone();
        if let Some(why) = address::refusal(&address::typed(&raw)) {
            self.status = Some(
                match why {
                    address::Refusal::NotWeb => "Enter a web address that starts with https:// or http://.",
                    address::Refusal::Credentials => "Remove the user name and password from the address to open it.",
                }
                .into(),
            );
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
        let url = address::typed(raw);
        if self.cant_draw() {
            if url.starts_with("http://") || url.starts_with("https://") {
                open_external(&url);
            }
            return;
        }
        match self.active.filter(|id| self.pages.tab(*id).is_some()) {
            Some(id) => self.pages.go(id, &url),
            None if self.at_capacity() => {
                self.status = Some(TAB_LIMIT.into());
                return;
            }
            None => {
                let id = self.pages.open(&url);
                self.adopt(id, None);
            }
        }
        self.address = TextEdit::new(url.clone());
        self.address_from_page = url;
        self.menu = None;
    }

    /// Puts a new tab into Molly's strip, after `beside` when given, and shows it.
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
        let id = self.pages.open(url);
        self.adopt(id, Some(beside));
        true
    }

    /// Opens a closed tab's page again, at the end of the strip.
    pub fn open_again(&mut self, url: &str) -> Option<u64> {
        if self.at_capacity() {
            return None;
        }
        let id = self.pages.open(url);
        self.adopt(id, None);
        self.sync_address(true);
        Some(id)
    }

    /// Opens a file on this computer in a tab of its own, or loads it again where it's already open.
    fn open_file(&mut self, file: Source, path: &str) -> bool {
        if let Some(open) = self.tabs.iter().copied().find(|&t| self.file_in(t) == Some(path)) {
            self.load_file(open, file, path);
            self.select(open);
            return true;
        }
        if self.at_capacity() {
            return false;
        }
        let id = self.pages.open_as(file, &crate::desktop::file_url(path), None);
        self.files.insert(id, OnDisk::new(path));
        self.adopt(id, None);
        self.sync_address(true);
        true
    }

    /// Shows the file as it is now.
    fn load_file(&mut self, tab: u64, file: Source, path: &str) {
        self.pages.show_instead(tab, file, &crate::desktop::file_url(path));
        self.files.insert(tab, OnDisk::new(path));
    }

    /// Shows the file as it is now, or says why the browser can't. Whether it could do either.
    fn show_as_it_is(&mut self, tab: u64, path: &str) -> bool {
        if let Some(file) = preview(path) {
            self.load_file(tab, file, path);
            return true;
        }
        let why = cant_show(path);
        let known = why.is_some();
        if known {
            self.files.insert(tab, OnDisk { outgrown: why, ..OnDisk::new(path) });
        }
        known
    }

    /// Why the file in `tab` can't be shown as it is now, when it could before.
    pub(crate) fn outgrown(&self, tab: u64) -> Option<&str> {
        self.file_in(tab)?;
        self.files[&tab].outgrown.as_deref()
    }

    /// Loads the files that changed since their tab showed them, as when the agent works on one.
    pub fn refresh_files(&mut self) {
        let tabs = self
            .tabs
            .iter()
            .filter(|&&tab| self.file_in(tab).is_some_and(|path| self.files[&tab].changed != changed(path)));
        for (tab, path) in tabs.map(|&tab| (tab, self.files[&tab].path.clone())).collect::<Vec<_>>() {
            self.show_as_it_is(tab, &path);
        }
    }

    /// The file `tab` shows, until it goes to another page.
    pub(crate) fn file_in(&self, tab: u64) -> Option<&str> {
        let path = self.files.get(&tab)?.path.as_str();
        let at = self.pages.tab(tab).filter(|t| !t.is_web())?;
        let name = |url: &str| files::decoded(url.split(['?', '#']).next()?.rsplit('/').next()?);
        (name(&at.url) == name(&crate::desktop::file_url(path))).then_some(path)
    }

    /// Where `tab` is, for its address field: a file shown from a copy is where the person has it.
    pub fn address_of(&self, tab: &Tab) -> String {
        self.file_in(tab.id).map_or_else(|| tab.url.clone(), crate::desktop::file_url)
    }

    /// What `tab` is called in the strip.
    pub fn name_of(&self, tab: &Tab) -> String {
        let file = self.file_in(tab.id).filter(|_| tab.title.is_empty() || tab.title.contains('/'));
        file.map_or_else(|| tab.label(), crate::media::name)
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
        let url = self.pages.tab(id).map(|t| t.url.clone()).unwrap_or_default();
        self.notes.close_tab(id, &url);
        self.pages.close(id);
        self.files.remove(&id);
        if self.menu.as_ref().is_some_and(|m| m.tab == id) {
            self.menu = None;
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
            self.pages.back(id);
        }
    }

    pub fn forward(&mut self) {
        if let Some(id) = self.active {
            self.pages.forward(id);
        }
    }

    /// Reloads the page, or stops it while it loads.
    pub fn reload_or_stop(&mut self, fresh: bool) {
        let Some(id) = self.active else { return };
        if self.pages.tab(id).is_some_and(|t| t.loading) {
            self.pages.stop(id);
            return;
        }
        let path = self.file_in(id).map(str::to_owned);
        if !path.is_some_and(|path| self.show_as_it_is(id, &path)) {
            self.pages.reload(id, fresh);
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
        self.pages.find(id, &self.find.text, forward);
    }

    pub fn close_find(&mut self) {
        self.find_open = false;
        if let Some(id) = self.active {
            self.pages.stop_finding(id);
        }
    }

    /// Answers the page's open right-click menu: `None` closes it.
    pub fn menu_action(&mut self, choice: Option<MenuChoice>) {
        if let Some(m) = self.menu.take() {
            self.pages.answer_menu(m.tab, m.id, choice);
        }
    }

    pub fn answer_dialog(&mut self, tab: u64, id: u64, accept: bool, stop: bool) {
        let text = if self.prompt_for == Some((tab, id)) { self.prompt_text.text.clone() } else { String::new() };
        let answer = if stop {
            DialogAnswer::NoMore
        } else if accept {
            DialogAnswer::Yes(text)
        } else {
            DialogAnswer::No
        };
        self.pages.answer_dialog(tab, id, answer);
        self.prompt_for = None;
        self.prompt_text = TextEdit::new("");
    }

    pub fn answer_permission(&mut self, tab: u64, id: u64, answer: PermissionAnswer) {
        self.pages.answer_permission(tab, id, answer);
    }

    pub fn answer_auth(&mut self, tab: u64, id: u64, sign_in: bool) {
        let with = sign_in.then(|| SignIn { user: self.auth_user.text.clone(), password: self.auth_pass.text.clone() });
        self.pages.answer_sign_in(tab, id, with);
        self.auth_for = None;
        self.auth_user = TextEdit::new("");
        self.auth_pass = secret();
    }

    /// Opens the pop-up the page wasn't allowed to open on its own, in a new tab.
    pub fn open_blocked_popup(&mut self, tab: u64) {
        if !self.at_capacity() {
            self.pages.open_blocked(tab);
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
        // The engine starts as the browser first shows, so the first page doesn't wait for it.
        // Never in snapshots.
        if shown && !self.was_shown && self.tabs.is_empty() && !rune::is_headless() {
            self.pages.warm();
        }
        self.was_shown = shown;
        let News { events, changed, wake } = self.pages.news();
        let mut changed = changed || !events.is_empty();
        out.wake = wake;
        let mut notes = self.step_notes();
        changed |= notes.changed;
        out.toast = notes.toast.take();
        if let Some(wait) = notes.wake {
            out.wake = Some(out.wake.map_or(wait, |w| w.min(wait)));
        }
        out.notes = notes;
        for event in events {
            self.happened(event, shown, &mut out);
        }

        // A page's prompt or sign-in starts with the page's own default text, empty fields.
        if let Some(t) = self.active_tab() {
            let dialog = t.dialog.as_ref().map(|q| (t.id, q.id, q.asks.typed.clone()));
            let auth = t.sign_in.as_ref().map(|q| (t.id, q.id));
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
        if !self.typing_beside {
            self.pages.focus(self.in_sight(shown).filter(|_| self.pages.keyboard));
        }
        let before = self.address_from_page.clone();
        self.sync_address(false);
        out.changed = changed | (before != self.address_from_page);
        out
    }

    /// Does what a page wants of Molly.
    fn happened(&mut self, event: Event, shown: bool, out: &mut Step) {
        match event {
            // A design opens nothing, whatever its page asks for.
            Event::Opens { from, .. } if !self.owns(from) => {}
            Event::Opens { from, url, behind } => {
                let keep = self.active;
                if !self.open_beside(&url, from) {
                    out.toast = Some(TAB_LIMIT.into());
                } else if behind {
                    self.active = keep;
                }
            }
            Event::OnlyDownloaded(tab) => self.close(tab),
            Event::Download { tab, id, name } => {
                let to = download_path(&name, |path| self.pages.saves_to(path));
                out.toast = Some(match &to {
                    Some(path) => {
                        format!("Saving {} to Downloads", path.file_name().unwrap_or_default().to_string_lossy())
                    }
                    None => "Molly couldn't find your Downloads folder.".to_owned(),
                });
                self.pages.answer_download(tab, id, to);
            }
            Event::Menu { tab, id, menu } => {
                // A menu still open closes before the next one shows.
                self.menu_action(None);
                self.menu = Some(Menu { tab, id, menu });
                if !shown || Some(tab) != self.active {
                    self.menu_action(None);
                }
            }
            Event::CopyText(text) => out.copy_texts.push(text),
            Event::CopyPicture(png) => match rune::ClipboardImage::from_png(png) {
                Some(image) => out.copy_images.push(image),
                None => out.toast = Some("Molly couldn't copy that image.".to_owned()),
            },
        }
    }

    /// Whether `tab` is one of the strip's, not a page that runs for something else.
    fn owns(&self, tab: u64) -> bool {
        self.tabs.contains(&tab) && self.pages.tab(tab).is_some()
    }

    /// Only the tab on screen, and the ones `beside` it, render at full speed; the rest wait,
    /// frozen, until they show.
    fn show_tabs(&mut self, shown: bool) {
        let visible: Vec<u64> = self.in_sight(shown).into_iter().chain(self.beside.iter().copied()).collect();
        self.pages.show(&visible);
    }

    /// The tab whose page is on screen, when the browser is and nothing is said in the page's place.
    fn in_sight(&self, shown: bool) -> Option<u64> {
        self.active.filter(|&tab| shown && self.outgrown(tab).is_none())
    }

    /// IME composition for the page that has the keyboard.
    pub fn ime(&mut self, ime: &Ime) -> bool {
        let Some(id) = self.pages.focused().filter(|_| self.pages.keyboard) else { return false };
        self.pages.ime(id, ime)
    }

    /// The app quits, and the engine with it.
    pub fn shutdown(&mut self) {
        self.pages.quit();
    }
}

/// Loads a page of this computer's own in the packaged browser, for the scripts that check a packaged Molly.
pub fn verify_bundled_browser(port: u16) -> Result<(), String> {
    use std::sync::Arc;
    use std::time::{Duration, Instant};

    if std::env::var_os("RUNE_DIRS_ROOT").is_none() {
        return Err("needs a scratch data root".into());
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
        match browser.pages.state() {
            State::Failed(failure) => break Err(failure.to_string()),
            State::Missing | State::Unsupported => break Err("this Molly has no browser engine".into()),
            _ => {}
        }
        if Instant::now() >= deadline {
            break Err(format!("timed out loading the page: {:?}", browser.pages.state()));
        }
        std::thread::sleep(Duration::from_millis(10));
    };
    browser.shutdown();
    result
}

/// How a tab shows the file at `path`: from its own folder, so a page reads what lies beside it and
/// nothing else on this computer. `None` for one it can't show whole: a page with parts from the
/// web, which it goes without, a film the engine has no decoder for, or another kind of file.
fn preview(path: &str) -> Option<Source> {
    let file = Path::new(path);
    let kind = files::content_type(path);
    let page = match kind.split(';').next()? {
        "text/html" => {
            Some(std::fs::read_to_string(file).ok().filter(|html| crate::design::source::outside(html).is_empty())?)
        }
        "video/webm" | "video/ogg" | "audio/ogg" | "audio/mpeg" | "audio/wav" => None,
        _ => return None,
    };
    let home = crate::github_clone::home_dir();
    let safe = |folder: &Path| files::page_folder(folder, home.as_deref());
    let folder = safe(file.parent()?).or_else(|| safe(&copied(file, &page?, &pages_dir()?)?))?;
    Some(Source::File { folder, name: file.file_name()?.to_str()?.to_owned() })
}

/// Why [`preview`] can't show the file at `path`, in words for the person. `None` when it isn't there,
/// as for a moment while it's written again.
fn cant_show(path: &str) -> Option<String> {
    let file = Path::new(path);
    if !file.is_file() {
        return None;
    }
    let html = std::fs::read_to_string(file).unwrap_or_default();
    Some(if !crate::design::source::outside(&html).is_empty() {
        "Parts of this page come from the web.\nIt can't be shown here.".to_owned()
    } else if let Some(beside) = crate::design::source::beside(&html).first() {
        format!("This page needs other files, like {beside}.\nIt can't be shown here.")
    } else {
        "This page can't be shown here.".to_owned()
    })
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
    Some(molly_dirs()?.cache().join("pages"))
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
        let Some(file) = self.browser.pages.can_open().then_some(path).and_then(preview) else {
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

    /// No app here opens web pages, and neither can Molly: what's in the page is better than
    /// nothing at all.
    pub(crate) fn read_page_instead(&mut self, path: &str) {
        self.route = Route::Chat;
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
            RailTab::Browser if self.browser.pages.can_open() => {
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
        self.browser.typing_beside = self.designs.live.has_keyboard();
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
        let out = self.designs.live.step(&mut self.browser.pages, &self.designs.store, on_screen, self.ui_scale);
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
    use ::browser::message::ToEngine;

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
        let design =
            b.pages.open_as(Source::Held { address: "design:1".into() }, "design:1", Some((viewport.into(), 2.0)));
        // Pop-ups and app links are taken only from tabs it owns.
        assert!(b.owns(tab) && !b.owns(design));
        let mut out = Step::default();
        b.happened(
            Event::Opens { from: design, url: "https://example.invalid/two".into(), behind: false },
            true,
            &mut out,
        );
        assert!(b.tabs == [tab] && out.toast.is_none());
        b.close(design);
        assert!(b.pages.tab(design).is_some());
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
        let Some(spec @ Source::File { .. }) = preview(&sale) else { panic!("{sale} opens here") };
        let Source::File { folder, name } = &spec else { unreachable!() };
        assert_eq!((folder.canonicalize().unwrap(), name.as_str()), (dir.canonicalize().unwrap(), "bake sale.html"));
        for plays in ["song.mp3", "song.ogg", "clip.ogv"] {
            assert!(preview(&file(plays, "")).is_some(), "{plays}");
        }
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
        let _engine = b.pages.stand_in();
        assert!(b.open_file(spec.clone(), &sale));
        assert!(b.open_file(spec, &sale));
        assert_eq!(b.tabs.len(), 1, "the same page opens where it already is");
        // The page shows what the agent changed, in it or in what it loads.
        let shown = |b: &Browser| b.files.values().next().unwrap().changed.clone();
        let (tab, first) = (b.active.unwrap(), shown(&b));
        b.pages.say_at(tab, &crate::desktop::file_url(&sale), "");
        b.refresh_files();
        assert!(!b.active_tab().unwrap().loading, "nothing changed");
        file("sale.css", "h1 { color: teal }");
        b.refresh_files();
        assert!(b.active_tab().unwrap().loading && shown(&b) != first);
        let tab = b.active_tab().unwrap();
        assert!(!tab.is_web() && !tab.refused);
        assert!(b.address.text.ends_with("/bake%20sale.html"), "{}", b.address.text);
        assert_eq!(b.name_of(tab), "bake sale.html");
        std::fs::remove_dir_all(&dir).unwrap();
    }

    /// A page open in the Browser, as `html`, and the folder it's in.
    fn page_beside(name: &str, html: &str) -> (Browser, ::browser::StandIn, PathBuf, String, u64) {
        let dir = std::env::temp_dir().join(format!("molly-{name}-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let page = dir.join("tea.html").to_string_lossy().into_owned();
        std::fs::write(&page, html).unwrap();
        let mut b = Browser::default();
        let engine = b.pages.stand_in();
        assert!(b.open_file(preview(&page).unwrap(), &page));
        let tab = b.active.unwrap();
        b.pages.say_at(tab, &crate::desktop::file_url(&page), "Tea");
        engine.heard();
        (b, engine, dir, page, tab)
    }

    /// Writes the page again, `later` seconds on, however fast the test runs.
    fn rewrite(page: &str, html: &str, later: u64) {
        std::fs::write(page, html).unwrap();
        let at = std::time::SystemTime::now() + std::time::Duration::from_secs(later);
        std::fs::File::options().write(true).open(page).unwrap().set_modified(at).unwrap();
    }

    #[test]
    fn a_preview_keeps_its_zoom_when_its_file_changes() {
        let (mut b, _engine, dir, page, tab) = page_beside("zoom", "<h1>Tea</h1>");
        b.pages.zoom(tab, Some(true));
        let zoom = b.pages.tab(tab).unwrap().zoom;
        assert!(zoom > 1.0);
        rewrite(&page, "<h1>Green tea</h1>", 5);
        b.refresh_files();
        let now = b.pages.tab(tab).unwrap();
        assert!(now.loading && now.zoom == zoom);
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn a_deleted_chats_agent_no_longer_has_the_browser() {
        let mut s = crate::tests::hermetic();
        let engine = s.browser.pages.stand_in();
        for chat in [7, 8] {
            s.threads.push(crate::thread::Thread::new(chat, "Trip".into(), None));
            s.browser_agent.allowed.insert(chat, true);
        }
        s.browser.go("https://x.test/");
        let tab = s.browser.active.unwrap();
        s.browser.pages.say_at(tab, "https://x.test/", "X");
        let click = |s: &mut Molly, chat, on: &str| {
            let args = serde_json::json!({ "selector": on });
            let (call, answer) = crate::browser_agent::Call::new(chat, "browser_click", args);
            s.browser_agent.take_call(call, &mut s.threads);
            answer
        };
        let runs = |heard: Vec<ToEngine>| heard.iter().filter(|m| matches!(m, ToEngine::Run { .. })).count();
        let (first, second) = (click(&mut s, 7, "#a"), click(&mut s, 7, "#b"));
        s.poll_browser_agent();
        assert_eq!(runs(engine.heard()), 1);
        s.delete_thread(8);
        assert!(s.agent_uses_browser().is_some(), "another chat's agent keeps it");
        s.delete_thread(7);
        assert!(s.agent_uses_browser().is_none());
        let late = click(&mut s, 7, "#c");
        s.poll_browser_agent();
        assert_eq!(runs(engine.heard()), 0);
        for answer in [first, second, late] {
            assert_eq!(answer.try_recv().unwrap(), Err("That chat is gone.".to_owned()));
        }
    }

    #[test]
    fn coming_back_shows_a_page_as_it_is_now_in_a_chat_without_a_project() {
        let (b, _engine, dir, page, tab) = page_beside("back", "<h1>Tea</h1>");
        let mut s = crate::tests::hermetic();
        s.browser = b;
        s.active_project = None;
        s.projects.clear();
        assert!(s.workspace_root().is_none());
        s.window_activated();
        assert!(!s.browser.pages.tab(tab).unwrap().loading, "nothing changed");
        rewrite(&page, "<h1>Green tea</h1>", 5);
        s.window_activated();
        assert!(s.browser.pages.tab(tab).unwrap().loading);
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn a_preview_the_browser_cant_show_any_more_says_so_until_it_can() {
        let (b, engine, dir, page, tab) = page_beside("outgrown", "<h1>Tea</h1>");
        let mut s = crate::tests::hermetic();
        s.browser = b;
        s.rail.toggle();
        s.rail_tab = RailTab::Browser;
        s.browser.step(true);
        let web = "<script src='https://cdn.example.com/a.js'></script><h1>Green tea</h1>";
        rewrite(&page, web, 5);
        s.browser.refresh_files();
        s.browser.step(true);
        let shows = |heard: Vec<ToEngine>| {
            heard
                .into_iter()
                .filter_map(|m| if let ToEngine::Show { shown, .. } = m { Some(shown) } else { None })
                .next_back()
        };
        assert_eq!(shows(engine.heard()), Some(false), "the page from before isn't in sight");
        let why = "Parts of this page come from the web.\nIt can't be shown here.";
        assert_eq!(s.browser.outgrown(tab), Some(why));
        let mut rt = rune::Runtime::new(s, crate::shell::view, (1240.0, 780.0), rune::Env::new(false, 1.0));
        rt.frame(0.0);
        assert!(rt.elements().iter().any(|e| e.text.as_deref() == Some(why)));
        rt.click("browser-open-file");
        assert_eq!(rt.take_path_requests().into_iter().map(|r| r.path).collect::<Vec<_>>(), [Path::new(&page)]);
        // Reload says it too, and shows the page once it can be.
        rt.state.browser.reload_or_stop(false);
        assert_eq!(rt.state.browser.outgrown(tab), Some(why));
        rewrite(&page, "<h1>Black tea</h1>", 10);
        rt.state.browser.refresh_files();
        assert!(rt.state.browser.outgrown(tab).is_none() && rt.state.browser.pages.tab(tab).unwrap().loading);
        // A file that's gone for a moment, as while it's written again, changes nothing.
        rt.state.browser.pages.say_at(tab, &crate::desktop::file_url(&page), "Tea");
        std::fs::remove_file(&page).unwrap();
        rt.state.browser.refresh_files();
        assert!(rt.state.browser.outgrown(tab).is_none() && !rt.state.browser.pages.tab(tab).unwrap().loading);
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
        let free = |_: &Path| false;
        let first = download_path_in(&dir, "../report.pdf", free).unwrap();
        assert_eq!(first.parent().unwrap(), dir);
        assert_eq!(first.file_name().unwrap(), "_report.pdf");
        std::fs::write(&first, b"x").unwrap();
        let second = download_path_in(&dir, "../report.pdf", free).unwrap();
        assert_eq!(second.file_name().unwrap(), "_report (2).pdf");
        // One that has only begun has no file yet, and still has the name.
        let third = download_path_in(&dir, "../report.pdf", |path| path == second).unwrap();
        assert_eq!(third.file_name().unwrap(), "_report (3).pdf");
        assert_eq!(download_path_in(&dir, "", free).unwrap().file_name().unwrap(), "download");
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

    #[test]
    fn shifted_browser_reload_bypasses_cache() {
        let mut s = crate::tests::hermetic();
        s.rail.toggle();
        s.rail_tab = RailTab::Browser;
        let engine = s.browser.pages.stand_in();
        s.browser.go("http://localhost:46321/");
        let mut rt = rune::Runtime::new(s, |_, _| rune::el(), (560.0, 480.0), rune::Env::new(false, 1.0));
        rt.on_key = Some(crate::shell::on_key);
        rt.frame(0.0);
        let mut reloads = Vec::new();
        for shift in [false, true] {
            let tab = rt.state.browser.active.unwrap();
            rt.state.browser.pages.say_at(tab, "http://localhost:46321/", "");
            crate::tests::press(&mut rt, Key::Command('r'), rune::Mods { cmd: true, shift, ..Default::default() });
            reloads.extend(engine.heard().into_iter().filter_map(|said| match said {
                ToEngine::Reload { fresh, .. } => Some(fresh),
                _ => None,
            }));
        }
        assert_eq!(reloads, [false, true]);
    }

    #[test]
    fn a_new_browser_starts_on_the_start_page_without_an_engine() {
        let b = Browser::default();
        assert!(b.tabs.is_empty());
        assert!(b.active.is_none());
        assert_eq!(*b.pages.state(), State::Idle);
    }

    /// Molly's browser against the installed engine: a page loads and draws, the address field
    /// follows it, find counts matches, and closing the tab ends it. Needs the engine
    /// (`MOLLY_BROWSER_ENGINE_BIN`): `cargo test real_page -- --ignored`.
    #[test]
    #[ignore]
    fn a_real_page_loads_draws_and_closes() {
        use std::sync::Arc;
        use std::time::{Duration, Instant};

        let _engine = crate::tests::BROWSER_ENGINE.lock().unwrap_or_else(|e| e.into_inner());
        let home = crate::tests::browser_home();
        let place = home.state.clone();
        let mut b = Browser::default();
        b.setup_in(home, Arc::new(|| {}));
        let site = crate::tests::live_page();
        b.go(&site);
        let id = b.active.expect("a tab opened");
        assert_eq!(b.tabs, vec![id]);
        let until = |b: &mut Browser, what: &str, done: &dyn Fn(&Browser) -> bool| {
            let deadline = Instant::now() + Duration::from_secs(45);
            while !done(b) {
                b.step(true);
                assert!(Instant::now() < deadline, "timed out waiting for {what}: {:?}", b.pages.state());
                std::thread::sleep(Duration::from_millis(10));
            }
        };
        until(&mut b, "the page", &|b| b.active_tab().is_some_and(|t| t.title == "Example Domain" && !t.loading));
        until(&mut b, "a frame", &|b| b.active_tab().is_some_and(|t| t.drawn().is_some()));
        assert_eq!(*b.pages.state(), State::Running);
        assert_eq!(b.address.text, format!("http://{site}/"));

        b.find = TextEdit::new("Example");
        b.find_open = true;
        b.find_step(true);
        until(&mut b, "find's matches", &|b| b.active_tab().is_some_and(|t| t.found.is_some_and(|(_, n)| n >= 1)));
        b.close_find();

        b.close(id);
        assert!(b.tabs.is_empty() && b.active.is_none());
        b.shutdown();
        let _ = std::fs::remove_dir_all(&place);
    }
}
