//! Usage limits. When an agent stops a turn because the user's plan hit its limit, the chat
//! says so and, when the agent said when the limit resets, offers Resume at reset. With the
//! setting on, every such chat waits by itself, and one with no reset time tries every hour. A
//! waiting chat goes on once the reset has passed (checked from the scheduler's tick), or at the
//! next launch when Molly was closed then: it sends `FOLLOW_UP`, or the message itself when the
//! agent never got to it. Anything else that starts a turn cancels the wait.
//! The drivers read each protocol's own limit fields; this module holds what they share.

use serde::{Deserialize, Serialize};

use crate::clock::{self, Civil, Local, Zone};
use crate::state::{Molly, Permission};
use crate::thread::{Item, NoticeAction, Thread};
use crate::workflow::Phase;

/// What Molly sends when a waiting chat resumes.
pub const FOLLOW_UP: &str = "Continue where you left off.";
/// Resume this long after the reported reset, so the provider's clock has passed it too.
const MARGIN: i64 = 30;
const HOUR: i64 = 3600;
const DAY: i64 = 24 * HOUR;
/// Resumes in a row that got nowhere before Molly leaves the chat to its user.
const MAX_TRIES: u8 = 24;
/// Longer than this between two looks at the clock, and the computer slept.
const AWAY: i64 = 150;
const SETTLE: i64 = 20;
/// A reset missed by more than a long weekend: the work may be stale, so the chat only offers.
const TOO_LATE: i64 = 4 * DAY;

fn resume_deadline(at: i64) -> i64 {
    at.saturating_add(MARGIN)
}

/// Whether an agent's error says a usage limit stopped it (Claude Code's, Codex's, Copilot's
/// and Google's quota wording). A passing rate-limit retry doesn't say this.
pub fn says_limit(text: &str) -> bool {
    const PHRASES: [&str; 10] = [
        "usage limit",
        "you've hit your",
        "you've reached your",
        "out of usage",
        "out of extra usage",
        "quota exceeded",
        "exceeded your current quota",
        "exhausted your capacity",
        "quota will reset",
        "exceeded your premium request allowance",
    ];
    let t = text.to_lowercase().replace('\u{2019}', "'");
    PHRASES.iter().any(|p| t.contains(p))
}

/// A limited chat's news, told off screen. It asks for nothing, so its toast leaves by itself.
pub const WILL_RESUME: &str = "will resume when its usage limit resets";
const RESUMED: &str = "resumed";

pub fn is_news(toast: &str) -> bool {
    toast.ends_with(WILL_RESUME) || toast.ends_with(RESUMED)
}

/// Whether a chat's item is a usage limit's notice. The chat box says it (`chat::limit_line`), so
/// the conversation leaves it out.
pub fn is_notice(item: &Item) -> bool {
    matches!(item, Item::Notice { text, action, .. }
        if says_limit(text) || matches!(action, Some(NoticeAction::ResumeAtReset { .. } | NoticeAction::CancelResume { .. })))
}

/// The limit a chat stopped at, while nothing but notices has followed it.
pub fn standing(t: &Thread) -> Option<usize> {
    let since =
        t.items.iter().rposition(|i| !matches!(i, Item::Notice { .. } | Item::Switch { .. })).map_or(0, |i| i + 1);
    t.items[since..].iter().rposition(is_notice).map(|i| since + i)
}

/// A reset time as Unix seconds (some reports use milliseconds).
pub fn epoch_secs(n: u64) -> u64 {
    if n > 100_000_000_000 { n / 1000 } else { n }
}

fn clock(c: Civil, use_24h: bool) -> String {
    if use_24h {
        return format!("{}:{:02}", c.hour, c.minute);
    }
    let h = match c.hour % 12 {
        0 => 12,
        h => h,
    };
    format!("{h}:{:02} {}", c.minute, if c.hour < 12 { "AM" } else { "PM" })
}

/// "at 3:40 PM", "tomorrow at 9:00 AM", "Friday at 3:40 PM", or "on Dec 20 at 3:40 PM".
pub(crate) fn when(at: i64, now: i64, use_24h: bool, zone: &impl Zone) -> String {
    const DAYS: [&str; 7] = ["Sunday", "Monday", "Tuesday", "Wednesday", "Thursday", "Friday", "Saturday"];
    const MONTHS: [&str; 12] = ["Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec"];
    let c = zone.civil(at);
    let midnight = |c: Civil| zone.time(Civil { hour: 0, minute: 0, second: 0, ..c });
    let days = ((midnight(c) - midnight(zone.civil(now))) as f64 / DAY as f64).round() as i64;
    let clock = clock(c, use_24h);
    match days {
        ..=0 => format!("at {clock}"),
        1 => format!("tomorrow at {clock}"),
        2..=6 => format!("{} at {clock}", DAYS[c.weekday as usize % 7]),
        _ => format!("on {} {} at {clock}", MONTHS[(c.month as usize + 11) % 12], c.day),
    }
}

/// The notice for a limit: "Usage limit reached. Resets at 3:40 PM."
pub fn limit_text(at: Option<i64>, now: i64, use_24h: bool, zone: &impl Zone) -> String {
    match at {
        Some(at) if at <= now => "Usage limit reached. It has reset since.".to_owned(),
        Some(at) => format!("Usage limit reached. Resets {}.", when(at, now, use_24h, zone)),
        None => "Usage limit reached.".to_owned(),
    }
}

/// A limit's notice without its first words, where a clock beside it says the rest.
pub fn in_short(text: &str) -> &str {
    text.strip_prefix("Usage limit reached. ").unwrap_or(text)
}

/// Only when a limit resets, for the narrowest room: "10:00 AM", "Tomorrow 10:00 AM", "Wed 10:00 AM".
pub fn only_time(short: &str) -> Option<String> {
    let when = short.strip_prefix("Resets ")?.trim_end_matches('.');
    let when = when.strip_prefix("at ").or_else(|| when.strip_prefix("on ")).unwrap_or(when).replace(" at ", " ");
    let when = match when.split_once("day ") {
        Some((day, time)) if day.is_ascii() && day.len() > 2 => format!("{} {time}", &day[..3]),
        _ => when,
    };
    let first = when.chars().next()?;
    Some(first.to_uppercase().chain(when.chars().skip(1)).collect())
}

/// When a waiting chat goes on: "Resumes at 3:40 PM". A try at a time Molly picked doesn't pass
/// for the reset.
pub fn waiting_text(at: i64, guess: bool, now: i64, use_24h: bool, zone: &impl Zone) -> String {
    format!("{} {}", if guess { "Tries again" } else { "Resumes" }, when(at, now, use_24h, zone))
}

/// How a chat came to wait for a reset, and what goes on after it. Saved, so a wait outlives a quit.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Wait {
    /// The setting started it, not the chat's own Resume at reset.
    pub auto: bool,
    /// The agent didn't say when the limit resets: `resume_at` is only the next try.
    pub guess: bool,
    /// Resumes since an agent last did any work here.
    pub tries: u8,
    /// A workflow's step was cut short: that step goes on, or runs again if it hadn't begun.
    pub step: bool,
    /// What the stopped turn was allowed to do. A resume, sent with nobody watching, gets no more.
    pub access: Option<(Permission, bool)>,
    /// What ran into the limit, as `runs` says it.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub ran: Option<Runs>,
    /// The queue was moving when the limit hit. A relaunch pauses it, as it does every queue.
    #[serde(skip)]
    pub queue: Option<(Permission, bool)>,
}

/// An agent, the account it runs as, and its model where that's known.
type Runs = (String, String, Option<String>);

fn runs(t: &Thread) -> Runs {
    (t.provider.clone(), t.account.clone().unwrap_or_default(), crate::agent::running_model(t))
}

/// Whether another model, agent or account has been chosen since the chat ran into its limit, so
/// it needn't wait for that one.
pub fn elsewhere(t: &Thread) -> bool {
    let Some((agent, account, model)) = &t.limit_wait.ran else { return false };
    let now = runs(t);
    (agent, account) != (&now.0, &now.1)
        || match (model, &now.2) {
            (Some(ran), Some(now)) => ran != now,
            // The agent can say late what it ran. A model chosen here is the chat's own.
            (None, Some(_)) => t.model.is_some(),
            _ => false,
        }
}

impl Wait {
    pub fn is_default(&self) -> bool {
        *self == Wait::default()
    }
}

/// The least time from now to try number `tries`, for a limit that is still there after the
/// reset its agent gave.
fn pause_before(tries: u8) -> i64 {
    match tries {
        0 => 0,
        1 => 5 * 60,
        2 => 15 * 60,
        _ => HOUR,
    }
}

/// How long an agent's own words say to wait: "Your quota will reset after 12h5m3s", "Try again
/// in 5 days 23 hours 16 minutes".
pub(crate) fn wait_in(text: &str) -> Option<i64> {
    let t = text.to_lowercase();
    let from = ["reset after", "reset in", "resets after", "resets in", "try again in", "try again after"]
        .iter()
        .find_map(|p| {
            // "Reset information" isn't "reset in".
            let whole = |end: &usize| !t[*end..].starts_with(char::is_alphabetic);
            t.match_indices(p).map(|(i, _)| i + p.len()).find(whole)
        })?;
    let mut rest = t[from..].trim_start_matches([':', ' ', '~']);
    rest = rest.strip_prefix("about ").unwrap_or(rest);
    let mut total = 0i64;
    let mut found = false;
    loop {
        let digits = rest.len() - rest.trim_start_matches(|c: char| c.is_ascii_digit()).len();
        let Ok(n) = rest[..digits].parse::<i64>() else { break };
        let after = rest[digits..].trim_start();
        let word = after.len() - after.trim_start_matches(|c: char| c.is_ascii_alphabetic()).len();
        let unit = match &after[..word] {
            "d" | "day" | "days" => DAY,
            "h" | "hr" | "hrs" | "hour" | "hours" => HOUR,
            "m" | "min" | "mins" | "minute" | "minutes" => 60,
            "s" | "sec" | "secs" | "second" | "seconds" => 1,
            _ => break,
        };
        total = total.saturating_add(n.saturating_mul(unit));
        found = true;
        rest = after[word..].trim_start_matches([' ', ',']);
        rest = rest.strip_prefix("and ").unwrap_or(rest);
    }
    found.then_some(total)
}

/// Whether the turn that ends only compacts the conversation, which nobody wrote a message for.
/// With a message on its way too, the work it asked for comes first.
pub(crate) fn compacting(t: &Thread) -> bool {
    !t.queued.is_empty() && t.queued.iter().all(|p| p.text == "/compact" && p.checkpoint_message.is_none())
}

/// Whether an agent did anything since the chat's last message.
fn answered(t: &Thread) -> bool {
    t.items
        .iter()
        .rev()
        .take_while(|i| !matches!(i, Item::User { .. }))
        .any(|i| !matches!(i, Item::Notice { .. } | Item::Switch { .. }))
}

/// Folds an agent's limit into its chat: the reset it gave (`resets_at`), or else what it
/// `said`. With `auto` the chat waits for it; without, Resume at reset offers to, for a reset
/// still ahead. With none to wait for, the message can go again.
pub fn on_limit(
    t: &mut Thread,
    resets_at: Option<u64>,
    said: Option<&str>,
    auto: bool,
    now: i64,
    use_24h: bool,
    zone: &impl Zone,
) {
    t.flush_streams();
    // An agent can still report its limit after Stop was pressed.
    let auto = auto && !t.stopping;
    let at = resets_at
        .and_then(|a| i64::try_from(epoch_secs(a)).ok())
        .or_else(|| said.and_then(wait_in).map(|wait| now.saturating_add(wait)))
        .filter(|&a| a > now);
    if compacting(t) {
        // No work was cut short, so nothing goes on or again. Only what was written meanwhile waits.
        let waits = t.queue_access.filter(|_| auto && !t.followups.is_empty());
        t.queue_later = waits.map(|access| (access, at.unwrap_or_else(|| now.saturating_add(HOUR)))).or(t.queue_later);
        if matches!(t.items.last(), Some(i @ Item::Notice { action: None, .. }) if is_notice(i)) {
            t.items.pop();
        }
        let text = said.filter(|_| at.is_none()).map_or_else(|| limit_text(at, now, use_24h, zone), str::to_owned);
        t.push(Item::Notice { text, error: t.queue_later.is_none(), action: None });
        return;
    }
    let idle = !answered(t);
    let tries = if idle { t.limit_wait.tries } else { 0 };
    let step = t.workflow.as_ref().is_some_and(|w| w.phase == Phase::Running);
    // The reset the agent named has passed, so the limit should go any minute.
    let overdue = tries > 0 && !t.limit_wait.guess;
    let was_auto = t.limit_wait.auto || t.stopping;
    t.resume_at = None;
    t.limit_wait =
        Wait { tries, step, access: t.turn_access, queue: t.queue_access, ran: Some(runs(t)), ..Wait::default() };
    let text = match (at, said) {
        (None, Some(said)) => said.to_owned(),
        _ => limit_text(at, now, use_24h, zone),
    };
    let action = Some(at.map_or(NoticeAction::SendAgain, |at| NoticeAction::ResumeAtReset { at }));
    let notice = Item::Notice { text, error: true, action };
    // A try that got nowhere: one notice says so, however many there were.
    let again = idle
        && tries > 0
        && matches!(t.items.last(), Some(Item::Notice { text, action: None, .. }) if says_limit(text));
    if again {
        t.items.pop();
    }
    t.push(notice);
    // A wait its person chose goes on, too, when the limit turns out to be still there.
    if (auto || tries > 0 && !was_auto) && tries < MAX_TRIES {
        let next = at
            .unwrap_or_else(|| now.saturating_add(if overdue { 0 } else { HOUR }))
            .max(now.saturating_add(pause_before(tries)));
        t.limit_wait.auto = auto;
        wait(t, t.items.len() - 1, next, at.is_none(), now, use_24h, zone);
    }
}

/// The chat waits for `at`, and the notice at `notice` says so.
fn wait(t: &mut Thread, notice: usize, at: i64, guess: bool, now: i64, use_24h: bool, zone: &impl Zone) {
    if let Some(Item::Notice { text, error, action }) = t.items.get_mut(notice) {
        *text = format!("Usage limit reached. {}.", waiting_text(at, guess, now, use_24h, zone));
        *error = false;
        *action = Some(NoticeAction::CancelResume { at });
    }
    t.resume_at = Some(at);
    t.limit_wait.guess = guess;
    t.touch();
}

/// Turns a waiting notice back into its limit notice, offering what it did before the wait when
/// `offer` and there is still something to wait for. With `offer` false, every limit action goes.
fn settle_notices(t: &mut Thread, offer: bool, now: i64, use_24h: bool, zone: &impl Zone) -> bool {
    let mut changed = false;
    let guess = t.limit_wait.guess;
    for item in &mut t.items {
        let Item::Notice { text, error, action } = item else {
            continue;
        };
        match *action {
            Some(NoticeAction::CancelResume { at }) => {
                *text = limit_text((!guess).then_some(at), now, use_24h, zone);
                *error = true;
                *action =
                    offer.then_some(if guess { NoticeAction::SendAgain } else { NoticeAction::ResumeAtReset { at } });
                changed = true;
            }
            Some(NoticeAction::ResumeAtReset { .. }) if !offer => {
                *action = None;
                changed = true;
            }
            _ => {}
        }
    }
    changed
}

impl Molly {
    /// Resume at reset: the chat waits and continues on its own once the limit resets.
    pub fn resume_at_reset(&mut self, thread_id: usize, notice: usize) {
        let (now, use_24h) = (clock::now(), self.settings.use_24h_time);
        let access = Some(self.access(thread_id));
        let Some(t) = self.threads.iter_mut().find(|t| t.id == thread_id) else {
            return;
        };
        let Some(Item::Notice { action: Some(NoticeAction::ResumeAtReset { at }), .. }) = t.items.get(notice) else {
            return;
        };
        // One that has reset goes at the next look, however long ago that was.
        let at = (*at).max(now - MARGIN);
        // One wait per chat.
        settle_notices(t, true, now, use_24h, &Local);
        t.limit_wait.auto = false;
        t.limit_wait.access = access;
        wait(t, notice, at, false, now, use_24h, &Local);
    }

    /// Resume now: the chat goes on at once, with the model chosen since.
    pub fn resume_now(&mut self, thread_id: usize) {
        let now = clock::now();
        let Some(t) = self.threads.iter_mut().find(|t| t.id == thread_id) else { return };
        let Some(notice) = standing(t) else { return };
        if let Item::Notice { action: Some(NoticeAction::ResumeAtReset { at }), .. } = &mut t.items[notice] {
            *at = now - MARGIN;
            self.resume_at_reset(thread_id, notice);
        } else if t.resume_at.is_some() {
            t.resume_at = Some(now - MARGIN);
        }
        self.resume_chat(thread_id, now, &Local);
        // One try, now. Whether it waits after that is up to the setting.
        if let Some(t) = self.threads.iter_mut().find(|t| t.id == thread_id) {
            t.limit_wait.auto = true;
        }
    }

    /// Stops a chat waiting for its reset; Resume at reset shows again.
    pub fn cancel_resume(&mut self, thread_id: usize) {
        let (now, use_24h) = (clock::now(), self.settings.use_24h_time);
        if let Some(t) = self.threads.iter_mut().find(|t| t.id == thread_id) {
            t.resume_at = None;
            settle_notices(t, true, now, use_24h, &Local);
            (t.limit_wait.auto, t.limit_wait.guess) = (false, false);
            t.touch();
        }
    }

    /// The setting. On, chats already stopped at a limit wait too; off, only the waits a person
    /// chose in their chat stay.
    pub fn set_resume_after_limit(&mut self, on: bool) {
        self.settings.resume_after_limit = on;
        if !on {
            let waits: Vec<usize> =
                self.threads.iter().filter(|t| t.resume_at.is_some() && t.limit_wait.auto).map(|t| t.id).collect();
            for id in waits {
                self.cancel_resume(id);
            }
            self.threads.iter_mut().for_each(|t| t.queue_later = None);
            return;
        }
        let now = clock::now();
        let stopped: Vec<(usize, Option<i64>)> = self
            .threads
            .iter()
            .filter(|t| {
                !t.archived && t.resume_at.is_none() && !self.turn_running(t.id) && !self.delegated.contains_key(&t.id)
            })
            .filter_map(|t| match t.items.last()? {
                Item::Notice { action: Some(NoticeAction::ResumeAtReset { at }), .. } if *at > now => {
                    Some((t.id, Some(*at)))
                }
                // An old one says nothing about today.
                Item::Notice { text, action: Some(NoticeAction::SendAgain), .. }
                    if says_limit(text) && now - (t.updated_at as i64) < DAY =>
                {
                    Some((t.id, None))
                }
                _ => None,
            })
            .collect();
        for &(id, at) in &stopped {
            let access = Some(self.access(id));
            let Some(t) = self.threads.iter_mut().find(|t| t.id == id) else { continue };
            t.limit_wait.auto = true;
            t.limit_wait.access = t.limit_wait.access.or(access);
            wait(t, t.items.len() - 1, at.unwrap_or(now + HOUR), at.is_none(), now, self.settings.use_24h_time, &Local);
        }
    }

    /// The chat went on, by a message of the user's or anything else that starts a turn: that
    /// replaces any planned resume.
    pub fn user_continued(&mut self, thread_id: usize) {
        let (now, use_24h) = (clock::now(), self.settings.use_24h_time);
        if let Some(t) = self.threads.iter_mut().find(|t| t.id == thread_id) {
            let waited = t.resume_at.take().is_some();
            if settle_notices(t, false, now, use_24h, &Local) || waited {
                t.touch();
            }
            t.limit_wait = Wait::default();
            t.queue_later = None;
            t.reconnect = None;
        }
    }

    /// Whether Molly just opened or the computer just woke. Asked before `resume_tick`, which
    /// notes that it looked.
    pub fn just_woke(&self, now: i64) -> bool {
        self.resume_clock.0.is_none_or(|seen| now - seen > AWAY)
    }

    /// `resume_due`, unless Molly just opened or the computer just woke: the network and the
    /// list of agents need a moment.
    pub fn resume_tick(&mut self, now: i64, zone: &impl Zone) -> bool {
        let woke = self.just_woke(now);
        let (seen, hold) = &mut self.resume_clock;
        *seen = Some(now);
        if woke {
            *hold = now + SETTLE;
        }
        // A clock set back doesn't hold it for longer.
        *hold = (*hold).min(now + SETTLE);
        let held = now < *hold;
        let sooner = self.keep_guesses_near(now, zone);
        !held && self.resume_due(now, zone) || sooner
    }

    /// The next try at a time Molly picked is never more than an hour off, or a clock set back
    /// would make it wait that much longer. A reset an agent named stays as it is.
    fn keep_guesses_near(&mut self, now: i64, zone: &impl Zone) -> bool {
        let use_24h = self.settings.use_24h_time;
        let mut moved = false;
        for t in &mut self.threads {
            if !t.limit_wait.guess || t.resume_at.is_none_or(|at| at <= now + HOUR) {
                continue;
            }
            let waits = |i: &Item| matches!(i, Item::Notice { action: Some(NoticeAction::CancelResume { .. }), .. });
            if let Some(notice) = t.items.iter().rposition(waits) {
                wait(t, notice, now + HOUR, true, now, use_24h, zone);
                moved = true;
            }
        }
        moved
    }

    /// Resumes every waiting chat whose reset (plus a margin) has passed by `now`.
    pub fn resume_due(&mut self, now: i64, zone: &impl Zone) -> bool {
        let due: Vec<usize> = self
            .threads
            .iter()
            .filter(|t| t.resume_at.is_some_and(|at| resume_deadline(at) <= now) && !self.turn_running(t.id))
            .map(|t| t.id)
            .collect();
        for &id in &due {
            self.resume_chat(id, now, zone);
        }
        self.move_queues(now) || !due.is_empty()
    }

    /// Sends what waited behind compacting for a limit that has reset by `now`.
    fn move_queues(&mut self, now: i64) -> bool {
        let due: Vec<usize> = self
            .threads
            .iter()
            .filter(|t| t.queue_later.is_some_and(|(_, at)| resume_deadline(at) <= now) && !self.turn_running(t.id))
            .map(|t| t.id)
            .collect();
        for &id in &due {
            // What can't be saved can't be sent: the wait stays.
            if self.store.as_ref().is_some_and(|store| store.timeline_write_protected(id)) {
                self.resume_clock.1 = now + 60;
                continue;
            }
            let access = self.access(id);
            let Some(t) = self.threads.iter_mut().find(|t| t.id == id) else { continue };
            let Some((was, at)) = t.queue_later.take() else { continue };
            // As for any queue: what the chat may do has changed, or it's long ago.
            if was == access && now.saturating_sub(at) <= TOO_LATE {
                self.send_followup(id, 0);
            }
        }
        !due.is_empty()
    }

    /// Compacts a chat that a lost connection kept from it. With another agent picked since, there
    /// is nothing to compact, and only its queue moves on. Whether it compacts.
    pub(crate) fn compact_again(&mut self, thread_id: usize) -> bool {
        let picked = self.next_agent(thread_id).is_some();
        let access = self.access(thread_id);
        let Some(t) = self.threads.iter().find(|t| t.id == thread_id) else { return false };
        let again = !picked && t.handoff_from.is_none() && self.can_compact(t);
        if again {
            self.compact_thread(thread_id);
        } else if t.queue_access == Some(access) && !t.followups.is_empty() {
            self.send_followup(thread_id, 0);
        } else if let Some(t) = self.threads.iter_mut().find(|t| t.id == thread_id) {
            // As for any queue: what the chat may do has changed.
            t.queue_access = None;
        }
        again
    }

    /// When the next waiting chat resumes.
    pub fn next_resume_due(&self) -> Option<i64> {
        let queues = self.threads.iter().filter_map(|t| t.queue_later.map(|(_, at)| at));
        let next = self.threads.iter().filter_map(|t| t.resume_at).chain(queues).map(resume_deadline).min()?;
        Some(next.max(self.resume_clock.1))
    }

    fn resume_chat(&mut self, thread_id: usize, now: i64, zone: &impl Zone) {
        let use_24h = self.settings.use_24h_time;
        // What can't be saved can't be sent: the wait stays.
        if self.store.as_ref().is_some_and(|store| store.timeline_write_protected(thread_id)) {
            self.resume_clock.1 = now + 60;
            return;
        }
        let Some(t) = self.threads.iter_mut().find(|t| t.id == thread_id) else {
            return;
        };
        let Some(at) = t.resume_at.take() else { return };
        // Going back to an earlier message takes the limit with it, and then nothing waits.
        let shown =
            t.items.iter().any(|i| matches!(i, Item::Notice { action: Some(NoticeAction::CancelResume { .. }), .. }));
        let late = now.saturating_sub(at) > TOO_LATE;
        settle_notices(t, late || t.archived, now, use_24h, zone);
        let mut wait = std::mem::take(&mut t.limit_wait);
        t.touch();
        if t.archived || late {
            // Its button goes on as the wait would have.
            t.limit_wait = Wait { auto: false, tries: 0, queue: None, ..wait };
        }
        if t.archived || !shown || late {
            return;
        }
        let last = t.items.iter().rposition(|i| matches!(i, Item::User { .. }));
        let queue = wait.queue.take().filter(|_| !t.followups.is_empty());
        let step =
            wait.step && t.followups.is_empty() && t.workflow.as_ref().is_some_and(|w| w.phase == Phase::Interrupted);
        t.queue_access = queue;
        match last.filter(|_| !answered(t)) {
            _ if step => self.resume_step(thread_id),
            // The agent never got to it: the message itself goes again.
            Some(message) => self.resend(thread_id, message, wait.access),
            None => self.send_with_access(thread_id, FOLLOW_UP.to_owned(), Vec::new(), Vec::new(), wait.access),
        }
        if let Some(t) = self.threads.iter_mut().find(|t| t.id == thread_id) {
            (t.limit_wait.tries, t.limit_wait.guess, t.limit_wait.auto) =
                (wait.tries.saturating_add(1), wait.guess, wait.auto);
        }
        // A later try, or one at a time Molly picked, may well be refused: its answer is the news.
        if wait.tries == 0 && !wait.guess {
            self.notify_chat(thread_id, RESUMED);
        }
    }
}

/// A chat stopped by a usage limit, waiting or not, for headless `--snap` scenes (fixture
/// only, never default state).
pub fn scene(s: &mut Molly, waiting: bool, light: bool) {
    use crate::thread::Thread;
    if light {
        s.settings.color_mode = crate::state::ColorMode::Light;
    }
    let now = clock::now();
    let mut t = Thread::new(1, "Port the settings page".into(), None);
    t.provider = "claude".into();
    t.push(Item::User {
        text: "Move the remaining settings sections into their own files.".into(),
        attachments: Vec::new(),
        context: Vec::new(),
        checkpoint: None,
    });
    t.push(Item::Assistant { text: "I split **General** and **Appearance** out. Next is Providers.".into() });
    // A reset a couple of hours out, on a round minute.
    on_limit(&mut t, Some(((now + 2 * 3600) / 600 * 600) as u64), None, false, now, false, &Local);
    s.threads.push(t);
    s.next_thread_id = 2;
    s.active_thread = Some(1);
    if waiting {
        let notice = s.threads[0].items.len() - 1;
        s.resume_at_reset(1, notice);
    }
}

/// The first message of a chat stopped by OpenCode's free limit, which has no reset to wait for.
pub fn free_scene(s: &mut Molly, light: bool) {
    scene(s, false, light);
    let t = &mut s.threads[0];
    (t.title, t.provider) = ("Make a page about tea".into(), "opencode".into());
    t.items.clear();
    t.push(Item::User {
        text: "Make me a small web page about tea.".into(),
        attachments: Vec::new(),
        context: Vec::new(),
        checkpoint: None,
    });
    t.push(Item::Notice {
        text: "Free usage limit reached.".into(),
        error: true,
        action: Some(NoticeAction::SendAgain),
    });
}

#[cfg(test)]
mod tests {
    use std::sync::mpsc::Receiver;

    use serde_json::{Value, json};

    use super::*;
    use crate::agent::conn::{Cmd, Driver, Io};
    use crate::agent::{AgentEvent, AgentMsg, SpawnConfig, TurnConfig};
    use crate::thread::{Control, ControlKind, Prompt};

    /// UTC+0 with simple day math, so tests don't depend on this Mac's time zone.
    struct Utc;

    impl Zone for Utc {
        fn civil(&self, t: i64) -> Civil {
            let days = t.div_euclid(DAY);
            let secs = t.rem_euclid(DAY);
            // Days since 2026-12-01 (a Tuesday); fixtures stay within the month.
            let base = 1_796_083_200 / DAY;
            Civil {
                year: 2026,
                month: 12,
                day: (days - base + 1) as i32,
                hour: (secs / 3600) as u32,
                minute: (secs % 3600 / 60) as u32,
                second: (secs % 60) as u32,
                weekday: (days + 4).rem_euclid(7) as u32,
            }
        }

        fn time(&self, c: Civil) -> i64 {
            (1_796_083_200 / DAY + i64::from(c.day) - 1) * DAY
                + i64::from(c.hour) * 3600
                + i64::from(c.minute) * 60
                + i64::from(c.second)
        }
    }

    fn at(day: i32, hour: u32, minute: u32) -> i64 {
        Utc.time(Civil { year: 2026, month: 12, day, hour, minute, second: 0, weekday: 0 })
    }

    fn events(rx: &Receiver<AgentMsg>) -> Vec<AgentEvent> {
        rx.try_iter().map(|m| m.event).collect()
    }

    fn limits(rx: &Receiver<AgentMsg>) -> (Vec<Option<u64>>, Vec<AgentEvent>) {
        let all = events(rx);
        let found = all
            .iter()
            .filter_map(|e| match e {
                AgentEvent::Limit { resets_at } => Some(*resets_at),
                _ => None,
            })
            .collect();
        (found, all)
    }

    fn feed(driver: &mut impl Driver, io: &mut Io, lines: &[Value]) {
        for l in lines {
            driver.line(&l.to_string(), io);
        }
    }

    fn turn() -> TurnConfig {
        TurnConfig { effort: "medium".to_owned(), ..Default::default() }
    }

    fn config() -> SpawnConfig {
        SpawnConfig {
            turn: turn(),
            cwd: "/tmp".into(),
            resume: None,
            copy: false,
            mcp: Vec::new(),
            codex: Default::default(),
            saved_controls: Vec::new(),
        }
    }

    fn prompt(seq: u64, text: &str) -> Cmd {
        Cmd::Prompt { seq, prompt: Prompt::new(text, Vec::new()), cfg: turn() }
    }

    fn user(text: &str) -> Item {
        Item::User { text: text.into(), attachments: Vec::new(), context: Vec::new(), checkpoint: None }
    }

    /// Molly with the setting on and one chat, whose only message got no answer.
    fn stopped(resets_in: Option<i64>) -> (Molly, i64) {
        let mut s = crate::tests::hermetic();
        s.settings.resume_after_limit = true;
        let now = clock::now();
        let mut t = Thread::new(1, "Port settings".into(), None);
        t.push(user("Split the settings page"));
        on_limit(&mut t, resets_in.map(|wait| (now + wait) as u64), None, true, now, false, &Local);
        s.threads.push(t);
        (s, now)
    }

    fn users(t: &Thread) -> usize {
        t.items.iter().filter(|i| matches!(i, Item::User { .. })).count()
    }

    /// Hands the chat another limit, as a resume that found it still there gets.
    fn again(s: &mut Molly, resets_at: Option<i64>, now: i64) {
        let t = &mut s.threads[0];
        // Without an agent the send failed at once; with one, nothing of the sort is there.
        while !matches!(t.items.last(), Some(Item::Notice { text, .. }) if says_limit(text)) {
            t.items.pop();
        }
        on_limit(t, resets_at.map(|at| at as u64), None, true, now, false, &Local);
    }

    #[test]
    fn a_chat_waits_by_itself_and_sends_an_unanswered_message_again() {
        let (mut s, now) = stopped(Some(3600));
        assert_eq!(s.threads[0].resume_at, Some(now + 3600));
        assert!(
            matches!(&s.threads[0].items[1], Item::Notice { text, error: false, action: Some(NoticeAction::CancelResume { .. }) } if text.starts_with("Usage limit reached. Resumes"))
        );
        assert!(s.resume_due(now + 3600 + MARGIN, &Local));
        assert_eq!(users(&s.threads[0]), 1, "the message goes again as it stands, with no second copy");
        assert!(!s.threads[0].items.iter().any(|i| matches!(i, Item::User { text, .. } if text == FOLLOW_UP)));
        assert_eq!(s.threads[0].resume_at, None);
    }

    #[test]
    fn a_chat_with_another_model_since_goes_on_at_once() {
        // Waiting for the reset, or only offering to.
        for auto in [true, false] {
            let mut s = crate::tests::hermetic();
            let mut t = Thread::new(1, "Tea shop".into(), None);
            (t.provider, t.model) = ("opencode".into(), Some("opencode/big-pickle".into()));
            t.push(user("Make a web page about my tea shop"));
            on_limit(&mut t, Some((clock::now() + 3600) as u64), None, auto, clock::now(), false, &Local);
            assert!(!elsewhere(&t));
            // Its list of models can go with the agent's session: that says nothing.
            t.model = None;
            assert!(!elsewhere(&t));
            t.model = Some("opencode/flint-free".into());
            assert!(elsewhere(&t));
            s.threads.push(t);

            s.resume_now(1);
            let t = &s.threads[0];
            assert_eq!((users(t), t.resume_at), (1, None), "the message goes again as it stands");
            assert!(!t.items.iter().any(|i| matches!(
                i,
                Item::Notice {
                    action: Some(NoticeAction::ResumeAtReset { .. } | NoticeAction::CancelResume { .. }),
                    ..
                }
            )));
            assert!(!elsewhere(t), "until the next limit");

            // What it ran wasn't known: a model that the agent names later isn't news, one chosen is.
            let mut t = Thread::new(2, "Tea shop".into(), None);
            on_limit(&mut t, None, None, auto, clock::now(), false, &Local);
            t.controls.push(Control {
                id: "model".into(),
                name: "Model".into(),
                kind: ControlKind::Model,
                current: "opencode/big-pickle".into(),
                choices: Vec::new(),
                boolean: false,
            });
            assert!(!elsewhere(&t));
            t.model = Some("opencode/flint-free".into());
            assert!(elsewhere(&t));
        }
    }

    #[test]
    fn a_limit_still_there_is_waited_out_again_with_growing_pauses_and_one_notice() {
        let (mut s, now) = stopped(Some(60));
        let mut at = s.threads[0].resume_at.unwrap() + MARGIN;
        // The agent keeps naming a reset seconds away.
        for pause in [5 * 60, 15 * 60, HOUR, HOUR] {
            assert!(s.resume_due(at, &Local));
            again(&mut s, Some(at + 1), at);
            assert_eq!(s.threads[0].resume_at, Some(at + pause));
            assert_eq!(s.threads[0].items.len(), 2, "{:?}", s.threads[0].items);
            at += pause + MARGIN;
        }
        for _ in 4..MAX_TRIES {
            assert!(s.resume_due(at, &Local));
            again(&mut s, None, at);
            at += HOUR + MARGIN;
        }
        assert_eq!(s.threads[0].resume_at, None, "it doesn't try forever");
        assert!(matches!(
            s.threads[0].items.last(),
            Some(Item::Notice { error: true, action: Some(NoticeAction::SendAgain), .. })
        ));

        // An answer starts the count over.
        s.threads[0].push(user("And now?"));
        s.threads[0].push(Item::Assistant { text: "Half done.".into() });
        on_limit(&mut s.threads[0], Some((now + DAY) as u64), None, true, now, false, &Local);
        assert_eq!((s.threads[0].resume_at, s.threads[0].limit_wait.tries), (Some(now + DAY), 0));
    }

    #[test]
    fn a_resume_refused_with_no_new_time_is_tried_again_soon_and_then_hourly() {
        let (mut s, now) = stopped(Some(60));
        let mut at = now + 60 + MARGIN;
        for pause in [5 * 60, HOUR, HOUR] {
            assert!(s.resume_due(at, &Local));
            again(&mut s, None, at);
            assert_eq!((s.threads[0].resume_at, s.threads[0].limit_wait.guess), (Some(at + pause), true));
            at += pause + MARGIN;
        }
    }

    #[test]
    fn with_no_reset_time_it_tries_every_hour_or_when_the_words_say() {
        let (mut s, now) = stopped(None);
        assert_eq!(s.threads[0].resume_at, Some(now + HOUR));
        assert!(
            matches!(&s.threads[0].items[1], Item::Notice { text, .. } if text.starts_with("Usage limit reached. Tries again"))
        );
        s.cancel_resume(1);
        assert!(
            matches!(&s.threads[0].items[1], Item::Notice { text, action: Some(NoticeAction::SendAgain), .. } if text == "Usage limit reached."),
            "a guess is never shown as the reset"
        );

        let mut t = Thread::new(1, "Port settings".into(), None);
        on_limit(
            &mut t,
            None,
            Some("You have exhausted your capacity on this model. Your quota will reset after 1h1m1s."),
            true,
            now,
            false,
            &Local,
        );
        assert_eq!((t.resume_at, t.limit_wait.guess), (Some(now + 3661), false));

        assert_eq!(wait_in("Your quota will reset after 144h24m50s."), Some(144 * HOUR + 24 * 60 + 50));
        assert_eq!(
            wait_in("You've hit your usage limit. Try again in 5 days 23 hours 16 minutes."),
            Some(5 * DAY + 23 * HOUR + 16 * 60)
        );
        assert_eq!(wait_in("Try again in 1 hour, 5 minutes and 2 seconds"), Some(HOUR + 302));
        for none in [
            "Try again at Apr 30th, 2026 11:21 AM.",
            "Resets 3pm",
            "try again in a while",
            "Your quota will reset after",
            "reset in 99999999999999999999h",
        ] {
            assert_eq!(wait_in(none), None, "{none}");
        }
    }

    #[test]
    fn the_setting_starts_and_ends_the_waits_it_made_only() {
        let (mut s, now) = stopped(Some(3600));
        s.cancel_resume(1);
        s.settings.resume_after_limit = false;
        let chat = |id: usize, resets_in: Option<i64>, ago: i64| {
            let mut t = Thread::new(id, "Chat".into(), None);
            t.push(user("Go on"));
            on_limit(&mut t, resets_in.map(|wait| (now + wait) as u64), None, false, now, false, &Local);
            t.updated_at = (now - ago) as u64;
            t
        };
        s.threads.extend([chat(2, None, 60), chat(3, None, 2 * DAY), chat(4, Some(7200), 60), chat(5, Some(7200), 60)]);
        s.resume_at_reset(5, 1);
        s.threads[3].archived = true;

        s.set_resume_after_limit(true);
        let waits = |s: &Molly| s.threads.iter().map(|t| t.resume_at.is_some()).collect::<Vec<_>>();
        assert_eq!(
            waits(&s),
            [true, true, false, false, true],
            "chats at a limit now, not an old one or an archived one"
        );
        s.set_resume_after_limit(false);
        assert_eq!(waits(&s), [false, false, false, false, true], "a wait chosen in its chat stays");
    }

    #[test]
    fn a_long_missed_reset_only_offers_to_go_on() {
        let (mut s, now) = stopped(Some(3600));
        s.resume_due(now + 3600 + TOO_LATE + MARGIN, &Local);
        let t = &s.threads[0];
        assert_eq!((t.items.len(), t.resume_at), (2, None));
        assert!(
            matches!(&t.items[1], Item::Notice { text, action: Some(NoticeAction::ResumeAtReset { .. }), .. } if text.ends_with("It has reset since."))
        );
        // Resume now goes at the next look.
        s.threads[0].items[1] = Item::Notice {
            text: String::new(),
            error: true,
            action: Some(NoticeAction::ResumeAtReset { at: now - 30 * DAY }),
        };
        s.resume_at_reset(1, 1);
        assert!(s.resume_due(clock::now(), &Local));
        assert!(s.threads[0].items.len() > 2, "it was sent");
    }

    #[test]
    fn waking_or_opening_gives_the_network_a_moment_first() {
        let (mut s, now) = stopped(Some(3600));
        assert!(!s.resume_tick(now, &Local));
        let woke = now + 8 * HOUR;
        assert!(!s.resume_tick(woke, &Local));
        assert_eq!(s.next_resume_due(), Some(woke + SETTLE));
        assert!(!s.resume_tick(woke + SETTLE - 1, &Local));
        assert!(s.resume_tick(woke + SETTLE, &Local));
        assert!(!s.resume_tick(woke + SETTLE + 1, &Local), "once");
    }

    #[test]
    fn nothing_goes_once_the_chat_went_on_or_went_back() {
        let (mut s, now) = stopped(Some(3600));
        s.threads[0].archived = true;
        s.resume_due(now + DAY, &Local);
        assert_eq!((s.threads[0].items.len(), s.threads[0].resume_at), (2, None));

        // Back to before the limit: its notice is gone, and so is the reason to wait.
        let (mut s, now) = stopped(Some(3600));
        s.threads[0].items.pop();
        s.resume_due(now + DAY, &Local);
        assert_eq!((s.threads[0].items.len(), s.threads[0].resume_at), (1, None));

        // Any turn at all replaces the wait, not only a message typed here.
        let (mut s, _) = stopped(Some(3600));
        s.dispatch_turn(1, Prompt::new("From elsewhere", Vec::new()));
        assert_eq!(s.threads[0].resume_at, None);

        // Still busy: it waits for the turn to end instead of sending into it.
        let (mut s, now) = stopped(Some(3600));
        s.agents.fake_busy(1, "claude");
        assert!(!s.resume_due(now + DAY, &Local));
        assert!(s.threads[0].resume_at.is_some());
    }

    #[test]
    fn a_wait_outlives_a_quit_and_older_saves_still_load() {
        let (mut s, now) = stopped(None);
        s.threads[0].limit_wait.access = Some((Permission::Supervised, true));
        let saved = serde_json::to_value(&s.threads[0]).unwrap();
        let back: Thread = serde_json::from_value(saved.clone()).unwrap();
        assert_eq!((back.resume_at, &back.limit_wait), (Some(now + HOUR), &s.threads[0].limit_wait));
        let mut old = saved;
        old.as_object_mut().unwrap().remove("limit_wait");
        assert_eq!(serde_json::from_value::<Thread>(old).unwrap().limit_wait, Wait::default());
        assert!(serde_json::to_value(Thread::new(1, String::new(), None)).unwrap().get("limit_wait").is_none());
    }

    #[test]
    fn labels_say_when_the_limit_resets() {
        let now = at(9, 10, 0);
        assert_eq!(limit_text(Some(at(9, 15, 40)), now, false, &Utc), "Usage limit reached. Resets at 3:40 PM.");
        assert_eq!(
            limit_text(Some(at(10, 9, 0)), now, false, &Utc),
            "Usage limit reached. Resets tomorrow at 9:00 AM."
        );
        assert_eq!(limit_text(Some(at(11, 15, 40)), now, true, &Utc), "Usage limit reached. Resets Friday at 15:40.");
        let only = |at| only_time(in_short(&limit_text(Some(at), now, false, &Utc)));
        assert_eq!(
            [at(9, 15, 40), at(10, 9, 0), at(11, 15, 40)].map(only),
            ["3:40 PM", "Tomorrow 9:00 AM", "Fri 3:40 PM"].map(|t| Some(t.to_owned()))
        );
        assert_eq!(only_time("Resumes at 3:40 PM."), None);
        assert_eq!(limit_text(None, now, false, &Utc), "Usage limit reached.");
        assert_eq!(waiting_text(at(9, 15, 40), false, now, false, &Utc), "Resumes at 3:40 PM");
        assert!(says_limit("You\u{2019}ve hit your limit · resets 3pm (Europe/London)"));
        assert!(says_limit("Claude AI usage limit reached|1796830800"));
        assert!(!says_limit("Rate limited. Retrying in 4s…"));
        assert_eq!(epoch_secs(1_796_830_800_000), 1_796_830_800);
    }

    #[test]
    fn a_limit_that_lasts_about_so_long_is_waited_out_too() {
        assert_eq!(wait_in("You have hit your ChatGPT usage limit. Try again in ~158 min."), Some(158 * 60));
        assert_eq!(wait_in("Try again in about 2 hours."), Some(2 * HOUR));
        assert_eq!(wait_in("Your limit resets in: 3h 20m"), Some(3 * HOUR + 20 * 60));
        assert_eq!(wait_in("Your limit resets in about a while"), None);
        assert_eq!(wait_in("Quota reset information unavailable. Try again in 3 hours."), Some(3 * HOUR));
    }

    #[test]
    fn claude_reports_a_rejected_limit_with_its_reset() {
        let (mut io, rx) = Io::for_test();
        let mut c = crate::agent::claude::Claude::new(&config());
        c.command(prompt(1, "hi"), &mut io);
        feed(
            &mut c,
            &mut io,
            &[
                json!({"type":"rate_limit_event","rate_limit_info":{"status":"rejected","resetsAt":1_796_830_800u64,"rateLimitType":"five_hour"},"uuid":"u1","session_id":"s"}),
                json!({"type":"assistant","error":"rate_limit","message":{"content":[{"type":"text","text":"You've hit your limit · resets 3pm"}]},"parent_tool_use_id":null}),
                json!({"type":"result","subtype":"success","is_error":true,"result":"You've hit your limit · resets 3pm"}),
            ],
        );
        let (found, all) = limits(&rx);
        assert_eq!(found, vec![Some(1_796_830_800)]);
        assert!(
            !all.iter().any(|e| matches!(e, AgentEvent::Text(_))),
            "the CLI's limit message isn't a reply: {all:?}"
        );
        assert!(all.iter().any(|e| matches!(e, AgentEvent::TurnDone { error: None, stopped: false })));

        // A rejection that overage covers lets the turn finish: no limit.
        c.command(prompt(2, "again"), &mut io);
        feed(
            &mut c,
            &mut io,
            &[
                json!({"type":"rate_limit_event","rate_limit_info":{"status":"rejected","resetsAt":1_796_830_800u64,"overageStatus":"allowed","isUsingOverage":true}}),
                json!({"type":"result","subtype":"success","is_error":false,"result":"done"}),
            ],
        );
        assert!(limits(&rx).0.is_empty());

        // Only the text says so (an older CLI): no reset time unless it's appended.
        c.command(prompt(3, "more"), &mut io);
        feed(
            &mut c,
            &mut io,
            &[
                json!({"type":"result","subtype":"success","is_error":true,"result":"Claude AI usage limit reached|1796830800"}),
            ],
        );
        assert_eq!(limits(&rx).0, vec![Some(1_796_830_800)]);
    }

    #[test]
    fn codex_reports_usage_limit_exceeded_with_the_exhausted_window() {
        let (mut io, rx) = Io::for_test();
        let mut c = crate::agent::codex::Codex::new(&config());
        let note = |method: &str, params: Value| json!({ "method": method, "params": params });
        feed(
            &mut c,
            &mut io,
            &[
                note(
                    "account/rateLimits/updated",
                    json!({"rateLimits":{"limitId":"codex","primary":{"usedPercent":100,"windowDurationMins":300,"resetsAt":1_796_830_800u64},"secondary":{"usedPercent":40,"windowDurationMins":10080,"resetsAt":1_797_000_000u64}}}),
                ),
                note(
                    "error",
                    json!({"error":{"message":"You've hit your usage limit.","codexErrorInfo":"usageLimitExceeded"},"threadId":"t","turnId":"1","willRetry":false}),
                ),
            ],
        );
        let (found, all) = limits(&rx);
        assert_eq!(found, vec![Some(1_796_830_800)]);
        assert!(!all.iter().any(|e| matches!(e, AgentEvent::Notice { .. })), "no second notice: {all:?}");

        // A retried error isn't a stop; an unknown window gives no reset time.
        let (mut io, rx) = Io::for_test();
        let mut c = crate::agent::codex::Codex::new(&config());
        feed(
            &mut c,
            &mut io,
            &[note(
                "error",
                json!({"error":{"message":"limit","codexErrorInfo":"usageLimitExceeded"},"willRetry":true}),
            )],
        );
        assert!(limits(&rx).0.is_empty());
        feed(
            &mut c,
            &mut io,
            &[note(
                "error",
                json!({"error":{"message":"You've hit your usage limit.","codexErrorInfo":"usageLimitExceeded"},"willRetry":false}),
            )],
        );
        assert_eq!(limits(&rx).0, vec![None]);
    }

    #[test]
    fn acp_limits_come_only_from_a_clear_message() {
        use crate::agent::acp::prompt_limit;
        let err = json!({"code":-32603,"message":"Quota exceeded for quota metric 'Gemini 2.5 Pro Requests'"});
        assert!(prompt_limit(Some(&err)));
        assert!(!prompt_limit(Some(&json!({"code":-32603,"message":"Internal error"}))));
        assert!(prompt_limit(Some(
            &json!({"code":-32603,"message":"Internal error","data":{"details":"You have reached your usage limit"}})
        )));
        assert!(!prompt_limit(None));
    }

    #[test]
    fn a_waiting_chat_resumes_once_after_the_reset() {
        let mut s = crate::tests::hermetic();
        s.settings.activity_toasts = true;
        let now = clock::now();
        let mut t = Thread::new(1, "Port settings".into(), None);
        t.push(user("Go on"));
        t.push(Item::Assistant { text: "One file is done.".into() });
        on_limit(&mut t, Some((now + 3600) as u64), None, false, now, false, &Local);
        s.threads.push(t);
        let notice = s.threads[0].items.len() - 1;
        assert!(matches!(
            s.threads[0].items[notice],
            Item::Notice { action: Some(NoticeAction::ResumeAtReset { .. }), .. }
        ));

        s.resume_at_reset(1, notice);
        let at = s.threads[0].resume_at.expect("waiting");
        assert!(
            matches!(&s.threads[0].items[notice], Item::Notice { text, action: Some(NoticeAction::CancelResume { .. }), .. } if text.starts_with("Usage limit reached. Resumes"))
        );
        assert_eq!(s.next_resume_due(), Some(at + MARGIN));

        // Before the reset (and within the margin) nothing happens.
        assert!(!s.resume_due(at + MARGIN - 1, &Local));
        assert_eq!(s.threads[0].items.len(), notice + 1);
        assert!(s.resume_due(at + MARGIN, &Local));
        let t = &s.threads[0];
        // No agent here, so the send itself fails after the follow-up shows.
        assert!(matches!(t.items.get(notice + 1), Some(Item::User { text, .. }) if text == FOLLOW_UP), "{:?}", t.items);
        assert_eq!(t.resume_at, None);
        assert!(matches!(&t.items[notice], Item::Notice { action: None, error: true, .. }));
        let len = t.items.len();
        assert!(!s.resume_due(at + 3600, &Local), "resumes once");
        assert_eq!(s.threads[0].items.len(), len);
    }

    #[test]
    fn a_persisted_reset_at_the_integer_limit_does_not_overflow() {
        let mut s = crate::tests::hermetic();
        let mut t = Thread::new(1, "Waiting".into(), None);
        t.resume_at = Some(i64::MAX);
        s.threads.push(t);
        assert!(!s.resume_due(at(9, 10, 0), &Utc));
        assert_eq!(s.next_resume_due(), Some(i64::MAX));
    }

    #[test]
    fn sending_yourself_cancels_the_wait() {
        let mut s = crate::tests::hermetic();
        let now = clock::now();
        let mut t = Thread::new(1, "Port settings".into(), None);
        on_limit(&mut t, Some((now + 3600) as u64), None, false, now, false, &Local);
        s.threads.push(t);
        s.active_thread = Some(1);
        s.resume_at_reset(1, 0);
        s.cancel_resume(1);
        assert_eq!(s.threads[0].resume_at, None);
        assert!(
            matches!(&s.threads[0].items[0], Item::Notice { action: Some(NoticeAction::ResumeAtReset { .. }), text, .. } if text.starts_with("Usage limit reached. Resets"))
        );

        s.resume_at_reset(1, 0);
        s.composer.text = "Try the smaller model instead".into();
        s.send_composer();
        assert_eq!(s.threads[0].resume_at, None);
        assert!(matches!(&s.threads[0].items[0], Item::Notice { action: None, .. }));
        assert_eq!(s.next_resume_due(), None);
    }

    /// Codex can report the limit after Stop was pressed.
    #[test]
    fn a_turn_being_stopped_is_not_resumed() {
        let mut t = Thread::new(1, "Port settings".into(), None);
        t.push(user("Split the settings page"));
        t.stopping = true;
        let now = clock::now();
        on_limit(&mut t, Some((now + 3600) as u64), None, true, now, false, &Local);
        assert_eq!(t.resume_at, None);
        assert!(matches!(t.items.last(), Some(Item::Notice { action: Some(NoticeAction::ResumeAtReset { .. }), .. })));
    }

    /// The setting is off, and the person chose to wait in this chat.
    #[test]
    fn a_wait_chosen_in_its_chat_goes_on_while_the_limit_is_still_there() {
        let (mut s, now) = stopped(Some(3600));
        s.set_resume_after_limit(false);
        s.resume_at_reset(1, 1);
        let refused = |s: &mut Molly, reset: i64, now: i64| {
            let t = &mut s.threads[0];
            while !matches!(t.items.last(), Some(Item::Notice { text, .. }) if says_limit(text)) {
                t.items.pop();
            }
            on_limit(t, Some(reset as u64), None, false, now, false, &Local);
        };
        let at = now + 3600 + MARGIN;
        assert!(s.resume_due(at, &Local));
        refused(&mut s, at + HOUR, at);
        assert_eq!((s.threads[0].resume_at, s.threads[0].limit_wait.auto), (Some(at + HOUR), false));
        assert_eq!(s.threads[0].items.len(), 2, "{:?}", s.threads[0].items);

        // Resume now asks for one try, not for a wait.
        s.resume_now(1);
        refused(&mut s, now + HOUR, now);
        assert_eq!(s.threads[0].resume_at, None);
    }

    #[test]
    fn a_wait_molly_picked_never_grows_when_the_clock_is_set_back() {
        let (mut s, now) = stopped(None);
        s.resume_tick(now, &Local);
        // The clock was a day ahead, and is put right.
        let right = now - DAY;
        s.resume_tick(right, &Local);
        assert_eq!(s.threads[0].resume_at, Some(right + HOUR));
        assert!(
            matches!(&s.threads[0].items[1], Item::Notice { action: Some(NoticeAction::CancelResume { at }), .. } if *at == right + HOUR)
        );
        // A reset its agent named stays as it is.
        let (mut s, now) = stopped(Some(5 * DAY));
        s.resume_tick(now - DAY, &Local);
        assert_eq!(s.threads[0].resume_at, Some(now + 5 * DAY));
    }

    #[test]
    fn a_chat_back_from_the_archive_after_its_reset_offers_to_go_on() {
        let (mut s, now) = stopped(Some(3600));
        s.archive_quietly(1);
        s.resume_due(now + 3600 + MARGIN, &Local);
        assert_eq!((s.threads[0].items.len(), s.threads[0].resume_at), (2, None), "nothing goes while it's archived");
        s.restore_thread(1);
        assert!(
            matches!(
                s.threads[0].items.last(),
                Some(Item::Notice { action: Some(NoticeAction::ResumeAtReset { .. }), .. })
            ),
            "{:?}",
            s.threads[0].items
        );
    }
}

/// An agent for the tests of what happens after a limit or a lost connection.
#[cfg(all(test, unix))]
mod stand_in {
    use serde_json::{Value, json};

    use crate::state::Molly;
    use crate::thread::Thread;

    /// A Claude Code that ends each turn as the file `says` has it, and answers when there is none.
    pub(crate) struct StandIn {
        dir: std::path::PathBuf,
        pub s: Molly,
    }

    impl StandIn {
        pub fn new(name: &str) -> StandIn {
            use std::os::unix::fs::PermissionsExt;
            let dir = std::env::temp_dir().join(format!("molly-test-{name}-{}", std::process::id()));
            let _ = std::fs::remove_dir_all(&dir);
            std::fs::create_dir_all(&dir).unwrap();
            let bin = dir.join("claude");
            std::fs::write(
                &bin,
                r#"#!/bin/bash
here="$(dirname "$0")"
while read -r line; do
  case "$line" in
    *'"subtype":"initialize"'*)
      echo '{"type":"control_response","response":{"subtype":"success","request_id":"molly-init","response":{"commands":[],"models":[]}}}'
      continue;;
    *'"type":"control_request"'*) continue;;
  esac
  echo "$line" >> "$here/asked.log"
  echo '{"type":"system","subtype":"init","session_id":"sess-1"}'
  if [ -f "$here/says" ]; then cat "$here/says"; continue; fi
  echo '{"type":"assistant","message":{"content":[{"type":"text","text":"All done."}]},"parent_tool_use_id":null}'
  echo '{"type":"result","subtype":"success","is_error":false,"result":"All done."}'
done
"#,
            )
            .unwrap();
            std::fs::set_permissions(&bin, std::fs::Permissions::from_mode(0o755)).unwrap();
            let mut s = crate::tests::hermetic();
            s.settings.resume_after_limit = true;
            let p = s.providers.iter_mut().find(|p| p.id == "claude").unwrap();
            (p.path, p.installed, p.enabled) = (Some(bin), true, true);
            let mut t = Thread::new(1, "Port settings".into(), None);
            t.provider = "claude".into();
            t.cwd = Some(dir.to_string_lossy().into_owned());
            s.threads.push(t);
            StandIn { dir, s }
        }

        /// Every turn from now on fails with `text`, or is answered.
        pub fn fails(&self, text: Option<&str>) {
            let says = self.dir.join("says");
            match text {
                Some(text) => {
                    let end = json!({"type":"result","subtype":"success","is_error":true,"result":text});
                    std::fs::write(says, format!("{end}\n")).unwrap();
                }
                None => std::fs::remove_file(says).unwrap(),
            }
        }

        pub fn ended(&mut self) {
            let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
            while self.s.agents.is_running(1) || !self.s.agents.pending_threads().is_empty() {
                assert!(std::time::Instant::now() < deadline, "the turn goes on: {:?}", self.s.threads[0].items);
                self.s.drain_jobs();
                self.s.drain_agent_events();
                std::thread::sleep(std::time::Duration::from_millis(5));
            }
        }

        /// What Molly sent, in order.
        pub fn asked(&self) -> Vec<String> {
            let log = std::fs::read_to_string(self.dir.join("asked.log")).unwrap_or_default();
            log.lines()
                .map(|l| {
                    let content = &serde_json::from_str::<Value>(l).unwrap()["message"]["content"];
                    content.as_str().or(content[0]["text"].as_str()).expect("words").to_owned()
                })
                .collect()
        }
    }

    impl Drop for StandIn {
        fn drop(&mut self) {
            self.s.agents.close(1);
            let _ = std::fs::remove_dir_all(&self.dir);
        }
    }
}

#[cfg(all(test, unix))]
mod compact_tests {
    use super::stand_in::StandIn;
    use super::*;
    use crate::thread::Prompt;

    /// The chat had finished its work, so nothing in it waits for the reset.
    #[test]
    fn compacting_that_ran_into_a_limit_never_has_the_chat_go_on() {
        let mut a = compacting_at_its_limit("limit-compact", None);
        let t = &a.s.threads[0];
        assert!(t.resume_at.is_none() && t.limit_wait.is_default(), "nothing is saved of it");
        assert!(matches!(t.items.last(), Some(Item::Notice { error: true, action: None, .. })), "{:?}", t.items);
        assert_eq!(a.s.next_resume_due(), None);
        // Neither does turning the setting on again, nor a second time.
        a.s.set_resume_after_limit(true);
        a.s.compact_thread(1);
        a.ended();
        assert!(!a.s.resume_due(clock::now() + DAY, &Local));
        assert_eq!(a.asked(), ["do the work", "/compact", "/compact"]);
        let notices = a.s.threads[0].items.iter().filter(|i| matches!(i, Item::Notice { .. })).count();
        assert_eq!(notices, 1);
    }

    /// A message written while it compacted goes at the reset, and waits as any does if the limit
    /// is still there.
    #[test]
    fn a_message_behind_compacting_goes_once_the_limit_resets() {
        let mut a = compacting_at_its_limit("limit-compact-queue", Some("and then this"));
        let at = a.s.next_resume_due().expect("it waits");
        assert!(!a.s.resume_due(at - 1, &Local));
        assert!(a.s.resume_due(at, &Local));
        a.ended();
        let asked = a.asked();
        assert!(asked.len() == 3 && asked[2].ends_with("and then this"), "{asked:?}");
        let t = &a.s.threads[0];
        assert!(t.followups.is_empty() && t.queue_later.is_none() && t.resume_at.is_some());
    }

    #[test]
    fn whatever_pauses_a_queue_keeps_what_waits_behind_compacting() {
        for (what, end) in [
            ("stop", (|s| s.stop_chat(1)) as fn(&mut Molly)),
            ("the setting", |s| s.set_resume_after_limit(false)),
            ("archiving", |s| s.archive_chats(&[1])),
            ("other permissions", |s| s.permission = Permission::FullAccess),
            ("putting back a removed message", |s| {
                s.remove_followup(1, 0);
                assert!(s.next_resume_due().is_none() && s.undo_last());
            }),
        ] {
            let mut a = compacting_at_its_limit("limit-compact-end", Some("and then this"));
            end(&mut a.s);
            a.s.resume_due(clock::now() + DAY, &Local);
            assert!(!a.s.turn_running(1), "{what}");
            assert_eq!((a.asked().len(), a.s.threads[0].followups.len()), (2, 1), "{what}");
        }
    }

    /// Molly quit meanwhile: the message is still there, paused, and nothing goes by itself.
    #[test]
    fn a_quit_pauses_what_waits_behind_compacting() {
        let mut a = compacting_at_its_limit("limit-compact-quit", Some("and then this"));
        let saved = serde_json::to_value(&a.s.threads[0]).unwrap();
        assert!(saved.get("limit_wait").is_none() && saved.get("queue_later").is_none(), "{saved}");
        let items = std::mem::take(&mut a.s.threads[0].items);
        a.s.threads[0] = serde_json::from_value(saved).unwrap();
        a.s.threads[0].items = items;
        assert!(!a.s.resume_due(clock::now() + DAY, &Local) && a.s.next_resume_due().is_none());
        assert_eq!((a.asked().len(), a.s.threads[0].followups.len()), (2, 1));
    }

    /// Released versions save an ordinary wait with and without what ran into the limit (`ran`).
    /// Both still go on after an update.
    #[test]
    fn waits_saved_by_released_versions_still_go_on() {
        for known in [true, false] {
            let mut a = StandIn::new("limit-released");
            a.fails(Some("You've hit your limit"));
            a.s.send_to_chat(1, "do the work".into(), Vec::new(), Vec::new());
            a.ended();
            let mut saved = serde_json::to_value(&a.s.threads[0]).unwrap();
            let wait = saved["limit_wait"].as_object_mut().unwrap();
            assert!(wait.contains_key("ran"));
            if !known {
                wait.remove("ran");
            }
            let items = std::mem::take(&mut a.s.threads[0].items);
            a.s.threads[0] = serde_json::from_value(saved).unwrap();
            a.s.threads[0].items = items;
            a.fails(None);
            let at = a.s.next_resume_due().expect("it still waits");
            assert!(a.s.resume_due(at, &Local));
            a.ended();
            let asked = a.asked();
            assert!(asked.len() == 2 && asked[1].ends_with("do the work"), "{known}: {asked:?}");
        }
    }

    /// Compacting was asked for while the agent worked, so both were on their way.
    #[test]
    fn work_the_limit_stopped_goes_on_though_compacting_was_to_follow() {
        let mut t = Thread::new(1, "Port settings".into(), None);
        let mut work = Prompt::new("Split the settings page", Vec::new());
        work.checkpoint_message = Some(0);
        t.queued = vec![work, Prompt::new("/compact", Vec::new())];
        assert!(!compacting(&t));
        t.queued.remove(0);
        assert!(compacting(&t));
    }

    /// The chat had finished its work: once the connection is back it's compacted, and never told
    /// to go on or sent its last message again.
    #[test]
    fn compacting_cut_off_by_the_connection_goes_again_and_nothing_else_does() {
        for answered in [true, false] {
            let mut a = StandIn::new("offline-compact");
            a.s.send_to_chat(1, "do the work".into(), Vec::new(), Vec::new());
            a.ended();
            if !answered {
                // Stopped before it said anything.
                a.s.threads[0].items.truncate(1);
                a.s.threads[0].notice("Stopped", false);
            }
            a.fails(Some("API Error: Connection error."));
            a.s.compact_thread(1);
            a.ended();
            let at = a.s.next_reconnect().expect("it waits");
            a.s.reconnect_due(at, false);
            a.ended();
            a.fails(None);
            let at = a.s.next_reconnect().expect("another try");
            a.s.reconnect_due(at, false);
            a.ended();
            assert_eq!(a.asked(), ["do the work", "/compact", "/compact", "/compact"]);
            assert_eq!(a.s.next_reconnect(), None);
        }
    }

    /// Another agent was picked while the connection was gone, so only the message is left to send:
    /// by itself with the permissions it was written under, and not with any given since.
    #[test]
    fn a_message_behind_compacting_never_goes_with_other_permissions() {
        for (given, sent) in [(Permission::Supervised, 1), (Permission::FullAccess, 0)] {
            let mut a = StandIn::new("offline-compact-access");
            a.s.permission = Permission::Supervised;
            a.s.send_to_chat(1, "do the work".into(), Vec::new(), Vec::new());
            a.ended();
            a.fails(Some("API Error: Connection error."));
            a.s.compact_thread(1);
            let draft = crate::drafts::Draft { thread: Some(1), text: "and then this".into(), ..Default::default() };
            a.s.submit_followup_draft(1, draft, crate::state::FollowupBehavior::Queue);
            a.ended();
            a.fails(None);
            // As after picking another agent: there's nothing to compact.
            a.s.threads[0].handoff_from = Some("codex".into());
            a.s.permission = given;
            assert!(!a.s.compact_again(1));
            let t = &a.s.threads[0];
            assert_eq!(t.followups.len(), 1 - sent, "{given:?}");
            assert!(sent == 1 || t.queue_access.is_none(), "it's paused");
        }
    }

    /// A chat with an answer, whose compacting then met the limit, with `next` written meanwhile.
    fn compacting_at_its_limit(name: &str, next: Option<&str>) -> StandIn {
        let mut a = StandIn::new(name);
        a.s.send_to_chat(1, "do the work".into(), Vec::new(), Vec::new());
        a.ended();
        a.fails(Some("You've hit your limit"));
        a.s.compact_thread(1);
        if let Some(text) = next {
            let draft = crate::drafts::Draft { thread: Some(1), text: text.into(), ..Default::default() };
            a.s.submit_followup_draft(1, draft, crate::state::FollowupBehavior::Queue);
        }
        a.ended();
        a
    }
}
