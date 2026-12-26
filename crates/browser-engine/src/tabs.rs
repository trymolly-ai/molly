//! The tabs, and what Molly asks of them. All of it on the main thread.
//!
//! Chromium calls back while it's being called, so nothing here stays borrowed over a call to it.

use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::rc::Rc;
use std::time::{Duration, Instant};

use browser_shared::message::{At, Frames, SiteAnswers, Size, Source, Tab as Number, ToEngine, ToMolly};
use browser_shared::{ENGINE_REVISION, address};
use cef::*;

use crate::asks::Asks;
use crate::channel::say;
use crate::popups::Popups;
use crate::tools::Tools;
use crate::view::View;
use crate::{contexts, input, menus, permissions, preview, pump, text, tools, view};

/// The longest address Molly is told. More than this no person reads, and a page can make one of
/// millions of characters.
const LONGEST_SHOWN: usize = 64 << 10;

/// New titles a second before a page is ended. No screen shows as many, and with 900 the engine was
/// still busy for less than a fifth of the time.
const MOST_TITLES: u32 = 1000;

/// How long a new tab waits for its theme. It takes a few hundredths of a second, unless the computer is
/// very busy. Then a page in the wrong theme is better than none.
const TIME_TO_BEGIN: Duration = Duration::from_secs(1);
/// How long the empty page may take. After that its process hangs, and no page would ever come. It's far more
/// than a slow computer needs, and each tab does this once, so even there the next process gets all its time.
const TIME_FOR_THE_EMPTY_PAGE: Duration = Duration::from_secs(10);

/// How long a page may take to answer when the person leaves it. Chromium gives one half of that to let
/// go (`kUnloadTimeout`). This is before that, when a page may still be busy with what it does last.
const TIME_TO_LEAVE: Duration = Duration::from_secs(1);

pub struct Tab {
    pub number: Number,
    /// What it shows when it isn't a web page.
    pub preview: Option<std::sync::Arc<preview::Site>>,
    pub browser: RefCell<Option<Browser>>,
    /// Where it goes first.
    start: String,
    at: RefCell<At>,
    told: RefCell<At>,
    /// The origin of the page that's being loaded.
    pub heading: RefCell<Option<String>>,
    zoom: Cell<f64>,
    frozen: Cell<bool>,
    /// Scripts and pictures under way, which a hidden or frozen page never answers.
    working: Cell<u32>,
    /// What the tab loads once Chromium has the theme and the empty page is done, until then.
    first: RefCell<Option<String>>,
    themed: Cell<bool>,
    blank_done: Cell<bool>,
    /// What it was last asked to load, or the page that's there.
    awaited: RefCell<String>,
    /// A page of its own is there, and not only the empty one it was made with.
    begun: Cell<bool>,
    /// Main documents so far. An answer from one that's gone is worth nothing.
    pub documents: Cell<u64>,
    /// How many new titles there were in the second that began then.
    titles: Cell<Option<(Instant, u32)>>,
    pub view: View,
    pub asks: Asks,
    pub popups: Popups,
    pub tools: Tools,
    pub input: input::Input,
    pub visit: RefCell<permissions::Visit>,
}

/// What holds for every tab.
pub struct Settings {
    pub dark: Cell<bool>,
    pub rate: Cell<u32>,
    pub frames: RefCell<Frames>,
    pub sites: RefCell<SiteAnswers>,
}

thread_local! {
    static TABS: RefCell<HashMap<Number, Rc<Tab>>> = RefCell::new(HashMap::new());
    /// Browsers that Chromium hasn't let go of yet.
    static ALIVE: Cell<usize> = const { Cell::new(0) };
    pub static SETTINGS: Settings = const { Settings { dark: Cell::new(false), rate: Cell::new(60), frames: RefCell::new(Frames::Bytes), sites: RefCell::new(SiteAnswers::new()) } };
}

pub fn get(number: Number) -> Option<Rc<Tab>> {
    TABS.with_borrow(|tabs| tabs.get(&number).cloned())
}

pub fn all() -> Vec<Rc<Tab>> {
    TABS.with_borrow(|tabs| tabs.values().cloned().collect())
}

pub fn any_loading() -> bool {
    TABS.with_borrow(|tabs| tabs.values().any(|t| t.at.borrow().loading))
}

/// Whether any browser is left to close.
pub fn any_alive() -> bool {
    ALIVE.get() > 0
}

pub fn hear(message: ToEngine, bytes: Vec<u8>) {
    use ToEngine::*;
    match message {
        Hello { revision, dark, rate, sites, frames } => {
            say(ToMolly::Hello { revision: ENGINE_REVISION });
            if revision != ENGINE_REVISION {
                return pump::end();
            }
            SETTINGS.with(|s| {
                s.dark.set(dark);
                s.rate.set(rate);
                s.frames.replace(frames);
                s.sites.replace(sites);
            });
            permissions::apply_lasting();
        }
        Open { tab, source, size, zoom, shown } => open(tab, source, size, zoom, shown),
        Close { tab } => close(tab),
        Dark { dark } => {
            SETTINGS.with(|s| s.dark.set(dark));
            for tab in all() {
                tools::set_theme(&tab);
            }
        }
        Rate { rate } => {
            SETTINGS.with(|s| s.rate.set(rate));
            for tab in all() {
                view::set_rate(&tab);
            }
        }
        Forget { id } => tools::forget(id),
        Insert { tab } => {
            if let (Some(tab), Ok(text)) = (get(tab), std::str::from_utf8(&bytes)) {
                input::insert(&tab, text);
            }
        }
        HeldPage { tab, id, found } => preview::arrived(tab, id, found.then_some(bytes)),
        Ping => say(ToMolly::Pong),
        Quit => pump::end(),
        Go { tab, .. }
        | Back { tab }
        | Forward { tab }
        | Reload { tab, .. }
        | Stop { tab }
        | Resize { tab, .. }
        | Show { tab, .. }
        | Freeze { tab, .. }
        | Focus { tab, .. }
        | Zoom { tab, .. }
        | Pointer { tab, .. }
        | Key { tab, .. }
        | Edit { tab, .. }
        | Compose { tab, .. }
        | Find { tab, .. }
        | StopFind { tab }
        | AnswerDialog { tab, .. }
        | AnswerPermission { tab, .. }
        | AnswerSignIn { tab, .. }
        | AnswerDownload { tab, .. }
        | AnswerMenu { tab, .. }
        | OpenBlocked { tab }
        | Run { tab, .. }
        | Picture { tab, .. } => match get(tab) {
            Some(tab) => tab.hear(message),
            None => nobody(message),
        },
    }
}

/// Who asks for an answer gets one, also when the tab is gone.
fn nobody(message: ToEngine) {
    match message {
        ToEngine::Run { id, .. } => say(ToMolly::Ran { id, answer: Err(tools::GONE.into()) }),
        ToEngine::Picture { id, .. } => say(ToMolly::Pictured { id, error: Some(tools::GONE.into()) }),
        _ => {}
    }
}

fn open(number: Number, source: Source, size: Size, zoom: f64, shown: bool) {
    if get(number).is_some() {
        return;
    }
    let (start, preview) = match source {
        Source::Web(url) => match address::refusal(&url) {
            None => (url, None),
            Some(_) => {
                say(ToMolly::Refused { tab: number });
                ("about:blank".into(), None)
            }
        },
        Source::File { folder, name } => match preview::Site::file(&folder, &name) {
            Ok(site) => (site.start(), Some(site)),
            Err(e) => {
                let url = preview::file_address(&folder.join(name));
                return say(ToMolly::LoadFailed { tab: number, url, why: e.to_string() });
            }
        },
        Source::Held { address } => match preview::Site::held(number, address.clone()) {
            Ok(site) => (site.start(), Some(site)),
            Err(e) => return say(ToMolly::LoadFailed { tab: number, url: address, why: e.to_string() }),
        },
    };
    let tab = Rc::new(Tab {
        number,
        preview,
        start,
        browser: RefCell::default(),
        at: RefCell::default(),
        told: RefCell::default(),
        heading: RefCell::default(),
        zoom: Cell::new(zoom),
        frozen: Cell::default(),
        working: Cell::default(),
        first: RefCell::default(),
        themed: Cell::default(),
        blank_done: Cell::default(),
        awaited: RefCell::default(),
        begun: Cell::default(),
        documents: Cell::default(),
        titles: Cell::default(),
        view: View::new(size, shown),
        asks: Asks::default(),
        popups: Popups::default(),
        tools: Tools::default(),
        input: input::Input::default(),
        visit: RefCell::default(),
    });
    TABS.with_borrow_mut(|tabs| tabs.insert(number, tab.clone()));
    contexts::ready_for(&tab);
}

/// The tab's storage and rules are in place, so its browser can start in them.
pub fn start(number: Number, context: Option<&mut RequestContext>) {
    let Some(tab) = get(number) else { return };
    let Some(browser) = view::browser(&tab, context) else {
        let url = tab.shown(&tab.start);
        return say(ToMolly::LoadFailed { tab: number, url, why: "The page couldn't be drawn.".into() });
    };
    ALIVE.set(ALIVE.get() + 1);
    tab.browser.replace(Some(browser));
    tab.first.replace(Some(tab.start.clone()));
    tools::prepare(&tab, themed);
    view::show(&tab);
    // While a page loads, Chromium holds back what it's told, and a first script would run before it knows
    // the theme. Only what a page answered to is given to the next one ahead of its content. So there's
    // an empty page first, of which Molly never hears.
    tab.load("about:blank");
    pump::after(TIME_TO_BEGIN, move || {
        if let Some(tab) = get(number) {
            themed(&tab);
        }
    });
    pump::after(TIME_FOR_THE_EMPTY_PAGE, move || {
        if let Some(tab) = get(number).filter(|tab| !tab.blank_done.get()) {
            tab.end_process();
        }
    });
}

fn themed(tab: &Tab) {
    tab.themed.set(true);
    begin(tab);
}

/// The first page of its own. While the empty one is still on its way, what Chromium says of that would be
/// taken for this one, which then counted as loaded before it was there.
fn begin(tab: &Tab) {
    if !tab.themed.get() || !tab.blank_done.get() {
        return;
    }
    let first = tab.first.take();
    if let Some(url) = first {
        tab.go(&url);
    }
}

fn close(number: Number) {
    let Some(tab) = TABS.with_borrow_mut(|tabs| tabs.remove(&number)) else { return };
    tab.asks.refuse_all(&tab);
    tab.tools.fail_all(tools::GONE);
    permissions::end_visit(&tab);
    crate::channel::forget_pictures(number, None);
    if let Some(host) = tab.host() {
        host.close_browser(1);
    } else {
        contexts::done_with(number);
    }
}

pub fn close_all() {
    for tab in all() {
        close(tab.number);
    }
}

/// Chromium let go of a tab's browser.
pub fn closed(number: Number) {
    ALIVE.set(ALIVE.get().saturating_sub(1));
    // Not from inside the browser's own last callback.
    pump::later(move || contexts::done_with(number));
}

impl Tab {
    pub fn host(&self) -> Option<BrowserHost> {
        self.browser.borrow().as_ref()?.host()
    }

    pub fn browser(&self) -> Option<Browser> {
        self.browser.borrow().clone()
    }

    /// An address as Molly shows it. The private one of a preview never leaves the engine.
    pub fn shown(&self, url: &str) -> String {
        let shown = match &self.preview {
            Some(site) => site.shown(url),
            None => url.into(),
        };
        if shown.len() > LONGEST_SHOWN { address::origin(&shown).unwrap_or_default() } else { shown }
    }

    /// The origin of the page it's on, for a web page.
    pub fn origin(&self) -> Option<String> {
        if self.preview.is_some() {
            return None;
        }
        address::origin(&self.at.borrow().url)
    }

    /// Where the tab is changed. Molly hears it once.
    pub fn moved(&self, change: impl FnOnce(&mut At)) {
        change(&mut self.at.borrow_mut());
        let at = self.at.borrow().clone();
        if *self.told.borrow() == at {
            return;
        }
        self.told.replace(at.clone());
        say(ToMolly::At { tab: self.number, at });
    }

    /// The page has a new title. One that changes it without end would keep the main thread from
    /// everything else, so it's ended.
    pub fn titled(&self, title: &str) {
        let now = Instant::now();
        let (since, many) =
            self.titles.get().filter(|(since, _)| now - *since < Duration::from_secs(1)).unwrap_or((now, 0));
        self.titles.set(Some((since, many + 1)));
        if many == MOST_TITLES {
            tools::end_page(self);
        }
        if many >= MOST_TITLES {
            return;
        }
        // Chromium calls a page without a title by its address, which for a preview is private.
        let title = match &self.preview {
            Some(site) if title.contains(site.host()) => self.at.borrow().url.clone(),
            _ => title.into(),
        };
        // Chromium keeps four times as much. Molly never shows more than a line.
        self.moved(|at| at.title = text::line(&title, 1024));
    }

    /// Whether the empty page is still the only one.
    pub fn empty(&self) -> bool {
        !self.begun.get()
    }

    /// The empty page is there, or was stopped.
    pub fn blank_done(&self) {
        self.blank_done.set(true);
        let number = self.number;
        // Not from inside what Chromium says.
        pump::later(move || {
            if let Some(tab) = get(number) {
                begin(&tab);
            }
        });
    }

    /// Whether what Chromium says is about a page that's on its way or there, and not the empty one.
    pub fn under_way(&self) -> bool {
        self.first.borrow().is_none()
    }

    /// A page of its own is there, or Chromium's page for one that failed. Nobody goes back to the empty one.
    pub fn begun(&self) {
        if self.under_way() && !self.begun.replace(true) {
            tools::forget_history(self);
        }
    }

    /// A new main document is there.
    pub fn new_document(&self, url: &str) {
        if !self.under_way() {
            return;
        }
        self.begun();
        self.awaited.replace(url.into());
        self.documents.set(self.documents.get() + 1);
        self.moved(|at| at.url = self.shown(url));
        self.asks.refuse_for_page(self);
        self.popups.clear(self);
        permissions::moved_on(self);
        // Chromium keeps a zoom of its own for each site.
        self.set_zoom(self.zoom.get());
    }

    pub fn zoom(&self) -> f64 {
        self.zoom.get()
    }

    fn set_zoom(&self, factor: f64) {
        if !factor.is_finite() {
            return;
        }
        // As far as Chromium goes (`kMinimumBrowserZoomFactor`, `kMaximumBrowserZoomFactor`).
        self.zoom.set(factor.clamp(0.25, 5.0));
        // Each of Chromium's levels is a fifth more than the one before.
        if let Some(host) = self.host() {
            host.set_zoom_level(self.zoom.get().ln() / 1.2_f64.ln());
        }
    }

    fn load(&self, url: &str) {
        if let Some(frame) = self.browser().and_then(|b| b.main_frame()) {
            frame.load_url(Some(&text::cef(url)));
        }
    }

    /// Through Chromium's task manager. The developer tools would need an answer from the process itself.
    fn end_process(&self) {
        if let (Some(tasks), Some(browser)) = (task_manager_get(), self.browser()) {
            tasks.kill_task(tasks.task_id_for_browser_id(browser.identifier()));
        }
    }

    fn go(&self, url: &str) {
        self.awaited.replace(url.into());
        self.load(url);
    }

    /// Goes elsewhere. A page that's stuck or frozen would never let the next one in, so its scripts
    /// are stopped first. Later that would stop the next page's instead.
    fn leave(&self, how: impl FnOnce(&Tab) + 'static) {
        if !self.under_way() {
            return;
        }
        self.asks.refuse_sign_ins(self);
        self.freeze(false);
        // An empty tab has no page to ask. One that waits for the person does so without a script, and
        // Chromium takes the question away.
        if self.documents.get() == 0 || self.asks.covers_page() {
            return how(self);
        }
        tools::look_alive(self, TIME_TO_LEAVE, move |tab, stuck| {
            if stuck {
                tools::stop_scripts(tab);
            }
            how(tab);
        });
    }

    fn freeze(&self, frozen: bool) {
        if self.frozen.replace(frozen) != frozen && self.working.get() == 0 {
            tools::set_frozen(self, frozen);
        }
    }

    pub fn awake(&self) -> bool {
        self.working.get() > 0 || self.view.shown()
    }

    /// Keeps a hidden or frozen page going until as many calls of `rest`.
    pub fn work(&self) {
        self.working.set(self.working.get() + 1);
        if self.working.get() > 1 {
            return;
        }
        if self.frozen.get() {
            tools::set_frozen(self, false);
        }
        if !self.view.shown()
            && let Some(host) = self.host()
        {
            host.was_hidden(0);
        }
    }

    pub fn rest(&self) {
        self.working.set(self.working.get().saturating_sub(1));
        if self.working.get() > 0 {
            return;
        }
        if !self.view.shown()
            && let Some(host) = self.host()
        {
            host.was_hidden(1);
        }
        if self.frozen.get() {
            tools::set_frozen(self, true);
        }
    }

    fn hear(self: Rc<Self>, message: ToEngine) {
        use ToEngine::*;
        match message {
            // A preview is no place for the web. Molly opens a tab for that.
            Go { url, .. } => match address::refusal(&url) {
                None if self.preview.is_none() && !self.under_way() => {
                    self.first.replace(Some(url));
                }
                None if self.preview.is_none() => self.leave(move |tab| tab.go(&url)),
                _ => say(ToMolly::Refused { tab: self.number }),
            },
            Back { .. } => self.leave(|tab| {
                if let Some(browser) = tab.browser() {
                    browser.go_back();
                }
            }),
            Forward { .. } => self.leave(|tab| {
                if let Some(browser) = tab.browser() {
                    browser.go_forward();
                }
            }),
            Reload { fresh, .. } => self.leave(move |tab| match tab.browser() {
                // The first page to see is still on its way, was stopped, or its process ended. Chromium would load
                // the empty one again, and doesn't ask twice for what it still waits for.
                Some(browser) if tab.empty() || tab.at.borrow().url == "about:blank" => {
                    browser.stop_load();
                    tab.load(&tab.awaited.borrow());
                }
                Some(browser) if fresh => browser.reload_ignore_cache(),
                Some(browser) => browser.reload(),
                None => {}
            }),
            Stop { .. } => {
                if let Some(browser) = self.browser() {
                    browser.stop_load();
                }
            }
            Resize { size, .. } => view::resize(&self, size),
            Show { shown, .. } => {
                self.view.set_shown(shown);
                view::show(&self);
            }
            Freeze { frozen, .. } => self.freeze(frozen),
            Zoom { factor, .. } => self.set_zoom(factor),
            Focus { focused, .. } => input::focus(&self, focused),
            Pointer { x, y, what, held, .. } => input::pointer(&self, (x, y), what, held),
            Key { key, down, held, .. } => input::key(&self, &key, down, held),
            Edit { edit, .. } => input::edit(&self, edit),
            Compose { text, .. } => input::compose(&self, &text),
            Find { text, forward, again, .. } => input::find(&self, &text, forward, again),
            StopFind { .. } => input::stop_find(&self),
            AnswerDialog { id, answer, .. } => self.asks.answer_dialog(id, answer),
            AnswerPermission { id, answer, .. } => permissions::answer(&self, id, answer),
            AnswerSignIn { id, with, .. } => self.asks.answer_sign_in(id, with),
            AnswerDownload { id, to, .. } => crate::downloads::answer(&self, id, to),
            AnswerMenu { id, choice, .. } => menus::answer(&self, id, choice),
            OpenBlocked { .. } => self.popups.open_blocked(&self),
            Run { id, function, .. } => tools::run(&self, id, &function),
            Picture { id, part, scale, .. } => tools::picture(&self, id, part, scale),
            Hello { .. }
            | Open { .. }
            | Close { .. }
            | Dark { .. }
            | Rate { .. }
            | Forget { .. }
            | Insert { .. }
            | HeldPage { .. }
            | Ping
            | Quit => {}
        }
    }

    /// The page's process ended.
    pub fn crashed(&self) {
        self.asks.refuse_for_page(self);
        self.tools.fail_all("The page stopped working.");
        view::close_list(self);
        self.moved(|at| at.loading = false);
        say(ToMolly::Crashed { tab: self.number });
    }
}

/// How long the browsers get to close when the engine ends, so the last cookies are written.
pub const TIME_TO_CLOSE: Duration = Duration::from_secs(3);
