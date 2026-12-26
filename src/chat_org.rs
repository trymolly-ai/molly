//! Keeping the chat list tidy: choosing several chats at once (⌘-click, ⇧-click), settling
//! a chat that's done for now, snoozing one until later, and ⌘Z to take back the last of
//! these (or an archive or unpin).

use crate::clock::{self, Civil, Zone};
use crate::state::{ChatSort, Molly, Overlay};
use crate::thread::{Thread, ThreadStatus};

/// How many changes ⌘Z can walk back.
pub(crate) const MAX_UNDO: usize = 100;

/// A change to chats that can be taken back.
#[derive(Clone, Debug, PartialEq)]
pub enum Undo {
    /// Archived chats and whether each was pinned.
    Archive(Vec<(usize, bool)>),
    /// Settled (`true`) or brought back (`false`).
    Settle(Vec<ChatSectionBefore>, bool),
    Snooze(Vec<ChatSectionBefore>),
    Unpin(Vec<usize>),
    Followup(usize, usize, Box<crate::drafts::Draft>),
    /// A draft deleted from a chat's box, or saved from it to the board.
    Draft(Box<crate::drafts::TakenDraft>),
    /// Comments taken off a page.
    Comments(Box<crate::browser_notes::Taken>),
    /// A change taken out of a file in Changes.
    Discard(Box<crate::checkpoints::discard::Discarded>),
}

#[derive(Clone, Debug, PartialEq)]
pub struct ChatSectionBefore {
    id: usize,
    settled: bool,
    snoozed_until: Option<i64>,
}

impl From<&mut Thread> for ChatSectionBefore {
    fn from(t: &mut Thread) -> Self {
        Self { id: t.id, settled: t.settled, snoozed_until: t.snoozed_until }
    }
}

/// When a snoozed chat comes back.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SnoozeFor {
    Hour,
    ThreeHours,
    Evening,
    Tomorrow,
    NextWeek,
}

impl SnoozeFor {
    pub const ALL: [SnoozeFor; 5] =
        [SnoozeFor::Hour, SnoozeFor::ThreeHours, SnoozeFor::Evening, SnoozeFor::Tomorrow, SnoozeFor::NextWeek];

    pub fn label(self) -> &'static str {
        match self {
            SnoozeFor::Hour => "For an hour",
            SnoozeFor::ThreeHours => "For 3 hours",
            SnoozeFor::Evening => "Until this evening",
            SnoozeFor::Tomorrow => "Until tomorrow morning",
            SnoozeFor::NextWeek => "Until next week",
        }
    }

    pub fn key(self) -> &'static str {
        match self {
            SnoozeFor::Hour => "snooze-hour",
            SnoozeFor::ThreeHours => "snooze-3h",
            SnoozeFor::Evening => "snooze-evening",
            SnoozeFor::Tomorrow => "snooze-tomorrow",
            SnoozeFor::NextWeek => "snooze-next-week",
        }
    }

    /// The instant it names, from `now` in `zone`. This evening is 6 pm (or an hour from now
    /// once that's past), tomorrow and next week are 9 am, next week on Monday.
    pub fn until(self, now: i64, zone: &impl Zone) -> i64 {
        let c = zone.civil(now);
        let at = |day: i32, hour: u32| zone.time(Civil { day, hour, minute: 0, second: 0, ..c });
        match self {
            SnoozeFor::Hour => now + 3600,
            SnoozeFor::ThreeHours => now + 3 * 3600,
            SnoozeFor::Evening => {
                let six = at(c.day, 18);
                if six > now + 600 { six } else { now + 3600 }
            }
            SnoozeFor::Tomorrow => at(c.day + 1, 9),
            SnoozeFor::NextWeek => {
                let ahead = (8 - c.weekday as i32) % 7;
                at(c.day + if ahead == 0 { 7 } else { ahead }, 9)
            }
        }
    }
}

/// "in 45m", "in 3h", "in 2d": how long until a snoozed chat comes back.
pub fn wakes_in(at: i64, now: i64) -> String {
    let s = (at - now).max(0);
    if s < 3600 {
        format!("in {}m", (s / 60).max(1))
    } else if s < 86_400 {
        format!("in {}h", s / 3600)
    } else {
        format!("in {}d", s / 86_400)
    }
}

/// When `wakes_in` next says something else, or `None` in its last minute.
pub(crate) fn wakes_in_changes(at: i64, now: i64) -> Option<i64> {
    let s = (at - now).max(0);
    let unit = if s < 3600 {
        60
    } else if s < 86_400 {
        3600
    } else {
        86_400
    };
    (s >= 120).then(|| at - s / unit * unit + 1)
}

fn plural(n: usize) -> String {
    if n == 1 { "1 chat".into() } else { format!("{n} chats") }
}

/// The sidebar's lists, in the order they show.
pub struct ChatLists<'a> {
    /// Project membership stays the same when a turn starts or needs input.
    pub recent: Vec<&'a Thread>,
    pub snoozed: Vec<&'a Thread>,
    pub settled: Vec<&'a Thread>,
}

impl<'a> ChatLists<'a> {
    pub fn by_project(&self) -> std::collections::HashMap<Option<usize>, Vec<&'a Thread>> {
        let mut groups = std::collections::HashMap::<_, Vec<_>>::new();
        for &chat in &self.recent {
            groups.entry(chat.project).or_default().push(chat);
        }
        groups
    }
}

impl Molly {
    /// Recent (pinned first, then by the chosen sort), Snoozed
    /// (soonest first) and Settled (latest first); archived chats are in none.
    pub fn chat_lists(&self) -> ChatLists<'_> {
        // A subagent chat lives under its parent's row, so it is in none of the lists.
        let live = self.threads.iter().filter(|t| !t.archived && !self.is_nested(t));
        let mut recent: Vec<&Thread> = live
            .clone()
            .filter(|t| !t.settled && t.snoozed_until.is_none() && (!self.chat_pinned_only || t.pinned))
            .collect();
        recent.sort_by_key(|t| {
            std::cmp::Reverse((t.pinned, if self.chat_sort == ChatSort::NewestFirst { 0 } else { t.updated_at }, t.id))
        });
        let mut snoozed: Vec<&Thread> = live.clone().filter(|t| t.snoozed_until.is_some()).collect();
        snoozed.sort_by_key(|t| t.snoozed_until);
        let mut settled: Vec<&Thread> = live.filter(|t| t.settled && t.snoozed_until.is_none()).collect();
        settled.sort_by_key(|t| std::cmp::Reverse(t.updated_at));
        ChatLists { recent, snoozed, settled }
    }

    /// Whether `t` is a subagent chat shown under its parent: the parent is a live chat that
    /// is not itself a subagent chat.
    pub fn is_nested(&self, t: &Thread) -> bool {
        t.delegated_from
            .is_some_and(|p| self.threads.iter().any(|x| x.id == p && !x.archived && x.delegated_from.is_none()))
    }

    /// The live subagent chats under `parent`, pinned first and oldest first within each group.
    pub fn subagent_chats(&self, parent: usize) -> Vec<&Thread> {
        let mut kids: Vec<&Thread> = self
            .threads
            .iter()
            .filter(|t| !t.archived && t.delegated_from == Some(parent) && self.is_nested(t))
            .collect();
        kids.sort_by_key(|t| (!t.pinned, t.id));
        kids
    }

    /// Whether a chat's subagent chats show: asked for, or one of them is the open chat or
    /// needs an answer. While the chat itself is on screen its box asks that, so they stay shut.
    pub fn subagents_open(&self, parent: usize) -> bool {
        use crate::activity::Attention;
        self.expanded_chats.contains(&parent)
            || self.subagent_chats(parent).iter().any(|c| {
                (self.route == crate::state::Route::Chat && self.active_thread == Some(c.id))
                    || (c.attention() == Some(Attention::Input) && !self.chat_on_screen(parent))
            })
    }

    /// Every chat row in the order the sidebar shows them (open sections only).
    pub(crate) fn sidebar_order(&self) -> Vec<usize> {
        let l = self.chat_lists();
        let groups = l.by_project();
        let mut ids = Vec::new();
        let mut add = |chats: &[&Thread]| {
            for t in chats {
                ids.push(t.id);
                if self.subagents_open(t.id) {
                    ids.extend(self.subagent_chats(t.id).iter().map(|c| c.id));
                }
            }
        };
        for p in &self.projects {
            if !self.collapsed_projects.contains(&p.id) && self.renaming_project != Some(p.id) {
                add(groups.get(&Some(p.id)).map(Vec::as_slice).unwrap_or_default());
            }
        }
        add(groups.get(&None).map(Vec::as_slice).unwrap_or_default());
        if self.show_snoozed {
            add(&l.snoozed);
        }
        if self.show_settled {
            add(&l.settled);
        }
        ids
    }

    /// A click on a chat row: ⌘ adds or removes it from the selection, ⇧ selects the run
    /// from the last one clicked, and a plain click opens it and clears the selection.
    pub fn click_chat(&mut self, id: usize, mods: rune::Mods) {
        if mods.cmd || mods.ctrl {
            if self.selected_chats.is_empty()
                && let Some(open) = self
                    .active_thread
                    .filter(|a| *a != id && self.route == crate::state::Route::Chat && self.sidebar_order().contains(a))
            {
                self.selected_chats.insert(open);
            }
            if !self.selected_chats.remove(&id) {
                self.selected_chats.insert(id);
            }
            self.select_anchor = Some(id);
            return;
        }
        if mods.shift {
            let order = self.sidebar_order();
            let anchor = self.select_anchor.or(self.active_thread).unwrap_or(id);
            if let (Some(a), Some(b)) = (order.iter().position(|x| *x == anchor), order.iter().position(|x| *x == id)) {
                let (lo, hi) = (a.min(b), a.max(b));
                self.selected_chats = order[lo..=hi].iter().copied().collect();
                return;
            }
        }
        self.open_chat(id);
    }

    pub(crate) fn select_chat_key(&mut self, id: usize, ev: &rune::KeyEvent, tx: &mut rune::Tx) -> bool {
        use rune::Key;
        if ev.mods.alt || (cfg!(target_os = "macos") && ev.mods.ctrl) {
            return false;
        }
        if !ev.mods.shift && (matches!(&ev.key, Key::Text(text) if text == " ") || ev.is_command(' ')) {
            if !tx.key_repeat() {
                if !self.selected_chats.remove(&id) {
                    self.selected_chats.insert(id);
                }
                self.select_anchor = Some(id);
            }
            return true;
        }
        if ev.mods != (rune::Mods { shift: true, ..rune::Mods::default() }) || !matches!(ev.key, Key::Up | Key::Down) {
            return false;
        }
        let order = self.sidebar_order();
        let Some(at) = order.iter().position(|&row| row == id) else { return false };
        let next = if ev.key == Key::Up { at.saturating_sub(1) } else { (at + 1).min(order.len() - 1) };
        let anchor = self
            .select_anchor
            .filter(|anchor| self.selected_chats.contains(anchor) && self.selected_chats.contains(&id))
            .and_then(|anchor| order.iter().position(|&row| row == anchor))
            .unwrap_or(at);
        self.select_anchor = Some(order[anchor]);
        self.selected_chats = order[anchor.min(next)..=anchor.max(next)].iter().copied().collect();
        tx.focus(format!("thread-{}", order[next]), true);
        self.reveal_chat(order[next], tx);
        true
    }

    /// Every entry point follows the chat's project, including chats without a project.
    pub fn open_chat(&mut self, id: usize) {
        self.close_sidebar_drawer();
        self.backdrop_preview = None;
        let Some(t) = self.threads.iter_mut().find(|t| t.id == id) else { return };
        t.archived = false;
        let unread = std::mem::take(&mut t.unread);
        self.resume.answered = unread.then_some(id);
        // Its board says what came while nobody looked.
        if unread {
            self.boards.entry(Some(id)).or_default().read.get_or_insert(0);
        }
        let project = t.project;
        self.selected_chats.clear();
        self.select_anchor = Some(id);
        self.route = crate::state::Route::Chat;
        let before = self.active_thread;
        self.active_thread = Some(id);
        self.follow_panes(before, id);
        self.overlay = None;
        self.renaming_thread = None;
        if let Some(pid) = project {
            self.collapsed_projects.remove(&pid);
        }
        if project != self.active_project {
            self.select_project(project);
        }
        self.focus_composer_soon();
    }

    pub fn adjacent_chat(&mut self, previous: bool, tx: &mut rune::Tx) {
        let ids = self.sidebar_order();
        let at = ids.iter().position(|id| Some(*id) == self.active_thread);
        let Some(next) = crate::navigation::adjacent(at, ids.len(), !previous) else { return };
        let id = ids[next];
        self.open_chat(id);
        self.reveal_chat(id, tx);
    }

    /// Scrolls the sidebar to a chat's row, however far away that is.
    pub(crate) fn reveal_chat(&self, id: usize, tx: &mut rune::Tx) {
        // Far from what shows, a long list has only the row a chat is in, not the chat under it.
        let nested =
            self.threads.iter().find(|t| t.id == id).filter(|t| self.is_nested(t)).and_then(|t| t.delegated_from);
        let root = nested.unwrap_or(id);
        let tree = !self.subagent_chats(root).is_empty();
        if tree {
            tx.scroll_into_view(crate::sidebar::list_key(root, true));
        }
        tx.scroll_into_view(format!("thread-{id}"));
    }

    /// Starts a new chat from a message: the same project and agent, the history up to and
    /// including that message, and no session of its own - it begins fresh. Returns its id.
    pub fn fork_thread(&mut self, thread_id: usize, at: usize) -> Option<usize> {
        let source = self.threads.iter().position(|t| t.id == thread_id && !t.archived && at < t.items.len())?;
        let id = self.allocate_chat_id();
        let t = &self.threads[source];
        let project = t.project;
        let mut fork = Thread::new(id, format!("{} (fork)", t.title), project);
        fork.provider = t.provider.clone();
        fork.host = t.host.clone();
        // Its agent gets what was said with the first message.
        if !t.provider.is_empty() {
            fork.handoff_from = Some(self.thread_key(t));
        }
        fork.model = t.model.clone();
        fork.account = t.account.clone();
        fork.asks = Some(self.asks_in(t));
        // A worktree belongs to the chat it was made for: a fork works in the project folder.
        fork.cwd = if t.in_worktree() {
            project
                .and_then(|pid| self.projects.iter().find(|p| p.id == pid))
                .map(|p| p.path.clone())
                .or_else(|| rune::dirs::home().map(|h| h.to_string_lossy().into_owned()))
        } else {
            t.cwd.clone()
        };
        fork.copied_from = t.cwd.clone().zip(t.worktree_branch.clone()).or_else(|| t.copied_from.clone());
        fork.items = t.items[..=at].to_vec();
        self.threads.insert(0, fork);
        self.place_fork_in_split(thread_id, id);
        self.active_thread = Some(id);
        (self.begun, self.forked) = (Some((id, None)), true);
        self.route = crate::state::Route::Chat;
        self.overlay = None;
        self.focus_composer_soon();
        Some(id)
    }

    /// The chats an action on `id` applies to: the whole selection when `id` is in it.
    pub fn chat_targets(&self, id: usize) -> Vec<usize> {
        if self.selected_chats.len() > 1 && self.selected_chats.contains(&id) {
            self.selected_chats.iter().copied().collect()
        } else {
            vec![id]
        }
    }

    pub(crate) fn remember_undo(&mut self, undo: Undo) {
        self.undo_stack.push(undo);
        if self.undo_stack.len() > MAX_UNDO
            && let Some(draft) = self.undo_stack.remove(0).draft()
        {
            for path in draft.image_paths() {
                self.discard_unused_image(&path);
            }
        }
    }

    pub(crate) fn push_undo(&mut self, undo: Undo, message: String) {
        self.remember_undo(undo);
        self.notify_undo(message);
    }

    fn done_with_selection(&mut self) {
        self.selected_chats.clear();
        self.overlay = None;
    }

    /// Whether a chat's agent is mid-turn (or getting its folder ready for one), so archiving
    /// it would stop that turn.
    pub fn chat_busy(&self, id: usize) -> bool {
        self.threads
            .iter()
            .find(|t| t.id == id)
            .is_some_and(|t| t.status != ThreadStatus::Idle || t.preparing.is_some())
    }

    /// Archive, from a menu: asks first when Settings › Chats › Ask before says so,
    /// and always when one of the chats is working, since archiving stops its turn.
    pub fn request_archive(&mut self, ids: Vec<usize>) {
        if ids.is_empty() {
            return;
        }
        if self.settings.confirm_archive || ids.iter().any(|&id| self.chat_busy(id)) {
            self.archive_pending = ids;
            self.overlay = Some(Overlay::ConfirmArchive);
        } else {
            self.archive_chats(&ids);
        }
    }

    /// The confirmation's Archive button.
    pub fn confirm_archive(&mut self) {
        let ids = std::mem::take(&mut self.archive_pending);
        self.overlay = None;
        self.archive_chats(&ids);
    }

    pub fn archive_chats(&mut self, ids: &[usize]) {
        // Parking a worktree can say something more important (it was kept): that toast
        // stays, and ⌘Z still undoes the archive.
        self.toast = None;
        // The open chat makes way for the row below it in the sidebar (else the one above).
        let replacing = self.active_thread.is_some_and(|a| ids.contains(&a));
        let next = self.active_thread.filter(|a| ids.contains(a)).map(|a| {
            let order = self.sidebar_order();
            let at = order.iter().position(|id| *id == a);
            let stays = |id: &&usize| !ids.contains(id);
            match at {
                Some(at) => {
                    order[at + 1..].iter().find(stays).or_else(|| order[..at].iter().rev().find(stays)).copied()
                }
                None => order.iter().find(stays).copied(),
            }
        });
        let mut done = Vec::new();
        let mut last = String::new();
        for &id in ids {
            let pinned = self.threads.iter().find(|t| t.id == id).is_some_and(|t| t.pinned);
            if let Some(title) = self.archive_quietly(id) {
                done.push((id, pinned));
                last = title;
            }
        }
        if let Some(next) = next {
            self.active_thread = next;
        }
        if replacing && let Some(t) = self.current_thread() {
            let project = t.project;
            if project != self.active_project {
                self.select_project(project);
            }
        }
        self.done_with_selection();
        let message = match done.len() {
            0 => return,
            1 => format!("Archived “{}”", crate::overlays::toast::short_title(&last)),
            n => format!("Archived {}", plural(n)),
        };
        if self.toast.is_some() {
            self.remember_undo(Undo::Archive(done));
        } else {
            self.push_undo(Undo::Archive(done), message);
        }
    }

    /// Settles chats (out of Recent, under Settled) or brings them back.
    pub fn settle_chats(&mut self, ids: &[usize], settle: bool) {
        let mut done = Vec::new();
        for t in self.threads.iter_mut().filter(|t| ids.contains(&t.id) && t.settled != settle) {
            done.push(ChatSectionBefore::from(&mut *t));
            t.settled = settle;
            if settle {
                t.snoozed_until = None;
            }
        }
        self.done_with_selection();
        if done.is_empty() {
            return;
        }
        let message = format!("{} {}", if settle { "Settled" } else { "Brought back" }, plural(done.len()));
        self.push_undo(Undo::Settle(done, settle), message);
    }

    pub fn snooze_chats(&mut self, ids: &[usize], until: i64) {
        let mut done = Vec::new();
        for t in self.threads.iter_mut().filter(|t| ids.contains(&t.id)) {
            done.push(ChatSectionBefore::from(&mut *t));
            t.snoozed_until = Some(until);
            t.settled = false;
        }
        if self.active_thread.is_some_and(|a| ids.contains(&a)) {
            self.active_thread = None;
        }
        self.done_with_selection();
        if done.is_empty() {
            return;
        }
        let message = format!("Snoozed {} {}", plural(done.len()), wakes_in(until, clock::now()));
        self.push_undo(Undo::Snooze(done), message);
    }

    /// Brings snoozed chats back now.
    pub fn wake_chats(&mut self, ids: &[usize]) {
        for t in self.threads.iter_mut().filter(|t| ids.contains(&t.id)) {
            t.snoozed_until = None;
        }
        self.done_with_selection();
    }

    pub fn pin_chats(&mut self, ids: &[usize], pin: bool) {
        let mut done = Vec::new();
        for t in self.threads.iter_mut().filter(|t| ids.contains(&t.id) && t.pinned != pin) {
            t.pinned = pin;
            done.push(t.id);
        }
        self.done_with_selection();
        match (pin, done.len()) {
            (_, 0) => {}
            (true, n) => self.say(format!("Pinned {}", plural(n))),
            // The pin goes in plain sight and Pin puts it back, so ⌘Z is enough.
            (false, n) => {
                self.remember_undo(Undo::Unpin(done));
                // An Undo still showing would now take back this instead of what it names.
                if self.toast.as_ref().is_some_and(|t| t.undo) {
                    self.toast = None;
                }
                self.say(format!("Unpinned {}", plural(n)));
            }
        }
    }

    pub fn mark_chats_unread(&mut self, ids: &[usize]) {
        let on_screen = self.active_thread.filter(|_| self.route == crate::state::Route::Chat);
        for t in self.threads.iter_mut().filter(|t| ids.contains(&t.id) && Some(t.id) != on_screen) {
            t.unread = true;
        }
        self.done_with_selection();
    }

    /// Takes back the last undoable change; false when there's none.
    pub fn undo_last(&mut self) -> bool {
        let Some(undo) = self.undo_stack.pop() else {
            return false;
        };
        if self.toast.as_ref().is_some_and(|t| t.undo) {
            self.toast = None;
        }
        let message = match undo {
            Undo::Followup(id, index, draft) => {
                let Some(t) = self.threads.iter_mut().find(|t| t.id == id) else {
                    for path in draft.image_paths() {
                        self.discard_unused_image(&path);
                    }
                    self.notify("Can’t restore the message because its chat was deleted.");
                    return true;
                };
                // Undo restores text and attachments. It never authorizes an agent turn.
                t.followups.insert(index.min(t.followups.len()), *draft);
                t.queue_access = None;
                t.queue_later = None;
                t.panel = Some(crate::thread::RunPanel::Queue);
                t.touch();
                let message = format!("Put back in “{}”, not sent", crate::overlays::toast::short_title(&t.title));
                if !self.chat_on_screen(id) {
                    self.notify_activity(message);
                    return true;
                }
                message
            }
            Undo::Draft(taken) => {
                self.put_draft_back(*taken);
                return true;
            }
            Undo::Discard(back) => {
                self.bring_back(*back);
                return true;
            }
            Undo::Comments(taken) => self.restore_page_notes(*taken),
            Undo::Archive(chats) => {
                for &(id, pinned) in &chats {
                    if let Some(t) = self.threads.iter_mut().find(|t| t.id == id) {
                        t.archived = false;
                        t.pinned = pinned;
                    }
                    self.restore_worktree(id);
                }
                format!("Undid archive of {}", plural(chats.len()))
            }
            Undo::Settle(chats, settled) => {
                self.restore_chat_sections(&chats);
                format!("Undid {} of {}", if settled { "settle" } else { "bring back" }, plural(chats.len()))
            }
            Undo::Snooze(chats) => {
                self.restore_chat_sections(&chats);
                format!("Undid snooze of {}", plural(chats.len()))
            }
            Undo::Unpin(ids) => {
                for t in self.threads.iter_mut().filter(|t| ids.contains(&t.id)) {
                    t.pinned = true;
                }
                format!("Undid unpin of {}", plural(ids.len()))
            }
        };
        self.say(message);
        true
    }

    fn restore_chat_sections(&mut self, chats: &[ChatSectionBefore]) {
        for before in chats {
            if let Some(t) = self.threads.iter_mut().find(|t| t.id == before.id) {
                t.settled = before.settled;
                t.snoozed_until = before.snoozed_until;
            }
        }
    }

    /// Brings back snoozed chats whose time came, as unread; whether any did.
    pub fn wake_due(&mut self, now: i64) -> bool {
        let mut woke = false;
        for t in self.threads.iter_mut().filter(|t| t.snoozed_until.is_some_and(|at| at <= now)) {
            t.snoozed_until = None;
            t.unread = true;
            woke = true;
        }
        woke
    }

    /// When the next snoozed chat comes back.
    pub fn next_wake(&self) -> Option<i64> {
        self.threads.iter().filter(|t| !t.archived).filter_map(|t| t.snoozed_until).min()
    }

    /// Using a chat again brings it out of Settled and Snoozed.
    pub fn unsettle(&mut self, id: usize) {
        if let Some(t) = self.threads.iter_mut().find(|t| t.id == id) {
            t.settled = false;
            t.snoozed_until = None;
        }
    }
}

/// A sidebar with two chats selected, one snoozed and one settled, for `--scene chat-org`.
pub fn scene(s: &mut Molly) {
    use crate::thread::{Item, Thread};
    let now = crate::thread::now_secs() as i64;
    let titles = [
        "Fix the login redirect",
        "Add dark mode to settings",
        "Speed up the test suite",
        "Write the release notes",
        "Clean up old worktrees",
    ];
    for (i, title) in titles.iter().enumerate() {
        let id = i + 1;
        let mut t = Thread::new(id, (*title).into(), None);
        t.push(Item::User { text: (*title).into(), attachments: Vec::new(), context: Vec::new(), checkpoint: None });
        t.updated_at = (now as u64).saturating_sub(600 * id as u64);
        s.threads.push(t);
    }
    s.threads[3].snoozed_until = Some(now + 3 * 3600);
    s.threads[4].settled = true;
    s.selected_chats.extend([1, 2]);
    s.show_snoozed = true;
    s.show_settled = true;
    s.next_thread_id = titles.len() + 1;
}

/// A sidebar of parents with subagent chats (one running, one unread), for `--scene sidebar`.
/// The sidebar fixture with a chat's right-click menu open near the window's foot.
pub fn row_menu_scene(s: &mut Molly) {
    sidebar_scene(s);
    if let Some(id) = s.threads.iter().find(|t| s.chat_folder_path(t.id).is_some()).map(|t| t.id) {
        s.menu_at = (180.0, 250.0);
        s.overlay = Some(crate::state::Overlay::RowMenu(crate::row_actions::RowTarget::Chat(id)));
    }
}

pub fn sidebar_scene(s: &mut Molly) {
    use crate::thread::{Item, Thread};
    let now = crate::thread::now_secs();
    // A project with a logo of its own, so the badge shows it.
    let dir = std::env::temp_dir().join("molly-scene-sidebar");
    let _ = std::fs::create_dir_all(&dir);
    let logo = dir.join("logo.svg");
    let _ = std::fs::write(
        &logo,
        r##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 32 32"><rect width="32" height="32" rx="7" fill="#2f6df6"/><path d="M8 22V10l8 8 8-8v12" fill="none" stroke="#fff" stroke-width="3" stroke-linejoin="round" stroke-linecap="round"/></svg>"##,
    );
    s.projects.push(crate::state::Project { id: 1, name: "Molly".into(), path: dir.to_string_lossy().into_owned() });
    s.project_icons.insert(1, Some(logo.to_string_lossy().into_owned()));
    s.project_icon_asked.insert(1);
    s.project_icon_ready.insert(1);
    s.project_branches.insert(1, "main".into());
    s.project_icon_images.insert(1, s.images.file_scaled(&logo, crate::theme::BADGE, 2.0));
    let rows: [(usize, &str, Option<usize>, u64); 7] = [
        (1, "Fix the login redirect", None, 120),
        (2, "Read the auth module", Some(1), 100),
        (3, "Check the session tests", Some(1), 60),
        (4, "Add dark mode to settings", None, 900),
        (5, "Speed up the test suite", None, 3600),
        (6, "Write the release notes", None, 7200),
        (7, "Compare three icon sets", Some(5), 80),
    ];
    for (id, title, parent, ago) in rows {
        let mut t = Thread::new(id, title.into(), Some(1));
        t.push(Item::User { text: title.into(), attachments: Vec::new(), context: Vec::new(), checkpoint: None });
        t.updated_at = now.saturating_sub(ago);
        t.delegated_from = parent;
        t.provider = ["claude", "claude", "codex", "opencode", "cursor", "pi", "claude"][id - 1].into();
        s.threads.push(t);
    }
    s.threads[2].unread = true;
    s.threads[6].status = ThreadStatus::Working;
    s.threads[6].turn_since = Some(now as i64 - 95);
    s.expanded_chats.insert(1);
    s.active_thread = Some(1);
    s.next_thread_id = 8;
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::tests::hermetic;
    use crate::thread::Thread;
    use std::collections::BTreeSet;

    fn ids(set: &BTreeSet<usize>) -> Vec<usize> {
        set.iter().copied().collect()
    }

    /// A fixed zone: UTC.
    struct Utc;
    impl Zone for Utc {
        fn civil(&self, t: i64) -> Civil {
            let days = t.div_euclid(86_400);
            let secs = t.rem_euclid(86_400);
            // 1970-01-01 was a Thursday; only day-of-month arithmetic within a month is used here.
            Civil {
                year: 2026,
                month: 12,
                day: 1 + (days - 20_788) as i32,
                hour: (secs / 3600) as u32,
                minute: 0,
                second: 0,
                weekday: ((days + 4) % 7) as u32,
            }
        }
        fn time(&self, c: Civil) -> i64 {
            (20_788 + (c.day - 1) as i64) * 86_400 + c.hour as i64 * 3600 + c.minute as i64 * 60
        }
    }

    #[test]
    fn snooze_times_land_where_they_say() {
        // Wednesday 9 December 2026, 14:00 UTC.
        let now = (20_788 + 8) * 86_400 + 14 * 3600;
        assert_eq!(Utc.civil(now).weekday, 3);
        assert_eq!(SnoozeFor::Hour.until(now, &Utc), now + 3600);
        assert_eq!(SnoozeFor::Evening.until(now, &Utc), now + 4 * 3600);
        assert_eq!(SnoozeFor::Tomorrow.until(now, &Utc), now + 19 * 3600);
        assert_eq!(SnoozeFor::NextWeek.until(now, &Utc), (20_788 + 13) * 86_400 + 9 * 3600, "Monday the 14th, 9 am");
        let late = (20_788 + 8) * 86_400 + 20 * 3600;
        assert_eq!(SnoozeFor::Evening.until(late, &Utc), late + 3600, "past six, an hour from now");
        assert_eq!(wakes_in(now + 90 * 60, now), "in 1h");
    }

    fn three() -> Molly {
        let mut s = hermetic();
        for id in 1..=3 {
            let mut t = Thread::new(id, format!("Chat {id}"), None);
            t.updated_at = 100 - id as u64;
            s.threads.push(t);
        }
        s
    }

    #[test]
    fn chats_select_with_cmd_and_shift_then_act_together() {
        let mut s = three();
        s.click_chat(1, rune::Mods::default());
        assert_eq!(s.active_thread, Some(1));
        s.click_chat(3, rune::Mods { shift: true, ..Default::default() });
        assert_eq!(ids(&s.selected_chats), [1, 2, 3]);
        s.click_chat(2, rune::Mods { cmd: true, ..Default::default() });
        assert_eq!(ids(&s.selected_chats), [1, 3]);
        assert_eq!(s.chat_targets(3), [1, 3]);
        assert_eq!(s.chat_targets(2), [2], "a chat outside the selection acts alone");

        s.settle_chats(&s.chat_targets(1), true);
        assert!(s.selected_chats.is_empty());
        let l = s.chat_lists();
        assert_eq!((l.recent.len(), l.settled.len()), (1, 2));
        assert_eq!(s.toast.as_ref().map(|t| (t.message.as_str(), t.undo)), Some(("Settled 2 chats", true)));
        assert!(s.undo_last());
        assert_eq!(s.chat_lists().settled.len(), 0);
        assert!(!s.undo_last(), "nothing left to undo");
    }

    #[test]
    fn archiving_the_active_chat_switches_the_workspace_to_its_replacement() {
        let mut s = three();
        s.projects.push(crate::state::Project { id: 1, name: "First".into(), path: "/first".into() });
        s.projects.push(crate::state::Project { id: 2, name: "Second".into(), path: "/second".into() });
        s.threads[0].project = Some(1);
        s.threads[1].project = Some(2);
        s.open_chat(1);
        assert_eq!(s.workspace_root().as_deref(), Some("/first"));
        s.archive_chats(&[1]);
        assert_eq!(s.active_thread, Some(2));
        assert_eq!(s.workspace_root().as_deref(), Some("/second"));
    }

    #[test]
    fn undo_restores_the_chat_section_before_settling_or_snoozing() {
        let mut s = three();
        s.snooze_chats(&[1], 1_000);
        s.settle_chats(&[1], true);
        assert!(s.undo_last());
        let snoozed = (s.threads[0].settled, s.threads[0].snoozed_until);

        s.settle_chats(&[2], true);
        s.snooze_chats(&[2], 1_000);
        assert!(s.undo_last());
        let settled = (s.threads[1].settled, s.threads[1].snoozed_until);
        assert_eq!((snoozed, settled), ((false, Some(1_000)), (true, None)));
    }

    #[test]
    fn pinned_children_sort_first_without_leaving_their_parent() {
        let mut s = three();
        s.threads[1].delegated_from = Some(1);
        s.threads[2].delegated_from = Some(1);
        let order = |s: &Molly| s.subagent_chats(1).iter().map(|t| t.id).collect::<Vec<_>>();
        assert_eq!(order(&s), [2, 3]);
        s.pin_chats(&[3], true);
        assert_eq!(order(&s), [3, 2]);
        s.pin_chats(&[2], true);
        assert_eq!(order(&s), [2, 3]);
        s.pin_chats(&[2], false);
        assert_eq!(order(&s), [3, 2]);
        assert_eq!(s.chat_lists().recent.iter().map(|t| t.id).collect::<Vec<_>>(), [1]);
    }

    #[test]
    fn archive_snooze_and_unpin_undo_and_snoozes_wake_unread() {
        let mut s = three();
        s.threads[0].pinned = true;
        s.archive_chats(&[1, 2]);
        assert!(s.threads[0].archived && s.threads[1].archived);
        assert_eq!(s.toast.as_ref().map(|t| t.message.as_str()), Some("Archived 2 chats"));
        s.undo_last();
        assert!(!s.threads[0].archived && s.threads[0].pinned, "archive undone, pin kept");

        s.snooze_chats(&[3], 1_000);
        assert_eq!(s.chat_lists().snoozed.len(), 1);
        assert_eq!(s.next_wake(), Some(1_000));
        assert!(!s.wake_due(999));
        assert!(s.wake_due(1_000));
        assert!(s.threads[2].unread && s.threads[2].snoozed_until.is_none());

        s.pin_chats(&[1], false);
        assert!(!s.threads[0].pinned);
        s.undo_last();
        assert!(s.threads[0].pinned);
    }
}
