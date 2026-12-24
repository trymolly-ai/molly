//! Pictures of bringing in chats (`--scene bring-in…`), with made-up ones.

use std::path::PathBuf;

use super::{Chat, Ended, Found, Place, Running};
use crate::state::{Molly, SettingsSection};

const HOUR: i64 = 3_600;
const DAY: i64 = 24 * HOUR;

fn chat(agent: &'static str, cwd: &str, title: &str, ago: i64) -> Chat {
    Chat {
        agent,
        id: format!("{agent}-{title}"),
        account: String::new(),
        home: PathBuf::new(),
        file: PathBuf::new(),
        title: title.into(),
        cwd: cwd.into(),
        at: crate::clock::now() - ago,
    }
}

/// Setup's own folders, with chats in two of them.
pub fn in_setup() -> Found {
    let home = rune::dirs::home().unwrap_or_default();
    let place = |folder: &str, chats: &[(&'static str, &str, i64)]| {
        let path = home.join(folder).to_string_lossy().into_owned();
        Place {
            chats: chats.iter().map(|(agent, title, ago)| chat(agent, &path, title, *ago)).collect(),
            path,
            there: true,
        }
    };
    Found {
        places: vec![
            place(
                "Developer/analytical-engine",
                &[
                    ("claude", "Print the Bernoulli numbers", 3 * HOUR),
                    ("codex", "Explain the carry mechanism", DAY),
                    ("claude", "Tidy the card deck", 4 * DAY),
                    ("claude", "Compare with the difference engine", 80 * DAY),
                ],
            ),
            place("Work/site", &[("codex", "Move the footer links", 2 * DAY)]),
        ],
        had: 0,
        unreadable: 0,
    }
}

fn found() -> Found {
    let home = rune::dirs::home().unwrap_or_default();
    let place = |folder: &str, there: bool, chats: &[(&'static str, &str, i64)]| {
        let path = if folder.is_empty() { String::new() } else { home.join(folder).to_string_lossy().into_owned() };
        Place { chats: chats.iter().map(|(agent, title, ago)| chat(agent, &path, title, *ago)).collect(), path, there }
    };
    Found {
        places: vec![
            place(
                "Developer/tide-tables",
                true,
                &[
                    ("claude", "Show high water on the week view", 2 * HOUR),
                    ("claude", "Why is the Dover forecast an hour out?", 7 * HOUR),
                    ("codex", "Cache harbour names between launches", DAY),
                    ("claude", "Write tests for the moon phase maths", 3 * DAY),
                    ("codex", "Move the API key out of the bundle", 41 * DAY),
                ],
            ),
            place(
                "Developer/seed-library",
                true,
                &[
                    ("codex", "Let people reserve a packet", 2 * DAY),
                    ("codex", "Email a reminder before the due date", 5 * DAY),
                ],
            ),
            place(
                "Work/annual-report",
                true,
                &[
                    ("claude", "Turn the finance sheet into charts", 6 * DAY),
                    ("claude", "Check every figure against the source", 12 * DAY),
                    ("claude", "Shorten the chair’s letter", 13 * DAY),
                ],
            ),
            place(
                "Developer/old-blog",
                false,
                &[
                    ("claude", "Port the theme to the new generator", 70 * DAY),
                    ("claude", "Fix the broken RSS feed", 88 * DAY),
                ],
            ),
            place(
                "",
                true,
                &[
                    ("claude", "Explain what a mutex is", 9 * DAY),
                    ("codex", "Rename a folder of photos by date", 33 * DAY),
                ],
            ),
        ],
        had: 0,
        unreadable: 0,
    }
}

pub fn list(s: &mut Molly) {
    s.open_settings(SettingsSection::BringIn);
    s.bring_in = Default::default();
    s.chats_found(found());
}

pub fn opened(s: &mut Molly) {
    list(s);
    let path = s.bring_in.found.as_ref().unwrap().places[0].path.clone();
    s.bring_in.open.insert(path, 20);
}

pub fn running(s: &mut Molly) {
    list(s);
    s.bring_in.running =
        Some(Running { waiting: Vec::new(), total: 9, stopping: false, brought: vec![(0, 1); 4], failed: Vec::new() });
}

pub fn ended(s: &mut Molly) {
    list(s);
    s.bring_in.chosen.clear();
    let found = s.bring_in.found.as_mut().unwrap();
    found.places.drain(..3);
    (found.had, found.unreadable) = (9, 1);
    let id = s.allocate_chat_id();
    s.threads.push(crate::thread::Thread::new(id, "Show high water on the week view".into(), None));
    s.bring_in.ended =
        Some(Ended { brought: 9, failed: vec!["Move the API key out of the bundle".into()], newest: Some(id) });
}

pub fn none(s: &mut Molly) {
    s.open_settings(SettingsSection::BringIn);
}

/// One that came in, ready to carry on.
pub fn brought(s: &mut Molly) {
    list(s);
    let chat = s.bring_in.found.as_ref().unwrap().places[0].chats[1].clone();
    let mut t = super::timeline::Timeline::default();
    t.user(0, "Why is the Dover forecast an hour out?".into());
    t.tool(1, "read", "Read".into(), "src/forecast.rs".into(), Vec::new());
    t.tool_done("read", true, None);
    t.assistant(2, "The times are saved in UTC and shown as they are, so every forecast reads an hour early in summer. Dover is only where you noticed.");
    t.user(3, "Fix it for every harbour".into());
    t.tool(
        4,
        "edit",
        "Edit".into(),
        "src/forecast.rs".into(),
        vec![crate::thread::FileDiff {
            path: "src/forecast.rs".into(),
            patch: "-    let at = tide.at;\n+    let at = tide.at.with_timezone(&harbour.zone);".into(),
        }],
    );
    t.tool_done("edit", true, None);
    t.assistant(5, "Each harbour now shows its own local time, summer and winter.");
    s.add_chat(chat, Some((t.finish(), true)));
    if let Some(id) = s.threads.last().map(|t| t.id) {
        s.open_chat(id);
    }
}
