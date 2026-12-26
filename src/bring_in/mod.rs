//! Bringing in the chats someone already has with Claude Code and Codex, so moving to Molly leaves
//! nothing behind. Molly reads those agents' own files and never writes to them: a chat becomes a
//! Molly chat like any other, and its next message carries on in a copy that the agent makes.

mod claude;
mod codex;
mod lines;
pub(crate) mod scenes;
#[cfg(test)]
mod tests;
mod timeline;
pub(crate) mod view;

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use crate::accounts::key_provider;
use crate::state::{Molly, Route, SettingsSection};
use crate::thread::{Item, Thread, title_from_prompt};
use timeline::Timeline;

/// Chats used this recently are chosen to begin with, and join their project's list. Older ones
/// come in put away, under Settled.
const RECENT: i64 = 30 * 86_400;
/// How many chats are copied before the list, and the saved workspace, hear of them.
const BATCH: usize = 16;

/// Which chat of the person's own a Molly chat came from.
#[derive(Clone, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct Origin {
    pub agent: String,
    pub id: String,
}

/// A chat that can be brought in.
#[derive(Clone, Debug, PartialEq)]
pub struct Chat {
    pub agent: &'static str,
    pub id: String,
    /// The added account whose folder it's in, or empty for the agent's own.
    account: String,
    home: PathBuf,
    file: PathBuf,
    pub title: String,
    cwd: String,
    /// When it was last used (seconds since the epoch).
    pub at: i64,
}

impl Chat {
    pub fn origin(&self) -> Origin {
        Origin { agent: self.agent.to_owned(), id: self.id.clone() }
    }
}

/// A folder and the chats that worked in it, the newest first.
#[derive(Clone, Debug, PartialEq)]
pub struct Place {
    /// Empty for chats that belong to no project.
    pub path: String,
    pub there: bool,
    pub chats: Vec<Chat>,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Found {
    pub places: Vec<Place>,
    /// Chats Molly already has, and files it couldn't read.
    pub had: usize,
    pub unreadable: usize,
}

impl Found {
    /// The chats of the folder at `path` that were used lately.
    pub fn recent(&self, path: &str) -> impl Iterator<Item = &Chat> {
        let since = crate::clock::now() - RECENT;
        self.places
            .iter()
            .find(|p| p.path == path && !path.is_empty())
            .into_iter()
            .flat_map(|p| &p.chats)
            .filter(move |c| c.at >= since)
    }
}

/// What the first look into a file came to.
#[derive(Debug, PartialEq)]
enum Glance {
    Chat {
        id: String,
        title: String,
        cwd: String,
        last: Option<i64>,
    },
    /// Not a chat anyone had: nothing asked in it, or run by a script.
    Nothing,
    Unreadable,
}

/// Copying in progress.
pub struct Running {
    waiting: Vec<Chat>,
    pub total: usize,
    pub stopping: bool,
    brought: Vec<(i64, usize)>,
    failed: Vec<String>,
}

impl Running {
    pub fn done(&self) -> usize {
        self.brought.len() + self.failed.len()
    }
}

/// How the last copying ended.
pub struct Ended {
    pub brought: usize,
    pub failed: Vec<String>,
    /// The newest chat that came in.
    pub newest: Option<usize>,
}

#[derive(Default)]
pub struct BringIn {
    pub found: Option<Found>,
    pub looking: bool,
    pub chosen: HashSet<Origin>,
    /// Folders whose chats are listed, and how many of them.
    pub open: HashMap<String, usize>,
    pub running: Option<Running>,
    pub ended: Option<Ended>,
    /// Where tests and pictures look, in place of this computer's own folders.
    pub homes: Option<Vec<Home>>,
}

/// An agent's own folder.
#[derive(Clone, Debug)]
pub struct Home {
    pub agent: &'static str,
    pub account: String,
    pub path: PathBuf,
}

/// `may_ask` also looks whether the chats' folders are still there. macOS may ask the person about
/// some of them, so without it they are all taken to be.
fn look(homes: &[Home], had: &HashSet<Origin>, may_ask: bool) -> Found {
    let mut files: Vec<(&Home, PathBuf)> = Vec::new();
    let mut names = HashMap::new();
    for home in homes {
        let found = if home.agent == "codex" { codex::files(&home.path) } else { claude::files(&home.path) };
        if home.agent == "codex" {
            names.extend(codex::names(&home.path));
        }
        files.extend(found.into_iter().map(|file| (home, file)));
    }
    let workers = std::thread::available_parallelism().map_or(4, |n| n.get()).clamp(1, 8);
    let (files, names) = (&files, &names);
    // One in every `workers`, so a folder of long chats is shared out.
    let looked: Vec<(usize, Glance, i64)> = std::thread::scope(|scope| {
        let handles: Vec<_> = (0..workers)
            .map(|w| {
                scope.spawn(move || {
                    files
                        .iter()
                        .enumerate()
                        .skip(w)
                        .step_by(workers)
                        .map(|(n, (home, file))| {
                            let glance =
                                if home.agent == "codex" { codex::glance(file, names) } else { claude::glance(file) };
                            (n, glance, changed(file))
                        })
                        .collect::<Vec<_>>()
                })
            })
            .collect();
        handles.into_iter().flat_map(|h| h.join().unwrap_or_default()).collect()
    });
    let mut out = Found::default();
    let mut seen: HashMap<Origin, Chat> = HashMap::new();
    for (n, glance, changed) in looked {
        let (home, file) = &files[n];
        let Glance::Chat { id, title, cwd, last } = glance else {
            out.unreadable += usize::from(glance == Glance::Unreadable);
            continue;
        };
        let chat = Chat {
            agent: home.agent,
            id,
            account: home.account.clone(),
            home: home.path.clone(),
            file: file.clone(),
            title: title_from_prompt(title.trim()),
            cwd,
            at: last.unwrap_or(changed),
        };
        if had.contains(&chat.origin()) {
            out.had += 1;
        } else if seen.get(&chat.origin()).is_none_or(|other| other.at < chat.at) {
            seen.insert(chat.origin(), chat);
        }
    }
    out.places = places(seen.into_values(), may_ask);
    out
}

fn changed(file: &Path) -> i64 {
    std::fs::metadata(file)
        .and_then(|m| m.modified())
        .ok()
        .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
        .map_or(0, |d| d.as_secs() as i64)
}

fn places(chats: impl Iterator<Item = Chat>, may_ask: bool) -> Vec<Place> {
    let home = rune::dirs::home();
    let mut by: HashMap<String, Vec<Chat>> = HashMap::new();
    for chat in chats {
        by.entry(project_of(&chat.cwd, home.as_deref())).or_default().push(chat);
    }
    let mut out: Vec<Place> = by
        .into_iter()
        .map(|(path, mut chats)| {
            chats.sort_by(|a, b| b.at.cmp(&a.at).then_with(|| a.id.cmp(&b.id)));
            Place { there: path.is_empty() || !may_ask || Path::new(&path).is_dir(), path, chats }
        })
        .collect();
    // Folders by when they were last used, then what belongs to none.
    out.sort_by(|a, b| {
        a.path
            .is_empty()
            .cmp(&b.path.is_empty())
            .then_with(|| b.chats[0].at.cmp(&a.chats[0].at))
            .then_with(|| a.path.cmp(&b.path))
    });
    out
}

/// The project a chat belongs to: its folder, or the one Claude Code made a worktree from. The
/// home folder and temporary ones aren't projects.
fn project_of(cwd: &str, home: Option<&Path>) -> String {
    let marks = [".claude/worktrees", ".claude\\worktrees"];
    let cwd = marks.iter().find_map(|m| cwd.find(m)).map_or(cwd, |at| cwd[..at].trim_end_matches(['/', '\\']));
    let folder = Path::new(cwd);
    let passing = folder.starts_with(std::env::temp_dir())
        || ["/tmp", "/private/tmp", "/var/folders", "/private/var/folders"].iter().any(|t| folder.starts_with(t));
    // The tests' own projects are in the checkout, which may itself be in a temporary folder.
    #[cfg(test)]
    let passing = passing && !std::env::current_dir().is_ok_and(|here| folder.starts_with(here.join("target")));
    if folder.parent().is_none() || home == Some(folder) || passing { String::new() } else { cwd.to_owned() }
}

fn read(chat: &Chat) -> Option<Timeline> {
    let t = if chat.agent == "codex" { codex::read(chat) } else { claude::read(chat) }?;
    t.items.iter().any(|i| matches!(i, Item::User { .. })).then_some(t)
}

impl Molly {
    /// Every folder the two agents keep chats in: their own, and that of each added account.
    fn chat_homes(&self) -> Vec<Home> {
        if let Some(homes) = &self.bring_in.homes {
            return homes.clone();
        }
        // Pictures and tests never show this computer's chats.
        if cfg!(test) || rune::is_headless() {
            return Vec::new();
        }
        let mut homes = Vec::new();
        for (agent, var, usual) in [("claude", "CLAUDE_CONFIG_DIR", ".claude"), ("codex", "CODEX_HOME", ".codex")] {
            let set = self
                .settings
                .provider_env
                .get(agent)
                .into_iter()
                .flatten()
                .find(|(name, _)| name == var)
                .map(|(_, dir)| PathBuf::from(dir))
                .or_else(|| std::env::var_os(var).map(PathBuf::from))
                .filter(|dir| !dir.as_os_str().is_empty());
            if let Some(path) = set.or_else(|| rune::dirs::home().map(|h| h.join(usual))) {
                homes.push(Home { agent, account: String::new(), path });
            }
            homes.extend(self.accounts_of(agent).iter().map(|a| Home {
                agent,
                account: a.id.clone(),
                path: PathBuf::from(&a.dir),
            }));
        }
        homes
    }

    /// The agents' chats that Molly has: those brought in, and those it started itself.
    fn chats_had(&self) -> HashSet<Origin> {
        self.threads
            .iter()
            .flat_map(|t| {
                let own = t.session_id.iter().map(|id| (t.provider.as_str(), id));
                let parked = t.sessions.iter().map(|(key, id)| (key_provider(key), id));
                t.brought_from
                    .iter()
                    .cloned()
                    .chain(own.chain(parked).map(|(agent, id)| Origin { agent: agent.to_owned(), id: id.clone() }))
                    .collect::<Vec<_>>()
            })
            .collect()
    }

    /// Looks for chats that could be brought in. What was found before stays on screen meanwhile.
    pub fn look_for_chats(&mut self) {
        if self.bring_in.looking || self.bring_in.running.is_some() {
            return;
        }
        self.bring_in.looking = true;
        self.find_chats(true, Molly::chats_found);
    }

    /// Looks in the background and hands what it finds to `then`.
    pub(crate) fn find_chats(&mut self, may_ask: bool, then: fn(&mut Molly, Found)) {
        let (homes, had) = (self.chat_homes(), self.chats_had());
        self.spawn_job(move || {
            let found = look(&homes, &had, may_ask);
            Box::new(move |s| then(s, found))
        });
    }

    fn chats_found(&mut self, found: Found) {
        let b = &mut self.bring_in;
        b.looking = false;
        let all: HashSet<Origin> = found.places.iter().flat_map(|p| &p.chats).map(Chat::origin).collect();
        if b.found.is_some() {
            b.chosen.retain(|o| all.contains(o));
        } else {
            // What was worked on lately, in folders that are still there.
            let since = crate::clock::now() - RECENT;
            b.chosen = found
                .places
                .iter()
                .filter(|p| p.there && !p.path.is_empty())
                .flat_map(|p| &p.chats)
                .filter(|c| c.at >= since)
                .map(Chat::origin)
                .collect();
        }
        b.found = Some(found);
    }

    /// Chooses every chat of a folder, or none of them when all are chosen.
    pub fn choose_place(&mut self, path: &str) {
        let b = &mut self.bring_in;
        let Some(place) = b.found.iter().flat_map(|f| &f.places).find(|p| p.path == path) else { return };
        let chats: Vec<Origin> = place.chats.iter().map(Chat::origin).collect();
        if chats.iter().all(|o| b.chosen.contains(o)) {
            for o in &chats {
                b.chosen.remove(o);
            }
        } else {
            b.chosen.extend(chats);
        }
    }

    /// Every chat, or none once every one is chosen.
    pub fn choose_every_chat(&mut self) {
        let b = &mut self.bring_in;
        let every: HashSet<Origin> =
            b.found.iter().flat_map(|f| &f.places).flat_map(|p| &p.chats).map(Chat::origin).collect();
        b.chosen = if b.chosen.len() == every.len() { HashSet::new() } else { every };
    }

    pub fn choose_chat(&mut self, chat: &Origin) {
        if !self.bring_in.chosen.remove(chat) {
            self.bring_in.chosen.insert(chat.clone());
        }
    }

    /// Copies the chosen chats into Molly.
    pub fn bring_in_chats(&mut self) {
        let b = &self.bring_in;
        self.copy_chats(
            b.found
                .iter()
                .flat_map(|f| &f.places)
                .flat_map(|p| &p.chats)
                .filter(|c| b.chosen.contains(&c.origin()))
                .cloned()
                .collect(),
        );
    }

    /// Copies chats into Molly, the newest first.
    pub(crate) fn copy_chats(&mut self, mut waiting: Vec<Chat>) {
        let b = &mut self.bring_in;
        if b.running.is_some() || waiting.is_empty() {
            return;
        }
        // Taken from the end.
        waiting.sort_by_key(|c| c.at);
        b.ended = None;
        b.running =
            Some(Running { total: waiting.len(), waiting, stopping: false, brought: Vec::new(), failed: Vec::new() });
        self.bring_in_more();
    }

    /// Stops after the chats being copied now. Those already in stay.
    pub fn stop_bringing_in(&mut self) {
        if let Some(run) = &mut self.bring_in.running {
            run.stopping = true;
        }
    }

    fn bring_in_more(&mut self) {
        let Some(run) = &mut self.bring_in.running else { return };
        if run.stopping || run.waiting.is_empty() {
            return self.brought_in();
        }
        let next = run.waiting.split_off(run.waiting.len().saturating_sub(BATCH));
        let started = self.try_spawn_job(move || {
            let workers = std::thread::available_parallelism().map_or(2, |n| n.get()).clamp(1, 4);
            let share = next.len().div_ceil(workers).max(1);
            let read: Vec<(Chat, Option<(Timeline, bool)>)> = std::thread::scope(|scope| {
                let handles: Vec<_> = next
                    .chunks(share)
                    .map(|part| {
                        (
                            part,
                            scope.spawn(move || {
                                part.iter()
                                    .map(|c| read(c).map(|t| (t, Path::new(&c.cwd).is_dir())))
                                    .collect::<Vec<_>>()
                            }),
                        )
                    })
                    .collect();
                handles
                    .into_iter()
                    .flat_map(|(part, h)| {
                        let read = h.join().unwrap_or_else(|_| part.iter().map(|_| None).collect());
                        part.iter().cloned().zip(read)
                    })
                    .collect()
            });
            Box::new(move |s| {
                for (chat, read) in read.into_iter().rev() {
                    s.add_chat(chat, read);
                }
                s.bring_in_more();
            })
        });
        if !started {
            self.notify("Molly couldn't start a background task.");
            self.brought_in();
        }
    }

    fn add_chat(&mut self, chat: Chat, read: Option<(Timeline, bool)>) {
        let origin = chat.origin();
        self.bring_in.chosen.remove(&origin);
        if self.threads.iter().any(|t| t.brought_from.as_ref() == Some(&origin)) {
            return;
        }
        let Some((timeline, there)) = read else {
            if let Some(run) = &mut self.bring_in.running {
                run.failed.push(chat.title);
            }
            return;
        };
        let path = project_of(&chat.cwd, rune::dirs::home().as_deref());
        let place_there = !path.is_empty() && (there && path == chat.cwd || Path::new(&path).is_dir());
        let project = self.projects.iter().find(|p| p.path == path).map(|p| p.id).or_else(|| {
            place_there.then(|| {
                let (id, _) = self.list_project(path.clone());
                // Folded, so many at once don't push everything else out of sight.
                self.collapsed_projects.insert(id);
                id
            })
        });
        let id = self.allocate_chat_id();
        let mut t = Thread::new(id, chat.title.clone(), project);
        t.provider = chat.agent.to_owned();
        t.account = Some(chat.account);
        t.asks = Some(self.permission);
        t.model = self.default_model().filter(|m| m.provider == chat.agent && !m.auto).map(|m| m.id.clone());
        // A worktree that's gone leaves the project it was made from.
        let cwd = if there || !place_there { chat.cwd.clone() } else { path };
        t.cwd = Some(cwd)
            .filter(|c| !c.is_empty())
            .or_else(|| rune::dirs::home().map(|h| h.to_string_lossy().into_owned()));
        t.session_id = Some(chat.id);
        t.brought_from = Some(origin.clone());
        t.updated_at = chat.at.max(0) as u64;
        t.created_at = timeline.began.map_or(t.updated_at, |at| at.max(0) as u64);
        t.settled = chat.at < crate::clock::now() - RECENT;
        let name = crate::agent::provider_name(chat.agent);
        let note = |text: String| Item::Notice { text, error: false, action: None };
        if timeline.cut {
            t.items.push(note(format!(
                "This chat is long, so its first messages weren’t copied. They’re still in {name}."
            )));
        }
        t.items.extend(timeline.items);
        t.items.push(note(if there || place_there || chat.cwd.is_empty() {
            format!("Brought in from {name}. Your next message carries on in a copy, so the original doesn’t change.")
        } else {
            format!("Brought in from {name}. Its folder can’t be found, so you can read it here and choose another folder to carry on.")
        }));
        self.threads.push(t);
        let b = &mut self.bring_in;
        if let Some(run) = &mut b.running {
            run.brought.push((chat.at, id));
        }
        if let Some(found) = &mut b.found {
            for place in &mut found.places {
                place.chats.retain(|c| c.origin() != origin);
            }
            found.places.retain(|p| !p.chats.is_empty());
            found.had += 1;
        }
    }

    fn brought_in(&mut self) {
        let Some(run) = self.bring_in.running.take() else { return };
        let brought = run.brought.len();
        let failed = run.failed.len();
        let words = said(brought, failed);
        self.bring_in.ended =
            Some(Ended { brought, failed: run.failed, newest: run.brought.iter().max().map(|(_, id)| *id) });
        let here = self.route == Route::Settings(SettingsSection::BringIn);
        // The sidebar has them already.
        let seen = here || failed == 0 && self.sidebar_visible();
        if seen {
            self.say(words)
        } else {
            self.notify(words)
        }
        if !here {
            return;
        }
        // Setup's were copied before this page had looked.
        if self.bring_in.found.is_none() {
            self.look_for_chats();
        }
    }
}

/// How many chats came in, in words.
fn said(brought: usize, failed: usize) -> String {
    let chats = |n: usize| if n == 1 { "1 chat".to_owned() } else { format!("{n} chats") };
    match (brought, failed) {
        (n, 0) => format!("Brought in {}.", chats(n)),
        (0, n) => format!("{} couldn’t be read.", chats(n)),
        (n, bad) => format!(
            "Brought in {}. {bad} couldn’t be read and {} left out.",
            chats(n),
            if bad == 1 { "was" } else { "were" }
        ),
    }
}
