//! What the engine says, checked and kept, and what of it the app has to act on.

use std::time::{Duration, Instant};

use browser_shared::ENGINE_REVISION;
use browser_shared::message::{Id, Menu, ToEngine, ToMolly};

use crate::TabId;
use crate::engine::End;
use crate::failure::{Failure, Why};
use crate::pages::{Answer, Pages, State};
use crate::question::Question;
use crate::tab::{Asks, Broke, Permissions, Tab};

/// How long a start may take. A virus scanner reads several hundred megabytes the first time.
const START: Duration = Duration::from_secs(90);
/// How long the engine may say nothing at all when it owes an answer. Windows calls a window hung after
/// as long. Sooner would be wrong: copying the biggest picture the engine takes keeps it silent for 3.4
/// seconds. Later leaves a person before pages that don't move, without a word.
const SILENCE: Duration = Duration::from_secs(5);
/// How long the engine stays without a tab. It takes 300 MB, and is back in a fifth of a second.
const UNUSED: Duration = Duration::from_secs(60);
/// How long a page in sight may have nothing to show before the graphics card is blamed. Chromium itself
/// takes a card for hung after 15 to 30 seconds (`kGpuWatchdogTimeout`), and the person sees nothing until
/// then.
const FIRST_PICTURE: Duration = Duration::from_secs(15);
/// The pointer keeps its look while the page moves under it, and this much longer. On a trackpad a page
/// can go on by itself up to 100 ms after the fingers left, says Chromium's `mouse_wheel_phase_handler.h`,
/// and the pointer would flicker in between. Much later it's still wrong when a link is pressed.
const SCROLLS: Duration = Duration::from_millis(150);
/// How long news are taken in at once: half a picture at 120 a second, so a busy page never holds up the
/// window. Thousands fit in it, so nothing falls behind either.
const HEARS_FOR: Duration = Duration::from_millis(4);
/// The most of a dialog's words that's shown, in characters. Chromium cuts its own dialogs there too
/// (`kMessageTextMaxSize`), so no page counts on more, and the buttons stay in reach.
const DIALOG_WORDS: usize = 2000;

/// Something for the app to do.
#[derive(Clone, Debug, PartialEq)]
pub enum Event {
    /// A page opened another one in a new tab.
    Opens {
        from: TabId,
        url: String,
        behind: bool,
    },
    /// The tab only ever held a download, so there's nothing to show in it.
    OnlyDownloaded(TabId),
    /// Wants to know where a file goes ([`Pages::answer_download`]).
    Download {
        tab: TabId,
        id: Id,
        name: String,
    },
    /// A right click ([`Pages::answer_menu`]).
    Menu {
        tab: TabId,
        id: Id,
        menu: Menu,
    },
    CopyText(String),
    /// A PNG.
    CopyPicture(Vec<u8>),
}

#[derive(Debug, Default)]
pub struct News {
    pub events: Vec<Event>,
    /// Something that shows is different.
    pub changed: bool,
    /// When to ask again if nothing happens before.
    pub wake: Option<Duration>,
}

impl News {
    pub(crate) fn wake_in(&mut self, wait: Duration) {
        self.wake = Some(self.wake.map_or(wait, |before| before.min(wait)));
    }

    /// Whether `since` is `wait` ago. Until then the app wakes for it.
    fn past(&mut self, now: Instant, since: Instant, wait: Duration) -> bool {
        let gone = now.saturating_duration_since(since);
        if gone < wait {
            self.wake_in(wait - gone);
        }
        gone >= wait
    }
}

impl Pages {
    /// Takes in what the engine said, and does what's due. Called whenever the app wakes.
    pub fn news(&mut self) -> News {
        self.news_at(Instant::now())
    }

    pub(crate) fn news_at(&mut self, now: Instant) -> News {
        let mut news = News::default();
        let before = self.state.clone();
        self.hear(HEARS_FOR, &mut news);
        self.look_after(now, &mut news);
        if self.told_dark != self.dark.get() {
            self.told_dark = self.dark.get();
            self.send(ToEngine::Dark { dark: self.told_dark });
        }
        if self.told_rate != self.rate.get() {
            self.told_rate = self.rate.get();
            self.send(ToEngine::Rate { rate: self.told_rate });
        }
        news.changed |= self.state != before;
        news
    }

    pub(crate) fn hear(&mut self, most: Duration, news: &mut News) {
        let began = Instant::now();
        while let Some((message, bytes)) = self.engine.as_ref().and_then(|engine| engine.inbox.next()) {
            self.owes = false;
            if matches!(&self.state, State::Failed(failure) if failure.why == Why::Hung) {
                self.state = State::Running;
            }
            self.take_in(message, bytes, news);
            if began.elapsed() >= most {
                break;
            }
        }
        let Some(engine) = &self.engine else { return };
        let (frames, end) = (engine.inbox.frames(), engine.inbox.end());
        if !engine.inbox.is_empty() {
            news.wake_in(Duration::ZERO);
        }
        for ((number, list), frame) in frames {
            let Some(tab) = self.tabs.iter_mut().find(|tab| tab.number == number) else { continue };
            // One that's hidden may still have been on its way.
            if !tab.shown && !tab.awake {
                continue;
            }
            let picture = if list { &mut tab.list } else { &mut tab.picture };
            let first = picture.size().is_none() || picture.size() != Some(frame.size);
            // Another picture draws itself. Only its size is news.
            news.changed |= picture.take(frame, &self.wake) && first;
            self.drew = true;
        }
        match end {
            None | Some(End::Left) => {}
            Some(End::Missing) => (self.engine, self.state) = (None, State::Missing),
            Some(End::Unsupported) => (self.engine, self.state) = (None, State::Unsupported),
            Some(End::Failed(failure)) => {
                let quit = failure.why == Why::QuitStarting;
                let card = self.blank_matters && !self.drew && !self.tabs.is_empty();
                // Where the card may be to blame, the second start is the one without it.
                if quit && !self.again && (self.plain || !card) {
                    self.begin_again(&failure);
                } else if card && (self.plain || !self.again) && (quit || failure.why == Why::Stopped) {
                    self.draw_another_way(&failure);
                } else {
                    self.fail(failure);
                }
            }
        }
    }

    /// What time alone brings.
    fn look_after(&mut self, now: Instant, news: &mut News) {
        let hung = || Failure::from(Why::Hung);
        if self.engine.is_some() && self.state == State::Starting && news.past(now, self.began, START) {
            if let Some(engine) = self.engine.take() {
                engine.end(false);
            }
            self.fail(hung());
        }
        if let Some(asked) = self.asked.filter(|_| self.owes && self.state == State::Running)
            && news.past(now, asked, SILENCE)
        {
            // It may only be busy: anything it says takes this back.
            self.state = State::Failed(hung());
        }
        if self.engine.is_some()
            && let Some(empty) = self.empty
            && news.past(now, empty, UNUSED)
        {
            (self.engine, self.state, self.empty) = (None, State::Idle, None);
        }
        // Once anything was drawn the card is fine. A page can also have nothing to show because it
        // failed, or because it waits for the person.
        let blank = |tab: &&Tab| tab.shown && tab.drawn().is_none() && tab.broke.is_none() && !tab.asks();
        let blank = self
            .tabs
            .iter()
            .find(blank)
            .map(|tab| tab.id)
            .filter(|_| self.blank_matters && !self.drew && self.state == State::Running);
        self.blank = blank.map(|tab| self.blank.filter(|(before, _)| *before == tab).unwrap_or((tab, now)));
        let blank = self.blank.is_some_and(|(_, since)| news.past(now, since, FIRST_PICTURE));
        if blank || !self.plain && self.tabs.iter().any(|tab| tab.picture.trouble()) {
            self.draw_another_way(&Why::Drawing.into());
        }

        for tab in self.tabs.iter_mut().filter(|tab| tab.shown) {
            let questions = [
                tab.dialog.as_mut().map(|q| q.pass(now)),
                tab.sign_in.as_mut().map(|q| q.pass(now)),
                tab.blocked.as_mut().map(|q| q.pass(now)),
                tab.permissions.first_mut().map(|q| q.pass(now)),
                tab.app_link.as_mut().map(|q| q.pass(now)),
            ];
            for passed in questions.into_iter().flatten() {
                match passed {
                    Ok(ready) => news.changed |= ready,
                    Err(wait) => news.wake_in(wait),
                }
            }
            if let (Some(cursor), Some(scrolled)) = (tab.next_cursor, tab.scrolled)
                && news.past(now, scrolled, SCROLLS)
            {
                (tab.cursor, tab.next_cursor, tab.scrolled) = (cursor, None, None);
                news.changed = true;
            }
        }
    }

    /// Starts the engine again without the graphics card. Once: if that doesn't help, nothing does.
    fn draw_another_way(&mut self, failure: &Failure) {
        if self.plain {
            return self.fail(Why::Drawing.into());
        }
        self.plain = true;
        self.begin_again(failure);
    }

    fn take_in(&mut self, message: ToMolly, bytes: Vec<u8>, news: &mut News) {
        let Some(number) = tab_of(&message) else { return self.take_in_general(message, bytes, news) };
        let Some(at) = self.tabs.iter().position(|tab| tab.number == number) else { return };
        let tab = &mut self.tabs[at];
        let id_of = tab.id;
        news.changed = true;
        match message {
            ToMolly::At { at, .. } => {
                let moved = at.url != tab.told_url;
                if moved || at.loading && !tab.loading {
                    tab.refused = false;
                }
                // Chromium tries again by itself, which is no reason to say that all is well.
                if moved {
                    tab.broke = None;
                }
                // Until the page has changed it's still the one before, while the person has asked
                // for another already.
                let there = moved || !at.loading && tab.broke.is_none();
                let new = there && tab.url != at.url;
                if new {
                    tab.url.clone_from(&at.url);
                }
                if moved {
                    tab.app_link = None;
                }
                if moved {
                    tab.close_list();
                }
                (tab.told_url, tab.title, tab.loading, tab.back, tab.forward) =
                    (at.url, at.title, at.loading, at.back, at.forward);
                if new {
                    self.match_zoom(id_of);
                }
            }
            ToMolly::LoadFailed { url, why, .. } => {
                if !url.is_empty() {
                    tab.url = url;
                }
                (tab.broke, tab.app_link) = (Some(Broke::Load(why)), None);
            }
            ToMolly::Refused { .. } => tab.refused = true,
            ToMolly::Crashed { .. } => {
                tab.clear();
                (tab.loading, tab.broke) = (false, Some(Broke::Crashed));
            }
            ToMolly::List { at, .. } => match at.filter(|at| [at.x, at.y, at.w, at.h].iter().all(|n| n.is_finite())) {
                Some(at) => tab.list_at = Some(at),
                None => tab.close_list(),
            },
            ToMolly::Cursor { cursor, .. } => {
                news.changed = false;
                if tab.scrolled.is_some() {
                    tab.next_cursor = Some(cursor);
                } else {
                    news.changed = std::mem::replace(&mut tab.cursor, cursor) != cursor;
                }
            }
            ToMolly::Caret { at, .. } => {
                if [at.x, at.y, at.w, at.h].iter().all(|n| n.is_finite()) {
                    tab.caret = at;
                }
            }
            ToMolly::AsksDialog { id, mut dialog, .. } => {
                if let Some((end, _)) = dialog.text.char_indices().nth(DIALOG_WORDS) {
                    dialog.text.truncate(end);
                }
                tab.dialog = Some(Question::new(id, dialog));
                self.let_go(id_of);
            }
            ToMolly::AsksPermission { id, origin, permissions, .. } => {
                tab.permissions.push(Question::new(id, Permissions { origin, of: permissions }));
            }
            ToMolly::AsksSignIn { id, origin, realm, .. } => {
                tab.sign_in = Some(Question::new(id, Asks { origin, realm }));
                self.let_go(id_of);
            }
            ToMolly::Withdrawn { id, .. } => {
                tab.dialog.take_if(|q| q.id == id);
                tab.sign_in.take_if(|q| q.id == id);
                let first = tab.permissions.first().map(|q| q.id);
                tab.permissions.retain(|q| q.id != id);
                if first == Some(id)
                    && let Some(next) = tab.permissions.first_mut()
                {
                    next.shows(Instant::now());
                }
                self.saving.remove(&id);
            }
            ToMolly::Blocked { count, .. } => tab.blocked = (count > 0).then(|| Question::new(0, count)),
            ToMolly::Found { current, total, .. } => {
                if !tab.finds.is_empty() {
                    tab.found = Some((current, total));
                }
            }
            ToMolly::WantsPage { id, .. } => tab.wants = Some(id),
            ToMolly::OnlyDownloaded { .. } => news.events.push(Event::OnlyDownloaded(id_of)),
            ToMolly::AsksDownload { id, name, .. } => news.events.push(Event::Download { tab: id_of, id, name }),
            ToMolly::Downloaded { id, .. } => {
                self.saving.remove(&id);
            }
            ToMolly::AsksMenu { id, menu, .. } => news.events.push(Event::Menu { tab: id_of, id, menu }),
            ToMolly::OpensTab { url, behind, .. } => news.events.push(Event::Opens { from: id_of, url, behind }),
            ToMolly::AppLink { url, .. } => {
                if browser_shared::address::app_link(&url) {
                    tab.app_link = Some(Question::new(0, url));
                }
            }
            _ => news.changed = false,
        }
    }

    fn take_in_general(&mut self, message: ToMolly, bytes: Vec<u8>, news: &mut News) {
        match message {
            ToMolly::Hello { revision: ENGINE_REVISION } => (self.state, self.again) = (State::Running, false),
            // It belongs to another Molly, and nothing it says can be trusted to mean the same.
            ToMolly::Hello { .. } => {
                if let Some(engine) = self.engine.take() {
                    engine.end(false);
                }
                self.fail(Why::Damaged.into());
            }
            ToMolly::Ran { id, answer } => self.answered(
                id,
                answer.and_then(|said| serde_json::from_str(&said).map(Answer::Said).map_err(|e| e.to_string())),
            ),
            ToMolly::Pictured { id, error } => self.answered(id, error.map_or(Ok(Answer::Picture(bytes)), Err)),
            ToMolly::CopiedText => news.events.extend(String::from_utf8(bytes).ok().map(Event::CopyText)),
            ToMolly::CopiedPicture => news.events.push(Event::CopyPicture(bytes)),
            _ => {}
        }
    }

    fn answered(&mut self, id: Id, answer: Result<Answer, String>) {
        if let Some(waiting) = self.answers.get_mut(&id) {
            waiting.get_or_insert(answer);
        }
    }
}

/// The tab a message is about, by the engine's number.
fn tab_of(message: &ToMolly) -> Option<u64> {
    use ToMolly::*;
    match message {
        At { tab, .. }
        | LoadFailed { tab, .. }
        | Refused { tab }
        | Crashed { tab }
        | List { tab, .. }
        | Cursor { tab, .. }
        | Caret { tab, .. }
        | AsksDialog { tab, .. }
        | AsksPermission { tab, .. }
        | AsksSignIn { tab, .. }
        | Withdrawn { tab, .. }
        | AsksDownload { tab, .. }
        | Downloaded { tab, .. }
        | OnlyDownloaded { tab }
        | AsksMenu { tab, .. }
        | OpensTab { from: tab, .. }
        | Blocked { tab, .. }
        | AppLink { tab, .. }
        | Found { tab, .. }
        | WantsPage { tab, .. }
        | Frame { tab, .. } => Some(*tab),
        Hello { .. } | CopiedText | CopiedPicture | Ran { .. } | Pictured { .. } | Pong => None,
    }
}
