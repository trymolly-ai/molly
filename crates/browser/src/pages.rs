//! The tabs, and the engine their pages run in: what Molly can do with them.

use std::cell::Cell;
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, Instant};

use browser_shared::message::{
    DialogAnswer, Edit, Id, MenuChoice, PermissionAnswer, Rect, SignIn, Size, Source, ToEngine,
};
use browser_shared::{ENGINE_REVISION, address, one_clipboard};
use rune::KeyEvent;
use serde_json::Value;

use crate::TabId;
use crate::engine::{Engine, Start};
use crate::failure::{Failure, Why};
use crate::sites::{self, Sites};
use crate::tab::Tab;

/// The most text that's pasted that way. The engine takes as much at once and no more.
const LONGEST_PASTE: usize = 4 << 20;
/// How many tabs out of sight keep their last picture, to have it at once when they show again. On a
/// sharp screen one takes about 25 MB, so together they stay at half of what the engine itself takes.
const KEPT_PICTURES: usize = 6;
/// Changes of a page's size smaller than these are only rounding.
const SAME_SIZE: u32 = 1;
const SAME_SCALE: f64 = 0.01;

/// Molly's folders: one for what isn't the person's own, one for what is.
pub struct Home {
    pub state: PathBuf,
    pub data: PathBuf,
}

#[derive(Clone, Debug, PartialEq)]
pub enum State {
    /// Nothing needed it yet.
    Idle,
    Starting,
    Running,
    /// There's no engine beside this Molly.
    Missing,
    /// Nobody makes one for this computer.
    Unsupported,
    Failed(Failure),
}

/// What a script or a picture that was asked for came to.
#[derive(Clone, Debug, PartialEq)]
pub enum Answer {
    Said(Value),
    Picture(Vec<u8>),
}

impl Answer {
    pub fn said(self) -> Option<Value> {
        match self {
            Answer::Said(value) => Some(value),
            Answer::Picture(_) => None,
        }
    }
    pub fn picture(self) -> Option<Vec<u8>> {
        match self {
            Answer::Picture(png) => Some(png),
            Answer::Said(_) => None,
        }
    }
}

pub struct Pages {
    /// None: the engine never starts, as in a test.
    pub(crate) home: Option<Home>,
    pub(crate) wake: rune::Waker,
    /// The chords that are the app's, whatever a page would do with them.
    pub(crate) keeps: fn(&KeyEvent) -> bool,
    pub(crate) state: State,
    pub(crate) engine: Option<Engine>,
    /// When the engine was started.
    pub(crate) began: Instant,
    /// It handed over a picture since.
    pub(crate) drew: bool,
    /// Pictures come the slow way that always works, and the engine leaves the graphics card alone.
    pub(crate) plain: bool,
    /// This is its second start, and it hasn't said a word yet. One that ends before that gets no third.
    pub(crate) again: bool,
    /// The part that the tests' own program plays as the engine.
    #[cfg(test)]
    pub(crate) plays: Option<&'static str>,
    /// When the engine was last asked whether it still answers, and whether it still owes that.
    pub(crate) asked: Option<Instant>,
    pub(crate) owes: bool,
    /// It may take its time, as a stand-in does.
    pub(crate) patient: bool,
    pub(crate) tabs: Vec<Tab>,
    last: u64,
    /// Since when there's no tab.
    pub(crate) empty: Option<Instant>,
    /// Since when a tab in sight has nothing to show, where that's worth a second start.
    pub(crate) blank: Option<(TabId, Instant)>,
    pub(crate) blank_matters: bool,
    in_sight: Vec<TabId>,
    focused: Option<TabId>,
    /// The page's element has the keyboard.
    pub keyboard: bool,
    /// What a pinch has come to that wasn't a whole step yet.
    pub(crate) pinched: f32,
    /// The size of the last page, for the next tab.
    room: Size,
    pub(crate) answers: HashMap<Id, Option<Result<Answer, String>>>,
    pub(crate) saving: HashMap<Id, PathBuf>,
    pub(crate) sites: Sites,
    pub(crate) dark: Cell<bool>,
    pub(crate) told_dark: bool,
    pub(crate) rate: Cell<u32>,
    pub(crate) told_rate: u32,
    pub(crate) software: Cell<bool>,
}

impl Default for Pages {
    fn default() -> Self {
        let now = Instant::now();
        Pages {
            home: None,
            wake: Arc::new(|| {}),
            keeps: |_| false,
            state: State::Idle,
            engine: None,
            began: now,
            drew: false,
            plain: false,
            again: false,
            #[cfg(test)]
            plays: None,
            asked: None,
            owes: false,
            patient: false,
            tabs: Vec::new(),
            last: 0,
            empty: None,
            blank: None,
            blank_matters: cfg!(windows),
            in_sight: Vec::new(),
            focused: None,
            keyboard: false,
            pinched: 0.0,
            room: Size { w: 800, h: 600, scale: 1.0 },
            answers: HashMap::new(),
            saving: HashMap::new(),
            sites: Sites::default(),
            dark: Cell::new(false),
            told_dark: false,
            rate: Cell::new(60),
            told_rate: 60,
            software: Cell::new(false),
        }
    }
}

impl Pages {
    /// From here on the engine can start. `keeps` are the chords no page gets.
    pub fn set_up(&mut self, home: Home, wake: rune::Waker, keeps: fn(&KeyEvent) -> bool) {
        self.sites = Sites::open(&home.data);
        (self.home, self.wake, self.keeps) = (Some(home), wake, keeps);
    }

    pub fn state(&self) -> &State {
        &self.state
    }

    /// Shows the app as it is with the engine in `state`: for tests, and pictures of the app.
    pub fn pretend(&mut self, state: State) {
        self.state = state;
    }

    /// Whether a tab that opens now would show its page.
    pub fn can_open(&self) -> bool {
        let there = || {
            self.home
                .as_ref()
                .is_some_and(|home| matches!(crate::place::find(Some(&home.state)), crate::place::Place::Here { .. }))
        };
        match self.state {
            State::Starting | State::Running => self.engine.is_some(),
            State::Idle | State::Missing => there(),
            State::Unsupported | State::Failed(_) => false,
        }
    }

    /// Starts the engine before there's a page, so the first one doesn't wait for it.
    pub fn warm(&mut self) {
        if self.engine.is_none() && matches!(self.state, State::Idle | State::Missing) {
            self.begin();
        }
    }

    /// Looks for the engine again, or ends it and starts another. Each tab loads its page again.
    pub fn restart(&mut self) {
        if let Some(engine) = self.engine.take() {
            engine.end(false);
        }
        self.begin();
    }

    fn begin(&mut self) {
        self.again = false;
        self.begin_after(None);
    }

    /// The second start, after `failure`. There's no third until something else asks for the engine.
    pub(crate) fn begin_again(&mut self, failure: &Failure) {
        if let Some(engine) = self.engine.take() {
            engine.end(false);
        }
        self.again = true;
        self.begin_after(Some(failure.to_string()));
    }

    fn begin_after(&mut self, failure: Option<String>) {
        let Some(home) = &self.home else { return };
        let language = rune::system_languages().first().cloned();
        let start = Start {
            state: home.state.clone(),
            language,
            gpu: self.card(),
            after: failure,
            #[cfg(test)]
            instead: None,
        };
        #[cfg(test)]
        let start = self.plays.map(|part| crate::engine::tests::played_by(part, &start)).unwrap_or(start);
        self.greet(Engine::start(start, self.wake.clone()));
    }

    /// The graphics card the engine draws with: the window's, so that it can show the pictures.
    fn card(&self) -> Option<String> {
        if self.plain || self.software.get() {
            return Some("off".to_owned());
        }
        #[cfg(windows)]
        return rune::native_surface::windows::adapter_luid().map(|(high, low)| format!("{high},{low}"));
        #[cfg(not(windows))]
        None
    }

    /// Tells a new engine all it needs. It reads that once it runs.
    pub(crate) fn greet(&mut self, mut engine: Engine) {
        let frames = engine.frames(self.plain || self.software.get());
        (self.told_dark, self.told_rate) = (self.dark.get(), self.rate.get());
        engine.send(
            ToEngine::Hello {
                revision: ENGINE_REVISION,
                dark: self.told_dark,
                rate: self.told_rate,
                sites: self.sites.answers(),
                frames,
            },
            Vec::new(),
        );
        (self.engine, self.state, self.began) = (Some(engine), State::Starting, Instant::now());
        (self.drew, self.asked, self.owes, self.blank) = (false, None, false, None);
        self.empty = self.tabs.is_empty().then_some(self.began);
        self.lose_answers("The browser started again.");
        for id in self.tabs.iter().map(|tab| tab.id).collect::<Vec<_>>() {
            self.open_again(id);
        }
        if let Some(number) = self.focused.and_then(|id| self.number(id)) {
            self.send(ToEngine::Focus { tab: number, focused: true });
        }
    }

    /// The engine is gone, and why. The tabs stay for the next one.
    pub(crate) fn fail(&mut self, failure: Failure) {
        self.engine = None;
        self.lose_answers("The browser stopped.");
        for tab in &mut self.tabs {
            tab.clear();
            tab.loading = false;
        }
        self.state =
            if self.tabs.is_empty() && failure.why == Why::Stopped { State::Idle } else { State::Failed(failure) };
    }

    fn lose_answers(&mut self, why: &str) {
        for answer in self.answers.values_mut() {
            answer.get_or_insert_with(|| Err(why.to_owned()));
        }
        self.saving.clear();
    }

    /// The app quits.
    pub fn quit(&mut self) {
        if let Some(engine) = self.engine.take() {
            engine.end(true);
        }
        self.state = State::Idle;
    }

    pub(crate) fn send(&mut self, message: ToEngine) {
        self.send_with(message, Vec::new());
    }

    fn send_with(&mut self, message: ToEngine, bytes: Vec<u8>) {
        let Some(engine) = &self.engine else { return };
        engine.send(message, bytes);
        // Now and then it's asked for a sign of life, but only when it's given something to do.
        let now = Instant::now();
        if self.state == State::Running
            && !self.owes
            && !self.patient
            && self.asked.is_none_or(|at| now - at > Duration::from_secs(1))
        {
            engine.send(ToEngine::Ping, Vec::new());
            (self.asked, self.owes) = (Some(now), true);
        }
    }

    /// Sends what `message` makes of the tab's number, when the tab is there.
    pub(crate) fn tell(&mut self, tab: TabId, message: impl FnOnce(u64) -> ToEngine) {
        if let Some(number) = self.number(tab) {
            self.send(message(number));
        }
    }

    fn number(&self, tab: TabId) -> Option<u64> {
        self.tab(tab).map(|tab| tab.number)
    }

    pub(crate) fn next(&mut self) -> u64 {
        self.last += 1;
        self.last
    }

    // Tabs.

    pub fn tab(&self, tab: TabId) -> Option<&Tab> {
        self.tabs.iter().find(|t| t.id == tab)
    }

    pub(crate) fn tab_mut(&mut self, tab: TabId) -> Option<&mut Tab> {
        self.tabs.iter_mut().find(|t| t.id == tab)
    }

    /// Opens a web page in a new tab, and starts the engine when it doesn't run.
    pub fn open(&mut self, url: &str) -> TabId {
        self.open_as(Source::Web(url.to_owned()), url, None)
    }

    /// Opens any page. `address` is what stands for it until it has loaded; `size` is its width,
    /// height and pixels a point, or that of the page before.
    pub fn open_as(&mut self, source: Source, address: &str, size: Option<([f32; 2], f32)>) -> TabId {
        let failed =
            self.tabs.is_empty() && matches!(&self.state, State::Failed(failure) if failure.why != Why::Drawing);
        let id = self.next();
        let size = size.map_or(self.room, |([w, h], scale)| sized(w, h, scale));
        self.tabs.push(Tab::new(id, source, address.to_owned(), size));
        self.empty = None;
        if self.engine.is_some() {
            self.open_again(id);
        } else if failed || matches!(self.state, State::Idle | State::Missing) {
            self.begin();
        }
        id
    }

    /// Shows another page in a tab from the start, as if it had just been opened.
    pub fn show_instead(&mut self, tab: TabId, source: Source, address: &str) {
        self.tell(tab, |tab| ToEngine::Close { tab });
        let Some(it) = self.tab_mut(tab) else { return };
        // A size chosen for a file stays with it, and a site has its own.
        if it.is_web() {
            it.zoom = 1.0;
        }
        (it.source, it.url, it.title) = (source, address.to_owned(), String::new());
        (it.back, it.forward, it.broke, it.refused) = (false, false, None, false);
        self.open_again(tab);
    }

    fn open_again(&mut self, tab: TabId) {
        let number = self.next();
        let Some(at) = self.tabs.iter().position(|t| t.id == tab) else { return };
        let it = &mut self.tabs[at];
        it.clear();
        (it.number, it.loading, it.told_size, it.broke, it.frozen) = (number, true, it.size, None, false);
        it.told_url.clear();
        if let Source::Web(url) = &mut it.source {
            url.clone_from(&it.url);
        }
        if it.is_web() {
            it.zoom = self.sites.zoom(&it.url);
        }
        let open = ToEngine::Open {
            tab: number,
            source: it.source.clone(),
            size: it.size,
            zoom: it.zoom,
            shown: it.shown || it.awake,
        };
        self.send(open);
    }

    pub fn close(&mut self, tab: TabId) {
        self.tell(tab, |tab| ToEngine::Close { tab });
        self.tabs.retain(|t| t.id != tab);
        self.in_sight.retain(|t| *t != tab);
        if self.focused == Some(tab) {
            self.focused = None;
        }
        if self.tabs.is_empty() {
            self.empty = Some(Instant::now());
            // Whatever that page did to the engine, the next one starts afresh. A graphics card that
            // can't draw it doesn't get better.
            if matches!(&self.state, State::Failed(failure) if failure.why != Why::Drawing) {
                (self.engine, self.state) = (None, State::Idle);
            }
        }
    }

    /// Goes to a web address in a tab. One that doesn't open here leaves the page as it is.
    pub fn go(&mut self, tab: TabId, url: &str) {
        let Some(it) = self.tab_mut(tab) else { return };
        it.refused = address::refusal(url).is_some();
        if it.refused {
            return;
        }
        // A page from a file or from Molly runs apart from the web, so the web can't take its place.
        if !it.is_web() {
            return self.show_instead(tab, Source::Web(url.to_owned()), url);
        }
        (it.url, it.loading, it.broke) = (url.to_owned(), true, None);
        self.match_zoom(tab);
        self.tell(tab, |tab| ToEngine::Go { tab, url: url.to_owned() });
    }

    pub fn back(&mut self, tab: TabId) {
        if let Some(it) = self.tab_mut(tab) {
            it.broke = None;
        }
        self.tell(tab, |tab| ToEngine::Back { tab });
    }

    pub fn forward(&mut self, tab: TabId) {
        if let Some(it) = self.tab_mut(tab) {
            it.broke = None;
        }
        self.tell(tab, |tab| ToEngine::Forward { tab });
    }

    pub fn stop(&mut self, tab: TabId) {
        self.tell(tab, |tab| ToEngine::Stop { tab });
    }

    /// `fresh`: nothing that was kept from before is used.
    pub fn reload(&mut self, tab: TabId, fresh: bool) {
        if let Some(it) = self.tab_mut(tab) {
            (it.loading, it.broke) = (true, None);
        }
        self.tell(tab, |tab| ToEngine::Reload { tab, fresh });
    }

    /// The tabs in sight. The others draw nothing.
    pub fn show(&mut self, tabs: &[TabId]) {
        if self.in_sight == tabs {
            return;
        }
        self.in_sight = tabs.to_vec();
        let now = Instant::now();
        for i in 0..self.tabs.len() {
            let tab = &mut self.tabs[i];
            let shown = tabs.contains(&tab.id);
            if tab.shown == shown {
                continue;
            }
            let drew = tab.shown || tab.awake;
            tab.shown = shown;
            if shown {
                tab.appears(now);
            } else {
                tab.hidden = Some(now);
                tab.close_list();
            }
            let id = tab.id;
            self.draw_or_not(id, drew);
        }
        self.forget_old_pictures();
    }

    /// Keeps a tab going that's out of sight, as while its picture is taken.
    pub fn keep_awake(&mut self, tab: TabId, awake: bool) {
        let Some(it) = self.tab_mut(tab).filter(|it| it.awake != awake) else { return };
        it.awake = awake;
        let was = it.shown || !awake;
        self.draw_or_not(tab, was);
    }

    /// Tells the engine whether a tab draws, when that changed from `was`.
    fn draw_or_not(&mut self, tab: TabId, was: bool) {
        let Some(it) = self.tab(tab) else { return };
        let draws = it.shown || it.awake;
        if draws == was {
            return;
        }
        self.tell(tab, |tab| ToEngine::Show { tab, shown: draws });
        if draws {
            self.tell_size(tab);
        }
    }

    fn forget_old_pictures(&mut self) {
        let mut old: Vec<(Instant, usize)> = self
            .tabs
            .iter()
            .enumerate()
            .filter(|(_, t)| t.drawn().is_some())
            .filter_map(|(i, t)| Some((t.hidden?, i)))
            .collect();
        old.sort_unstable();
        for (_, i) in old.iter().rev().skip(KEPT_PICTURES) {
            self.tabs[*i].picture.clear();
        }
    }

    /// Stops a page's scripts and timers, or lets them go on. Whether that could be asked for.
    pub fn freeze(&mut self, tab: TabId, frozen: bool) -> bool {
        let Some(it) = self.tab_mut(tab) else { return false };
        it.frozen = frozen;
        self.tell(tab, |tab| ToEngine::Freeze { tab, frozen });
        self.engine.is_some()
    }

    /// The tab whose page has the keyboard.
    pub fn focused(&self) -> Option<TabId> {
        self.focused
    }

    pub fn focus(&mut self, tab: Option<TabId>) {
        let tab = tab.filter(|tab| self.tab(*tab).is_some());
        if self.focused == tab {
            return;
        }
        if let Some(old) = std::mem::replace(&mut self.focused, tab) {
            self.stop_composing(old);
            self.tell(old, |tab| ToEngine::Focus { tab, focused: false });
        }
        let Some(new) = tab else { return };
        // A key on its way to the page isn't an answer to what it asks.
        if let Some(it) = self.tab_mut(new) {
            it.appears(Instant::now());
        }
        self.tell(new, |tab| ToEngine::Focus { tab, focused: true });
    }

    /// Lays a tab out `w` by `h` points large, with `scale` pixels to a point.
    pub fn resize(&mut self, tab: TabId, w: f32, h: f32, scale: f32) {
        if ![w, h, scale].iter().all(|n| n.is_finite() && *n > 0.0) {
            return;
        }
        let size = sized(w, h, scale);
        let Some(it) = self.tab_mut(tab) else { return };
        it.size = size;
        if it.shown || it.awake {
            self.tell_size(tab);
        }
    }

    /// The same for the tab in the Browser, whose size the next one starts with.
    pub(crate) fn fit(&mut self, tab: TabId, w: f32, h: f32, scale: f32) {
        self.resize(tab, w, h, scale);
        if let Some(it) = self.tab(tab) {
            self.room = it.size;
        }
    }

    fn tell_size(&mut self, tab: TabId) {
        let Some(it) = self.tab_mut(tab) else { return };
        let (size, told) = (it.size, it.told_size);
        if size.w.abs_diff(told.w) < SAME_SIZE
            && size.h.abs_diff(told.h) < SAME_SIZE
            && (size.scale - told.scale).abs() < SAME_SCALE
        {
            return;
        }
        it.told_size = size;
        self.tell(tab, |tab| ToEngine::Resize { tab, size });
    }

    /// Makes a page a step larger or smaller, or as it was made. Its site stays so.
    pub fn zoom(&mut self, tab: TabId, larger: Option<bool>) {
        let Some(it) = self.tab(tab) else { return };
        let factor = larger.map_or(1.0, |larger| sites::step(it.zoom, larger));
        let url = it.url.clone();
        if !it.is_web() {
            return self.set_zoom(tab, factor);
        }
        self.sites.set_zoom(&url, factor);
        for id in self.tabs.iter().filter(|t| t.is_web()).map(|t| t.id).collect::<Vec<_>>() {
            self.match_zoom(id);
        }
        // A page of no site at all, such as a blank one, still zooms.
        self.set_zoom(tab, factor);
    }

    fn set_zoom(&mut self, tab: TabId, factor: f64) {
        let Some(it) = self.tab_mut(tab) else { return };
        if it.zoom == factor {
            return;
        }
        it.zoom = factor;
        self.tell(tab, |tab| ToEngine::Zoom { tab, factor });
    }

    /// Gives a web page the size its site has.
    pub(crate) fn match_zoom(&mut self, tab: TabId) {
        let Some(it) = self.tab(tab).filter(|it| it.is_web()) else { return };
        self.set_zoom(tab, self.sites.zoom(&it.url));
    }

    /// Whether pages are asked to be dark. A view may say it as it draws.
    pub fn set_dark(&self, dark: bool) {
        if self.dark.replace(dark) != dark {
            (self.wake)();
        }
    }

    /// Whether the processor draws the window. A view says it as it draws.
    pub fn set_software(&self, software: bool) {
        self.software.set(software);
    }

    /// The screen's pictures a second. The window says it as it draws, and pages are drawn as often. Never
    /// less than Chromium takes when it knows no screen, since Windows can say 0 or 1 for "the usual". Nor
    /// more than Chromium's own most (`kMaxFramesPerSecond`), which no screen goes past.
    pub fn set_rate(&self, hz: f64) {
        self.rate.set((hz.round() as u32).clamp(60, 1000));
    }

    // Looking for words.

    /// Looks for `words`: from the start, or on from the match before when they're the same.
    pub fn find(&mut self, tab: TabId, words: &str, forward: bool) {
        if words.is_empty() {
            return self.stop_finding(tab);
        }
        let Some(it) = self.tab_mut(tab) else { return };
        let again = it.finds == words && it.found.is_some();
        if !again {
            (it.finds, it.found) = (words.to_owned(), None);
        }
        self.tell(tab, |tab| ToEngine::Find { tab, text: words.to_owned(), forward, again });
    }

    pub fn stop_finding(&mut self, tab: TabId) {
        let Some(it) = self.tab_mut(tab) else { return };
        if it.finds.is_empty() {
            return;
        }
        (it.finds, it.found) = (String::new(), None);
        self.tell(tab, |tab| ToEngine::StopFind { tab });
    }

    // Answers to what pages ask. One that comes too soon after its question is dropped.

    pub fn answer_dialog(&mut self, tab: TabId, id: Id, answer: DialogAnswer) {
        if self.tab_mut(tab).and_then(|it| it.dialog.take_if(|q| q.id == id && q.ready)).is_none() {
            return;
        }
        self.tell(tab, |tab| ToEngine::AnswerDialog { tab, id, answer });
    }

    pub fn answer_permission(&mut self, tab: TabId, id: Id, answer: PermissionAnswer) {
        let Some(it) = self.tab_mut(tab) else { return };
        if it.permissions.first().is_none_or(|q| q.id != id || !q.ready && answer != PermissionAnswer::Dismiss) {
            return;
        }
        let question = it.permissions.remove(0);
        if let Some(next) = it.permissions.first_mut() {
            next.shows(Instant::now());
        }
        if answer == PermissionAnswer::AllowAlways {
            self.sites.allow(&question.asks.origin, &question.asks.of);
        }
        self.tell(tab, |tab| ToEngine::AnswerPermission { tab, id, answer });
    }

    /// `None` cancels.
    pub fn answer_sign_in(&mut self, tab: TabId, id: Id, with: Option<SignIn>) {
        if self.tab_mut(tab).and_then(|it| it.sign_in.take_if(|q| q.id == id && q.ready)).is_none() {
            return;
        }
        self.tell(tab, |tab| ToEngine::AnswerSignIn { tab, id, with });
    }

    /// Where a download goes. `None` cancels it.
    pub fn answer_download(&mut self, tab: TabId, id: Id, to: Option<PathBuf>) {
        if let Some(to) = &to {
            self.saving.insert(id, to.clone());
        }
        self.tell(tab, |tab| ToEngine::AnswerDownload { tab, id, to });
    }

    /// Whether a download that hasn't ended goes to `path`, which may not be there yet.
    pub fn saves_to(&self, path: &Path) -> bool {
        self.saving.values().any(|to| to == path)
    }

    /// `None` closes the menu.
    pub fn answer_menu(&mut self, tab: TabId, id: Id, choice: Option<MenuChoice>) {
        debug_assert!(
            !(!one_clipboard() && choice == Some(MenuChoice::Edit(Edit::Paste))),
            "Molly reads its clipboard and calls `paste`"
        );
        self.tell(tab, |tab| ToEngine::AnswerMenu { tab, id, choice });
    }

    /// Opens the last pop-up that was blocked.
    pub fn open_blocked(&mut self, tab: TabId) {
        if self.tab(tab).is_some_and(|it| it.blocked.as_ref().is_some_and(|q| q.ready)) {
            self.tell(tab, |tab| ToEngine::OpenBlocked { tab });
        }
    }

    /// Lets go of a link for another app. Gives it back when the person chose to `open` it.
    pub fn take_app_link(&mut self, tab: TabId, open: bool) -> Option<String> {
        let it = self.tab_mut(tab)?;
        it.app_link.take_if(|q| q.ready || !open).map(|q| q.asks).filter(|_| open)
    }

    pub fn wave_off_blocked(&mut self, tab: TabId) {
        if let Some(it) = self.tab_mut(tab) {
            it.blocked = None;
        }
    }

    // Into the page. Each gives a number to ask for the answer with; None while there's no engine.

    /// Calls `function`, JavaScript source, with the page's document as `this`.
    pub fn run(&mut self, tab: TabId, function: &str) -> Option<Id> {
        self.ask(tab, |tab, id| ToEngine::Run { tab, id, function: function.to_owned() })
    }

    /// Takes a PNG of what the page shows, or of a part of it, with `scale` pixels to a point.
    pub fn picture(&mut self, tab: TabId, part: Option<Rect>, scale: f64) -> Option<Id> {
        self.ask(tab, |tab, id| ToEngine::Picture { tab, id, part, scale })
    }

    fn ask(&mut self, tab: TabId, message: impl FnOnce(u64, Id) -> ToEngine) -> Option<Id> {
        self.engine.as_ref()?;
        let number = self.number(tab)?;
        let id = self.next();
        self.answers.insert(id, None);
        self.send(message(number, id));
        Some(id)
    }

    /// The answer, once it's there. It's given once.
    pub fn take_answer(&mut self, id: Id) -> Option<Result<Answer, String>> {
        self.answers.get(&id)?.as_ref()?;
        self.answers.remove(&id)?
    }

    /// Nobody wants that answer any more.
    pub fn forget(&mut self, id: Id) {
        if self.answers.remove(&id).is_some_and(|answer| answer.is_none()) {
            self.send(ToEngine::Forget { id });
        }
    }

    /// Whether a page that Molly holds is to be given, as when it loads again by itself.
    pub fn wants_page(&self, tab: TabId) -> bool {
        self.tab(tab).is_some_and(|it| it.wants.is_some())
    }

    pub fn give_page(&mut self, tab: TabId, html: String) {
        let Some(it) = self.tab_mut(tab) else { return };
        let (Some(id), number) = (it.wants.take(), it.number) else { return };
        self.send_with(ToEngine::HeldPage { tab: number, id, found: true }, html.into_bytes());
    }

    /// Text for where the caret is, from Molly's clipboard.
    pub fn paste(&mut self, tab: TabId, text: &str) {
        self.insert(tab, &text[..text.floor_char_boundary(LONGEST_PASTE)]);
    }

    pub(crate) fn insert(&mut self, tab: TabId, text: &str) {
        let Some(number) = self.number(tab).filter(|_| !text.is_empty()) else { return };
        self.send_with(ToEngine::Insert { tab: number }, text.into());
    }
}

fn sized(w: f32, h: f32, scale: f32) -> Size {
    Size { w: w.round().max(1.0) as u32, h: h.round().max(1.0) as u32, scale: f64::from(scale.max(1.0)) }
}

#[cfg(test)]
#[path = "pages_tests.rs"]
mod tests;
