//! Someone working through Settings with only the keyboard stays where they were when what they
//! pressed goes away.
use rune::{Env, Key, KeyEvent, Mods, Runtime};

use crate::state::{Molly, SettingsSection};
use crate::thread::Thread;

type Window = Runtime<Molly>;

fn open(page: SettingsSection, change: impl FnOnce(&mut Molly)) -> Window {
    let mut s = crate::tests::hermetic();
    change(&mut s);
    s.open_settings(page);
    let mut rt = Runtime::new(s, crate::shell::view, (1240.0, 780.0), Env::new(true, 1.0));
    rt.on_key = Some(crate::shell::on_key);
    rt.poll = Some(crate::poll);
    rt.set_system_reduced_motion(true);
    pass(&mut rt);
    rt
}

fn pass(rt: &mut Window) {
    for _ in 0..40 {
        rt.frame(1.0 / 60.0);
    }
}

/// Presses `key` as the keyboard does, once it's there.
fn enter(rt: &mut Window, key: &'static str) {
    rt.update(|_, tx| tx.focus(key, true));
    rt.frame(1.0 / 60.0);
    rt.key(KeyEvent { key: Key::Enter, mods: Mods::default() });
    pass(rt);
}

fn holds(rt: &mut Window, key: &str) {
    rt.update(|_, tx| assert!(tx.focus_within(key), "{key} has the keyboard, not {:?}", tx.focused()));
}

fn archived() -> Window {
    open(SettingsSection::Archived, |s| {
        for id in 1..=3 {
            let mut chat = Thread::new(id, format!("Old chat {id}"), None);
            chat.archived = true;
            s.threads.push(chat);
        }
    })
}

#[test]
fn deleting_an_archived_chat_goes_on_to_the_one_beside_it() {
    let mut rt = archived();
    for (delete, next) in [
        ("delete-archived-2", "archived-open-3"),
        ("delete-archived-3", "archived-open-1"),
        ("delete-archived-1", "settings-back"),
    ] {
        enter(&mut rt, delete);
        holds(&mut rt, "confirm-del-cancel");
        enter(&mut rt, "confirm-del-ok");
        assert!(rt.state.overlay.is_none());
        holds(&mut rt, next);
    }
    assert!(rt.state.threads.is_empty());
}

/// The next one is the next in sight, not one the search leaves out.
#[test]
fn deleting_from_a_search_stays_in_what_it_found() {
    let mut rt = archived();
    rt.update(|s, _| {
        s.threads[1].title = "Something else".into();
        s.settings_archive_query = rune::TextEdit::new("chat");
    });
    pass(&mut rt);
    enter(&mut rt, "delete-archived-1");
    enter(&mut rt, "confirm-del-ok");
    holds(&mut rt, "archived-open-3");
}

#[test]
fn leaving_the_server_form_goes_back_to_what_opened_it_or_on_to_the_new_server() {
    let mut rt = open(SettingsSection::Mcp, |_| {});
    enter(&mut rt, "mcp-add");
    holds(&mut rt, "mcp-name");
    enter(&mut rt, "mcp-cancel");
    assert!(!rt.state.mcp_adding);
    holds(&mut rt, "mcp-add");

    enter(&mut rt, "mcp-add");
    rt.update(|s, _| {
        s.mcp_form.name = rune::TextEdit::new("docs");
        s.mcp_form.target = rune::TextEdit::new("https://example.com/mcp");
    });
    pass(&mut rt);
    enter(&mut rt, "mcp-save");
    assert_eq!(rt.state.mcp_servers.len(), 1);
    holds(&mut rt, "mcp-on-docs");
}
