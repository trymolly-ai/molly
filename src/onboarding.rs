//! Molly's first run. A painted shore fills the window, then the chat card slides in over it and
//! asks for what a first chat is better with and Molly can't tell by itself: an agent, for someone
//! with none that is ready, and the folders the person's agents already work in, if there are any.
//! Every step has a working answer already, so Return alone goes all the way through. Everything
//! else has a default, and a place of its own in the app to change it.
//! The card is the chat's own (`shell.rs`), and finishing brings New chat in behind the words
//! "Welcome to Molly" (`arrival.rs`).
//!
//! Settings > General opens it again. That run starts from what is set now and resets nothing.

pub(crate) mod arrival;
mod art;
mod folders;
mod install;
mod lead;
pub mod scenes;
pub(crate) mod sheet;
#[cfg(test)]
mod tests;
pub(crate) mod view;

use rune::{Key, KeyEvent, Tx};
use serde::{Deserialize, Deserializer, Serialize};

use crate::pages::welcome::{AgentState, auth_commands};
use crate::state::{Molly, Overlay, ProviderInfo, Route, SettingsSection};

pub(crate) use install::Stage;
pub use view::build;

pub(crate) const AGENTS_TITLE: &str = "onboarding-title-agents";

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize)]
pub enum Step {
    Welcome,
    Agents,
    Projects,
}

impl Step {
    const ALL: [Step; 3] = [Step::Welcome, Step::Agents, Step::Projects];

    fn name(self) -> &'static str {
        match self {
            Step::Welcome => "Welcome",
            Step::Agents => "Agents",
            Step::Projects => "Projects",
        }
    }

    /// Its title, where focus goes as it opens: the next Tab is then its first choice.
    fn title_key(self) -> &'static str {
        match self {
            Step::Welcome => "welcome-line",
            Step::Agents => AGENTS_TITLE,
            Step::Projects => "onboarding-title-projects",
        }
    }
}

/// The saved step. A name this version doesn't know counts as finished, and never costs the
/// workspace it is saved in.
pub fn saved<'de, D: Deserializer<'de>>(d: D) -> Result<Option<Step>, D::Error> {
    let name = Option::<String>::deserialize(d)?;
    Ok(name.and_then(|name| Step::ALL.into_iter().find(|step| format!("{step:?}") == name)))
}

/// An agent's own sign-in, running in a terminal of its own.
struct Login {
    agent: &'static str,
    terminal: u64,
    /// When it began, by the clock of the frames.
    since: Option<f64>,
    /// It has gone on for a while, so its page may never have opened.
    late: bool,
}

/// How long a sign-in has before its row says where else its page is, in seconds.
const LATE: f64 = 20.0;
const LATE_WAKE: rune::WakeKey = rune::WakeKey::new(0x5c4e_7a32);
/// What the row says then, before and after its terminal is opened. No longer than it has room for,
/// so nothing moves.
const NO_PAGE: &str = "No page? Its address is in the terminal";
const OPEN_PAGE: &str =
    if cfg!(target_os = "macos") { "⌘-click the address to open it" } else { "Ctrl-click the address to open it" };

#[derive(Default)]
pub struct Onboarding {
    step: Option<Step>,
    /// Opened again later: nothing is saved about where it is.
    again: bool,
    /// The last move went back, so the steps slide the other way.
    back: bool,
    /// The words are on screen. The first frame of a launch has none, so they can come in.
    shown: bool,
    login: Option<Login>,
    /// The agent whose sign-in just ended, until its status command has answered.
    signed: Option<&'static str>,
    /// The agent whose sign-in ended without one.
    unfinished: Option<&'static str>,
    installs: Vec<install::Install>,
    /// The sign-in's or install's terminal that shows under the agents, for a code to paste or an
    /// error to read.
    terminal: Option<u64>,
    more_agents: bool,
    /// The one agent setup leads with (`lead.rs`) gave way to the list of all of them.
    others: bool,
    /// Its install was asked for here, so what it was for goes on by itself once it's ready.
    leading: bool,
    /// Welcome's key was pressed while Molly was still finding out which agents are here.
    waiting: bool,
    /// The agents were shown, so they are what is behind Projects.
    met_agents: bool,
    /// When a press last put other keys on screen, for the second press of a double one.
    stepped: Option<std::time::Instant>,
    /// The folders Projects lists beside the projects themselves. Each was seen to be there.
    recents: Option<Vec<folders::Recent>>,
    /// Everywhere the agents worked, newest first, to fill that list from.
    worked_in: Option<Vec<folders::Recent>>,
    /// Folders that are known not to be there any more. A project in one isn't listed.
    gone: std::collections::HashSet<String>,
    /// A look at folders is on its way, and whether another is wanted after it.
    looking: Option<bool>,
    /// The places macOS asks about were looked at too, so the list no longer starts over.
    looked: bool,
    /// The chats Claude Code and Codex have here (`bring_in/`), and whether they were asked for.
    chats: Option<crate::bring_in::Found>,
    finding_chats: bool,
    /// The folders with recent chats were chosen, or the person had chosen by then.
    chose: bool,
    /// Projects from before it opened again, which it never takes away.
    kept: Vec<usize>,
    /// The project that was open then.
    opened_in: Option<usize>,
    /// What the agents' list last showed, so a change that arrives by itself moves too.
    listed: u64,
    art: art::Art,
    /// The way from the last step to the app, while it lasts.
    arrival: Option<arrival::Arrival>,
    /// New chat's own background, held so it's there when that opens.
    ahead: Option<rune::Image>,
}

impl Onboarding {
    pub fn is_open(&self) -> bool {
        self.step.is_some()
    }

    /// The step on screen.
    pub fn step(&self) -> Option<Step> {
        self.step
    }
}

impl Molly {
    /// Opens the first run at the step it was left on. Only a launch with nothing saved, or one
    /// that was quit halfway, gets here (`restore_workspace`).
    pub(crate) fn resume_onboarding(&mut self) {
        let Some(step) = self.settings.onboarding else { return };
        self.open_onboarding(step, false);
        if self.profile_name.text.trim().is_empty() {
            self.spawn_job(|| {
                let name = folders::account_name();
                Box::new(move |s: &mut Molly| {
                    if let Some(name) = name.filter(|_| s.onboarding.is_open() && s.profile_name.text.is_empty()) {
                        s.profile_name = rune::TextEdit::new(name);
                    }
                })
            });
        }
    }

    /// Goes through it again, from Settings.
    pub fn replay_onboarding(&mut self) {
        self.overlay = None;
        self.open_onboarding(Step::Agents, true);
        self.onboarding.shown = true;
        self.say("Set up Molly");
    }

    fn open_onboarding(&mut self, step: Step, again: bool) {
        let kept = if again { self.projects.iter().map(|p| p.id).collect() } else { Vec::new() };
        // A sign-in or an install left running when it closed is still this one's.
        let was = std::mem::take(&mut self.onboarding);
        self.onboarding = Onboarding {
            step: Some(step),
            again,
            kept,
            opened_in: self.active_project,
            login: was.login,
            signed: was.signed,
            installs: was.installs,
            ..Default::default()
        };
        // New chat says when it has drawn its background again (`tick_onboarding`).
        *self.backdrop_drawn.borrow_mut() = None;
        self.onboarding.art.place(step);
        self.arrive_at_step(step);
    }

    fn go_to_step(&mut self, step: Step) {
        let Some(from) = self.onboarding.step else { return };
        if from == Step::Agents {
            self.settle_default_agent();
        }
        // News of the step it leaves would cover the keys of the next.
        self.toast.take_if(|toast| !toast.undo && toast.open_chat.is_none() && toast.offer.is_none());
        self.onboarding.back = step < from;
        self.onboarding.leading = false;
        self.onboarding.stepped = Some(std::time::Instant::now());
        self.onboarding.step = Some(step);
        self.onboarding.art.aim(step);
        self.arrive_at_step(step);
        self.say(step.name());
    }

    fn arrive_at_step(&mut self, step: Step) {
        if !self.onboarding.again {
            self.settings.onboarding = Some(step);
        }
        self.onboarding.met_agents |= step == Step::Agents;
        self.pending_focus = Some(step.title_key());
        // Read ahead, so it's known by then whether there is anything to ask, and Projects opens
        // with them there.
        if self.onboarding.recents.is_none() {
            self.find_recent_folders();
        }
        if !self.onboarding.finding_chats {
            self.onboarding.finding_chats = true;
            self.find_chats(false, |s, found| {
                if s.onboarding.is_open() {
                    s.onboarding.chats = Some(found);
                    s.choose_recent_folders();
                }
            });
        }
        self.look_at_folders();
        self.choose_recent_folders();
    }

    fn next_step(&mut self) {
        // Nobody with an agent is asked to install one because Molly hasn't looked yet. It takes a
        // moment, and pressing once more goes on without the answer.
        if self.onboarding.step == Some(Step::Welcome) && self.agent_watch.launching {
            if self.doubled() {
                return;
            }
            if !std::mem::replace(&mut self.onboarding.waiting, true) {
                self.onboarding.stepped = Some(std::time::Instant::now());
                return;
            }
        }
        self.onboarding.waiting = false;
        match self.step_after() {
            Some(step) => self.go_to_step(step),
            None if self.onboarding.is_open() => self.finish_onboarding(),
            None => {}
        }
    }

    /// The next step that has something to ask.
    fn step_after(&self) -> Option<Step> {
        let step = self.onboarding.step?;
        Step::ALL.into_iter().find(|&next| next > step && self.step_asks(next))
    }

    /// With an agent that is ready there is nothing to ask about them: new chats start with it, and
    /// the box has the others. With no folder to pick up there is nothing to ask about projects.
    fn step_asks(&self, step: Step) -> bool {
        let ob = &self.onboarding;
        match step {
            Step::Welcome => false,
            Step::Agents => !self.providers.iter().any(|p| self.may_take_one(p)),
            Step::Projects => {
                let new = |r: &folders::Recent| !ob.gone.contains(&r.path) && !self.kept_folder(&r.path);
                ob.worked_in.as_ref().is_none_or(|found| found.iter().any(new)) || ob.recents.iter().flatten().any(new)
            }
        }
    }

    /// The key on screen ends setup.
    fn at_last_step(&self) -> bool {
        self.onboarding.is_open() && self.step_after().is_none()
    }

    /// A project from before setup opened again. It stays as it is, so there's nothing to ask about it.
    fn kept_folder(&self, path: &str) -> bool {
        self.projects.iter().any(|p| p.path == path && self.onboarding.kept.contains(&p.id))
    }

    fn previous_step(&mut self) {
        match self.onboarding.step {
            Some(Step::Projects) if self.onboarding.met_agents => self.go_to_step(Step::Agents),
            Some(Step::Projects) => self.go_to_step(Step::Welcome),
            Some(Step::Agents) if self.onboarding.again => self.close_onboarding(),
            Some(Step::Agents) => self.go_to_step(Step::Welcome),
            // The first run has nothing behind it.
            _ => {}
        }
    }

    /// The last step's key: the words, then a new chat.
    fn finish_onboarding(&mut self) {
        let art = self.end_onboarding();
        self.start_new_chat();
        self.open_arrival(art);
    }

    /// Ends it at any step, with whatever is set by now, straight into a new chat. Opened again, it
    /// gives back the page it was opened from.
    pub(crate) fn close_onboarding(&mut self) {
        let again = self.onboarding.again;
        self.end_onboarding();
        match self.route {
            _ if !again => self.start_new_chat(),
            Route::Settings(SettingsSection::General) => {
                self.pending_focus = Some(crate::pages::settings::SETUP_KEY);
            }
            Route::Chat => self.focus_composer_soon(),
            _ => {}
        }
        if !self.backdrop_shown() {
            self.onboarding.ahead = None;
        }
    }

    fn end_onboarding(&mut self) -> art::Art {
        let again = self.onboarding.again;
        self.settle_default_agent();
        self.settings.onboarding = None;
        let first = self.step_projects().find(|p| self.project_away(p.id).is_none()).map(|p| p.id);
        if !again
            && self.active_project.is_none()
            && let Some(id) = first
        {
            self.select_project(Some(id));
        }
        self.pending_focus = None;
        // Only with the choice seen.
        if self.onboarding.step == Some(Step::Projects) {
            self.copy_chats(self.step_chats().cloned().collect());
        }
        let failed: Vec<_> = self
            .onboarding
            .installs
            .iter()
            .filter(|i| matches!(i.stage, install::Stage::Failed(_)))
            .map(|i| i.agent)
            .collect();
        for id in failed {
            self.end_install(id);
        }
        // A sign-in in the browser and an install go on, and New chat's background is let go once
        // that has drawn it.
        let was = std::mem::take(&mut self.onboarding);
        self.onboarding = Onboarding {
            ahead: was.ahead,
            login: was.login,
            signed: was.signed,
            installs: was.installs,
            ..Onboarding::default()
        };
        was.art
    }

    // ── Agents ──

    /// Agents that can run a chat now, or will sign in with their first message.
    fn usable_agent(&self, p: &ProviderInfo) -> bool {
        match self.agent_state(p) {
            AgentState::Ready => true,
            AgentState::SignedOut => auth_commands(p.id).is_none(),
            _ => false,
        }
    }

    /// The agent new chats are set to start with, whether or not it can right now.
    fn chosen_agent(&self) -> Option<&'static str> {
        let saved = self.selected_model.as_ref().and(self.selected_model_provider.as_deref());
        saved.and_then(|id| self.providers.iter().find(|p| p.id == id)).map(|p| p.id).or_else(|| self.starting_agent())
    }

    /// The agent a new chat can start with: the one chosen, else the first that can.
    fn starting_agent(&self) -> Option<&'static str> {
        let usable = |id: &str| self.providers.iter().any(|p| p.id == id && self.usable_agent(p));
        self.default_model()
            .map(|m| m.provider)
            .filter(|id| usable(id))
            .or_else(|| self.providers.iter().find(|p| self.usable_agent(p)).map(|p| p.id))
    }

    fn start_chats_with(&mut self, id: &'static str) {
        if self.selected_model.is_some() && self.chosen_agent() == Some(id) {
            return;
        }
        let Some(model) = self.models.iter().find(|m| m.provider == id && m.auto).map(|m| m.id.clone()) else { return };
        self.set_default_model(id, &model);
    }

    /// New chats open with an agent chosen, not a picker that asks for one. A model chosen before
    /// stays, even while its agent is signed out.
    fn settle_default_agent(&mut self) {
        if self.selected_model.is_some() {
            return;
        }
        if let Some(id) = self.starting_agent() {
            self.start_chats_with(id);
        }
    }

    fn sign_in_at_step(&mut self, id: &'static str) {
        self.cancel_step_login();
        self.onboarding.unfinished = None;
        let (Some((_, login)), Some(bin)) = (auth_commands(id), self.provider_bin(id)) else { return };
        // It runs as the account in use, and ends when the sign-in does.
        let mut set: Vec<(String, String)> = self
            .active_account(id)
            .map_or_else(Vec::new, |account| crate::accounts::env_for(id, &account.dir))
            .into_iter()
            .map(|(k, v)| (k.to_owned(), v))
            .collect();
        set.push(("PATH".to_owned(), crate::pages::welcome::probe_path(&bin).to_string_lossy().into_owned()));
        let program = crate::accounts::login_command(&[], &set, &bin, login, cfg!(windows));
        match self.open_home_terminal(program) {
            Some(terminal) => {
                self.onboarding.login = Some(Login { agent: id, terminal, since: None, late: false });
                self.say(format!("Finish signing in to {} in your browser", crate::agent::provider_name(id)));
            }
            None => self.onboarding.unfinished = Some(id),
        }
    }

    fn cancel_step_login(&mut self) {
        if let Some(login) = self.onboarding.login.take() {
            self.close_terminal(login.terminal);
        }
    }

    /// A terminal ended. The agent's own status command says whether it is signed in now.
    pub(crate) fn finish_step_login(&mut self, terminal: u64, success: bool) {
        self.finish_install(terminal);
        let Some(login) = self.onboarding.login.take_if(|login| login.terminal == terminal) else { return };
        self.close_terminal(terminal);
        // A check already on its way may have read the account from before this.
        if crate::pages::welcome::probed_over_acp(login.agent) {
            self.forget_asking(login.agent);
        }
        let auth = self.agent_auth.entry(login.agent).or_default();
        auth.checking = false;
        if success {
            auth.signed_in = None;
            self.onboarding.signed = Some(login.agent);
        } else {
            self.sign_in_unfinished(login.agent);
        }
        self.check_agents();
    }

    fn sign_in_unfinished(&mut self, id: &'static str) {
        let words = format!("Sign-in to {} didn’t finish", crate::agent::provider_name(id));
        if !self.agents_over() {
            return self.notify_activity(words);
        }
        self.onboarding.unfinished = Some(id);
        self.say(words);
    }

    /// Molly can't tell whether a browser opened. After a while the row says where the page is, if the
    /// agent wrote its address. Says whether that has just happened.
    fn time_sign_in(&mut self, now: f64, tx: &mut Tx) -> bool {
        let Some(login) = self.onboarding.login.as_mut().filter(|login| !login.late) else { return false };
        let left = LATE - (now - *login.since.get_or_insert(now));
        if left > 0.0 {
            tx.wake_after_key(LATE_WAKE, std::time::Duration::from_secs_f64(left));
            return false;
        }
        let wrote = self.shells.iter().any(|shell| shell.id == login.terminal && shell.tail(60).contains("https://"));
        if !wrote {
            login.since = Some(now);
            tx.wake_after_key(LATE_WAKE, std::time::Duration::from_secs_f64(LATE));
            return false;
        }
        login.late = true;
        let words = format!("{}: {NO_PAGE}", crate::agent::provider_name(login.agent));
        if self.agents_shown() {
            self.say(words);
        }
        true
    }

    /// Says how a sign-in went once the agent itself has said so.
    fn hear_sign_in(&mut self) {
        let Some(id) = self.onboarding.signed else { return };
        let auth = self.agent_auth.get(id).copied().unwrap_or_default();
        if auth.checking || self.agent_being_asked(id) {
            return;
        }
        self.onboarding.signed = None;
        match auth.signed_in {
            Some(true) => {
                let words = format!("{} is signed in", crate::agent::provider_name(id));
                if self.agents_over() { self.say(words) } else { self.notify_activity(words) }
            }
            Some(false) => self.sign_in_unfinished(id),
            None => {}
        }
    }

    /// An agent's terminal is on screen, and takes the keys a terminal does.
    pub(crate) fn step_terminal_shown(&self) -> bool {
        self.step_terminal().is_some()
    }

    pub(crate) fn step_terminal(&self) -> Option<u64> {
        self.open_step_terminal().map(|(_, terminal)| terminal)
    }

    /// The terminal under the agents, and the one it runs for.
    fn open_step_terminal(&self) -> Option<(&'static str, u64)> {
        let open = self.onboarding.terminal.filter(|_| self.agents_shown())?;
        let sign_in = self.onboarding.login.iter().map(|login| (login.agent, login.terminal));
        let installs = self.onboarding.installs.iter().filter_map(|i| Some((i.agent, i.terminal?)));
        sign_in.chain(installs).find(|(_, terminal)| *terminal == open)
    }

    // ── Projects ──

    fn find_recent_folders(&mut self) {
        if cfg!(test) || rune::is_headless() {
            return;
        }
        let Some(home) = rune::dirs::home() else { return };
        self.onboarding.recents = Some(Vec::new());
        let known = self.known_folders();
        self.spawn_job(move || {
            let found = folders::worked_in(&home);
            let looked = folders::look(&found, &known, &home, false);
            Box::new(move |s: &mut Molly| {
                if s.onboarding.is_open() {
                    s.onboarding.worked_in = Some(found);
                    s.folders_looked(looked);
                    // It was already waiting for these.
                    s.look_at_folders();
                }
            })
        });
    }

    fn known_folders(&self) -> Vec<String> {
        let rows = self.onboarding.recents.iter().flatten().map(|r| &r.path);
        self.projects.iter().map(|p| &p.path).chain(rows).cloned().collect()
    }

    /// Looks again at which folders are there, on arriving at Projects or a step after it and as
    /// Molly comes back to the front there. Off the UI thread: macOS can hold a look up with a
    /// question of its own.
    pub(crate) fn look_at_folders(&mut self) {
        if self.onboarding.step < Some(Step::Projects) {
            return;
        }
        let (Some(found), Some(home)) = (&self.onboarding.worked_in, rune::dirs::home()) else { return };
        if let Some(again) = &mut self.onboarding.looking {
            *again = true;
            return;
        }
        let (found, known) = (found.clone(), self.known_folders());
        self.onboarding.looking = Some(false);
        self.spawn_job(move || {
            let looked = folders::look(&found, &known, &home, true);
            Box::new(move |s: &mut Molly| {
                if s.onboarding.is_open() {
                    s.folders_looked(looked);
                    s.onboarding.looked = true;
                    s.choose_recent_folders();
                    if s.onboarding.looking.take() == Some(true) {
                        s.look_at_folders();
                    }
                }
            })
        });
    }

    fn folders_looked(&mut self, looked: folders::Looked) {
        let ob = &mut self.onboarding;
        ob.recents = Some(folders::listed(
            ob.worked_in.as_deref().unwrap_or_default(),
            ob.recents.as_deref().unwrap_or_default(),
            &looked.there,
            !ob.looked,
        ));
        ob.gone.retain(|path| !looked.there.contains(path));
        ob.gone.extend(looked.gone);
    }

    /// The projects setup shows. One whose folder is gone is still Molly's, with its chats. One
    /// that is only away with its drive shows here as it does in the sidebar.
    fn step_projects(&self) -> impl Iterator<Item = &crate::state::Project> {
        self.projects.iter().filter(|p| self.project_away(p.id).is_some() || !self.onboarding.gone.contains(&p.path))
    }

    /// A folder was just opened as a project, so it is there whatever the last look said.
    pub(crate) fn folder_is_there(&mut self, path: &str) {
        self.onboarding.gone.remove(path);
    }

    fn toggle_step_folder(&mut self, path: &str) {
        self.onboarding.chose = true;
        match self.projects.iter().find(|p| p.path == path).map(|p| p.id) {
            // One from before stays: taking a project away is not a step of setting up.
            Some(id) if self.onboarding.kept.contains(&id) => {}
            Some(id) => {
                // Folders picked by hand keep their rows and their order, ticked or not.
                let picks: Vec<_> = self
                    .projects
                    .iter()
                    .filter(|p| !self.onboarding.kept.contains(&p.id))
                    .map(|p| folders::Recent { path: p.path.clone(), name: p.name.clone() })
                    .collect();
                let rows = self.onboarding.recents.get_or_insert_default();
                for pick in picks {
                    if !rows.iter().any(|r| r.path == pick.path) {
                        rows.push(pick);
                    }
                }
                self.remove_project(id);
                if self.active_project.is_none() {
                    let next = self.projects.iter().rfind(|p| !self.onboarding.kept.contains(&p.id)).map(|p| p.id);
                    self.select_project(next.or(self.onboarding.opened_in));
                }
            }
            None => {
                self.open_project_folder(std::path::Path::new(path));
                // It went since the last look.
                if !self.projects.iter().any(|p| p.path == path) {
                    self.look_at_folders();
                }
            }
        }
    }

    /// On Projects, the folders with recent chats start out chosen, so going straight on brings the
    /// last month's work along. Only the first time, and only before the person chose any.
    fn choose_recent_folders(&mut self) {
        let ob = &self.onboarding;
        if ob.chose || ob.again || !ob.looked || ob.chats.is_none() || ob.step < Some(Step::Projects) {
            return;
        }
        self.onboarding.chose = true;
        if !self.projects.is_empty() {
            return;
        }
        let paths: Vec<String> = self
            .onboarding
            .recents
            .iter()
            .flatten()
            .map(|r| r.path.clone())
            .filter(|path| self.recent_in(path) > 0)
            .collect();
        for path in paths {
            self.list_project(path);
        }
        self.select_project(self.projects.first().map(|p| p.id));
    }

    /// How many recent chats Claude Code and Codex have in a folder.
    fn recent_in(&self, path: &str) -> usize {
        self.onboarding.chats.as_ref().map_or(0, |found| found.recent(path).count())
    }

    /// The recent chats Claude Code and Codex have in the projects chosen here.
    fn step_chats(&self) -> impl Iterator<Item = &crate::bring_in::Chat> {
        let chosen = |p: &&crate::state::Project| !self.onboarding.kept.contains(&p.id);
        self.onboarding
            .chats
            .iter()
            .flat_map(move |found| self.step_projects().filter(chosen).flat_map(|p| found.recent(&p.path)))
    }

    // ── Every frame ──

    /// Run on every poll. Nothing is scheduled once the picture rests.
    pub fn tick_onboarding(&mut self, t: f64, tx: &mut Tx) -> bool {
        self.hear_sign_in();
        let slowed = self.time_installs(t, tx) | self.time_sign_in(t, tx);
        self.move_agents(tx);
        if !self.onboarding.is_open() {
            if self.onboarding.arrival.is_some() {
                return self.tick_arrival(t, tx) || slowed;
            }
            if self.backdrop_drawn.borrow().is_some() {
                self.onboarding.ahead = None;
            }
            return slowed;
        }
        // The first frame says which theme is on screen, and is what the words come in after.
        let Some(seen) = self.theme_reveal.seen.get() else {
            tx.wake_after_key(art::CLOCK, art::FRAME);
            return slowed;
        };
        let mut build = slowed;
        if !self.onboarding.shown {
            self.onboarding.shown = true;
            // Its line is read out as the first screen comes in: there was none to go to before.
            self.pending_focus = self.onboarding.step.filter(|step| *step == Step::Welcome).map(Step::title_key);
            tx.animated();
            build = true;
        }
        if self.load_art() {
            tx.wake_after_key(art::CLOCK, art::FRAME);
        }
        let dark = self.is_dark(seen.system_dark);
        if self.onboarding.art.loaded() {
            self.onboarding.ahead = crate::backdrop::ahead(self, dark);
        }
        if self.onboarding.art.tick(t, self.reduced_motion_seen.get(), tx) {
            // The wordmark has landed, and its small drawing takes over (`view.rs`, `small_mark`).
            tx.animated();
            build = true;
        }
        build
    }

    /// Rows that come or go by themselves move, as they do for a press.
    fn move_agents(&mut self, tx: &mut Tx) {
        let step = if self.agents_shown() { Some(Step::Agents) } else { self.onboarding.step };
        let Some(listed) = step.map(|step| self.listing(step)) else { return };
        if listed != self.onboarding.listed {
            self.onboarding.listed = listed;
            tx.animated();
        }
        if let Some(Overlay::Agents { send }) = self.overlay
            && self.providers.iter().any(|p| self.usable_agent(p))
        {
            self.finish_agents(send);
        }
        if self.led_to_one() || self.onboarding.waiting && !self.agent_watch.launching {
            self.next_step();
        }
    }

    /// Stands for the rows a step lists, for changes that come from a job and not a press.
    fn listing(&self, step: Step) -> u64 {
        use std::hash::{Hash, Hasher};
        let mut h = std::collections::hash_map::DefaultHasher::new();
        match step {
            Step::Agents => {
                for p in &self.providers {
                    (p.id, self.agent_state(p) as u8).hash(&mut h);
                    self.install_of(p.id)
                        .map(|i| (std::mem::discriminant(&i.stage), self.install_share(i)))
                        .hash(&mut h);
                }
            }
            Step::Projects => {
                for path in self
                    .step_projects()
                    .map(|p| &p.path)
                    .chain(self.onboarding.recents.iter().flatten().map(|r| &r.path))
                {
                    path.hash(&mut h);
                }
            }
            _ => {}
        }
        h.finish()
    }
}

/// Keys while it is open. The app's own shortcuts would act on pages that aren't on screen.
pub fn on_key(s: &mut Molly, ev: &KeyEvent, tx: &mut Tx) -> bool {
    if s.terminal_chord(ev, tx) {
        return true;
    }
    if ev.key != Key::Escape || ev.mods != rune::Mods::default() || tx.focus_within("terminal-screen") {
        return false;
    }
    if !tx.key_repeat() && s.overlay.take().is_none() {
        s.previous_step();
    }
    true
}
