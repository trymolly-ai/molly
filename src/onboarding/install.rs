//! Installing an agent without leaving Molly: its maker's own installer, in a terminal of its own.
//! Whether that worked is for the agent to say by being there, not for the installer: `curl | bash`
//! ends well when the download never came.

use std::time::Duration;

use rune::{Tx, WakeKey};

use crate::agent::provider_name;
use crate::installer;
use crate::state::Molly;

/// An installer that says how far it is, and has been no further for this long, may be waiting for a
/// connection that is gone: its download has no end of its own.
pub(super) const SLOW: f64 = 30.0;
/// The same for one that says nothing while it downloads, as some do from start to end.
pub(super) const SILENT: f64 = 180.0;
const WAKE: WakeKey = WakeKey::new(0x5c4e_7a31);

pub(crate) struct Install {
    pub agent: &'static str,
    /// Where it runs, and what it wrote is read once it has failed.
    pub terminal: Option<u64>,
    pub stage: Stage,
    /// What its terminal showed last, and since when.
    wrote: Option<(u64, f64)>,
    /// That was a while ago.
    pub slow: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Stage {
    Running,
    /// The installer is over, and Molly is looking for what it left.
    Looking,
    /// There is no agent after all: why, and what to do about it.
    Failed(&'static str),
}

impl Molly {
    /// An install that is going on or went wrong. One whose agent is there already is just ending.
    pub(crate) fn install_of(&self, id: &str) -> Option<&Install> {
        self.onboarding.installs.iter().find(|install| install.agent == id && !self.agent_found(id))
    }

    /// How much of it is done, where its installer says.
    pub(super) fn install_share(&self, install: &Install) -> Option<u8> {
        let shell = install.terminal.and_then(|id| self.shells.iter().find(|shell| shell.id == id))?;
        installer::progress(&shell.tail(2))
    }

    fn agent_found(&self, id: &str) -> bool {
        self.providers.iter().any(|p| p.id == id && p.path.is_some())
    }

    /// The agents' list shows its terminals itself, and everywhere else they are tabs beside the chat.
    pub(crate) fn install_agent(&mut self, id: &'static str) {
        let Some(program) = installer::program(id) else { return };
        self.end_install(id);
        let terminal = program.map(|program| {
            if self.agents_over() {
                self.open_home_terminal(program)
            } else {
                self.open_terminal_tab(Some(program)).map(|shell| shell.id)
            }
        });
        let stage = match terminal {
            Ok(Some(_)) => Stage::Running,
            Ok(None) => Stage::Failed(installer::NO_TERMINAL),
            Err(why) => Stage::Failed(why),
        };
        self.onboarding.installs.push(Install {
            agent: id,
            terminal: terminal.ok().flatten(),
            stage,
            wrote: None,
            slow: false,
        });
        self.say(match stage {
            Stage::Failed(why) => format!("Couldn’t install {}. {why}", provider_name(id)),
            _ => format!("Installing {}", provider_name(id)),
        });
    }

    /// Stops an install, or puts away one that went wrong.
    pub(crate) fn end_install(&mut self, id: &str) {
        let Some(at) = self.onboarding.installs.iter().position(|install| install.agent == id) else { return };
        if let Some(terminal) = self.onboarding.installs.remove(at).terminal {
            self.close_terminal(terminal);
        }
    }

    /// Notices an installer that stands still, and one that goes on after all. Says whether either
    /// happened, for the page to be drawn again.
    pub(super) fn time_installs(&mut self, now: f64, tx: &mut Tx) -> bool {
        let (mut changed, mut slowed, mut next) = (false, None, f64::INFINITY);
        for install in self.onboarding.installs.iter_mut().filter(|i| i.stage == Stage::Running) {
            let Some(shell) = install.terminal.and_then(|id| self.shells.iter().find(|shell| shell.id == id)) else {
                continue;
            };
            // A bar that is drawn again as it was is no news, nor are the same words in a terminal of
            // another width.
            let shows = {
                use std::hash::{Hash, Hasher};
                let mut h = std::collections::hash_map::DefaultHasher::new();
                shell.tail(60).chars().filter(|c| !c.is_whitespace()).for_each(|c| c.hash(&mut h));
                h.finish()
            };
            let since = install.wrote.filter(|(before, _)| *before == shows).map_or(now, |(_, since)| since);
            install.wrote = Some((shows, since));
            let patience = if installer::progress(&shell.tail(2)).is_some() { SLOW } else { SILENT };
            let left = patience - (now - since);
            let slow = left <= 0.0;
            if !slow {
                next = next.min(left);
            }
            if std::mem::replace(&mut install.slow, slow) != slow {
                changed = true;
                slowed = slow.then_some(install.agent).or(slowed);
            }
        }
        if next.is_finite() {
            tx.wake_after_key(WAKE, Duration::from_secs_f64(next));
        }
        if let Some(id) = slowed.filter(|_| self.agents_shown()) {
            self.say(format!("Installing {}. {}.", provider_name(id), installer::SLOW.join(" ")));
        }
        changed
    }

    /// A terminal ended. If an installer ran there, the next look says what came of it.
    pub(super) fn finish_install(&mut self, terminal: u64) {
        let Some(install) =
            self.onboarding.installs.iter_mut().find(|i| i.terminal == Some(terminal) && i.stage == Stage::Running)
        else {
            return;
        };
        (install.stage, install.slow) = (Stage::Looking, false);
        if self.may_look() {
            self.look_for_agents(true);
        } else {
            self.hear_installs();
        }
    }

    /// Molly has just looked for agents.
    pub(crate) fn hear_installs(&mut self) {
        // Its row is another one now, and its terminal went with it.
        if let Some(open) = self.onboarding.terminal
            && self.onboarding.installs.iter().any(|i| i.terminal == Some(open) && self.agent_found(i.agent))
        {
            self.onboarding.terminal = None;
            if self.term_focused {
                self.pending_focus = Some(super::AGENTS_TITLE);
            }
        }
        let over: Vec<_> =
            self.onboarding.installs.iter().filter(|i| i.stage != Stage::Running).map(|i| (i.agent, i.stage)).collect();
        for (id, stage) in over {
            if self.agent_found(id) {
                self.end_install(id);
                if !self.agents_over() {
                    self.notify_activity(format!("{} is installed", provider_name(id)));
                }
            } else if stage == Stage::Looking {
                self.install_failed(id);
            }
        }
    }

    fn install_failed(&mut self, id: &'static str) {
        let listed = self.agents_over() || self.agents_listed();
        let Some(install) = self.onboarding.installs.iter_mut().find(|install| install.agent == id) else { return };
        // Closed by hand, it has nothing to read any more.
        let shell = install.terminal.and_then(|id| self.shells.iter().find(|shell| shell.id == id));
        let why = installer::why(&shell.map(|shell| shell.tail(60)).unwrap_or_default());
        install.terminal = shell.map(|shell| shell.id);
        install.stage = Stage::Failed(why);
        let said = format!("Couldn’t install {}. {why}", provider_name(id));
        // Its row says it where there is one.
        if listed { self.say(said) } else { self.notify(said) }
    }
}
