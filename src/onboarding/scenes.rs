//! Snapshot fixtures for the first run (`--scene onboarding-…`). Never default state.

use std::path::PathBuf;

use super::{Login, Step, folders::Recent};
use crate::pages::welcome::AgentAuth;
use crate::state::Molly;

/// A computer with Claude Code and Codex signed in, Antigravity waiting, and folders to suggest.
fn found(s: &mut Molly) {
    for p in &mut s.providers {
        let here = matches!(p.id, "claude" | "codex" | "cursor" | "antigravity");
        p.path = here.then(|| PathBuf::from(format!("/usr/local/bin/{}", p.binary)));
        (p.installed, p.enabled) = (here, here);
    }
    for (id, signed_in) in [("claude", true), ("codex", true), ("cursor", true), ("antigravity", false)] {
        s.agent_auth.insert(id, AgentAuth { signed_in: Some(signed_in), checking: false });
    }
}

fn recents(s: &mut Molly) {
    let home = rune::dirs::home().unwrap_or_default();
    s.onboarding.recents = Some(
        ["Developer/analytical-engine", "Developer/notes", "Work/site"]
            .map(|path| {
                let path = home.join(path);
                Recent {
                    name: path.file_name().unwrap().to_string_lossy().into_owned(),
                    path: path.to_string_lossy().into_owned(),
                }
            })
            .into(),
    );
}

/// As a new person sees it at `step`, everything where it comes to rest.
pub fn at(s: &mut Molly, step: Step) {
    first(s);
    s.settings.onboarding = Some(step);
    s.open_onboarding(step, false);
    s.onboarding.shown = true;
    recents(s);
    s.load_art();
    s.load_art();
    s.onboarding.art.rest();
}

/// The first frame of a first launch, with the words and the picture still to come.
pub fn first(s: &mut Molly) {
    found(s);
    s.profile_name = rune::TextEdit::new("Ada Lovelace");
    s.settings.onboarding = Some(Step::Welcome);
    s.open_onboarding(Step::Welcome, false);
    recents(s);
}

/// Projects, with two chosen that have chats to bring along.
pub fn with_chats(s: &mut Molly) {
    at(s, Step::Projects);
    s.onboarding.chats = Some(crate::bring_in::scenes::in_setup());
    for (n, recent) in s.onboarding.recents.clone().unwrap().into_iter().enumerate().filter(|(n, _)| *n != 1) {
        s.projects.push(crate::state::Project { id: n + 1, name: recent.name, path: recent.path });
    }
}

pub fn empty(s: &mut Molly, step: Step) {
    at(s, step);
    for p in &mut s.providers {
        (p.path, p.installed) = (None, false);
    }
    s.projects.clear();
    (s.onboarding.recents, s.onboarding.worked_in) = (Some(Vec::new()), Some(Vec::new()));
}

/// New chat with nobody to send to: Claude Code is signed out and Antigravity turned off.
pub fn signed_out(s: &mut Molly) {
    for p in &mut s.providers {
        let here = matches!(p.id, "claude" | "antigravity");
        p.path = here.then(|| PathBuf::from(format!("/usr/local/bin/{}", p.binary)));
        (p.installed, p.enabled) = (here, p.id == "claude");
    }
    s.agent_auth.insert("claude", AgentAuth { signed_in: Some(false), checking: false });
}

/// The same with no agent on this computer, and something written.
pub fn nobody(s: &mut Molly) {
    for p in &mut s.providers {
        (p.path, p.installed, p.enabled) = (None, false, false);
    }
    s.composer = rune::TextEdit::new("Make a page for Juno’s Tea, with opening hours and a map");
}

/// What the key in send's place opens.
pub fn sheet(s: &mut Molly) {
    s.find_agent(None, !s.box_is_empty());
}

/// The sheet with an install on its way.
pub fn sheet_installing(s: &mut Molly) {
    nobody(s);
    sheet(s);
    s.install_lead("opencode");
    writes(s, "opencode", HALFWAY, false);
}

const HALFWAY: &str = "\r\nInstalling opencode version: 2.6.7\r\n■■■■■■■■■■■■■■■■■■■■■■■■■■■■■■･･････････････････  62%";
const OFFLINE: &str =
    "$ curl -fsSL https://example.com/install | sh\r\n\r\ncurl: (6) Could not resolve host: example.com\r\n";

/// Setup with the first agent on its way, or not.
pub fn leading(s: &mut Molly, failed: bool) {
    empty(s, Step::Agents);
    s.install_lead("opencode");
    writes(s, "opencode", if failed { OFFLINE } else { HALFWAY }, failed);
}

/// What an agent's installer has written by now, and whether that was all.
fn writes(s: &mut Molly, agent: &str, said: &str, over: bool) {
    let Some(id) = s.onboarding.installs.iter().find(|i| i.agent == agent).and_then(|i| i.terminal) else { return };
    if let Some(shell) = s.shells.iter_mut().find(|shell| shell.id == id) {
        let (cwd, size) = (shell.cwd.clone(), crate::terminal::Fit::new(500.0, 200.0, 1.0));
        *shell = crate::terminal::Shell::fixture(id, &cwd, said.as_bytes(), &size, true, s.jobs.sender());
        (shell.exited, shell.exit_code) = (over, over.then_some(0));
    }
    if over {
        s.finish_install(id);
    }
}

/// All the agents to install, in place of the one.
pub fn others(s: &mut Molly) {
    empty(s, Step::Agents);
    s.show_others();
}

/// Nothing is ready, one sign-in is running and another didn't finish.
pub fn signing_in(s: &mut Molly) {
    at(s, Step::Agents);
    for id in ["claude", "codex", "antigravity"] {
        s.agent_auth.insert(id, AgentAuth { signed_in: Some(false), checking: false });
    }
    if let Some(p) = s.providers.iter_mut().find(|p| p.id == "cursor") {
        (p.path, p.installed) = (None, false);
    }
    s.onboarding.login = Some(Login { agent: "claude", terminal: 0, since: None, late: false });
    s.onboarding.unfinished = Some("codex");
}

/// Nothing is here yet, one agent is on its way and another's installer didn't work.
pub fn installing(s: &mut Molly) {
    empty(s, Step::Agents);
    s.agent_auth.clear();
    s.agent_accounts.clear();
    s.install_agent("opencode");
    s.install_agent("codex");
    writes(s, "codex", OFFLINE, true);
}

pub fn again(s: &mut Molly) {
    first(s);
    s.settings.onboarding = None;
    s.onboarding = Default::default();
    s.open_settings(crate::state::SettingsSection::General);
}

/// The last step, with a workspace to come into: its key plays the way to the app (`arrival.rs`).
pub fn finish(s: &mut Molly) {
    at(s, Step::Projects);
    workspace(s);
}

/// The same, gone through again from Settings.
pub fn finish_again(s: &mut Molly) {
    again(s);
    for (id, name) in [(1, "analytical-engine"), (2, "notes")] {
        s.projects.push(crate::state::Project { id, name: name.into(), path: format!("/Users/ada/Developer/{name}") });
    }
    workspace(s);
    s.open_settings(crate::state::SettingsSection::General);
    s.replay_onboarding();
    s.go_to_step(Step::Projects);
    s.load_art();
    s.load_art();
    s.onboarding.art.rest();
}

/// Chats in both projects, one of them at work.
fn workspace(s: &mut Molly) {
    crate::panes::scenes::chats(s);
    for (t, (project, provider)) in
        s.threads.iter_mut().zip([(1, "claude"), (1, "codex"), (1, "claude"), (2, "codex"), (2, "cursor")])
    {
        (t.project, t.provider) = (Some(project), provider.into());
    }
    s.threads[1].status = crate::state::ThreadStatus::Working;
    (s.active_thread, s.active_project) = (None, Some(1));
}
