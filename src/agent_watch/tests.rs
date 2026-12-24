#[cfg(unix)]
use super::scenes::{Scene, install};
use super::*;
#[cfg(unix)]
use crate::tests::hermetic;

#[cfg(unix)]
fn folder(name: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("molly-watch-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

/// What is there now in `dirs`, for Claude Code and Codex.
#[cfg(unix)]
fn look(dirs: &[&Path], before: &[Seen]) -> Look {
    Look {
        before: before.to_vec(),
        agents: vec![("claude", "claude", None), ("codex", "codex", None)],
        only: Some(dirs.iter().map(|dir| dir.to_path_buf()).collect()),
        answer: false,
        held: Default::default(),
    }
}

/// An unchanged folder is only asked about the agents it had, and what is new there still shows.
#[cfg(unix)]
#[test]
fn a_folder_that_is_as_it_was_is_not_searched_again() {
    let dir = folder("held");
    install(&dir, "claude");
    let old = std::time::SystemTime::now() - Duration::from_secs(60);
    std::fs::File::open(&dir).unwrap().set_modified(old).unwrap();
    let mut first = look(&[&dir], &[]);
    let before = first.once();
    let known = |look: &Look| look.held.lock().unwrap().get(&dir).map(|(_, names)| *names);
    assert_eq!(known(&first), Some(0b01));
    assert_eq!(first.once(), before);

    // Taken away behind Molly's back, then something new.
    std::fs::remove_file(dir.join("claude")).unwrap();
    install(&dir, "codex");
    let after = first.once();
    assert_eq!(changes(&before, &after), [("claude", Change::Gone), ("codex", Change::Found)]);
    assert_eq!(known(&first), None, "it changed a moment ago, so it is searched until it settles");
    first.only = Some(vec![dir.join("nowhere")]);
    assert!(first.once().iter().all(|seen| seen.path.is_none()));
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn a_sign_in_is_over_once_its_terminal_is_back_at_the_prompt() {
    let begun = || Signing { id: "claude", shell: 1, on: true, ran: false, prompts: 0 };
    let mut slow = begun();
    assert!(!slow.over(true), "the shell is still starting");
    assert!(!slow.over(false), "it waits for the browser");
    assert!(!slow.over(false));
    assert!(slow.over(true), "it ended, so the next command is something else");
    let mut quick = begun();
    assert!(!quick.over(true));
    assert!(quick.over(true), "it came and went between two looks");
}

#[cfg(unix)]
#[test]
fn a_look_says_what_was_installed_moved_upgraded_and_removed() {
    let (first, second) = (folder("first"), folder("second"));
    let dirs = [first.as_path(), second.as_path()];
    let none = look(&dirs, &[]).once();
    assert!(none.iter().all(|seen| seen.path.is_none()));

    let codex = install(&second, "codex");
    let found = look(&dirs, &none).run(|_| {}).unwrap();
    assert_eq!(changes(&none, &found), [("codex", Change::Found)]);
    assert_eq!(found[1].path.as_deref(), Some(codex.as_path()));
    assert_eq!(look(&dirs, &found).run(|_| {}), None, "nothing to say while nothing changes");

    std::fs::write(&codex, "#!/bin/sh\necho a newer version\n").unwrap();
    let upgraded = look(&dirs, &found).run(|_| {}).unwrap();
    assert_eq!(changes(&found, &upgraded), [("codex", Change::Replaced)]);

    install(&first, "codex");
    let moved = look(&dirs, &upgraded).run(|_| {}).unwrap();
    assert_eq!(changes(&upgraded, &moved), [("codex", Change::Moved)], "an earlier folder wins");

    for dir in dirs {
        std::fs::remove_file(dir.join("codex")).unwrap();
    }
    let gone = look(&dirs, &moved).run(|_| {}).unwrap();
    assert_eq!(changes(&moved, &gone), [("codex", Change::Gone)]);
    for dir in dirs {
        let _ = std::fs::remove_dir_all(dir);
    }
}

/// Homebrew, npm and the agents' own updaters keep the program elsewhere and link to it.
#[cfg(unix)]
#[test]
fn an_upgrade_behind_a_link_is_seen() {
    let (bin, versions) = (folder("links"), folder("versions"));
    install(&versions, "claude");
    std::os::unix::fs::symlink(versions.join("claude"), bin.join("claude")).unwrap();
    let before = look(&[&bin], &[]).once();
    std::fs::write(versions.join("claude"), "#!/bin/sh\necho 2.1\n").unwrap();
    let after = look(&[&bin], &before).once();
    assert_eq!(changes(&before, &after), [("claude", Change::Replaced)]);
    for dir in [bin, versions] {
        let _ = std::fs::remove_dir_all(dir);
    }
}

#[test]
fn a_launch_s_first_look_changes_nothing() {
    let seen = |file| vec![Seen { id: "claude", path: Some("/opt/bin/claude".into()), file }];
    assert!(changes(&seen(None), &seen(Some(7))).is_empty(), "it was never read before");
}

#[cfg(unix)]
#[test]
fn a_file_still_being_written_waits_for_a_later_look() {
    let dir = folder("writing");
    let before = look(&[&dir], &[]).once();
    install(&dir, "claude");
    install(&dir, "codex");
    // Codex grows between the two; Claude Code is whole.
    let grow = |_| std::fs::write(dir.join("codex"), "#!/bin/sh\necho more of it\n").unwrap();
    let now = look(&[&dir], &before).run(grow).unwrap();
    assert_eq!(changes(&before, &now), [("claude", Change::Found)]);
    let later = look(&[&dir], &now).run(|_| {}).unwrap();
    assert_eq!(changes(&now, &later), [("codex", Change::Found)]);
    let _ = std::fs::remove_dir_all(&dir);
}

#[cfg(unix)]
#[test]
fn an_upgrade_that_takes_it_away_for_a_moment_never_says_it_went() {
    let dir = folder("gap");
    install(&dir, "codex");
    let before = look(&[&dir], &[]).once();
    let (now, held) = (std::cell::Cell::new(None), dir.join("codex"));
    std::fs::remove_file(&held).unwrap();
    let seen = look(&[&dir], &before).run(|wait| {
        now.set(Some(wait));
        install(&dir, "codex");
    });
    assert_eq!(now.get(), Some(GONE), "it waits longer for one that went");
    assert!(seen.is_none(), "as it was, until the next look");
    let _ = std::fs::remove_dir_all(&dir);
}

/// Claude Code signed in, in a temporary folder of its own.
#[cfg(unix)]
fn watched() -> (Molly, PathBuf) {
    let mut s = hermetic();
    s.agent_watch.scene = Some(Scene::new(&mut s, &[]));
    let dir = s.agent_watch.scene.as_ref().unwrap().folders().remove(0);
    install(&dir, "claude");
    s.look_for_agents(false);
    (s, dir)
}

#[cfg(unix)]
#[test]
fn an_agent_installed_while_molly_runs_is_on_and_asked_by_itself() {
    let (mut s, dir) = watched();
    s.open_settings(SettingsSection::Providers);
    let asked = s.sign_in_checks.get("claude").copied();
    install(&dir, "codex");
    assert!(s.look_for_agents(false));
    let codex = s.providers.iter().find(|p| p.id == "codex").unwrap();
    assert!(codex.installed && codex.enabled);
    assert_eq!(s.agent_state(codex), AgentState::Ready);
    assert_eq!(s.agent_accounts.get("codex").map(String::as_str), Some("ada@example.com"));
    assert!(s.models.iter().any(|m| m.provider == "codex" && m.name == "GPT-6.2 Sol"));
    assert_eq!(s.said.as_deref(), Some("Codex found"));
    assert_eq!(s.sign_in_checks.get("claude").copied(), asked, "the others are left alone");
    let asked = s.sign_in_checks.get("codex").copied();
    std::fs::write(dir.join("codex"), "#!/bin/sh\nexit 0\n").unwrap();
    s.look_for_agents(false);
    assert_eq!(s.sign_in_checks.get("codex").copied(), asked, "an upgrade of one that works isn't asked again");
}

#[cfg(unix)]
#[test]
fn an_agent_someone_turned_off_is_still_off_after_an_upgrade_takes_it_away() {
    let (mut s, dir) = watched();
    s.providers.iter_mut().find(|p| p.id == "claude").unwrap().enabled = false;
    std::fs::remove_file(dir.join("claude")).unwrap();
    s.look_for_agents(false);
    let claude = |s: &Molly| s.agent_state(s.providers.iter().find(|p| p.id == "claude").unwrap());
    assert_eq!(claude(&s), AgentState::NotInstalled);
    install(&dir, "claude");
    s.look_for_agents(false);
    assert_eq!(claude(&s), AgentState::Off);
}

/// npm links the command first and puts the program in after, so the first answer is an error.
#[cfg(unix)]
#[test]
fn a_new_agent_that_does_not_answer_is_asked_again_and_then_left() {
    let (mut s, dir) = watched();
    s.agent_watch.fresh.clear();
    let unfinished = "#!/bin/sh\necho 'Install is not complete' >&2\nexit 1\n";
    let codex = dir.join("codex");
    install(&dir, "codex");
    std::fs::write(&codex, unfinished).unwrap();
    s.look_for_agents(false);
    let state = |s: &Molly| s.agent_state(s.providers.iter().find(|p| p.id == "codex").unwrap());
    assert_eq!(state(&s), AgentState::Checking, "not ready, and not failed yet");
    assert!(!s.ask_silent_agents(10.0), "the first of these only starts the wait");
    assert!(!s.ask_silent_agents(11.0));
    // What it runs arrives, with no look in between to see the difference.
    install(&dir, "codex");
    assert!(s.ask_silent_agents(12.5));
    assert_eq!(state(&s), AgentState::Ready);
    assert!(!s.ask_silent_agents(13.0) && !s.agent_watch.waits_for("codex"));

    s.agent_watch.fresh.push(Fresh { id: "codex", tries: ASK_AGAIN.len(), at: None });
    s.agent_auth.entry("codex").or_default().signed_in = None;
    assert!(!s.ask_silent_agents(20.0) && !s.agent_watch.waits_for("codex"), "three times is enough");
}

#[cfg(unix)]
#[test]
fn a_removed_agent_leaves_its_chats_readable() {
    let (mut s, dir) = watched();
    install(&dir, "codex");
    s.look_for_agents(false);
    s.start_new_chat();
    let models = s.models.iter().filter(|m| m.provider == "codex").count();
    std::fs::remove_file(dir.join("codex")).unwrap();
    assert!(s.look_for_agents(false));
    assert!(s.provider_bin("codex").is_none() && !s.agent_accounts.contains_key("codex"));
    assert_eq!(s.models.iter().filter(|m| m.provider == "codex").count(), models, "the chat still names its model");
}
