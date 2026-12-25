//! The first run, from the empty folder it starts on to the chat it ends in.

use rune::{Env, Key, KeyEvent, Mods, Runtime};

use super::{Onboarding, Step, install::Stage, scenes};
use crate::state::{Molly, Route, SettingsSection};
use crate::store::Store;
use crate::tests::hermetic;

fn window(s: Molly, size: (f32, f32)) -> Runtime<Molly> {
    let mut rt = Runtime::new(s, crate::shell::view, size, Env::new(false, 1.0));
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

fn at(step: Step, size: (f32, f32)) -> Runtime<Molly> {
    let mut s = hermetic();
    scenes::at(&mut s, step);
    window(s, size)
}

fn press(rt: &mut Runtime<Molly>, key: &str) {
    // The row that opens setup again is below the first screen of its page.
    if key == crate::pages::settings::SETUP_KEY {
        rt.update(|_, tx| tx.scroll_into_view(crate::pages::settings::SETUP_KEY));
        settle(rt);
    }
    let (x, y) = rt.find(key).unwrap_or_else(|| panic!("{key} is on screen"));
    rt.pointer_down(x, y);
    rt.pointer_up(x, y);
    settle(rt);
}

fn escape(rt: &mut Runtime<Molly>) {
    rt.key(KeyEvent { key: Key::Escape, mods: Mods::default() });
    settle(rt);
}

/// Runs the clock setup ends on, as the app's own poll does, until it's over or `secs` have gone.
/// Says how long that was.
fn arrive(rt: &mut Runtime<Molly>, now: &mut f64, secs: f64) -> f64 {
    let start = *now;
    while rt.state.arriving() && *now - start < secs {
        *now += 1.0 / 60.0;
        let t = *now;
        rt.update(|s, tx| {
            s.tick_onboarding(t, tx);
            if let Some(key) = s.pending_focus.take() {
                tx.focus(key, false);
            }
        });
        rt.frame(1.0 / 60.0);
    }
    *now - start
}

fn drawn(rt: &Runtime<Molly>, key: &str) -> Option<[f32; 4]> {
    rt.elements().into_iter().find(|e| e.key.as_deref() == Some(key) && !e.exiting).map(|e| e.rect)
}

#[test]
fn only_an_empty_folder_is_a_first_launch() {
    let root = std::env::temp_dir().join(format!("molly-first-run-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    std::fs::create_dir_all(&root).unwrap();
    let (store, loaded) = Store::open_at(root.clone());
    assert!(loaded.is_fresh(), "the mark survives the store taking its recovery notes");
    drop(store);
    std::fs::write(root.join("workspace.json"), "{\"version\":1}").unwrap();
    assert!(!Store::open_at(root.clone()).1.is_fresh());
    std::fs::write(root.join("workspace.json"), "{").unwrap();
    assert!(!Store::open_at(root.clone()).1.is_fresh(), "a damaged workspace is not a new one");
    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn a_saved_step_is_read_and_an_unknown_one_is_finished() {
    let read = |json: &str| super::saved(&mut serde_json::Deserializer::from_str(json)).unwrap();
    for step in Step::ALL {
        assert_eq!(read(&serde_json::to_string(&Some(step)).unwrap()), Some(step));
    }
    assert_eq!(read("null"), None);
    assert_eq!(read("\"Payment\""), None);
    assert_eq!(read("\"Review\""), None, "a last step there used to be: every answer was given by then");
}

#[test]
fn return_goes_from_welcome_to_a_new_chat() {
    let mut rt = at(Step::Welcome, (1240.0, 780.0));
    rt.key(KeyEvent { key: Key::Enter, mods: Mods::default() });
    settle(&mut rt);
    // Two agents are signed in, so nothing is asked about them.
    assert_eq!(rt.state.onboarding.step(), Some(Step::Projects));
    assert_eq!(rt.state.settings.onboarding, Some(Step::Projects), "it can be left here and picked up again");
    rt.key(KeyEvent { key: Key::Enter, mods: Mods::default() });
    settle(&mut rt);
    assert!(!rt.state.onboarding.is_open());
    assert_eq!((rt.state.settings.onboarding, &rt.state.route), (None, &Route::Chat));
    assert!(rt.state.arriving(), "the words come before the chat");
    assert!(rt.find("launch-heading").is_none());
    let took = arrive(&mut rt, &mut 1.0, 9.0);
    assert!((1.5..3.0).contains(&took), "with Reduce Motion it took {took} s");
    settle(&mut rt);
    assert!(rt.find("launch-heading").is_some() && rt.find("arrival-words").is_none());
    rt.update(|_, tx| assert!(tx.focus_within(crate::browser::COMPOSER_KEY), "{:?}", tx.focused()));
}

/// Return on a row ticked with the mouse or with Space goes on, and never unticks it.
#[test]
fn return_goes_on_from_a_row_and_presses_the_other_keys() {
    let enter = |rt: &mut Runtime<Molly>| {
        rt.key(KeyEvent { key: Key::Enter, mods: Mods::default() });
        settle(rt);
    };
    for (step, next) in [(Step::Agents, Some(Step::Projects)), (Step::Projects, None)] {
        let mut rt = at(step, (1240.0, 780.0));
        let rows: Vec<String> = rt
            .elements()
            .into_iter()
            .filter(|e| matches!(e.role, "radio" | "checkbox"))
            .filter_map(|e| e.key)
            .collect();
        assert!(!rows.is_empty(), "{step:?}");
        for row in rows {
            let mut rt = at(step, (1240.0, 780.0));
            rt.update(|_, tx| tx.focus(row.clone(), true));
            settle(&mut rt);
            enter(&mut rt);
            assert_eq!(rt.state.onboarding.step(), next, "{row}");
        }
        if step == Step::Agents {
            continue;
        }
        rt.update(|_, tx| tx.focus("onboarding-back", true));
        settle(&mut rt);
        enter(&mut rt);
        assert_eq!(rt.state.onboarding.step(), Some(Step::Welcome), "Back has the keyboard");
    }
}

/// Every part of the app is bound to the arrival only while that runs, and lands where it rests.
#[test]
fn the_app_comes_in_after_the_words_and_nothing_stays_behind() {
    let mut rt = at(Step::Projects, (1240.0, 780.0));
    rt.set_system_reduced_motion(false);
    settle(&mut rt);
    press(&mut rt, "onboarding-next");
    let mut now = 1.0;
    arrive(&mut rt, &mut now, 1.0);
    assert!(rt.find("arrival-words").is_some() && rt.find("launch-heading").is_none(), "only the words at first");
    let took = 1.0 + arrive(&mut rt, &mut now, 9.0);
    assert!((3.4..4.4).contains(&took), "it took {took} s");
    assert!(rt.state.onboarding.arrival.is_none() && !rt.state.onboarding.art.loaded());
    settle(&mut rt);
    let landed = ["nav-new-chat", "launch-heading", "composer", "sidebar-settings", "sidebar-wordmark"]
        .map(|key| drawn(&rt, key));
    let mut s = hermetic();
    scenes::at(&mut s, Step::Projects);
    s.close_onboarding();
    let plain = window(s, (1240.0, 780.0));
    assert_eq!(
        landed,
        ["nav-new-chat", "launch-heading", "composer", "sidebar-settings", "sidebar-wordmark"]
            .map(|key| drawn(&plain, key))
    );
    assert!(landed.iter().all(Option::is_some));
}

#[test]
fn a_key_or_a_click_asks_for_the_app_and_does_nothing_else() {
    // The last is a click on a row that's already coming in.
    for (by_key, after) in [(true, 0.5), (false, 0.5), (false, 3.3)] {
        let mut s = hermetic();
        scenes::at(&mut s, Step::Projects);
        s.composer.text = "Not sent yet".into();
        let mut rt = window(s, (1240.0, 780.0));
        rt.set_system_reduced_motion(false);
        settle(&mut rt);
        press(&mut rt, "onboarding-next");
        let mut now = 1.0;
        arrive(&mut rt, &mut now, after);
        if by_key {
            let key = KeyEvent { key: Key::Text("n".into()), mods: Mods::default() };
            rt.update(|s, tx| assert!(crate::shell::on_key_capture(s, &key, tx), "no one else hears it"));
        } else {
            let [x, y, w, h] = drawn(&rt, "nav-search").unwrap_or([120.0, 90.0, 0.0, 0.0]);
            rt.pointer_down(x + w * 0.5, y + h * 0.5);
            rt.pointer_up(x + w * 0.5, y + h * 0.5);
        }
        let rest = arrive(&mut rt, &mut now, 9.0);
        assert!(rest < 1.6, "the rest of it took {rest} s");
        settle(&mut rt);
        assert_eq!((&rt.state.route, rt.state.active_thread, rt.state.overlay), (&Route::Chat, None, None));
        assert_eq!(rt.state.composer.text, "Not sent yet");
        rt.update(|_, tx| assert!(tx.focus_within(crate::browser::COMPOSER_KEY), "{:?}", tx.focused()));
    }
}

/// The window has no other place to be moved by while the layer over it takes the clicks.
#[test]
fn a_drag_on_the_top_moves_the_window_and_a_click_there_asks_for_the_app() {
    for (drags, after) in [(true, 0.5), (false, 0.5), (true, 2.6), (false, 2.6)] {
        let mut rt = at(Step::Projects, (1240.0, 780.0));
        rt.set_system_reduced_motion(false);
        settle(&mut rt);
        press(&mut rt, "onboarding-next");
        let mut now = 1.0;
        arrive(&mut rt, &mut now, after);
        assert!(rt.take_titlebar_action().is_none());
        rt.pointer_down(700.0, 20.0);
        assert!(rt.take_titlebar_action().is_none(), "a press alone may still be a click");
        if drags {
            rt.pointer_move(712.0, 26.0);
            // Moves are taken together, on the next frame.
            rt.frame(0.0);
            assert!(matches!(rt.take_titlebar_action(), Some(rune::TitlebarAction::Drag)));
        }
        rt.pointer_up(712.0, 26.0);
        let rest = arrive(&mut rt, &mut now, 9.0);
        if drags {
            assert!((3.4..4.4).contains(&(after + rest)), "it goes on as it was, for {} s", after + rest);
        } else {
            assert!(rest < 1.6, "the rest of it took {rest} s");
        }
        assert_eq!((&rt.state.route, rt.state.active_thread, rt.state.overlay), (&Route::Chat, None, None));
    }
}

/// From a menu or a notification: not one frame has the two mixed.
#[test]
fn what_is_opened_meanwhile_is_whole_from_its_first_frame() {
    for after in [0.8, 2.6] {
        let mut rt = at(Step::Projects, (1240.0, 780.0));
        rt.set_system_reduced_motion(false);
        settle(&mut rt);
        press(&mut rt, "onboarding-next");
        let mut now = 1.0;
        arrive(&mut rt, &mut now, after);
        assert!(rt.state.arriving());
        rt.update(|s, _| s.open_settings(SettingsSection::Appearance));
        rt.frame(1.0 / 60.0);
        for key in ["arrival-words", "arrival-press", "arrival-drag", "arrival-mark"] {
            assert!(drawn(&rt, key).is_none(), "{key} over Settings after {after} s");
        }
        assert!(drawn(&rt, "sidebar-wordmark").is_some());
        now += 1.0 / 60.0;
        rt.update(|s, tx| {
            s.tick_onboarding(now, tx);
        });
        assert!(
            rt.state.onboarding.arrival.is_none() && !rt.state.onboarding.art.loaded(),
            "and the next tick lets go of it"
        );
        assert_eq!(rt.state.route, Route::Settings(SettingsSection::Appearance));
    }
}

#[test]
fn a_double_click_on_the_last_key_still_plays_it() {
    let mut rt = at(Step::Projects, (1240.0, 780.0));
    rt.set_system_reduced_motion(false);
    settle(&mut rt);
    press(&mut rt, "onboarding-next");
    let mut now = 1.0;
    let soon = arrive(&mut rt, &mut now, 0.15);
    rt.pointer_down(990.0, 736.0);
    rt.pointer_up(990.0, 736.0);
    let took = soon + arrive(&mut rt, &mut now, 9.0);
    assert!((3.4..4.4).contains(&took), "it took {took} s");
}

#[test]
fn back_from_setup_opened_again_gives_back_settings() {
    for by_key in [false, true] {
        let mut s = hermetic();
        scenes::again(&mut s);
        let mut rt = window(s, (1240.0, 780.0));
        press(&mut rt, crate::pages::settings::SETUP_KEY);
        press(&mut rt, "onboarding-next");
        for step in [Some(Step::Agents), None] {
            if by_key {
                escape(&mut rt)
            } else {
                press(&mut rt, "onboarding-back")
            }
            assert_eq!(rt.state.onboarding.step(), step);
        }
        assert!(!rt.state.arriving());
        assert_eq!(rt.state.route, Route::Settings(SettingsSection::General), "with a key: {by_key}");
    }
}

/// Someone with an agent that is ready is never asked to install one, or about the agents at all:
/// not while Molly is still finding them, and not with nothing else to ask.
#[test]
fn someone_with_an_agent_goes_straight_on() {
    use crate::pages::welcome::AgentAuth;
    let auth = |signed_in, checking| AgentAuth { signed_in, checking };
    for (claude, folders, next) in [
        (Some(auth(Some(true), false)), true, Some(Step::Projects)),
        (Some(auth(Some(true), false)), false, None),
        (Some(auth(None, true)), false, None),
        (Some(auth(Some(false), false)), false, Some(Step::Agents)),
        (None, true, Some(Step::Agents)),
    ] {
        let mut s = hermetic();
        scenes::at(&mut s, Step::Welcome);
        for p in &mut s.providers {
            if p.id != "claude" || claude.is_none() {
                (p.path, p.installed) = (None, false);
            }
        }
        if let Some(claude) = claude {
            s.agent_auth.insert("claude", claude);
        }
        s.onboarding.worked_in = Some(Vec::new());
        if !folders {
            s.onboarding.recents = Some(Vec::new());
        }
        s.agent_watch.launching = true;
        let mut rt = window(s, (1240.0, 780.0));
        rt.poll = Some(crate::poll);
        press(&mut rt, "onboarding-next");
        assert_eq!(rt.state.onboarding.step(), Some(Step::Welcome), "it hasn't looked everywhere yet");
        press(&mut rt, "onboarding-next");
        assert_eq!(rt.state.onboarding.step(), Some(Step::Welcome), "nor for a double press");
        rt.update(|s, _| s.agent_watch.launching = false);
        settle(&mut rt);
        assert_eq!(rt.state.onboarding.step(), next, "{claude:?}, folders: {folders}");
    }
}

/// Someone whose agents have worked nowhere yet has no folders to be asked about.
#[test]
fn with_nothing_to_pick_up_the_agents_are_the_last_step() {
    let mut s = hermetic();
    scenes::others(&mut s);
    s.onboarding.stepped = None;
    let mut rt = window(s, (1240.0, 780.0));
    press(&mut rt, "onboarding-next");
    assert!(!rt.state.onboarding.is_open() && rt.state.arriving());
}

#[test]
fn back_and_escape_go_one_step_back_and_stop_at_welcome() {
    let mut rt = at(Step::Agents, (1240.0, 780.0));
    assert!(rt.find("onboarding-back").is_none(), "behind it is only the page that said to begin");
    press(&mut rt, "onboarding-next");
    press(&mut rt, "onboarding-back");
    assert_eq!(rt.state.onboarding.step(), Some(Step::Agents));
    for step in [Step::Welcome, Step::Welcome] {
        escape(&mut rt);
        assert_eq!(rt.state.onboarding.step(), Some(step));
    }
    // Not to agents nobody was asked about.
    let mut rt = at(Step::Projects, (1240.0, 780.0));
    press(&mut rt, "onboarding-back");
    assert_eq!(rt.state.onboarding.step(), Some(Step::Welcome));
}

#[test]
fn a_model_chosen_before_outlives_its_agents_sign_in() {
    let mut s = hermetic();
    scenes::again(&mut s);
    s.set_default_model("claude", "a-model-not-listed-yet");
    s.agent_auth.insert("claude", crate::pages::welcome::AgentAuth { signed_in: Some(false), checking: false });
    let mut rt = window(s, (1240.0, 780.0));
    press(&mut rt, crate::pages::settings::SETUP_KEY);
    while rt.state.onboarding.is_open() {
        press(&mut rt, "onboarding-next");
    }
    arrive(&mut rt, &mut 1.0, 9.0);
    assert_eq!(rt.state.selected_model.as_deref(), Some("a-model-not-listed-yet"));
    assert_eq!(rt.state.selected_model_provider.as_deref(), Some("claude"));
}

#[test]
fn unticking_a_folder_leaves_another_open_and_its_own_row() {
    let root = std::env::temp_dir().join(format!("molly-folders-{}", std::process::id()));
    let folders = ["a", "b"].map(|name| root.join(name));
    for folder in &folders {
        std::fs::create_dir_all(folder).unwrap();
    }
    let paths = folders.map(|folder| folder.to_string_lossy().into_owned());
    let mut s = hermetic();
    scenes::at(&mut s, Step::Projects);
    s.onboarding.recents = Some(Vec::new());
    for path in [&paths[0], &paths[1], &paths[1]] {
        s.toggle_step_folder(path);
    }
    assert_eq!(s.projects.iter().map(|p| p.path.as_str()).collect::<Vec<_>>(), [paths[0].as_str()]);
    assert_eq!(s.active_project, Some(s.projects[0].id));
    let rows = s.onboarding.recents.as_ref().unwrap();
    assert_eq!(rows.iter().map(|r| r.path.as_str()).collect::<Vec<_>>(), [paths[0].as_str(), paths[1].as_str()]);
    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn a_project_whose_folder_is_gone_is_left_out_of_setup_and_kept_in_molly() {
    let root = std::env::temp_dir().join(format!("molly-gone-{}", std::process::id()));
    let folders = ["engine", "notes"].map(|name| root.join(name));
    for folder in &folders {
        std::fs::create_dir_all(folder).unwrap();
    }
    let paths = folders.clone().map(|folder| folder.to_string_lossy().into_owned());
    let mut s = hermetic();
    scenes::at(&mut s, Step::Projects);
    (s.onboarding.recents, s.onboarding.worked_in) = (Some(Vec::new()), Some(Vec::new()));
    for path in &paths {
        s.toggle_step_folder(path);
    }
    std::fs::remove_dir_all(&folders[0]).unwrap();
    s.look_at_folders();
    assert_eq!(s.projects.len(), 2);
    let mut rt = window(s, (1240.0, 780.0));
    let row = |rt: &Runtime<Molly>, path: &str| drawn(rt, &format!("onboarding-folder-{path}")).is_some();
    assert!(!row(&rt, &paths[0]) && row(&rt, &paths[1]));

    // Put back and chosen again, it shows without waiting for a look.
    std::fs::create_dir_all(&folders[0]).unwrap();
    rt.state.open_project_folder(&folders[0]);
    settle(&mut rt);
    assert!(row(&rt, &paths[0]) && row(&rt, &paths[1]));
    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn closing_setup_leaves_a_running_sign_in_alone() {
    let mut s = hermetic();
    scenes::signing_in(&mut s);
    s.close_onboarding();
    assert_eq!(s.onboarding.login.as_ref().map(|login| login.agent), Some("claude"));
    assert!(!s.step_terminal_shown());
    s.replay_onboarding();
    assert!(s.onboarding.login.is_some(), "and opening it again still knows about it");
}

#[test]
fn a_chat_behind_setup_is_not_on_screen() {
    let mut s = hermetic();
    scenes::first(&mut s);
    (s.route, s.active_thread) = (Route::Chat, Some(7));
    assert!(!s.chat_on_screen(7));
    s.onboarding = Onboarding::default();
    assert!(s.chat_on_screen(7));
}

#[test]
fn going_through_it_again_resets_nothing_and_ends_on_a_new_chat() {
    let mut s = hermetic();
    scenes::again(&mut s);
    let mut rt = window(s, (1240.0, 780.0));
    let before = (rt.state.profile_name.text.clone(), rt.state.permission, rt.state.projects.len());
    press(&mut rt, crate::pages::settings::SETUP_KEY);
    assert_eq!(rt.state.onboarding.step(), Some(Step::Agents));
    assert_eq!(rt.state.settings.onboarding, None, "quitting now must not bring it back");
    while rt.state.onboarding.is_open() {
        press(&mut rt, "onboarding-next");
    }
    assert_eq!((rt.state.profile_name.text.clone(), rt.state.permission, rt.state.projects.len()), before);
    assert!(rt.state.arriving(), "it ends as the first time does");
    assert_eq!((&rt.state.route, rt.state.active_thread), (&Route::Chat, None));
}

#[test]
fn every_step_keeps_its_keys_in_reach() {
    for size in [(1240.0, 780.0), (900.0, 480.0), (560.0, 420.0), (420.0, 420.0)] {
        for step in Step::ALL {
            let rt = at(step, size);
            for key in ["onboarding-next", "onboarding-back"] {
                if key == "onboarding-back" && step != Step::Projects {
                    continue;
                }
                let [x, y, w, h] = drawn(&rt, key).unwrap_or_else(|| panic!("{key} on {step:?} at {size:?}"));
                assert!(
                    x >= 0.0 && y >= 0.0 && x + w <= size.0 && y + h <= size.1 && h >= 24.0,
                    "{key} on {step:?} at {size:?}"
                );
            }
        }
    }
}

#[test]
fn finishing_leaves_the_wordmark_where_it_is() {
    let mut rt = at(Step::Projects, (1240.0, 780.0));
    let mark = drawn(&rt, "sidebar-wordmark");
    press(&mut rt, "onboarding-next");
    arrive(&mut rt, &mut 1.0, 9.0);
    settle(&mut rt);
    assert_eq!(drawn(&rt, "sidebar-wordmark"), mark);
}

#[test]
fn a_closed_first_run_holds_nothing() {
    let o = Onboarding::default();
    assert!(!o.is_open() && o.login.is_none() && o.recents.is_none() && o.arrival.is_none() && !o.art.loaded());
}

/// Everything written inside `key`.
fn words(rt: &Runtime<Molly>, key: &str) -> String {
    let [x, y, w, h] = drawn(rt, key).unwrap_or_else(|| panic!("{key} is on screen"));
    rt.elements()
        .into_iter()
        .filter(|e| !e.exiting && e.rect[0] >= x && e.rect[1] >= y && e.rect[0] <= x + w && e.rect[1] <= y + h)
        .filter_map(|e| e.text)
        .collect::<Vec<_>>()
        .join(" ")
}

/// Someone with no agent reads what each one asks for, and installs one with one key. It says so
/// when that didn't work, with what the installer wrote and the way to try again.
#[test]
fn an_agent_is_installed_from_its_row() {
    let mut s = hermetic();
    scenes::others(&mut s);
    s.agent_auth.clear();
    let mut rt = window(s, (1240.0, 800.0));
    assert!(words(&rt, "onboarding-opencode-row").contains("Free to start"));
    let top = |rt: &Runtime<Molly>, id: &str| drawn(rt, &format!("onboarding-{id}-row")).unwrap()[1];
    assert!(top(&rt, "opencode") < top(&rt, "claude"), "the one that asks for nothing comes first");

    press(&mut rt, "onboarding-install-claude");
    let install =
        |rt: &Runtime<Molly>| rt.state.onboarding.installs.iter().map(|i| (i.agent, i.stage)).collect::<Vec<_>>();
    assert_eq!(install(&rt), [("claude", Stage::Running)]);
    assert!(words(&rt, "onboarding-claude-row").contains("Installing"));
    assert!(rt.find("onboarding-terminal").is_none(), "what it writes is there for whoever asks");
    press(&mut rt, "onboarding-claude-terminal");
    assert!(rt.find("onboarding-terminal").is_some());
    press(&mut rt, "onboarding-claude-terminal");

    let terminal = rt.state.onboarding.installs[0].terminal.unwrap();
    rt.update(|s, _| s.finish_account_login(terminal, true));
    settle(&mut rt);
    assert!(
        matches!(install(&rt)[..], [("claude", Stage::Failed(_))]),
        "an installer that ends well may have left nothing"
    );
    let place = words(&rt, "onboarding-place-claude");
    assert!(place.contains("Couldn’t install") && place.contains("Its installer stopped early."), "{place}");
    assert!(rt.find("onboarding-terminal").is_none(), "plain words first, and what it wrote for whoever asks");
    press(&mut rt, "onboarding-claude-terminal");
    assert!(rt.find("onboarding-terminal").is_some());
    assert!(rt.find("onboarding-claude-guide").is_some());

    press(&mut rt, "onboarding-install-claude");
    assert_eq!(install(&rt), [("claude", Stage::Running)]);
    assert!(rt.state.shells.iter().all(|shell| shell.id != terminal), "the first try's terminal went with it");
    press(&mut rt, "onboarding-claude-cancel");
    assert!(rt.state.onboarding.installs.is_empty() && rt.state.shells.is_empty());
    assert!(rt.find("onboarding-install-claude").is_some());
}

/// Molly sees the agent come, usually before its installer has ended.
#[cfg(unix)]
#[test]
fn an_installed_agent_takes_its_place_and_its_terminal_goes() {
    let mut s = hermetic();
    crate::agent_watch::scenes::setup_first(&mut s);
    let mut rt = window(s, (1240.0, 800.0));
    press(&mut rt, "onboarding-others");
    press(&mut rt, "onboarding-install-codex");
    press(&mut rt, "onboarding-codex-terminal");
    let terminal = rt.state.onboarding.installs[0].terminal.unwrap();
    assert_eq!(rt.state.step_terminal(), Some(terminal));
    rt.update(|s, tx| {
        s.tick_agent_watch(2.0, tx);
        s.look_for_agents(false);
    });
    settle(&mut rt);
    assert!(rt.state.providers.iter().any(|p| p.id == "codex" && p.path.is_some()));
    assert!(rt.find("onboarding-terminal").is_none() && rt.find("onboarding-codex-cancel").is_none());
    assert_eq!(rt.state.onboarding.installs.len(), 1, "the installer still has its last steps to do");
    rt.update(|s, _| s.finish_account_login(terminal, true));
    assert!(rt.state.onboarding.installs.is_empty() && rt.state.shells.is_empty());
}

#[test]
fn an_install_goes_on_after_setup_is_closed_and_says_if_it_fails() {
    let mut s = hermetic();
    scenes::installing(&mut s);
    let going = s.onboarding.installs.iter().find(|i| i.agent == "opencode").and_then(|i| i.terminal).unwrap();
    s.close_onboarding();
    assert_eq!(s.onboarding.installs.iter().map(|i| i.agent).collect::<Vec<_>>(), ["opencode"]);
    assert_eq!(s.shells.iter().map(|shell| shell.id).collect::<Vec<_>>(), [going], "a failed one is put away");
    // The sheet its box opens lists it, so its row says it. Anywhere else a message does.
    s.toast = None;
    scenes::sheet(&mut s);
    s.finish_account_login(going, true);
    assert!(s.toast.is_none() && matches!(s.install_of("opencode").map(|i| i.stage), Some(Stage::Failed(_))));
    s.install_agent("opencode");
    s.overlay = None;
    s.open_settings(crate::state::SettingsSection::General);
    let again = s.install_of("opencode").and_then(|i| i.terminal).unwrap();
    s.finish_account_login(again, true);
    assert!(s.toast.as_ref().is_some_and(|t| t.message.starts_with("Couldn’t install OpenCode. Its installer")));
}

/// An error about the step being left would sit over the next one's keys, and one about a folder
/// over the folder chosen since.
#[test]
fn an_error_goes_with_what_it_was_about() {
    let mut rt = at(Step::Projects, (1240.0, 800.0));
    let fail = |rt: &mut Runtime<Molly>| {
        rt.update(|s, _| s.pick_folder_without_portal("Open folder", "no portal".into(), |_, _| {}))
    };
    fail(&mut rt);
    assert!(rt.state.toast.is_some());
    rt.update(|s, tx| {
        s.open_add_project();
        s.ask_for_folder(tx);
    });
    assert!(rt.state.toast.is_none(), "asking again starts over");
    fail(&mut rt);
    rt.update(|s, _| s.go_to_step(Step::Agents));
    assert!(rt.state.toast.is_none());
    rt.update(|s, _| {
        s.toast =
            Some(crate::state::Toast { message: "Removed notes".into(), undo: true, open_chat: None, offer: None });
        s.go_to_step(Step::Projects);
    });
    assert!(rt.state.toast.is_some(), "a way back is still wanted");
}

/// Two folders, "site" and "notes", with a new chat in each and an old one in the first. Setup is
/// on Projects with "site" chosen.
fn with_claude_chats(name: &str, again: bool) -> (Runtime<Molly>, std::path::PathBuf, [String; 2]) {
    // Not in the temporary folder, whose chats belong to no project.
    let root = std::env::current_dir().unwrap().join("target").join(format!("setup-{name}-{}", std::process::id()));
    let folders = ["site", "notes"].map(|folder| root.join(folder));
    for folder in &folders {
        std::fs::create_dir_all(folder).unwrap();
    }
    let paths = folders.map(|folder| folder.to_string_lossy().into_owned());
    let chats = root.join("claude/projects/-p");
    std::fs::create_dir_all(&chats).unwrap();
    for (id, cwd, days) in [("new", &paths[0], 1), ("old", &paths[0], 90), ("other", &paths[1], 1)] {
        let (y, m, d) = crate::pull_requests::civil_from_days(crate::clock::now().div_euclid(86_400) - days);
        let record = serde_json::json!({ "type": "user", "message": { "role": "user", "content": format!("The {id} one") }, "uuid": "a", "parentUuid": null,
            "isSidechain": false, "timestamp": format!("{y}-{m:02}-{d:02}T12:00:00Z"), "entrypoint": "cli", "cwd": cwd, "sessionId": id, "version": "2.1.357" });
        std::fs::write(chats.join(format!("{id}.jsonl")), format!("{record}\n")).unwrap();
    }
    let mut s = hermetic();
    s.bring_in.homes =
        Some(vec![crate::bring_in::Home { agent: "claude", account: String::new(), path: root.join("claude") }]);
    scenes::at(&mut s, Step::Projects);
    if again {
        s.close_onboarding();
        s.replay_onboarding();
        s.go_to_step(Step::Projects);
    }
    (s.onboarding.recents, s.onboarding.worked_in) = (Some(Vec::new()), Some(Vec::new()));
    s.toggle_step_folder(&paths[0]);
    (window(s, (1240.0, 780.0)), root, paths)
}

fn titles(rt: &Runtime<Molly>) -> Vec<&str> {
    rt.state.threads.iter().map(|t| t.title.as_str()).collect()
}

fn end(rt: &mut Runtime<Molly>) {
    while rt.state.onboarding.is_open() {
        press(rt, "onboarding-next");
    }
}

#[test]
fn the_projects_chosen_bring_their_recent_chats_along() {
    let (mut rt, root, paths) = with_claude_chats("along", false);
    let row = |rt: &Runtime<Molly>, path: &str| words(rt, &format!("onboarding-folder-{path}"));
    assert_eq!(row(&rt, &paths[0]), "site 1 chat", "not the old one");
    rt.update(|s, _| s.toggle_step_folder(&paths[1]));
    settle(&mut rt);
    assert_eq!(row(&rt, &paths[1]), "notes 1 chat");
    rt.update(|s, _| s.toggle_step_folder(&paths[1]));
    settle(&mut rt);
    assert!(rt.state.threads.is_empty(), "nothing is copied before setup ends");
    end(&mut rt);
    assert_eq!(titles(&rt), ["The new one"]);
    let project = rt.state.projects.iter().find(|p| p.path == paths[0]).unwrap().id;
    assert_eq!(rt.state.threads[0].project, Some(project));
    assert_eq!((&rt.state.route, rt.state.active_thread), (&Route::Chat, None), "it still ends on a new chat");
    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn chats_stay_where_they_are_unless_their_folder_was_kept() {
    let (mut rt, root, paths) = with_claude_chats("none", false);
    rt.update(|s, _| s.toggle_step_folder(&paths[0]));
    settle(&mut rt);
    end(&mut rt);
    assert!(titles(&rt).is_empty() && rt.state.projects.is_empty());
    let _ = std::fs::remove_dir_all(&root);

    let (mut rt, root, _) = with_claude_chats("before", false);
    rt.update(|s, _| {
        s.go_to_step(Step::Agents);
        s.close_onboarding();
    });
    assert!(titles(&rt).is_empty(), "left before the step that asks");
    let _ = std::fs::remove_dir_all(&root);

    // A project from before setup opened again has the chats it has.
    let (mut rt, root, paths) = with_claude_chats("again", true);
    let id = rt.state.projects[0].id;
    rt.update(|s, _| {
        s.onboarding.kept.push(id);
        s.onboarding.recents.as_mut().unwrap().retain(|r| r.path != paths[0]);
    });
    settle(&mut rt);
    assert!(rt.find(&format!("onboarding-folder-{}", paths[0])).is_none(), "nothing to ask about it");
    end(&mut rt);
    assert!(titles(&rt).is_empty() && rt.state.projects.len() == 1);
    let _ = std::fs::remove_dir_all(&root);
}

/// No browser came up, or its page was closed. The agent writes the address where nobody looks.
#[test]
fn a_sign_in_that_goes_on_says_where_its_page_is_and_moves_nothing() {
    for address in [true, false] {
        let mut s = hermetic();
        scenes::signing_in(&mut s);
        let id = 7;
        let said = if address { "If the browser didn't open, visit: https://a.example/x" } else { "Opening browser" };
        let size = crate::terminal::Fit::new(500.0, 200.0, 1.0);
        let shell = crate::terminal::Shell::fixture(id, "/", said.as_bytes(), &size, true, s.jobs.sender());
        s.shells.push(shell);
        s.onboarding.login.as_mut().unwrap().terminal = id;
        let mut rt = window(s, (1240.0, 780.0));
        rt.poll = Some(crate::poll);
        settle(&mut rt);
        let place = |rt: &Runtime<Molly>| {
            let keyed = rt.elements().into_iter().filter_map(|e| Some((e.key?, e.rect)));
            keyed.filter(|(key, _)| key.contains("onboarding-")).collect::<Vec<_>>()
        };
        let before = place(&rt);
        assert!(words(&rt, "onboarding-claude-row").contains("Finish in your browser"));
        rt.frame(super::LATE + 1.0);
        settle(&mut rt);
        assert_eq!(words(&rt, "onboarding-claude-row").contains(super::NO_PAGE), address);
        assert_eq!(place(&rt), before);
        press(&mut rt, "onboarding-claude-terminal");
        assert_eq!(words(&rt, "onboarding-claude-row").contains(super::OPEN_PAGE), address);
    }
}
