//! Tells you about a chat you aren't looking at. While Molly is in front its row in
//! the sidebar says so, and a notice does when that row is out of sight; while
//! you use another app it's a system notification, and a click on it opens the chat. The app's
//! icon counts the chats waiting for an answer. ⌘J goes to the next chat that needs you.

use std::cell::RefCell;
use std::collections::{BTreeMap, BTreeSet};

use rune::{Taskbar, WindowHandle};
use rune_notify::Notification;

use crate::activity::{Attention, preview};
use crate::state::Molly;

/// What a notification carries to say which chat it's about.
const CHAT: &str = "chat";
/// The main window, among the ones in front.
const MAIN: &str = "main";
pub(crate) const NEEDS: &str = "needs your answer";

thread_local! {
    /// The main window and the count its icon shows. Only the main thread makes it or asks for it.
    static WINDOW: RefCell<Option<(WindowHandle, usize)>> = const { RefCell::new(None) };
}

/// The main window was made, or made again after it was closed: without a count.
pub fn attach(window: &WindowHandle) {
    WINDOW.with(|main| *main.borrow_mut() = Some((window.clone(), 0)));
}

/// The app's icon counts the chats waiting for an answer.
fn count_on_icon(count: usize) {
    WINDOW.with(|main| {
        let mut main = main.borrow_mut();
        let Some((window, shown)) = main.as_mut().filter(|(_, shown)| *shown != count) else { return };
        let words =
            if count == 1 { "1 chat needs your answer".into() } else { format!("{count} chats need your answer") };
        window.set_taskbar(Taskbar::new().badge(count as u32, words));
        *shown = count;
    });
}

pub struct Alerts {
    /// Molly's windows that have the keyboard. None while you use another app.
    in_front: BTreeSet<String>,
    /// Chats waiting for an answer, as last seen. `None` until the first look: what already
    /// waited when Molly opened is no news.
    asking: Option<BTreeSet<usize>>,
    /// Notifications the system still shows, and whether each is a question.
    posted: BTreeMap<usize, bool>,
    /// News for the system. It waits for the end of the poll, when the chat it's about has settled
    /// and its last words are the reply.
    news: Vec<(usize, &'static str)>,
    /// The toast's words while it's about chats waiting for an answer.
    question: Option<String>,
    /// Whether the sidebar showed at the last look.
    sidebar: bool,
    /// Chats whose line on the chat box you closed. They say it again once the sidebar closes.
    hushed: BTreeSet<usize>,
    /// Chats the line on the chat box was about at the last look.
    waiting: Vec<usize>,
    /// What would have been posted. No test talks to the system.
    #[cfg(test)]
    pub sent: Vec<Notification>,
}

impl Default for Alerts {
    fn default() -> Self {
        Alerts {
            in_front: BTreeSet::from([MAIN.to_owned()]),
            asking: None,
            posted: BTreeMap::new(),
            news: Vec::new(),
            question: None,
            sidebar: false,
            hushed: BTreeSet::new(),
            waiting: Vec::new(),
            #[cfg(test)]
            sent: Vec::new(),
        }
    }
}

fn name(chat: usize) -> String {
    format!("chat-{chat}")
}

/// Names Molly to the system and listens for clicks. Called once its jobs can reach the window.
pub fn start(s: &Molly) {
    let id = crate::store::APP_ID;
    let identity = rune_notify::Identity::new(id, "Molly");
    // Elsewhere the picture comes from a file, which is there however Molly was installed.
    #[cfg(not(target_os = "macos"))]
    let identity = match icon_file() {
        Some(icon) => identity.icon(icon),
        None => identity,
    };
    if let Err(why) = rune_notify::register(&identity) {
        eprintln!("molly: notifications: {why}");
    }
    rune_notify::prepare();
    let (tx, waker) = s.jobs.sender();
    // The sender is one thread's at a time, and a click can come from any.
    let tx = std::sync::Mutex::new(tx);
    rune_notify::on_click(move |click| {
        let Some(chat) = click.get(CHAT).and_then(|id| id.parse().ok()) else { return };
        let token = click.activation_token().unwrap_or_default().to_owned();
        let tx = tx.lock().unwrap_or_else(|e| e.into_inner());
        crate::jobs::deliver(&tx, &waker, Box::new(move |s: &mut Molly| s.open_from_notification(chat, token)));
    });
}

#[cfg(not(target_os = "macos"))]
fn icon_file() -> Option<std::path::PathBuf> {
    let file = rune::dirs::AppDirs::new(crate::store::APP_ID)?.data().join("notification-icon.png");
    let icon = include_bytes!("../packaging/Molly-256.png");
    if std::fs::metadata(&file).map_or(true, |m| m.len() != icon.len() as u64) {
        std::fs::create_dir_all(file.parent()?).ok()?;
        std::fs::write(&file, icon).ok()?;
    }
    Some(file)
}

impl Molly {
    /// One of Molly's windows got the keyboard, or lost it.
    pub fn window_focused(&mut self, key: Option<&str>, focused: bool) {
        let key = key.unwrap_or(MAIN);
        if focused {
            self.alerts.in_front.insert(key.to_owned());
        } else {
            self.alerts.in_front.remove(key);
        }
    }

    /// Whether Molly's main window has the keyboard.
    pub(crate) fn molly_in_front(&self) -> bool {
        self.alerts.in_front.contains(MAIN)
    }

    /// Whether you're looking at the chat, in the main window or one of its own.
    fn chat_seen(&self, id: usize) -> bool {
        let own = |key: &String| self.detached.get(key) == Some(&id);
        (self.alerts.in_front.contains(MAIN) && self.chat_on_screen(id)) || self.alerts.in_front.iter().any(own)
    }

    /// Whether what you're looking at says the chat waits for your answer: the chat, or the pull
    /// request it's fixing.
    fn question_on_screen(&self, id: usize) -> bool {
        let pr = || match self.pr_shown() {
            Some(Ok(d)) if self.route == crate::state::Route::PullRequests => {
                crate::pr_fix::PrFix::first(d).is_some() && self.chat_fixing(d).is_some_and(|t| t.id == id)
            }
            _ => false,
        };
        self.chat_on_screen(id) || pr()
    }

    /// Chats waiting for an answer, in the order they began to wait.
    fn asking(&self) -> Vec<usize> {
        self.needing(Attention::Input)
    }

    fn needing(&self, what: Attention) -> Vec<usize> {
        let mut chats: Vec<_> =
            self.threads.iter().filter(|t| t.attention() == Some(what)).map(|t| (t.updated_at, t.id)).collect();
        chats.sort_unstable();
        chats.into_iter().map(|(_, id)| id).collect()
    }

    /// Each poll: says which chats began to wait for an answer, takes back what is answered or
    /// seen, and keeps the icon's count.
    pub fn tick_alerts(&mut self) -> bool {
        let asking = self.asking();
        let before = self.alerts.asking.replace(asking.iter().copied().collect());
        let new =
            before.map_or(Vec::new(), |before| asking.iter().copied().filter(|id| !before.contains(id)).collect());
        for (id, what) in std::mem::take(&mut self.alerts.news) {
            self.post(id, what, false);
            self.read_out(id);
        }
        for &id in &new {
            self.read_out(id);
            // What stopped it may have said so in better words, such as that it needs a sign-in.
            let told = self.alerts.posted.contains_key(&id);
            if !told {
                self.post(id, NEEDS, true);
            }
            self.alerts.posted.entry(id).and_modify(|question| *question = true);
            if !self.question_on_screen(id) && !self.toast.as_ref().is_some_and(|t| t.open_chat == Some(id)) {
                self.chat_toast(id, NEEDS);
            }
            if let Some(toast) = self.toast.as_ref().filter(|t| t.open_chat == Some(id)) {
                self.alerts.question = Some(toast.message.clone());
            }
        }
        // Closing the sidebar takes the rows away, so the chat box says what they said.
        let showing = self.sidebar_visible();
        let closed = std::mem::replace(&mut self.alerts.sidebar, showing) && !showing;
        if closed
            && self.toast.is_none()
            && let Some(&id) = asking.iter().find(|id| !self.chat_on_screen(**id))
        {
            self.chat_toast(id, NEEDS);
            self.alerts.question = self.toast.as_ref().map(|t| t.message.clone());
        }
        if closed {
            self.alerts.hushed.clear();
        }
        self.alerts.hushed.retain(|id| asking.contains(id));
        let toast = self.keep_question(&asking);
        let waiting = self.waiting_elsewhere();
        let line = waiting != self.alerts.waiting;
        self.alerts.waiting = waiting;
        self.take_back_seen();
        count_on_icon(asking.len());
        !new.is_empty() || toast || closed || line
    }

    /// Several chats waiting share one toast, so none hides another. It goes once they're answered.
    fn keep_question(&mut self, asking: &[usize]) -> bool {
        if !self.toast_asks() {
            self.alerts.question = None;
            return false;
        }
        let elsewhere: Vec<usize> = asking.iter().copied().filter(|id| self.out_of_sight(*id)).collect();
        let Some(&first) = elsewhere.first() else {
            (self.toast, self.alerts.question) = (None, None);
            return true;
        };
        let message = self.asks_for_you(&elsewhere);
        if message == self.alerts.question {
            return false;
        }
        if let (Some(message), Some(toast)) = (message, &mut self.toast) {
            (toast.message, toast.open_chat) = (message.clone(), Some(first));
            self.alerts.question = Some(message);
        }
        true
    }

    /// Neither the chat nor its row in the sidebar can be read right now.
    fn out_of_sight(&self, id: usize) -> bool {
        !self.question_on_screen(id) && !self.asked_on_screen(id) && !crate::sidebar::in_sight(self, id)
    }

    /// Chats waiting for an answer that nothing on the page says, for the line on the chat box. It
    /// stands beside any other notice, so neither hides the other.
    pub(crate) fn waiting_elsewhere(&self) -> Vec<usize> {
        if !self.settings.activity_toasts {
            return Vec::new();
        }
        self.asking().into_iter().filter(|id| self.out_of_sight(*id) && !self.alerts.hushed.contains(id)).collect()
    }

    pub(crate) fn asks_for_you(&self, chats: &[usize]) -> Option<String> {
        match chats {
            [] => None,
            [one] => self.chat_news(*one, NEEDS),
            _ => Some(format!("{} chats need your answer", chats.len())),
        }
    }

    /// Whether the toast is about chats waiting for an answer.
    pub(crate) fn toast_asks(&self) -> bool {
        self.alerts.question.is_some() && self.toast.as_ref().map(|t| &t.message) == self.alerts.question.as_ref()
    }

    /// You closed the line that says chats wait.
    pub(crate) fn hush_waiting(&mut self) {
        if self.toast_asks() {
            self.toast = None;
        }
        self.alerts.hushed.extend(self.asking());
    }

    /// News of a chat, wherever you are: `'Title' {what}`, unless you're looking at it.
    pub fn notify_chat(&mut self, id: usize, what: &'static str) {
        self.alerts.news.push((id, what));
        // A question outlasts news.
        if !self.pr_holds_news(id, what) && (self.alerts.question.is_none() || self.toast.is_none()) {
            self.chat_toast(id, what);
        }
    }

    /// Reads out what came of the chat you're looking at: the question it waits on, how its answer
    /// begins, or what went wrong. It shows on the page, away from the keyboard, so a screen reader
    /// has no other way to know.
    fn read_out(&mut self, id: usize) {
        if !self.chat_seen(id) {
            return;
        }
        let Some(t) = self.threads.iter().find(|t| t.id == id) else { return };
        let words = match t.items.last() {
            Some(crate::thread::Item::Assistant { text }) if t.attention() != Some(Attention::Input) => {
                crate::activity::plain(text)
            }
            _ => t.activity_detail(self.settings.use_24h_time),
        };
        if !words.is_empty() {
            self.say(words);
        }
    }

    /// Tells the system about a chat while you use another app.
    fn post(&mut self, id: usize, what: &str, question: bool) {
        if !self.alerts.in_front.is_empty() || !self.settings.activity_toasts {
            return;
        }
        let Some(t) = self.threads.iter().find(|t| t.id == id) else { return };
        // The first words of the reply, the question or what went wrong. Nothing can be blurred
        // there, so streamer mode leaves an address out.
        let mut detail = t.activity_detail(self.settings.use_24h_time);
        if detail.is_empty() {
            detail = capitalised(what);
        }
        let shown = |words: &str| {
            if self.settings.streamer_mode { crate::streamer::masked(words).into_owned() } else { words.to_owned() }
        };
        let note =
            Notification::new(name(id), shown(&preview(&t.title))).body(shown(&detail)).info(CHAT, id.to_string());
        self.alerts.posted.insert(id, question);
        #[cfg(test)]
        self.alerts.sent.push(note);
        #[cfg(not(test))]
        if !rune::is_headless() {
            rune_notify::post(&note);
        }
    }

    fn take_back_seen(&mut self) {
        if self.alerts.posted.is_empty() {
            return;
        }
        let over: Vec<usize> = self
            .alerts
            .posted
            .iter()
            .filter(|(id, question)| {
                let answered = **question && !self.alerts.asking.as_ref().is_some_and(|a| a.contains(id));
                answered || self.chat_seen(**id) || !self.threads.iter().any(|t| t.id == **id && !t.archived)
            })
            .map(|(id, _)| *id)
            .collect();
        for id in over {
            self.alerts.posted.remove(&id);
            if !cfg!(test) && !rune::is_headless() {
                rune_notify::remove(&[&name(id)]);
            }
        }
    }

    fn open_from_notification(&mut self, id: usize, token: String) {
        WINDOW.with(|main| {
            if let Some((window, _)) = &*main.borrow() {
                window.activate(token)
            }
        });
        rune_notify::bring_to_front();
        if self.onboarding.is_open() {
            self.close_onboarding();
        }
        self.open_chat(id);
    }

    /// Another chat that needs you: one waiting for an answer, or else one that finished and
    /// hasn't been read. From one of them it's the next, so pressing again goes through them all.
    pub fn next_needing(&self) -> Option<usize> {
        let mut chats = self.asking();
        chats.extend(self.needing(Attention::Unread));
        let here = self.active_thread.filter(|_| self.route == crate::state::Route::Chat);
        let at = chats.iter().position(|id| Some(*id) == here).map_or(0, |at| at + 1);
        chats.iter().cycle().skip(at).take(chats.len()).copied().find(|id| Some(*id) != here)
    }

    pub fn open_next_needing(&mut self) {
        match self.next_needing() {
            Some(id) => self.open_chat(id),
            None => self.notify("No other chat needs you"),
        }
    }
}

pub(crate) fn capitalised(words: &str) -> String {
    let mut chars = words.chars();
    chars.next().map_or(String::new(), |first| first.to_uppercase().chain(chars).collect())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::state::{Route, SettingsSection};
    use crate::thread::{ApprovalState, Item, Thread, ThreadStatus};

    /// Chats 1 to `n`, all working, with the first one open.
    fn working(n: usize) -> Molly {
        let mut s = crate::tests::hermetic();
        for id in 1..=n {
            let mut t = Thread::new(id, format!("Chat {id}"), None);
            t.status = ThreadStatus::Working;
            t.updated_at = id as u64;
            s.threads.push(t);
        }
        s.active_thread = Some(1);
        s.tick_alerts();
        s
    }

    fn chat(s: &mut Molly, id: usize) -> &mut Thread {
        s.threads.iter_mut().find(|t| t.id == id).unwrap()
    }

    fn ask(s: &mut Molly, id: usize) {
        let t = chat(s, id);
        t.status = ThreadStatus::Waiting;
        t.items.push(Item::Approval {
            request_id: id.to_string(),
            tool: "Bash".into(),
            summary: "cargo check".into(),
            detail: String::new(),
            state: ApprovalState::Pending,
            options: Vec::new(),
            diffs: Vec::new(),
            choice: None,
        });
        s.tick_alerts();
    }

    fn answer(s: &mut Molly, id: usize) {
        let t = chat(s, id);
        t.status = ThreadStatus::Working;
        t.items.clear();
        s.tick_alerts();
    }

    fn finish(s: &mut Molly, id: usize, reply: &str) {
        let t = chat(s, id);
        (t.status, t.unread) = (ThreadStatus::Idle, true);
        t.items.push(Item::Assistant { text: reply.into() });
        s.notify_chat(id, "is ready");
        s.tick_alerts();
    }

    fn toast(s: &Molly) -> Option<(&str, usize)> {
        s.toast.as_ref().map(|t| (t.message.as_str(), t.open_chat.unwrap()))
    }

    #[test]
    fn an_agents_question_is_told_on_the_box_of_the_chat_that_started_it() {
        let mut s = working(3);
        chat(&mut s, 2).delegated_from = Some(1);
        ask(&mut s, 2);
        assert_eq!(toast(&s), None, "the box asks it");
        s.open_chat(3);
        ask(&mut s, 1);
        assert_eq!(toast(&s), Some(("2 chats need your answer", 1)));
        s.open_chat(1);
        s.tick_alerts();
        assert_eq!(toast(&s), None, "both are on the box now");
    }

    #[test]
    fn a_question_in_another_chat_is_told_once_and_goes_when_answered() {
        let mut s = working(3);
        ask(&mut s, 1);
        assert_eq!(toast(&s), None, "you're looking at it");
        ask(&mut s, 2);
        assert_eq!(toast(&s), Some(("“Chat 2” needs your answer", 2)));
        assert!(s.alerts.sent.is_empty(), "Molly is in front");
        s.toast = None;
        s.tick_alerts();
        assert_eq!(toast(&s), None, "dismissed, it stays away");
        ask(&mut s, 3);
        answer(&mut s, 2);
        assert_eq!(toast(&s), Some(("“Chat 3” needs your answer", 3)));
        answer(&mut s, 3);
        assert_eq!(toast(&s), None);
    }

    #[test]
    fn a_pull_request_that_says_its_agent_asks_needs_no_toast() {
        let mut s = working(3);
        crate::pr_detail::trouble_scene(&mut s, crate::pr_fix::PrFix::Checks);
        let project = s.active_project;
        let fixing = s.threads.iter_mut().find(|t| t.id == 2).unwrap();
        (fixing.project, fixing.worktree_branch) = (project, Some("retry-fetch".into()));
        ask(&mut s, 2);
        assert_eq!(toast(&s), None, "its card says so");
        ask(&mut s, 3);
        assert_eq!(toast(&s), Some(("“Chat 3” needs your answer", 3)), "another chat's question is news here");
    }

    #[test]
    fn several_questions_share_a_toast_and_news_does_not_hide_them() {
        let mut s = working(4);
        ask(&mut s, 2);
        ask(&mut s, 3);
        assert_eq!(toast(&s), Some(("2 chats need your answer", 2)), "it opens the one that waited longest");
        finish(&mut s, 4, "Done.");
        assert_eq!(toast(&s), Some(("2 chats need your answer", 2)));
        answer(&mut s, 2);
        assert_eq!(toast(&s), Some(("“Chat 3” needs your answer", 3)));
    }

    #[test]
    fn in_another_app_the_system_says_it_even_for_the_open_chat() {
        let mut s = working(3);
        s.window_focused(None, false);
        ask(&mut s, 1);
        finish(&mut s, 2, "The redirect **keeps** the `query` now.");
        let sent: Vec<_> = std::mem::take(&mut s.alerts.sent);
        assert_eq!(
            sent,
            [
                Notification::new("chat-1", "Chat 1").body(chat(&mut s, 1).activity_detail(false)).info(CHAT, "1"),
                Notification::new("chat-2", "Chat 2").body("The redirect keeps the query now.").info(CHAT, "2"),
            ]
        );
        assert_eq!(s.alerts.posted.len(), 2);
        // Coming back shows chat 1, so only the other's notification stays.
        s.window_focused(None, true);
        s.tick_alerts();
        assert_eq!(s.alerts.posted.keys().copied().collect::<Vec<_>>(), [2]);
        s.open_from_notification(2, String::new());
        s.tick_alerts();
        assert_eq!((s.active_thread, s.alerts.posted.len()), (Some(2), 0));
        // The setting turns both off.
        s.toast = None;
        s.window_focused(None, false);
        s.settings.activity_toasts = false;
        ask(&mut s, 3);
        assert!(s.alerts.sent.is_empty() && s.toast.is_none());
    }

    #[test]
    fn a_chat_in_a_window_of_its_own_counts_as_seen_there() {
        let mut s = working(2);
        s.detached.insert("chat-2".into(), 2);
        s.window_focused(None, false);
        s.window_focused(Some("chat-2"), true);
        assert!(s.chat_seen(2) && !s.chat_seen(1));
        ask(&mut s, 2);
        assert!(s.alerts.sent.is_empty(), "one of Molly's windows is in front");
    }

    #[test]
    fn an_address_stays_out_of_a_notification_in_streamer_mode() {
        let mut s = working(1);
        s.settings.streamer_mode = true;
        s.window_focused(None, false);
        finish(&mut s, 1, "Sent it to ada@example.com.");
        assert!(!format!("{:?}", s.alerts.sent).contains("ada@"), "{:?}", s.alerts.sent);
    }

    #[test]
    fn what_waited_before_molly_opened_is_no_news() {
        let mut s = working(1);
        s.alerts = Alerts::default();
        s.route = Route::Settings(SettingsSection::General);
        ask(&mut s, 1);
        assert!(s.toast.is_none());
    }

    #[test]
    fn next_goes_through_questions_first_then_what_is_unread() {
        let mut s = working(5);
        finish(&mut s, 2, "Done.");
        ask(&mut s, 4);
        ask(&mut s, 3);
        let mut seen = Vec::new();
        for _ in 0..4 {
            s.open_next_needing();
            seen.push(s.active_thread.unwrap());
        }
        assert_eq!(seen, [3, 4, 2, 3], "read once opened, and a question stays until it's answered");
        answer(&mut s, 4);
        answer(&mut s, 3);
        s.toast = None;
        s.open_next_needing();
        assert_eq!((s.active_thread, s.toast.as_ref().unwrap().message.as_str()), (Some(3), "No other chat needs you"));
    }

    #[test]
    fn a_screen_reader_hears_the_question_and_the_answer_of_the_chat_in_view() {
        let mut s = working(2);
        ask(&mut s, 1);
        assert_eq!(s.said.take(), Some(chat(&mut s, 1).activity_detail(false)));
        s.tick_alerts();
        assert_eq!(s.said, None, "once");
        answer(&mut s, 1);
        finish(&mut s, 1, "Your page is **ready**.\n\n- `tea.html`");
        assert_eq!(s.said.take().as_deref(), Some("Your page is ready. tea.html"));
        // Another chat's news has its own line on the page.
        ask(&mut s, 2);
        assert_eq!(s.said, None);
        s.window_focused(None, false);
        finish(&mut s, 1, "Done.");
        assert_eq!(s.said, None, "nobody is listening");
    }
}
