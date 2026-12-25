//! Someone working through Settings with only the keyboard stays where they were when what they
//! pressed goes away.
use rune::render::cpu_boot::{NeedsGpu, Scene};
use rune::{Env, Key, KeyEvent, Mods, RendererKind, Runtime};

use crate::state::{Molly, SettingsSection};
use crate::theme;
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

/// Every page is drawn by the processor alone on a computer without a graphics card. One that asked
/// for a card would slow all of Molly down until it's closed.
#[test]
fn no_page_needs_a_graphics_card() {
    for &page in SettingsSection::ALL {
        let mut rt = open(page, |s| s.settings.backdrop = crate::backdrop::Settings::default());
        rt.set_renderer_kind(RendererKind::Cpu);
        rt.set_system_reduced_motion(false);
        for _ in 0..200 {
            rt.frame(1.0 / 60.0);
            std::thread::sleep(std::time::Duration::from_millis(if page == SettingsSection::Appearance {
                10
            } else {
                0
            }));
        }
        for opened in [false, true] {
            if opened && page == SettingsSection::Appearance {
                enter(&mut rt, "add-theme");
                assert!(rt.find("vsx-query").is_some());
            }
            for _ in 0..20 {
                rt.frame(1.0 / 60.0);
                let scene = Scene::new(&rt.instances, &rt.text.atlas, &rt.images, (1240, 780), rt.clear_color())
                    .srgb_blend(rt.srgb_blend());
                assert_eq!(scene.needs_gpu(), None::<NeedsGpu>, "{}, opened: {opened}", page.label());
            }
        }
    }
}

/// With the largest text in the smallest window, what a row is called has the width of the card, and
/// its buttons go under it.
#[test]
fn large_text_leaves_every_rows_name_room() {
    for (page, words, control) in [
        (SettingsSection::Chats, "When agents ask", "when-agents-ask-now"),
        (SettingsSection::Appearance, "Interface size", "interface-scale-now"),
        (SettingsSection::Chats, "New chats work in", "new-chats-in"),
        (SettingsSection::Archived, "Find out why the login redirect fails", "restore-thread-1"),
        (SettingsSection::Archived, "Tidy the settings page and its rows", "open-restored-2"),
    ] {
        for (size, percent, under) in [((560.0, 480.0), 200, true), ((1240.0, 780.0), 100, false)] {
            let mut rt = open(page, |s| {
                for (id, name) in
                    [(1, "Find out why the login redirect fails"), (2, "Tidy the settings page and its rows")]
                {
                    let mut chat = Thread::new(id, name.into(), None);
                    chat.archived = id == 1;
                    s.threads.push(chat);
                }
                s.settings.interface_scale = Some(percent);
            });
            rt.update(|s, _| s.just_now.push(crate::state::JustNow::ChatRestored(2)));
            rt.set_viewport(size, 1.0);
            pass(&mut rt);
            let name = rt.elements().into_iter().find(|e| e.text.as_deref() == Some(words)).unwrap().rect;
            let [x, y, w, h] = crate::tests::rect_of(&rt, control);
            assert_eq!(y >= name[1] + name[3], under, "{words} at {percent}%: {name:?}, {control} at {y}");
            assert!(name[2] >= 170.0, "{words} at {percent}% has {}", name[2]);
            // From where the card's words start to where its lines end.
            let [sx, _, sw, _] = crate::tests::rect_of(&rt, "settings-body");
            let edge = theme::SETTINGS_GAP + theme::SETTINGS_PAD - 0.5;
            assert!(
                x >= sx + edge && x + w <= sx + sw - edge && h > 0.0,
                "{control} at {percent}%: {x} {w} in {sx} {sw}"
            );
        }
    }
}
