use rune::{Env, Key, KeyEvent, Mods, Runtime};

use crate::onboarding::{Step, install::Stage, scenes};
use crate::pages::welcome::AgentAuth;
use crate::state::{Molly, Route};
use crate::tests::{hermetic, turn_on};

fn window(s: Molly, size: (f32, f32)) -> Runtime<Molly> {
    let mut rt = Runtime::new(s, crate::shell::view, size, Env::new(false, 1.0));
    rt.poll = Some(crate::poll);
    rt.set_system_reduced_motion(true);
    rt.on_key = Some(crate::shell::on_key);
    settle(&mut rt);
    rt
}

fn settle(rt: &mut Runtime<Molly>) {
    rt.invalidate();
    for _ in 0..4 {
        rt.frame(0.016);
    }
    rt.settle_all();
    rt.frame(0.016);
}

fn setup(size: (f32, f32)) -> Runtime<Molly> {
    let mut s = hermetic();
    scenes::empty(&mut s, Step::Agents);
    s.agent_auth.clear();
    window(s, size)
}

fn press(rt: &mut Runtime<Molly>, key: &str) {
    let (x, y) = rt.find(key).unwrap_or_else(|| panic!("{key} is on screen"));
    rt.pointer_down(x, y);
    rt.pointer_up(x, y);
    settle(rt);
}

fn enter(rt: &mut Runtime<Molly>) {
    rt.key(KeyEvent { key: Key::Enter, mods: Mods::default() });
    settle(rt);
}

fn rect(rt: &Runtime<Molly>, key: &str) -> Option<[f32; 4]> {
    rt.elements().into_iter().find(|e| e.key.as_deref() == Some(key) && !e.exiting).map(|e| e.rect)
}

fn reads(rt: &Runtime<Molly>, words: &str) -> bool {
    rt.elements().iter().any(|e| !e.exiting && e.text.as_deref().is_some_and(|text| text.contains(words)))
}

/// Everything with a press of its own that is on screen.
fn keys(rt: &Runtime<Molly>) -> Vec<String> {
    rt.elements()
        .into_iter()
        .filter(|e| !e.exiting && matches!(e.role, "button" | "link" | "radio" | "checkbox"))
        .filter_map(|e| e.label)
        .collect()
}

fn stage(rt: &Runtime<Molly>) -> Vec<(&'static str, Stage)> {
    rt.state.onboarding.installs.iter().map(|i| (i.agent, i.stage)).collect()
}

/// The installer ended, and left the agent or didn't.
fn ends(rt: &mut Runtime<Molly>, found: bool) {
    rt.update(|s, _| {
        let terminal = s.onboarding.installs[0].terminal.unwrap();
        if found {
            turn_on(s.providers.iter_mut().find(|p| p.id == "opencode").unwrap());
        }
        s.finish_step_login(terminal, true);
        s.agent_auth.insert("opencode", AgentAuth { signed_in: None, checking: found });
    });
    settle(rt);
}

#[test]
fn someone_new_has_one_agent_to_install_and_one_way_to_the_others() {
    let mut rt = setup((1240.0, 780.0));
    assert_eq!(keys(&rt), ["Install OpenCode", "Use Claude, ChatGPT or another"]);
    assert!(reads(&rt, "OpenCode is free to start and needs no account."));
    press(&mut rt, "onboarding-others");
    for id in ["opencode", "claude", "codex"] {
        assert!(rt.find(&format!("onboarding-install-{id}")).is_some(), "{id}");
    }
    assert_eq!(rt.find("onboarding-others"), None);
    // Going on without one is there, and no Return right after does it by accident.
    enter(&mut rt);
    // Neither does the second press of a double one: that key passes under the pointer on its way.
    press(&mut rt, "onboarding-next");
    assert_eq!(rt.state.onboarding.step(), Some(Step::Agents));
    std::thread::sleep(super::DOUBLE);
    press(&mut rt, "onboarding-next");
    assert_eq!((rt.state.onboarding.step(), &rt.state.route), (None, &Route::Chat));
}

/// The key says how far the install is where it stands, and the chat box comes by itself.
/// A window of 900 by 600 with text at twice its size is this many points.
#[test]
fn large_text_shows_more_than_one_agent_and_what_each_needs() {
    let mut rt = setup((450.0, 300.0));
    press(&mut rt, "onboarding-others");
    let next = rect(&rt, "onboarding-next").unwrap();
    let second = rect(&rt, "onboarding-install-claude").unwrap();
    assert!(second[1] + second[3] <= next[1], "{second:?} {next:?}");
    // Too narrow for one line, the words go under the name and stay whole.
    let mut rt = setup((280.0, 500.0));
    press(&mut rt, "onboarding-others");
    let at = |words: &str| rt.elements().into_iter().find(|e| e.text.as_deref() == Some(words)).unwrap().rect;
    let (name, needs, install) =
        (at("OpenCode"), at("Free to start, no account"), rect(&rt, "onboarding-install-opencode").unwrap());
    assert!(
        needs[1] >= name[1] + name[3] - 1.0 && needs[0] + needs[2] <= install[0] && needs[3] > 1.5 * name[3],
        "{name:?} {needs:?} {install:?}"
    );
}

#[test]
fn installing_it_goes_on_to_the_chat_by_itself() {
    for by_key in [false, true] {
        let mut rt = setup((1240.0, 780.0));
        let place = rect(&rt, "onboarding-next");
        if by_key {
            enter(&mut rt)
        } else {
            press(&mut rt, "onboarding-next")
        }
        assert_eq!(stage(&rt), [("opencode", Stage::Running)]);
        assert_eq!(rect(&rt, "onboarding-next"), place, "it's the key that was pressed");
        assert!(reads(&rt, "Installing OpenCode") && keys(&rt).iter().all(|key| !key.starts_with("Install ")));
        // Another Return neither starts it again nor stops it.
        enter(&mut rt);
        assert_eq!(stage(&rt), [("opencode", Stage::Running)]);
        ends(&mut rt, true);
        assert!(
            rt.state.onboarding.is_open() && reads(&rt, "Installing OpenCode"),
            "it has still to say that it's ready"
        );
        rt.update(|s, _| {
            s.agent_auth.insert("opencode", AgentAuth { signed_in: Some(true), checking: false });
        });
        settle(&mut rt);
        assert!(!rt.state.onboarding.is_open() && rt.state.arriving(), "with a key: {by_key}");
        assert_eq!(rt.state.chosen_agent(), Some("opencode"));
    }
}

#[test]
fn it_can_be_stopped_and_says_why_it_failed_in_the_same_place() {
    let mut rt = setup((1240.0, 780.0));
    let place = rect(&rt, "onboarding-next");
    press(&mut rt, "onboarding-next");
    press(&mut rt, "onboarding-lead-cancel");
    assert!(stage(&rt).is_empty() && rt.state.shells.is_empty() && reads(&rt, "Install OpenCode"));
    press(&mut rt, "onboarding-next");
    ends(&mut rt, false);
    assert!(matches!(stage(&rt)[..], [("opencode", Stage::Failed(_))]));
    assert!(reads(&rt, "Its installer stopped early."));
    assert_eq!(keys(&rt), ["Install OpenCode", "Use Claude, ChatGPT or another"]);
    assert_eq!(rect(&rt, "onboarding-next"), place);
    // Its row has what the installer wrote, and its guide.
    press(&mut rt, "onboarding-others");
    assert!(rt.find("onboarding-opencode-terminal").is_some() && rt.find("onboarding-opencode-guide").is_some());
}

/// The second press of a double one on Welcome lands where this key comes in.
#[test]
fn a_double_press_on_welcome_installs_nothing() {
    let mut s = hermetic();
    scenes::empty(&mut s, Step::Welcome);
    let mut rt = window(s, (1240.0, 780.0));
    press(&mut rt, "onboarding-next");
    assert_eq!(rt.state.onboarding.step(), Some(Step::Agents));
    enter(&mut rt);
    press(&mut rt, "onboarding-next");
    assert!(stage(&rt).is_empty() && rt.state.onboarding.is_open());
    std::thread::sleep(super::DOUBLE);
    press(&mut rt, "onboarding-next");
    assert_eq!(stage(&rt), [("opencode", Stage::Running)]);
}

/// Whoever asked for all of them, or has one already, isn't asked about one.
#[test]
fn it_leads_only_while_there_is_nothing_else() {
    let mut s = hermetic();
    assert!(s.lead().is_some());
    s.install_agent("claude");
    assert!(s.lead().is_none(), "another is on its way");
    s.end_install("claude");
    s.show_others();
    assert!(s.lead().is_none());
    let mut s = hermetic();
    turn_on(s.providers.iter_mut().find(|p| p.id == "opencode").unwrap());
    s.agent_auth.insert("opencode", AgentAuth { signed_in: None, checking: true });
    assert!(s.lead().is_none(), "it was there before, so nothing is being installed");
}

#[test]
fn its_keys_stay_in_small_windows() {
    for size in [(1240.0, 780.0), (900.0, 480.0), (560.0, 420.0), (420.0, 420.0)] {
        for text in [1.0, 1.5] {
            let mut rt = setup(size);
            rt.set_system_text_scale(text);
            settle(&mut rt);
            for key in ["onboarding-next", "onboarding-others"] {
                let [x, y, w, h] = rect(&rt, key).unwrap_or_else(|| panic!("{key} at {size:?}"));
                assert!(x >= 0.0 && y >= 0.0 && x + w <= size.0 && y + h <= size.1, "{key} at {size:?}, {text}");
            }
        }
    }
}

/// The same over a chat with a message waiting, and in the list of all the agents.
#[cfg(unix)]
#[test]
fn an_install_that_stands_still_moves_nothing_on_the_sheet_or_in_the_list() {
    for list in [false, true] {
        let mut s = hermetic();
        if list {
            scenes::installing(&mut s);
        } else {
            scenes::sheet_installing(&mut s);
        }
        let mut rt = window(s, (1240.0, 780.0));
        let place = |rt: &Runtime<Molly>| {
            let of = |e: rune::ElementInfo| (!e.exiting).then_some(e.key?).zip(Some(e.rect));
            let keyed = rt.elements().into_iter().filter_map(of);
            keyed.filter(|(key, _)| key.contains("agents-") || key.contains("onboarding-")).collect::<Vec<_>>()
        };
        let before = place(&rt);
        assert!(before.len() > 3);
        rt.frame(crate::onboarding::install::SLOW + 1.0);
        settle(&mut rt);
        assert!(reads(&rt, "Check your internet connection"));
        assert_eq!(place(&rt), before, "in the list: {list}");
    }
}

/// A lost connection leaves a download open with nothing more to come, for as long as anyone waits.
#[cfg(unix)]
#[test]
fn an_install_that_stands_still_says_so_until_it_goes_on() {
    let mut rt = setup((1240.0, 780.0));
    press(&mut rt, "onboarding-next");
    let writes = |rt: &mut Runtime<Molly>, said: &str| {
        rt.update(|s, _| {
            let id = s.onboarding.installs[0].terminal.unwrap();
            let shell = s.shells.iter_mut().find(|shell| shell.id == id).unwrap();
            let (cwd, size) = (shell.cwd.clone(), crate::terminal::Fit::new(500.0, 200.0, 1.0));
            *shell = crate::terminal::Shell::fixture(id, &cwd, said.as_bytes(), &size, true, s.jobs.sender());
        });
        settle(rt);
    };
    let wait = |rt: &mut Runtime<Molly>, secs: f64| {
        rt.frame(secs);
        settle(rt);
    };
    let slow = |rt: &Runtime<Molly>| reads(rt, "Taking longer than usual. Check your internet connection.");
    let place = |rt: &Runtime<Molly>| [crate::onboarding::AGENTS_TITLE, "onboarding-next"].map(|key| rect(rt, key));
    let before = place(&rt);
    writes(&mut rt, "■■■■･･･ 40%");
    wait(&mut rt, crate::onboarding::install::SLOW - 5.0);
    assert!(!slow(&rt));
    // Its bar is drawn again as it was: that is not getting anywhere.
    writes(&mut rt, "■■■■･･･ 40%\r■■■■･･･ 40%");
    wait(&mut rt, 6.0);
    assert!(slow(&rt) && reads(&rt, "Installing OpenCode"));
    assert_eq!(place(&rt), before, "nothing moves");
    assert_eq!(keys(&rt), ["Cancel"]);
    // Opening its terminal wraps the same words elsewhere.
    rt.update(|s, _| {
        let id = s.onboarding.installs[0].terminal.unwrap();
        let shell = s.shells.iter_mut().find(|shell| shell.id == id).unwrap();
        shell.fit(&crate::terminal::Fit::new(40.0, 200.0, 1.0));
    });
    settle(&mut rt);
    assert!(slow(&rt));
    writes(&mut rt, "Downloading");
    wait(&mut rt, crate::onboarding::install::SLOW + 1.0);
    assert!(!slow(&rt), "it may well be at work, and just not say so");
    wait(&mut rt, crate::onboarding::install::SILENT);
    assert!(slow(&rt));
    writes(&mut rt, "■■■■■･･ 60%");
    assert!(!slow(&rt), "it goes on");
    wait(&mut rt, crate::onboarding::install::SLOW + 1.0);
    assert!(slow(&rt));
    ends(&mut rt, false);
    assert!(!slow(&rt) && !rt.state.onboarding.installs[0].slow, "it's over");
}
