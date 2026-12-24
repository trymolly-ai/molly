use std::path::PathBuf;

use rune::{Env, Key, Mods, Runtime};

use super::Missing;
use crate::onboarding::{AGENTS_TITLE, scenes};
use crate::pages::welcome::AgentAuth;
use crate::shell::view;
use crate::state::{Molly, Overlay, RailTab};
use crate::tests::{click, hermetic, press, rect_of, turn_on};
use crate::thread::{Item, Thread};
use crate::{installer, theme};

const WRITTEN: &str = "Make a page for Juno’s Tea";

fn window(s: Molly, size: (f32, f32)) -> Runtime<Molly> {
    let mut rt = Runtime::new(s, view, size, Env::new(false, 1.0));
    rt.poll = Some(crate::poll);
    rt.set_system_reduced_motion(true);
    rt.frame(0.0);
    rt.settle_all();
    rt
}

fn runtime(s: Molly) -> Runtime<Molly> {
    window(s, (1240.0, 780.0))
}

fn go(rt: &mut Runtime<Molly>, key: &str) {
    click(rt, key);
    rt.frame(0.016);
    rt.settle_all();
}

/// As the app's own poll does.
fn tick(rt: &mut Runtime<Molly>) {
    rt.update(|s, tx| {
        s.tick_onboarding(1.0, tx);
    });
    rt.frame(0.016);
    rt.settle_all();
}

/// Read from what a screen reader gets, which has the words waiting in an empty box too.
fn said(rt: &Runtime<Molly>, words: &str) -> bool {
    rt.accessibility_json().to_string().contains(words)
}

fn on(s: &mut Molly, id: &str) {
    turn_on(s.providers.iter_mut().find(|p| p.id == id).unwrap());
}

fn auth(signed_in: Option<bool>, checking: bool) -> AgentAuth {
    AgentAuth { signed_in, checking }
}

/// A chat with one message in it, whose agent isn't on this computer any more.
fn left_by(s: &mut Molly, id: &str) {
    let mut chat = Thread::new(1, "Tea".into(), None);
    chat.provider = id.into();
    chat.push(Item::User { text: "Hello".into(), attachments: Vec::new(), context: Vec::new(), checkpoint: None });
    s.threads.push(chat);
    s.open_chat(1);
}

#[test]
fn the_box_says_there_is_no_agent_before_anything_is_written_and_loses_no_words() {
    let mut rt = runtime(hermetic());
    assert!(said(&rt, "Set up an agent") && said(&rt, "Ask anything"));
    assert!(
        ["composer-send", "composer-model", "launch-project", "permission", "composer-keep"]
            .iter()
            .all(|key| rt.find(key).is_none()),
        "nothing to choose until there is one"
    );
    let placed = rect_of(&rt, "composer");
    click(&mut rt, "composer-input");
    // Return with nothing written is no question.
    press(&mut rt, Key::Enter, Mods::default());
    assert_eq!(rt.state.overlay, None);
    press(&mut rt, Key::Text(WRITTEN.into()), Mods::default());
    assert_eq!(rt.state.composer.text, WRITTEN);
    press(&mut rt, Key::Enter, Mods::default());
    rt.settle_all();
    assert_eq!(rt.state.overlay, Some(Overlay::Agents { send: true }));
    assert!(said(&rt, "Install your first AI agent") && rt.state.threads.is_empty());
    // Another Return changes nothing.
    press(&mut rt, Key::Enter, Mods::default());
    assert!(rt.state.agents_sheet() && rt.state.threads.is_empty());
    go(&mut rt, "agents-sheet-close");
    assert_eq!((rt.state.overlay, rt.state.composer.text.as_str()), (None, WRITTEN));
    assert_eq!(rect_of(&rt, "composer"), placed, "the box holds still");
    go(&mut rt, "composer-find-agent");
    assert_eq!(rt.state.overlay, Some(Overlay::Agents { send: true }));
    press(&mut rt, Key::Escape, Mods::default());
    assert_eq!((rt.state.overlay, rt.state.composer.text.as_str()), (None, WRITTEN));
}

#[test]
fn what_was_written_goes_by_itself_once_an_agent_is_ready() {
    let mut s = hermetic();
    s.composer = rune::TextEdit::new(WRITTEN);
    let mut rt = runtime(s);
    go(&mut rt, "composer-find-agent");
    assert!(said(&rt, "Your message goes as soon as it’s ready."));
    go(&mut rt, "onboarding-others");
    assert!(said(&rt, "Your message goes as soon as one is ready."));
    rt.update(|s, _| {
        on(s, "opencode");
        s.agent_auth.insert("opencode", auth(None, true));
    });
    tick(&mut rt);
    assert!(rt.state.agents_sheet() && rt.state.threads.is_empty(), "it waits for the agent to answer");
    rt.update(|s, _| {
        s.agent_auth.insert("opencode", auth(Some(true), false));
    });
    tick(&mut rt);
    assert_eq!(rt.state.overlay, None);
    let chat = &rt.state.threads[0];
    assert!(matches!(&chat.items[0], Item::User { text, .. } if text == WRITTEN), "{:?}", chat.items);
    assert_eq!(chat.provider, "opencode");
    assert!(rt.state.composer.text.is_empty());
}

#[test]
fn a_box_with_nothing_in_it_opens_the_same_and_goes_back_to_writing() {
    let mut rt = runtime(hermetic());
    go(&mut rt, "composer-find-agent");
    assert_eq!(rt.state.overlay, Some(Overlay::Agents { send: false }));
    assert!(!said(&rt, "Your message"));
    rt.update(|s, _| on(s, "opencode"));
    tick(&mut rt);
    assert!(rt.state.overlay.is_none() && rt.state.threads.is_empty());
    assert!(rt.find("composer-send").is_some() && !said(&rt, "Set up an agent"));
    press(&mut rt, Key::Text("Hello".into()), Mods::default());
    assert_eq!(rt.state.composer.text, "Hello", "the caret is in the box");
}

#[test]
fn every_agent_to_install_is_there_with_its_way_in() {
    let mut rt = runtime(hermetic());
    go(&mut rt, "composer-find-agent");
    go(&mut rt, "onboarding-others");
    for id in ["opencode", "claude", "codex"] {
        assert!(rt.find(&format!("onboarding-install-{id}")).is_some(), "{id} offers a way to get it");
    }
    go(&mut rt, "onboarding-more-agents");
    assert!(rt.find("onboarding-install-copilot").is_some());
    go(&mut rt, "onboarding-install-antigravity");
    assert_eq!(rt.take_url_requests(), vec![installer::guide("antigravity").unwrap().to_owned()]);
}

/// The key pressed gives way to other keys. Return right after must not land on the one that closes
/// the sheet.
#[test]
fn return_after_an_install_starts_closes_nothing() {
    for keyboard in [false, true] {
        let mut s = hermetic();
        s.composer = rune::TextEdit::new(WRITTEN);
        let mut rt = runtime(s);
        go(&mut rt, "composer-find-agent");
        if keyboard {
            rt.update(|_, tx| tx.focus("agents-sheet-install", true));
            press(&mut rt, Key::Enter, Mods::default());
        } else {
            go(&mut rt, "agents-sheet-install");
        }
        rt.settle_all();
        press(&mut rt, Key::Enter, Mods::default());
        assert!(rt.state.agents_sheet() && rt.state.install_of("opencode").is_some(), "keyboard: {keyboard}");
        rt.update(|s, _| {
            let shell = s.onboarding.installs[0].terminal.unwrap();
            s.finish_step_login(shell, true);
            on(s, "opencode");
            s.hear_installs();
        });
        tick(&mut rt);
        assert_eq!((rt.state.overlay, rt.state.threads.len()), (None, 1), "keyboard: {keyboard}");
    }
}

/// Setup's rows, with setup's terminal under them.
#[test]
fn an_agent_installs_there_and_its_row_says_what_went_wrong() {
    let mut rt = runtime(hermetic());
    go(&mut rt, "composer-find-agent");
    go(&mut rt, "onboarding-others");
    go(&mut rt, "onboarding-install-opencode");
    assert!(said(&rt, "Installing") && !rt.state.rail.is_open());
    let shell = rt.state.shells[0].id;
    go(&mut rt, "onboarding-opencode-terminal");
    assert!(rt.find("onboarding-terminal").is_some() && !rt.state.rail.is_open(), "it shows under the row");
    assert_eq!(rt.state.visible_shell().map(|shell| shell.id), Some(shell));
    // It ended, and there is no agent.
    rt.update(|s, _| s.finish_step_login(shell, true));
    rt.frame(0.016);
    assert!(said(&rt, "Couldn’t install") && said(&rt, "Its installer stopped early."));
    assert!(rt.state.toast.is_none(), "its row says it, so no message covers the sheet");
    go(&mut rt, "onboarding-install-opencode");
    assert!(said(&rt, "Installing"));
    // Found: the row is an agent's, and its terminal is gone.
    rt.update(|s, _| {
        let shell = s.shells.last().unwrap().id;
        s.finish_step_login(shell, true);
        s.providers.iter_mut().find(|p| p.id == "opencode").unwrap().path = Some("/bin/opencode".into());
        s.hear_installs();
    });
    rt.frame(0.016);
    assert!(!said(&rt, "Installing") && rt.state.shells.is_empty() && rt.state.toast.is_none());
}

/// Closed while it installs, a message says how it went: nothing else on screen does.
#[test]
fn an_install_goes_on_behind_the_box() {
    let mut rt = runtime(hermetic());
    go(&mut rt, "composer-find-agent");
    go(&mut rt, "agents-sheet-install");
    go(&mut rt, "agents-sheet-close");
    let shell = rt.state.shells[0].id;
    rt.update(|s, _| s.finish_step_login(shell, true));
    assert!(rt.state.toast.as_ref().is_some_and(|t| t.message.starts_with("Couldn’t install OpenCode.")));
    go(&mut rt, "composer-find-agent");
    assert!(said(&rt, "Its installer stopped early.") && said(&rt, "Try again"), "and the sheet still says it");
}

/// One shell is drawn at one size at a time.
#[test]
fn an_agents_terminal_is_on_the_sheet_and_not_beside_the_chat_too() {
    let mut s = hermetic();
    s.rail.toggle();
    s.rail_tab = RailTab::Terminal;
    let mut rt = runtime(s);
    go(&mut rt, "composer-find-agent");
    go(&mut rt, "onboarding-others");
    go(&mut rt, "onboarding-install-opencode");
    go(&mut rt, "onboarding-opencode-terminal");
    assert_eq!(
        rt.elements().iter().filter(|e| e.key.as_deref() == Some("rail-terminal-surface") && !e.exiting).count(),
        1
    );
}

#[test]
fn agents_that_are_signed_out_or_off_say_their_next_step() {
    let mut s = hermetic();
    scenes::signed_out(&mut s);
    let mut rt = runtime(s);
    assert!(said(&rt, "Set up an agent"), "a signed-out agent can't take a message");
    go(&mut rt, "composer-find-agent");
    assert!(rt.find("onboarding-install-codex").is_none());
    go(&mut rt, "onboarding-more-agents");
    assert!(rt.find("onboarding-install-codex").is_some() && rt.find("onboarding-install-claude").is_none());
    go(&mut rt, "onboarding-more-agents");
    go(&mut rt, "onboarding-claude-sign-in");
    assert_eq!(rt.state.shells.len(), 1, "sign-in runs in a terminal of its own");
    assert!(said(&rt, "Finish in your browser") && rt.state.agents_sheet());
    go(&mut rt, "onboarding-claude-cancel");
    go(&mut rt, "onboarding-antigravity-turn-on");
    tick(&mut rt);
    assert_eq!((rt.state.overlay, rt.state.missing_agent(None)), (None, None), "turning Antigravity on is enough");
}

#[test]
fn the_box_asks_only_once_every_agent_has_answered() {
    let ask = |signed_in, checking| {
        let mut s = hermetic();
        on(&mut s, "claude");
        s.agent_auth.insert("claude", auth(signed_in, checking));
        s.missing_agent(None)
    };
    assert_eq!(ask(None, true), None, "it may yet be signed in");
    assert_eq!(ask(Some(false), false), Some(Missing::Any));
    assert_eq!(ask(Some(false), true), Some(Missing::Any), "asking again changes nothing until it answers");
    assert_eq!(ask(Some(true), false), None);
    // Another one is ready, whatever Claude Code says.
    let mut s = hermetic();
    for id in ["claude", "opencode"] {
        on(&mut s, id);
    }
    s.agent_auth.insert("claude", auth(Some(false), false));
    assert_eq!(s.missing_agent(None), None);
}

#[test]
fn a_chat_whose_agent_is_gone_goes_on_with_another() {
    let mut s = hermetic();
    left_by(&mut s, "claude");
    let mut rt = runtime(s);
    assert!(said(&rt, "Set up an agent"));
    press(&mut rt, Key::Text(WRITTEN.into()), Mods::default());
    go(&mut rt, "composer-find-agent");
    // Left before one is there, the box has the menu of those that can once there are any.
    go(&mut rt, "agents-sheet-close");
    rt.update(|s, _| on(s, "opencode"));
    tick(&mut rt);
    assert_eq!(rt.state.missing_agent(Some(1)), Some(Missing::Own("claude")));
    rt.update(|s, _| s.composer = Default::default());
    rt.frame(0.016);
    assert!(said(&rt, "Claude Code isn’t available") && said(&rt, "Choose an agent"));
    rt.update(|s, _| s.composer = rune::TextEdit::new(WRITTEN));
    go(&mut rt, "composer-find-agent");
    assert_eq!(rt.state.overlay, Some(Overlay::ComposerMenu(crate::state::ComposerMenuKind::Model)));
    rt.update(|s, _| s.overlay = Some(Overlay::Agents { send: true }));
    tick(&mut rt);
    let chat = &rt.state.threads[0];
    assert_eq!(chat.provider, "opencode");
    assert!(
        chat.items.iter().any(|item| matches!(item, Item::User { text, .. } if text == WRITTEN)),
        "{:?}",
        chat.items
    );
}

/// A pane or a window beside the chat has a box of its own.
#[test]
fn a_message_from_another_box_stays_there_until_there_is_an_agent() {
    let mut s = hermetic();
    left_by(&mut s, "claude");
    s.start_new_chat();
    let key = crate::panes::text_key(1);
    s.window_text.insert(key.clone(), rune::TextEdit::new(WRITTEN));
    s.send_draft_from(&key, 1);
    assert_eq!(s.overlay, Some(Overlay::Agents { send: false }));
    assert_eq!((s.window_text[&key].text.as_str(), s.threads[0].items.len()), (WRITTEN, 1));
}

/// The rows' marks start under the title and every name after them in one line, however many.
#[test]
fn the_sheet_lines_up_and_stays_in_small_windows() {
    for size in [(1240.0, 780.0), (840.0, 600.0), (560.0, 420.0), (420.0, 420.0)] {
        for text in [1.0, 1.5] {
            let mut s = hermetic();
            scenes::signed_out(&mut s);
            scenes::sheet(&mut s);
            let mut rt = window(s, size);
            rt.set_system_text_scale(text);
            for _ in 0..4 {
                rt.frame(0.016);
            }
            rt.settle_all();
            let [left, top, w, h] = rect_of(&rt, "agents-sheet");
            assert!(
                left >= 0.0 && top >= 0.0 && left + w <= size.0 + 0.5 && top + h <= size.1 + 0.5,
                "{size:?} at {text}: {:?}",
                [left, top, w, h]
            );
            let [x, y, kw, kh] = rect_of(&rt, "agents-sheet-close");
            assert!(x >= left && x + kw <= left + w && y >= top && y + kh <= top + h, "{size:?}, {text}");
            let elements = rt.elements();
            let at = |words: &str| {
                elements
                    .iter()
                    .find(|e| e.text.as_deref() == Some(words))
                    .unwrap_or_else(|| panic!("{words} at {size:?}"))
                    .rect[0]
            };
            let names = at("Claude Code");
            assert_eq!([at("Antigravity"), at("Install another agent")], [names; 2]);
            assert!(
                (names - at("Connect your agents") - theme::ICON_TOOL - 1.5 * theme::GUTTER).abs() < 0.5,
                "{size:?}"
            );
        }
    }
}

/// Large words in the smallest window scroll. The keys under them keep to the sheet.
#[test]
fn the_first_install_has_its_words_and_keys_apart_at_every_size() {
    for size in [(1240.0, 780.0), (560.0, 480.0)] {
        for text in [1.0, 1.5, 2.0] {
            let mut s = hermetic();
            scenes::nobody(&mut s);
            scenes::sheet(&mut s);
            let mut rt = window(s, size);
            rt.set_system_text_scale(text);
            for _ in 0..4 {
                rt.frame(0.016);
            }
            rt.settle_all();
            let elements = rt.elements();
            let [left, _, w, _] = rect_of(&rt, "agents-sheet");
            let words = elements.iter().find(|e| e.key.as_deref() == Some(AGENTS_TITLE)).unwrap();
            let seen = words.parent.map(|over| elements[over].rect).unwrap();
            for key in ["onboarding-others", "agents-sheet-install"] {
                let [x, y, kw, _] = rect_of(&rt, key);
                assert!(
                    y >= seen[1] + seen[3]
                        && x >= left + theme::SETTINGS_PAD - 0.5
                        && x + kw <= left + w - theme::SETTINGS_PAD + 0.5,
                    "{key} at {size:?}, {text}: {x} {y} {kw}, words {seen:?}, sheet {left} {w}"
                );
            }
        }
    }
}

#[test]
fn another_machine_or_a_running_turn_needs_nobody_here() {
    let mut s = hermetic();
    left_by(&mut s, "claude");
    assert_eq!(s.missing_agent(Some(1)), Some(Missing::Any));
    s.threads[0].host = Some("studio".into());
    assert_eq!(s.missing_agent(Some(1)), None);
    // One the agent signs in to with the first message can take it.
    let mut s = hermetic();
    let p = s.providers.iter_mut().find(|p| p.id == "opencode").unwrap();
    (p.path, p.installed, p.enabled) = (Some(PathBuf::from("/fixture/opencode")), true, true);
    s.agent_auth.insert("opencode", auth(Some(false), false));
    assert_eq!(s.missing_agent(None), None);
}
