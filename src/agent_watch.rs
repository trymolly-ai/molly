//! Notices agents being installed, upgraded and removed while Molly runs. A page that lists them
//! looks every second for as long as it's on screen. Anywhere else Molly looks as its window
//! comes back, and once a command in its terminal has gone quiet. A look only checks files, on
//! its own thread, and wakes the window only when something differs. Whatever is new is then asked
//! about its sign-in and models, and nothing else is.

pub(crate) mod scenes;

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::Sender;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use rune::Tx;

use crate::agent::{
    executable_file, find_in, has_entry, login_path_stale, login_path_unknown, reread_login_path, tool_dirs,
};
use crate::jobs::Apply;
use crate::pages::welcome::{AgentState, auth_commands};
use crate::state::{ComposerMenuKind, Molly, Overlay, Route, SettingsSection};

const WAKE: rune::WakeKey = rune::WakeKey::new(0x5c4e_d0a7);
/// How often a page that lists agents looks, in seconds.
const EVERY: f64 = 1.0;
/// How often it reads the login `PATH` again too, for a change no profile shows.
const PATH_EVERY: f64 = 60.0;
/// How long a file has to keep still to count: an installer may be halfway through writing it.
const SETTLE: Duration = Duration::from_millis(300);
/// The same for one that went: an upgrade takes the old one away before the new one is in.
const GONE: Duration = Duration::from_millis(800);
/// When an agent just installed is asked again after no answer, in seconds. Some installers link
/// the command before what it runs is there.
const ASK_AGAIN: [f64; 3] = [2.0, 5.0, 10.0];

/// How long ago a folder must have changed for that to stand for what is in it: a second change
/// can carry the same time.
const FOLDER_SETTLED: Duration = Duration::from_secs(3);

/// Where an agent is, and what its file was like.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Seen {
    pub id: &'static str,
    pub path: Option<PathBuf>,
    /// Stands for the program itself, through any links. `None` until a look has read it.
    pub file: Option<u64>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Change {
    Found,
    /// Another copy of it runs now.
    Moved,
    /// Upgraded where it is.
    Replaced,
    Gone,
}

/// What is different between two looks.
pub(crate) fn changes(before: &[Seen], now: &[Seen]) -> Vec<(&'static str, Change)> {
    now.iter()
        .filter_map(|now| {
            let was = before.iter().find(|was| was.id == now.id)?;
            let change = match (&was.path, &now.path) {
                (None, Some(_)) => Change::Found,
                (Some(_), None) => Change::Gone,
                (Some(a), Some(b)) if a != b => Change::Moved,
                _ if was.file.is_some() && now.file.is_some() && was.file != now.file => Change::Replaced,
                _ => return None,
            };
            Some((now.id, change))
        })
        .collect()
}

/// What a look comes to. An agent that differs from `before` counts once a second look agrees,
/// and otherwise stays as it was until a later one.
fn settled(before: &[Seen], mut look: impl FnMut() -> Vec<Seen>, wait: impl FnOnce(Duration)) -> Vec<Seen> {
    let first = look();
    let changed = changes(before, &first);
    if changed.is_empty() {
        return first;
    }
    wait(if changed.iter().any(|(_, change)| *change == Change::Gone) { GONE } else { SETTLE });
    look()
        .into_iter()
        .map(|now| {
            if first.contains(&now) {
                return now;
            }
            before.iter().find(|was| was.id == now.id).cloned().unwrap_or(now)
        })
        .collect()
}

/// Changes whenever the file does. A package can carry the date it was made on, so this also goes
/// by when the file arrived here.
fn file_mark(path: &Path) -> Option<u64> {
    Some(mark(&std::fs::metadata(path).ok()?))
}

fn mark(m: &std::fs::Metadata) -> u64 {
    use std::hash::{Hash, Hasher};
    let mut h = std::collections::hash_map::DefaultHasher::new();
    (m.len(), m.modified().ok()).hash(&mut h);
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        (m.ino(), m.ctime(), m.ctime_nsec()).hash(&mut h);
    }
    #[cfg(not(unix))]
    m.created().ok().hash(&mut h);
    h.finish()
}

/// Which agents' names each folder had in it, one bit each, and the folder's mark at the time. A
/// folder that is as it was has no new ones, so only those are looked at again.
type Held = HashMap<PathBuf, (u64, u32)>;

/// `None` when it isn't a folder on this computer.
fn names_in(dir: &Path, agents: &[(&'static str, &'static str, Option<PathBuf>)], held: &mut Held) -> Option<u32> {
    let m = std::fs::metadata(dir).ok().filter(std::fs::Metadata::is_dir)?;
    let now = mark(&m);
    if let Some((was, names)) = held.get(dir)
        && *was == now
    {
        return Some(*names);
    }
    let names = agents
        .iter()
        .enumerate()
        .filter(|(_, (_, binary, _))| has_entry(dir, binary))
        .fold(0, |names, (i, _)| names | 1 << i);
    if m.modified().ok().and_then(|at| at.elapsed().ok()).is_some_and(|age| age > FOLDER_SETTLED) {
        held.insert(dir.to_owned(), (now, names));
    } else {
        held.remove(dir);
    }
    Some(names)
}

/// One look: what was there, what to look for and where.
struct Look {
    before: Vec<Seen>,
    /// Each agent's command, and the path typed for it in Settings.
    agents: Vec<(&'static str, &'static str, Option<PathBuf>)>,
    /// Only in these folders (scenes and tests).
    only: Option<Vec<PathBuf>>,
    /// Someone is waiting to hear, whatever it finds.
    answer: bool,
    held: Arc<Mutex<Held>>,
}

impl Look {
    fn once(&self) -> Vec<Seen> {
        // Not held while it looks: a folder on a slow drive would keep the next look waiting.
        let mut held = std::mem::take(&mut *self.held.lock().unwrap_or_else(|e| e.into_inner()));
        // Most of the places an agent could be aren't on this computer at all.
        let dirs: Vec<(PathBuf, u32)> = self
            .only
            .clone()
            .unwrap_or_else(tool_dirs)
            .into_iter()
            .filter_map(|dir| names_in(&dir, &self.agents, &mut held).map(|names| (dir, names)))
            .collect();
        *self.held.lock().unwrap_or_else(|e| e.into_inner()) = held;
        self.agents
            .iter()
            .enumerate()
            .map(|(i, (id, binary, typed))| {
                let path = typed.clone().filter(|path| executable_file(path)).or_else(|| {
                    let named: Vec<PathBuf> =
                        dirs.iter().filter(|(_, names)| names & 1 << i != 0).map(|(dir, _)| dir.clone()).collect();
                    find_in(&named, binary)
                });
                let file = path.as_deref().and_then(file_mark);
                Seen { id, path, file }
            })
            .collect()
    }

    /// `None` when there is nothing to say.
    fn run(&self, wait: impl FnOnce(Duration)) -> Option<Vec<Seen>> {
        let now = settled(&self.before, || self.once(), wait);
        (self.answer || now != self.before).then_some(now)
    }
}

/// Reads the login `PATH` on a thread of its own, since a shell can take seconds to start, then
/// looks again where it leads somewhere new.
fn read_login_path(reading: &Arc<AtomicBool>, (tx, waker): (Sender<Apply>, Option<rune::Waker>)) {
    if reading.swap(true, Ordering::AcqRel) {
        return;
    }
    let done = reading.clone();
    let started = std::thread::Builder::new().name("molly-path".into()).spawn(move || {
        let changed = reread_login_path();
        done.store(false, Ordering::Release);
        if changed {
            crate::jobs::deliver(
                &tx,
                &waker,
                Box::new(|s: &mut Molly| {
                    s.look_for_agents(false);
                }),
            );
        }
    });
    if started.is_err() {
        reading.store(false, Ordering::Release);
    }
}

/// Looks never overlap: one asked for during another waits here for it.
#[derive(Default)]
struct Desk {
    looking: bool,
    next: Option<Look>,
}

/// An agent installed or replaced while Molly runs, until it has answered.
struct Fresh {
    id: &'static str,
    /// How many times it was asked again.
    tries: usize,
    /// When it is next (frame clock).
    at: Option<f64>,
}

/// An agent's own sign-in or sign-out, and the terminal it runs in.
struct Signing {
    id: &'static str,
    shell: u64,
    /// It signs in, not out.
    on: bool,
    /// It was seen running, and how often the terminal has been back at its prompt.
    ran: bool,
    prompts: u8,
}

impl Signing {
    /// The terminal went quiet. Says whether it's over, so whatever runs there next has
    /// nothing to do with it. The first prompt may be from before it started.
    fn over(&mut self, at_prompt: bool) -> bool {
        if at_prompt {
            self.prompts += 1;
        } else {
            self.ran = true;
        }
        at_prompt && (self.ran || self.prompts > 1)
    }
}

#[derive(Default)]
pub struct AgentWatch {
    files: Vec<(&'static str, u64)>,
    desk: Arc<Mutex<Desk>>,
    held: Arc<Mutex<Held>>,
    reading_path: Arc<AtomicBool>,
    /// Molly has just opened, and the agents only the login `PATH` leads to aren't known yet.
    pub(crate) launching: bool,
    /// When a page that lists agents last looked, and last read the login `PATH` (frame clock).
    last: Option<f64>,
    path_read: Option<f64>,
    fresh: Vec<Fresh>,
    /// A command in Molly's terminal may have finished (`sync_auto_refresh`).
    pub(crate) shell_quiet: bool,
    signing: Option<Signing>,
    /// Agents whose rows the next frame moves.
    moved: Vec<&'static str>,
    pub(crate) scene: Option<scenes::Scene>,
}

impl AgentWatch {
    /// It was installed a moment ago and hasn't answered yet.
    pub(crate) fn waits_for(&self, id: &str) -> bool {
        self.fresh.iter().any(|f| f.id == id)
    }
}

impl Molly {
    /// Whether a look may leave this process: a scene or a test never finds the real agents here.
    pub(crate) fn may_look(&self) -> bool {
        self.agent_watch.scene.is_some() || !(cfg!(test) || rune::is_headless())
    }

    /// Something on screen lists agents.
    pub(crate) fn agents_listed(&self) -> bool {
        if self.onboarding.is_open() || self.agents_sheet() {
            return self.agents_shown();
        }
        match self.route {
            Route::Settings(section) => section == SettingsSection::Providers,
            Route::Chat => self.overlay == Some(Overlay::ComposerMenu(ComposerMenuKind::Model)),
            _ => false,
        }
    }

    /// Something on screen changes with the next agent found: a list of them, or a chat box with
    /// nobody to send to.
    fn agents_awaited(&self) -> bool {
        self.agents_listed() || self.route == Route::Chat && self.missing_agent(self.active_thread).is_some()
    }

    /// Asks every agent about its sign-in and models, and looks for new ones.
    pub fn check_agents(&mut self) {
        if !self.may_look() {
            return;
        }
        self.ask_agents(None);
        self.look_for_agents(false);
        // A shell that gave no answer at launch gets another chance.
        if login_path_unknown() {
            self.read_login_path_again();
        }
    }

    fn agent_look(&self, answer: bool) -> Look {
        let mark = |id: &str| self.agent_watch.files.iter().find(|(known, _)| *known == id).map(|(_, file)| *file);
        Look {
            before: self
                .providers
                .iter()
                .map(|p| Seen { id: p.id, path: p.path.clone(), file: p.path.as_ref().and_then(|_| mark(p.id)) })
                .collect(),
            agents: self.providers.iter().map(|p| (p.id, p.binary, self.custom_path(p.id))).collect(),
            only: self.agent_watch.scene.as_ref().map(|scene| scene.folders()),
            answer,
            held: self.agent_watch.held.clone(),
        }
    }

    /// The look at launch, for the thread that has just read the login `PATH`.
    pub(crate) fn launch_look(&self) -> impl FnOnce() -> Vec<Seen> + Send + 'static {
        let look = self.agent_look(true);
        move || look.once()
    }

    /// Agents only the login `PATH` leads to weren't installed just now, so nothing says they were.
    pub(crate) fn agents_at_launch(&mut self, seen: Vec<Seen>) {
        self.agent_watch.launching = false;
        self.place_agents(seen);
        self.ask_agents(None);
    }

    /// Looks for agents off the UI thread. `answer` hears back even when nothing changed. Says
    /// whether it has landed already, as it does in a scene or a test.
    pub(crate) fn look_for_agents(&mut self, answer: bool) -> bool {
        let mut look = self.agent_look(answer);
        if cfg!(test) || rune::is_headless() {
            let Some(seen) = look.run(|_| {}) else { return false };
            self.agents_looked(seen);
            return true;
        }
        let desk = self.agent_watch.desk.clone();
        {
            let mut at = desk.lock().unwrap_or_else(|e| e.into_inner());
            if at.looking {
                look.answer |= at.next.take().is_some_and(|next| next.answer);
                at.next = Some(look);
                return false;
            }
            at.looking = true;
        }
        let (tx, waker) = self.jobs.sender();
        let reading = self.agent_watch.reading_path.clone();
        let started = std::thread::Builder::new().name("molly-agents".into()).spawn({
            let desk = desk.clone();
            move || loop {
                if let Some(seen) = look.run(std::thread::sleep) {
                    crate::jobs::deliver(&tx, &waker, Box::new(move |s: &mut Molly| s.agents_looked(seen)));
                }
                // An installer adds its folder to a shell profile, and Molly's own `PATH` never hears.
                if login_path_stale() {
                    read_login_path(&reading, (tx.clone(), waker.clone()));
                }
                let mut at = desk.lock().unwrap_or_else(|e| e.into_inner());
                match at.next.take() {
                    Some(next) => look = next,
                    None => {
                        at.looking = false;
                        break;
                    }
                }
            }
        });
        if started.is_err() {
            desk.lock().unwrap_or_else(|e| e.into_inner()).looking = false;
        }
        false
    }

    pub(crate) fn read_login_path_again(&self) {
        if cfg!(test) || rune::is_headless() {
            return;
        }
        read_login_path(&self.agent_watch.reading_path, self.jobs.sender());
    }

    /// A look came back with something to say.
    fn agents_looked(&mut self, seen: Vec<Seen>) {
        let changed = self.place_agents(seen);
        let mut ask = Vec::new();
        for (id, change) in changed.iter().copied() {
            // One that has answered goes on working through an upgrade. One that hasn't may be
            // whole now.
            if change == Change::Replaced && !self.agent_silent(id) {
                continue;
            }
            self.agent_watch.fresh.retain(|f| f.id != id);
            if change == Change::Gone {
                continue;
            }
            self.agent_watch.fresh.push(Fresh { id, tries: 0, at: None });
            ask.push(id);
        }
        self.ask_agents_afresh(&ask);
        self.agent_watch.moved.extend(
            changed.iter().filter(|(_, change)| matches!(change, Change::Found | Change::Gone)).map(|(id, _)| *id),
        );
        let found: Vec<&str> =
            self.providers.iter().filter(|p| changed.contains(&(p.id, Change::Found))).map(|p| p.name).collect();
        if !found.is_empty() && self.agents_listed() {
            self.say(format!("{} found", found.join(", ")));
        }
        self.hear_installs();
    }

    /// Takes in where each agent is now, and says what that changed.
    fn place_agents(&mut self, seen: Vec<Seen>) -> Vec<(&'static str, Change)> {
        let changed = changes(&self.agent_look(false).before, &seen);
        for (id, _) in changed.iter().filter(|(_, change)| *change == Change::Gone) {
            // Answers still on their way are about a program that isn't there. Its models stay, so
            // a chat that used it still says which.
            *self.sign_in_checks.entry(id).or_default() += 1;
            self.agent_accounts.remove(id);
            self.forget_asking(id);
        }
        self.agent_watch.files = seen.iter().filter_map(|s| Some((s.id, s.file?))).collect();
        for Seen { id, path, .. } in seen {
            self.place_agent(id, path);
        }
        changed
    }

    /// Clears that an agent was asked, so it can be again.
    pub(crate) fn forget_asking(&mut self, id: &'static str) {
        self.acp_probed.remove(id);
        self.command_probed.remove(id);
        self.model_probes.remove(id);
        self.model_probe_failures.remove(id);
        if id == "claude" {
            self.context_asked.clear();
        }
        if let Some(auth) = self.agent_auth.get_mut(id) {
            auth.checking = false;
        }
    }

    fn ask_agents_afresh(&mut self, ids: &[&'static str]) {
        for id in ids {
            self.forget_asking(id);
        }
        if !ids.is_empty() {
            self.ask_agents(Some(ids));
        }
    }

    /// It was asked and didn't say: its command failed, or listed no models.
    fn agent_silent(&self, id: &str) -> bool {
        let unsaid = auth_commands(id).is_some_and(|(status, _)| status.is_some())
            && self.agent_auth.get(id).is_some_and(|auth| auth.signed_in.is_none());
        unsaid || self.model_probe_failures.contains(id)
    }

    pub(crate) fn agent_being_asked(&self, id: &str) -> bool {
        self.model_probes.contains_key(id) || self.agent_auth.get(id).is_some_and(|auth| auth.checking)
    }

    /// Asks a new agent that gave no answer once more, a little later each time.
    fn ask_silent_agents(&mut self, now: f64) -> bool {
        let mut ask = Vec::new();
        for mut f in std::mem::take(&mut self.agent_watch.fresh) {
            if self.agent_being_asked(f.id) {
                f.at = None;
            } else if !self.agent_silent(f.id) || f.tries == ASK_AGAIN.len() || !self.agent_is_on(f.id) {
                continue;
            } else if now >= *f.at.get_or_insert(now + ASK_AGAIN[f.tries]) {
                (f.tries, f.at) = (f.tries + 1, None);
                ask.push(f.id);
            }
            self.agent_watch.fresh.push(f);
        }
        self.ask_agents_afresh(&ask);
        !ask.is_empty()
    }

    fn agent_is_on(&self, id: &str) -> bool {
        self.providers
            .iter()
            .any(|p| p.id == id && !matches!(self.agent_state(p), AgentState::NotInstalled | AgentState::Off))
    }

    /// An agent's own sign-in, or with `on` false its sign-out, has started in the terminal on screen.
    pub(crate) fn agent_signs_here(&mut self, id: &str, on: bool) {
        let agent = self.providers.iter().find(|p| p.id == id).map(|p| p.id);
        self.agent_watch.signing = agent.zip(self.visible_shell().map(|shell| shell.id)).map(|(id, shell)| Signing {
            id,
            shell,
            on,
            ran: false,
            prompts: 0,
        });
    }

    /// Run on every poll. Nothing is scheduled once no page on screen lists agents and any new one
    /// has answered.
    pub fn tick_agent_watch(&mut self, now: f64, tx: &mut Tx) -> bool {
        let quiet = std::mem::take(&mut self.agent_watch.shell_quiet);
        if !self.may_look() {
            return false;
        }
        let landed = self.look_when_due(now, quiet, tx);
        for id in std::mem::take(&mut self.agent_watch.moved) {
            tx.animated();
            // The row the keyboard was on is another one now.
            if tx.focus_within(&format!("onboarding-place-{id}")) {
                tx.focus(crate::onboarding::AGENTS_TITLE, false);
            }
        }
        landed
    }

    fn look_when_due(&mut self, now: f64, quiet: bool, tx: &mut Tx) -> bool {
        if quiet {
            // A code pasted there ends a sign-in without the window ever losing focus.
            let prompt = self.visible_shell().map(|shell| (shell.id, shell.at_prompt()));
            if let Some(mut signing) = self.agent_watch.signing.take() {
                let here = prompt.filter(|(shell, _)| *shell == signing.shell);
                let done = self.agent_auth.get(signing.id).is_some_and(|auth| auth.signed_in == Some(signing.on));
                let over = here.is_some_and(|(_, at_prompt)| done || signing.over(at_prompt));
                if here.is_some() && !done {
                    self.ask_agents(Some(&[signing.id]));
                }
                if !over {
                    self.agent_watch.signing = Some(signing);
                }
            }
        }
        let left = |last: Option<f64>, every: f64| last.map_or(0.0, |last| every - (now - last));
        let mut landed = false;
        let listed = self.agents_awaited() && tx.window_visible();
        if listed {
            scenes::tick(self, now);
        } else {
            self.agent_watch.last = None;
        }
        if quiet || listed && left(self.agent_watch.last, EVERY) <= 0.0 {
            if listed {
                self.agent_watch.last = Some(now);
            }
            // One still going needs no other behind it: the next is a second away.
            let looking = listed && self.agent_watch.desk.lock().unwrap_or_else(|e| e.into_inner()).looking;
            landed = !looking && self.look_for_agents(false);
        }
        // Launch reads it too, so the first of these only starts the count.
        if listed
            && left(self.agent_watch.path_read, PATH_EVERY) <= 0.0
            && self.agent_watch.path_read.replace(now).is_some()
        {
            self.read_login_path_again();
        }
        landed |= self.ask_silent_agents(now);
        let again = self.agent_watch.fresh.iter().filter_map(|f| f.at).map(|at| at - now);
        match again.chain(listed.then(|| left(self.agent_watch.last, EVERY))).min_by(f64::total_cmp) {
            Some(wait) => tx.wake_after_key(WAKE, Duration::from_secs_f64(wait.max(0.05))),
            None => tx.cancel_wake(WAKE),
        }
        landed
    }
}

#[cfg(test)]
mod tests;
