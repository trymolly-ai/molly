//! Headless interaction tests covering Molly's pages, settings, popovers, dialogs,
//! composer pickers, thread actions, and workspace tools.

use rune::{Env, Key, KeyEvent, Mods, Runtime};

use crate::shell::view;
use crate::state::{
    ChipRef, ColorMode, ComposerMenuKind, EnvMode, InteractionMode, Molly, Overlay, Permission, RailTab, Route,
    SettingsSection,
};

/// Molly with no real harnesses attached, so no test can start an agent on this machine.
pub fn hermetic() -> Molly {
    let mut s = Molly::default();
    // Preparing a picture is work of its own; tests that want one choose it (`backdrop::tests`).
    s.settings.backdrop.source = crate::backdrop::Source::Off;
    s
}

/// An agent that is installed (at a path nothing runs) and on.
pub fn turn_on(p: &mut crate::state::ProviderInfo) {
    p.path.get_or_insert_with(|| std::path::PathBuf::from(format!("/nonexistent/{}", p.id)));
    p.installed = true;
    p.enabled = true;
}

/// Every agent is, so any chat's box can send.
pub fn agents_on(s: &mut Molly) {
    s.providers.iter_mut().for_each(turn_on);
}

fn runtime() -> Runtime<Molly> {
    let mut rt = Runtime::new(hermetic(), view, (1240.0, 780.0), Env::new(false, 1.0));
    rt.frame(0.0);
    rt
}

/// With `MOLLY_SNAP_DIR` set, saves the rail as `<name>.png` there once motion settles.
fn snap(rt: &mut Runtime<Molly>, name: &str) {
    let Ok(dir) = std::env::var("MOLLY_SNAP_DIR") else { return };
    for _ in 0..90 {
        rt.frame(1.0 / 60.0);
    }
    let px = rt.capture_subtree_pixels("rail-sheet").expect("the rail draws");
    let (width, height, rgba) = px.to_rgba().expect("the rail has pixels");
    let png = rune::FramePixels { width, height, scale: 2.0, rgba: rgba.into() }.to_png().expect("the rail encodes");
    std::fs::write(std::path::Path::new(&dir).join(format!("{name}.png")), png).unwrap();
}

pub(crate) fn click(rt: &mut Runtime<Molly>, key: &str) {
    // Rows near the bottom of a long page sit below the fold: reveal first, then click. While a page
    // makes room for something, what's still sliding by would take the press.
    rt.update(|_, tx| tx.scroll_into_view(key));
    for _ in 0..120 {
        let Some((x, y)) = rt.find(key) else { break };
        if rt.elements_at(x, y).first().is_some_and(|e| e.path().contains(key)) {
            break;
        }
        rt.frame(1.0 / 60.0);
    }
    let (x, y) = rt.find(key).unwrap_or_else(|| panic!("{key} should be on screen"));
    rt.pointer_down(x, y);
    rt.pointer_up(x, y);
    rt.frame(0.0);
}

#[test]
fn sidebar_navigates_between_all_pages_and_settings() {
    let mut rt = runtime();
    assert_eq!(rt.state.route, Route::Chat);

    click(&mut rt, "nav-pull-requests");
    assert_eq!(rt.state.route, Route::PullRequests);

    // One press at the sidebar's foot opens Settings, and the same key closes it.
    click(&mut rt, "sidebar-settings");
    assert_eq!(rt.state.route, Route::Settings(SettingsSection::General));
    click(&mut rt, "sidebar-settings");
    assert_eq!(rt.state.route, Route::PullRequests);
    click(&mut rt, "sidebar-settings");

    click(&mut rt, "settings-nav-appearance");
    assert_eq!(rt.state.route, Route::Settings(SettingsSection::Appearance));

    click(&mut rt, "theme-dark");
    assert_eq!(rt.state.settings.color_mode, ColorMode::Dark);
    assert!(rt.state.is_dark(false));

    click(&mut rt, "settings-back");
    assert_eq!(rt.state.route, Route::PullRequests);
}

#[test]
fn command_palette_and_help_popover_open_and_navigate() {
    let mut rt = runtime();
    click(&mut rt, "nav-search");
    assert_eq!(rt.state.overlay, Some(Overlay::CommandPalette));
    assert!(
        rt.find("palette-search").is_some() && rt.find("palette-list").is_none(),
        "only the field before the first chat"
    );
    rt.update(|s, _| s.overlay = None);
    rt.frame(0.0);
    find_command(&mut rt, "pull");
    click(&mut rt, "cmd-prs");
    assert_eq!(rt.state.route, Route::PullRequests);
    assert_eq!(rt.state.overlay, None);

    // Help footer now opens Help popover menu
    click(&mut rt, "sidebar-help");
    assert_eq!(rt.state.overlay, Some(Overlay::HelpMenu));
    click(&mut rt, "help-shortcuts");
    assert_eq!((rt.state.route, rt.state.overlay), (Route::Settings(SettingsSection::Shortcuts), None));
    rt.update(|s, _| s.leave_settings_page());
    assert_eq!(rt.state.route, Route::PullRequests, "back to where it was asked for");
}

/// Search, with `words` in its field.
fn find_command(rt: &mut Runtime<Molly>, words: &str) {
    click(rt, "nav-search");
    rt.update(|s, _| s.palette_query = rune::TextEdit::new(words));
    rt.frame(0.0);
}

/// `runtime()` with the window's own shortcuts (⌘K, ⌘/, Esc) wired as `main.rs` wires them.
fn keyed_runtime() -> Runtime<Molly> {
    let mut rt = runtime();
    rt.on_key = Some(crate::shell::on_key);
    rt
}

pub(crate) fn press(rt: &mut Runtime<Molly>, key: Key, mods: Mods) {
    rt.key(KeyEvent { key, mods });
    rt.frame(0.0);
}

fn cmd() -> Mods {
    Mods { cmd: true, ..Mods::default() }
}

#[test]
fn anchored_help_menu_takes_and_returns_keyboard_focus() {
    let mut rt = keyed_runtime();
    rt.update(|_, tx| tx.focus("sidebar-help", true));
    press(&mut rt, Key::Text(" ".into()), Mods::default());
    assert_eq!(rt.state.overlay, Some(Overlay::HelpMenu));
    rt.update(|_, tx| assert_eq!(tx.focused(), Some("help-shortcuts")));
    press(&mut rt, Key::Tab, Mods::default());
    rt.update(|_, tx| assert_eq!(tx.focused(), Some("help-report")));
    press(&mut rt, Key::Escape, Mods::default());
    assert_eq!(rt.state.overlay, None);
    rt.update(|_, tx| assert_eq!(tx.focused(), Some("sidebar-help")));
    press(&mut rt, Key::Text(" ".into()), Mods::default());
    press(&mut rt, Key::Text(" ".into()), Mods::default());
    assert_eq!(rt.state.route, Route::Settings(SettingsSection::Shortcuts));
}

#[test]
fn chat_title_opens_actions_and_rename_starts_at_the_first_letter() {
    for (width, title, mode) in [
        (900.0, "testestestestestestest".to_owned(), ColorMode::Light),
        (560.0, "Résumé · ".repeat(16), ColorMode::Dark),
    ] {
        let mut rt = keyed_runtime();
        rt.set_system_reduced_motion(true);
        rt.set_viewport((width, 600.0), 1.0);
        rt.update(|s, _| {
            s.settings.color_mode = mode;
            s.threads.push(crate::thread::Thread::new(1, title.clone(), None));
            s.active_thread = Some(1);
        });
        rt.frame(0.016);
        let trigger = rect_of(&rt, "thread-menu-trigger");
        let tools = rect_of(&rt, "chat-header-trailing");
        assert!(trigger[0] + trigger[2] <= tools[0]);
        click(&mut rt, "thread-menu-trigger");
        let menu = rect_of(&rt, "thread-menu-card");
        assert!((menu[0] - trigger[0]).abs() <= 1.0 && menu[1] >= trigger[1] + trigger[3]);
        snap_window(&mut rt, &format!("chat-title-{width}"));
        click(&mut rt, "chat-menu-rename");
        rt.update(|s, tx| tx.focus(s.pending_focus.take().unwrap(), false));
        rt.frame(0.016);
        let field = rect_of(&rt, crate::state::RENAME_FIELD);
        assert!(rt.find("rename-save").is_none());
        assert!(field[2] >= 120.0 && field[0] + field[2] <= tools[0], "{field:?} {tools:?}");
        // The words, and the key that has the agent write them.
        if width == 900.0 {
            assert!(field[2] < 208.0);
        }
        assert_eq!(rt.state.rename_input.selected(), title);
        assert_eq!(rt.state.rename_input.focus, 0);
        snap_window(&mut rt, &format!("rename-{width}"));
        press(&mut rt, Key::Text("New title".into()), Mods::default());
        assert!(rect_of(&rt, crate::state::RENAME_FIELD)[2] < field[2]);
        press(&mut rt, Key::Enter, Mods::default());
        assert_eq!(rt.state.threads[0].title, "New title");
        for cancel in [true, false] {
            rt.update(|s, _| s.begin_rename(1));
            rt.frame(0.016);
            rt.update(|s, tx| tx.focus(s.pending_focus.take().unwrap(), false));
            rt.frame(0.016);
            press(&mut rt, Key::Text("Changed".into()), Mods::default());
            if cancel {
                press(&mut rt, Key::Escape, Mods::default());
            } else {
                rt.pointer_down(width - 72.0, 130.0);
                rt.pointer_up(width - 72.0, 130.0);
                rt.frame(0.016);
            }
            assert_eq!(rt.state.renaming_thread, None, "width={width}, cancel={cancel}");
            assert_eq!(rt.state.threads[0].title, if cancel { "New title" } else { "Changed" });
        }
    }
}

#[test]
fn header_snooze_stays_anchored_to_the_chat_header() {
    let mut rt = keyed_runtime();
    rt.update(|s, tx| {
        s.threads.push(crate::thread::Thread::new(1, "Scratch chat".into(), None));
        s.active_thread = Some(1);
        tx.focus("thread-menu-trigger", true);
    });
    rt.frame(0.0);
    press(&mut rt, Key::Text(" ".into()), Mods::default());
    click(&mut rt, "chat-menu-snooze");
    let [x, y, _, _] = rect_of(&rt, "snooze-menu-card");
    let [header_x, header_y, _, header_h] = rect_of(&rt, "thread-menu-trigger");
    assert!((x - header_x).abs() <= 1.0, "Snooze must line up with the header menu trigger: {x}, {header_x}");
    assert!(y >= header_y + header_h, "Snooze must open below the header trigger");
    press(&mut rt, Key::Escape, Mods::default());
    rt.update(|_, tx| assert_eq!(tx.focused(), Some("thread-menu-trigger")));
}

#[test]
fn anchored_menu_tab_stays_inside_until_dismissed() {
    for (trigger, panel) in [
        ("sidebar-chats-sort", "sort-menu-card"),
        ("composer-model", "popover-model"),
        ("launch-project", "popover-env"),
        ("composer-add", "popover-add"),
    ] {
        let mut rt = keyed_runtime();
        rt.update(|s, _| turn_on(&mut s.providers[0]));
        rt.frame(0.0);
        if trigger == "sidebar-chats-sort" {
            rt.update(|s, _| {
                s.threads.push(crate::thread::Thread::new(1, "Scratch chat".into(), None));
                s.chat_pinned_only = true;
            });
            rt.frame(0.0);
        }
        rt.update(|_, tx| tx.focus(trigger, true));
        rt.frame(0.0);
        rt.update(|_, tx| assert_eq!(tx.focused(), Some(trigger)));
        press(&mut rt, Key::Text(" ".into()), Mods::default());
        for _ in 0..10 {
            rt.update(|_, tx| assert!(tx.focus_within(panel), "{panel}: {:?}", tx.focused()));
            press(&mut rt, Key::Tab, Mods::default());
        }
        press(&mut rt, Key::Escape, Mods::default());
        assert_eq!(rt.state.overlay, None, "{panel}");
    }
}

#[test]
fn the_arrow_keys_move_through_a_menu() {
    for (trigger, panel) in [
        ("sidebar-chats-sort", "sort-menu-card"),
        ("thread-menu-trigger", "thread-menu-card"),
        ("composer-add", "popover-add"),
        ("permission", "popover-permission"),
        ("when-agents-ask", "when-agents-ask-menu"),
    ] {
        let mut rt = keyed_runtime();
        rt.update(|s, _| {
            agents_on(s);
            s.threads.push(crate::thread::Thread::new(1, "Scratch chat".into(), None));
            s.active_thread = Some(1);
            // The box says it, and opens its menu, while an agent may act without asking.
            s.permission = Permission::FullAccess;
            if trigger == "when-agents-ask" {
                s.open_settings(crate::state::SettingsSection::Chats);
            }
        });
        rt.frame(0.0);
        rt.update(|_, tx| tx.focus(trigger, true));
        rt.frame(0.0);
        press(&mut rt, Key::Text(" ".into()), Mods::default());
        rt.settle_all();
        let mut step = |key: Key| {
            press(&mut rt, key, Mods::default());
            rt.settle_all();
            let mut on = None;
            rt.update(|_, tx| {
                assert!(tx.focus_within(panel), "{panel}: {:?}", tx.focused());
                on = tx.focused().map(str::to_owned);
            });
            on.unwrap()
        };
        let first = step(Key::Up);
        let next = step(Key::Down);
        assert_ne!(next, first, "{panel}");
        assert_ne!(step(Key::Down), next, "{panel}");
        assert_eq!(step(Key::Up), next, "{panel}");
        assert_eq!(step(Key::Up), first, "{panel}");
    }
}

#[test]
fn command_palette_takes_typing_at_once_and_enter_runs_the_match() {
    let mut rt = keyed_runtime();
    press(&mut rt, Key::Command('k'), cmd());
    assert_eq!(rt.state.overlay, Some(Overlay::CommandPalette));
    // No click: the search field already has focus.
    press(&mut rt, Key::Text("missing-command-xyz".into()), Mods::default());
    click(&mut rt, "palette-search-clear-button");
    assert!(rt.state.palette_query.text.is_empty());
    assert!(rt.find("palette-search-clear-button").is_none());
    press(&mut rt, Key::Text("pull".into()), Mods::default());
    assert_eq!(rt.state.palette_query.text, "pull");
    press(&mut rt, Key::Enter, Mods::default());
    assert_eq!(rt.state.route, Route::PullRequests);
    assert_eq!(rt.state.overlay, None);
}

/// How far the middle of search is from the middle of the page beside the sidebar.
fn search_off_the_page(rt: &Runtime<Molly>) -> f32 {
    let [x, _, w, _] = rect_of(rt, "command-palette");
    let [left, _, width, _] = rect_of(rt, "main-sheet");
    x + w / 2.0 - left - width / 2.0
}

#[test]
fn search_opens_over_the_middle_of_the_page_not_of_the_window() {
    let mut rt = keyed_runtime();
    rt.set_viewport((1440.0, 900.0), 1.0);
    rt.frame(0.0);
    let middle = |rt: &Runtime<Molly>| {
        let [x, _, w, _] = rect_of(rt, "command-palette");
        x + w / 2.0
    };
    press(&mut rt, Key::Command('k'), cmd());
    rt.settle_all();
    assert!(rt.state.sidebar_visible() && middle(&rt) > 800.0, "beside the sidebar: {}", middle(&rt));
    assert!(search_off_the_page(&rt).abs() < 1.0);

    // The sidebar closes under it, and the two go to the middle of the window as one.
    rt.update(|s, _| s.toggle_sidebar());
    for _ in 0..60 {
        rt.frame(1.0 / 60.0);
        assert!(search_off_the_page(&rt).abs() < 1.5, "{} off the page on the way", search_off_the_page(&rt));
    }
    rt.settle_all();
    assert!((middle(&rt) - 720.0).abs() < 1.0, "{}", middle(&rt));

    // The tools take their side of the window from the page.
    rt.update(|s, _| {
        s.toggle_sidebar();
        s.rail.toggle();
    });
    rt.frame(1.0 / 60.0);
    rt.settle_all();
    assert!(rt.find("rail-edge").is_some(), "the tools are open");
    assert!(
        search_off_the_page(&rt).abs() < 1.0,
        "{} off, {:?} on {:?}",
        search_off_the_page(&rt),
        rect_of(&rt, "command-palette"),
        rect_of(&rt, "main-sheet")
    );

    // A page narrower than search: it stays whole and in the window.
    for width in [1000.0, 840.0, 680.0, 480.0] {
        rt.set_viewport((width, 600.0), 1.0);
        rt.frame(0.0);
        rt.settle_all();
        let [x, _, w, _] = rect_of(&rt, "command-palette");
        assert!(
            (w - 540.0_f32.min(width - 32.0)).abs() < 1.0 && x >= 15.9 && x + w <= width - 15.9,
            "{x} + {w} in {width}"
        );
    }
}

#[test]
fn dialogs_open_over_the_middle_of_the_page_too() {
    use Overlay::*;
    for (overlay, key) in [
        (ConfirmDelete(1), "dialog-confirm-delete"),
        (CiLog, "ci-log-dialog"),
        (CloneRepo, "clone-repo-dialog"),
        (CreatePr, "pr-create"),
        (GitHubSignIn, "github-sign-in"),
        (Update, "update-dialog"),
        (Agents { send: false }, "agents-sheet"),
    ] {
        let mut s = hermetic();
        s.threads.push(crate::thread::Thread::new(1, "Review changes".into(), None));
        s.ci_log = Some(crate::pr_detail::CiLog {
            url: "https://github.com/o/r/actions/runs/42".into(),
            request: 1,
            result: Some(Ok("Check output\n".repeat(80))),
        });
        s.overlay = Some(overlay);
        let mut rt = Runtime::new(s, view, (1440.0, 900.0), Env::new(false, 1.0));
        rt.set_system_reduced_motion(true);
        // In a small window the card goes over the sidebar before it goes over the window's edge.
        for (size, sidebar) in
            [((1440.0, 900.0), true), ((1440.0, 900.0), false), ((900.0, 600.0), true), ((480.0, 600.0), true)]
        {
            rt.set_viewport(size, 1.0);
            rt.update(|s, _| {
                if s.sidebar.is_open() != sidebar {
                    s.sidebar.toggle();
                }
            });
            rt.frame(1.0 / 60.0);
            rt.settle_all();
            let [x, y, w, h] = rect_of(&rt, key);
            let [left, _, width, _] = rect_of(&rt, "main-sheet");
            assert!(
                x >= 15.9 && x + w <= size.0 - 15.9 && y >= 15.9 && y + h <= size.1 - 15.9,
                "{key} {x} {y} {w} {h} in {size:?}"
            );
            if size.0 > 1000.0 {
                assert!((x + w / 2.0 - left - width / 2.0).abs() < 1.0, "{key} {x} {w} on {left} {width}");
            }
        }
    }
}

#[test]
fn command_palette_finds_open_settings_by_its_displayed_label() {
    let mut rt = keyed_runtime();
    press(&mut rt, Key::Command('k'), cmd());
    press(&mut rt, Key::Text("Open Settings".into()), Mods::default());
    assert!(rt.find("cmd-settings").is_some());
    press(&mut rt, Key::Enter, Mods::default());
    assert_eq!(rt.state.route, Route::Settings(SettingsSection::General));
    assert_eq!(rt.state.overlay, None);
}

#[test]
fn palette_opens_the_requested_tool_instead_of_toggling_the_previous_one() {
    let mut rt = keyed_runtime();
    for (query, tool) in [
        ("terminal", RailTab::Terminal),
        ("files", RailTab::Files),
        ("diff", RailTab::Changes),
        ("browser", RailTab::Browser),
    ] {
        press(&mut rt, Key::Command('k'), cmd());
        press(&mut rt, Key::Text(query.into()), Mods::default());
        press(&mut rt, Key::Enter, Mods::default());
        assert_eq!(rt.state.rail_tab, tool);
        assert!(rt.state.rail.is_open());
        assert_eq!(rt.state.overlay, None);
    }
}

#[test]
fn command_palette_arrows_move_the_highlight_and_wrap() {
    let mut rt = keyed_runtime();
    rt.update(|s, _| {
        for id in 1..=3 {
            let mut chat = crate::thread::Thread::new(id, format!("Chat {id}"), None);
            chat.updated_at = 100 - id as u64;
            s.threads.push(chat);
        }
    });
    press(&mut rt, Key::Command('k'), cmd());
    let [_, top, _, h] = rect_of(&rt, "cmd-thread-1");
    let [x, next, _, _] = rect_of(&rt, "cmd-thread-2");
    assert!(next >= top + h + 1.0, "selection and hover touch");
    rt.pointer_move(x + 20.0, next + 10.0);
    snap_window(&mut rt, "palette-hover");
    press(&mut rt, Key::Down, Mods::default());
    press(&mut rt, Key::Down, Mods::default());
    assert_eq!(rt.state.palette_sel, 2);
    press(&mut rt, Key::Enter, Mods::default());
    assert_eq!((rt.state.active_thread, rt.state.overlay), (Some(3), None));

    // Up from the first row wraps to the last; typing starts the highlight over.
    press(&mut rt, Key::Command('k'), cmd());
    assert_eq!(rt.state.palette_sel, 0, "the palette opens on its first row");
    press(&mut rt, Key::Up, Mods::default());
    assert!(rt.state.palette_sel > 0, "Up from the top wraps to the bottom");
    press(&mut rt, Key::Text("s".into()), Mods::default());
    assert_eq!(rt.state.palette_sel, 0);
    // Esc and ⌘K both close it.
    press(&mut rt, Key::Escape, Mods::default());
    assert_eq!(rt.state.overlay, None);
    press(&mut rt, Key::Command('k'), cmd());
    press(&mut rt, Key::Command('k'), cmd());
    assert_eq!(rt.state.overlay, None, "⌘K toggles the palette shut");
    // A click outside the card closes it too.
    press(&mut rt, Key::Command('k'), cmd());
    rt.pointer_down(20.0, 760.0);
    rt.pointer_up(20.0, 760.0);
    rt.frame(0.0);
    assert_eq!(rt.state.overlay, None, "a click on the scrim closes the palette");
}

#[test]
fn dialogs_trap_focus_and_close_on_escape() {
    let mut rt = keyed_runtime();
    rt.update(|s, _| s.overlay = Some(Overlay::ConfirmArchive));
    rt.frame(0.0);
    assert!(rt.find("dialog-confirm-archive").is_some());
    press(&mut rt, Key::Escape, Mods::default());
    assert_eq!(rt.state.overlay, None);
}

#[test]
fn the_agents_a_box_asks_for_are_all_in_reach_in_a_small_window() {
    for (width, height, rail) in [(840.0, 600.0, false), (840.0, 600.0, true), (680.0, 420.0, false)] {
        let mut s = hermetic();
        if rail {
            s.rail.toggle();
        }
        let mut rt = Runtime::new(s, view, (width, height), Env::new(false, 2.0));
        rt.frame(0.0);
        rt.try_click("composer-find-agent").unwrap();
        rt.settle_all();
        let [left, top, w, h] = rect_of(&rt, "agents-sheet");
        for key in ["agents-sheet-install", "onboarding-others", "agents-sheet-close"] {
            let [x, y, bw, bh] = rect_of(&rt, key);
            assert!(
                bw >= 24.0 && bh >= 24.0 && x >= left && y >= top && x + bw <= left + w && y + bh <= top + h,
                "{key} at {width}, rail={rail}: {x},{y} {bw}x{bh}"
            );
        }
        rt.try_click("onboarding-others").unwrap();
        rt.settle_all();
        // The rest are a key away, and the sheet scrolls to them.
        rt.update(|_, tx| tx.scroll_into_view_in("agents-list", "onboarding-more-agents"));
        rt.frame(0.016);
        rt.settle_all();
        rt.try_click("onboarding-more-agents").unwrap();
        rt.settle_all();
        for p in crate::agent::PROVIDERS.iter().filter(|p| crate::installer::guide(p.id).is_some()) {
            rt.update(|_, tx| tx.scroll_into_view_in("agents-list", format!("onboarding-install-{}", p.id)));
            rt.frame(0.016);
            rt.settle_all();
            let [_, y, _, bh] = rect_of(&rt, &format!("onboarding-install-{}", p.id));
            // The sheet grew with them.
            let [_, top, _, h] = rect_of(&rt, "agents-list");
            assert!(y >= top && y + bh <= top + h, "{} at {width}x{height}: {y}", p.id);
        }
        rt.try_click("agents-sheet-close").unwrap();
        rt.frame(0.016);
        assert!(rt.find("composer-input").is_some());
    }
}

#[test]
fn short_windows_scroll_the_results_not_the_dialog_header() {
    let mut s = hermetic();
    s.open_palette();
    s.palette_query = rune::TextEdit::new("o");
    let mut rt = Runtime::new(s, view, (680.0, 420.0), Env::new(false, 1.0));
    rt.frame(0.016);
    let [_, y, _, h] = rect_of(&rt, "command-palette");
    let [_, top, _, height] = rect_of(&rt, "palette-list");
    assert!(
        y >= 8.0 && y + h <= 412.0 && top >= y + 44.0 && height >= 120.0 && top + height <= y + h + 0.1,
        "{y} + {h}, list {top} + {height}"
    );
}

/// The node an assistive client reads for `key`.
fn a11y_node(rt: &Runtime<Molly>, key: &str) -> serde_json::Value {
    fn find(n: &serde_json::Value, key: &str) -> Option<serde_json::Value> {
        if n.get("key").and_then(|k| k.as_str()) == Some(key) {
            return Some(n.clone());
        }
        n.get("children")?.as_array()?.iter().find_map(|c| find(c, key))
    }
    find(&rt.accessibility_json(), key).unwrap_or_else(|| panic!("{key} is in the accessibility tree"))
}

#[test]
fn reasoning_is_a_menu_of_levels_beside_the_model() {
    let mut s = hermetic();
    turn_on(&mut s.providers[0]);
    s.choose_model("claude-opus-5-5");
    let mut rt = Runtime::new(s, view, (840.0, 600.0), Env::new(false, 1.0));
    rt.frame(0.0);
    let chip = rect_of(&rt, "composer-effort");
    assert!(
        chip[2] >= 28.0 && chip[3] >= 28.0 && chip[0] > rect_of(&rt, "composer-model")[0],
        "a full target beside the model"
    );
    let current = rt.state.turn_effort();
    let states = |node: &serde_json::Value| {
        node["states"]
            .as_array()
            .map_or_else(Vec::new, |s| s.iter().filter_map(|v| v.as_str().map(str::to_owned)).collect::<Vec<_>>())
    };
    let chip_node = a11y_node(&rt, "composer-effort");
    assert_eq!(chip_node["name"], "Reasoning · High");
    assert!(states(&chip_node).contains(&"collapsed".to_owned()));
    click(&mut rt, "composer-effort");
    assert_eq!(rt.state.overlay, Some(Overlay::ComposerMenu(ComposerMenuKind::Reasoning)));
    assert!(states(&a11y_node(&rt, "composer-effort")).contains(&"expanded".to_owned()));
    let levels = rt.state.effort_levels();
    assert!(levels.len() >= 3);
    for level in &levels {
        let row = rect_of(&rt, &format!("effort-{level}"));
        assert!(row[3] >= 28.0, "{level} is a full row");
        let node = a11y_node(&rt, &format!("effort-{level}"));
        assert_eq!(node["role"], "menu-item-radio", "{level}");
        assert_eq!(states(&node).contains(&"checked".to_owned()), *level == current, "only {current} is checked");
    }
    // The keyboard picks a level the same way a press does, and the menu closes behind it.
    rt.update(|_, tx| tx.focus("effort-low", true));
    rt.frame(0.0);
    press(&mut rt, Key::Text(" ".into()), Mods::default());
    assert_eq!(rt.state.turn_effort(), "low");
    assert_eq!(rt.state.overlay, None);
    assert!(a11y_node(&rt, "composer-effort")["name"].as_str().unwrap().contains("Low"));
    // Reasoning lives only in its own menu: the model menu is models and the model's switches.
    click(&mut rt, "composer-model");
    assert!(rt.find("effort-low").is_none() && rt.find("effort-slider").is_none());
}

#[test]
fn the_reasoning_menu_opens_on_the_current_level_and_the_arrows_move_from_it() {
    let mut s = hermetic();
    turn_on(&mut s.providers[0]);
    s.choose_model("claude-opus-5-5");
    s.ultracode = true;
    let mut rt = Runtime::new(s, view, (840.0, 600.0), Env::new(false, 1.0));
    rt.frame(0.0);
    assert_eq!(
        a11y_node(&rt, "composer-effort")["name"],
        "Reasoning · High, with Ultracode",
        "the icon's dot has words too"
    );
    click(&mut rt, "composer-effort");
    rt.frame(0.0);
    press(&mut rt, Key::Up, Mods::default());
    press(&mut rt, Key::Text(" ".into()), Mods::default());
    assert_eq!(rt.state.turn_effort(), "medium", "one up from High");
    assert_eq!(rt.state.overlay, None);
}

/// Where you are is a neutral fill and bright ink: no coloured stripe before a row, tab or
/// pane header, in the sidebar, a split, its compact tabs or Settings.
#[test]
fn selection_is_a_fill_never_an_accent_stripe() {
    let stripes = |rt: &Runtime<Molly>| -> Vec<String> {
        rt.elements()
            .into_iter()
            .filter(|e| !e.exiting && e.fill.a > 0.5 && e.rect[2] <= 4.0 && e.rect[3] >= 8.0)
            .filter(|e| (e.fill.r - e.fill.g).abs() > 0.04 || (e.fill.g - e.fill.b).abs() > 0.04)
            .map(|e| e.path)
            .collect()
    };
    for mode in [ColorMode::Light, ColorMode::Dark] {
        let mut s = hermetic();
        s.settings.color_mode = mode;
        crate::panes::scenes::grid(&mut s);
        let mut rt = Runtime::new(s, view, (1440.0, 900.0), Env::new(false, 1.0));
        rt.frame(0.0);
        assert!(rt.find("pane-bar-1").is_some() && stripes(&rt).is_empty(), "grid: {:?}", stripes(&rt));
        rt.set_viewport((680.0, 420.0), 1.0);
        rt.frame(0.0);
        assert!(rt.find("split-tabs").is_some() && stripes(&rt).is_empty(), "compact tabs: {:?}", stripes(&rt));
        rt.update(|s, _| s.open_settings(SettingsSection::General));
        rt.frame(0.0);
        assert!(stripes(&rt).is_empty(), "settings: {:?}", stripes(&rt));
    }
}

#[test]
fn model_menu_fits_short_lists_and_keeps_provider_settings_beside_search() {
    for dark in [true, false] {
        let mut s = hermetic();
        turn_on(&mut s.providers[0]);
        s.models.retain(|m| m.id == "claude-opus-5-5");
        s.choose_model("claude-opus-5-5");
        let mut rt = Runtime::new(s, view, (960.0, 760.0), Env::new(dark, 1.0));
        rt.frame(0.0);
        rt.try_click("composer-model").unwrap();
        // The list grows the last bit as it opens, so it's measured once it's still.
        for _ in 0..60 {
            rt.frame(1.0 / 60.0);
        }
        let rect = |rt: &Runtime<Molly>, key: &str| {
            rt.elements().into_iter().find(|e| e.key.as_deref() == Some(key)).unwrap().rect
        };
        let short = rect(&rt, "models");
        assert_eq!(rect(&rt, "thumb")[3], 0.0);
        let trigger = rect(&rt, "composer-model");
        let end = |[_, y, _, h]: [f32; 4]| y + h;
        let foot = end(rect(&rt, "popover-model"));
        assert!(foot <= trigger[1], "over the button, where a whole list has room: {foot} vs {trigger:?}");
        assert!(short[3] >= 60.0 && short[3] < 80.0, "one row plus heading: {short:?}");
        rt.update(|s, _| {
            for n in 0..30 {
                let mut m = s.models[0].clone();
                m.id = format!("extra-{n}");
                m.name = format!("Another model {n}");
                s.models.push(m);
            }
        });
        for _ in 0..60 {
            rt.frame(1.0 / 60.0);
        }
        let panel = rect(&rt, "popover-model");
        assert!((end(panel) - foot).abs() < 0.5, "growing the list must not flip the picker: {panel:?} vs {foot}");
        let manage = rect(&rt, "model-manage-providers");
        let search = rect(&rt, "model-search");
        let long = rect(&rt, "models");
        assert!(long[3] > 300.0, "ten rows, not cut short: {long:?}");
        assert!(manage[0] >= search[0] + search[2] && manage[0] + manage[2] <= panel[0] + panel[2]);
        assert_eq!(manage[1] + manage[3] / 2.0, search[1] + search[3] / 2.0);
        rt.update(|_, tx| tx.scroll_into_view("model-pick-extra-29"));
        for _ in 0..90 {
            rt.frame(1.0 / 60.0);
        }
        rt.try_click("model-pick-extra-29").unwrap();
        assert_eq!(rt.state.selected_model.as_deref(), Some("extra-29"));
        rt.try_click("composer-model").unwrap();
        rt.update(|s, tx| {
            s.model_search = rune::TextEdit::new("nothing matches");
            tx.scroll_into_view("model-reset-filter");
        });
        rt.frame(0.016);
        rt.try_click("model-reset-filter").unwrap();
        assert!(rt.state.model_search.text.is_empty());
    }
}

#[test]
fn model_picker_edges_and_scroll_thumb_work_independently() {
    let mut s = hermetic();
    crate::scene_models(&mut s);
    for i in 0..30 {
        s.models.push(crate::agent::models::ModelOption {
            provider: "claude",
            id: format!("extra-{i}"),
            name: format!("Account {i} for a long team name / Extended context model used by the development team {i}"),
            ..Default::default()
        });
    }
    let mut rt = Runtime::new(s, view, (1440.0, 1080.0), Env::new(false, 1.0));
    rt.set_system_reduced_motion(true);
    rt.frame(0.016);
    click(&mut rt, "composer-model");
    rt.frame(0.016);
    let drag = |rt: &mut Runtime<Molly>, key: &str, dx, dy| {
        let (x, y) = rt.find(key).unwrap();
        rt.pointer_down(x, y);
        rt.pointer_move(x + dx, y + dy);
        rt.pointer_up(x + dx, y + dy);
        rt.frame(0.016);
        rt.frame(0.016);
    };
    let before = rect_of(&rt, "popover-model");
    let header = rect_of(&rt, "model-search");
    assert!(rect_of(&rt, "thumb")[3] > 0.0);
    drag(&mut rt, "thumb", 0.0, 60.0);
    assert!(rt.scroll_offset_f64("models").unwrap().1 > 0.0);
    assert_eq!(rect_of(&rt, "model-search"), header);
    drag(&mut rt, "model-height", 0.0, -64.0);
    let short = rect_of(&rt, "popover-model");
    assert_eq!(short, [before[0], before[1], before[2], before[3] - 64.0]);
    for (w, h) in [(560.0, 480.0), (680.0, 530.0), (960.0, 600.0), (1440.0, 1080.0)] {
        rt.set_viewport((w, h), 1.0);
        for _ in 0..4 {
            rt.frame(0.016);
        }
        let [x, y, width, height] = rect_of(&rt, "popover-model");
        assert!(x >= 0.0 && y >= 0.0 && x + width <= w && y + height <= h, "{w}: {x} {y} {width} {height}");
        assert!(rect_of(&rt, "model-manage-providers")[0] < x + width);
    }
    assert_eq!(rect_of(&rt, "popover-model"), short);
    let root = std::env::temp_dir().join(format!("molly-picker-{}", std::process::id()));
    let (mut store, _) = crate::store::Store::open_at(root.clone());
    store.sync(&rt.state);
    assert!(store.saved());
    drop(store);
    let mut restored = hermetic();
    restored.apply_workspace(crate::store::Store::open_at(root.clone()).1);
    std::fs::remove_dir_all(root).unwrap();
    crate::scene_models(&mut restored);
    restored.models = rt.state.models.clone();
    let mut reopened = Runtime::new(restored, view, (1440.0, 1080.0), Env::new(false, 1.0));
    reopened.set_system_reduced_motion(true);
    reopened.frame(0.016);
    click(&mut reopened, "composer-model");
    reopened.frame(0.016);
    assert_eq!(rect_of(&reopened, "popover-model"), short);
}

/// Claude and Codex with enough models to scroll, and the picker open.
fn open_long_picker() -> Runtime<Molly> {
    let mut s = hermetic();
    crate::scene_models(&mut s);
    for i in 0..30 {
        s.models.insert(
            0,
            crate::agent::models::ModelOption {
                provider: "claude",
                id: format!("extra-{i}"),
                name: format!("Extra {i}"),
                ..Default::default()
            },
        );
    }
    s.choose_model("claude-opus-5-5");
    let mut rt = Runtime::new(s, view, (1440.0, 900.0), Env::new(true, 1.0));
    rt.set_system_reduced_motion(true);
    rt.frame(0.016);
    click(&mut rt, "composer-model");
    rt.frame(0.016);
    rt
}

#[test]
fn the_model_picker_opens_as_a_list_and_brings_out_the_rest_when_its_used() {
    let mut rt = open_long_picker();
    assert!(rt.find("model-rail").is_none() && rt.find("model-card").is_none(), "only the list to begin with");
    rt.update(|_, tx| tx.scroll_to_y("models", 200.0));
    for _ in 0..4 {
        rt.frame(0.016);
    }
    assert!(
        rt.find("model-provider-claude").is_some() && rt.find("model-provider-codex").is_some(),
        "scrolling brings out the providers"
    );
    click(&mut rt, "model-provider-codex");
    for _ in 0..4 {
        rt.frame(0.016);
    }
    let [_, top, _, height] = rect_of(&rt, "models");
    let [_, y, _, _] = rect_of(&rt, "model-pick-gpt-6.2-sol");
    assert!(y >= top && y < top + height, "a provider jumps to its models");
    assert_eq!(rt.state.composer_model().map(|m| m.id.as_str()), Some("claude-opus-5-5"), "looking picks nothing");
}

#[test]
fn a_setting_in_a_models_card_picks_that_model_too() {
    let mut rt = open_long_picker();
    press(&mut rt, Key::Text("Sonnet".into()), Mods::default());
    press(&mut rt, Key::Down, Mods::default());
    rt.frame(0.016);
    assert!(rt.find("model-card").is_some(), "the arrow keys bring out the card");
    let before = rect_of(&rt, "popover-model");
    click(&mut rt, "model-level-xhigh");
    rt.frame(0.016);
    assert_eq!(rt.state.composer_model().map(|m| m.id.as_str()), Some("claude-sonnet-5-5"));
    assert_eq!(rt.state.turn_effort(), "xhigh");
    assert_eq!(rect_of(&rt, "popover-model"), before, "the menu stays open, where it was");
    click(&mut rt, "model-pin");
    assert_eq!(rt.state.settings.pinned_models, ["claude:claude-sonnet-5-5"]);
    rt.update(|s, _| {
        s.close_composer_menu();
        s.toggle_model_menu(false);
    });
    rt.frame(0.016);
    assert!(rt.find("model-top-claude-sonnet-5-5").is_some(), "a pinned model is on top the next time");
}

#[test]
fn picker_side_and_send_clearance_follow_the_available_space() {
    for (w, h) in [(680.0, 530.0), (840.0, 600.0), (990.0, 680.0), (1440.0, 900.0)] {
        for dark in [true, false] {
            let mut s = hermetic();
            crate::scene_models(&mut s);
            s.choose_model("claude-opus-5-5");
            let mut rt = Runtime::new(s, view, (w, h), Env::new(dark, 1.0));
            rt.frame(0.016);
            let [px, py, pw, _] = rect_of(&rt, "composer-add");
            let [sx, sy, _, _] = rect_of(&rt, "composer-send");
            if (py - sy).abs() < 12.0 {
                assert!(sx - px - pw >= crate::theme::GUTTER);
            }
            click(&mut rt, "composer-model");
            snap_window(&mut rt, &format!("picker-{w}-{dark}"));
            let [_, y, _, height] = rect_of(&rt, "popover-model");
            let [_, top, _, key] = rect_of(&rt, "composer-model");
            assert!(y >= 0.0 && y + height < h);
            let [_, list_top, _, list_height] = rect_of(&rt, "models");
            let second = 28.0 + 2.0 * crate::theme::PICKER_ROW_H;
            assert!(second <= list_height, "at {w}: the second row clips: {list_top} {list_height}");
            // Under the key where a whole list has room or there's more of it than over the key, and over it otherwise.
            let under = h - top - key;
            if under >= 400.0 || under >= top {
                assert!(y >= top + key, "at {w}: menu {y}, key {top}");
            } else {
                assert!(y + height <= top, "at {w}: the menu {y}–{} covers its key {top}", y + height);
            }
            rt.update(|s, _| {
                s.close_composer_menu();
                s.toggle_model_menu(true);
            });
            rt.frame(0.016);
            rt.update(|_, tx| tx.scroll_into_view("context-limit-400000"));
            for _ in 0..60 {
                rt.frame(0.016);
            }
            click(&mut rt, "context-limit-400000");
            assert_eq!(rt.state.settings.context_limits.get("claude:claude-opus-5-5"), Some(&400_000));
            assert!(rt.find("popover-model").is_some(), "picking a limit keeps the menu open");
            if w == 990.0 {
                snap_window(&mut rt, &format!("context-limit-{dark}"));
            }
            click(&mut rt, "context-limit-auto");
            assert!(rt.state.settings.context_limits.is_empty());
        }
    }
}

#[test]
fn permission_popover_hangs_from_the_same_place_across_modes() {
    for (w, h) in [(840.0, 600.0), (990.0, 680.0), (1440.0, 900.0)] {
        let mut s = hermetic();
        crate::scene_models(&mut s);
        s.choose_model("claude-opus-5-5");
        let mut rt = Runtime::new(s, view, (w, h), Env::new(true, 1.0));
        let mut first_x: Option<f32> = None;
        for &perm in crate::state::Permission::ALL {
            rt.update(|s, _| {
                s.permission = perm;
                s.close_composer_menu();
            });
            rt.frame(0.016);
            // Asks first is behind the plus, which its choices then hang from.
            let quiet = perm == Permission::Supervised;
            if quiet {
                click(&mut rt, "composer-add");
            }
            click(&mut rt, "permission");
            let [px, ..] = rect_of(&rt, if quiet { "composer-add" } else { "permission" });
            let [mx, my, mw, mh] = rect_of(&rt, "popover-permission");
            assert!(
                mx >= 0.0 && mx + mw <= w && my >= 0.0 && my + mh <= h,
                "at {w} ({perm:?}): popover [{mx}, {my}, {mw}, {mh}] outside window"
            );
            assert!((mx - px).abs() <= 1.0, "at {w} ({perm:?}): popover left {mx} != trigger left {px}");
            if quiet {
                continue;
            }
            match first_x {
                None => first_x = Some(mx),
                Some(prev) => {
                    assert!((mx - prev).abs() <= 1.0, "at {w} ({perm:?}): popover shifted from x={prev} to x={mx}")
                }
            }
        }
    }
}

#[test]
fn clone_from_github_dialog_opens_from_destination_menu_and_filters_repos() {
    let mut rt = polled_runtime();
    rt.update(|s, _| agents_on(s));
    rt.frame(0.016);

    // Entry point in the empty sidebar and in the New chat destination menu.
    assert!(rt.elements().iter().any(|e| e.key.as_deref() == Some("sidebar-clone-github")));
    click(&mut rt, "launch-project");
    assert!(rt.elements().iter().any(|e| e.key.as_deref() == Some("env-clone-github")));

    click(&mut rt, "env-clone-github");
    assert_eq!(rt.state.overlay, Some(crate::state::Overlay::CloneRepo));
    assert!(rt.elements().iter().any(|e| e.key.as_deref() == Some("clone-repo-dialog")));

    // While repositories load, exact-geometry skeleton rows render instead of plain loading text.
    rt.update(|s, _| {
        s.clone_repo.repos = crate::github_clone::RepoListState::Loading;
    });
    rt.frame(0.016);
    assert!(rt.elements().iter().any(|e| !e.exiting && e.key.as_deref() == Some("clone-repo-skeleton")));

    // Populate repositories and verify filtering + destination preview.
    rt.update(|s, _| {
        s.settings.clone_dir = "/tmp/molly-clones".into();
        s.clone_repo.repos = crate::github_clone::RepoListState::Ready(vec![
            crate::github_clone::RepoEntry {
                name_with_owner: "ChloeVPin/Wat".into(),
                description: "Terminal failure panel".into(),
                is_private: false,
                url: "https://github.com/ChloeVPin/Wat".into(),
            },
            crate::github_clone::RepoEntry {
                name_with_owner: "ChloeVPin/Secret".into(),
                description: String::new(),
                is_private: true,
                url: "https://github.com/ChloeVPin/Secret".into(),
            },
        ]);
        s.clone_repo.sel = 0;
    });
    rt.frame(0.016);
    assert!(rt.elements().iter().any(|e| e.key.as_deref() == Some("clone-repo-ChloeVPin/Wat")));
    assert!(rt.elements().iter().any(|e| e.key.as_deref() == Some("clone-repo-ChloeVPin/Secret")));
    // An address with a space is refused, and said again without its password.
    let sought = |rt: &mut Runtime<Molly>, query: &str| {
        rt.update(|s, _| s.clone_repo.query = rune::TextEdit::new(query));
        rt.frame(0.016);
        rt.elements().into_iter().filter_map(|e| e.text).find(|t| t.starts_with("No repositories matching")).unwrap()
    };
    let refused = sought(&mut rt, "https://me:my TOK/EN 123@example.com/team/kiln");
    assert!(refused.contains("“https://example.com/team/kiln”"), "{refused}");
    assert!(sought(&mut rt, "nothing like it").contains("“nothing like it”"));
    rt.update(|s, _| s.clone_repo.query = rune::TextEdit::new(""));
    rt.frame(0.016);
    let dest = rt
        .elements()
        .into_iter()
        .find(|e| e.key.as_deref() == Some("clone-repo-dest"))
        .and_then(|e| e.text)
        .unwrap_or_default();
    assert!(std::path::Path::new(&dest).ends_with("Wat"), "expected destination preview to end with Wat, got {dest:?}");

    // Single-clicking another row selects it and updates the destination preview without cloning yet.
    click(&mut rt, "clone-repo-ChloeVPin/Secret");
    assert_eq!(rt.state.clone_repo.sel, 1);
    assert!(rt.state.clone_repo.cloning.is_none(), "single click must only select, not clone");
    let dest_sel = rt
        .elements()
        .into_iter()
        .find(|e| e.key.as_deref() == Some("clone-repo-dest"))
        .and_then(|e| e.text)
        .unwrap_or_default();
    assert!(
        std::path::Path::new(&dest_sel).ends_with("Secret"),
        "expected destination preview to end with Secret, got {dest_sel:?}"
    );

    // Typing a GitHub URL offers direct cloning and updates the target folder preview.
    rt.update(|s, _| {
        s.clone_repo.query = rune::TextEdit::new("https://github.com/anomalyco/rune");
        s.clone_repo.sel = 0;
    });
    rt.frame(0.016);
    assert!(rt.elements().iter().any(|e| e.key.as_deref() == Some("clone-direct-anomalyco/rune")));
    let dest2 = rt
        .elements()
        .into_iter()
        .find(|e| e.key.as_deref() == Some("clone-repo-dest"))
        .and_then(|e| e.text)
        .unwrap_or_default();
    assert!(
        std::path::Path::new(&dest2).ends_with("rune"),
        "expected destination preview to end with rune, got {dest2:?}"
    );

    // While cloning, the picker transitions to the focused live progress card with bar, percent, and cancel.
    rt.update(|s, _| {
        s.clone_repo.cloning = Some(crate::github_clone::CloneProgress {
            id: 1,
            label: "ChloeVPin/Wat".into(),
            dest: std::path::PathBuf::from("/tmp/molly-clones/Wat"),
            phase: "Receiving objects".into(),
            detail: "1.42 MiB · 3.20 MiB/s".into(),
            fraction: Some(0.64),
            cancel: std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false)),
        });
    });
    rt.frame(0.016);
    assert!(rt.elements().iter().any(|e| !e.exiting && e.key.as_deref() == Some("clone-progress-bar")));
    assert!(!rt.elements().iter().any(|e| !e.exiting && e.key.as_deref() == Some("clone-repo-list")));
    let pct = rt
        .elements()
        .into_iter()
        .find(|e| e.key.as_deref() == Some("clone-progress-pct"))
        .and_then(|e| e.text)
        .unwrap_or_default();
    assert_eq!(pct, "64%");
    click(&mut rt, "clone-repo-cancel");
    assert!(rt.state.clone_repo.cloning.is_none());
}

#[test]
fn model_search_uses_the_visible_results_and_restores_the_draft_focus() {
    let mut rt = polled_runtime();
    rt.update(|s, _| {
        turn_on(&mut s.providers[0]);
        s.models.retain(|m| m.id == "claude-opus-5-5");
        s.choose_model("claude-opus-5-5");
        for n in 1..=2 {
            let mut m = s.models[0].clone();
            m.id = format!("test-{n}");
            m.name = format!("Local model {n}");
            s.models.push(m);
        }
    });
    rt.frame(0.016);
    click(&mut rt, "composer-model");
    press(&mut rt, Key::Text("Local".into()), Mods::default());
    assert_eq!(rt.state.model_search.text, "Local");
    assert!(rt.find("model-options").is_none());
    press(&mut rt, Key::Down, Mods::default());
    assert_eq!(rt.state.selected_model.as_deref(), Some("claude-opus-5-5"));
    press(&mut rt, Key::Enter, Mods::default());
    assert_eq!(rt.state.selected_model.as_deref(), Some("test-2"));
    assert!(composer_focused(&mut rt));
}

#[test]
fn selecting_a_shared_model_id_routes_to_the_provider_named_in_the_picker() {
    let mut rt = polled_runtime();
    rt.update(|s, _| {
        for (provider, name) in [("claude", "Shared Claude"), ("codex", "Shared Codex")] {
            turn_on(s.providers.iter_mut().find(|p| p.id == provider).unwrap());
            s.set_agent_models(
                provider,
                vec![crate::agent::models::ModelOption {
                    id: "shared-model".into(),
                    name: name.into(),
                    provider,
                    ..Default::default()
                }],
            );
        }
    });
    rt.frame(0.016);
    for mouse in [false, true] {
        click(&mut rt, "composer-model");
        press(&mut rt, Key::Text("Shared Codex".into()), Mods::default());
        if mouse {
            let key = rt
                .elements()
                .into_iter()
                .find(|e| e.label.as_deref() == Some("Codex Shared Codex") && !e.exiting)
                .and_then(|e| e.key)
                .expect("Codex model row");
            click(&mut rt, &key);
        } else {
            press(&mut rt, Key::Enter, Mods::default());
        }
        assert_eq!(rt.state.default_provider(), Some("codex"));
        assert_eq!(rt.state.composer_model().map(|m| m.provider), Some("codex"));
    }
}

#[test]
fn model_menu_browses_by_provider_and_offers_each_models_own_reasoning_levels() {
    let mut rt = runtime();
    for p in rt.state.providers.iter_mut().filter(|p| p.id == "claude" || p.id == "codex") {
        turn_on(p);
    }
    let levels = ["low", "medium", "high", "xhigh", "max", "ultra"].map(String::from).to_vec();
    rt.update(|s, _| {
        s.models.retain(|m| m.provider != "codex" || m.auto);
        s.models.insert(
            0,
            crate::agent::models::ModelOption {
                id: "gpt-six".into(),
                name: "GPT Six".into(),
                provider: "codex",
                efforts: levels.clone(),
                default_effort: Some("low".into()),
                ..Default::default()
            },
        );
    });
    rt.frame(0.0);
    click(&mut rt, "composer-model");
    // Two providers' models in one list, and nothing beside it until it's asked for.
    let keys = |rt: &Runtime<Molly>| rt.elements().into_iter().filter_map(|e| e.key).collect::<Vec<_>>();
    assert!(["model-pick-claude-opus-5-5", "model-pick-gpt-six"].iter().all(|k| keys(&rt).iter().any(|key| key == k)));
    assert!(rt.find("model-providers").is_none() && rt.find("model-card").is_none());
    press(&mut rt, Key::Text("GPT Six".into()), Mods::default());
    press(&mut rt, Key::Down, Mods::default());
    assert!(rt.find("model-level-ultra").is_some(), "its card has its own six levels");
    assert!(rt.find("model-ultracode").is_none(), "other agents never show Claude's switches");
    assert_eq!(rt.state.overlay, Some(Overlay::ComposerMenu(ComposerMenuKind::Model)), "browsing keeps the menu open");
    click(&mut rt, "model-pick-gpt-six");
    assert_eq!(rt.state.selected_model.as_deref(), Some("gpt-six"));
    assert_eq!(rt.state.effort_levels(), levels, "the model's own six levels");
    click(&mut rt, "composer-effort");
    for level in &levels {
        assert!(rt.find(&format!("effort-{level}")).is_some(), "the menu lists {level}");
    }
    click(&mut rt, "effort-ultra");
    assert_eq!(rt.state.turn_effort(), "ultra");
    // A model without "ultra" asks for its nearest level instead.
    rt.update(|s, _| s.choose_model("claude-opus-5-5"));
    assert_eq!(rt.state.turn_effort(), "max");
    // Ultracode is its own switch: it pairs with the reasoning level instead of replacing it.
    rt.frame(0.0);
    rt.update(|s, _| s.toggle_model_menu(true));
    rt.frame(0.0);
    assert!(rt.find("model-ultracode").is_some(), "Opus offers Ultracode");
    click(&mut rt, "model-ultracode");
    assert!(rt.state.ultracode);
    assert_eq!(rt.state.turn_effort(), "max", "the reasoning level stays as picked");
    assert_eq!(
        rt.state.overlay,
        Some(Overlay::ComposerMenu(ComposerMenuKind::Model)),
        "the switch keeps the menu open"
    );
    rt.update(|s, _| s.overlay = None);
    rt.frame(0.0);
    assert!(rt.find("composer-ultracode").is_some(), "a pill on the box shows Ultracode is on");
}

#[test]
fn switching_agents_keeps_each_session_and_marks_the_handoff() {
    let mut rt = runtime();
    rt.update(|s, _| {
        let mut t = crate::thread::Thread::new(1, "Switch".into(), None);
        t.provider = "claude".into();
        t.session_id = Some("claude-sess".into());
        t.controls = vec![crate::thread::Control {
            id: "model".into(),
            name: "Model".into(),
            kind: crate::thread::ControlKind::Model,
            current: "m1".into(),
            choices: Vec::new(),
            boolean: false,
        }];
        s.threads.push(t);
        s.active_thread = Some(1);
    });
    rt.update(|s, _| s.switch_agent(1, "codex", Some("gpt-six".into())));
    let t = &rt.state.threads[0];
    assert_eq!(t.provider, "codex");
    assert_eq!(t.session_id, None, "Codex has no session yet");
    assert_eq!(t.sessions.get("claude").map(String::as_str), Some("claude-sess"), "Claude's is kept");
    assert_eq!(t.handoff_from.as_deref(), Some("claude"));
    assert_eq!(t.model.as_deref(), Some("gpt-six"));
    assert!(t.controls.is_empty(), "the old agent's controls go");
    rt.update(|s, _| s.switch_agent(1, "pi", None));
    assert_eq!(rt.state.threads[0].handoff_from.as_deref(), Some("claude"));
    // Back again resumes Claude's own session.
    rt.update(|s, _| s.switch_agent(1, "claude", None));
    let t = &rt.state.threads[0];
    assert_eq!(t.session_id.as_deref(), Some("claude-sess"));
    assert!(t.handoff_from.is_none(), "no turn ran in between");
    assert!(!t.sessions.contains_key("codex"), "Codex never ran, so it has none");
}

#[test]
fn an_agent_can_run_with_its_own_environment() {
    let mut rt = runtime();
    rt.update(|s, _| s.open_settings(SettingsSection::Providers));
    rt.frame(0.0);
    assert!(rt.find("env-name-claude").is_some(), "the variables form shows with its agent");
    rt.update(|s, _| {
        s.env_edits
            .insert("claude", (rune::TextEdit::new("ANTHROPIC_BASE_URL"), rune::TextEdit::new("https://proxy.test")));
        s.add_provider_env("claude");
    });
    assert_eq!(
        rt.state.settings.provider_env.get("claude").cloned().unwrap_or_default(),
        vec![("ANTHROPIC_BASE_URL".to_owned(), "https://proxy.test".to_owned())]
    );
    rt.frame(0.016);
    assert!(rt.state.revealed_env.is_none());
    // Its rows open first.
    rt.settle_all();
    rt.frame(0.016);
    click(&mut rt, "env-show-claude-0");
    assert_eq!(rt.state.revealed_env.as_ref().unwrap().1, "ANTHROPIC_BASE_URL");
    click(&mut rt, "provider-chip-claude");
    assert!(rt.state.revealed_env.is_none(), "folding the agent hides it again");
    // A name that isn't a variable name is refused.
    rt.update(|s, _| {
        s.env_edits.insert("claude", (rune::TextEdit::new("not a name"), rune::TextEdit::new("x")));
        s.add_provider_env("claude");
    });
    assert_eq!(rt.state.settings.provider_env["claude"].len(), 1);
    rt.update(|s, _| s.remove_provider_env("claude", "ANTHROPIC_BASE_URL"));
    assert!(!rt.state.settings.provider_env.contains_key("claude"));
}

#[test]
fn saved_provider_environment_values_copy_without_revealing() {
    for (theme, mode) in [("light", ColorMode::Light), ("dark", ColorMode::Dark)] {
        let mut rt = runtime();
        let clipboard = rune::clipboard::memory();
        rt.use_clipboard(&clipboard);
        rt.update(|s, _| {
            s.settings.color_mode = mode;
            s.open_settings(SettingsSection::Providers);
            s.settings.provider_env.insert("claude".into(), vec![("AUDIT_TOKEN".into(), "fixture-only".into())]);
        });
        rt.frame(0.0);
        // Its rows open first.
        rt.settle_all();
        rt.frame(0.016);
        click(&mut rt, "env-copy-claude-0");
        assert!(clipboard.content().is_some_and(|content| content.text() == "fixture-only"));
        assert!(rt.state.revealed_env.is_none());
        snap_window(&mut rt, &format!("provider-env-copy-{theme}"));
    }
}

fn work_account(s: &mut Molly) {
    s.settings.provider_accounts.insert(
        "claude".into(),
        vec![crate::state::Account { id: "claude-work".into(), label: "Work".into(), dir: "/tmp/work".into() }],
    );
}

#[test]
fn each_account_has_its_own_mark_on_the_model_menus_rail() {
    let mut rt = open_long_picker();
    rt.update(|s, tx| {
        work_account(s);
        tx.scroll_to_y("models", 200.0);
    });
    for _ in 0..4 {
        rt.frame(0.016);
    }
    assert!(rt.find("model-provider-claude").is_some(), "the agent's own sign-in is the first");
    click(&mut rt, "model-account-claude-2");
    rt.frame(0.016);
    assert!(rt.state.active_account("claude").is_none(), "looking at an account's models picks nothing");
    press(&mut rt, Key::Enter, Mods::default());
    rt.frame(0.016);
    assert_eq!(
        rt.state.active_account("claude").map(|a| a.id.as_str()),
        Some("claude-work"),
        "a model there runs as that account"
    );
    assert_eq!(rt.state.composer_number("claude"), Some(2));
    snap_window(&mut rt, "account-picker");
}

#[test]
fn a_chat_keeps_its_account_and_a_session_for_each() {
    let mut rt = runtime();
    rt.update(|s, _| {
        work_account(s);
        let mut t = crate::thread::Thread::new(1, "Switch".into(), None);
        (t.provider, t.account, t.session_id) = ("claude".into(), Some(String::new()), Some("own".into()));
        s.threads.push(t);
        s.active_thread = Some(1);
        s.choose_account_model("claude", Some("claude-work".into()), "claude-opus-5-5");
    });
    let t = &rt.state.threads[0];
    assert_eq!(
        (t.account.as_deref(), t.session_id.as_deref()),
        (Some("claude-work"), None),
        "its session is in the other account's folder"
    );
    assert_eq!(t.sessions.get("claude").map(String::as_str), Some("own"));
    assert!(
        crate::handoff::seed(t, t.handoff_from.as_deref().unwrap(), false)
            .contains("after another Claude Code account")
    );
    // New chats changing account leaves it alone.
    rt.update(|s, _| s.use_provider_account("claude", None));
    assert_eq!(rt.state.composer_number("claude"), Some(2));
    // Unlinking the account sends it back to the agent's own sign-in, and to that session.
    rt.update(|s, _| s.remove_provider_account("claude", "claude-work"));
    let t = &rt.state.threads[0];
    assert_eq!((t.account.as_deref(), t.session_id.as_deref()), (Some(""), Some("own")));
    assert!(t.handoff_from.is_none(), "no turn ran in between");
    assert_eq!(rt.state.composer_number("claude"), None);
}

#[test]
fn account_setup_offers_provider_methods_and_discards_abandoned_keys() {
    let mut rt = polled_runtime();
    rt.update(|s, _| {
        crate::scene_models(s);
        s.provider_focus = Some("claude");
        s.open_settings(SettingsSection::Providers);
    });
    rt.frame(0.016);
    assert!(rt.find("env-name-claude").is_some());
    assert!(rt.find("provider-chip-opencode").is_some());
    click(&mut rt, "account-add-claude");
    assert!(rt.find("account-console").is_some());
    assert!(rt.find("account-sign-in").is_some());
    snap_window(&mut rt, "account-claude");
    click(&mut rt, "add-account-close");
    click(&mut rt, "provider-chip-codex");
    click(&mut rt, "account-add-codex");
    assert!(rt.find("account-console").is_none());
    click(&mut rt, "account-api");
    rt.frame(0.016);
    press(&mut rt, Key::Text("fixture-key".into()), Mods::default());
    assert_eq!(rt.state.account_form.key.text, "fixture-key");
    snap_window(&mut rt, "account-key");
    press(&mut rt, Key::Escape, Mods::default());
    rt.frame(0.016);
    assert!(rt.state.account_form.key.text.is_empty());
    assert!(rt.state.accounts_of("codex").is_empty());
}

#[test]
fn providers_shows_one_agent_at_a_time() {
    let mut rt = runtime();
    rt.update(|s, _| s.open_settings(SettingsSection::Providers));
    rt.frame(0.0);
    let first = rt.state.providers[0].id;
    let second = rt.state.providers[1].id;
    for provider in crate::agent::PROVIDERS {
        let id = provider.id;
        assert!(rt.find(&format!("provider-chip-{id}")).is_some(), "{id} missing from Settings");
        if id != "acp" {
            let mark = crate::icons::provider_logo(id).unwrap_or_else(|| panic!("missing {id} mark"));
            assert!(mark.body.contains("currentColor") && mark.view_box().is_some(), "{id}");
        }
    }
    assert!(rt.find(&format!("binary-path-{first}")).is_some());
    assert!(rt.find(&format!("binary-path-{second}")).is_none(), "only the focused agent's page shows");
    click(&mut rt, &format!("provider-chip-{second}"));
    assert!(rt.find(&format!("binary-path-{second}")).is_some());
    assert!(rt.find(&format!("binary-path-{first}")).is_none());
}

/// What a row in Settings shows only once it's pointed at, its right-click menu has too.
#[test]
fn right_click_menus_hold_what_archived_chats_and_own_copies_can_do() {
    let mut s = hermetic();
    let mut chat = crate::thread::Thread::new(1, "Fix the login".into(), None);
    chat.archived = true;
    chat.worktree_branch = Some("molly/fix-the-login-1".into());
    chat.cwd = Some(std::env::temp_dir().to_string_lossy().into_owned());
    s.threads = vec![chat];
    s.open_settings(SettingsSection::Archived);
    let mut rt = Runtime::new(s, view, (1240.0, 780.0), Env::new(false, 1.0));
    rt.set_system_reduced_motion(true);
    rt.frame(0.0);
    let ask = |rt: &mut Runtime<Molly>, key: &str| {
        let (x, y) = rt.find(key).unwrap_or_else(|| panic!("{key} is on screen"));
        rt.secondary_down(x, y);
        rt.secondary_up(x, y);
        for _ in 0..4 {
            rt.frame(0.016);
        }
    };
    ask(&mut rt, "archived-row-1");
    assert!(rt.find("archived-menu-delete").is_some());
    click(&mut rt, "archived-menu-restore");
    assert!(!rt.state.threads[0].archived && rt.state.overlay.is_none());
    rt.update(|s, _| s.open_settings(SettingsSection::Worktrees));
    rt.frame(0.0);
    ask(&mut rt, "worktree-open-1");
    assert!(rt.find("copy-menu-reveal").is_some() && rt.find("copy-menu-remove").is_some());
    click(&mut rt, "copy-menu-open");
    assert_eq!((rt.state.route, rt.state.active_thread), (Route::Chat, Some(1)));
}

/// What a page in Settings can do stands in its header while it fits there, and is never a bar as
/// wide as the page.
#[test]
fn a_settings_pages_actions_stay_beside_its_title_in_a_small_window() {
    let mut rt = polled_runtime();
    for width in [480.0, 640.0, 760.0, 1240.0] {
        rt.set_viewport((width, 560.0), 1.0);
        for (scene, first, last) in [
            (crate::scene_mcp as fn(&mut Molly), "mcp-add", "mcp-add"),
            (crate::bring_in::scenes::list, "bring-in", "bring-in"),
            (crate::bring_in::scenes::running, "bring-in-progress", "bring-in-stop"),
            (crate::bring_in::scenes::ended, "bring-in-ended", "bring-in-open"),
        ] {
            rt.update(|s, _| scene(s));
            rt.settle_all();
            rt.frame(0.0);
            let (head, from, to) = (rect_of(&rt, "settings-header"), rect_of(&rt, first), rect_of(&rt, last));
            if width < 600.0 {
                assert!(to[2] < 160.0, "{last} at {width}: {to:?}");
                continue;
            }
            assert!(
                from[1] >= head[1] && from[1] + from[3] <= head[1] + head[3],
                "{first} at {width}: {from:?} in {head:?}"
            );
            assert!(to[0] + to[2] <= head[0] + head[2], "{last} at {width}");
        }
    }
}

/// What was just removed or put back says so on its own row, and what comes next takes the place of
/// the button pressed, for the keyboard too.
#[test]
fn a_row_says_what_was_just_done_to_it_and_offers_what_comes_next() {
    let mut rt = polled_runtime();
    let server = |name: &str| crate::mcp::McpServer {
        name: name.into(),
        enabled: true,
        transport: crate::mcp::McpTransport::Http { url: format!("https://{name}.example.com"), headers: Vec::new() },
    };
    rt.update(|s, _| {
        s.mcp_servers = ["one", "two", "three"].map(server).to_vec();
        s.open_settings(SettingsSection::Mcp);
    });
    rt.settle_all();
    rt.frame(0.0);
    let names = |rt: &Runtime<Molly>| rt.state.mcp_servers.iter().map(|s| s.name.clone()).collect::<Vec<_>>();
    rt.update(|_, tx| tx.focus("mcp-remove-one", true));
    rt.frame(0.0);
    press(&mut rt, Key::Enter, Mods::default());
    rt.settle_all();
    rt.frame(0.0);
    assert_eq!(names(&rt), ["two", "three"], "it's gone at once");
    assert_eq!(rt.presented_focus_key(), Some("mcp-undo-one"), "and the keyboard is on Undo, not on the next row");
    press(&mut rt, Key::Enter, Mods::default());
    rt.settle_all();
    rt.frame(0.0);
    assert_eq!(
        (names(&rt), rt.presented_focus_key()),
        (["one", "two", "three"].map(String::from).to_vec(), Some("mcp-remove-one"))
    );
    click(&mut rt, "mcp-remove-one");
    click(&mut rt, "mcp-remove-two");
    let (one, two, three) =
        (rt.find("mcp-undo-one").unwrap().1, rt.find("mcp-undo-two").unwrap().1, rt.find("mcp-on-three").unwrap().1);
    assert!(one < two && two < three, "each says so in its old place");
    click(&mut rt, "mcp-undo-one");
    click(&mut rt, "mcp-undo-two");
    assert_eq!(names(&rt), ["one", "two", "three"]);
    assert!(rt.state.toast.is_none(), "nothing is said anywhere else");

    let twice = |rt: &mut Runtime<Molly>, key: &str| {
        let (x, y) = rt.find(key).unwrap();
        for _ in 0..2 {
            rt.pointer_down(x, y);
            rt.pointer_up(x, y);
            rt.frame(0.0);
        }
    };
    twice(&mut rt, "mcp-remove-three");
    assert_eq!(names(&rt), ["one", "two"], "a double press removes it, and doesn't undo that");
    rt.update(|s, _| {
        s.threads = vec![
            crate::thread::Thread::new(1, "Fix the login".into(), None),
            crate::thread::Thread::new(2, "Add a dark theme".into(), None),
        ];
        for t in &mut s.threads {
            t.archived = true;
        }
        s.open_settings(SettingsSection::Archived);
    });
    rt.settle_all();
    rt.frame(0.0);
    twice(&mut rt, "restore-thread-1");
    assert!(!rt.state.threads[0].archived && rt.state.toast.is_none());
    assert_eq!(rt.state.route, Route::Settings(SettingsSection::Archived), "a double press stays on the page");
    assert!(rt.find("open-restored-1").is_some() && rt.find("restore-thread-1").is_none());
    click(&mut rt, "open-restored-1");
    assert_eq!((rt.state.route, rt.state.active_thread), (Route::Chat, Some(1)));

    rt.update(|s, _| s.open_settings(SettingsSection::Mcp));
    rt.settle_all();
    rt.frame(0.0);
    assert!(rt.find("mcp-undo-three").is_none(), "coming back later finds only what's there");
}

/// What one press takes away for good can come back on its row, with all that hung on it.
#[test]
fn unlinked_accounts_removed_variables_and_forgotten_machines_can_come_back() {
    use crate::hosts::{HostAccess, PairedHost};
    let mut rt = polled_runtime();
    let account = |name: &str| crate::state::Account {
        id: format!("claude-{name}"),
        label: name.into(),
        dir: format!("/accounts/{name}"),
    };
    let machine = |name: &str| PairedHost {
        id: name.into(),
        name: name.into(),
        address: format!("/{name}.sock"),
        access: HostAccess::Approval,
        endpoint: None,
    };
    rt.update(|s, _| {
        s.settings.provider_accounts.insert("claude".into(), ["one", "two", "three"].map(account).to_vec());
        s.settings.active_account.insert("claude".into(), "claude-two".into());
        s.settings
            .provider_env
            .insert("claude".into(), ["A", "B", "C"].map(|name| (name.to_owned(), format!("secret {name}"))).to_vec());
        s.hosts = ["attic", "cellar"].map(machine).to_vec();
        // One chat runs as the account, one ran as it before, and the third never did.
        s.threads = (1..=3).map(|id| crate::thread::Thread::new(id, "Fix the login".into(), None)).collect();
        for t in &mut s.threads {
            t.provider = "claude".into();
        }
        (s.threads[0].account, s.threads[0].session_id) = (Some("claude-two".into()), Some("as two".into()));
        s.threads[0].sessions.insert("claude".into(), "own".into());
        (s.threads[1].account, s.threads[1].session_id) = (Some(String::new()), Some("own".into()));
        s.threads[1].sessions.insert("claude@claude-two".into(), "as two".into());
        s.provider_focus = Some("claude");
        s.open_settings(SettingsSection::Providers);
    });
    rt.settle_all();
    rt.frame(0.0);
    let kept = |rt: &Runtime<Molly>| {
        let s = &rt.state;
        (
            s.settings.provider_accounts.clone(),
            s.settings.active_account.clone(),
            s.settings.provider_env.clone(),
            s.hosts.clone(),
            s.threads
                .iter()
                .map(|t| (t.account.clone(), t.session_id.clone(), t.sessions.clone(), t.handoff_from.clone()))
                .collect::<Vec<_>>(),
        )
    };
    let before = kept(&rt);
    let mut go = |key: &str| {
        rt.update({
            let key = key.to_owned();
            move |_, tx| tx.focus(key, true)
        });
        rt.frame(0.0);
        press(&mut rt, Key::Enter, Mods::default());
        rt.settle_all();
        rt.frame(0.5);
        assert!(rt.state.toast.is_none(), "{key} says it on its row");
        rt.presented_focus_key().map(str::to_owned)
    };
    for (gone, undo) in [
        ("account-remove-claude-1", "account-undo-claude-1"),
        ("account-remove-claude-0", "account-undo-claude-0"),
        ("env-remove-claude-1", "env-undo-claude-1"),
        ("env-remove-claude-2", "env-undo-claude-2"),
        ("host-forget-0", "host-undo-0"),
        ("host-forget-1", "host-undo-1"),
    ] {
        assert_eq!(go(gone).as_deref(), Some(undo), "the keyboard is on what brings it back");
    }
    for (undo, gone) in [
        ("host-undo-0", "host-forget-0"),
        ("host-undo-1", "host-forget-1"),
        ("env-undo-claude-2", "env-remove-claude-2"),
        ("env-undo-claude-1", "env-remove-claude-1"),
        ("account-undo-claude-0", "account-remove-claude-0"),
        ("account-undo-claude-1", "account-remove-claude-1"),
    ] {
        assert_eq!(go(undo).as_deref(), Some(gone));
    }
    assert!(kept(&rt) == before, "everything is where it was, and each chat goes on as it did");

    // A chat that went on meanwhile stays as it is now, and finds the account's session when it goes back.
    rt.update(|s, _| {
        s.remove_provider_account("claude", "claude-two");
        s.threads[0].session_id = Some("later".into());
        s.undo_remove_account("claude", "claude-two");
    });
    let t = &rt.state.threads[0];
    assert_eq!(
        (t.account.as_deref(), t.session_id.as_deref(), t.sessions.get("claude@claude-two").map(String::as_str)),
        (Some(""), Some("later"), Some("as two"))
    );

    // The same name typed anew takes the removed one's place, so nothing old comes back over it.
    rt.update(|s, _| {
        s.remove_provider_env("claude", "A");
        s.env_edits.insert("claude", (rune::TextEdit::new("A"), rune::TextEdit::new("new")));
        s.add_provider_env("claude");
        s.undo_remove_env("claude", "A");
    });
    assert_eq!(
        rt.state.settings.provider_env["claude"].iter().map(|(k, v)| (k.as_str(), v.as_str())).collect::<Vec<_>>(),
        [("B", "secret B"), ("C", "secret C"), ("A", "new")]
    );
}

/// What went wrong is said where it was asked for, and what was typed is still there.
#[test]
fn settings_says_what_went_wrong_beside_what_was_pressed() {
    let mut rt = polled_runtime();
    let error = |rt: &Runtime<Molly>, key: &str| rt.elements().iter().any(|e| e.path.contains(key));
    rt.update(|s, _| {
        s.provider_focus = Some("claude");
        s.open_settings(SettingsSection::Providers);
        s.env_edits.insert("claude", (rune::TextEdit::new("not a name"), rune::TextEdit::new("x")));
    });
    rt.settle_all();
    rt.frame(0.0);
    click(&mut rt, "env-add-claude");
    rt.frame(0.0);
    assert!(error(&rt, "env-error-claude") && rt.state.toast.is_none());
    rt.update(|_, tx| assert!(tx.focus_within("env-name-claude"), "the name is what to change"));
    press(&mut rt, Key::Text("s".into()), Mods::default());
    rt.frame(0.0);
    assert!(!error(&rt, "env-error-claude"), "typing answers it");

    // A machine whose chat is working stays, and its button isn't one to press.
    rt.update(|s, _| {
        s.hosts = vec![crate::hosts::PairedHost {
            id: "attic".into(),
            name: "attic".into(),
            address: "/attic.sock".into(),
            access: crate::hosts::HostAccess::Approval,
            endpoint: None,
        }];
        let mut t = crate::thread::Thread::new(1, "Fix the login".into(), None);
        (t.host, t.remote) =
            (Some("attic".into()), serde_json::from_value(serde_json::json!({ "id": "run", "boundary": 0 })).unwrap());
        s.threads = vec![t];
    });
    rt.frame(0.0);
    click(&mut rt, "host-forget-0");
    assert_eq!(rt.state.hosts.len(), 1);
    rt.update(|s, _| s.threads[0].remote = None);
    rt.frame(0.5);
    click(&mut rt, "host-forget-0");
    assert!(rt.state.hosts.is_empty() && rt.find("host-undo-0").is_some());
}

/// Pressing an archived chat opens it to read, still archived, and Restore chat goes on with it.
/// Going back finds the list, and the keyboard where it was.
#[test]
fn an_archived_chat_opens_to_be_read_before_its_restored() {
    use crate::thread::{Item, Thread};
    let mut rt = polled_runtime();
    rt.update(|s, _| {
        s.threads = (1..=40).map(|id| Thread::new(id, format!("Chat {id}"), None)).collect();
        for t in &mut s.threads {
            t.archived = true;
            t.items = vec![
                Item::User {
                    text: "Which port does it use?".into(),
                    checkpoint: None,
                    attachments: Vec::new(),
                    context: Vec::new(),
                },
                Item::Assistant { text: "It listens on port 4000.".into() },
                Item::Notice {
                    text: "Couldn’t reach the agent.".into(),
                    error: true,
                    action: Some(crate::thread::NoticeAction::Reconnect),
                },
            ];
        }
        s.open_settings(SettingsSection::Archived);
    });
    rt.settle_all();
    rt.frame(0.0);
    rt.update(|_, tx| tx.focus("archived-open-38", true));
    rt.settle_all();
    press(&mut rt, Key::Enter, Mods::default());
    rt.settle_all();
    rt.frame(0.0);
    assert!(
        rt.state.threads[37].archived && rt.state.route == Route::Settings(SettingsSection::Archived),
        "reading changes nothing"
    );
    let said = texts_in(&rt, "settings-page-archived-chat");
    assert!(said.iter().any(|t| t == "Chat 38") && said.iter().any(|t| t.contains("port 4000")), "{said:?}");
    assert!(
        rt.find("msg-1-copy").is_some() && rt.find("msg-1-fork").is_none() && rt.find("notice-reconnect-2").is_none(),
        "nothing here goes on with it"
    );
    assert_eq!(rt.presented_focus_key(), Some("archived-restore"));

    press(&mut rt, Key::Escape, Mods::default());
    rt.settle_all();
    rt.frame(0.0);
    assert_eq!(rt.presented_focus_key(), Some("archived-open-38"));
    assert!(rt.find("archived-open-38").unwrap().1 < 800.0, "the list is where it was");

    // By mouse too, and the second press of a double press on a row can't restore it.
    click(&mut rt, "archived-row-38");
    assert!(rt.find("archived-restore").unwrap().1 < 60.0, "it stands above where rows are");
    click(&mut rt, "settings-back");
    rt.settle_all();
    assert!(rt.find("archived-open-38").unwrap().1 < 800.0);
    click(&mut rt, "archived-row-38");
    click(&mut rt, "archived-restore");
    assert!(!rt.state.threads[37].archived);
    assert_eq!((rt.state.route, rt.state.active_thread), (Route::Chat, Some(38)));
    rt.update(|s, _| s.open_settings(SettingsSection::Archived));
    rt.settle_all();
    rt.frame(0.0);
    assert!(rt.find("archived-row-1").is_some() && rt.find("archived-row-38").is_none());
}

/// Bringing in chats is said and answered in the header, where its button was. A folder says where
/// it is only when another has its name.
#[test]
fn bringing_in_chats_says_how_it_went_where_its_button_was() {
    let mut rt = runtime();
    rt.update(|s, _| crate::bring_in::scenes::running(s));
    rt.settle_all();
    rt.frame(0.0);
    assert!(
        rt.find("bring-in-progress").is_some() && rt.find("bring-in-stop").is_some() && rt.find("bring-in").is_none()
    );
    assert!(rt.find("bring-in-every").is_none(), "nothing to choose while they come in");
    rt.update(|s, _| crate::bring_in::scenes::ended(s));
    rt.settle_all();
    rt.frame(0.0);
    assert!(rt.find("bring-in-ended").is_some() && rt.state.toast.is_none());
    click(&mut rt, "bring-in-open");
    assert_eq!(rt.state.route, Route::Chat, "the newest of them opens");

    rt.update(|s, _| crate::bring_in::scenes::list(s));
    rt.settle_all();
    rt.frame(0.0);
    let said = texts_in(&rt, "bring-in-places");
    assert!(said.iter().any(|t| t == "tide-tables") && !said.iter().any(|t| t.contains("Developer")), "{said:?}");
    rt.update(|s, _| {
        let places = &mut s.bring_in.found.as_mut().unwrap().places;
        places[1].path = places[0].path.replace("Developer", "Work");
    });
    rt.settle_all();
    rt.frame(0.0);
    let said = texts_in(&rt, "bring-in-places");
    assert!(["Developer", "Work"].iter().all(|at| said.iter().any(|t| t.contains(at))), "{said:?}");
    rt.update(|s, _| {
        for place in &mut s.bring_in.found.as_mut().unwrap().places[..2] {
            place.there = false;
        }
    });
    rt.settle_all();
    rt.frame(0.0);
    let said = texts_in(&rt, "bring-in-places");
    assert!(
        ["Developer", "Work"].iter().all(|at| said.iter().any(|t| t.contains(at) && t.contains("not found"))),
        "{said:?}"
    );
}

/// An agent that isn't here is one row: pressing it opens its guide, and saying where its program is
/// has a button of its own, which the keyboard reaches next.
#[test]
fn an_agent_to_add_is_one_row_that_starts_its_next_step() {
    let mut rt = runtime();
    rt.update(|s, _| {
        s.providers.iter_mut().find(|p| p.id == "kiro").unwrap().path = None;
        s.open_settings(SettingsSection::Providers);
        s.provider_focus = None;
    });
    rt.settle_all();
    rt.frame(0.0);
    click(&mut rt, "prov-kiro-install");
    assert_eq!(rt.take_url_requests(), [crate::installer::guide("kiro").unwrap()]);
    assert!(rt.find("binary-path-kiro").is_none(), "the row's own press opens nothing here");
    rt.update(|_, tx| tx.focus("prov-kiro-install", true));
    rt.frame(0.0);
    press(&mut rt, Key::Tab, Mods::default());
    press(&mut rt, Key::Enter, Mods::default());
    rt.settle_all();
    rt.frame(0.0);
    assert!(rt.find("binary-path-kiro").is_some(), "Tab, then Enter, says where its program is");
}

#[test]
fn every_settings_section_shows_its_content() {
    let mut rt = runtime();
    for section in SettingsSection::ALL {
        rt.update(|s, _| s.open_settings(*section));
        rt.frame(0.0);
        let page = format!("settings-page-{}", section.label().to_ascii_lowercase());
        assert!(rt.find(&page).is_some(), "{section:?} renders its page");
        // The page holds more than its empty frame: rows, labels or an empty state.
        let inside = rt.elements().iter().filter(|e| e.path.contains(&page)).count();
        assert!(inside > 2, "{section:?} shows something: {inside} elements");
    }
}

#[test]
fn an_agent_can_have_several_labelled_accounts() {
    let mut rt = runtime();
    rt.update(|s, _| s.open_settings(SettingsSection::Providers));
    rt.frame(0.0);
    assert!(rt.find("account-add-claude").is_some());
    click(&mut rt, "provider-chip-opencode");
    assert!(rt.find("account-add-opencode").is_some());
    click(&mut rt, "provider-chip-antigravity");
    assert!(rt.find("account-add-antigravity").is_none(), "no documented folder");
    click(&mut rt, "provider-chip-claude");
    click(&mut rt, "account-add-claude");
    assert!(rt.find("account-folder").is_some());
    rt.update(|s, _| s.link_account("claude", std::path::Path::new("/tmp/claude-api")));
    let accounts = rt.state.accounts_of("claude").to_vec();
    assert_eq!(accounts.len(), 1);
    assert_eq!(accounts[0].label, "claude-api", "named from its folder");
    assert_eq!(accounts[0].dir, "/tmp/claude-api");
    assert_eq!(
        rt.state.active_account("claude").map(|a| a.label.as_str()),
        Some("claude-api"),
        "it switches to the new one"
    );
    // Rename it, then go back to the agent's own account.
    let id = accounts[0].id.clone();
    rt.update(move |s, _| {
        s.begin_account_rename(&id, "API key");
        s.save_account_rename();
    });
    assert_eq!(rt.state.accounts_of("claude")[0].label, "API key");
    rt.update(|s, _| s.use_provider_account("claude", None));
    assert!(rt.state.active_account("claude").is_none());
    // Removing it forgets it (its folder stays on disk).
    let id = rt.state.accounts_of("claude")[0].id.clone();
    rt.update(move |s, _| s.remove_provider_account("claude", &id));
    assert!(rt.state.accounts_of("claude").is_empty());
}

#[test]
fn a_provider_with_no_models_says_so_instead_of_a_blank_list() {
    let mut rt = runtime();
    rt.update(|s, _| {
        let mut t = crate::thread::Thread::new(1, "Keep this conversation".into(), None);
        t.provider = "claude".into();
        s.threads.push(t);
        s.active_thread = Some(1);
        s.composer.text = "Keep this draft".into();
        if let Some(p) = s.providers.iter_mut().find(|p| p.id == "opencode") {
            p.path = Some(std::path::PathBuf::from("/usr/local/bin/opencode"));
            p.installed = true;
            p.enabled = true;
        }
        s.overlay = Some(Overlay::ComposerMenu(ComposerMenuKind::Model));
    });
    rt.frame(0.0);
    rt.update(|_, tx| tx.scroll_into_view("model-empty-opencode"));
    for _ in 0..60 {
        rt.frame(0.016);
    }
    assert!(rt.find("model-empty-opencode").is_some(), "the empty list is explained");
    click(&mut rt, "model-action-opencode");
    assert_eq!(rt.state.active_thread, Some(1));
    assert_eq!(rt.state.current_thread().unwrap().provider, "opencode");
    assert_eq!(rt.state.composer.text, "Keep this draft");
}

#[test]
fn a_signed_out_provider_stays_out_of_the_menu_until_a_chat_needs_its_sign_in() {
    use crate::pages::welcome::AgentAuth;
    let mut rt = runtime();
    rt.update(|s, _| {
        if let Some(p) = s.providers.iter_mut().find(|p| p.id == "antigravity") {
            p.path = Some(std::path::PathBuf::from("/usr/local/bin/agy"));
            p.installed = true;
            p.enabled = true;
        }
        turn_on(s.providers.iter_mut().find(|p| p.id == "claude").unwrap());
        s.agent_auth.insert("antigravity", AgentAuth { signed_in: Some(false), checking: false });
        s.overlay = Some(Overlay::ComposerMenu(ComposerMenuKind::Model));
    });
    rt.frame(0.0);
    assert!(rt.find("model-group-antigravity-").is_none(), "a signed-out agent isn't offered");
    assert!(rt.find("model-group-claude-").is_some());

    // A chat already on that agent keeps it in the menu, with its sign-in one tap away.
    rt.update(|s, _| {
        let mut t = crate::thread::Thread::new(5, "On Antigravity".into(), None);
        t.provider = "antigravity".into();
        s.threads.push(t);
        s.active_thread = Some(5);
    });
    rt.frame(0.0);
    assert!(rt.elements().iter().any(|e| e.text.as_deref() == Some("Sign in to Antigravity")));
    assert!(rt.find("model-pick-antigravity:default").is_none(), "no default model row to chat with");
}

#[test]
fn a_running_chat_stays_in_its_project_and_a_folded_project_surfaces_requests() {
    let mut rt = runtime();
    rt.update(|s, _| {
        s.projects.push(crate::state::Project { id: 1, name: "Alpha".into(), path: "/tmp/alpha".into() });
        s.threads.push(crate::thread::Thread::new(1, "Busy".into(), Some(1)));
        s.threads.push(crate::thread::Thread::new(2, "Quiet".into(), None));
    });
    rt.frame(0.0);
    let y = rect_of(&rt, "thread-1")[1];
    rt.update(|s, _| s.threads[0].status = crate::thread::ThreadStatus::Working);
    rt.frame(0.0);
    rt.settle_all();
    assert_eq!(rt.state.sidebar_order(), vec![1, 2]);
    assert_eq!(rect_of(&rt, "thread-1")[1], y);
    click(&mut rt, "project-1");
    assert!(rt.find("thread-1").is_none());
    assert!(rt.find("status-working").is_some());
    assert_eq!(rt.state.sidebar_order(), vec![2]);
    rt.update(|s, _| s.threads[0].status = crate::thread::ThreadStatus::Waiting);
    rt.frame(0.0);
    assert!(rt.find("status-waiting").is_some());
    // Inside the double-click interval the second press starts renaming the project.
    rt.frame(0.6);
    click(&mut rt, "project-1");
    assert!(rt.find("thread-1").is_some());
}

#[test]
fn the_sidebar_groups_chats_under_their_projects() {
    let mut rt = runtime();
    rt.update(|s, _| {
        s.projects.push(crate::state::Project { id: 1, name: "Alpha".into(), path: "/tmp/alpha".into() });
        s.next_project_id = 2;
        let mut a = crate::thread::Thread::new(1, "In Alpha".into(), Some(1));
        a.touch();
        s.threads.push(a);
        let mut b = crate::thread::Thread::new(2, "Loose chat".into(), None);
        b.touch();
        s.threads.push(b);
    });
    rt.frame(0.0);
    assert!(rt.find("project-fold-1").is_none(), "the project row itself folds; it has no chevron");
    assert!(rt.find("thread-1").is_some(), "the project's chat is listed under it");
    assert!(rt.find("sidebar-no-project").is_some());
    // Pressing a project hides its chats but not the project itself.
    click(&mut rt, "project-1");
    assert!(rt.find("thread-1").is_none());
    assert!(rt.find("project-1").is_some());
    rt.frame(1.0); // a second press this soon would count as a double press, which renames
    click(&mut rt, "project-1");
    assert!(rt.find("thread-1").is_some(), "pressing again brings them back");
    // Opening a chat in a project selects that project.
    rt.update(|s, _| s.active_project = None);
    click(&mut rt, "thread-1");
    assert_eq!(rt.state.active_project, Some(1));
}

#[test]
fn a_signed_out_agent_offers_login_without_blocking_other_agents() {
    use crate::pages::welcome::AgentAuth;
    let mut rt = runtime();
    rt.update(|s, _| {
        if let Some(p) = s.providers.iter_mut().find(|p| p.id == "antigravity") {
            p.path = Some(std::path::PathBuf::from("/usr/local/bin/agy"));
            p.installed = true;
            p.enabled = true;
        }
        turn_on(s.providers.iter_mut().find(|p| p.id == "claude").unwrap());
        s.selected_model = Some("antigravity:default".into());
        s.agent_auth.insert("antigravity", AgentAuth { signed_in: Some(false), checking: false });
    });
    rt.frame(0.0);
    let words = rt.elements().iter().filter_map(|e| e.text.clone()).collect::<Vec<_>>().join("\n");
    assert!(words.contains("Sign in"));
    click(&mut rt, "composer-model");
    assert!(rt.find("model-action-antigravity").is_some());
    assert!(rt.find("composer-effort").is_none(), "no reasoning to pick until the agent is signed in");
    assert!(rt.elements().iter().any(|e| e.key.as_deref() == Some("model-pick-claude-opus-5-5")));
    // Signing in brings the models back and points at them once.
    rt.update(|s, _| {
        s.overlay = None;
        s.agent_auth.insert("antigravity", AgentAuth { signed_in: Some(true), checking: false });
        s.model_hint = true;
    });
    rt.frame(0.0);
    assert!(rt.find("model-hint-content").is_some(), "the pointer at the model menu shows");
    click(&mut rt, "model-hint-got-it");
    assert!(!rt.state.model_hint, "Got it dismisses the pointer");
}

#[test]
fn provider_modes_and_extra_controls_replace_generic_choices() {
    use crate::thread::{Choice, Control, ControlKind};
    let mut rt = runtime();
    rt.update(|s, _| {
        let mut t = crate::thread::Thread::new(1, "Custom modes".into(), None);
        t.provider = "copilot".into();
        let control = |kind, id: &str, values: &[&str]| Control {
            id: id.into(),
            kind,
            name: id.into(),
            boolean: false,
            current: values[0].into(),
            choices: values
                .iter()
                .map(|v| Choice { value: v.to_string(), name: v.to_string(), description: String::new() })
                .collect(),
        };
        t.controls = vec![
            control(ControlKind::Mode, "modes", &["build", "plan", "research"]),
            control(ControlKind::Other, "speed", &["economy", "burst"]),
        ];
        s.threads.push(t);
        s.active_thread = Some(1);
        turn_on(s.providers.iter_mut().find(|p| p.id == "copilot").unwrap());
        s.set_agent_models("copilot", crate::agent::models::parse_cli_models("example/model", "copilot"));
    });
    rt.frame(0.0);
    // The agent's own modes take the mode menu, and stand in for Molly's permission.
    assert!(rt.find("composer-effort").is_none() && rt.find("permission").is_none());
    click(&mut rt, "composer-mode");
    click(&mut rt, "control-modes-research");
    assert_eq!(rt.state.threads[0].controls[0].current, "research");
    rt.update(|s, _| s.next_mode());
    assert_eq!(rt.state.threads[0].controls[0].current, "build", "⇧Tab steps through the agent's modes and wraps");
    click(&mut rt, "composer-model");
    // They're on the card beside its models.
    let (x, y) =
        rt.find("model-pick-model").or_else(|| rt.find("model-pick-example/model")).expect("the agent's model");
    rt.pointer_move(x, y);
    for _ in 0..60 {
        rt.frame(1.0 / 60.0);
    }
    snap_window(&mut rt, "agent-options");
    click(&mut rt, "control-speed-burst");
    assert_eq!(rt.state.threads[0].controls[1].current, "burst");
    // OpenCode's Plan and Build are Molly's Chat/Plan toggle, and its permission is Molly's own:
    // a live OpenCode chat keeps both instead of listing the agent's modes.
    rt.update(|s, _| {
        s.overlay = None;
        s.threads[0].provider = "opencode".into();
        turn_on(s.providers.iter_mut().find(|p| p.id == "opencode").unwrap());
    });
    rt.frame(0.0);
    assert!(rt.find("composer-mode").is_none(), "Chat needs no pill");
    click(&mut rt, "composer-add");
    click(&mut rt, "add-plan");
    click(&mut rt, "composer-mode");
    assert!(
        rt.find("mode-plan").is_some() && rt.find("control-modes-research").is_none(),
        "Molly's Chat and Plan, not the agent's modes"
    );
    press(&mut rt, Key::Escape, Mods::default());
    click(&mut rt, "composer-add");
    click(&mut rt, "permission");
    assert!(
        rt.find("perm-supervised").is_some() && rt.find("control-modes-research").is_none(),
        "Molly's permission levels, not the agent's modes"
    );
}

#[test]
fn acp_reasoning_is_a_menu_and_sends_the_picked_level() {
    use crate::thread::{Choice, Control, ControlKind};
    let mut rt = runtime();
    rt.update(|s, _| {
        let mut t = crate::thread::Thread::new(1, "Antigravity chat".into(), None);
        t.provider = "antigravity".into();
        let choice = |v: &str, n: &str| Choice { value: v.into(), name: n.into(), description: String::new() };
        t.controls = vec![
            Control {
                id: "model".into(),
                name: "Model".into(),
                kind: ControlKind::Model,
                current: "m1".into(),
                choices: vec![choice("m1", "Model One")],
                boolean: false,
            },
            Control {
                id: "thought_level".into(),
                name: "Thinking Level".into(),
                kind: ControlKind::Effort,
                current: "high".into(),
                choices: vec![
                    choice("low", "Low"),
                    choice("medium", "Medium"),
                    choice("high", "High"),
                    choice("extra", "Extra"),
                ],
                boolean: false,
            },
        ];
        s.threads.push(t);
        s.active_thread = Some(1);
        if let Some(p) = s.providers.iter_mut().find(|p| p.id == "antigravity") {
            turn_on(p);
        }
        s.models.retain(|m| m.provider != "antigravity");
        s.models.push(crate::agent::models::ModelOption {
            id: "m1".into(),
            name: "Model One".into(),
            provider: "antigravity",
            ..Default::default()
        });
        s.overlay = Some(Overlay::ComposerMenu(ComposerMenuKind::Model));
    });
    rt.frame(0.0);
    assert!(
        rt.find("effort-high").is_none() && rt.find("control-thought_level-high").is_none(),
        "reasoning has its own menu"
    );
    assert!(rt.find("model-group-antigravity-").is_some(), "an agent's chat gets the one picker");
    assert!(rt.find("model-pick-m1").is_some(), "its models are rows in the list");
    assert!(rt.find("switch-agent-claude").is_none(), "no second way to switch agents");
    // The agent's own levels, by their own names, beside the model; a pick goes to the agent.
    rt.update(|s, _| s.overlay = None);
    rt.frame(0.0);
    assert!(a11y_node(&rt, "composer-effort")["name"].as_str().unwrap().contains("High"));
    click(&mut rt, "composer-effort");
    assert!(texts_in(&rt, "popover-reasoning").contains(&"Extra".to_owned()));
    click(&mut rt, "effort-medium");
    assert_eq!(
        rt.state.threads[0].control(crate::thread::ControlKind::Effort).map(|c| c.current.as_str()),
        Some("medium")
    );
    assert_eq!(rt.state.overlay, None);
}

#[test]
fn a_running_agents_chat_picks_its_model_in_the_one_picker() {
    use crate::thread::{Choice, Control, ControlKind};
    let mut rt = runtime();
    rt.update(|s, _| {
        let choice = |v: &str, n: &str| Choice { value: v.into(), name: n.into(), description: String::new() };
        let names = [
            ("a", "OpenCode / Muse Ember 1.1 Free"),
            ("b", "OpenCode / Nemotron 3.5 Super VL Free"),
            ("c", "SubQ / SubQ Savant 1.4"),
        ];
        let mut t = crate::thread::Thread::new(1, "OpenCode chat".into(), None);
        t.provider = "opencode".into();
        t.controls = vec![
            Control {
                id: "model".into(),
                name: "Model".into(),
                kind: ControlKind::Model,
                current: "a".into(),
                choices: names.iter().map(|(v, n)| choice(v, n)).collect(),
                boolean: false,
            },
            Control {
                id: "effort".into(),
                name: "Effort".into(),
                kind: ControlKind::Effort,
                current: "high".into(),
                choices: vec![choice("low", "Low"), choice("medium", "Medium"), choice("high", "High")],
                boolean: false,
            },
        ];
        t.items.push(crate::thread::Item::Assistant { text: "Here is the plan.".into() });
        t.ran = Some(("opencode".into(), "OpenCode · Muse Ember 1.1 Free".into()));
        t.ran_model = Some("a".into());
        s.threads.push(t);
        s.active_thread = Some(1);
        if let Some(p) = s.providers.iter_mut().find(|p| p.id == "opencode") {
            turn_on(p);
        }
        s.models.retain(|m| m.provider != "opencode");
        for (v, n) in names {
            s.models.push(crate::agent::models::ModelOption {
                id: v.into(),
                name: n.into(),
                provider: "opencode",
                ..Default::default()
            });
        }
        s.overlay = Some(Overlay::ComposerMenu(ComposerMenuKind::Model));
    });
    rt.frame(0.0);
    snap_window(&mut rt, "agent-model-picker");
    assert_eq!(
        rt.state.composer_model().map(|m| m.id.as_str()),
        Some("a"),
        "the picker marks the model the session runs"
    );
    assert!(rt.find("models").is_some() && rt.find("composer-effort").is_some());
    assert_eq!(crate::agent::models::short_name("opencode", "OpenCode / Muse Ember"), "Muse Ember");
    assert_eq!(crate::agent::models::short_name("opencode", "SubQ / SubQ Savant 1.4"), "SubQ / SubQ Savant 1.4");
    click(&mut rt, "model-pick-b");
    assert_eq!(
        rt.state.threads[0].control(ControlKind::Model).map(|c| c.current.as_str()),
        Some("b"),
        "the running session is told, not just Molly's default"
    );
    assert!(
        !rt.state.threads[0].items.iter().any(|i| matches!(i, crate::thread::Item::Switch { .. })),
        "picking a model draws nothing: the divider waits for a message sent with it"
    );
    let dividers = |rt: &Runtime<Molly>| {
        rt.state.threads[0]
            .items
            .iter()
            .filter_map(|i| match i {
                crate::thread::Item::Switch { from, to, handoff } => Some((from.clone(), to.clone(), *handoff)),
                _ => None,
            })
            .collect::<Vec<_>>()
    };
    rt.update(|s, _| s.send_to_chat(1, "go on".into(), Vec::new(), Vec::new()));
    rt.frame(0.0);
    assert_eq!(
        dividers(&rt),
        [("OpenCode · Muse Ember 1.1 Free".to_owned(), "OpenCode · Nemotron 3.5 Super VL Free".to_owned(), false)],
        "the message starts under where the model changed"
    );
    let items = &rt.state.threads[0].items;
    assert!(
        matches!((&items[1], &items[2]), (crate::thread::Item::Switch { .. }, crate::thread::Item::User { .. })),
        "the divider sits above the message"
    );
    rt.update(|s, _| s.send_to_chat(1, "and more".into(), Vec::new(), Vec::new()));
    assert_eq!(dividers(&rt).len(), 1, "the same model again adds none");
    // Reopened, the agent's list hasn't named its models yet, so the same model reads as its id:
    // that's no switch, and neither is its name coming back.
    let named =
        |s: &mut Molly, name: &str| s.models.iter_mut().filter(|m| m.id == "b").for_each(|m| m.name = name.into());
    let friendly = rt.state.find_model("b").unwrap().name.clone();
    rt.update(|s, _| named(s, "nemotron-3.5-super-vl-free"));
    rt.update(|s, _| s.send_to_chat(1, "after a restart".into(), Vec::new(), Vec::new()));
    rt.update(|s, _| named(s, &friendly));
    rt.update(|s, _| s.send_to_chat(1, "and again".into(), Vec::new(), Vec::new()));
    assert_eq!(dividers(&rt).len(), 1, "the same model under another name is no switch");
    // A different agent is a context handoff.
    rt.update(|s, _| s.switch_agent(1, "claude", None));
    assert_eq!(dividers(&rt).len(), 1, "switching alone adds none");
    rt.update(|s, _| s.send_to_chat(1, "over to you".into(), Vec::new(), Vec::new()));
    rt.frame(0.0);
    assert_eq!(
        dividers(&rt).last(),
        Some(&("OpenCode · Nemotron 3.5 Super VL Free".to_owned(), "Claude Code".to_owned(), true))
    );
    assert!(rt.find("item-1-1").is_some(), "the divider draws in the chat");
    snap_window(&mut rt, "model-switch-dividers");
}

#[test]
fn composer_pickers_leave_pending_decisions_visible_and_keep_the_caret_still() {
    for size in [(560.0, 480.0), (1024.0, 640.0), (1440.0, 900.0)] {
        for query in ["/", "Compare @net", "Compare @missing"] {
            let mut s = hermetic();
            crate::scene_mentions(&mut s, "");
            s.threads[0].commands = (0..10)
                .map(|n| crate::thread::SlashCommand {
                    name: format!("review-{n}"),
                    description: String::new(),
                    hint: String::new(),
                })
                .collect();
            let mut rt = Runtime::new(s, view, size, Env::new(false, 1.0));
            rt.frame(0.0);
            rt.update(|_, tx| tx.focus(crate::browser::COMPOSER_KEY, true));
            rt.settle_all();
            let editor = rect_of(&rt, crate::browser::COMPOSER_KEY);
            press(&mut rt, Key::Text(query.into()), Mods::default());
            for frame in 0..24 {
                rt.frame(1.0 / 60.0);
                let [_, top, _, h] = rect_of(&rt, "composer-suggestions");
                assert!(h >= 28.0 && top + h <= rect_of(&rt, "composer-surface")[1]);
                assert_eq!(rect_of(&rt, crate::browser::COMPOSER_KEY), editor);
                for key in ["ask-more", "approval-r1-deny", "approval-r1-allow"] {
                    let [_, y, _, height] = rect_of(&rt, key);
                    // The list opens over what's asked, which stays on the box.
                    let clear = y + height <= top || y >= top + h;
                    assert!(
                        y >= crate::theme::PANE_HEADER_H && clear && y + height <= rect_of(&rt, "composer-surface")[1],
                        "{size:?} {query} frame {frame}: {key} at {y}–{} vs picker at {top}",
                        y + height
                    );
                }
            }
            press(&mut rt, Key::Escape, Mods::default());
            assert!(rt.find("composer-suggestions").is_none());
            for _ in 0..24 {
                rt.frame(1.0 / 60.0);
                assert_eq!(rect_of(&rt, crate::browser::COMPOSER_KEY), editor);
            }
            assert!(rt.state.current_thread().unwrap().has_pending_approval());
            assert_eq!(rt.state.composer.text, query);
        }
    }
}

#[test]
fn a_request_shows_both_what_it_asks_for_and_its_details() {
    use crate::thread::{ApprovalOption, ApprovalState, Item, OptionKind};
    let mut s = hermetic();
    crate::scene_mentions(&mut s, "");
    let ask = |id: &str, tool: &str, summary: &str, detail: &str| Item::Approval {
        request_id: id.into(),
        tool: tool.into(),
        summary: summary.into(),
        detail: detail.into(),
        state: ApprovalState::Pending,
        options: vec![ApprovalOption::new("allow", "Allow once", OptionKind::AllowOnce)],
        diffs: Vec::new(),
        choice: None,
    };
    let long = "x".repeat(200);
    s.threads[0].items = vec![
        ask("a", "Run a command outside this chat’s folder", "/private/elsewhere", "make install"),
        ask("b", "Shell", &crate::agent::first_line(&long), &long),
    ];
    let mut rt = Runtime::new(s, view, (1024.0, 900.0), Env::new(false, 1.0));
    rt.frame(0.0);
    rt.settle_all();
    let shown = texts_in(&rt, "approval-a").join("\n");
    assert!(shown.contains("/private/elsewhere") && shown.contains("make install"), "{shown}");
    assert!(rt.find("approval-b").is_none(), "one at a time");
    click(&mut rt, "ask-next-1");
    rt.settle_all();
    let shown = texts_in(&rt, "approval-b").join("\n");
    assert!(shown.contains(&long) && !shown.contains('…'), "a command isn't shown twice: {shown}");
    let card = rect_of(&rt, "approval-b");
    let line = rt.elements().into_iter().find(|e| e.text.as_deref() == Some(long.as_str())).unwrap().rect;
    assert!(
        line[3] > 30.0 && line[0] + line[2] <= card[0] + card[2],
        "a command without spaces wraps instead of running out of sight: {line:?}"
    );
    snap_window(&mut rt, "request-details");
}

#[test]
fn shift_tab_goes_back_except_while_writing() {
    let back = Mods { shift: true, ..Mods::default() };
    let mut s = hermetic();
    crate::scene_mentions(&mut s, "");
    let mut rt = Runtime::new(s, view, (1024.0, 640.0), Env::new(false, 1.0));
    rt.frame(0.0);
    let focus = |rt: &mut Runtime<Molly>, key: &'static str| rt.update(|_, tx| tx.focus(key, true));
    let on = |rt: &mut Runtime<Molly>, key: &'static str| {
        let mut is = false;
        rt.update(|_, tx| is = tx.focus_within(key));
        is
    };

    // The agent waits: from an empty message back to its answers, and on to the message again.
    focus(&mut rt, crate::browser::COMPOSER_KEY);
    press(&mut rt, Key::Tab, back);
    assert!(on(&mut rt, "approval-r1-allow"), "the main answer is the nearest");
    press(&mut rt, Key::Tab, back);
    assert!(on(&mut rt, "ask-more"), "and the ones that last are behind it");
    for _ in 0..2 {
        press(&mut rt, Key::Tab, Mods::default());
    }
    assert!(on(&mut rt, crate::browser::COMPOSER_KEY));

    // Return is that answer's press.
    rt.update(|_, tx| tx.focus("approval-r1-allow", true));
    press(&mut rt, Key::Enter, Mods::default());
    assert!(!rt.state.current_thread().unwrap().has_pending_approval());
    crate::scene_mentions(&mut rt.state, "");
    rt.frame(0.0);
    focus(&mut rt, crate::browser::COMPOSER_KEY);

    // From a key under the message it goes back to the message.
    press(&mut rt, Key::Tab, Mods::default());
    assert!(on(&mut rt, "composer-add"));
    press(&mut rt, Key::Tab, back);
    assert!(on(&mut rt, crate::browser::COMPOSER_KEY));
    assert_eq!(rt.state.mode, InteractionMode::Chat, "going back changes nothing");

    // While writing it's the next mode, a request or not.
    press(&mut rt, Key::Text("Plan this".into()), Mods::default());
    press(&mut rt, Key::Tab, back);
    assert_eq!(rt.state.mode, InteractionMode::Plan);
    assert!(on(&mut rt, crate::browser::COMPOSER_KEY));
}

#[test]
fn return_presses_what_the_keyboard_is_on() {
    let mut rt = keyed_runtime();
    rt.update(|s, _| {
        s.threads.push(crate::thread::Thread::new(1, "Tea".into(), None));
        s.active_thread = Some(1);
        s.overlay = Some(Overlay::ConfirmDelete(1));
    });
    rt.frame(0.0);
    // As the question opens, Return closes it and never deletes.
    press(&mut rt, Key::Enter, Mods::default());
    assert_eq!((rt.state.threads.len(), rt.state.overlay), (1, None));
    rt.update(|s, _| s.overlay = Some(Overlay::ConfirmDelete(1)));
    rt.frame(0.0);
    press(&mut rt, Key::Tab, Mods::default());
    rt.update(|_, tx| assert_eq!(tx.focused(), Some("confirm-del-ok"), "after Cancel"));
    press(&mut rt, Key::Enter, Mods::default());
    assert!(rt.state.threads.is_empty());
}

#[test]
fn typing_keeps_every_way_to_answer_in_view() {
    let mut s = hermetic();
    crate::scene_mentions(&mut s, "");
    let mut rt = Runtime::new(s, view, (1024.0, 640.0), Env::new(false, 1.0));
    rt.frame(0.0);
    rt.settle_all();
    let timeline = crate::pages::chat::timeline_key(1);
    assert_eq!(rt.scroll_pinned(&timeline), Some(true));
    let (x, y) = rt.find(crate::browser::COMPOSER_KEY).unwrap();
    rt.pointer_down(x, y);
    rt.pointer_up(x, y);
    rt.settle_all();
    for input in ["Compare ", "@", "net"] {
        press(&mut rt, Key::Text(input.into()), Mods::default());
        for frame in 0..24 {
            rt.frame(1.0 / 60.0);
            let [top, foot] = [crate::theme::PANE_HEADER_H, rect_of(&rt, "composer-surface")[1]];
            for key in ["ask-more", "approval-r1-deny", "approval-r1-allow"] {
                let [_, y, _, h] = rect_of(&rt, key);
                assert!(
                    y >= top && y + h <= foot,
                    "{input} frame {frame}: {key} at {y}–{} vs {top}–{foot}, offset {:?}/{:?}, pinned {:?}",
                    y + h,
                    rt.scroll_offset_f64(&timeline),
                    rt.scroll_max_f64(&timeline),
                    rt.scroll_pinned(&timeline)
                );
            }
        }
    }
    assert!(rt.find("composer-suggestions").is_some());
    assert!(rt.state.current_thread().unwrap().has_pending_approval());
}

#[test]
fn launch_picker_keeps_the_folder_visible_and_covered_resume_actions_inert() {
    for size in [(560.0, 480.0), (1024.0, 640.0), (1440.0, 900.0)] {
        let mut s = hermetic();
        crate::scene_new_chat(&mut s, false);
        s.skills.commands = (0..10)
            .map(|n| crate::skills::Command {
                name: format!("review-{n}"),
                description: String::new(),
                body: format!("Review change {n}"),
            })
            .collect();
        // With the sidebar closed the chats to go back to are all listed here.
        s.sidebar.set_open(false);
        let mut rt = Runtime::new(s, view, size, Env::new(false, 1.0));
        rt.frame(0.0);
        rt.update(|_, tx| tx.focus(crate::browser::COMPOSER_KEY, true));
        rt.settle_all();
        let editor = rect_of(&rt, crate::browser::COMPOSER_KEY);
        let resume = |rt: &Runtime<Molly>| {
            rt.elements()
                .into_iter()
                .any(|e| e.key.as_deref().is_some_and(|k| k.starts_with("resume-")) && e.focusable && !e.inert)
        };
        assert!(resume(&rt));
        press(&mut rt, Key::Text("/".into()), Mods::default());
        rt.settle_all();
        let [_, top, _, height] = rect_of(&rt, "composer-suggestions");
        let [_, y, _, h] = rect_of(&rt, "launch-project");
        assert!(top + height <= y || top >= y + h, "{size:?} folder at {y} covered by {top}–{}", top + height);
        assert!(!resume(&rt));
        assert_eq!(rect_of(&rt, crate::browser::COMPOSER_KEY), editor);
        click(&mut rt, "slash-option-0");
        assert_eq!(rt.state.composer.text, "Review change 0");
        assert!(resume(&rt));
    }
}

/// 840 and 560 points wide at an Interface size of 200%.
#[test]
fn a_tiny_window_rests_the_box_at_the_bottom_and_has_room_for_its_suggestions() {
    for size in [(420.0, 300.0), (280.0, 240.0)] {
        let mut rt = Runtime::new(hermetic(), view, size, Env::new(false, 1.0));
        rt.update(|s, _| crate::chat_org::sidebar_scene(s));
        rt.frame(0.0);
        rt.settle_all();
        let [_, y, _, h] = rect_of(&rt, "composer");
        assert!((y + h - (size.1 - 3.0 * crate::theme::GUTTER)).abs() < 1.0, "the box ends at {} in {size:?}", y + h);

        let mut s = hermetic();
        crate::scene_new_chat(&mut s, false);
        s.skills.commands = (0..10)
            .map(|n| crate::skills::Command {
                name: format!("review-{n}"),
                description: String::new(),
                body: format!("Review change {n}"),
            })
            .collect();
        let mut rt = Runtime::new(s, view, size, Env::new(false, 1.0));
        rt.frame(0.0);
        rt.update(|_, tx| tx.focus(crate::browser::COMPOSER_KEY, true));
        rt.settle_all();
        press(&mut rt, Key::Text("/".into()), Mods::default());
        rt.settle_all();
        let [_, top, _, height] = rect_of(&rt, "composer-suggestions");
        assert!(top >= crate::theme::PANE_HEADER_H && height >= 2.0 * 28.0, "{top}–{} in {size:?}", top + height);
    }
}

#[test]
fn a_single_suggestion_names_the_selection_and_an_unavailable_folder_names_the_project() {
    let mut s = hermetic();
    crate::scene_mentions(&mut s, "");
    let mut rt = minimum_window(s);
    rt.update(|_, tx| tx.focus(crate::browser::COMPOSER_KEY, true));
    press(&mut rt, Key::Text("@auth".into()), Mods::default());
    let editor = a11y_node(&rt, crate::browser::COMPOSER_KEY);
    assert_eq!(editor["activeDescendant"], "mention-src/net/auth.rs");
    assert_eq!(editor["controls"][0], "file-mentions-rows");
    let input = a11y_node(&rt, "input");
    let help = input["description"].as_str().unwrap();
    assert!(help.contains("auth.rs") && help.contains("Return") && !help.contains("arrow"), "{help}");

    rt.update(|s, _| {
        s.files_index.clear();
        s.files_index_issue = Some("Can’t read this folder. Check its location and permissions.");
    });
    rt.frame(0.0);
    assert!(texts_in(&rt, "mention-status").iter().any(|text| text.contains("Network")));
    click(&mut rt, "mention-dismiss");
    assert!(rt.find("composer-suggestions").is_none());
    assert_eq!(rt.state.composer.text, "@auth");
}

#[test]
fn empty_command_status_tracks_discovery_and_escape_keeps_the_turn_running() {
    let mut rt = keyed_runtime();
    rt.update(|s, tx| {
        let mut thread = crate::thread::Thread::new(1, "Review".into(), None);
        thread.provider = "claude".into();
        s.threads.push(thread);
        s.active_thread = Some(1);
        s.command_probes.insert("claude");
        tx.focus(crate::browser::COMPOSER_KEY, true);
    });
    make_busy(&mut rt, 1);
    press(&mut rt, Key::Text("/".into()), Mods::default());
    assert!(texts_in(&rt, "slash-status").iter().any(|s| s.contains("Claude Code commands")));
    rt.update(|s, _| {
        s.command_probes.clear();
        s.threads[0].commands.push(crate::thread::SlashCommand {
            name: "review".into(),
            description: "Review changes".into(),
            hint: String::new(),
        });
    });
    rt.frame(0.0);
    assert!(rt.find("slash-option-0").is_some());
    press(&mut rt, Key::Text("other".into()), Mods::default());
    assert!(texts_in(&rt, "slash-status").iter().any(|s| s.contains("No matching commands")));
    press(&mut rt, Key::Escape, Mods::default());
    assert_eq!(rt.state.composer.text, "/other");
    assert_eq!(cancels(&rt, 1), 0);
    assert!(rt.find("composer-suggestions").is_none());
    press(&mut rt, Key::Text("/file".into()), Mods::default());
    assert!(rt.find("composer-suggestions").is_none());
}

#[test]
fn picker_highlight_follows_each_keystroke_without_leaving_a_second_selection() {
    let mut s = hermetic();
    s.skills.commands = (0..8)
        .map(|n| crate::skills::Command {
            name: format!("review-{n}"),
            description: String::new(),
            body: format!("Review {n}"),
        })
        .collect();
    let mut rt = Runtime::new(s, view, (1024.0, 640.0), Env::new(false, 1.0));
    rt.frame(0.0);
    rt.update(|_, tx| tx.focus(crate::browser::COMPOSER_KEY, true));
    press(&mut rt, Key::Text("/".into()), Mods::default());
    rt.settle_all();
    for selected in 0..8 {
        if selected > 0 {
            press(&mut rt, Key::Down, Mods::default());
        }
        // The accessibility tree can already have one selection while the old highlight fades out.
        rt.frame(1.0 / 60.0);
        let lit: Vec<String> = rt
            .elements()
            .into_iter()
            .filter(|e| e.fill.a > 0.0)
            .filter_map(|e| e.key)
            .filter(|key| key.starts_with("slash-option-"))
            .collect();
        assert_eq!(lit, [format!("slash-option-{selected}")]);
    }
}

#[test]
fn first_chat_picker_is_clickable_even_without_resume_rows() {
    let mut s = hermetic();
    s.skills.commands = (0..8)
        .map(|n| crate::skills::Command {
            name: format!("task-{n}"),
            description: String::new(),
            body: format!("Task {n}"),
        })
        .collect();
    let mut rt = minimum_window(s);
    rt.update(|_, tx| tx.focus(crate::browser::COMPOSER_KEY, true));
    press(&mut rt, Key::Text("/".into()), Mods::default());
    rt.settle_all();
    assert!(rt.find("launch-recent").is_none());
    click(&mut rt, "slash-option-1");
    assert_eq!(rt.state.composer.text, "Task 1");
}

#[test]
fn at_mentions_files_and_slash_commands_take_the_keyboard() {
    let mut rt = runtime();
    rt.update(|s, _| {
        s.files_index = ["src/main.rs", "src/model.rs", "README.md"].map(String::from).into_iter().collect();
        s.composer = rune::TextEdit::new("look at @mod");
    });
    rt.frame(0.0);
    assert!(rt.find("file-mentions").is_some());
    assert!(rt.find("mention-src/model.rs").is_some());
    assert!(rt.find("mention-README.md").is_none(), "only matches show");
    // Enter inserts the highlighted path instead of sending the message.
    rt.update(|_, tx| tx.focus(crate::browser::COMPOSER_KEY, false));
    rt.frame(0.0);
    press(&mut rt, Key::Enter, Mods::default());
    assert_eq!(rt.state.composer.text, "look at @src/model.rs ");
    assert!(rt.state.threads.is_empty(), "nothing was sent");
    // Esc closes the list; typing opens it again.
    rt.update(|s, _| {
        s.composer = rune::TextEdit::new("@src/m");
        s.composer.focused = true;
    });
    rt.frame(0.0);
    press(&mut rt, Key::Escape, Mods::default());
    assert!(rt.find("file-mentions").is_none());
    press(&mut rt, Key::Text("o".into()), Mods::default());
    assert_eq!(rt.state.composer.text, "@src/mo", "the key reached the field");
    assert!(rt.find("file-mentions").is_some(), "typing reopens it");

    // The / menu: arrows move the highlight, Enter fills the command in.
    let mut rt = runtime();
    rt.update(|s, _| {
        let mut t = crate::thread::Thread::new(1, "Chat".into(), None);
        t.commands = vec![
            crate::thread::SlashCommand {
                name: "review".into(),
                description: "Review a PR".into(),
                hint: "<pr>".into(),
            },
            crate::thread::SlashCommand {
                name: "compact".into(),
                description: "Compact the chat".into(),
                hint: String::new(),
            },
        ];
        s.threads.push(t);
        s.active_thread = Some(1);
        s.composer = rune::TextEdit::new("/re");
    });
    rt.frame(0.0);
    assert!(rt.find("slash-commands").is_some());
    rt.update(|_, tx| tx.focus(crate::browser::COMPOSER_KEY, false));
    rt.frame(0.0);
    press(&mut rt, Key::Enter, Mods::default());
    assert_eq!(rt.state.composer.text, "/review ");
    rt.update(|s, _| {
        s.skills.commands = (0..80)
            .map(|i| crate::skills::Command {
                name: format!("check-{i}"),
                description: "Review changes".into(),
                body: format!("Run check {i}"),
            })
            .collect();
        s.composer = rune::TextEdit::new("/check");
        s.composer.focused = true;
    });
    rt.frame(0.016);
    for _ in 0..10 {
        press(&mut rt, Key::Down, Mods::default());
    }
    for _ in 0..30 {
        rt.frame(0.016);
    }
    assert!(rt.scroll_offset_f64("slash-commands").unwrap().1 > 0.0);
    press(&mut rt, Key::Text("-".into()), Mods::default());
    rt.frame(0.016);
    assert_eq!(rt.state.command_sel, 0);
    assert_eq!(rt.scroll_offset_f64("slash-commands").unwrap().1, 0.0);
    for _ in 0..10 {
        press(&mut rt, Key::Down, Mods::default());
    }
    press(&mut rt, Key::Enter, Mods::default());
    assert_eq!(rt.state.composer.text, "Run check 10");
}

#[test]
fn a_secret_form_field_is_masked_and_never_shown_in_the_chat() {
    use crate::thread::{FieldKind, FormField, FormState, Item};
    let mut rt = runtime();
    rt.update(|s, _| {
        let mut t = crate::thread::Thread::new(1, "Chat".into(), None);
        t.push(Item::Form {
            request_id: "req-secret".into(),
            source: "Hermetic".into(),
            message: "A token, please".into(),
            fields: vec![FormField {
                key: "token".into(),
                title: "Token".into(),
                description: String::new(),
                kind: FieldKind::Text { format: None, min_len: None, max_len: None },
                required: true,
                default: None,
                secret: true,
                open: false,
            }],
            url: None,
            state: FormState::Pending,
            answers: Vec::new(),
        });
        s.threads.push(t);
        s.active_thread = Some(1);
    });
    rt.update(|s, _| {
        if let Some(edit) = s.form_text(1, "req-secret", "token") {
            edit.replace_text("hunter2".to_owned());
        }
    });
    rt.frame(0.0);
    let words = rt.elements().iter().filter_map(|e| e.text.clone()).collect::<Vec<_>>().join("\n");
    assert!(!words.contains("hunter2"), "the secret never shows, even to the person");
    // It goes to the agent, but the chat keeps only the mask.
    rt.update(|s, _| s.submit_form(1, "req-secret"));
    let answers = rt.state.threads[0].items.iter().find_map(|i| match i {
        Item::Form { answers, .. } => Some(answers.clone()),
        _ => None,
    });
    assert_eq!(answers, Some(vec![("Token".to_owned(), "••••••".to_owned())]));
}

#[test]
fn pairing_a_machine_lists_it_in_settings() {
    let dir = std::env::temp_dir().join(format!("molly-pair-ui-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let path = dir.join("host.sock");
    let listener = crate::local_link::Listener::bind(&path).expect("the host listens");
    let host = std::thread::spawn(move || {
        let mut conn = listener.accept().expect("Molly connects");
        let line = conn.read_line().unwrap();
        assert!(line.contains("\"code\":\"123456\""), "{line}");
        conn.reply(
            &serde_json::json!({ "paired": { "id": "host-1", "name": "VPS", "access": "approval" } }).to_string(),
        )
        .unwrap();
    });
    let mut rt = runtime();
    rt.update(|s, _| {
        s.open_settings(SettingsSection::Providers);
        s.host_address = rune::TextEdit::new(path.to_string_lossy().into_owned());
        s.host_code = rune::TextEdit::new("123456");
    });
    rt.frame(0.0);
    click(&mut rt, "host-setup");
    click(&mut rt, "host-pair");
    assert_eq!(rt.state.hosts.len(), 1, "the machine is listed");
    assert!(rt.find("host-code").is_none(), "the pairing form closes after success");
    host.join().unwrap();
    assert_eq!(rt.state.hosts[0].name, "VPS");
    assert!(rt.find("host-forget-0").is_some());
    // Forgetting takes it off.
    click(&mut rt, "host-forget-0");
    assert!(rt.state.hosts.is_empty());
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn paired_chat_keeps_the_draft_when_offline_and_never_uses_a_local_folder() {
    use crate::hosts::{Endpoint, HostAccess, PairedHost};
    for width in [840., 1100., 1440.] {
        for (theme, mode) in [("light", ColorMode::Light), ("dark", ColorMode::Dark)] {
            let mut s = hermetic();
            s.settings.color_mode = mode;
            let path = std::env::temp_dir().join(format!("molly-drop-{}-{width}-{theme}", std::process::id()));
            let listener = crate::local_link::Listener::bind(&path).unwrap();
            let drop_link = std::thread::spawn(move || {
                let mut conn = listener.accept().unwrap();
                let _ = conn.read_line().unwrap();
                conn.reply("{}").unwrap();
            });
            s.hosts.push(PairedHost {
                id: "host-1".into(),
                name: "Build Mac".into(),
                address: path.to_string_lossy().into_owned(),
                access: HostAccess::Approval,
                endpoint: Some(Endpoint {
                    key: "fixture".into(),
                    provider: "claude".into(),
                    folder: "/Users/developer/Projects/interactive-editor/worktrees/feature/a-very-long-checkout-name"
                        .into(),
                }),
            });
            s.open_settings(SettingsSection::Providers);
            let mut rt = Runtime::new(s, view, (width, 720.), Env::new(false, 1.0));
            rt.set_system_reduced_motion(true);
            rt.frame(0.016);
            rt.update(|_, tx| tx.scroll_into_view("host-chat-0"));
            rt.frame(0.016);
            snap_window(&mut rt, &format!("paired-{width}-{theme}"));
            click(&mut rt, "host-chat-0");
            assert!(rt.find("host-location").is_some());
            assert!(rt.find("composer-env").is_none());
            assert!(rt.state.current_thread().unwrap().cwd.is_none());
            rt.update(|s, _| {
                s.composer.text = "hello".into();
                s.submit_composer();
            });
            let until = std::time::Instant::now() + std::time::Duration::from_secs(3);
            while rt.state.active_turn_running() {
                rt.state.drain_agent_events();
                assert!(std::time::Instant::now() < until);
                std::thread::yield_now();
            }
            rt.frame(0.016);
            drop_link.join().unwrap();
            snap_window(&mut rt, &format!("offline-{width}-{theme}"));
            assert!(rt.find("notice-reconnect-1").is_some());
            rt.update(|s, _| {
                s.composer.text = "keep my draft".into();
                s.submit_composer();
            });
            assert_eq!(rt.state.composer.text, "keep my draft");
            assert_eq!(
                rt.state.threads[0].items.iter().filter(|i| matches!(i, crate::thread::Item::User { .. })).count(),
                1
            );
        }
    }
}

#[test]
fn stopping_a_delegated_chat_from_its_composer_answers_the_call() {
    use crate::browser_agent::Call;
    use crate::thread::Thread;
    let (call, answers) = Call::new(2, "delegate_task", serde_json::json!({ "prompt": "do it" }));
    let mut rt = runtime();
    rt.update(move |s, _| {
        let mut child = Thread::new(2, "Delegated".into(), None);
        child.preparing = Some("Working".into());
        child.status = crate::thread::ThreadStatus::Working;
        s.threads.push(child);
        s.delegated.insert(2, vec![call]);
    });
    rt.frame(0.0);
    click(&mut rt, "thread-2");
    assert_eq!(rt.state.active_thread, Some(2));
    assert_eq!(rt.state.overlay, None);
    // Stopping it answers the call that started it.
    click(&mut rt, "composer-stop");
    assert!(answers.recv_timeout(std::time::Duration::from_secs(1)).unwrap().is_err());
}

#[test]
fn a_subagent_chat_is_marked_in_the_sidebar() {
    let mut rt = runtime();
    rt.update(|s, _| {
        let mut t = crate::thread::Thread::new(1, "Sub".into(), None);
        t.delegated_from = Some(9);
        s.threads.push(t);
        s.threads.push(crate::thread::Thread::new(2, "Plain".into(), None));
    });
    rt.frame(0.0);
    assert!(rt.find("subagent-mark-1").is_some(), "the subagent is marked");
    assert!(rt.find("subagent-mark-2").is_none(), "an ordinary chat isn't");
}

#[test]
fn reopening_molly_keeps_a_pending_folder_choice_and_its_message() {
    for scene in [crate::scene_folder_missing, crate::worktrees::failed_scene] {
        let mut s = hermetic();
        scene(&mut s, false);
        let items = s.threads[0].items.len();
        s.resume_held();
        assert_eq!(s.threads[0].items.len(), items);
        assert_eq!(s.threads[0].held.len(), 1);
        assert!(s.threads[0].waiting_for_folder());
    }
}

#[test]
fn a_chat_opens_in_its_own_window() {
    use crate::thread::{Item, Thread};
    let mut rt = runtime();
    rt.update(|s, _| {
        let mut t = Thread::new(1, "Windowed".into(), None);
        t.push(Item::User {
            text: "hello there".into(),
            attachments: Vec::new(),
            context: Vec::new(),
            checkpoint: None,
        });
        s.threads.push(t);
        agents_on(s);
        s.detached.insert("chat-1".into(), 1);
        s.window_text.insert("chat-1".into(), rune::TextEdit::new("a draft"));
    });
    rt.set_window_key(Some("chat-1"));
    rt.frame(0.0);
    assert!(rt.find("detached-chat").is_some(), "the chat window draws");
    assert!(rt.find("detached-chat-head").is_some());
    let title = rect_of(&rt, "detached-chat-title");
    #[cfg(not(target_os = "macos"))]
    assert_eq!(title[0], 2.0 * crate::theme::GUTTER);
    #[cfg(target_os = "macos")]
    assert!(title[0] >= 76.0, "the title starts clear of the window controls");
    assert!(
        (title[1] + title[3] / 2.0 - 32.0).abs() < 1.5,
        "the title sits on the lights' line, as in the main window"
    );
    assert!(rt.find("detached-composer-input").is_some(), "it has its own composer");
    assert!(rt.find("detached-composer-send").is_some());
    let can_send = |rt: &Runtime<Molly>| {
        rt.elements().into_iter().find(|e| e.key.as_deref() == Some("detached-composer-send")).unwrap().focusable
    };
    assert!(can_send(&rt));
    rt.update(|s, _| {
        s.window_text.insert("chat-1".into(), rune::TextEdit::new("   "));
    });
    rt.frame(0.016);
    assert!(!can_send(&rt));
    click(&mut rt, "detached-composer-send");
    assert_eq!(rt.state.threads[0].items.len(), 1);
    assert!(rt.find("sidebar-nav").is_none(), "no sidebar in the chat window");
    // Back in the main window the shell is whole again.
    rt.set_window_key(Some("main"));
    rt.frame(0.0);
    assert!(rt.find("sidebar-nav").is_some());
}

#[test]
fn sidebar_chat_labels_identify_requests_running_turns_and_unread_replies() {
    use crate::thread::{Thread, ThreadStatus};
    let mut rt = runtime();
    rt.update(|s, _| {
        s.projects.push(crate::state::Project { id: 1, name: "Alpha".into(), path: "/tmp/alpha".into() });
        let mut waiting = Thread::new(1, "Needs an answer".into(), Some(1));
        waiting.status = ThreadStatus::Waiting;
        let mut working = Thread::new(2, "Busy".into(), None);
        working.status = ThreadStatus::Working;
        working.preparing = Some("Working".into());
        let quiet = Thread::new(3, "Just a chat".into(), None);
        let mut unread = Thread::new(4, "Unread reply".into(), None);
        unread.unread = true;
        s.threads.extend([waiting, working, quiet, unread]);
    });
    rt.frame(0.0);
    for (id, status) in [(1, "Needs input"), (2, "In progress"), (3, "Just a chat"), (4, "Unread")] {
        let node = a11y_node(&rt, &format!("thread-{id}"));
        assert!(node["name"].as_str().is_some_and(|s| s.ends_with(status)), "{node}");
    }
    assert_eq!(crate::activity::running_for(100, 225), "2m");
    assert_eq!(crate::activity::running_for(0, 3_900), "1h 5m");
    click(&mut rt, "thread-1");
    assert_eq!(rt.state.active_thread, Some(1));
    assert!(rt.find("timeline-wrap-1").is_some());
}

#[test]
fn media_in_a_reply_or_an_attachment_plays_in_the_browser() {
    use crate::thread::{Attachment, Item, Thread};
    let mut rt = runtime();
    rt.update(|s, _| {
        let mut t = Thread::new(1, "Media".into(), None);
        t.cwd = Some(std::env::temp_dir().to_string_lossy().into_owned());
        t.push(Item::Assistant { text: "Watch [the demo](https://example.com/demo.mp4) now.".into() });
        t.push(Item::User {
            text: String::new(),
            attachments: vec![Attachment {
                path: std::env::temp_dir().join("take.mp3").to_string_lossy().into_owned(),
                name: "take.mp3".into(),
                image: None,
            }],
            context: Vec::new(),
            checkpoint: None,
        });
        s.threads.push(t);
        s.active_thread = Some(1);
    });
    for _ in 0..10 {
        rt.frame(1.0 / 60.0);
    }
    assert!(rt.find("msg-0-media-0").is_some(), "a media link gets a card");
    assert!(rt.find("msg-1-media-0").is_some(), "a media attachment's tile plays it");
    // Playing opens the Browser tab on it.
    click(&mut rt, "msg-0-media-0-play");
    assert_eq!(rt.state.rail_tab, crate::state::RailTab::Browser);
    assert_eq!(rt.state.browser.tabs.len(), 1);
}

#[test]
fn local_media_names_with_url_delimiters_get_playable_cards() {
    use crate::thread::{Attachment, Item, Thread};
    let mut rt = runtime();
    let folder = std::env::temp_dir();
    let path = folder.join("take #1%.mp3").to_string_lossy().into_owned();
    std::fs::write(&path, "ID3").unwrap();
    rt.update(|s, _| {
        let mut t = Thread::new(1, "Media".into(), None);
        t.push(Item::User {
            text: String::new(),
            attachments: vec![Attachment { path: path.clone(), name: "take #1%.mp3".into(), image: None }],
            context: Vec::new(),
            checkpoint: None,
        });
        s.threads.push(t);
        s.active_thread = Some(1);
    });
    for _ in 0..10 {
        rt.frame(1.0 / 60.0);
    }
    assert!(rt.find("msg-0-media-0").is_some(), "a hash in a local filename isn't a URL fragment");
    click(&mut rt, "msg-0-media-0");
    // With no browser set up it plays in the computer's own app.
    assert_eq!(
        rt.take_path_requests().into_iter().map(|r| r.path).collect::<Vec<_>>(),
        [std::path::PathBuf::from(&path)]
    );
    let _ = std::fs::remove_file(&path);
}

#[test]
fn a_linked_pull_request_shows_above_the_composer() {
    use crate::thread::{LinkKind, ThreadLink};
    let mut rt = runtime();
    rt.update(|s, _| {
        let mut t = crate::thread::Thread::new(1, "Chat".into(), None);
        t.links.push(ThreadLink {
            kind: LinkKind::PullRequest,
            repo: "o/r".into(),
            number: 12,
            title: "Fix it".into(),
            url: "https://github.com/o/r/pull/12".into(),
            state: "OPEN".into(),
            checks: Some("fail".into()),
            own: false,
            refresh: crate::links::Refresh::Current,
        });
        s.threads.push(t);
        s.active_thread = Some(1);
    });
    rt.frame(0.0);
    assert!(rt.find("chat-link-0").is_some());
    assert!(rt.find("chat-link-rerun-0").is_some(), "a failed check can be re-run");
    // The + opens the field, and linking a URL adds the chip.
    click(&mut rt, "chat-link-open");
    assert!(rt.find("chat-link-input").is_some());
    rt.update(|s, _| s.link_input = rune::TextEdit::new("https://github.com/o/r/issues/3"));
    // Let the field's entrance settle before pressing its key.
    for _ in 0..60 {
        rt.frame(1.0 / 60.0);
    }
    click(&mut rt, "chat-link-ok");
    assert_eq!(rt.state.threads[0].links.len(), 2);
    assert!(rt.find("chat-link-1").is_some());
    assert!(!rt.state.linking, "linking closes the field");
    // Unlinking removes it.
    click(&mut rt, "chat-link-remove-0");
    assert_eq!(rt.state.threads[0].links.len(), 1);
    rt.update(|s, _| {
        s.defer_jobs();
        s.refresh_links();
    });
    rt.frame(0.016);
    assert!(rt.find("chat-link-rerun-0").is_none());
    rt.update(|s, _| s.finish_jobs());
    rt.frame(0.016);
    assert!(rt.find("chat-link-refresh-0").is_some());
    assert!(rt.state.threads[0].links[0].checks.is_none());
}

#[test]
fn resolved_chat_link_body_opens_the_url_but_unlink_does_not() {
    for (theme, mode) in [("light", ColorMode::Light), ("dark", ColorMode::Dark)] {
        let mut rt = chats_open(1);
        rt.update(|s, _| {
            s.settings.color_mode = mode;
            s.settings.open_links_in_molly = true;
            let mut link =
                crate::links::placeholder(crate::thread::LinkKind::Issue, "o/r", 3, "https://github.com/o/r/issues/3");
            link.refresh = crate::links::Refresh::Current;
            s.threads[0].links.push(link);
        });
        rt.frame(0.0);
        snap_window(&mut rt, &format!("linked-issue-{theme}"));
        click(&mut rt, "chat-link-body-0");
        assert_eq!(rt.state.browser.address.text, "https://github.com/o/r/issues/3");
        assert_eq!(rt.state.browser.tabs.len(), 1);
        click(&mut rt, "chat-link-remove-0");
        assert!(rt.state.threads[0].links.is_empty());
        assert_eq!(rt.state.browser.tabs.len(), 1);
    }
}

/// A pull request that's over: how it ended, and nothing about its checks any more.
#[test]
fn a_linked_pull_request_shows_how_it_ended() {
    for (theme, mode) in [("light", ColorMode::Light), ("dark", ColorMode::Dark)] {
        for (state, says) in [("OPEN", "Checks failed"), ("MERGED", "Merged"), ("CLOSED", "Closed")] {
            let mut rt = chats_open(1);
            rt.update(|s, _| {
                s.settings.color_mode = mode;
                let mut link = crate::links::placeholder(
                    crate::thread::LinkKind::PullRequest,
                    "o/r",
                    3,
                    "https://github.com/o/r/pull/3",
                );
                (link.title, link.state, link.checks) = ("Cap the wait".into(), state.into(), Some("fail".into()));
                link.refresh = crate::links::Refresh::Current;
                s.threads[0].links.push(link);
            });
            rt.frame(0.0);
            snap_window(&mut rt, &format!("linked-pr-{state}-{theme}"));
            let label = rt
                .elements()
                .iter()
                .find(|e| e.key.as_deref() == Some("chat-link-body-0"))
                .and_then(|e| e.label.clone())
                .unwrap();
            assert_eq!(label, format!("pull request o/r#3 · Cap the wait · {says}"));
            assert_eq!(rt.find("chat-link-rerun-0").is_some(), state == "OPEN");
            // The chat's own: its repository and its title are on screen already.
            let says = if state == "OPEN" { "Checks failed" } else { says };
            let shown = |rt: &Runtime<Molly>, words: &str| {
                rt.elements().iter().any(|e| e.path.contains("chat-link-body-0") && e.text.as_deref() == Some(words))
            };
            assert!(shown(&rt, "o/r#3") && !shown(&rt, "#3"));
            rt.update(|s, _| {
                s.threads[0].links[0].own = true;
                s.threads[0].title = "Cap the wait".into();
            });
            rt.frame(0.0);
            snap_window(&mut rt, &format!("own-pr-{state}-{theme}"));
            assert!(shown(&rt, "#3") && shown(&rt, says) && !shown(&rt, "o/r#3"), "{state}");
            // Reading it again changes nothing on screen.
            rt.update(|s, _| s.threads[0].links[0].refresh = crate::links::Refresh::Reading(1));
            rt.frame(0.0);
            assert!(shown(&rt, says) && !shown(&rt, "Refreshing"), "{state}");
        }
    }
}

#[test]
fn forking_a_message_starts_a_new_chat_with_the_history_up_to_it() {
    use crate::thread::{Item, Thread};
    let mut rt = runtime();
    rt.update(|s, _| {
        s.next_thread_id = 2;
        let mut t = Thread::new(1, "Original".into(), None);
        t.provider = "claude".into();
        t.session_id = Some("sess-1".into());
        t.push(Item::User { text: "first".into(), attachments: Vec::new(), context: Vec::new(), checkpoint: None });
        t.push(Item::Assistant { text: "one".into() });
        t.push(Item::User { text: "second".into(), attachments: Vec::new(), context: Vec::new(), checkpoint: None });
        t.push(Item::Assistant { text: "two".into() });
        s.threads.push(t);
        s.active_thread = Some(1);
    });
    rt.frame(0.0);
    assert!(rt.find("msg-1-fork").is_some(), "each message can fork");
    click(&mut rt, "msg-1-fork");
    assert_eq!(rt.state.active_thread, Some(2), "the fork opens");
    let fork = rt.state.threads.iter().find(|t| t.id == 2).expect("the fork exists");
    assert_eq!(fork.title, "Original (fork)");
    assert_eq!(fork.items.len(), 2, "the history up to that message, and it");
    assert_eq!(fork.items[1], Item::Assistant { text: "one".into() });
    assert_eq!(fork.provider, "claude", "it continues with the same agent");
    assert!(fork.session_id.is_none() && fork.sessions.is_empty(), "on a fresh session");
    assert_eq!(rt.state.threads[0].id, 2, "the fork is the newest chat");
}

#[test]
fn forking_in_a_split_opens_beside_the_source_or_replaces_it_when_full() {
    use crate::panes::{Axis, Node};
    use crate::thread::{Item, Thread};
    for (count, expected) in [(2, vec![1, 2, 5]), (4, vec![1, 5, 3, 4])] {
        let mut rt = runtime();
        rt.update(|s, _| {
            for id in 1..=count {
                let mut t = Thread::new(id, format!("Chat {id}"), None);
                t.push(Item::Assistant { text: "answer".into() });
                s.threads.push(t);
            }
            s.active_thread = Some(1);
            s.next_thread_id = 5;
            s.panes.tree = Some(Node::Split(Axis::Column, (1..=count).map(Node::Pane).collect(), Vec::new()));
            assert_eq!(s.fork_thread(2, 0), Some(5));
            assert_eq!(s.active_thread, Some(5));
            assert_eq!(s.split_chats(), Some(expected));
            assert!(s.threads.iter().any(|t| t.id == 2 && !t.archived));
        });
    }
}

#[test]
fn a_chat_with_no_session_still_lists_its_agents_own_commands() {
    let mut rt = runtime();
    rt.update(|s, _| {
        let cmd = |name: &str| crate::thread::SlashCommand {
            name: name.into(),
            description: format!("{name} desc"),
            hint: String::new(),
        };
        // What the agent said last time (saved, or read without a chat): built-ins, a skill
        // Molly also knows, and Grok Build's id-stamped copy of it.
        s.agent_commands
            .insert("claude", vec![cmd("review-skill"), cmd("goal"), cmd("loop"), cmd("synced-a1_b2-review-skill")]);
        s.skills.skills.push(crate::skills::Skill {
            name: "review-skill".into(),
            description: "Molly's copy".into(),
            path: "/s/review-skill/SKILL.md".into(),
        });
        s.skills.skills.push(crate::skills::Skill {
            name: "only-molly".into(),
            description: "Not the agent's".into(),
            path: "/s/only-molly/SKILL.md".into(),
        });
        let mut t = crate::thread::Thread::new(1, "Chat".into(), None);
        t.provider = "claude".into();
        s.threads.push(t);
        s.active_thread = Some(1);
        s.composer = rune::TextEdit::new("/");
    });
    rt.frame(0.0);
    let rows: Vec<String> = texts_in(&rt, "slash-commands").into_iter().filter(|t| t.starts_with('/')).collect();
    assert_eq!(
        rows,
        ["/goal", "/loop", "/review-skill", "/only-molly"],
        "its own commands first, its skills next, then Molly's own: {rows:?}"
    );
    rt.update(|s, _| {
        s.composer = rune::TextEdit::new("/go");
        s.composer.focused = true;
    });
    rt.frame(0.0);
    press(&mut rt, Key::Enter, Mods::default());
    assert_eq!(rt.state.composer.text, "/goal ", "an agent's command is sent as the agent knows it");
}

#[test]
fn design_is_offered_before_it_is_added_where_the_name_is_free() {
    let mut s = hermetic();
    let mut thread = crate::thread::Thread::new(1, "Checkout".into(), None);
    thread.provider = "claude".into();
    thread.commands.push(crate::thread::SlashCommand {
        name: "describe".into(),
        description: String::new(),
        hint: String::new(),
    });
    s.threads.push(thread);
    s.active_thread = Some(1);
    s.composer = rune::TextEdit::new("/des");
    let mut rt = minimum_window(s);
    assert!(texts_in(&rt, "slash-commands").iter().any(|t| t.starts_with("Make a page or an app screen")));
    rt.update(|s, _| s.threads[0].provider = "pi".into());
    rt.frame(0.0);
    assert!(!texts_in(&rt, "slash-commands").iter().any(|t| t == "/design"), "Pi can't make one");
    assert!(!rt.state.settings.design, "seeing it isn't asking for it");
}

#[test]
fn design_is_listed_once_it_is_added_and_is_mollys() {
    let mut s = hermetic();
    let mut thread = crate::thread::Thread::new(1, "Checkout".into(), None);
    thread.provider = "claude".into();
    thread.commands.push(crate::thread::SlashCommand {
        name: "design".into(),
        description: "Theirs".into(),
        hint: String::new(),
    });
    s.threads.push(thread);
    s.active_thread = Some(1);
    s.skills.commands.push(crate::skills::Command {
        name: "design".into(),
        description: "Mine".into(),
        body: "Draw it.".into(),
    });
    s.composer = rune::TextEdit::new("/design");
    let mut rt = minimum_window(s);
    let listed = |rt: &Runtime<Molly>| texts_in(rt, "slash-commands");
    let count = |rt: &Runtime<Molly>| listed(rt).iter().filter(|t| *t == "/design").count();
    assert_eq!(count(&rt), 2);
    rt.update(|s, _| s.settings.design = true);
    rt.frame(0.0);
    assert_eq!(count(&rt), 1);
    assert!(listed(&rt).iter().any(|t| t.starts_with("Make a page or an app screen")), "{:?}", listed(&rt));
    assert!(!listed(&rt).iter().any(|t| t == "Skill"), "a word nobody new to Molly needs");
}

#[test]
fn an_agent_skill_and_its_local_copy_share_one_suggestion() {
    let mut s = hermetic();
    let mut thread = crate::thread::Thread::new(1, "Review".into(), None);
    thread.provider = "pi".into();
    thread.commands.push(crate::thread::SlashCommand {
        name: "skill:review".into(),
        description: "Review changes".into(),
        hint: String::new(),
    });
    s.skills.skills.push(crate::skills::Skill {
        name: "review".into(),
        description: "Local review".into(),
        path: "/s/review/SKILL.md".into(),
    });
    s.threads.push(thread);
    s.active_thread = Some(1);
    let mut rt = minimum_window(s);
    rt.update(|_, tx| tx.focus(crate::browser::COMPOSER_KEY, true));
    press(&mut rt, Key::Text("/review".into()), Mods::default());
    let commands: Vec<_> = texts_in(&rt, "slash-commands").into_iter().filter(|t| t.starts_with('/')).collect();
    assert_eq!(commands, ["/skill:review"]);
    press(&mut rt, Key::Enter, Mods::default());
    assert_eq!(rt.state.composer.text, "/skill:review ");
}

#[test]
fn skills_and_custom_commands_fill_the_composer() {
    let mut rt = runtime();
    rt.update(|s, _| {
        agents_on(s);
        s.skills.skills.push(crate::skills::Skill {
            name: "review".into(),
            description: "Review a diff".into(),
            path: "/s/review/SKILL.md".into(),
        });
        s.skills.commands.push(crate::skills::Command {
            name: "fix".into(),
            description: "Fix a test".into(),
            body: "Fix the failing test in $ARGUMENTS.".into(),
        });
        s.composer = rune::TextEdit::new("/re");
        s.composer.focused = true;
    });
    rt.frame(0.0);
    assert!(
        texts_in(&rt, "slash-commands").iter().any(|t| t == "/review"),
        "a skill is offered beside the agent's commands"
    );
    press(&mut rt, Key::Enter, Mods::default());
    assert_eq!(rt.state.composer.text, "/review ", "picking a skill puts its name in, never its text");
    // A typed command with arguments expands when sent, instead of sending.
    rt.update(|s, _| {
        s.composer = rune::TextEdit::new("/fix the login test");
        s.composer.focused = true;
    });
    rt.frame(0.0);
    press(&mut rt, Key::Enter, Mods::default());
    assert_eq!(rt.state.composer.text, "Fix the failing test in the login test.");
    assert!(rt.state.threads.is_empty(), "nothing was sent yet");
}

#[test]
fn send_button_expands_custom_command_before_sending() {
    let mut rt = runtime();
    rt.update(|s, _| {
        agents_on(s);
        s.skills.commands.push(crate::skills::Command {
            name: "fix".into(),
            description: "Fix a test".into(),
            body: "Fix the failing test in $ARGUMENTS.".into(),
        });
        s.composer = rune::TextEdit::new("/fix the login test");
    });
    rt.frame(0.0);

    click(&mut rt, "composer-send");
    assert_eq!(rt.state.composer.text, "Fix the failing test in the login test.");
    assert!(rt.state.threads.is_empty(), "nothing was sent yet");

    click(&mut rt, "composer-send");
    assert!(rt.state.composer.text.is_empty());
    assert_eq!(rt.state.threads[0].title, "Fix the failing test in the login test.");
}

#[test]
fn composer_popovers_and_thread_actions_work_end_to_end() {
    let mut rt = runtime();
    assert_eq!(rt.state.mode, InteractionMode::Chat);
    assert_eq!(rt.state.env_mode, EnvMode::Local);
    assert_eq!(rt.state.permission, Permission::Supervised);

    click(&mut rt, "composer-add");
    click(&mut rt, "composer-attach");
    assert!(rt.file_dialog().is_some(), "the first thing behind the plus opens the picker");
    rt.resolve_file_dialog(None).unwrap();
    rt.frame(0.0);
    assert!(rt.state.composer_files.is_empty());

    // Plan waits behind the plus; once on, its pill opens the mode menu and takes it off.
    click(&mut rt, "composer-add");
    click(&mut rt, "add-plan");
    assert_eq!((rt.state.mode, rt.state.overlay), (InteractionMode::Plan, None));
    click(&mut rt, "composer-mode-off");
    assert_eq!(rt.state.mode, InteractionMode::Chat);
    rt.update(|s, _| s.mode = InteractionMode::Plan);
    rt.frame(0.0);
    click(&mut rt, "composer-mode");
    assert_eq!(rt.state.overlay, Some(Overlay::ComposerMenu(ComposerMenuKind::Mode)));
    click(&mut rt, "mode-plan");
    assert_eq!(rt.state.mode, InteractionMode::Plan);
    assert_eq!(rt.state.overlay, None);

    // No guessed reasoning levels before choosing the model.
    rt.update(|s, _| turn_on(&mut s.providers[0]));
    rt.frame(0.0);
    assert!(rt.find("composer-effort").is_none());
    click(&mut rt, "composer-model");
    assert_eq!(rt.state.overlay, Some(Overlay::ComposerMenu(ComposerMenuKind::Model)));
    click(&mut rt, "model-pick-claude-opus-5-5");
    assert_eq!(rt.state.selected_model.as_deref(), Some("claude-opus-5-5"));
    assert_eq!(rt.state.overlay, None);

    click(&mut rt, "composer-effort");
    assert_eq!(rt.state.overlay, Some(Overlay::ComposerMenu(ComposerMenuKind::Reasoning)));
    click(&mut rt, "effort-max");
    assert_eq!(rt.state.effort, "max");
    assert_eq!(rt.state.overlay, None, "picking a level closes the menu");

    // Environment popover
    click(&mut rt, "launch-project");
    assert_eq!(rt.state.overlay, Some(Overlay::ComposerMenu(ComposerMenuKind::Environment)));
    press(&mut rt, Key::Escape, Mods::default());
    assert!(rt.find("launch-own-copy").is_none(), "the home folder has nothing to copy");

    // Permission popover
    click(&mut rt, "composer-add");
    click(&mut rt, "permission");
    assert_eq!(rt.state.overlay, Some(Overlay::ComposerMenu(ComposerMenuKind::Permission)));
    // A moment passes: any sooner it could be the second of a double press.
    rt.update(|s, _| s.pressed = Default::default());
    rt.frame(0.0);
    click(&mut rt, "perm-accept-edits");
    assert_eq!(
        (rt.state.asks(None), rt.state.permission),
        (Permission::AcceptEdits, Permission::Supervised),
        "for this chat, not for all"
    );

    // Type & send a live thread
    let (x, y) = rt.find("input").expect("composer input");
    rt.pointer_down(x, y);
    rt.pointer_up(x, y);
    rt.frame(0.0);
    rt.key(KeyEvent { key: Key::Text("Build Molly in Rune".into()), mods: Mods::default() });
    rt.frame(0.0);
    assert_eq!(rt.state.composer.text, "Build Molly in Rune");

    click(&mut rt, "composer-send");
    assert_eq!(rt.state.threads.len(), 1);
    assert_eq!(rt.state.threads[0].title, "Build Molly in Rune");
    assert!(rt.state.composer.text.is_empty());

    // No harness is installed here, so the chat says so and offers the next step.
    assert!(rt.find("notice-providers-1").is_some(), "missing-provider notice offers Providers");

    // Thread menu -> Pin -> Archive -> Undo toast!
    click(&mut rt, "thread-menu-trigger");
    assert_eq!(rt.state.overlay, Some(Overlay::ThreadMenu));
    click(&mut rt, "chat-menu-pin");
    assert!(rt.state.threads[0].pinned);

    click(&mut rt, "thread-menu-trigger");
    click(&mut rt, "chat-menu-archive");
    assert!(rt.state.threads[0].archived);
    assert!(rt.state.toast.is_some());

    rt.frame(0.0);
    rt.settle_all();
    rt.frame(0.0);
    click(&mut rt, "toast-undo");
    assert!(!rt.state.threads[0].archived);
}

#[test]
fn workspace_tools_dock_switches_all_four_tabs() {
    let mut rt = runtime();
    assert!(!rt.state.rail.is_open());
    // Closing the sidebar keeps the wordmark on screen.
    click(&mut rt, "sidebar-toggle");
    assert!(!rt.state.sidebar.is_open());
    for _ in 0..40 {
        rt.frame(1.0 / 60.0);
    }
    assert!(rt.find("sidebar-wordmark").is_some());

    click(&mut rt, "rail-toggle");
    assert!(rt.state.rail.is_open());
    for _ in 0..40 {
        rt.frame(1.0 / 60.0);
    }
    assert_eq!(rt.state.rail_tab, RailTab::Changes);
    click(&mut rt, "rail-tab-browser");
    assert_eq!(rt.state.rail_tab, RailTab::Browser);
    click(&mut rt, "rail-tab-files");
    assert_eq!(rt.state.rail_tab, RailTab::Files);
    click(&mut rt, "rail-tab-terminal");
    assert_eq!(rt.state.rail_tab, RailTab::Terminal);
}

/// With the sidebar closed, the wordmark and toggle stay on the traffic lights' line, over the
/// chat card's header; each card opens with its own 48pt header, its 28pt controls centred in
/// it, and the rail's tabs and close button fit side by side even on the narrowest rail.
#[test]
fn each_pane_owns_its_header() {
    let mut rt = runtime();
    rt.update(|s, _| {
        s.threads.push(crate::thread::Thread::new(91, "Tidy the shell".into(), None));
        s.active_thread = Some(91);
        s.rail.set_width(360.0);
    });
    click(&mut rt, "sidebar-toggle");
    click(&mut rt, "rail-toggle");
    for _ in 0..60 {
        rt.frame(1.0 / 60.0);
    }
    let rect = |rt: &Runtime<Molly>, key: &str| {
        rt.elements()
            .iter()
            .find(|e| e.key.as_deref() == Some(key))
            .map(|e| e.rect)
            .unwrap_or_else(|| panic!("{key} shows"))
    };
    let mid = |r: [f32; 4]| r[1] + r[3] / 2.0;
    let sheet = rect(&rt, "main-sheet");
    let card = rect(&rt, "rail-sheet");
    for key in ["sidebar-wordmark", "sidebar-toggle"] {
        assert!((mid(rect(&rt, key)) - (sheet[1] + 24.0)).abs() < 0.5, "{key} sits on the lights' line");
    }
    assert!((sheet[1] - card[1]).abs() < 0.5, "both cards start on the same line");
    assert!(rt.find("rail-toggle").is_none(), "only the rail header offers to close it");
    let title = rect(&rt, "thread-menu-trigger");
    assert!((mid(title) - (sheet[1] + 24.0)).abs() < 0.5);
    assert!(title[3] >= 28.0 - 0.5);
    let close = rect(&rt, "rail-close");
    let last = rect(&rt, "rail-tab-terminal");
    for r in [close, last] {
        assert!((mid(r) - (card[1] + 24.0)).abs() < 1.0, "centred in the rail header: {r:?}");
    }
    assert!(last[0] + last[2] <= close[0], "the tabs end before the close button: {last:?} {close:?}");
    assert!(close[0] + close[2] <= card[0] + card[2], "the close button stays in the card");

    click(&mut rt, "rail-close");
    assert!(!rt.state.rail.is_open());
}

#[cfg(target_os = "linux")]
#[test]
fn linux_chrome_does_not_reserve_traffic_light_space() {
    let mut rt = Runtime::new(hermetic(), view, (560.0, 480.0), Env::new(false, 1.0));
    rt.update(|s, _| {
        s.threads.push(crate::thread::Thread::new(93, "Linux chat".into(), None));
        s.active_thread = Some(93);
    });
    rt.frame(0.0);
    let rect =
        |rt: &Runtime<Molly>, key: &str| rt.elements().iter().find(|e| e.key.as_deref() == Some(key)).unwrap().rect;
    let wordmark = rect(&rt, "sidebar-wordmark");
    assert_eq!(wordmark[0], 2.0 * crate::theme::GUTTER);
    // A window this narrow starts with the sidebar away, so the title is beside the toggle.
    let [toggle_x, _, toggle_w, _] = rect(&rt, "sidebar-toggle");
    let title_x = rect(&rt, "thread-menu-trigger")[0];
    assert!((toggle_x + toggle_w..=toggle_x + toggle_w + 16.0).contains(&title_x));
    click(&mut rt, "sidebar-toggle");
    for _ in 0..90 {
        rt.frame(1.0 / 60.0);
    }
    assert_eq!(rect(&rt, "sidebar-wordmark"), wordmark);
}

/// Opening and closing the sidebar never moves the lights' line chrome, and the chat title
/// glides to its new place over several frames instead of jumping.
#[test]
fn sidebar_toggle_leaves_the_chrome_still_and_glides_the_title() {
    let mut rt = runtime();
    rt.update(|s, _| {
        s.threads.push(crate::thread::Thread::new(93, "Glide".into(), None));
        s.active_thread = Some(93);
    });
    let rect = |rt: &Runtime<Molly>, key: &str| {
        rt.elements()
            .iter()
            .find(|e| e.key.as_deref() == Some(key))
            .map(|e| e.rect)
            .unwrap_or_else(|| panic!("{key} shows"))
    };
    let settle = |rt: &mut Runtime<Molly>| {
        for _ in 0..90 {
            rt.frame(1.0 / 60.0);
        }
    };
    settle(&mut rt);
    let (word, toggle, open_title) =
        (rect(&rt, "sidebar-wordmark"), rect(&rt, "sidebar-toggle"), rect(&rt, "thread-menu-trigger"));
    click(&mut rt, "sidebar-toggle");
    let mut seen = Vec::new();
    for _ in 0..90 {
        rt.frame(1.0 / 60.0);
        assert_eq!(rect(&rt, "sidebar-wordmark"), word, "the wordmark never moves");
        assert_eq!(rect(&rt, "sidebar-toggle"), toggle, "the toggle stays under the pointer");
        seen.push(rect(&rt, "thread-menu-trigger")[0]);
    }
    let closed_title = *seen.last().unwrap();
    assert!(closed_title < open_title[0] - 40.0, "the title follows the sheet left, clear of the chrome");
    let between = seen.iter().filter(|x| **x < open_title[0] - 1.0 && **x > closed_title + 1.0).count();
    assert!(between >= 3, "the title glides across frames, not a jump: {seen:?}");
    assert!(seen.windows(2).all(|w| w[1] <= w[0] + 0.5), "and never backs up: {seen:?}");
}

/// No tray bar: the cards start 8pt from the window's top, and the sidebar's header line
/// (lights, wordmark, toggle) is centred on the cards' header line.
#[test]
fn panes_start_at_the_top_gutter_with_no_tray_bar() {
    let mut rt = runtime();
    click(&mut rt, "rail-toggle");
    for _ in 0..60 {
        rt.frame(1.0 / 60.0);
    }
    let rect = |rt: &Runtime<Molly>, key: &str| {
        rt.elements()
            .iter()
            .find(|e| e.key.as_deref() == Some(key))
            .map(|e| e.rect)
            .unwrap_or_else(|| panic!("{key} shows"))
    };
    let mid = |r: [f32; 4]| r[1] + r[3] / 2.0;
    for key in ["main-sheet", "rail-sheet"] {
        assert!((rect(&rt, key)[1] - crate::theme::GUTTER).abs() < 0.5, "{key} starts 8pt from the top");
    }
    for key in ["shell-topbar", "topbar-wordmark", "toolbar-leading"] {
        assert!(rt.find(key).is_none(), "{key} is gone");
    }
    for key in ["sidebar-wordmark", "sidebar-toggle"] {
        assert!((mid(rect(&rt, key)) - 32.0).abs() < 0.5, "{key} sits on the header line");
    }
}

#[test]
fn prompt_keeps_wrapped_text_and_attachments_inside_its_surface() {
    for width in [550.0, 1180.0] {
        let mut s = hermetic();
        crate::scene_timeline(&mut s);
        let mut rt = Runtime::new(s, view, (width, 1200.0), Env::new(false, 1.0));
        rt.frame(0.0);
        let prompt = texts_in(&rt, "msg-0-prompt");
        assert!(prompt.iter().any(|v| v.contains("Add a retry with backoff")), "{width}: {prompt:?}");
        let file = rt
            .elements()
            .into_iter()
            .find(|e| e.key.as_deref() == Some("msg-0-file-0"))
            .and_then(|e| e.label)
            .unwrap_or_default();
        assert!(file.contains("trace.png"), "{width}: a picture's tile is named for who can't see it: {file:?}");
        let [left, _, pane, _] = rect_of(&rt, "main-sheet");
        for part in ["msg-0-prompt", "msg-0-files"] {
            let [x, _, w, _] = rect_of(&rt, part);
            assert!(x >= left && x + w <= left + pane, "{part}");
        }
    }
}

/// A finished run says what it did in one line; a click opens it to its steps, and another folds
/// it again.
#[test]
fn a_tool_run_folds_to_one_line_that_opens() {
    use crate::thread::{Item, Thread, ToolState};
    let mut rt = runtime();
    rt.update(|s, _| {
        let mut t = Thread::new(92, "Read the helper".into(), None);
        t.push(Item::User {
            text: "Read the helper".into(),
            attachments: Vec::new(),
            context: Vec::new(),
            checkpoint: None,
        });
        for (id, name) in [("a", "Read"), ("b", "Edit"), ("c", "Read")] {
            t.push(Item::Tool {
                id: id.into(),
                name: name.into(),
                summary: "src/net/fetch.rs".into(),
                state: ToolState::Done,
                output: "ok".into(),
                diffs: Vec::new(),
                steps: Vec::new(),
            });
        }
        s.threads.push(t);
        s.active_thread = Some(92);
    });
    rt.frame(0.0);
    let calls = ["tool-1-a", "tool-2-b", "tool-3-c"];
    assert!(rt.find("run-1").is_some(), "the run shows as one line");
    assert!(rt.find("run-2").is_none() && rt.find("run-3").is_none(), "one line for the whole run");
    assert!(calls.iter().all(|k| rt.find(k).is_none()), "the calls stay folded");
    let line = rt.elements().iter().find(|e| e.key.as_deref() == Some("run-1")).map(|e| e.rect).unwrap();
    let texts: Vec<String> = rt
        .elements()
        .iter()
        .filter(|e| e.rect[1] >= line[1] - 0.5 && e.rect[1] + e.rect[3] <= line[1] + line[3] + 0.5)
        .filter_map(|e| e.text.clone())
        .collect();
    assert!(texts.iter().any(|t| t == "Edited fetch.rs"), "the folded line says what was done: {texts:?}");
    assert_eq!(a11y_node(&rt, "run-1")["name"], "Edited fetch.rs");

    click(&mut rt, "run-1");
    assert!(calls.iter().all(|k| rt.find(k).is_some()), "a click opens the run to each call");
    click(&mut rt, "run-1");
    assert!(calls.iter().all(|k| rt.find(k).is_none()), "another folds it again");
}

// One engine at a time, so the live browser tests don't wait on each other's.
pub(crate) static BROWSER_ENGINE: std::sync::Mutex<()> = std::sync::Mutex::new(());

/// A page served from this computer, so the live browser tests need the engine and no network. It
/// allows no script and no style but its own, as strict sites do. Answers its address.
pub(crate) fn live_page() -> String {
    use std::io::{BufRead, BufReader, Write};
    const PAGE: &str = "<!doctype html><title>Example Domain</title><meta name=viewport content='width=device-width'>\
<style nonce=page>body{margin:0 auto;padding:40px;max-width:560px;font:16px/1.5 sans-serif}button{padding:8px 16px}#gap{height:1600px}</style>\
<h1>Example Domain</h1><p id=about>This domain is for use in examples.</p><p><button id=buy>Buy now</button></p>\
<p><a href='/more'>Learn more</a></p><div id=gap></div><p id=foot>The end of the page</p>";
    let server = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let address = format!("localhost:{}", server.local_addr().unwrap().port());
    std::thread::spawn(move || {
        for mut stream in server.incoming().flatten() {
            std::thread::spawn(move || {
                let mut ask = BufReader::new(stream.try_clone().unwrap());
                let mut line = String::new();
                while ask.read_line(&mut line).is_ok_and(|n| n > 2) {
                    line.clear();
                }
                let _ = write!(
                    stream,
                    "HTTP/1.1 200 OK\r\nContent-Type: text/html\r\n\
                    Content-Security-Policy: default-src 'none'; style-src 'nonce-page'; require-trusted-types-for 'script'\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{PAGE}",
                    PAGE.len()
                );
            });
        }
    });
    address
}

/// Folders for one test's browser, which its engine makes. The name is short: Chromium keeps a
/// socket deep inside, and a socket's path has a most.
pub(crate) fn browser_home() -> ::browser::Home {
    static LAST: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);
    let place = std::env::temp_dir().join(format!(
        "mb-{}-{}",
        std::process::id(),
        LAST.fetch_add(1, std::sync::atomic::Ordering::Relaxed)
    ));
    ::browser::Home { state: place.clone(), data: place }
}

fn real_browser(width: f32, mode: ColorMode) -> (Runtime<Molly>, std::path::PathBuf, String) {
    let mut state = hermetic();
    state.settings.color_mode = mode;
    let mut rt = Runtime::new(state, view, (width, 780.0), Env::new(false, 1.0));
    rt.frame(0.0);
    click(&mut rt, "rail-toggle");
    for _ in 0..40 {
        rt.frame(1.0 / 60.0);
    }
    click(&mut rt, "rail-tab-browser");
    let home = browser_home();
    let place = home.state.clone();
    rt.state.browser.setup_in(home, std::sync::Arc::new(|| {}));
    let site = live_page();
    rt.state.browser.go(&site);
    wait_for_page(&mut rt, "the page", |s| {
        s.browser.active_tab().is_some_and(|t| t.title == "Example Domain" && !t.loading && t.broke.is_none())
    });
    (rt, place, site)
}

fn wait_for_page(rt: &mut Runtime<Molly>, what: &str, done: impl Fn(&Molly) -> bool) {
    use std::time::{Duration, Instant};
    let deadline = Instant::now() + Duration::from_secs(45);
    while !done(&rt.state) {
        rt.update(|s, tx| {
            let (_, toast, notes) = s.browser.poll(true, tx);
            let toast = toast.or_else(|| notes.toast.clone());
            s.land_notes(notes, tx);
            assert!(toast.is_none(), "{what}: {toast:?}");
        });
        rt.frame(0.016);
        assert!(Instant::now() < deadline, "timed out waiting for {what}: {:?}", rt.state.browser.status);
        std::thread::sleep(Duration::from_millis(10));
    }
}

#[test]
#[ignore = "requires the installed Chromium engine"]
fn real_page_markup_captures_the_selected_region() {
    let _engine = BROWSER_ENGINE.lock().unwrap_or_else(|e| e.into_inner());
    let (mut rt, profile, _) = real_browser(1240.0, ColorMode::Light);
    let (call, answer) = crate::browser_agent::Call::new(1, "browser_snapshot", serde_json::json!({}));
    rt.state.browser_agent.allowed.insert(1, true);
    rt.state.browser_agent.take_call(call, &mut rt.state.threads);
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
    let snapshot = loop {
        rt.state.browser.step(true);
        rt.state.poll_browser_agent();
        if let Ok(result) = answer.try_recv() {
            break result.unwrap();
        }
        assert!(std::time::Instant::now() < deadline, "no page snapshot");
        std::thread::sleep(std::time::Duration::from_millis(10));
    };
    assert_eq!(snapshot["text"].as_str().and_then(|text| text.lines().nth(1)), Some("Example Domain"));
    rt.state.take_back_browser();
    for (mode, name) in [(ColorMode::Light, "markup-light"), (ColorMode::Dark, "markup-dark")] {
        rt.update(|s, _| s.settings.color_mode = mode);
        rt.frame(0.016);
        rt.try_click("browser-comment").unwrap();
        assert!(rt.state.browser.commenting(), "the button begins commenting");
        wait_for_page(&mut rt, "comment mode", |s| s.browser.notes.ready());
        let (x, y) = rt.find("browser-surface").unwrap();
        rt.pointer_move(x - 60.0, y - 30.0);
        rt.frame(0.016);
        rt.pointer_down(x - 60.0, y - 30.0);
        rt.pointer_move(x + 60.0, y + 30.0);
        rt.pointer_up(x + 60.0, y + 30.0);
        rt.frame(0.016);
        wait_for_page(&mut rt, "the region", |s| s.browser.notes_here().is_some_and(|set| set.open.is_some()));
        snap_page(&mut rt, name);
        rt.update(|s, tx| s.save_page_note(tx));
        wait_for_page(&mut rt, "the screenshot", |s| {
            s.browser.notes_here().is_some_and(|set| set.notes.iter().any(|n| n.picture.is_some()))
        });
        rt.update(|s, tx| s.add_page_notes(tx));
        assert!(!rt.state.browser.commenting(), "nothing is left to add");
        assert_eq!(rt.state.composer_context.last().unwrap().title, "Marked region");
        let file = rt.state.composer_files.last().unwrap();
        assert!(std::fs::metadata(&file.path).unwrap().len() > 0);
        std::fs::remove_file(&file.path).unwrap();
        // The page is let go before the next round starts, as it is between two frames of the app.
        wait_for_page(&mut rt, "the page to be let go", |s| !s.browser.notes.ready());
    }
    rt.state.browser.shutdown();
    let _ = std::fs::remove_dir_all(profile);
}

#[test]
#[ignore = "requires the installed Chromium engine"]
fn a_real_page_element_reaches_the_chat_with_its_comment() {
    let _engine = BROWSER_ENGINE.lock().unwrap_or_else(|e| e.into_inner());
    for width in [840.0, 1100.0, 1440.0] {
        for (mode, name) in [(ColorMode::Light, "light"), (ColorMode::Dark, "dark")] {
            check_page_comment(width, mode, name);
        }
    }
}

fn check_page_comment(width: f32, mode: ColorMode, name: &str) {
    let (mut rt, profile, site) = real_browser(width, mode);
    rt.try_click("browser-comment").unwrap();
    // Leaving and starting again before the page answers must not strand the second start.
    rt.update(|s, _| {
        s.browser.toggle_notes().unwrap();
        assert!(!s.browser.commenting());
        s.browser.toggle_notes().unwrap();
        assert!(s.browser.commenting() && !s.browser.notes.ready());
    });
    wait_for_page(&mut rt, "comment mode", |s| s.browser.notes.ready());
    let (_, tools_y) = rt.find("browser-notes-tools").expect("the toolbar shows while commenting");
    let (_, page_y) = rt.find("browser-surface").expect("the page is on screen");
    assert!(tools_y > page_y + 200.0, "the toolbar sits along the bottom, out of the way: {tools_y} vs {page_y}");
    snap(&mut rt, &format!("comment-tools-{width}-{name}"));
    // Any element will do: the middle of the page.
    let (x, y) = rt.find("browser-surface").expect("the page is on screen");
    rt.pointer_move(x, y);
    rt.frame(0.016);
    rt.pointer_down(x, y);
    rt.pointer_up(x, y);
    rt.frame(0.016);
    wait_for_page(&mut rt, "the element", |s| {
        s.browser.notes_here().is_some_and(|set| set.open.as_ref().is_some_and(|o| o.at.is_some()))
    });
    eprintln!("commented on {:?}", rt.state.browser.notes_here().unwrap().opened().unwrap().mark);
    assert!(rt.find("browser-note-card").is_some(), "the card shows");

    rt.update(|s, _| *s.browser.note_edit() = rune::TextEdit::new("make this friendlier"));
    rt.frame(0.016);
    snap(&mut rt, &format!("comment-card-{width}-{name}"));
    click(&mut rt, "browser-note-add");
    assert_eq!(rt.state.composer_context[0].note, "make this friendlier");
    let chip = &rt.state.composer_context[0];
    assert_eq!(chip.source, site);
    assert!(
        chip.body.starts_with(&format!("Browser page: Example Domain (http://{site}/)\nElement: ")),
        "{}",
        chip.body
    );
    rt.frame(0.016);
    assert!(rt.find("composer-context-0").is_some(), "the element shows as a chip");
    assert!(!rt.state.browser.commenting());
    rt.state.browser.shutdown();
    let _ = std::fs::remove_dir_all(profile);
}

/// What the page shows, with Molly's pins on it, for a look at a live test (`MOLLY_SNAP_DIR`).
fn snap_page(rt: &mut Runtime<Molly>, name: &str) {
    let Ok(dir) = std::env::var("MOLLY_SNAP_DIR") else { return };
    let tab = rt.state.browser.active.unwrap();
    let req = rt.state.browser.pages.picture(tab, None, 1.0).unwrap();
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
    let shot = loop {
        rt.state.browser.step(true);
        if let Some(reply) = rt.state.browser.pages.take_answer(req) {
            break reply.unwrap();
        }
        assert!(std::time::Instant::now() < deadline, "no painted frame");
        std::thread::sleep(std::time::Duration::from_millis(10));
    };
    let png = shot.picture().unwrap();
    std::fs::write(std::path::Path::new(&dir).join(format!("{name}-page.png")), png).unwrap();
    snap(rt, name);
}

/// Every kind of comment on a real page, kept through a reload and sent to the chat together.
#[test]
#[ignore = "requires the installed Chromium engine"]
fn a_real_page_keeps_its_comments_through_a_reload() {
    use crate::browser_notes::Kind;
    let _engine = BROWSER_ENGINE.lock().unwrap_or_else(|e| e.into_inner());
    let (mut rt, profile, _) = real_browser(1240.0, ColorMode::Light);
    let tab = rt.state.browser.active.unwrap();
    let [left, top, ..] = rect_of(&rt, "browser-surface");
    // A press on the page, or a drag along these points of it.
    let drag = |rt: &mut Runtime<Molly>, points: &[(f32, f32)]| {
        let at = |(x, y): (f32, f32)| (left + x, top + y);
        let (x, y) = at(points[0]);
        rt.pointer_move(x, y);
        rt.frame(0.016);
        rt.pointer_down(x, y);
        for p in points {
            let (x, y) = at(*p);
            rt.pointer_move(x, y);
            rt.frame(0.016);
        }
        let (x, y) = at(points[points.len() - 1]);
        rt.pointer_up(x, y);
        rt.frame(0.016);
        wait_for_page(rt, "the mark", |s| {
            s.browser.notes_here().is_some_and(|set| set.open.as_ref().is_some_and(|o| o.at.is_some()))
        });
    };
    let save = |rt: &mut Runtime<Molly>, words: &str| {
        rt.update(|s, _| *s.browser.note_edit() = rune::TextEdit::new(words));
        rt.frame(0.016);
        snap_page(rt, &format!("notes-{}", words.split(' ').next().unwrap()));
        click(rt, "browser-note-save");
    };
    // The page hears about a new tool a moment after its button, long before a hand gets there.
    let settle = |rt: &mut Runtime<Molly>| {
        for _ in 0..30 {
            rt.update(|s, tx| {
                let (_, _, notes) = s.browser.poll(true, tx);
                s.land_notes(notes, tx);
            });
            rt.frame(0.016);
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
    };
    click(&mut rt, "browser-comment");
    wait_for_page(&mut rt, "comment mode", |s| s.browser.notes.ready());
    drag(&mut rt, &[(82.0, 188.0)]);
    save(&mut rt, "Bigger, and say what it buys");
    drag(&mut rt, &[(36.0, 60.0), (120.0, 90.0), (340.0, 112.0)]);
    save(&mut rt, "Title is too loud");
    click(&mut rt, "browser-notes-draw");
    settle(&mut rt);
    drag(&mut rt, &[(60.0, 160.0), (120.0, 150.0), (200.0, 160.0), (300.0, 148.0)]);
    save(&mut rt, "Cut this sentence");
    click(&mut rt, "browser-notes-page");
    save(&mut rt, "Overall it feels empty");
    let pictured = |s: &Molly| s.browser.notes_here().unwrap().notes.iter().filter(|n| n.picture.is_some()).count();
    wait_for_page(&mut rt, "the pictures", |s| pictured(s) == 3);
    let kinds: Vec<Kind> = rt.state.browser.notes_here().unwrap().notes.iter().map(|n| n.mark.kind).collect();
    assert_eq!(kinds, [Kind::Element, Kind::Region, Kind::Drawing, Kind::Page]);
    assert_eq!(rt.state.browser.notes_here().unwrap().notes[0].mark.label(), "button \"Buy now\"");
    snap_page(&mut rt, "notes-all");

    rt.state.browser.pages.reload(tab, false);
    wait_for_page(&mut rt, "the reload", |s| s.browser.active_tab().unwrap().loading || !s.browser.notes.ready());
    wait_for_page(&mut rt, "the page again", |s| !s.browser.active_tab().unwrap().loading && s.browser.notes.ready());
    settle(&mut rt);
    snap_page(&mut rt, "notes-reloaded");
    let set = rt.state.browser.notes_here().unwrap();
    assert!(
        set.notes.iter().all(|n| n.place == crate::browser_notes::Place::Here),
        "{:?}",
        set.notes.iter().map(|n| n.place).collect::<Vec<_>>()
    );

    click(&mut rt, "browser-notes-pill");
    snap_page(&mut rt, "notes-list");
    click(&mut rt, "browser-notes-add");
    let told = &rt.state.composer_context;
    assert_eq!(
        told.iter().map(|c| c.note.as_str()).collect::<Vec<_>>(),
        ["Bigger, and say what it buys", "Title is too loud", "Cut this sentence", "Overall it feels empty"]
    );
    assert!(told[0].body.contains("button#buy") && told[1].body.contains("Example Domain"), "{told:?}");
    assert_eq!(rt.state.composer_files.len(), 3);
    for file in &rt.state.composer_files {
        std::fs::remove_file(&file.path).unwrap();
    }
    rt.state.browser.shutdown();
    let _ = std::fs::remove_dir_all(profile);
}

#[test]
fn a_new_terminal_tab_scrolls_into_view_when_the_strip_is_full() {
    let mut rt = runtime();
    click(&mut rt, "rail-toggle");
    for _ in 0..40 {
        rt.frame(1.0 / 60.0);
    }
    click(&mut rt, "rail-tab-terminal");
    let settle = |rt: &mut Runtime<Molly>| {
        rt.update(|s, tx| s.reveal_active_tab(tx));
        for _ in 0..40 {
            rt.frame(1.0 / 60.0);
        }
    };
    rt.update(|s, _| {
        for _ in 0..crate::terminal::MAX_FOLDER_SHELLS {
            s.new_terminal();
        }
    });
    settle(&mut rt);
    let ids: Vec<u64> = rt.state.folder_shells().iter().map(|sh| sh.id).collect();
    assert!(!rt.state.run_in_new_terminal("echo unexpected\r"), "a full strip must reject the command");
    assert_eq!(rt.state.visible_shell().unwrap().id, *ids.last().unwrap());
    let [left, _, width, _] = rect_of(&rt, "terminal-tabs-scroll");
    let right = left + width;
    let seen = |rt: &Runtime<Molly>, id: u64| {
        let (x, _) = rt.find(&format!("terminal-tab-{id}")).unwrap();
        x > left && x < right
    };
    assert!(seen(&rt, *ids.last().unwrap()), "the newest tab is in view");
    assert!(!seen(&rt, ids[0]), "eight tabs outgrow the rail's strip");

    // Cycling forward wraps to the first tab, which comes back into view.
    rt.update(|s, _| s.cycle_terminal(true));
    settle(&mut rt);
    assert!(seen(&rt, ids[0]), "the tab shown by a shortcut is in view");
}

#[test]
fn a_notice_on_a_new_chat_moves_the_words_above_the_box_and_not_the_box() {
    let mut rt = runtime();
    let mut chat = crate::thread::Thread::new(900, "Tidy".into(), None);
    chat.notice("History", false);
    rt.update(|s, _| s.threads.push(chat));
    let settle = |rt: &mut Runtime<Molly>| {
        for _ in 0..60 {
            rt.frame(1.0 / 60.0);
        }
    };
    settle(&mut rt);
    let (box_, words) = (rect_of(&rt, "composer-surface"), rect_of(&rt, "launch-heading"));
    for notice in ["Archived “Tidy”".into(), "The project could not be opened. ".repeat(8)] {
        rt.update(|s, _| s.notify(notice));
        settle(&mut rt);
        let line = rect_of(&rt, "chat-news");
        assert_eq!(rect_of(&rt, "composer-surface"), box_);
        let [_, y, _, h] = rect_of(&rt, "launch-heading");
        assert!(y + h <= line[1] && y < words[1], "the words clear the notice: {y} + {h}, {line:?}");
    }
    rt.update(|s, _| s.toast = None);
    settle(&mut rt);
    assert_eq!((rect_of(&rt, "composer-surface"), rect_of(&rt, "launch-heading")), (box_, words));
}

#[test]
fn a_notice_is_on_the_chat_box_else_at_the_foot_of_the_page_and_leaves_at_the_right_time() {
    use crate::state::Toast;
    let plain = |m: &str| Toast { message: m.into(), undo: false, open_chat: None, offer: None };
    let mut rt = runtime();
    click(&mut rt, "rail-toggle");
    for _ in 0..40 {
        rt.frame(1.0 / 60.0);
    }

    // A page without a chat box: centred near the page's foot.
    rt.update(|s, _| {
        s.route = crate::state::Route::PullRequests;
        s.toast = Some(plain("Pushed to origin/main"));
    });
    rt.settle_all();
    rt.frame(0.0);
    let (tx_, ty) = rt.find("molly-toast").expect("the toast shows");
    let (sx, sy) = rt.find("main-sheet").unwrap();
    assert!((tx_ - sx).abs() < 1.0, "centred on the page: {tx_} vs {sx}");
    assert!(ty > sy + 200.0, "near the page's foot: {ty}");

    // In a chat it's on the box, over the words you write.
    rt.update(|s, _| {
        s.threads.push(crate::thread::Thread::new(76, "Tidy".into(), None));
        s.active_thread = Some(76);
        s.route = crate::state::Route::Chat;
    });
    for _ in 0..40 {
        rt.frame(1.0 / 60.0);
    }
    assert!(rt.find("molly-toast").is_none(), "nothing floats over the chat");
    let ([_, y, _, h], [_, top, _, _]) = (rect_of(&rt, "chat-news"), rect_of(&rt, "composer-surface"));
    snap(&mut rt, "toast-chat");
    assert!(y + h <= top + 1.0 && y + h > top - 12.0, "on the box: {y} + {h}, box {top}");

    // A plain confirmation leaves after its time on screen; resting the pointer on it holds it.
    rt.update(|s, tx| {
        s.sync_toast(0.0, tx);
    });
    rt.update(|s, tx| {
        s.sync_toast(4.0, tx);
    });
    assert!(rt.state.toast.is_some(), "still there at 4 s");
    rt.update(|s, tx| {
        s.toast_hover = true;
        s.sync_toast(9.0, tx);
        s.toast_hover = false;
    });
    assert!(rt.state.toast.is_some(), "held while the pointer rests on it");
    rt.update(|s, tx| {
        s.sync_toast(14.0, tx);
    });
    assert!(rt.state.toast.is_some(), "the clock restarts when the pointer leaves");
    rt.update(|s, tx| {
        s.sync_toast(15.5, tx);
    });
    assert!(rt.state.toast.is_none(), "gone 6 s after the pointer left");

    // Errors and toasts with an action stay until dismissed.
    rt.update(|s, tx| {
        s.toast = Some(plain("Couldn't push: rejected"));
        s.sync_toast(20.0, tx);
        s.sync_toast(60.0, tx);
    });
    assert!(rt.state.toast.is_some(), "an error stays");

    // A limited chat's news asks for nothing, so it leaves like a confirmation. Other chats' stay.
    for (title, what, stays) in [
        ("Fix the error page", crate::limits::WILL_RESUME, false),
        ("hello", "resumed", false),
        ("hello", "needs your approval", true),
    ] {
        rt.update(|s, tx| {
            s.toast = Some(Toast { open_chat: Some(78), ..plain(&format!("“{title}” {what}")) });
            s.sync_toast(61.0, tx);
            s.sync_toast(68.0, tx);
        });
        assert_eq!(rt.state.toast.is_some(), stays, "{what}");
    }

    // A chat's toast goes once that chat is on screen.
    rt.update(|s, tx| {
        s.threads.push(crate::thread::Thread::new(77, "hello".into(), None));
        s.toast = Some(Toast { open_chat: Some(77), ..plain("“hello” is ready") });
        s.active_thread = Some(77);
        s.route = crate::state::Route::Chat;
        s.sync_toast(70.0, tx);
    });
    assert!(rt.state.toast.is_none(), "the chat on screen clears its toast");
}

#[test]
fn choosing_the_terminal_is_to_type_in_it() {
    let mut rt = Runtime::new(hermetic(), view, (1240.0, 780.0), Env::new(false, 1.0));
    rt.frame(0.0);
    click(&mut rt, "rail-toggle");
    rt.settle_all();
    rt.update(|s, _| s.new_terminal());
    rt.settle_all();
    click(&mut rt, "rail-tab-terminal");
    for _ in 0..12 {
        rt.frame(0.05);
    }
    assert!(rt.state.term_focused);
}

#[test]
fn an_exited_terminal_keeps_restart_inside_the_rail() {
    let mut rt = Runtime::new(hermetic(), view, (560.0, 480.0), Env::new(false, 1.0));
    rt.frame(0.0);
    click(&mut rt, "rail-toggle");
    rt.settle_all();
    click(&mut rt, "rail-tab-terminal");
    rt.update(|s, _| {
        s.new_terminal();
        s.shells.last_mut().unwrap().exited = true;
    });
    rt.frame(0.016);
    let rail = rect_of(&rt, "rail-terminal-surface");
    let restart = rect_of(&rt, "terminal-restart");
    assert!(restart[1] + restart[3] <= rail[1] + rail[3], "{restart:?} outside {rail:?}");
    rt.try_click("terminal-restart").unwrap();
    assert!(!rt.state.visible_shell().unwrap().exited);
}

#[test]
fn one_terminal_hides_the_strip_until_a_second_opens() {
    let mut rt = runtime();
    click(&mut rt, "rail-toggle");
    for _ in 0..40 {
        rt.frame(1.0 / 60.0);
    }
    click(&mut rt, "rail-tab-terminal");
    rt.update(|s, _| s.new_terminal());
    rt.frame(1.0 / 60.0);
    rt.settle_all();
    rt.frame(0.016);
    assert!(rt.find("terminal-tabs").is_none(), "one terminal shows no strip");
    let add = rect_of(&rt, "terminal-tab-add");
    assert!(add[1] + add[3] <= rect_of(&rt, "terminal-screen")[1], "the plus never covers output");

    let (x, y) = rt.find("terminal-screen").expect("the shell shows");
    rt.pointer_move(x, y);
    rt.frame(1.0 / 60.0);
    snap(&mut rt, "terminal-hover");
    rt.try_click("terminal-tab-add").unwrap();
    for _ in 0..40 {
        rt.frame(1.0 / 60.0);
    }
    assert_eq!(rt.state.folder_shells().len(), 2);
    assert_eq!(rect_of(&rt, "terminal-tab-add"), add);
    assert!(rt.find("terminal-tabs").is_some(), "two terminals show the strip");

    let first = rt.state.folder_shells()[0].id;
    rt.update(|s, _| s.close_terminal(first));
    for _ in 0..40 {
        rt.frame(1.0 / 60.0);
    }
    assert!(rt.find("terminal-tabs").is_none(), "back to one, the strip hides again");
}

#[test]
fn command_over_a_terminal_link_underlines_it_and_shows_a_hand() {
    let mut rt = runtime();
    click(&mut rt, "rail-toggle");
    for _ in 0..40 {
        rt.frame(1.0 / 60.0);
    }
    click(&mut rt, "rail-tab-terminal");
    rt.update(|s, _| s.new_terminal());
    rt.frame(0.0);
    let fit = rt.state.term_fit.get().expect("the terminal is laid out");
    let (cx, cy) = rt.find("terminal-canvas").expect("the terminal shows");
    let (gw, gh) = (f32::from(fit.cols) * fit.cell_w, f32::from(fit.rows) * fit.cell_h);
    // The fixture's dev server prints its address on the seventh row, from column 14.
    let (x, y) = (cx - gw / 2.0 + 20.5 * fit.cell_w, cy - gh / 2.0 + 6.5 * fit.cell_h);
    rt.pointer_move(x, y);
    rt.frame(0.0);
    assert_eq!(rt.cursor(), rune::Cursor::Text);
    assert!(rt.state.term_link.is_none(), "without ⌘ a link is plain text");

    let hold = |rt: &mut Runtime<Molly>, cmd: bool| {
        rt.update(move |s, tx| {
            let at = s.term_hover_at;
            s.terminal_hover(at, cmd, tx);
        });
        rt.frame(0.0);
    };
    hold(&mut rt, true);
    let link = rt.state.term_link.clone().expect("⌘ lights the link under the pointer");
    assert_eq!(link.url, "http://localhost:5173/");
    assert_eq!(link.spans, vec![(6, 14, 36)]);
    assert!(rt.find("terminal-link-6").is_some(), "the link is underlined");
    assert_eq!(rt.cursor(), rune::Cursor::Pointer);

    hold(&mut rt, false);
    assert_eq!(rt.cursor(), rune::Cursor::Text);
    assert!(rt.state.term_link.is_none() && rt.find("terminal-link-6").is_none(), "letting go of ⌘ clears it");

    rt.update(|s, _| s.open_in_browser("http://localhost:5173/"));
    assert_eq!(rt.state.rail_tab, RailTab::Browser);
}

#[test]
fn open_folder_asks_the_system_picker_and_opens_the_choice() {
    let mut rt = runtime();
    rt.poll = Some(|s: &mut Molly, _, tx| {
        s.ask_for_folder(tx);
        false
    });
    let dir = std::env::temp_dir().join(format!("molly-open-folder-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();

    find_command(&mut rt, "Open folder");
    click(&mut rt, "cmd-add-project");
    assert_eq!(rt.state.overlay, None, "the palette closes for the picker");
    let (kind, _) = rt.file_dialog().expect("the system folder picker shows");
    assert_eq!(kind, rune::FileDialogKind::Folder);
    rt.resolve_file_dialog(Some(dir.clone())).unwrap();
    rt.frame(0.0);
    let project = rt.state.current_project().expect("the folder opens as the active project");
    assert_eq!(project.path, dir.to_string_lossy());
    assert_eq!(project.name, dir.file_name().unwrap().to_string_lossy());

    // Choosing it again selects it; cancelling changes nothing.
    rt.update(|s, _| s.open_project_folder(&dir));
    rt.update(|s, _| s.open_add_project());
    rt.frame(0.0);
    rt.resolve_file_dialog(None).unwrap();
    rt.frame(0.0);
    assert_eq!(rt.state.projects.len(), 1);
    assert!(rt.file_dialog().is_none());
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn a_usage_limit_sits_on_the_chat_box_and_not_in_the_conversation() {
    use crate::panes::{Axis, Node};
    let run = |set: fn(&mut Molly), w: f32| {
        let mut s = hermetic();
        crate::limits::scene(&mut s, false, false);
        // An hour of two digits takes the most room, so it doesn't matter when this runs.
        if let Some(crate::thread::Item::Notice { text, .. }) = s.threads[0].items.last_mut() {
            *text = "Usage limit reached. Resets at 10:00 AM.".into();
        }
        set(&mut s);
        let mut rt = Runtime::new(s, view, (w, 780.0), Env::new(false, 1.0));
        for i in 0..30 {
            rt.frame(f64::from(i) * 0.05);
        }
        rt
    };
    let said = |rt: &Runtime<Molly>| {
        rt.elements().iter().filter(|e| e.text.as_deref().is_some_and(|n| n.contains("Resets "))).count()
    };
    let place = |rt: &Runtime<Molly>, key: &str| {
        rt.elements()
            .iter()
            .find(|e| e.key.as_deref() == Some(key))
            .map(|e| e.rect)
            .map(|[x, y, w, h]| (x, y, x + w, y + h))
            .unwrap_or_else(|| panic!("{key} should be on screen"))
    };

    // One line over the box, wherever the chat's box is.
    let board: fn(&mut Molly) = |s| s.threads[0].board.open = true;
    let pane: fn(&mut Molly) = |s| {
        s.threads.push(crate::thread::Thread::new(2, "Another chat".into(), None));
        s.panes.tree = Some(Node::Split(Axis::Row, vec![Node::Pane(1), Node::Pane(2)], Vec::new()));
        s.active_thread = Some(2);
    };
    for (name, set, field) in [
        ("a chat", (|_| {}) as fn(&mut Molly), "composer-input"),
        ("a board", board, "composer-input"),
        ("a pane", pane, "pane-1-composer-input"),
    ] {
        let rt = run(set, 1240.0);
        assert_eq!(said(&rt), 1, "{name} says it once");
        assert!(place(&rt, "limit-1").3 <= place(&rt, field).1, "{name} says it over the box");
        for key in ["limit-resume-1", "limit-model-1"] {
            let (key, line) = (place(&rt, key), place(&rt, "limit-1"));
            assert!(
                key.0 >= line.0 && key.1 >= line.1 && key.2 <= line.2 && key.3 <= line.3,
                "{name}: {key:?} in {line:?}"
            );
        }
    }

    // With less room it says the same in fewer words, on one line, with every key whole.
    let tall = |rt: &Runtime<Molly>| place(rt, "limit-1").3 - place(rt, "limit-1").1;
    let wide = tall(&run(|_| {}, 1240.0));
    // Whatever the time is: the shortest, one digit more, tomorrow, and the longest day.
    fn at(s: &mut Molly, when: &str) {
        for item in &mut s.threads[0].items {
            if let crate::thread::Item::Notice { text, .. } = item {
                *text = format!("Usage limit reached. Resets {when}.");
            }
        }
    }
    let times: [fn(&mut Molly); 5] = [
        |s| at(s, "at 3:40 PM"),
        |s| at(s, "at 10:00 AM"),
        |s| at(s, "tomorrow at 10:00 AM"),
        |s| at(s, "Wednesday at 10:00 AM"),
        |s| at(s, "on Mar 30 at 10:00 AM"),
    ];
    for (n, time) in times.into_iter().enumerate() {
        for (split, w) in [
            (true, 1240.0),
            (true, 1000.0),
            (false, 970.0),
            (false, 940.0),
            (false, 700.0),
            (false, 680.0),
            (false, 650.0),
            (false, 560.0),
            (false, 490.0),
            (false, 480.0),
            (false, 474.0),
            (false, 360.0),
        ] {
            let mut s = hermetic();
            crate::limits::scene(&mut s, false, false);
            time(&mut s);
            if split {
                s.threads.push(crate::thread::Thread::new(2, "Another chat".into(), None));
                s.panes.tree = Some(Node::Split(Axis::Row, vec![Node::Pane(1), Node::Pane(2)], Vec::new()));
            }
            let mut rt = Runtime::new(s, view, (w, 780.0), Env::new(false, 1.0));
            for i in 0..30 {
                rt.frame(f64::from(i) * 0.05);
            }
            assert_eq!(tall(&rt), wide, "one line at {w}, time {n}");
            for key in ["limit-resume-1", "limit-model-1"] {
                let Some(_) = rt.find(key) else { continue };
                assert!(place(&rt, key).2 <= place(&rt, "limit-1").2, "{key} fits at {w}, time {n}");
            }
            assert!(rt.find("limit-resume-1").is_some(), "the way on stays at {w}, time {n}");
        }
    }

    // Someone who picked another model isn't sent back to pick one: the one key goes on with it.
    let picked: fn(&mut Molly) = |s| s.threads[0].model = Some("another".into());
    for w in [1240.0, 560.0, 360.0] {
        let rt = run(picked, w);
        assert!(rt.find("limit-resume-1").is_none() && rt.find("limit-model-1").is_none(), "{w}");
        assert!(place(&rt, "limit-now-1").2 <= place(&rt, "limit-1").2 && tall(&rt) == wide, "{w}");
        assert!(rt.elements().iter().any(|e| e.text.as_deref() == Some("Resume with this model?")), "{w}");
        let waiting = run(
            |s| {
                s.resume_at_reset(1, 2);
                // Late in the evening the reset is tomorrow, which takes more room.
                if let crate::thread::Item::Notice { text, .. } = &mut s.threads[0].items[2] {
                    *text = "Usage limit reached. Resumes at 10:00 AM.".into();
                }
                s.threads[0].model = Some("another".into());
            },
            w,
        );
        assert!(waiting.find("limit-now-1").is_some() && waiting.find("limit-model-1").is_none(), "{w}");
        assert_eq!(waiting.find("limit-cancel-1").is_some(), w > 400.0);
    }
    // Cancel stays for as long as it fits, whatever the time is.
    for when in ["at 3:40 PM", "at 12:40 AM", "tomorrow at 12:40 AM", "Wednesday at 12:40 AM", "on Mar 30 at 12:40 AM"]
    {
        let mut shown = Vec::new();
        for w in (350..=700).step_by(10) {
            let mut s = hermetic();
            crate::limits::scene(&mut s, true, false);
            s.threads[0].model = Some("another".into());
            for item in &mut s.threads[0].items {
                if let crate::thread::Item::Notice { text, .. } = item {
                    *text = format!("Resumes {when}");
                }
            }
            let mut rt = Runtime::new(s, view, (w as f32, 780.0), Env::new(false, 1.0));
            for i in 0..30 {
                rt.frame(f64::from(i) * 0.05);
            }
            assert!(rt.find("limit-now-1").is_some(), "{when} at {w}");
            if rt.find("limit-cancel-1").is_some() {
                assert_eq!(tall(&rt), wide, "{when} at {w}: one line");
                assert!(place(&rt, "limit-now-1").2 <= place(&rt, "limit-1").2, "{when} at {w}");
                shown.push(w);
            }
        }
        assert!(shown[0] <= 540, "{when}: Cancel only shows from {}", shown[0]);
    }
    let named = run(|s| s.threads[0].model = Some("claude-opus-5-5".into()), 1240.0);
    let name = &named.state.models.iter().find(|m| m.id == "claude-opus-5-5").unwrap().name;
    assert!(named.elements().iter().any(|e| e.text.as_deref() == Some(&format!("Resume with {name}?"))));

    // It goes once the chat goes on, and the conversation doesn't bring it back.
    let on = run(
        |s| {
            s.threads[0].push(crate::thread::Item::User {
                text: "Go on".into(),
                attachments: Vec::new(),
                context: Vec::new(),
                checkpoint: None,
            })
        },
        1240.0,
    );
    assert!(said(&on) == 0 && on.find("limit-1").is_none());
}

#[test]
#[cfg(unix)]
fn resume_at_reset_sends_the_follow_up_once_the_limit_resets() {
    use crate::clock::Local;
    use crate::limits::FOLLOW_UP;
    use crate::thread::{Item, Thread};
    use std::os::unix::fs::PermissionsExt;

    // A Claude Code stand-in that records what Molly writes to it.
    let dir = std::env::temp_dir().join(format!("molly-test-limit-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let bin = dir.join("claude");
    std::fs::write(&bin, "#!/bin/bash\nwhile read -r line; do echo \"$line\" >> \"$(dirname \"$0\")/in.log\"; done\n")
        .unwrap();
    std::fs::set_permissions(&bin, std::fs::Permissions::from_mode(0o755)).unwrap();

    let mut s = hermetic();
    let p = s.providers.iter_mut().find(|p| p.id == "claude").unwrap();
    (p.path, p.installed, p.enabled) = (Some(bin), true, true);
    let now = crate::clock::now();
    let mut t = Thread::new(1, "Port settings".into(), None);
    t.provider = "claude".into();
    t.cwd = Some(dir.to_string_lossy().into_owned());
    t.push(Item::User {
        text: "Split the settings page".into(),
        attachments: Vec::new(),
        context: Vec::new(),
        checkpoint: None,
    });
    t.push(Item::Assistant { text: "General is out. Next is Appearance.".into() });
    crate::limits::on_limit(&mut t, Some((now + 3600) as u64), None, false, now, false, &Local);
    s.threads.push(t);
    s.active_thread = Some(1);
    let mut rt = Runtime::new(s, view, (1240.0, 780.0), Env::new(false, 1.0));
    rt.frame(0.0);

    click(&mut rt, "limit-resume-1");
    let at = rt.state.threads[0].resume_at.expect("the chat waits for the reset");
    assert!(rt.find("limit-cancel-1").is_some(), "Cancel replaces Resume at reset");

    // The clock is passed in: nothing before the reset and its margin, then one follow-up.
    assert!(!rt.state.resume_due(at, &Local));
    assert!(rt.state.resume_due(at + 30, &Local));
    assert!(!rt.state.resume_due(at + 60, &Local), "resumes once");
    rt.invalidate();
    rt.frame(0.0);
    assert!(rt.find("limit-cancel-1").is_none());
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
    while !std::fs::read_to_string(dir.join("in.log")).unwrap_or_default().contains(FOLLOW_UP) {
        assert!(std::time::Instant::now() < deadline, "the agent never got the follow-up");
        std::thread::sleep(std::time::Duration::from_millis(10));
    }
    assert!(matches!(rt.state.threads[0].items.last(), Some(Item::User { text, .. }) if text == FOLLOW_UP));
    rt.state.agents.close(1);
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn changes_summary_toggles_mixed_files_without_losing_a_draft() {
    let mut s = hermetic();
    crate::scene_diff_note(&mut s);
    s.diff_note.as_mut().unwrap().edit = rune::TextEdit::new("Keep this comment");
    s.rail_diffs.set_collapsed(1, true);
    let mut rt = Runtime::new(s, view, (900.0, 650.0), Env::new(false, 1.0));
    rt.frame(0.016);
    for folded in [true, false] {
        click(&mut rt, "changes-summary");
        click(&mut rt, "changes-fold-all");
        assert!((0..2).all(|i| rt.state.rail_diffs.collapsed(i) == folded));
        if folded {
            rt.update(|s, _| {
                let files = s.rail_diffs.files().to_vec();
                s.land_changes(s.rail_req, &s.workspace_root().unwrap(), "feature".into(), files, 2, vec![]);
            });
            rt.frame(0.016);
            assert!(rt.state.rail_diffs.collapsed(0));
        }
        assert!(rt.find("diff-note").is_some());
        assert_eq!(rt.state.diff_note.as_ref().unwrap().edit.text, "Keep this comment");
    }
}

#[test]
fn large_reviews_start_folded_and_keep_per_file_choices_when_refreshed() {
    use rune_kit::diff::FileDiff;
    let mut s = hermetic();
    crate::scene_changes(&mut s);
    s.rail_diffs.set_files(vec![]);
    let root = s.workspace_root().unwrap();
    let files = |count| (0..count).map(|i| FileDiff::from_texts(format!("{i}.rs"), "old", "new")).collect();
    s.land_changes(s.rail_req, &root, "main".into(), files(400), 400, vec![]);
    assert!((0..400).all(|i| s.rail_diffs.collapsed(i)));
    s.rail_diffs.set_collapsed(2, false);
    s.land_changes(s.rail_req, &root, "main".into(), files(399), 399, vec![]);
    assert!(!s.rail_diffs.collapsed(2));
    assert!(s.rail_diffs.collapsed(398));
}

/// A checkpoint or Git action appearing must not move the code under the pointer.
#[test]
fn the_turn_switch_makes_room_for_the_git_button() {
    let mut s = hermetic();
    crate::scene_changes(&mut s);
    crate::checkpoints::scene(&mut s);
    crate::git_actions::scene_status(&mut s);
    let mut rt = Runtime::new(s, view, (1600.0, 780.0), Env::new(false, 1.0));
    rt.on_key = Some(crate::shell::on_key);
    rt.frame(0.0);
    let rect =
        |rt: &Runtime<Molly>, key: &str| rt.elements().iter().find(|e| e.key.as_deref() == Some(key)).map(|e| e.rect);
    let head = rect(&rt, "changes-head").expect("the head shows");
    let seg = rect(&rt, "changes-scope").expect("the switch shows");
    let first = rect_of(&rt, "changes-diff")[1];
    assert_eq!(first, head[1] + head[3]);
    assert!(seg[1] >= head[1] && seg[1] + seg[3] <= first);
    click(&mut rt, "changes-scope");
    let choice = a11y_node(&rt, "changes-scope-turn");
    assert_eq!(choice["role"], "menu-item-radio");
    assert!(choice["states"].as_array().unwrap().iter().any(|state| state == "checked"));
    assert_eq!(first, rect_of(&rt, "changes-diff")[1]);
    snap_window(&mut rt, "review-scope");
    press(&mut rt, Key::Escape, Mods::default());
    assert_eq!(rt.state.overlay, None);
    // Nothing left to do (no Git button): the switch stays where it was.
    let status = rt.state.git.status.clone();
    if let Some((_, st)) = rt.state.git.status.as_mut() {
        st.dirty = 0;
        st.upstream = None;
    }
    rt.invalidate();
    for _ in 0..60 {
        rt.frame(1.0 / 60.0);
    }
    assert!(rect(&rt, "git-action").is_none());
    assert_eq!(rect(&rt, "changes-scope").map(|r| r[1]), Some(seg[1]), "no jump when the Git button goes");
    rt.state.git.status = status;

    rt.state.rail.set_width(700.0);
    rt.invalidate();
    for _ in 0..60 {
        rt.frame(1.0 / 60.0);
    }
    let head = rect(&rt, "changes-head").expect("the head shows");
    let seg = rect(&rt, "changes-scope").expect("the switch shows");
    let git = rect(&rt, "git-action").expect("the Git button shows");
    assert!(rect(&rt, "changes-scope-row").is_none(), "a wide rail keeps one row: {} {head:?}", rt.state.rail.width());
    assert!(seg[1] >= head[1] && seg[1] + seg[3] <= head[1] + head[3] + 0.5, "in the head: {seg:?} in {head:?}");
    assert!(seg[0] + seg[2] <= git[0], "the switch ends before the Git button: {seg:?} {git:?}");

    for window in [990.0, 840.0, 780.0] {
        rt.state.rail.set_width(360.0);
        rt.set_viewport((window, 640.0), 1.0);
        rt.invalidate();
        rt.settle_all();
        rt.frame(0.016);
        let head = rect_of(&rt, "changes-head");
        let scope = rect_of(&rt, "changes-scope");
        let summary = rect_of(&rt, "changes-summary");
        let git = rect_of(&rt, "git-action");
        let last = rect_of(&rt, "rail-tab-terminal");
        assert!(
            last[0] + last[2] <= rect_of(&rt, "rail-close")[0],
            "{window}: tabs cover the key that hides the panel"
        );
        assert!(
            scope[0] + scope[2] <= summary[0] && summary[0] + summary[2] <= git[0],
            "{window}: {scope:?} {summary:?} {git:?}"
        );
        assert!(git[0] + git[2] <= head[0] + head[2] + 0.5, "{window}: {git:?} {head:?}");
        assert_eq!(rect_of(&rt, "changes-diff")[1], first);
    }
}

#[test]
fn rail_tool_bars_share_one_height_and_edge() {
    let mut s = hermetic();
    crate::scene_files(&mut s, true);
    // Wide enough for the tree beside the file.
    s.rail = s.rail.with_width(760.0);
    let mut rt = Runtime::new(s, view, (1600.0, 780.0), Env::new(false, 1.0));
    for _ in 0..30 {
        rt.frame(1.0 / 60.0);
    }
    let rect =
        |rt: &Runtime<Molly>, key: &str| rt.elements().iter().find(|e| e.key.as_deref() == Some(key)).map(|e| e.rect);
    let viewer = rect(&rt, "files-viewer-head").expect("the open file's head shows");
    let filter = rect(&rt, "files-filter-bar").expect("the filter shows beside it");
    assert_eq!((viewer[1], viewer[3]), (filter[1], crate::rail::BAR_H), "one bar line across the split");
    assert!((filter[3] - crate::rail::BAR_H).abs() < 0.5, "the filter is a rail bar: {filter:?}");
    // The filter's glyph and the tree's glyphs share one edge, on rows tall enough to hit.
    let field = rect(&rt, "files-filter-field").expect("the filter field shows");
    let row = rect(&rt, "tree-node-0").expect("the tree shows");
    assert!((field[0] - row[0]).abs() < 0.5, "filter and rows start together: {field:?} {row:?}");
    assert!((row[3] - 28.0).abs() < 0.5, "28pt tree rows: {row:?}");
}

#[test]
fn sidebar_rows_open_right_click_menus_with_their_actions() {
    use crate::row_actions::RowTarget;
    use crate::state::Project;
    use crate::thread::{Item, Thread};
    let dir = env!("CARGO_MANIFEST_DIR");
    let mut rt = runtime();
    rt.update(|s, _| {
        s.projects.push(Project { id: 1, name: "Molly".into(), path: dir.into() });
        let mut t = Thread::new(1, "Fix the login".into(), Some(1));
        t.cwd = Some(dir.into());
        t.push(Item::User { text: "fix it".into(), attachments: Vec::new(), context: Vec::new(), checkpoint: None });
        t.push(Item::Assistant { text: "Fixed.".into() });
        s.threads.push(t);
    });
    rt.frame(0.0);
    let right_click = |rt: &mut Runtime<Molly>, key: &str| {
        let (x, y) = rt.find(key).unwrap_or_else(|| panic!("{key} should be on screen"));
        rt.secondary_down(x, y);
        rt.secondary_up(x, y);
        rt.frame(0.0);
    };

    // A chat's menu, where it was clicked: a chat in the background can be marked unread.
    right_click(&mut rt, "thread-1");
    assert_eq!(rt.state.overlay, Some(Overlay::RowMenu(RowTarget::Chat(1))));
    let menu = rect_of(&rt, "row-menu-card");
    let delete = rect_of(&rt, "chat-menu-delete");
    assert!(delete[1] + delete[3] <= menu[1] + menu[3] - 3.0, "{delete:?} clipped by {menu:?}");
    snap_window(&mut rt, "chat-dropdown");
    for key in [
        "chat-menu-rename",
        "chat-menu-pin",
        "chat-menu-unread",
        "chat-menu-copy",
        "chat-menu-snooze",
        "chat-menu-archive",
        "chat-menu-delete",
    ] {
        assert!(rt.find(key).is_some(), "{key} is in the chat menu");
    }
    // The project's menu opens its folder. A chat with a folder of its own opens that.
    let folder = ["chat-menu-terminal", "chat-menu-finder", "chat-menu-copy-path"];
    assert!(folder.iter().all(|key| rt.find(key).is_none()), "said once, on the project");
    rt.update(|s, _| s.threads[0].cwd = Some(format!("{dir}/src")));
    rt.frame(0.0);
    for key in folder {
        assert!(rt.find(key).is_some(), "{key} is in the menu of a chat in its own folder");
    }
    rt.update(|s, _| s.threads[0].cwd = Some(dir.into()));
    rt.frame(0.0);
    click(&mut rt, "chat-menu-unread");
    assert!(rt.state.threads[0].unread);
    rt.update(|s, _| {
        s.collapsed_projects.insert(1);
    });
    rt.frame(0.016);
    assert_eq!(texts_in(&rt, "project-unread-1"), ["1 unread"]);
    rt.update(|s, _| {
        s.collapsed_projects.remove(&1);
    });
    rt.frame(0.016);
    right_click(&mut rt, "thread-1");
    click(&mut rt, "chat-menu-copy");
    assert!(rt.state.toast.is_none() && rt.state.morphs.answered("chat-menu-copy"), "the row answers, not a toast");
    assert!(rt.state.overlay.is_some(), "the menu stays to show it");
    rt.update(|s, _| s.overlay = None);
    rt.frame(1.0);
    assert!(
        rt.state.pending_copy.as_deref().is_some_and(|md| md.starts_with("# Fix the login\n\n## You\n\nfix it\n")),
        "{:?}",
        rt.state.pending_copy
    );

    // Rename from the menu opens the chat with its title in a field.
    right_click(&mut rt, "thread-1");
    click(&mut rt, "chat-menu-rename");
    rt.frame(0.0);
    assert_eq!((rt.state.active_thread, rt.state.renaming_thread), (Some(1), Some(1)));
    assert!(rt.find(crate::state::RENAME_FIELD).is_some());
    rt.update(|s, _| {
        s.rename_input = rune::TextEdit::new("  Fix the login redirect ");
        s.commit_rename();
    });
    assert_eq!(rt.state.threads[0].title, "Fix the login redirect");

    // A project's menu: rename on its row, then remove it (its chat stays).
    // Rows slide when the list changes; let them land first.
    for _ in 0..60 {
        rt.frame(1.0 / 60.0);
    }
    right_click(&mut rt, "project-1");
    assert_eq!(rt.state.overlay, Some(Overlay::RowMenu(RowTarget::Project(1))));
    for key in ["project-menu-terminal", "project-menu-finder"] {
        assert!(rt.find(key).is_some(), "{key} is in the project's menu");
    }
    click(&mut rt, "project-menu-rename");
    rt.frame(0.0);
    assert!(rt.find(crate::row_actions::PROJECT_RENAME_FIELD).is_some(), "the row turns into a field");
    rt.update(|s, _| {
        s.project_rename = rune::TextEdit::new("Molly app");
        s.commit_project_rename();
    });
    assert_eq!(rt.state.projects[0].name, "Molly app");
    rt.frame(0.0);
    right_click(&mut rt, "project-1");
    click(&mut rt, "project-menu-remove");
    assert_eq!(rt.state.overlay, Some(Overlay::ConfirmRemoveProject(1)));
    click(&mut rt, "confirm-remove-project-ok");
    assert!(rt.state.projects.is_empty());
    assert_eq!(rt.state.threads.len(), 1, "its chats stay");
}

#[test]
fn a_long_paste_is_a_tile_that_can_be_read_again_or_put_in_the_message() {
    use crate::thread::{ContextKind, Item};
    let clipboard = rune::clipboard::memory();
    let mut rt = runtime();
    rt.use_clipboard(&clipboard);
    rt.update(|s, _| {
        agents_on(s);
        s.composer.focused = true;
    });
    rt.frame(0.0);
    let paste = |rt: &mut Runtime<Molly>, words: &str| {
        clipboard.set_content(rune::ClipboardContent::new(words));
        rt.update(|_, tx| tx.request_paste());
        rt.frame(0.0);
    };
    let log = (1..=80).map(|n| format!("retry {n}\n")).collect::<String>();

    // A few lines are the message. A log goes beside it, whole.
    paste(&mut rt, "Two\nlines");
    assert_eq!(rt.state.composer.text, "Two\nlines");
    paste(&mut rt, &log);
    assert_eq!(rt.state.composer.text, "Two\nlines");
    let kept = |s: &Molly| {
        s.composer_context
            .iter()
            .map(|c| (c.kind, c.title.clone(), c.source.clone(), c.body.clone()))
            .collect::<Vec<_>>()
    };
    assert_eq!(kept(&rt.state), [(ContextKind::Pasted, "retry 1".into(), "80 lines".into(), log.clone())]);
    paste(&mut rt, &"word ".repeat(1000));
    assert_eq!(rt.state.composer_context[1].source, "5000 characters");
    rt.update(|s, _| s.remove_context(1));
    rt.frame(0.0);

    // It can go in the message after all.
    click(&mut rt, "composer-context-0");
    click(&mut rt, "chip-unwrap");
    assert_eq!(rt.state.composer.text, format!("Two\nlines{log}"));
    assert!(rt.state.composer_context.is_empty() && rt.state.overlay.is_none());

    // What a command is given stays with it.
    let empty = |rt: &mut Runtime<Molly>| {
        rt.update(|s, _| {
            s.composer.replace_text("");
            s.composer.focused = true;
        });
        rt.frame(0.0);
    };
    empty(&mut rt);
    paste(&mut rt, &format!("/design {log}"));
    assert!(rt.state.composer.text.starts_with("/design retry 1") && rt.state.composer_context.is_empty());

    // Sent, it reaches the agent as it was, and opens again from the message.
    empty(&mut rt);
    paste(&mut rt, &log);
    click(&mut rt, "composer-send");
    let Some(Item::User { context, .. }) = rt.state.threads[0].items.first() else { panic!("the message was sent") };
    assert!(context[0].for_agent().contains(log.trim_end()));
    assert_eq!(rt.state.threads[0].title, "retry 1");
    rt.frame(0.0);
    click(&mut rt, "msg-1-0-context-0");
    assert!(
        rt.elements().iter().any(|e| e.text.as_deref().is_some_and(|t| t.contains("retry 80"))),
        "all of it can be read"
    );
    click(&mut rt, "chip-done");
    assert_eq!(rt.state.overlay, None);
}

#[test]
fn page_context_goes_out_ahead_of_the_message_and_shows_as_chips() {
    use crate::thread::{ContextKind, ContextRef, Item};
    let mut rt = runtime();
    rt.update(|s, _| {
        agents_on(s);
        s.composer_context.push(ContextRef::new(
            ContextKind::Page,
            "Docs",
            "example.com",
            "Browser page: Docs (https://example.com/)",
        ));
    });
    rt.frame(0.0);
    assert!(rt.find("composer-context-0").is_some());
    click(&mut rt, "composer-send");
    assert!(rt.state.composer_context.is_empty());
    let Some(Item::User { text, context, .. }) = rt.state.threads[0].items.first() else {
        panic!("the message was sent")
    };
    assert!(text.is_empty(), "the chip isn't pasted into the message");
    assert_eq!(context.len(), 1);
    assert_eq!(rt.state.threads[0].title, "Docs");
    rt.frame(0.0);
    assert!(rt.find("msg-1-0-context-0").is_some(), "the sent message shows the chip");
}

#[test]
fn renames_close_when_you_click_anywhere_else() {
    use crate::state::Project;
    use crate::thread::Thread;
    let mut rt = runtime();
    rt.update(|s, _| {
        s.projects.push(Project { id: 1, name: "Molly".into(), path: env!("CARGO_MANIFEST_DIR").into() });
        s.threads.push(Thread::new(1, "Fix the login".into(), Some(1)));
    });
    for _ in 0..60 {
        rt.frame(1.0 / 60.0);
    }
    let click_empty = |rt: &mut Runtime<Molly>| {
        // The empty foot of the sidebar: no control there takes focus.
        rt.pointer_down(120.0, 600.0);
        rt.pointer_up(120.0, 600.0);
        rt.frame(0.0);
    };

    rt.update(|s, _| s.begin_project_rename(1));
    rt.frame(0.0);
    assert!(rt.find(crate::row_actions::PROJECT_RENAME_FIELD).is_some());
    click_empty(&mut rt);
    assert_eq!(rt.state.renaming_project, None, "the project field closes");
    assert_eq!(rt.state.projects[0].name, "Molly");

    rt.update(|s, _| s.begin_rename(1));
    rt.frame(0.0);
    assert!(rt.find(crate::state::RENAME_FIELD).is_some());
    let (x, y) = rt.find(crate::state::RENAME_FIELD).unwrap();
    rt.pointer_down(x, y);
    rt.pointer_up(x, y);
    rt.frame(0.0);
    assert_eq!(rt.state.renaming_thread, Some(1), "a click in the field keeps it open");
    click_empty(&mut rt);
    assert_eq!(rt.state.renaming_thread, None, "the chat title field closes");
    assert_eq!(rt.state.threads[0].title, "Fix the login");
}

#[test]
fn batch_delete_confirms_only_when_enabled_and_removes_only_the_selected_chats() {
    use crate::row_actions::RowTarget;
    use crate::thread::Thread;

    for confirm in [true, false] {
        let mut rt = runtime();
        rt.update(|s, _| {
            for id in 1..=3 {
                s.threads.push(Thread::new(id, format!("Chat {id}"), None));
            }
            s.settings.confirm_delete = confirm;
            s.selected_chats.extend([1, 2]);
            s.menu_at = (180.0, 120.0);
            s.overlay = Some(Overlay::RowMenu(RowTarget::Chat(2)));
        });
        rt.frame(0.0);
        click(&mut rt, "chats-menu-delete");
        if confirm {
            assert_eq!(rt.state.overlay, Some(Overlay::ConfirmDeleteChats(2)));
            assert_eq!(rt.state.threads.len(), 3);
            click(&mut rt, "confirm-del-chats-cancel");
            assert_eq!(rt.state.threads.len(), 3);
            rt.update(|s, _| s.overlay = Some(Overlay::RowMenu(RowTarget::Chat(2))));
            rt.frame(0.0);
            click(&mut rt, "chats-menu-delete");
            click(&mut rt, "confirm-del-chats-ok");
        }

        assert_eq!(rt.state.overlay, None, "confirmation setting: {confirm}");
        assert_eq!(rt.state.threads.iter().map(|t| t.id).collect::<Vec<_>>(), [3]);
        assert!(rt.state.selected_chats.is_empty());
    }
}

#[test]
fn several_chats_are_snoozed_and_archived_together_and_cmd_z_brings_them_back() {
    use crate::thread::Thread;
    let mut rt = runtime();
    rt.update(|s, _| {
        for id in 1..=3 {
            s.threads.push(Thread::new(id, format!("Chat {id}"), None));
        }
    });
    rt.frame(0.0);
    let cmd = Mods { cmd: true, ..Mods::default() };
    rt.update(|s, _| {
        s.click_chat(1, cmd);
        s.click_chat(2, cmd);
    });
    assert_eq!(rt.state.selected_chats.iter().copied().collect::<Vec<_>>(), vec![1, 2]);
    for _ in 0..60 {
        rt.frame(1.0 / 60.0);
    }
    let right_click = |rt: &mut Runtime<Molly>, key: &str| {
        let (x, y) = rt.find(key).unwrap_or_else(|| panic!("{key} should be on screen"));
        rt.secondary_down(x, y);
        rt.secondary_up(x, y);
        rt.frame(0.0);
    };

    // A right-click on a selected row acts on the whole selection.
    right_click(&mut rt, "thread-2");
    for key in ["chats-menu-pin", "chats-menu-snooze", "chats-menu-archive", "chats-menu-delete"] {
        assert!(rt.find(key).is_some(), "{key} is in the bulk menu");
    }
    click(&mut rt, "chats-menu-snooze");
    assert!(rt.find("snooze-settle").is_some(), "settling them is with the times");
    click(&mut rt, "snooze-hour");
    let snoozed = |s: &Molly| s.threads.iter().filter(|t| t.snoozed_until.is_some()).count();
    assert_eq!(snoozed(&rt.state), 2);
    for _ in 0..60 {
        rt.frame(1.0 / 60.0);
    }
    assert!(rt.find("sidebar-snoozed").is_some(), "snoozed chats get their own section");

    // ⌘Z wakes them again, even with the empty composer focused.
    let undo = KeyEvent { key: Key::Command('z'), mods: cmd };
    rt.update(|_, tx| tx.focus(crate::browser::COMPOSER_KEY, true));
    rt.frame(0.0);
    rt.update(|_, tx| assert!(tx.text_focused() && tx.focus_within(crate::browser::COMPOSER_KEY)));
    rt.update(|s, tx| assert!(crate::shell::on_key_capture(s, &undo, tx)));
    assert_eq!(snoozed(&rt.state), 0);

    rt.update(|s, _| s.archive_chats(&[1, 3]));
    assert_eq!(rt.state.threads.iter().filter(|t| t.archived).count(), 2);
    rt.update(|s, tx| assert!(crate::shell::on_key_capture(s, &undo, tx)));
    assert_eq!(rt.state.threads.iter().filter(|t| t.archived).count(), 0, "undo brings archived chats back");
    rt.update(|s, tx| {
        assert!(!crate::shell::on_key_capture(s, &undo, tx), "nothing left: the key goes on to the field")
    });
}

#[test]
fn the_pull_request_header_does_not_overlap_at_minimum_size() {
    let mut rt = Runtime::new(hermetic(), view, (560.0, 480.0), Env::new(false, 1.0));
    rt.update(|s, _| crate::pr_detail::scene(s));
    rt.frame(0.0);
    rt.frame(0.0);
    let back = rect_of(&rt, "pr-back");
    let ask = rect_of(&rt, "pr-actions");
    assert!(back[2] >= 24.0 && back[0] + back[2] <= ask[0], "{back:?} overlaps {ask:?}");
}

/// Everything but the way back is in the header's menu, at any size.
#[test]
fn the_pull_request_header_keeps_its_actions_in_one_menu() {
    for size in [(1240.0, 780.0), (560.0, 480.0), (374.0, 320.0)] {
        let mut rt = Runtime::new(hermetic(), view, size, Env::new(false, 1.0));
        rt.update(|s, _| crate::pr_detail::scene(s));
        rt.frame(0.0);
        rt.frame(0.0);
        let menu = rect_of(&rt, "pr-actions");
        assert!(menu[0] + menu[2] <= size.0, "{menu:?} in {size:?}");
        let [x, _, w, _] = rect_of(&rt, "pr-back");
        assert!(w > 60.0 && x + w <= menu[0], "the way back says where to at {size:?}: {w}");
        click(&mut rt, "pr-actions");
        for key in ["pr-menu-ask", "pr-checkout", "pr-menu-github", "pr-to-draft", "pr-close"] {
            assert!(rt.find(key).is_some(), "{key} at {size:?}");
        }
    }
}

/// A rail as wide as the window would otherwise put its tabs under the window's own buttons.
#[test]
fn a_rail_over_the_whole_chat_starts_under_the_window_line() {
    for (size, under) in [((1240.0, 780.0), false), ((280.0, 480.0), true)] {
        let mut rt = Runtime::new(hermetic(), view, size, Env::new(false, 1.0));
        rt.update(|s, _| s.rail.toggle());
        for _ in 0..4 {
            rt.frame(0.25);
        }
        rt.settle_all();
        rt.frame(0.016);
        let rail = rect_of(&rt, "back-right-page");
        assert_eq!(rail[1] >= crate::theme::PANE_HEADER_H, under, "{rail:?} at {size:?}");
        assert!(rail[1] + rail[3] <= size.1, "{rail:?} at {size:?}");
    }
}

#[test]
fn the_cached_pull_request_notice_fits_at_minimum_size() {
    let mut s = hermetic();
    crate::pull_requests::scene(&mut s, false);
    let key = s.pr_key().unwrap();
    let error = crate::pull_requests::classify(Some(1), "connection refused");
    s.prs.finish(key, Err(error));
    let rt = minimum_window(s);
    let banner = rect_of(&rt, "pr-cached");
    let notice = rect_of(&rt, "pr-cached-message");
    assert!(
        notice[0] >= banner[0] + 15.5 && notice[0] + notice[2] <= banner[0] + banner[2] - 15.5,
        "cached notice {notice:?} overflows its padded banner {banner:?}",
    );
}

#[test]
fn a_pull_request_opens_in_full_on_the_page() {
    let mut rt = runtime();
    rt.update(|s, _| crate::pull_requests::scene(s, false));
    rt.frame(0.0);
    // The detail is read already (a fixture), so opening shows it without gh.
    rt.update(|s, _| crate::pr_detail::scene(s));
    rt.update(|s, _| s.pr_detail.open = None);
    rt.frame(0.0);
    click(&mut rt, "pr-row-412");
    assert_eq!(rt.state.pr_detail.open, Some(412));
    for key in ["pr-back", "pr-hero", "pr-merge-status", "pr-description", "pr-changes", "pr-conversation"] {
        assert!(rt.find(key).is_some(), "{key} shows");
    }

    // Merge and review from the page: merging asks twice.
    assert!(
        rect_of(&rt, "pr-merge-status")[1] < rect_of(&rt, "pr-description")[1],
        "where it stands is in view however long the description"
    );
    assert!(rt.find("pr-checkout").is_none());
    click(&mut rt, "pr-actions");
    for key in ["pr-copy-link", "pr-checkout", "pr-menu-github", "pr-close"] {
        assert!(rt.find(key).is_some(), "{key} is in the pull request menu");
    }
    click(&mut rt, "pr-copy-link");
    assert!(rt.state.pending_copy.as_deref().is_some_and(|url| url.contains("412")));
    assert!(rt.state.morphs.answered("pr-copy-link"));
    rt.update(|s, _| s.overlay = None);
    rt.frame(1.0);
    for key in ["pr-merge", "pr-review", "pr-reply"] {
        assert!(rt.find(key).is_some(), "{key} shows");
    }
    assert!(rt.find("pr-merge-method").is_none(), "how it merges waits for the merge");
    click(&mut rt, "pr-merge");
    click(&mut rt, "pr-merge-method");
    click(&mut rt, "pr-method-rebase");
    assert_eq!((rt.state.overlay, rt.state.pr_detail.merge_method), (None, crate::pr_detail::MergeMethod::Rebase));
    rt.update(|s, _| {
        s.pr_detail.merge_method = Default::default();
        s.pr_detail.armed = None;
    });
    rt.frame(1.0);
    click(&mut rt, "pr-merge");
    assert_eq!(
        rt.state.pr_detail.armed,
        Some(crate::pr_detail::PrAction::Merge(crate::pr_detail::MergeMethod::Squash)),
        "the first press arms it"
    );
    // The two buttons slide apart first.
    rt.frame(1.0);
    click(&mut rt, "pr-not-now");
    assert_eq!((rt.state.pr_detail.armed, rt.state.toast.is_none()), (None, true), "nothing was asked of GitHub");
    click(&mut rt, "pr-about");
    assert!(rt.find("pr-facts").is_some(), "the line about it opens who and which branches");
    click(&mut rt, "pr-about");
    assert!(rt.find("pr-facts").is_none());
    for key in ["cmd-refresh-pr", "cmd-link-pr", "cmd-browse-pr"] {
        rt.update(|s, _| {
            s.open_palette();
            s.palette_query = rune::TextEdit::new("this pull request");
        });
        rt.frame(0.0);
        assert!(rt.find(key).is_some(), "{key} is in search");
    }
    rt.update(|s, _| s.overlay = None);
    rt.frame(1.0);
    click(&mut rt, "pr-files-open");
    assert!(rt.find("pr-file-0").is_some());
    click(&mut rt, "pr-file-0");
    assert!(rt.state.pr_detail.expanded.contains("src/net/fetch.rs"), "a file opens to its diff");
    click(&mut rt, "pr-file-0");
    click(&mut rt, "pr-commits-open");
    assert!(rt.find("pr-commit-1").is_some());

    click(&mut rt, "pr-actions");
    click(&mut rt, "pr-menu-ask");
    assert_eq!(rt.state.route, Route::Chat);
    assert_eq!(rt.state.active_thread, None, "a new chat");
    assert_eq!(rt.state.composer_context.len(), 1);
    assert_eq!(rt.state.composer_context[0].title, "#412 Retry fetch with exponential backoff");

    // The page would read its list again with gh, which isn't here: the fixture stands for the answer.
    rt.update(|s, _| {
        s.route = Route::PullRequests;
        s.prs.shown = s.pr_key();
        crate::pull_requests::scene(s, false);
        s.pr_detail.open = Some(412);
    });
    rt.frame(0.0);
    click(&mut rt, "pr-back");
    assert_eq!(rt.state.pr_detail.open, None);
    assert!(rt.find("pr-row-412").is_some(), "back on the list");
}

/// The confirming button lies under the first press, so a double click must not reach GitHub.
#[test]
fn a_double_press_neither_merges_nor_closes_a_pull_request() {
    use crate::pr_detail::{MergeMethod, PrAction};
    for (key, action) in [("pr-merge", PrAction::Merge(MergeMethod::Squash)), ("pr-close", PrAction::Close)] {
        let mut rt = runtime();
        rt.update(|s, _| {
            crate::pr_detail::scene(s);
            s.defer_jobs();
        });
        rt.frame(0.0);
        if key == "pr-close" {
            click(&mut rt, "pr-actions");
        }
        for _ in 0..4 {
            click(&mut rt, key);
            rt.frame(0.2);
            assert_eq!(
                (rt.state.pr_detail.armed, rt.state.pr_detail.busy.is_none()),
                (Some(action), true),
                "{key} still asks"
            );
        }
        assert_eq!(rt.state.overlay.is_some(), key == "pr-close", "the menu stays while it asks");
        rt.frame(0.6);
        click(&mut rt, key);
        assert_eq!(rt.state.pr_detail.busy.as_ref().map(|(_, a)| *a), Some(action), "{key} confirmed");
        assert_eq!(rt.state.overlay, None);
    }
}

#[test]
fn asking_about_a_pull_request_keeps_its_context_in_the_new_chat_draft() {
    let mut rt = runtime();
    rt.update(|s, _| {
        crate::pr_detail::scene(s);
        s.pr_detail.open = Some(412);
        s.threads.push(crate::thread::Thread::new(1, "Existing chat".into(), s.active_project));
        s.active_thread = Some(1);
        s.sync_draft();
        s.composer = rune::TextEdit::new("Existing draft");
    });
    rt.frame(0.0);
    click(&mut rt, "pr-actions");
    click(&mut rt, "pr-menu-ask");
    rt.update(|s, _| {
        s.sync_draft();
    });
    rt.frame(0.0);
    assert!(rt.find("composer-context-0").is_some(), "the PR chip belongs to the new chat");
    assert_eq!(rt.state.composer_context[0].title, "#412 Retry fetch with exponential backoff");
    rt.update(|s, _| {
        s.open_chat(1);
        s.sync_draft();
    });
    assert_eq!(rt.state.composer.text, "Existing draft");
    assert!(rt.state.composer_context.is_empty(), "the existing chat does not inherit the PR");
}

/// What a setting does stands in its row, so nobody has to point at it to find out.
#[test]
fn every_setting_says_what_it_does_in_its_row() {
    let mut rt = runtime();
    let mut seen = 0;
    for section in [SettingsSection::General, SettingsSection::Appearance, SettingsSection::Chats] {
        rt.update(|s, _| s.open_settings(section));
        rt.frame(0.0);
        let on_page: Vec<_> = rt.elements().into_iter().filter(|e| e.path.contains("/main-sheet/")).collect();
        for row in on_page.iter().filter(|e| {
            ["switch", "radiogroup"].contains(&e.role)
                || e.role == "button" && e.label.as_deref().is_some_and(|said| said.contains(": "))
        }) {
            let key = row.key.as_deref().unwrap_or_default();
            // The pictures say what they are.
            if ["seg-color-mode", "backdrop-sources"].contains(&key) {
                continue;
            }
            let about = row.description.as_deref().unwrap_or_else(|| panic!("{key} doesn't say what it does"));
            assert!(on_page.iter().any(|e| e.text.as_deref() == Some(about)), "{key} doesn't show {about:?}");
            seen += 1;
        }
    }
    assert!(seen >= 15, "only {seen} settings were found");
}

/// The switches on a Settings section, in order, the ones behind a press too.
fn switches_on(rt: &mut Runtime<Molly>, section: SettingsSection) -> Vec<String> {
    rt.update(move |s, _| {
        s.open_settings(section);
        s.settings_rest = true;
    });
    for _ in 0..20 {
        rt.frame(1.0 / 60.0);
    }
    rt.elements().into_iter().filter(|e| e.role == "switch").filter_map(|e| e.key).collect()
}

#[test]
fn every_general_appearance_and_chats_switch_changes_something_outside_settings() {
    use crate::thread::{Item, NoticeAction, Thread};
    let mut rt = runtime();
    assert_eq!(
        switches_on(&mut rt, SettingsSection::General),
        ["open-links", "notif-toasts", "streamer-mode", "time-24h", "auto-download"]
    );
    // Automatic downloads: `updates.rs` tests what they do.
    for gone in
        ["sync-claude", "sync-codex", "sync-opencode", "env-open", "env-repo", "env-pr", "env-pinned", "env-markers"]
    {
        assert!(rt.find(gone).is_none(), "{gone} did nothing and is gone");
    }
    // Open links in Molly: a web link opens a Browser tab instead of the system browser.
    click(&mut rt, "open-links");
    rt.update(|s, tx| s.open_link("https://example.com/", tx));
    assert_eq!(rt.state.rail_tab, RailTab::Browser);
    assert!(rt.take_url_requests().is_empty());
    // Streamer mode: an address in a chat's name is covered in the sidebar.
    rt.update(|s, _| {
        s.threads.push(Thread::new(7, "Write to sam@example.com".into(), None));
        s.open_chat(7);
    });
    rt.settle_all();
    rt.frame(0.0);
    let shown = |rt: &Runtime<Molly>| rt.accessibility_json().to_string().contains("sam@example.com");
    assert!(rt.find("thread-7").is_some() && !shown(&rt), "covered by default");
    switches_on(&mut rt, SettingsSection::General);
    click(&mut rt, "streamer-mode");
    rt.update(|s, _| s.open_chat(7));
    rt.settle_all();
    rt.frame(0.0);
    assert!(shown(&rt), "plain once it's off");
    rt.update(|s, _| {
        s.threads.clear();
        s.active_thread = None;
    });
    assert_eq!(
        switches_on(&mut rt, SettingsSection::Chats),
        [
            "rich-text-composer",
            "resize-image-attachments",
            "resume-after-limit",
            "chats-design",
            "chats-del",
            "chats-arch"
        ]
    );
    // Designs on the board: agents have /design to make them with.
    let designs = |s: &Molly| crate::skills::leading("/design a page", s.skills.offered(s.settings.design)).is_some();
    assert!(!designs(&rt.state));
    click(&mut rt, "chats-design");
    assert!(designs(&rt.state));
    click(&mut rt, "rich-text-composer");
    assert!(rt.state.settings.rich_text_composer);
    click(&mut rt, "resize-image-attachments");
    assert!(!rt.state.settings.resize_image_attachments);

    let appearance: &[&str] = if crate::window_buttons::AVAILABLE {
        &["glass", "window-buttons", "chats-wrap"]
    } else if crate::glass::available() {
        &["glass", "chats-wrap"]
    } else {
        &["chats-wrap"]
    };
    assert_eq!(switches_on(&mut rt, SettingsSection::Appearance), appearance);
    for gone in ["glass-backdrop", "seg-density", "density-compact"] {
        assert!(rt.find(gone).is_none(), "{gone} did nothing and is gone");
    }
    // 24-hour time: a usage limit's reset reads 14:30, not 2:30 PM.
    switches_on(&mut rt, SettingsSection::General);
    let at = crate::clock::now() + 3600;
    rt.update(move |s, _| {
        let mut t = Thread::new(1, "Limited".into(), None);
        t.push(Item::Notice {
            text: "Usage limit reached.".into(),
            error: true,
            action: Some(NoticeAction::ResumeAtReset { at }),
        });
        s.threads.push(t);
        s.resume_at_reset(1, 0);
    });
    let notice = |s: &Molly| match &s.threads[0].items[0] {
        Item::Notice { text, .. } => text.trim_end_matches('.').to_owned(),
        _ => String::new(),
    };
    assert!(notice(&rt.state).ends_with('M'), "12-hour by default: {}", notice(&rt.state));
    click(&mut rt, "time-24h");
    rt.update(|s, _| {
        s.cancel_resume(1);
        s.resume_at_reset(1, 0);
    });
    assert!(!notice(&rt.state).ends_with('M'), "24-hour once on: {}", notice(&rt.state));

    switches_on(&mut rt, SettingsSection::Appearance);
    // Changes keeps one source line per row unless wrapping is requested.
    assert!(!rt.state.rail_diffs.wrap());
    click(&mut rt, "chats-wrap");
    assert!(rt.state.rail_diffs.wrap());
    // Changed lines take the colours chosen for them, on screen at once.
    let line = |rt: &Runtime<Molly>| {
        crate::theme::with_appearance(&rt.state, || crate::theme::changed(true, &crate::theme::colors(false)).line)
    };
    let green = line(&rt);
    click(&mut rt, "changed-lines");
    rt.settle_all();
    click(&mut rt, "changed-blue-orange");
    assert_eq!(rt.state.settings.changed_lines, crate::state::ChangedLines::BlueOrange);
    assert!(line(&rt).b > line(&rt).g && green.g > green.b);
    // Delete confirmation: off, a delete goes straight through.
    switches_on(&mut rt, SettingsSection::Chats);
    click(&mut rt, "chats-del");
    rt.update(|s, _| s.threads.push(Thread::new(2, "Gone".into(), None)));
    rt.update(|s, _| s.request_delete_thread(2));
    assert!(rt.state.overlay.is_none() && !rt.state.threads.iter().any(|t| t.id == 2));
    // Archive confirmation: on, archiving asks first.
    rt.update(|s, _| s.open_settings(SettingsSection::Chats));
    rt.frame(0.0);
    click(&mut rt, "chats-arch");
    rt.update(|s, _| s.request_archive(vec![1]));
    assert_eq!(rt.state.overlay, Some(Overlay::ConfirmArchive));
    assert!(!rt.state.threads[0].archived);
}

#[test]
fn diff_wrapping_comes_back_from_the_saved_settings() {
    let mut s = hermetic();
    let mut ws: crate::store::Workspace =
        serde_json::from_str(r#"{"version":1,"settings":{"diff_line_wrap":true}}"#).unwrap();
    ws.threads.clear();
    s.apply_workspace(crate::store::Loaded {
        workspace: ws,
        timelines: Default::default(),
        backfilled: false,
        recovery: Default::default(),
        themes: Ok(Vec::new()),
    });
    assert!(s.rail_diffs.wrap());
}

#[test]
fn links_open_in_the_system_browser_or_a_browser_tab_as_settings_say() {
    use crate::thread::{Item, Thread};
    let mut rt = runtime();
    click(&mut rt, "rail-toggle");
    for _ in 0..40 {
        rt.frame(1.0 / 60.0);
    }
    click(&mut rt, "rail-tab-terminal");
    rt.update(|s, _| s.new_terminal());
    rt.frame(0.0);
    assert!(!rt.state.settings.open_links_in_molly, "off by default");
    let fit = rt.state.term_fit.get().expect("the terminal is laid out");
    let (cx, cy) = rt.find("terminal-canvas").expect("the terminal shows");
    let (gw, gh) = (f32::from(fit.cols) * fit.cell_w, f32::from(fit.rows) * fit.cell_h);
    // The fixture's dev server address, on the seventh row from column 14.
    let (x, y) = (cx - gw / 2.0 + 20.5 * fit.cell_w, cy - gh / 2.0 + 6.5 * fit.cell_h);
    let cmd = Mods { cmd: true, ..Mods::default() };
    rt.physical_input(rune::PhysicalInput::Modifiers(cmd));
    rt.pointer_down(x, y);
    rt.pointer_up(x, y);
    rt.physical_input(rune::PhysicalInput::Modifiers(Mods::default()));
    rt.frame(0.0);
    assert_eq!(rt.take_url_requests(), ["http://localhost:5173/"], "⌘-click goes to the system browser");
    assert_eq!(rt.state.rail_tab, RailTab::Terminal, "the Browser tab stays closed");
    assert!(rt.state.browser.tabs.is_empty());

    // On: a link in a reply opens in a Browser tab.
    rt.update(|s, _| {
        s.settings.open_links_in_molly = true;
        let mut t = Thread::new(1, "Docs".into(), None);
        t.push(Item::Assistant { text: "See [the docs](https://example.com/docs).".into() });
        s.threads.push(t);
        s.active_thread = Some(1);
    });
    for _ in 0..20 {
        rt.frame(1.0 / 60.0);
    }
    let (x, y) = rt.find("https://example.com/docs").expect("the reply's link");
    rt.pointer_move(x, y);
    rt.frame(0.0);
    rt.pointer_down(x, y);
    rt.pointer_up(x, y);
    rt.frame(0.0);
    assert!(rt.take_url_requests().is_empty(), "nothing leaves Molly");
    assert_eq!(rt.state.rail_tab, RailTab::Browser);
    assert_eq!(rt.state.browser.tabs.len(), 1);

    // A job's link (Create pull request's new page) is routed on the next poll.
    rt.update(|s, _| {
        s.settings.open_links_in_molly = false;
        s.open_link_later("https://github.com/o/r/pull/1".into());
    });
    rt.update(|s, tx| s.open_pending_links(tx));
    assert_eq!(rt.take_url_requests(), ["https://github.com/o/r/pull/1"]);
}

/// Three chats in the sidebar, with the menu on `thread-{id}` open.
fn chats_with_menu(rt: &mut Runtime<Molly>, id: usize) {
    use crate::thread::Thread;
    rt.update(|s, _| {
        for id in 1..=3 {
            s.threads.push(Thread::new(id, format!("Chat {id}"), None));
        }
    });
    for _ in 0..30 {
        rt.frame(1.0 / 60.0);
    }
    let key = format!("thread-{id}");
    let (x, y) = rt.find(&key).unwrap_or_else(|| panic!("{key} should be on screen"));
    rt.secondary_down(x, y);
    rt.secondary_up(x, y);
    rt.frame(0.0);
}

#[test]
fn archive_asks_first_when_the_setting_says_so() {
    let mut rt = runtime();
    rt.update(|s, _| s.settings.confirm_archive = true);
    chats_with_menu(&mut rt, 2);
    click(&mut rt, "chat-menu-archive");
    assert_eq!(rt.state.overlay, Some(Overlay::ConfirmArchive));
    assert!(rt.find("dialog-confirm-archive").is_some());
    assert!(!rt.state.threads[1].archived, "nothing is archived until confirmed");
    click(&mut rt, "confirm-archive-cancel");
    assert!(rt.state.overlay.is_none() && !rt.state.threads[1].archived);

    chats_with_menu(&mut rt, 2);
    click(&mut rt, "chat-menu-archive");
    click(&mut rt, "confirm-archive-ok");
    assert!(rt.state.threads[1].archived);
    assert!(rt.state.overlay.is_none());
}

#[test]
fn archiving_a_working_chat_always_asks_and_says_its_turn_stops() {
    use crate::thread::ThreadStatus;
    let mut rt = runtime();
    assert!(!rt.state.settings.confirm_archive);
    chats_with_menu(&mut rt, 3);
    rt.update(|s, _| s.threads[2].status = ThreadStatus::Working);
    rt.frame(0.0);
    click(&mut rt, "chat-menu-archive");
    assert_eq!(rt.state.overlay, Some(Overlay::ConfirmArchive), "a running turn is never stopped silently");
    assert!(!rt.state.threads[2].archived);
    click(&mut rt, "confirm-archive-ok");
    assert!(rt.state.threads[2].archived);
    assert_eq!(rt.state.threads[2].status, ThreadStatus::Idle);

    // An idle chat with the setting off archives at once.
    chats_with_menu(&mut rt, 1);
    click(&mut rt, "chat-menu-archive");
    assert!(rt.state.overlay.is_none());
    assert!(rt.state.threads[0].archived);
}

#[test]
fn archiving_the_open_chat_opens_the_next_one_in_the_sidebar() {
    use crate::thread::Thread;
    let mut rt = runtime();
    rt.update(|s, _| {
        for id in 1..=4 {
            s.threads.push(Thread::new(id, format!("Chat {id}"), None));
        }
    });
    let order = rt.state.sidebar_order();
    assert_eq!(order.len(), 4);
    rt.update(|s, _| s.active_thread = Some(order[1]));
    rt.update(|s, _| s.request_archive(vec![order[1]]));
    assert_eq!(rt.state.active_thread, Some(order[2]), "the row below");
    // The last row makes way for the one above it.
    rt.update(|s, _| s.active_thread = Some(order[3]));
    rt.update(|s, _| s.request_archive(vec![order[3]]));
    assert_eq!(rt.state.active_thread, Some(order[2]));
}

#[test]
fn pasting_a_picture_or_finder_files_into_the_composer_attaches_them() {
    use rune::{ClipboardContent, ClipboardImage};
    let clipboard = rune::clipboard::memory();
    let mut rt = runtime();
    rt.use_clipboard(&clipboard);
    rt.update(|s, _| s.composer.focused = true);
    rt.frame(0.0);
    let paste = |rt: &mut Runtime<Molly>, content: ClipboardContent| {
        clipboard.set_content(content);
        rt.update(|_, tx| tx.request_paste());
        rt.frame(0.0);
    };
    let png = || ClipboardImage::from_rgba(2, 2, &[200; 16]).expect("a 2×2 picture");

    // A screenshot (⌃⇧⌘4) becomes a PNG on disk and an image chip.
    paste(&mut rt, ClipboardContent::new("").with_image(png()));
    assert_eq!(rt.state.composer.text, "", "nothing is typed");
    assert_eq!(rt.state.composer_files.len(), 1);
    let shot = rt.state.composer_files[0].clone();
    assert_eq!(shot.image.as_deref(), Some("image/png"));
    assert_eq!(shot.name, "Pasted image");
    assert!(std::fs::read(&shot.path).unwrap().starts_with(b"\x89PNG"), "the picture is saved");
    assert!(crate::agent::image_base64(&shot).is_some(), "and goes to the agent inline");
    assert!(rt.find(&format!("file-{}", shot.path)).is_some(), "its chip shows");

    // Files copied in Finder become chips (their names on the clipboard aren't typed).
    let dir = std::env::temp_dir().join(format!("molly-test-paste-files-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let (a, b) = (dir.join("notes.md"), dir.join("plan.txt"));
    std::fs::write(&a, "a").unwrap();
    std::fs::write(&b, "b").unwrap();
    paste(&mut rt, ClipboardContent::new("notes.md\nplan.txt").with_files([a.clone(), b.clone()]));
    let paths: Vec<&str> = rt.state.composer_files.iter().map(|f| f.path.as_str()).collect();
    assert_eq!(paths, [shot.path.as_str(), a.to_str().unwrap(), b.to_str().unwrap()]);
    assert_eq!(rt.state.composer.text, "");

    // Text still pastes as text, even when a rich app puts a picture beside it.
    paste(&mut rt, ClipboardContent::new("hello"));
    paste(&mut rt, ClipboardContent::new(" world").with_image(png()));
    assert_eq!(rt.state.composer.text, "hello world");
    assert_eq!(rt.state.composer_files.len(), 3);

    // Removing a pasted picture's chip deletes the file; a Finder file is never touched.
    let remove = |rt: &mut Runtime<Molly>, path: &str| {
        let (x, y) = rt.find(&format!("file-remove-{path}")).expect("remove button");
        rt.pointer_down(x, y);
        rt.pointer_up(x, y);
        rt.frame(0.0);
    };
    remove(&mut rt, &shot.path);
    assert!(!std::path::Path::new(&shot.path).exists(), "the pasted picture is gone");
    remove(&mut rt, a.to_str().unwrap());
    assert!(a.exists(), "the user's own file stays");

    // A second picture in a chat's draft goes when that chat is deleted.
    rt.update(|s, _| {
        s.threads.push(crate::thread::Thread::new(7, "Seven".into(), None));
        s.active_thread = Some(7);
        s.sync_draft();
        s.composer.focused = true;
    });
    rt.frame(0.0);
    paste(&mut rt, ClipboardContent::new("").with_image(png()));
    paste(&mut rt, ClipboardContent::new("").with_image(png()));
    let first = rt.state.composer_files[0].path.clone();
    remove(&mut rt, &first);
    rt.update(|s, _| s.composer.focused = true);
    rt.frame(0.0);
    paste(&mut rt, ClipboardContent::new("").with_image(png()));
    let names: Vec<&str> = rt.state.composer_files.iter().map(|f| f.name.as_str()).collect();
    assert_eq!(names, ["Pasted image 2", "Pasted image"], "no two chips share a name");
    let draft_shot = rt.state.composer_files.last().unwrap().path.clone();
    assert!(crate::agent::is_pasted(&draft_shot));
    rt.update(|s, _| {
        s.threads.push(crate::thread::Thread::new(8, "Eight".into(), None));
        s.active_thread = Some(8);
        s.sync_draft();
    });
    assert!(std::path::Path::new(&draft_shot).exists(), "a kept draft keeps its picture");
    rt.update(|s, _| {
        s.threads.retain(|t| t.id != 7);
        s.active_thread = None;
        s.sync_draft();
    });
    assert!(!std::path::Path::new(&draft_shot).exists(), "a deleted chat's pasted picture is gone");
    let _ = std::fs::remove_dir_all(&dir);
    let _ = std::fs::remove_dir(crate::agent::pasted_dir().unwrap());
}

#[test]
fn advanced_opens_the_bundled_licences() {
    // A run from source has no notices file, and so no row for it.
    let mut rt = runtime();
    rt.update(|s, _| s.open_settings(SettingsSection::General));
    rt.frame(0.0);
    click(&mut rt, "about-molly");
    assert!(rt.find("advanced-open-licences").is_none());

    let file = std::env::temp_dir().join(format!("molly-notices-{}.txt", std::process::id()));
    std::fs::write(&file, "THIRD-PARTY NOTICES").unwrap();
    let path = file.clone();
    rt.update(move |s, _| s.notices = Some(path));
    rt.frame(0.0);
    crate::licences::OPENED.with(|o| o.borrow_mut().clear());
    click(&mut rt, "advanced-open-licences");
    assert_eq!(crate::licences::OPENED.with(|o| o.borrow().clone()), vec![file.clone()]);
    assert!(rt.state.toast.is_none());

    // Gone since launch: a toast says how to get it back, and nothing opens.
    std::fs::remove_file(&file).unwrap();
    click(&mut rt, "advanced-open-licences");
    assert_eq!(crate::licences::OPENED.with(|o| o.borrow().len()), 1);
    assert!(rt.state.toast.as_ref().is_some_and(|t| t.message.contains("no licences file")));
}

/// Stop while a turn waits for its checkpoint: the message never reaches the agent, even once
/// the checkpoint lands, and the chat is idle with a Stopped notice.
#[test]
#[cfg(unix)]
fn stop_cancels_a_turn_still_waiting_for_its_checkpoint() {
    use crate::thread::{Item, ThreadStatus};
    use std::os::unix::fs::PermissionsExt;
    use std::process::Command;

    let root = std::env::temp_dir().join(format!("molly-test-stop-preparing-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    let repo = root.join("repo");
    std::fs::create_dir_all(&repo).unwrap();
    let git = |args: &[&str]| {
        assert!(Command::new("git").args(args).current_dir(&repo).output().unwrap().status.success(), "git {args:?}")
    };
    git(&["init", "-q", "-b", "main"]);
    git(&["config", "user.email", "molly@example.invalid"]);
    git(&["config", "user.name", "Molly"]);
    git(&["config", "commit.gpgsign", "false"]);
    std::fs::write(repo.join("a.txt"), "one\n").unwrap();
    git(&["add", "."]);
    git(&["commit", "-q", "-m", "start"]);
    // A Claude Code stand-in that records anything Molly writes to it.
    let bin = root.join("claude");
    std::fs::write(&bin, "#!/bin/bash\nwhile read -r line; do echo \"$line\" >> \"$(dirname \"$0\")/in.log\"; done\n")
        .unwrap();
    std::fs::set_permissions(&bin, std::fs::Permissions::from_mode(0o755)).unwrap();

    let mut s = hermetic();
    let p = s.providers.iter_mut().find(|p| p.id == "claude").unwrap();
    (p.path, p.installed, p.enabled) = (Some(bin), true, true);
    s.projects.push(crate::state::Project { id: 1, name: "fixture".into(), path: repo.to_string_lossy().into_owned() });
    s.select_project(Some(1));
    s.env_mode = EnvMode::Local;
    let mut rt = Runtime::new(s, view, (1240.0, 780.0), Env::new(false, 1.0));
    rt.frame(0.0);

    // The checkpoint job is still running (a stuck git, say): the chat shows Working and Stop.
    rt.state.defer_jobs();
    rt.state.composer.text = "Fix the bug".into();
    rt.state.send_composer();
    let tid = rt.state.active_thread.unwrap();
    assert!(rt.state.threads[0].preparing.is_some() && rt.state.threads[0].held.len() == 1);
    assert_eq!(rt.state.threads[0].status, ThreadStatus::Working);
    rt.invalidate();
    rt.frame(0.0);
    click(&mut rt, "composer-stop");
    let t = &rt.state.threads[0];
    assert!(t.preparing.is_none() && t.held.is_empty());
    assert_eq!(t.status, ThreadStatus::Idle);
    assert!(matches!(t.items.last(), Some(Item::Notice { text, .. }) if text == "Stopped"));
    rt.invalidate();
    rt.frame(0.0);
    assert!(rt.find("composer-stop").is_none(), "the send key is back");

    // Stop ended the checkpoint too, which can take minutes, and nothing goes to the agent.
    rt.state.finish_first_job();
    assert!(!rt.state.agents.is_running(tid), "no turn started");
    assert_eq!(rt.state.threads[0].status, ThreadStatus::Idle);
    assert!(matches!(&rt.state.threads[0].items[0], Item::User { checkpoint: None, .. }));
    assert_eq!(rt.state.threads[0].items.len(), 2, "and no word about it");
    std::thread::sleep(std::time::Duration::from_millis(200));
    assert!(!root.join("in.log").exists(), "the agent never got the message");

    // Stopped again, then a new message: the first checkpoint landing late leaves the new one
    // waiting for its own.
    rt.state.composer.text = "Try once more".into();
    rt.state.send_composer();
    rt.invalidate();
    rt.frame(0.0);
    click(&mut rt, "composer-stop");
    rt.state.composer.text = "And again".into();
    rt.state.send_composer();
    rt.state.finish_first_job();
    let t = &rt.state.threads[0];
    assert!(t.preparing.is_some() && t.held.len() == 1, "still waiting for its own checkpoint");
    assert!(!rt.state.agents.is_running(tid));
    rt.state.finish_jobs();
    assert!(rt.state.agents.is_running(tid), "its checkpoint is saved, so it goes");
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
    while !std::fs::read_to_string(root.join("in.log")).unwrap_or_default().contains("And again") {
        assert!(std::time::Instant::now() < deadline, "the agent never got the new message");
        std::thread::sleep(std::time::Duration::from_millis(10));
    }
    let sent = std::fs::read_to_string(root.join("in.log")).unwrap();
    assert!(!sent.contains("Fix the bug") && !sent.contains("Try once more"), "{sent}");
    rt.state.agents.close(tid);
    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn a_chat_whose_folder_is_gone_offers_a_folder_its_project_or_cancel() {
    use crate::thread::{Item, NoticeAction, Thread};
    let root = std::env::temp_dir().join(format!("molly-folder-gone-{}", std::process::id()));
    let (project, picked) = (root.join("project"), root.join("picked"));
    std::fs::create_dir_all(&project).unwrap();
    std::fs::create_dir_all(&picked).unwrap();
    let mut rt = runtime();
    rt.poll = Some(|s: &mut Molly, _, tx| {
        s.ask_for_folder(tx);
        false
    });
    rt.update(|s, _| {
        s.projects.push(crate::state::Project {
            id: 1,
            name: "acme".into(),
            path: project.to_string_lossy().into_owned(),
        });
        let mut t = Thread::new(1, "Fix the build".into(), Some(1));
        t.cwd = Some(root.join("deleted").to_string_lossy().into_owned());
        s.threads.push(t);
        s.next_thread_id = 2;
        s.active_thread = Some(1);
        s.composer.text = "Fix the build".into();
        s.send_composer();
    });
    rt.frame(0.0);
    let notice = rt.state.threads[0]
        .items
        .iter()
        .rposition(|i| matches!(i, Item::Notice { action: Some(NoticeAction::FolderMissing), .. }))
        .expect("the chat asks");
    assert_eq!(rt.state.threads[0].held.len(), 1);
    assert!(rt.find(&format!("notice-folder-choose-{notice}")).is_some(), "the best way on is there at once");
    assert!(rt.find(&format!("notice-folder-cancel-{notice}")).is_none(), "the rest waits under the arrow");
    click(&mut rt, &format!("run-{notice}"));
    rt.settle_all();
    for key in ["choose", "project", "cancel"] {
        assert!(rt.find(&format!("notice-folder-{key}-{notice}")).is_some(), "{key} is offered");
    }

    // Choose a folder… shows the system picker; the chat moves to the choice and sends.
    click(&mut rt, &format!("notice-folder-choose-{notice}"));
    let (kind, _) = rt.file_dialog().expect("the system folder picker shows");
    assert_eq!(kind, rune::FileDialogKind::Folder);
    rt.resolve_file_dialog(Some(picked.clone())).unwrap();
    rt.frame(0.0);
    let t = &rt.state.threads[0];
    assert_eq!(t.cwd.as_deref(), Some(picked.to_string_lossy().as_ref()));
    assert!(t.held.is_empty(), "the message went (to no agent in this test)");
    assert!(rt.find(&format!("notice-folder-choose-{notice}")).is_none(), "the buttons go once used");
    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn an_agent_retrying_shows_beside_the_working_indicator() {
    use crate::thread::{Item, Thread, ThreadStatus};
    let mut rt = runtime();
    rt.update(|s, _| {
        let mut t = Thread::new(1, "Fix the build".into(), None);
        t.provider = "claude".into();
        t.push(Item::User {
            text: "Fix the build".into(),
            attachments: Vec::new(),
            context: Vec::new(),
            checkpoint: None,
        });
        t.status = ThreadStatus::Working;
        crate::trouble::status(
            &mut t,
            "Claude Code",
            Some("Claude Code is retrying (attempt 3 of 10): the API is overloaded".into()),
        );
        s.threads.push(t);
        s.next_thread_id = 2;
        s.active_thread = Some(1);
    });
    rt.frame(0.0);
    assert!(rt.find("run-1").is_some(), "the trail's line is there before its first step");
    assert!(
        rt.elements().iter().any(|e| e.text.as_deref() == Some("Claude Code is busy. Trying again")),
        "the retry line shows"
    );
    let own = |rt: &Runtime<Molly>| {
        rt.elements().iter().any(|e| !e.exiting && e.text.as_deref().is_some_and(|t| t.contains("attempt 3 of 10")))
    };
    assert!(!own(&rt));
    click(&mut rt, "run-1");
    for _ in 0..30 {
        rt.frame(0.016);
    }
    assert!(own(&rt), "why is one press away");
    // It got through, or says something else now.
    rt.update(|s, _| crate::trouble::status(&mut s.threads[0], "Claude Code", None));
    for _ in 0..60 {
        rt.frame(0.016);
    }
    assert!(!own(&rt));
    rt.update(|s, _| assert!(s.threads[0].agent_status.is_none()));
    // Gone once the turn is over.
    rt.update(|s, _| s.threads[0].status = ThreadStatus::Idle);
    rt.frame(0.0);
    assert!(rt.find("run-1").is_none());
}

/// `keyed_runtime()` with `main.rs`'s `poll`, which hands the keyboard to `pending_focus`.
fn polled_runtime() -> Runtime<Molly> {
    let mut rt = keyed_runtime();
    rt.poll = Some(crate::poll);
    rt.frame(0.0);
    rt
}

/// Whether the composer's field has keyboard focus.
fn composer_focused(rt: &mut Runtime<Molly>) -> bool {
    let mut out = false;
    rt.update(|_, tx| out = tx.focus_within(crate::browser::COMPOSER_KEY));
    out
}

/// Every piece of text drawn inside the element keyed `key`, without what is on its way out there.
pub(crate) fn texts_in(rt: &Runtime<Molly>, key: &str) -> Vec<String> {
    let els: Vec<_> = rt.elements().into_iter().filter(|e| !e.exiting).collect();
    let r = els.iter().find(|e| e.key.as_deref() == Some(key)).map(|e| e.rect).unwrap_or_else(|| panic!("{key} shows"));
    els.iter()
        .filter(|e| {
            e.rect[0] >= r[0] - 0.5
                && e.rect[1] >= r[1] - 0.5
                && e.rect[0] + e.rect[2] <= r[0] + r[2] + 0.5
                && e.rect[1] + e.rect[3] <= r[1] + r[3] + 0.5
        })
        .filter_map(|e| e.text.clone())
        .collect()
}

/// How many times Molly asked thread `id`'s agent to cancel its turn.
fn cancels(rt: &Runtime<Molly>, id: usize) -> usize {
    rt.state.agents.sent.borrow().iter().filter(|(t, c)| *t == id && c == "Cancel").count()
}

/// Thread `id`'s agent is in the middle of a turn.
fn make_busy(rt: &mut Runtime<Molly>, id: usize) {
    rt.update(|s, _| {
        s.agents.fake_busy(id, "claude");
        s.refresh_thread_status(id);
    });
    rt.frame(0.0);
}

#[test]
fn stop_stays_beside_send_while_typing_and_esc_or_cmd_dot_stop_the_turn() {
    use crate::browser::COMPOSER_KEY;
    use crate::thread::{Thread, ThreadStatus};
    let mut rt = keyed_runtime();
    rt.update(|s, _| {
        s.threads.push(Thread::new(1, "Working chat".into(), None));
        s.active_thread = Some(1);
    });
    make_busy(&mut rt, 1);
    assert!(rt.find("composer-stop").is_some());
    assert!(rt.find("composer-send").is_none(), "nothing to queue yet");

    click(&mut rt, COMPOSER_KEY);
    press(&mut rt, Key::Text("And then".into()), Mods::default());
    assert!(rt.find("composer-stop").is_some(), "typing keeps Stop");
    assert!(rt.find("composer-send").is_some(), "and offers to queue the message");

    press(&mut rt, Key::Escape, Mods::default());
    assert_eq!(cancels(&rt, 1), 1, "Esc in the composer stops the turn");
    assert_eq!(rt.state.composer.text, "And then", "and keeps the draft");
    assert_eq!(rt.state.threads[0].status, ThreadStatus::Idle);

    make_busy(&mut rt, 1);
    press(&mut rt, Key::Command('.'), cmd());
    assert_eq!(cancels(&rt, 1), 2, "⌘. stops it too");

    // With nothing running, neither key asks the agent for anything.
    press(&mut rt, Key::Command('.'), cmd());
    press(&mut rt, Key::Escape, Mods::default());
    assert_eq!(cancels(&rt, 1), 2);

    // Esc with the slash-command list showing leaves the turn alone.
    rt.update(|s, _| {
        s.threads[0].commands.push(crate::thread::SlashCommand {
            name: "review".into(),
            description: String::new(),
            hint: String::new(),
        });
        s.composer = rune::TextEdit::new("/re");
    });
    make_busy(&mut rt, 1);
    assert!(rt.find("slash-commands").is_some());
    click(&mut rt, COMPOSER_KEY);
    press(&mut rt, Key::Escape, Mods::default());
    assert_eq!(cancels(&rt, 1), 2, "Esc over the slash list doesn't stop the turn");
}

#[test]
fn composer_shortcut_switches_enter_and_queues_when_steering_is_unavailable() {
    use crate::browser::COMPOSER_KEY;
    use crate::state::{FollowupBehavior, SendShortcut};
    use crate::thread::Thread;
    let mut rt = keyed_runtime();
    rt.update(|s, _| {
        s.threads.push(Thread::new(1, "Working chat".into(), None));
        s.active_thread = Some(1);
    });
    make_busy(&mut rt, 1);
    click(&mut rt, COMPOSER_KEY);
    press(&mut rt, Key::Text("default sends".into()), Mods::default());
    press(&mut rt, Key::Enter, Mods::default());
    assert_eq!(rt.state.threads[0].followups[0].text, "default sends");

    rt.update(|s, _| {
        s.settings.send_shortcut = SendShortcut::CmdEnterSends;
        s.settings.followup_behavior = FollowupBehavior::Queue;
    });
    press(&mut rt, Key::Text("keep editing".into()), Mods::default());
    press(&mut rt, Key::Enter, Mods::default());
    assert_eq!(rt.state.composer.text, "keep editing\n");
    assert_eq!(rt.state.threads[0].followups.len(), 1);
    let primary = Mods { cmd: true, ctrl: !cfg!(target_os = "macos"), ..Mods::default() };
    press(&mut rt, Key::Enter, primary);
    assert_eq!(rt.state.threads[0].followups[1].text, "keep editing", "⌘Enter does what a message usually does");
    press(&mut rt, Key::Text("the other way".into()), Mods::default());
    press(&mut rt, Key::Enter, Mods { shift: true, ..primary });
    assert_eq!(rt.state.threads[0].followups[2].text, "the other way", "the unsupported steer queues");
    assert_eq!(rt.state.settings.followup_behavior, FollowupBehavior::Queue, "the override is temporary");
    press(&mut rt, Key::Enter, primary);
    assert_eq!(rt.state.threads[0].followups.len(), 3, "an empty draft doesn't queue");
}

#[test]
fn a_working_chat_in_the_background_stops_from_its_sidebar_menu() {
    let mut rt = runtime();
    rt.update(|s, _| s.agents.fake_busy(2, "claude"));
    chats_with_menu(&mut rt, 2);
    make_busy(&mut rt, 2);
    assert_eq!(rt.state.active_thread, None, "the chat isn't the one on screen");
    click(&mut rt, "chat-menu-stop");
    assert_eq!(cancels(&rt, 2), 1);
    assert_eq!(rt.state.overlay, None);

    // An idle chat's menu has no Stop.
    let (x, y) = rt.find("thread-1").unwrap();
    rt.secondary_down(x, y);
    rt.secondary_up(x, y);
    rt.frame(0.0);
    assert!(rt.find("chat-menu-rename").is_some() && rt.find("chat-menu-stop").is_none());
}

#[test]
fn a_chats_environment_says_where_it_works_and_cannot_be_changed() {
    use crate::state::Project;
    use crate::thread::Thread;
    let mut rt = runtime();
    rt.update(|s, _| {
        agents_on(s);
        s.projects.push(Project { id: 1, name: "app".into(), path: "/tmp/molly-test-app".into() });
        s.active_project = Some(1);
        let mut t = Thread::new(1, "Worktree chat".into(), Some(1));
        t.worktree_branch = Some("molly/x-1".into());
        t.cwd = Some("/tmp/molly-worktrees/x-1".into());
        s.threads.push(t);
        let mut t = Thread::new(2, "Local chat".into(), Some(1));
        t.cwd = Some("/tmp/molly-test-app".into());
        s.threads.push(t);
        s.active_thread = Some(1);
    });
    rt.frame(0.0);
    let texts = texts_in(&rt, "composer-env");
    assert!(texts.iter().any(|t| t == "Own copy"), "{texts:?}");
    let said =
        rt.elements().into_iter().find(|e| e.key.as_deref() == Some("composer-env")).and_then(|e| e.label.clone());
    assert!(said.as_deref().is_some_and(|said| said.contains("molly/x-1")), "its branch is one point away: {said:?}");
    rt.settle_all();
    click(&mut rt, "composer-env");
    assert_eq!(rt.state.overlay, Some(Overlay::ComposerMenu(ComposerMenuKind::Environment)));
    assert!(rt.find("env-chat-current").is_some());
    for key in ["launch-own-copy", "env-proj-1"] {
        assert!(rt.find(key).is_none(), "{key} isn't offered in a chat");
    }
    assert_eq!(rt.state.env_mode, EnvMode::Local);
    assert_eq!(rt.state.active_project, Some(1));
    click(&mut rt, "composer-menu-scrim");

    rt.update(|s, _| s.active_thread = Some(2));
    rt.frame(0.0);
    // A local chat's folder is its project, which the header names: the box leaves it to the plus.
    assert!(rt.find("composer-env").is_none());
    click(&mut rt, "composer-add");
    let texts = texts_in(&rt, "composer-env");
    assert!(texts.iter().any(|t| t == "molly-test-app"), "{texts:?}");
    press(&mut rt, Key::Escape, Mods::default());

    // A worktree still being made reads Own copy on the trigger and in the menu alike.
    rt.update(|s, _| s.threads[1].preparing = Some("Making its own copy".into()));
    rt.frame(0.0);
    assert!(texts_in(&rt, "composer-env").iter().any(|t| t == "Own copy"));
    click(&mut rt, "composer-env");
    let menu = texts_in(&rt, "env-chat-current");
    assert!(menu.iter().any(|t| t == "Own copy") && menu.iter().any(|t| t == "Making its own copy"), "{menu:?}");
    click(&mut rt, "composer-menu-scrim");
    rt.update(|s, _| s.threads[1].preparing = None);
    rt.frame(0.0);

    // Its next action is a new chat, where the choice is back.
    click(&mut rt, "composer-add");
    click(&mut rt, "composer-env");
    // A moment passes: any sooner it could be the second of a double press.
    rt.update(|s, _| s.pressed = Default::default());
    rt.frame(0.0);
    click(&mut rt, "env-new-chat");
    assert_eq!(rt.state.active_thread, None);
    assert!(rt.find("launch-own-copy").is_some());
}

#[test]
fn a_composer_environment_pick_lasts_for_one_new_chat() {
    let mut rt = keyed_runtime();
    assert_eq!(rt.state.settings.default_env, EnvMode::Local);
    rt.update(|s, _| {
        agents_on(s);
        s.defer_jobs();
        s.projects.push(crate::state::Project { id: 1, name: "Client".into(), path: "/missing-client".into() });
        s.active_project = Some(1);
    });
    rt.frame(0.0);
    click(&mut rt, "launch-own-copy");
    assert_eq!(rt.state.env_mode, EnvMode::Worktree);
    rt.update(|s, _| {
        s.composer.text = "Try it".into();
        s.send_composer();
    });
    rt.frame(0.0);
    assert_eq!(rt.state.threads.len(), 1);
    press(&mut rt, Key::Command('n'), cmd());
    assert_eq!(rt.state.env_mode, EnvMode::Local, "the next chat starts where Settings says");

    // A pick left on the new-chat composer doesn't outlive it either.
    rt.update(|s, _| s.env_mode = EnvMode::Worktree);
    press(&mut rt, Key::Command('n'), cmd());
    assert_eq!(rt.state.env_mode, EnvMode::Local);

    rt.update(|s, _| s.settings.default_env = EnvMode::Worktree);
    press(&mut rt, Key::Command('n'), cmd());
    assert_eq!(rt.state.env_mode, EnvMode::Worktree);
}

#[test]
fn the_composer_takes_the_keyboard_after_new_chat_a_chat_switch_and_its_menus() {
    use crate::thread::Thread;
    let mut rt = polled_runtime();

    press(&mut rt, Key::Command('n'), cmd());
    assert!(composer_focused(&mut rt), "⌘N");

    turn_on(&mut rt.state.providers[0]);
    rt.invalidate();
    rt.frame(0.0);
    click(&mut rt, "composer-model");
    assert!(!composer_focused(&mut rt));
    click(&mut rt, "model-pick-claude-opus-5-5");
    assert_eq!(rt.state.overlay, None);
    assert!(composer_focused(&mut rt), "after picking a model");

    click(&mut rt, "composer-add");
    click(&mut rt, "add-plan");
    click(&mut rt, "launch-project");
    press(&mut rt, Key::Escape, Mods::default());
    assert_eq!(rt.state.overlay, None);
    assert!(composer_focused(&mut rt), "after Esc closes a composer menu");

    rt.update(|s, _| {
        s.threads.push(Thread::new(1, "First".into(), None));
        s.threads.push(Thread::new(2, "Second".into(), None));
    });
    for _ in 0..30 {
        rt.frame(1.0 / 60.0);
    }
    click(&mut rt, "thread-2");
    assert_eq!(rt.state.active_thread, Some(2));
    assert!(composer_focused(&mut rt), "after opening a chat from the sidebar");

    // ⌘L from the Files tab.
    click(&mut rt, "rail-toggle");
    for _ in 0..40 {
        rt.frame(1.0 / 60.0);
    }
    click(&mut rt, "rail-tab-files");
    assert_eq!(rt.state.rail_tab, RailTab::Files);
    assert!(!composer_focused(&mut rt));
    press(&mut rt, Key::Command('l'), cmd());
    assert!(composer_focused(&mut rt), "⌘L");
}

/// While an agent's own sign-in runs, its card says Molly is waiting on it and offers Cancel;
/// Cancel brings the agent's sign-ins back to try again.
#[test]
fn a_sign_in_under_way_shows_the_wait_and_can_be_cancelled() {
    use crate::thread::{AuthMethod, Item, Thread};
    let mut s = hermetic();
    let mut t = Thread::new(1, "hello".into(), None);
    t.provider = "antigravity".into();
    t.push(Item::User { text: "hello".into(), attachments: Vec::new(), context: Vec::new(), checkpoint: None });
    let method = |id: &str, name: &str| AuthMethod {
        id: id.into(),
        name: name.into(),
        description: String::new(),
        terminal: None,
    };
    t.push(Item::SignIn {
        provider: "antigravity".into(),
        methods: vec![method("oauth-personal", "Log in with Google"), method("gemini-api-key", "Gemini API key")],
        done: false,
    });
    t.signing_in = Some("Log in with Google".into());
    s.threads.push(t);
    s.active_thread = Some(1);
    let mut rt = Runtime::new(s, view, (1240.0, 780.0), Env::new(false, 1.0));
    rt.frame(0.0);

    assert!(rt.find("sign-in-1").is_some(), "the line says Molly is waiting");
    assert!(rt.find("sign-in-1-oauth-personal").is_none(), "no second sign-in while one runs");
    assert!(rt.find("sign-in-1-cancel").is_none(), "giving up waits under the arrow");
    click(&mut rt, "sign-in-1");
    click(&mut rt, "sign-in-1-again");
    assert_eq!(rt.state.threads[0].signing_in.as_deref(), Some("Log in with Google"), "it still waits");
    click(&mut rt, "sign-in-1-cancel");
    assert_eq!(rt.state.threads[0].signing_in, None);
    assert!(rt.state.agents.sent.borrow().iter().any(|(id, cmd)| *id == 1 && cmd == "CancelSignIn"));
    rt.invalidate();
    rt.frame(0.0);
    assert!(rt.find("sign-in-1-cancel").is_none());
    assert!(rt.find("sign-in-1-oauth-personal").is_some(), "the sign-ins are back to try again");
}

/// Code blocks and messages copy: the fence's own source, the user's words, the whole reply.
#[test]
fn code_blocks_and_messages_copy_what_they_show() {
    let mut s = hermetic();
    crate::scene_timeline(&mut s);
    let mut rt = Runtime::new(s, view, (1240.0, 780.0), Env::new(false, 1.0));
    rt.frame(0.0);
    click(&mut rt, "msg-2-code-0-copy");
    assert_eq!(rt.state.pending_copy.as_deref().map(str::trim_end), Some("let body = retry(3, || get(url))?;"));
    let chat = rt.state.active_thread.unwrap();
    assert!(
        rt.state.morphs.answered(&format!("{chat}/msg-2-code-0-copy"))
            && !rt.state.morphs.answered(&format!("{chat}/msg-2-copy")),
        "only the key that was pressed answers"
    );
    assert!(rt.state.toast.is_none());
    // The first message is above the fold.
    rt.update(|_, tx| tx.scroll_to(crate::pages::chat::timeline_key(1), 0.0, 0.0));
    for _ in 0..60 {
        rt.frame(1.0 / 60.0);
    }
    click(&mut rt, "msg-0-copy");
    assert_eq!(rt.state.pending_copy.as_deref(), Some("Add a retry with backoff to `fetch_json` and run the tests."));
    click(&mut rt, "msg-2-copy");
    assert!(
        rt.state
            .pending_copy
            .as_deref()
            .is_some_and(|c| c.starts_with("I'll read the helper first") && c.ends_with("```"))
    );
}

/// A reply spread over several Assistant items copies as one, from under its last item; a turn
/// still running has no Copy message yet.
#[test]
fn copy_message_sits_under_a_finished_reply() {
    use crate::thread::{Item, Thread, ThreadStatus, ToolState};
    let mut s = hermetic();
    let mut t = Thread::new(1, "hi".into(), None);
    t.push(Item::User { text: "hi".into(), attachments: Vec::new(), context: Vec::new(), checkpoint: None });
    t.push(Item::Assistant { text: "First part.".into() });
    t.push(Item::Tool {
        id: "a".into(),
        name: "Read".into(),
        summary: "a.rs".into(),
        state: ToolState::Done,
        output: String::new(),
        diffs: Vec::new(),
        steps: Vec::new(),
    });
    t.push(Item::Assistant { text: "Second part.".into() });
    t.push(Item::User { text: "more".into(), attachments: Vec::new(), context: Vec::new(), checkpoint: None });
    t.push(Item::Assistant { text: "Working on it".into() });
    t.status = ThreadStatus::Working;
    s.threads.push(t);
    s.active_thread = Some(1);
    let mut rt = Runtime::new(s, view, (1240.0, 780.0), Env::new(false, 1.0));
    rt.frame(0.0);
    assert!(rt.find("msg-1-copy").is_none(), "only the reply's last item carries it");
    assert!(rt.find("msg-5-copy").is_none(), "the running turn has none yet");
    let item = rect_of(&rt, "item-1-3");
    let copy = rect_of(&rt, "msg-3-copy");
    assert!(
        copy[0] >= item[0] - 10.0 && copy[0] + copy[2] < item[0] + item[2] * 0.5,
        "actions stay left-aligned under the reply even on wide windows (item={item:?}, copy={copy:?})"
    );
    assert!(
        copy[1] + copy[3] >= item[1] + item[3] - 1.0,
        "actions sit at the bottom under the reply (item={item:?}, copy={copy:?})"
    );
    click(&mut rt, "msg-3-copy");
    assert_eq!(rt.state.pending_copy.as_deref(), Some("First part.\n\nSecond part."));
}

/// An answer finished below the page is said on the key that leads there, and it leads to where the
/// answer starts. One that was already on the page, or that isn't there, is never called new.
#[test]
fn an_answer_finished_out_of_view_is_said_and_opens_at_its_start() {
    use crate::thread::{Item, Thread, ThreadStatus};
    let user =
        |text: &str| Item::User { text: text.into(), attachments: Vec::new(), context: Vec::new(), checkpoint: None };
    let settle = |rt: &mut Runtime<Molly>| {
        for _ in 0..60 {
            rt.frame(1.0 / 60.0);
        }
    };
    let key = crate::pages::chat::timeline_key(1);
    let working = || {
        let mut s = hermetic();
        let mut t = Thread::new(1, "long".into(), None);
        for n in 0..12 {
            t.push(user(&format!("question {n}")));
            t.push(Item::Assistant { text: "A line of the answer.\n\n".repeat(6) });
        }
        t.push(user("the last question"));
        t.status = ThreadStatus::Working;
        t.streaming.push_str("It begins");
        s.threads.push(t);
        s.active_thread = Some(1);
        let mut rt = Runtime::new(s, view, (1240.0, 780.0), Env::new(false, 1.0));
        settle(&mut rt);
        rt.update(|_, tx| tx.scroll_to(&key, 0.0, 0.0));
        settle(&mut rt);
        assert!(
            rt.find("jump-to-latest").is_some() && rt.find("jump-to-answer").is_none(),
            "nothing is new while it works"
        );
        rt
    };
    let finish = |rt: &mut Runtime<Molly>, last: Item| {
        rt.update(|s, _| {
            let t = &mut s.threads[0];
            t.streaming.clear();
            t.push(last);
            t.settle_turn();
            t.status = ThreadStatus::Idle;
        });
        settle(rt);
    };

    // A long answer: your message is at the top of the page, and the way to its end is an arrow.
    let mut rt = working();
    finish(&mut rt, Item::Assistant { text: "A line of the answer.\n\n".repeat(60) });
    assert!(rt.find("jump-to-answer").is_some() && rt.find("jump-to-latest").is_none());
    // Its words don't fit beside the chat, where the arrow goes in a wide window.
    rt.set_viewport((1700.0, 780.0), 1.0);
    settle(&mut rt);
    let ([x, _, w, _], [box_x, _, box_w, _]) = (rect_of(&rt, "jump-to-answer"), rect_of(&rt, "composer"));
    assert!(x >= box_x && x + w <= box_x + box_w, "{x}..{} in {box_x}..{}", x + w, box_x + box_w);
    // A double press goes no further: the second finds no arrow in the key's place.
    let (x, y) = rt.find("jump-to-answer").unwrap();
    click(&mut rt, "jump-to-answer");
    for _ in 0..12 {
        rt.frame(1.0 / 60.0);
        rt.update(|s, tx| {
            crate::second_press::tick(s, tx);
        });
    }
    assert!(rt.find("jump-to-latest").is_some());
    rt.pointer_down(x, y);
    rt.pointer_up(x, y);
    settle(&mut rt);
    let [_, top, _, height] = rect_of(&rt, &key);
    let [_, y, _, _] = rect_of(&rt, "item-1-24");
    assert!(y >= top && y < top + height / 4.0, "{y} in {top} + {height}");
    assert!(rt.find("jump-to-answer").is_none() && rt.find("jump-to-latest").is_some());
    // It was read, so further up it isn't new again.
    rt.update(|_, tx| tx.scroll_to(&key, 0.0, 0.0));
    settle(&mut rt);
    assert!(rt.find("jump-to-answer").is_none() && rt.find("jump-to-latest").is_some());

    // A short one ends the chat, so there's nowhere further to go.
    let mut rt = working();
    finish(&mut rt, Item::Assistant { text: "Done.".into() });
    click(&mut rt, "jump-to-answer");
    settle(&mut rt);
    assert!(rt.find("jump-to-answer").is_none() && rt.find("jump-to-latest").is_none());

    // Reached by scrolling, it has been seen as well.
    let mut rt = working();
    finish(&mut rt, Item::Assistant { text: "A line of the answer.\n\n".repeat(60) });
    rt.update(|s, tx| super::pages::chat::scroll_to_latest(s, 1, tx));
    settle(&mut rt);
    rt.update(|_, tx| tx.scroll_to(&key, 0.0, 0.0));
    settle(&mut rt);
    assert!(rt.find("jump-to-answer").is_none() && rt.find("jump-to-latest").is_some());

    // A turn that ended without an answer has none to show.
    let mut rt = working();
    finish(&mut rt, Item::Notice { text: "The connection was lost.".into(), error: true, action: None });
    assert!(rt.find("jump-to-answer").is_none() && rt.find("jump-to-latest").is_some());
}

/// Scrolled up, the chat offers Jump to latest; it takes the chat back down and goes away, and
/// sending a message while scrolled up lands at the end too.
#[test]
fn jump_to_latest_shows_while_scrolled_up_and_sending_scrolls_down() {
    use crate::thread::{Item, Thread};
    let mut s = hermetic();
    agents_on(&mut s);
    let mut t = Thread::new(1, "long".into(), None);
    for n in 0..100 {
        t.push(Item::User {
            text: format!("question {n}"),
            attachments: Vec::new(),
            context: Vec::new(),
            checkpoint: None,
        });
        t.push(Item::Assistant { text: format!("answer {n}") });
    }
    s.threads.push(t);
    s.active_thread = Some(1);
    let mut rt = Runtime::new(s, view, (1240.0, 780.0), Env::new(false, 1.0));
    let settle = |rt: &mut Runtime<Molly>| {
        for _ in 0..60 {
            rt.frame(1.0 / 60.0);
        }
    };
    settle(&mut rt);
    let key = crate::pages::chat::timeline_key(1);
    let bottom = rt.scroll_offset_f64(&key).expect("the transcript scrolls").1;
    assert!(bottom > 1000.0, "{bottom}");
    assert!(rt.find("jump-to-latest").is_none(), "at the end, no jump");

    rt.update(|_, tx| tx.scroll_to(&key, 0.0, 0.0));
    settle(&mut rt);
    assert_eq!(rt.state.timeline_scrolled_up, Some(1));
    assert!(rt.find("jump-to-latest").is_some());
    let ([jump, ..], [x, _, w, _]) = (rect_of(&rt, "jump-to-latest"), rect_of(&rt, "composer-surface"));
    assert!(jump > x + w, "beside the words, not over them: {jump} after {x} + {w}");
    rt.update(|s, _| s.notify("This notification wraps to several lines. ".repeat(5)));
    settle(&mut rt);
    let [_, y, _, h] = rect_of(&rt, "jump-to-latest");
    let [_, top, _, height] = rect_of(&rt, "chat-news");
    assert!(height > 40.0 && y + h < top, "{y} + {h} before {top} (height {height})");
    click(&mut rt, "jump-to-latest");
    rt.update(|s, _| s.toast = None);
    assert!(rt.find("jump-to-latest").is_none(), "it goes once pressed");
    settle(&mut rt);
    // Measured rows replace height estimates while scrolling. Check the visible tail,
    // not the original estimate of the total scroll distance.
    let at_end = |rt: &Runtime<Molly>, item| {
        let [_, top, _, height] = rect_of(rt, &key);
        let [_, y, _, h] = rect_of(rt, &format!("item-1-{item}"));
        assert!(y >= top && y + h <= top + height + 1.0, "row {item} at {y} + {h}, viewport {top} + {height}");
    };
    at_end(&rt, 199);
    assert!(rt.find("jump-to-latest").is_none());

    rt.update(|_, tx| tx.scroll_to(&key, 0.0, 0.0));
    settle(&mut rt);
    assert!(rt.find("jump-to-latest").is_some());
    rt.state.composer.text = "one more".into();
    rt.invalidate();
    rt.frame(0.0);
    click(&mut rt, "composer-send");
    settle(&mut rt);
    at_end(&rt, 200);
    assert!(rt.find("jump-to-latest").is_none());
}

/// A file link in a reply opens the file in the Files tab at its line; one to a missing file
/// says so.
#[test]
fn file_links_in_replies_open_in_the_files_tab() {
    use crate::thread::{Item, Thread};
    let dir = std::env::temp_dir().join(format!("molly-file-links-{}", std::process::id()));
    std::fs::create_dir_all(dir.join("src")).unwrap();
    let body: String = (1..=300).map(|n| format!("line {n}\n")).collect();
    std::fs::write(dir.join("src/a.rs"), body).unwrap();
    let mut s = hermetic();
    s.projects.push(crate::state::Project { id: 1, name: "links".into(), path: dir.to_string_lossy().into_owned() });
    s.select_project(Some(1));
    let mut t = Thread::new(1, "links".into(), Some(1));
    t.push(Item::User { text: "where?".into(), attachments: Vec::new(), context: Vec::new(), checkpoint: None });
    t.push(Item::Assistant { text: "It's in [src/a.rs:250](src/a.rs:250), not [gone.rs](gone.rs).".into() });
    s.threads.push(t);
    s.active_thread = Some(1);
    let mut rt = Runtime::new(s, view, (1240.0, 780.0), Env::new(false, 1.0));
    rt.frame(0.0);

    click(&mut rt, "src/a.rs:250");
    assert!(rt.state.rail.is_open());
    assert_eq!(rt.state.rail_tab, RailTab::Files);
    let p = rt.state.rail_preview.as_ref().expect("the file opens");
    assert_eq!(std::path::Path::new(&p.path), dir.join("src/a.rs"));
    assert_eq!(p.line, Some(250));
    let at = p.edit.range().0;
    assert_eq!(&p.edit.text[at..at + 8], "line 250", "the caret starts on the linked line");
    for _ in 0..10 {
        rt.update(|s, tx| s.reveal_rail_line(tx));
        rt.frame(1.0 / 60.0);
    }
    let lit = rt
        .elements()
        .iter()
        .find(|e| e.key.as_deref().is_some_and(|k| k.starts_with("df0.") && k.ends_with("250")))
        .map(|e| e.rect)
        .expect("the linked line is on screen");
    assert!(lit[1] > 0.0 && lit[1] + lit[3] < 780.0, "the linked line is scrolled into view: {lit:?}");

    click(&mut rt, "gone.rs");
    assert_eq!(rt.state.toast.as_ref().map(|t| t.message.as_str()), Some("That file isn't in this chat's folder"));
    let _ = std::fs::remove_dir_all(&dir);
}

/// ⌘/ opens Settings › Shortcuts with its search ready, and gives back what was there before.
#[test]
fn shortcuts_open_in_settings_and_go_back_to_where_they_were_asked_for() {
    use crate::shortcuts::SHORTCUTS;
    let row_of =
        |keys: &str, group: &str| SHORTCUTS.iter().position(|s| s.group == group && s.keys.contains(&keys)).unwrap();
    let shows = |rt: &Runtime<Molly>, keys: &str, group: &str| {
        rt.find(&format!("settings-shortcut-{}", row_of(keys, group))).is_some()
    };
    let page = Route::Settings(SettingsSection::Shortcuts);
    let mut rt = polled_runtime();
    let ask = |rt: &mut Runtime<Molly>| {
        press(rt, Key::Command('/'), cmd());
        rt.frame(0.0);
        rt.frame(0.0);
    };
    rt.update(|s, _| {
        s.sidebar.toggle();
        s.focus_composer_soon();
    });
    rt.frame(0.0);
    assert!(composer_focused(&mut rt) && !rt.state.sidebar.is_open());
    ask(&mut rt);
    assert_eq!(rt.state.route, page);
    for (i, _) in SHORTCUTS.iter().enumerate() {
        assert!(rt.find(&format!("settings-shortcut-{i}")).is_some(), "row {i}");
    }
    press(&mut rt, Key::Text("terminal".into()), Mods::default());
    assert!(["⌘T", "⌘W", "⇧⌘["].into_iter().all(|keys| shows(&rt, keys, "Terminal")) && !shows(&rt, "⌘K", "App"));
    press(&mut rt, Key::Text("zzz".into()), Mods::default());
    click(&mut rt, "settings-shortcuts-clear");
    assert_eq!(rt.state.settings_shortcuts_query.text, "");
    for back in [Key::Escape, Key::Command('/')] {
        let mods = if back == Key::Escape { Mods::default() } else { cmd() };
        press(&mut rt, back.clone(), mods);
        rt.frame(0.0);
        assert_eq!(rt.state.route, Route::Chat, "{back:?}");
        assert!(
            composer_focused(&mut rt) && !rt.state.sidebar.is_open(),
            "{back:?} gives back the message box and the sidebar as it was"
        );
        ask(&mut rt);
    }
    // Asked for from another page of Settings, it goes back to that one.
    rt.update(|s, _| s.open_settings(SettingsSection::Chats));
    rt.frame(0.0);
    ask(&mut rt);
    press(&mut rt, Key::Escape, Mods::default());
    assert_eq!(rt.state.route, Route::Settings(SettingsSection::Chats));
    // Opened as a page, Esc leaves Settings as it does from any other.
    rt.update(|s, _| s.open_settings(SettingsSection::Shortcuts));
    rt.frame(0.0);
    press(&mut rt, Key::Escape, Mods::default());
    assert_eq!(rt.state.route, Route::Chat);
}

/// Where `key` is drawn this frame, `[x, y, w, h]`.
pub(crate) fn rect_of(rt: &Runtime<Molly>, key: &str) -> [f32; 4] {
    rt.elements()
        .into_iter()
        .find(|e| e.key.as_deref() == Some(key) && !e.exiting)
        .unwrap_or_else(|| panic!("{key} is drawn"))
        .rect
}

fn minimum_window(s: Molly) -> Runtime<Molly> {
    let mut rt = Runtime::new(s, view, (560.0, 480.0), Env::new(false, 1.0));
    rt.set_system_reduced_motion(true);
    rt.frame(0.0);
    rt.frame(0.0);
    rt
}

#[test]
fn minimum_window_worktree_picker_stays_reachable() {
    let mut s = hermetic();
    agents_on(&mut s);
    s.projects.push(crate::state::Project { id: 1, name: "Project With Spaces".into(), path: ".".into() });
    s.active_project = Some(1);
    s.env_mode = EnvMode::Worktree;
    let mut rt = minimum_window(s);
    let [x, _, w, h] = rect_of(&rt, "launch-project");
    assert!(w >= 24.0 && h >= 24.0 && x + w <= 552.0, "{x} {w} {h}");
    click(&mut rt, "launch-project");
    assert_eq!(rt.state.overlay, Some(Overlay::ComposerMenu(ComposerMenuKind::Environment)));
}

#[test]
fn minimum_window_chat_menu_keeps_clear_of_window_controls() {
    let mut s = hermetic();
    s.projects.push(crate::state::Project { id: 1, name: "Project".into(), path: ".".into() });
    let mut thread = crate::thread::Thread::new(1, "Review changes".into(), Some(1));
    thread.cwd = Some(".".into());
    thread.push(crate::thread::Item::Assistant { text: "Fixture reply.".into() });
    s.threads.push(thread);
    s.active_project = Some(1);
    let mut rt = minimum_window(s);
    click(&mut rt, "sidebar-toggle");
    rt.update(|_, tx| tx.focus("thread-1", true));
    rt.frame(0.0);
    press(&mut rt, Key::Function(10), Mods { shift: true, ..Mods::default() });
    assert_eq!(rt.state.overlay, Some(Overlay::RowMenu(crate::row_actions::RowTarget::Chat(1))));
    rt.update(|s, _| s.menu_at = (s.menu_at.0, 0.0));
    rt.frame(0.0);
    let [x, y, _, _] = rect_of(&rt, "chat-menu-rename");
    assert!(
        y >= crate::theme::GUTTER + crate::theme::PANE_HEADER_H,
        "Rename at {x}, {y}; anchor {:?}",
        rt.state.menu_at
    );
}

#[test]
fn minimum_window_pasted_github_link_leaves_both_buttons_visible() {
    let mut s = hermetic();
    s.threads.push(crate::thread::Thread::new(1, "Review changes".into(), None));
    s.active_thread = Some(1);
    s.linking = true;
    s.link_input = rune::TextEdit::new("https://github.com/audit-scratch/demo/issues/21");
    let rt = minimum_window(s);
    let [x, _, w, _] = rect_of(&rt, "chat-link-row");
    for key in ["chat-link-ok", "chat-link-cancel"] {
        let [bx, _, bw, bh] = rect_of(&rt, key);
        assert!(bw >= 24.0 && bh >= 24.0 && bx + bw <= x + w + 0.1, "{key}: {bx} {bw} {bh} / {x} {w}");
    }
}

#[cfg(target_os = "linux")]
#[test]
fn minimum_window_advanced_workspace_path_does_not_overflow_its_column() {
    let mut s = hermetic();
    let path = std::env::temp_dir().join("molly-".to_owned() + &"q".repeat(120));
    let displayed_path = path.to_string_lossy().into_owned();
    let (store, _) = crate::store::Store::open_at(path);
    s.store = Some(store);
    s.open_settings(SettingsSection::General);
    s.settings_rest = true;
    let mut rt = minimum_window(s);
    rt.update(|_, tx| tx.scroll_into_view("advanced-reveal-storage"));
    rt.frame(0.0);
    // The row says where it is under its name, and to a screen reader on its button.
    let reveal = rt.elements().into_iter().find(|e| e.key.as_deref() == Some("advanced-reveal-storage")).unwrap();
    assert_eq!(reveal.description.as_deref(), Some(displayed_path.as_str()));
    let path = rt
        .elements()
        .into_iter()
        .find(|e| e.text.as_deref() == Some(displayed_path.as_str()))
        .expect("the path is in view")
        .rect;
    assert!(
        path[0] >= reveal.rect[0] && path[0] + path[2] <= reveal.rect[0] + reveal.rect[2],
        "the unbroken path stays in its row: {path:?}"
    );
    assert!(path[3] > 30.0, "the unbroken path must wrap: {path:?}");
    snap_window(&mut rt, "workspace-path");
}

#[test]
#[cfg(target_os = "linux")]
fn minimum_window_paired_host_path_keeps_clear_of_its_actions() {
    use crate::hosts::{Endpoint, HostAccess, PairedHost};
    let mut s = hermetic();
    let folder = format!("/scratch/{}/Répo space", "q".repeat(100));
    s.hosts.push(PairedHost {
        id: "fixture".into(),
        name: "Scratch host".into(),
        address: "/scratch/host.sock".into(),
        access: HostAccess::Approval,
        endpoint: Some(Endpoint { key: "fixture".into(), provider: "claude".into(), folder: folder.clone() }),
    });
    s.open_settings(SettingsSection::Providers);
    let mut rt = minimum_window(s);
    rt.update(|_, tx| tx.scroll_into_view("host-forget-0"));
    rt.frame(0.0);
    let detail = rt
        .elements()
        .into_iter()
        .find(|e| e.text.as_deref().is_some_and(|text| text.contains(&folder)))
        .expect("host details")
        .rect;
    assert!(detail[3] > 50.0, "the unbroken path must wrap: {detail:?}");
    snap_window(&mut rt, "paired-host-path");
    for key in ["host-chat-0", "host-forget-0"] {
        let [x, y, _, _] = rect_of(&rt, key);
        assert!(
            detail[0] + detail[2] <= x || detail[1] + detail[3] <= y,
            "{key} at {x}, {y} overlaps the host details {detail:?}"
        );
    }
}

#[test]
fn provider_account_rename_fits_in_minimum_settings() {
    let mut s = hermetic();
    s.open_settings(SettingsSection::Providers);
    s.settings.provider_accounts.insert(
        "claude".into(),
        vec![crate::state::Account { id: "claude-work".into(), label: "Work".into(), dir: "work".into() }],
    );
    s.begin_account_rename("claude-work", "Work");
    let rt = minimum_window(s);
    let label = rt.elements().into_iter().find(|e| e.text.as_deref() == Some("Account name")).unwrap().rect;
    let field = rect_of(&rt, "account-name-claude");
    let save = rect_of(&rt, "account-name-save-claude");
    let column = rect_of(&rt, "settings-scroll-Agents");
    assert!(label[2] > 0.0 && label[1] + label[3] <= field[1], "label {label:?}, field {field:?}");
    assert!(field[2] >= save[2] && field[0] + field[2] <= save[0], "field {field:?}, Save {save:?}");
    assert!(
        save[0] + save[2] <= column[0] + column[2] - crate::theme::SETTINGS_GAP,
        "Save {save:?}, column {column:?}"
    );
}

#[test]
fn minimum_window_masked_provider_name_does_not_overlap_actions() {
    let mut s = hermetic();
    s.open_settings(SettingsSection::Providers);
    s.settings.provider_env.insert("claude".into(), vec![("MOLLY_FIXTURE_VALUE".into(), "fixture-only".into())]);
    let rt = minimum_window(s);
    let name = rt.elements().into_iter().find(|e| e.text.as_deref() == Some("MOLLY_FIXTURE_VALUE")).unwrap().rect;
    for key in ["env-show-claude-0", "env-copy-claude-0", "env-remove-claude-0"] {
        let [x, y, w, h] = rect_of(&rt, key);
        assert!(w >= 24.0 && h >= 24.0);
        assert!(name[1] + name[3] <= y, "{key} at {x}, {y} crowds the variable name {name:?}");
    }
}

#[test]
fn minimum_window_folded_changes_can_be_opened_with_tab_and_space() {
    let mut s = hermetic();
    crate::scene_changes(&mut s);
    s.rail_diffs.set_collapsed(0, true);
    let mut rt = minimum_window(s);
    for _ in 0..60 {
        press(&mut rt, Key::Tab, Mods::default());
        if rt.presented_focus_key() == Some("toggle") {
            break;
        }
    }
    assert_eq!(rt.presented_focus_key(), Some("toggle"));
    press(&mut rt, Key::Text(" ".into()), Mods::default());
    assert!(!rt.state.rail_diffs.collapsed(0));
}

#[test]
fn minimum_window_merge_when_ready_stays_inside_the_pr() {
    let mut s = hermetic();
    crate::pr_detail::scene(&mut s);
    s.pr_detail.cache.get_mut(&("/fixture/rocket".into(), 412)).unwrap().as_mut().unwrap().mergeable =
        crate::pr_detail::Mergeable::Unknown;
    let rt = minimum_window(s);
    let [x, _, w, _] = rect_of(&rt, "pr-merge-status");
    let [bx, _, bw, bh] = rect_of(&rt, "pr-merge");
    assert!(bw >= 24.0 && bh >= 24.0 && bx + bw <= x + w + 0.1, "{bx} {bw} {bh} / {x} {w}");
}

#[test]
fn minimum_window_commit_failure_toast_is_not_behind_the_floating_rail() {
    let mut s = hermetic();
    crate::scene_changes(&mut s);
    s.threads.push(crate::thread::Thread::new(1, "Review changes".into(), s.active_project));
    s.active_thread = Some(1);
    s.notify("Commit failed. The fixture rejected the commit.");
    let mut rt = minimum_window(s);
    let [x, _, w, _] = rect_of(&rt, "rail-sheet");
    let [tx, _, tw, _] = rect_of(&rt, "molly-toast");
    assert!(tx >= x && tx + tw <= x + w + 0.1, "toast {tx} {tw} is behind rail {x} {w}");
    click(&mut rt, "toast-dismiss");
    assert!(rt.state.toast.is_none());
}

#[test]
fn minimum_window_long_project_notice_wraps_on_the_box() {
    let mut s = hermetic();
    s.notify(format!("Opened Long-{}", "0".repeat(180)));
    let rt = minimum_window(s);
    let ([_, y, _, height], [_, top, _, _]) = (rect_of(&rt, "chat-news"), rect_of(&rt, "composer-surface"));
    assert!(height > 40.0 && y + height <= top + 1.0, "the long folder name must wrap, clear of the box: {height}");
}

/// Under Reduce Motion a switch's knob is at its end in the frame that moves it; otherwise it
/// springs there.
#[test]
fn switches_honour_reduce_motion() {
    for reduced in [false, true] {
        let mut rt = runtime();
        rt.set_system_reduced_motion(reduced);
        rt.update(|s, _| s.open_settings(SettingsSection::Chats));
        rt.settle_all();
        rt.frame(1.0 / 60.0);
        click(&mut rt, "chats-del");
        // The knob sits 2pt into the 32pt track, or 16pt once on. The track ends 12pt inside the row's fill.
        let [left, _, width, _] = rect_of(&rt, "chats-del");
        let end = left + width - 12.0 - 32.0 + if rt.state.settings.confirm_delete { 16.0 } else { 2.0 };
        let knob = rect_of(&rt, "chats-del-knob")[0];
        assert_eq!((knob - end).abs() < 0.5, reduced, "reduced motion {reduced}: knob at {knob}, end {end}");
    }
}

/// A new theme opens out of the tile that chose it: the old one stays as a picture until the hole
/// has covered the window, and Reduce Motion, or a choice that looks the same, just switches.
#[test]
fn a_new_theme_opens_out_of_its_tile_and_leaves_nothing_behind() {
    for reduced in [false, true] {
        let mut rt = runtime();
        rt.set_system_reduced_motion(reduced);
        rt.update(|s, _| s.open_settings(SettingsSection::Appearance));
        rt.settle_all();
        let mut now = 1.0;
        let mut step = |rt: &mut Runtime<Molly>| {
            now += 1.0 / 60.0;
            rt.update(|s, tx| {
                s.tick_theme_reveal(now, tx);
                s.land_test_picture(tx);
            });
            rt.frame(1.0 / 60.0);
        };
        step(&mut rt);
        click(&mut rt, "theme-light");
        assert_eq!(rt.state.settings.color_mode, ColorMode::Light, "already light: nothing to open");
        assert!(rt.find("theme-reveal").is_none());

        click(&mut rt, "theme-dark");
        let mut covered = 0;
        for _ in 0..90 {
            step(&mut rt);
            covered += usize::from(rt.find("theme-reveal").is_some());
        }
        assert_eq!(rt.state.settings.color_mode, ColorMode::Dark);
        assert_eq!(covered > 0, !reduced, "reduced motion {reduced}: the picture showed for {covered} frames");
        assert!(rt.find("theme-reveal").is_none(), "the picture is dropped");
    }
}

/// Every mode has its name under it, and choosing one moves only the tick.
#[test]
fn choosing_a_theme_moves_a_tick_and_no_name() {
    let mut rt = runtime();
    rt.update(|s, _| s.open_settings(SettingsSection::Appearance));
    rt.settle_all();
    rt.frame(0.0);
    let names = |rt: &Runtime<Molly>| {
        ["System", "Light", "Dark"].map(|name| {
            rt.elements()
                .into_iter()
                .find(|e| e.text.as_deref() == Some(name) && e.path.contains("seg-color-mode"))
                .unwrap_or_else(|| panic!("{name}"))
                .rect
        })
    };
    let before = names(&rt);
    for (key, mode) in
        [("theme-light", ColorMode::Light), ("theme-dark", ColorMode::Dark), ("theme-system", ColorMode::System)]
    {
        click(&mut rt, key);
        assert_eq!(rt.state.settings.color_mode, mode);
        rt.settle_all();
        rt.frame(0.0);
        assert_eq!(names(&rt), before, "{key}");
    }
}

/// A screen reader says a name for every button in the windows that open over Molly, and the window
/// around them, which closes them with a press, is none.
#[test]
fn every_button_in_a_window_over_molly_has_a_name() {
    fn nameless(n: &serde_json::Value, found: &mut Vec<String>) {
        if matches!(n["role"].as_str(), Some("button" | "default-button"))
            && n["name"].as_str().is_none_or(|name| name.trim().is_empty())
        {
            found.push(n["key"].to_string());
        }
        for c in n["children"].as_array().into_iter().flatten() {
            nameless(c, found);
        }
    }
    let mut rt = runtime();
    rt.set_system_reduced_motion(true);
    for open in [Overlay::CommandPalette, Overlay::ConfirmQuit, Overlay::Workflows, Overlay::Agents { send: false }] {
        rt.update(|s, _| s.overlay = Some(open));
        rt.frame(0.1);
        let mut found = Vec::new();
        nameless(&rt.accessibility_json(), &mut found);
        assert!(found.is_empty(), "{open:?}: {found:?}");
    }
}

/// Every switch, segmented control and dialog has a name a person would say, not its key.
#[test]
fn switches_choices_and_dialogs_have_human_names() {
    let mut rt = runtime();
    rt.update(|s, _| {
        let mut t = crate::thread::Thread::new(1, "Plan the trip".into(), None);
        t.push(crate::thread::Item::Assistant { text: "Sure.".into() });
        s.threads.push(t);
        s.settings.confirm_delete = true;
    });
    let check = |rt: &Runtime<Molly>, screen: &str, want: usize| {
        let named: Vec<_> = rt
            .elements()
            .into_iter()
            .filter(|e| !e.exiting && matches!(e.role, "switch" | "radiogroup" | "dialog" | "alertdialog"))
            .collect();
        assert!(named.len() >= want, "{screen}: {} controls", named.len());
        for e in named {
            let label = e.label.clone().unwrap_or_default();
            let keyish = label.contains('_')
                || label
                    .as_bytes()
                    .windows(3)
                    .any(|w| w[1] == b'-' && w[0].is_ascii_lowercase() && w[2].is_ascii_lowercase());
            assert!(
                !label.trim().is_empty() && !keyish && e.key.as_deref() != Some(label.as_str()),
                "{screen}: {} {:?} is named {label:?}",
                e.role,
                e.key
            );
        }
    };
    for (section, want) in
        [(SettingsSection::General, 3), (SettingsSection::Appearance, 2), (SettingsSection::Chats, 3)]
    {
        rt.update(|s, _| s.open_settings(section));
        rt.frame(0.0);
        check(&rt, section.label(), want);
    }
    rt.update(|s, _| {
        s.route = Route::Chat;
        s.active_thread = Some(1);
        s.request_delete_thread(1);
    });
    rt.frame(0.0);
    assert!(rt.find("dialog-confirm-delete").is_some());
    check(&rt, "delete chat", 1);
}

/// What's about to go is named in full, inside the question's own margins.
#[test]
fn a_question_shows_a_long_name_whole() {
    let mut rt = runtime();
    let name = "Find out why the login redirect loses the address that was asked for";
    rt.update(|s, _| {
        s.threads = vec![crate::thread::Thread::new(1, name.into(), None)];
        s.overlay = Some(crate::state::Overlay::ConfirmDelete(1));
    });
    rt.settle_all();
    rt.frame(0.0);
    let all = rt.elements();
    let card = all.iter().find(|e| e.key.as_deref() == Some("dialog-confirm-delete")).unwrap().rect;
    let title = all.iter().find(|e| e.text.as_deref() == Some(format!("Delete “{name}”?").as_str())).unwrap().rect;
    assert!(title[3] >= 2.0 * 18.0, "over two lines, not cut: {title:?}");
    assert!(title[0] >= card[0] + 16.0 && title[0] + title[2] <= card[0] + card[2] - 16.0, "{title:?} in {card:?}");
}

/// At the largest interface size in the smallest window, a question's answers are both in sight and
/// nothing it says is under them.
#[test]
fn a_question_keeps_its_answers_in_sight() {
    for open in [Overlay::ConfirmQuit, Overlay::ConfirmDelete(1)] {
        let mut s = hermetic();
        s.threads =
            vec![crate::thread::Thread::new(1, "Find out why the login redirect loses the address".into(), None)];
        s.settings.interface_scale = Some(200);
        s.overlay = Some(open);
        let mut rt = Runtime::new(s, view, (560.0, 480.0), Env::new(true, 1.0));
        rt.settle_all();
        rt.frame(0.0);
        let all = rt.elements();
        let of =
            |keys: [&str; 2]| all.iter().find(|e| e.key.as_deref().is_some_and(|key| keys.contains(&key))).unwrap();
        let card = of(["dialog-confirm-quit", "dialog-confirm-delete"]).rect;
        let words = all
            .iter()
            .find(|e| {
                e.text
                    .as_deref()
                    .is_some_and(|text| text.starts_with("Molly can’t write") || text.starts_with("Its messages"))
            })
            .unwrap()
            .visible;
        for keys in [["confirm-quit-cancel", "confirm-del-cancel"], ["confirm-quit-ok", "confirm-del-ok"]] {
            let answer = of(keys);
            assert_eq!(answer.visible, answer.rect, "{keys:?} is whole");
            assert!(
                answer.rect[0] >= card[0] + 16.0 && answer.rect[1] + answer.rect[3] <= card[1] + card[3] - 16.0,
                "{keys:?} {:?} in {card:?}",
                answer.rect
            );
            assert!(words[3] > 10.0 && words[1] + words[3] <= answer.rect[1], "{words:?} above {:?}", answer.rect);
        }
    }
}

#[test]
#[cfg(target_os = "linux")]
fn minimum_window_models_leave_room_for_names() {
    let mut rt = minimum_window(hermetic());
    rt.update(|s, _| {
        turn_on(s.providers.iter_mut().find(|p| p.id == "claude").unwrap());
        s.open_settings(SettingsSection::Models);
    });
    rt.frame(0.0);
    let [_, _, width, _] = rect_of(&rt, "settings-model-name-claude-opus-5-5");
    assert!(width >= 96.0, "model name has only {width}pt");
}

/// The words a row shows once it's pointed at never cut the model's name before that.
#[test]
fn a_models_name_is_whole_at_every_window_width() {
    for width in (560..1240).step_by(20) {
        let mut s = hermetic();
        turn_on(s.providers.iter_mut().find(|p| p.id == "claude").unwrap());
        s.open_settings(SettingsSection::Models);
        let mut rt = Runtime::new(s, view, (width as f32, 720.0), Env::new(false, 1.0));
        rt.settle_all();
        rt.frame(0.0);
        let names: Vec<_> = rt
            .elements()
            .into_iter()
            .filter(|e| e.key.as_deref().is_some_and(|key| key.starts_with("settings-model-name-")))
            .collect();
        assert!(
            names.len() > 2 && names.iter().all(|e| !e.text_cut),
            "{width}: {:?}",
            names.iter().map(|e| (&e.text, e.rect[2])).collect::<Vec<_>>()
        );
    }
}

/// Settings › Models: a model's whole row makes it the one for new chats, says so once it's pointed
/// at, and keeps a tick.
#[test]
fn a_models_row_chooses_it_for_new_chats_or_for_titles() {
    let mut rt = runtime();
    rt.update(|s, _| {
        turn_on(s.providers.iter_mut().find(|p| p.id == "claude").unwrap());
        s.selected_model = Some("claude-opus-5-5".into());
        s.open_settings(SettingsSection::Models);
    });
    rt.frame(0.0);
    let info = |rt: &Runtime<Molly>, key: &str| {
        rt.elements().into_iter().find(|e| e.key.as_deref() == Some(key) && !e.exiting).unwrap()
    };
    click(&mut rt, "settings-models-claude");
    rt.frame(1.0);
    assert!(rt.find("settings-model-pick-claude-opus-5-5").is_none());
    click(&mut rt, "settings-models-claude");
    let ticked = |rt: &Runtime<Molly>, key: &str| {
        let node = a11y_node(rt, key);
        assert_eq!(node["role"], "radio-button");
        node["states"].as_array().unwrap().iter().any(|state| state == "checked")
    };
    assert!(ticked(&rt, "settings-model-pick-claude-opus-5-5"));
    let key = rt
        .elements()
        .into_iter()
        .filter_map(|e| e.key)
        .find(|k| k.starts_with("settings-model-pick-") && k != "settings-model-pick-claude-opus-5-5")
        .expect("another model to choose");
    let rest = info(&rt, &key);
    assert!(!ticked(&rt, &key));
    assert_eq!(rest.fill.a, 0.0, "transparent at rest");
    let px = |rt: &mut Runtime<Molly>| {
        rt.capture_subtree_pixels(&key).expect("the button draws").to_rgba().expect("pixels").2
    };
    let at_rest = px(&mut rt);
    let (x, y) = rt.find(&key).unwrap();
    rt.pointer_move(x, y);
    for _ in 0..20 {
        rt.frame(1.0 / 60.0);
    }
    assert!(info(&rt, &key).hover > 0.9, "hovered");
    assert_ne!(px(&mut rt), at_rest, "hover changes the fill");
    click(&mut rt, &key);
    assert_eq!(rt.state.selected_model.as_deref(), key.strip_prefix("settings-model-pick-"));
    // The same list chooses the model for titles, and says which one that is.
    click(&mut rt, "models-for-titles");
    assert!(ticked(&rt, "settings-model-titles-clear") && !ticked(&rt, &key));
    click(&mut rt, "settings-model-pick-claude-opus-5-5");
    rt.frame(0.0);
    assert_eq!(rt.state.title_model.as_deref(), Some("claude-opus-5-5"));
    assert!(ticked(&rt, "settings-model-pick-claude-opus-5-5"));
    click(&mut rt, "settings-model-titles-clear");
    assert!(rt.state.title_model.is_none());
    click(&mut rt, "models-for-chats");
    rt.frame(0.0);
    assert!(ticked(&rt, &key));
    assert_eq!(rt.state.selected_model.as_deref(), key.strip_prefix("settings-model-pick-"));
    // Arrows go from row to row and back, and choose nothing until Space does.
    let from = key.clone();
    rt.update(|_, tx| tx.focus(from, true));
    rt.frame(0.0);
    let to = |rt: &mut Runtime<Molly>, arrow| {
        press(rt, arrow, Mods::default());
        rt.frame(0.0);
        rt.presented_focus_key().unwrap_or_default().to_owned()
    };
    let next = to(&mut rt, Key::Down);
    assert!(next.starts_with("settings-model-pick-") && next != key, "{next}");
    assert_eq!(to(&mut rt, Key::Up), key);
    assert_eq!(rt.state.selected_model.as_deref(), key.strip_prefix("settings-model-pick-"));
    to(&mut rt, Key::Down);
    press(&mut rt, Key::Text(" ".into()), Mods::default());
    assert_eq!(rt.state.selected_model.as_deref(), next.strip_prefix("settings-model-pick-"));
}

#[test]
fn empty_file_search_finishes_and_the_rail_leaves_room_for_chat() {
    let mut s = hermetic();
    s.projects.push(crate::state::Project { id: 1, name: "Empty".into(), path: ".".into() });
    s.active_project = Some(1);
    s.rail_tree_root = s.workspace_root();
    s.rail.toggle();
    s.rail_tab = RailTab::Files;
    s.files_filter = rune::TextEdit::new("absent");
    s.files_indexing = true;
    let mut rt = Runtime::new(s, view, (960.0, 600.0), Env::new(false, 1.0));
    rt.frame(0.0);
    assert!(rt.find("files-clear").is_none());
    rt.update(|s, _| s.files_indexing = false);
    rt.frame(0.0);
    click(&mut rt, "files-clear");
    assert!(rt.state.files_filter.text.is_empty());
    assert!(rt.find("files-reload").is_some());
    assert!(rect_of(&rt, "main-sheet")[2] >= crate::theme::CHAT_MIN_W);
    rt.update(|s, _| {
        s.rail_tab = RailTab::Changes;
        s.auto_refresh.root = s.workspace_root();
        s.auto_refresh.error = Some("Git unavailable".into());
    });
    rt.frame(0.0);
    assert!(rt.find("changes-retry").is_some());
    assert!(rt.find("changes-files").is_none());
}

#[test]
fn browsing_files_from_changes_refreshes_the_project_files() {
    let root = std::env::temp_dir().join(format!("molly-browse-files-{}", uuid::Uuid::now_v7()));
    std::fs::create_dir(&root).unwrap();
    let mut rt = runtime();
    rt.update(|s, _| {
        s.projects.push(crate::state::Project { id: 1, name: "Project".into(), path: root.to_string_lossy().into() });
        s.select_project(Some(1));
        s.auto_refresh.error = None;
        s.rail_branch = "main".into();
        s.rail_tab = RailTab::Changes;
        s.rail.toggle();
    });
    std::fs::write(root.join("new.txt"), "new file").unwrap();
    rt.frame(0.016);
    click(&mut rt, "changes-files");
    let refreshed = rt.state.rail_tree.iter().any(|node| node.name == "new.txt");
    std::fs::remove_dir_all(root).unwrap();
    assert!(refreshed, "Browse files must refresh the tree like the Files tab");
}

#[test]
fn the_ci_log_dialog_and_actions_fit_at_minimum_size() {
    let mut s = hermetic();
    s.ci_log = Some(crate::pr_detail::CiLog {
        url: "https://github.com/o/r/actions/runs/42".into(),
        request: 1,
        result: Some(Err("Can't reach GitHub. Try again.".into())),
    });
    s.overlay = Some(Overlay::CiLog);
    let rt = minimum_window(s);
    for key in ["ci-log-dialog", "ci-log-dialog-close", "ci-log-retry", "ci-open"] {
        let [x, y, w, h] = rect_of(&rt, key);
        assert!(
            x >= 23.5 && y >= 23.5 && x + w <= 536.5 && y + h <= 456.5,
            "{key} falls outside the minimum window's modal inset: {x}, {y}, {w}, {h}",
        );
    }
}

#[test]
fn menus_and_dialogs_fit_a_short_window_in_both_themes() {
    use crate::row_actions::RowTarget;
    use Overlay::*;
    let cases = [
        (HelpMenu, "help-menu-card"),
        (SidebarSortMenu, "sort-menu-card"),
        (AddProjectMenu("sidebar-add-project"), "add-project-menu"),
        (ThreadMenu, "thread-menu-card"),
        (RowMenu(RowTarget::Chat(1)), "row-menu-card"),
        (RowMenu(RowTarget::Project(2)), "row-menu-card"),
        (RowMenu(RowTarget::Archived(1)), "row-menu-card"),
        (RowMenu(RowTarget::Copy(1)), "row-menu-card"),
        (SnoozeMenu(1), "snooze-menu-card"),
        (ConfirmDelete(1), "dialog-confirm-delete"),
        (ConfirmDeleteChats(1), "dialog-delete-chats"),
        (ConfirmRemoveProject(2), "dialog-remove-project"),
        (ConfirmRemoveWorktree(1), "dialog-confirm-remove-worktree"),
        (ConfirmArchive, "dialog-confirm-archive"),
        (CiLog, "ci-log-dialog"),
        (CommandPalette, "command-palette"),
        (ComposerMenu(ComposerMenuKind::Environment), "popover-env"),
        (ComposerMenu(ComposerMenuKind::Permission), "popover-permission"),
        (ComposerMenu(ComposerMenuKind::Model), "popover-model"),
    ];
    for (width, theme, mode) in
        [840.0, 1100.0, 1440.0].into_iter().flat_map(|w| [(w, "light", ColorMode::Light), (w, "dark", ColorMode::Dark)])
    {
        for (i, (overlay, key)) in cases.into_iter().enumerate() {
            let mut s = hermetic();
            agents_on(&mut s);
            s.settings.color_mode = mode;
            s.projects.push(crate::state::Project { id: 2, name: "Example".into(), path: ".".into() });
            s.threads.push(crate::thread::Thread::new(1, "Review changes".into(), None));
            s.active_thread = Some(1);
            s.menu_at = (180.0, 552.0);
            if overlay == ConfirmDeleteChats(1) {
                s.threads.push(crate::thread::Thread::new(3, "Review tests".into(), None));
                s.selected_chats.extend([1, 3]);
            }
            s.threads[0].worktree_branch = Some("review".into());
            s.archive_pending = vec![1];
            s.ci_log = Some(crate::pr_detail::CiLog {
                url: "https://github.com/o/r/actions/runs/42".into(),
                request: 1,
                result: Some(Ok("Check output\n".repeat(80))),
            });
            s.palette_query = rune::TextEdit::new("no-matches-xyz");
            s.overlay = Some(overlay);
            let mut rt = Runtime::new(s, view, (width, 600.0), Env::new(false, 1.0));
            rt.set_system_reduced_motion(true);
            rt.frame(0.0);
            rt.settle_all();
            rt.frame(0.016);
            let [x, y, w, h] = rect_of(&rt, key);
            assert!(
                x >= 0.0 && y >= 0.0 && w > 0.0 && h > 0.0 && x + w <= width + 0.1 && y + h <= 600.1,
                "{key} {x} {y} {w} {h}"
            );
            snap_window(&mut rt, &format!("small-{width}-{i}-{key}-{theme}"));
            match overlay {
                CommandPalette => {
                    click(&mut rt, "palette-search-clear-button");
                    assert!(rt.state.palette_query.text.is_empty());
                }
                CiLog => {
                    click(&mut rt, "ci-log-dialog-close");
                    assert!(rt.state.overlay.is_none());
                }
                _ => {}
            }
        }
    }
}

pub(crate) fn snap_window(rt: &mut Runtime<Molly>, name: &str) {
    let Ok(dir) = std::env::var("MOLLY_SNAP_DIR") else { return };
    rt.settle_all();
    rt.frame(0.016);
    let px = rt.capture_subtree_pixels("molly-root").unwrap();
    let (width, height, rgba) = px.to_rgba().unwrap();
    let png = rune::FramePixels { width, height, scale: 1.0, rgba: rgba.into() }.to_png().unwrap();
    std::fs::write(std::path::Path::new(&dir).join(format!("{name}.png")), png).unwrap();
}

#[test]
fn settings_sections_and_search_recovery_fit_the_window() {
    for (width, height) in [(680.0, 530.0), (840.0, 600.0), (1100.0, 720.0), (1440.0, 900.0)] {
        for (theme, mode) in [("light", ColorMode::Light), ("dark", ColorMode::Dark)] {
            let mut s = hermetic();
            s.settings.color_mode = mode;
            let mut rt = Runtime::new(s, view, (width, height), Env::new(false, 1.0));
            rt.set_system_reduced_motion(true);
            for (i, &section) in SettingsSection::ALL.iter().enumerate() {
                rt.update(|s, _| s.open_settings(section));
                rt.frame(0.016);
                rt.settle_all();
                rt.frame(0.016);
                let [x, y, w, h] = rect_of(&rt, &format!("settings-scroll-{}", section.label()));
                assert!(x >= 0.0 && y >= 0.0 && x + w <= width + 0.1 && y + h <= height + 0.1);
                snap_window(&mut rt, &format!("prefs-{width}-{i}-{theme}"));
                if matches!(
                    section,
                    SettingsSection::Worktrees
                        | SettingsSection::Archived
                        | SettingsSection::Mcp
                        | SettingsSection::Models
                ) {
                    let [left, top, ew, eh] = rect_of(&rt, "page-empty");
                    assert!((left + ew / 2.0 - x - w / 2.0).abs() < 1.0);
                    assert!(
                        (top + eh / 2.0 - y - h / 2.0).abs() < 1.0,
                        "{section:?} at {width}: {top} {eh} in {y} {h}"
                    );
                }
                if section == SettingsSection::Appearance {
                    let [left, _, tile, _] = rect_of(&rt, "theme-dark");
                    assert!(left + tile <= x + w - crate::theme::SETTINGS_GAP + 1.0);
                }
                if section == SettingsSection::Providers {
                    click(&mut rt, "provider-chip-codex");
                    for key in ["env-name-codex", "env-value-codex"] {
                        let [left, _, field, h] = rect_of(&rt, key);
                        assert!(
                            field >= 100.0 && h >= 28.0 && left >= x && left + field <= x + w,
                            "{width} {key} {field}x{h}"
                        );
                    }
                    snap_window(&mut rt, &format!("prefs-{width}-codex-{theme}"));
                }
                if section == SettingsSection::Mcp {
                    click(&mut rt, "mcp-add");
                    snap_window(&mut rt, &format!("prefs-{width}-form-{theme}"));
                    click(&mut rt, "mcp-cancel");
                }
            }
            rt.update(|s, _| {
                crate::scene_models(s);
                s.open_settings(SettingsSection::Models);
            });
            rt.frame(0.016);
            snap_window(&mut rt, &format!("prefs-{width}-models-{theme}"));
            rt.update(|s, _| s.settings_search = rune::TextEdit::new("absent-xyz"));
            rt.frame(0.016);
            snap_window(&mut rt, &format!("prefs-{width}-reset-{theme}"));
            click(&mut rt, "settings-reset");
            assert!(rt.state.settings_search.text.is_empty());
            assert!(rt.find("settings-nav-general").is_some());
        }
    }
}

/// Settings lists five pages. The longer lists open from them, and a search finds those too.
#[test]
fn esc_empties_a_search_in_settings_and_then_goes_back() {
    let mut rt = keyed_runtime();
    rt.update(|s, _| s.open_settings(SettingsSection::General));
    rt.frame(0.0);
    let esc = |rt: &mut Runtime<Molly>| press(rt, Key::Escape, Mods::default());
    click(&mut rt, "settings-search");
    press(&mut rt, Key::Text("theme".into()), Mods::default());
    assert_eq!(rt.state.settings_search.text, "theme");
    esc(&mut rt);
    assert_eq!(
        (rt.state.settings_search.text.as_str(), rt.state.route),
        ("", Route::Settings(SettingsSection::General))
    );
    rt.update(|_, tx| assert!(tx.focus_within("settings-search"), "another search can follow"));
    esc(&mut rt);
    assert_eq!(rt.state.route, Route::Chat);

    // The same for a page's own search. A page inside another goes back to that one first.
    rt.update(|s, _| {
        let mut t = crate::thread::Thread::new(1, "Old chat".into(), None);
        t.archived = true;
        s.threads.push(t);
        s.open_settings(SettingsSection::Chats);
        s.open_settings(SettingsSection::Archived);
    });
    rt.frame(0.0);
    click(&mut rt, "settings-archive-search");
    press(&mut rt, Key::Text("old".into()), Mods::default());
    esc(&mut rt);
    assert_eq!(rt.state.settings_archive_query.text, "");
    esc(&mut rt);
    assert_eq!(rt.state.route, Route::Settings(SettingsSection::Chats));
    // With nothing focused it's the same key.
    rt.update(|_, tx| tx.blur());
    esc(&mut rt);
    assert_eq!(rt.state.route, Route::Chat);

    // Another field lets go of the keyboard first.
    rt.update(|s, tx| {
        s.open_settings(SettingsSection::General);
        tx.focus("settings-name", true);
    });
    rt.frame(0.0);
    esc(&mut rt);
    assert_eq!(rt.state.route, Route::Settings(SettingsSection::General));
    esc(&mut rt);
    assert_eq!(rt.state.route, Route::Chat);

    // A form being filled in isn't lost to it.
    rt.update(|s, tx| {
        s.open_settings(SettingsSection::Mcp);
        s.mcp_adding = true;
        tx.blur();
    });
    rt.frame(0.0);
    esc(&mut rt);
    assert_eq!((rt.state.mcp_adding, rt.state.route), (true, Route::Settings(SettingsSection::Mcp)));
    // On any other page Esc goes back as ever, and the form is still there to come back to.
    rt.update(|s, _| s.open_settings(SettingsSection::General));
    rt.frame(0.0);
    esc(&mut rt);
    assert_eq!((rt.state.route, rt.state.mcp_adding), (Route::Chat, true));
}

#[test]
fn settings_keep_five_pages_and_the_way_back_from_the_lists_inside_them() {
    use SettingsSection::{Archived, General, Mcp, Providers, Worktrees};
    let mut rt = polled_runtime();
    rt.update(|s, _| s.open_settings(General));
    rt.frame(0.016);
    assert_eq!(rt.elements().iter().filter(|e| e.role == "button" && e.path.contains("settings-nav-")).count(), 5);
    press(&mut rt, Key::Command('f'), cmd());
    rt.frame(0.016);
    press(&mut rt, Key::Text("mcp".into()), Mods::default());
    rt.frame(0.016);
    press(&mut rt, Key::Enter, Mods::default());
    rt.frame(0.016);
    assert_eq!(rt.state.route, Route::Settings(Mcp));
    assert!(rt.find("settings-nav-agents").is_some(), "the page it belongs to is the one lit");
    click(&mut rt, "settings-back");
    rt.frame(0.016);
    assert_eq!(rt.state.route, Route::Settings(Providers));
    assert_eq!(rt.presented_focus_key(), Some("settings-open-mcp"), "back on the row it opened from");
    click(&mut rt, "settings-back");
    assert_eq!(rt.state.route, Route::Chat);
    // A list opened from the app goes back to the app.
    for list in [Archived, Worktrees] {
        rt.frame(0.5);
        rt.update(|s, _| s.open_settings(list));
        rt.frame(0.016);
        click(&mut rt, "settings-back");
        assert_eq!(rt.state.route, Route::Chat, "{list:?}");
    }
    // What sits below General's first screen comes into view.
    rt.update(|s, _| {
        s.open_settings(General);
        s.settings_search = rune::TextEdit::new("check for update");
    });
    rt.frame(0.016);
    click(&mut rt, "settings-nav-general");
    rt.frame(0.016);
    assert_eq!(rt.presented_focus_key(), Some(crate::updates::CHECK_KEY));
}

#[test]
fn settings_search_opens_an_agent_and_its_account_controls_from_the_keyboard() {
    let mut rt = polled_runtime();
    rt.update(|s, _| s.open_settings(SettingsSection::General));
    rt.frame(0.016);
    press(&mut rt, Key::Command('f'), cmd());
    rt.frame(0.016);
    press(&mut rt, Key::Text("codex account".into()), Mods::default());
    assert_eq!(rt.state.settings_search.text, "codex account");
    press(&mut rt, Key::Enter, Mods::default());
    assert_eq!(rt.state.route, Route::Settings(SettingsSection::Providers));
    assert_eq!(rt.state.provider_focus, Some("codex"));
    assert!(rt.state.settings_search.text.is_empty());
    assert!(rt.find("account-add-codex").is_some());
    assert!(rt.find("env-name-codex").is_some(), "nothing waits behind another press");
}

#[test]
fn settings_model_and_archive_filters_recover_without_changing_the_selection() {
    let mut rt = runtime();
    rt.update(|s, _| {
        crate::scene_models(s);
        s.threads.push(crate::thread::Thread::new(1, "Archive me".into(), None));
        s.threads[0].archived = true;
        s.open_settings(SettingsSection::Models);
    });
    rt.frame(0.016);
    let selected = rt.state.selected_model.clone();
    snap_window(&mut rt, "providers-folded");
    click(&mut rt, "settings-models-search");
    press(&mut rt, Key::Text("opus".into()), Mods::default());
    assert!(rt.find("settings-model-pick-claude-opus-5-5").is_some());
    press(&mut rt, Key::Text("absent-xyz".into()), Mods::default());
    click(&mut rt, "models-reset");
    assert_eq!(rt.state.selected_model, selected);
    assert!(rt.state.settings_models_query.text.is_empty());
    assert!(rt.find("settings-model-pick-claude-opus-5-5").is_some(), "every model is back");
    // The list opens from Chats, and closing it goes back there.
    click(&mut rt, "settings-nav-chats");
    click(&mut rt, "settings-open-archived");
    click(&mut rt, "settings-back");
    assert_eq!(rt.state.route, Route::Settings(SettingsSection::Chats));
    click(&mut rt, "settings-open-archived");
    click(&mut rt, "settings-archive-search");
    press(&mut rt, Key::Text("absent-xyz".into()), Mods::default());
    assert!(rt.find("archived-row-1").is_none());
    click(&mut rt, "archived-reset");
    assert!(rt.find("archived-row-1").is_some());
}

#[test]
fn a_name_and_workspace_choices_apply_to_new_chats() {
    let mut rt = polled_runtime();
    click(&mut rt, "sidebar-settings");
    click(&mut rt, "settings-name");
    rt.frame(0.016);
    press(&mut rt, Key::Text("River".into()), Mods::default());
    assert_eq!(rt.state.profile_display_name(), "River");
    rt.update(|s, _| s.open_settings(SettingsSection::Chats));
    rt.frame(0.016);
    for (key, mode) in [("gen-env-worktree", EnvMode::Worktree), ("gen-env-local", EnvMode::Local)] {
        click(&mut rt, "new-chats-in");
        rt.settle_all();
        click(&mut rt, key);
        assert_eq!(rt.state.settings.default_env, mode);
        rt.update(|s, _| s.start_new_chat());
        assert_eq!(rt.state.env_mode, mode);
        rt.update(|s, _| s.open_settings(SettingsSection::Chats));
        rt.frame(0.016);
    }
}

#[test]
fn followups_can_be_reordered_edited_and_removed() {
    for (theme, mode) in [("light", ColorMode::Light), ("dark", ColorMode::Dark)] {
        let mut s = hermetic();
        crate::scene_timeline(&mut s);
        s.settings.color_mode = mode;
        for text in [
            "Run the integration tests",
            "Review the changes and explain how the retry limit affects the other clients",
        ] {
            s.threads[0].followups.push(crate::drafts::Draft { text: text.into(), ..Default::default() });
        }
        let mut rt = Runtime::new(s, view, (840.0, 600.0), Env::new(false, 1.0));
        rt.frame(0.016);
        rt.settle_all();
        rt.frame(0.016);
        snap_window(&mut rt, &format!("queue-{theme}"));
        assert!(rt.find("plan-chip").is_none(), "the plan is on the box while the agent works, and in its trail after");
        assert!(rt.find("queue-toggle").is_none(), "they stand in the chat, not behind a count");
        let id = rt.state.threads[0].id;
        let key = |n: usize, what: &str| format!("waiting-{id}-{n}-{what}");
        assert!(rt.find(&key(0, "up")).is_none(), "the first one can't go sooner");
        click(&mut rt, &key(1, "up"));
        assert!(rt.state.threads[0].followups[0].text.starts_with("Review"));
        click(&mut rt, &key(0, "edit"));
        assert!(rt.state.composer.text.starts_with("Review"));
        rt.settle_all();
        rt.frame(0.016);
        click(&mut rt, &key(0, "remove"));
        assert!(rt.state.threads[0].followups.is_empty());
        click(&mut rt, "toast-undo");
        assert_eq!(rt.state.threads[0].followups[0].text, "Run the integration tests");
        assert!(rt.state.threads[0].queue_access.is_none());
        assert!(rt.state.composer.text.starts_with("Review"));
        assert!(rt.find(&key(0, "edit")).is_some());
        assert!(rt.find(&key(0, "send")).is_some(), "nothing sends it until you do, so it says how");
    }
}

#[test]
fn terminal_right_click_opens_actions_unless_the_program_tracks_mouse() {
    for (theme, mode) in [("light", ColorMode::Light), ("dark", ColorMode::Dark)] {
        let mut rt = runtime();
        rt.set_in_window_popup_menus(true);
        rt.update(|s, _| {
            s.settings.color_mode = mode;
            s.rail.toggle();
            s.rail_tab = RailTab::Terminal;
            let cwd = s.terminal_cwd().unwrap();
            let fit = crate::terminal::Fit::new(420.0, 480.0, 1.0);
            s.shells.push(crate::terminal::Shell::fixture(
                1,
                &cwd,
                b"terminal history\r\n",
                &fit,
                mode == ColorMode::Dark,
                s.jobs.sender(),
            ));
            s.term_active.insert(cwd.clone(), 1);
            s.term_started.insert(cwd);
        });
        rt.settle_all();
        rt.frame(0.016);
        let (x, y) = rt.find("terminal-screen").unwrap();
        rt.secondary_down(x, y);
        rt.secondary_up(x, y);
        rt.frame(0.016);
        assert!(rt.popup_menu().is_some(), "right-click opens a terminal menu");
        snap_window(&mut rt, &format!("terminal-context-{theme}"));
        rt.resolve_popup(Some("clear")).unwrap();
        assert!(!rt.state.visible_shell().unwrap().tail(10).contains("terminal history"));
        rt.update(|s, _| {
            let cwd = s.terminal_cwd().unwrap();
            let fit = s.term_fit.get().unwrap();
            s.shells[0] = crate::terminal::Shell::fixture(
                1,
                &cwd,
                b"\x1b[?1000h\x1b[?1006h",
                &fit,
                mode == ColorMode::Dark,
                s.jobs.sender(),
            );
        });
        rt.frame(0.016);
        rt.secondary_down(x, y);
        rt.secondary_up(x, y);
        assert!(rt.popup_menu().is_none(), "mouse-tracking programs get the click instead");
    }
}

#[cfg(target_os = "linux")]
#[test]
fn linux_terminal_context_menu_renders_and_runs_clear() {
    let size = (560.0, 480.0);
    let mut rt = crate::molly_app(rune::AppSpec::new("Molly", size, hermetic, view))
        .headless_runtime(size, Env::new(false, 1.0));
    rt.update(|s, _| {
        s.rail.toggle();
        s.rail_tab = RailTab::Terminal;
        let cwd = s.terminal_cwd().unwrap();
        let fit = crate::terminal::Fit::new(420.0, 480.0, 1.0);
        s.shells.push(crate::terminal::Shell::fixture(1, &cwd, b"terminal history\r\n", &fit, false, s.jobs.sender()));
        s.term_active.insert(cwd.clone(), 1);
        s.term_started.insert(cwd);
    });
    rt.frame(0.016);
    rt.settle_all();
    let (x, y) = rt.find("terminal-screen").unwrap();
    rt.secondary_down(x, y);
    rt.secondary_up(x, y);
    rt.frame(0.016);
    click(&mut rt, "native-popup-item-clear");
    assert!(!rt.state.visible_shell().unwrap().tail(10).contains("terminal history"));
    assert!(rt.find("native-popup-item-clear").is_none());
}

#[test]
fn terminal_header_find_opens_the_existing_search() {
    for (theme, mode) in [("light", ColorMode::Light), ("dark", ColorMode::Dark)] {
        let mut rt = runtime();
        rt.update(|s, _| s.settings.color_mode = mode);
        click(&mut rt, "rail-toggle");
        rt.settle_all();
        rt.frame(0.016);
        assert!(rt.find("terminal-header-find").is_none());
        rt.update(|s, _| {
            let cwd = s.terminal_cwd().unwrap();
            let fit = crate::terminal::Fit::new(420.0, 480.0, 1.0);
            let shell = crate::terminal::Shell::fixture(
                1,
                &cwd,
                b"molly audit\r\n",
                &fit,
                mode == ColorMode::Dark,
                s.jobs.sender(),
            );
            s.shells.push(shell);
            s.term_active.insert(cwd.clone(), 1);
            s.term_started.insert(cwd);
        });
        click(&mut rt, "rail-tab-terminal");
        rt.settle_all();
        rt.frame(0.016);
        assert!(rt.find("terminal-find-bar").is_none());
        snap_window(&mut rt, &format!("terminal-header-find-{theme}"));
        click(&mut rt, "terminal-header-find");
        rt.frame(0.016);
        assert!(rt.find("terminal-find-bar").is_some());
        press(&mut rt, Key::Text("m".into()), Mods::default());
        assert_eq!(rt.state.term_find.text, "m");
        snap_window(&mut rt, &format!("terminal-header-find-open-{theme}"));
    }
}

#[test]
fn terminal_selection_is_attached_once_without_sending() {
    for (theme, mode) in [("light", ColorMode::Light), ("dark", ColorMode::Dark)] {
        let mut rt = runtime();
        rt.update(|s, _| s.settings.color_mode = mode);
        click(&mut rt, "rail-toggle");
        for _ in 0..40 {
            rt.frame(1.0 / 60.0);
        }
        click(&mut rt, "rail-tab-terminal");
        rt.update(|s, _| {
            s.new_terminal();
        });
        rt.frame(0.016);
        rt.update(|s, _| {
            s.term_find_open = true;
            s.term_find = rune::TextEdit::new("molly");
            s.terminal_find_step(true);
        });
        rt.frame(0.016);
        let selected = rt.state.visible_shell().unwrap().selection_text().unwrap();
        click(&mut rt, "terminal-add-chat");
        click(&mut rt, "terminal-add-chat");
        assert_eq!(rt.state.composer_context.len(), 1);
        assert_eq!(rt.state.composer_context[0].body, selected);
        assert!(rt.state.threads.is_empty());
        snap_window(&mut rt, &format!("selection-{theme}"));
    }
}

/// Dragging across the terminal selects what's under it, ready to copy.
#[test]
#[cfg(unix)]
fn dragging_across_the_terminal_selects_its_text() {
    let mut rt = runtime();
    click(&mut rt, "rail-toggle");
    for _ in 0..40 {
        rt.frame(1.0 / 60.0);
    }
    click(&mut rt, "rail-tab-terminal");
    rt.update(|s, _| {
        s.new_terminal();
    });
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
    while rt.state.visible_shell().is_none_or(|sh| sh.text().trim().is_empty()) {
        assert!(std::time::Instant::now() < deadline, "the shell printed nothing");
        rt.frame(1.0 / 60.0);
        std::thread::sleep(std::time::Duration::from_millis(20));
    }
    rt.frame(0.016);
    let [x, y, w, _] = rt.elements().into_iter().find(|e| e.key.as_deref() == Some("terminal-screen")).unwrap().rect;
    // Across the first row, where the prompt is.
    let row = y + 8.0;
    rt.pointer_down(x + 4.0, row);
    for step in 1..=10 {
        rt.pointer_move(x + 4.0 + (w - 12.0) * step as f32 / 10.0, row);
        rt.frame(1.0 / 60.0);
    }
    rt.pointer_up(x + w - 8.0, row);
    rt.frame(0.016);
    let selected = rt.state.visible_shell().unwrap().selection_text();
    assert!(selected.as_deref().is_some_and(|t| !t.trim().is_empty()), "{selected:?}");
}

#[test]
fn diff_context_preserves_side_range_and_text_across_refresh() {
    use rune_kit::diff::{LineRange, LineRef, Side};
    let mut s = hermetic();
    crate::scene_changes(&mut s);
    let mut rt = Runtime::new(s, view, (1240.0, 780.0), Env::new(false, 1.0));
    rt.frame(0.016);
    rt.update(|s, tx| {
        let lines = LineRange { file: 0, start: LineRef::new(Side::New, 4), end: LineRef::new(Side::New, 3) };
        s.rail_diffs.set_selection(Some(lines));
        crate::rail::open_diff_note(s, lines, tx);
        crate::rail::add_diff_note_to_chat(s, tx);
        crate::rail::open_diff_note(s, LineRange::line(0, LineRef::new(Side::Old, 2)), tx);
        crate::rail::add_diff_note_to_chat(s, tx);
    });
    rt.frame(0.016);
    snap_window(&mut rt, "diff-context");
    rt.state.rail_diffs.set_files(Vec::new());
    let context = &rt.state.composer_context;
    assert_eq!(context.len(), 2);
    assert_eq!(context[0].source, "After · L3–4");
    assert!(context[0].body.contains("name.is_empty()"));
    assert!(context[0].body.contains("Hello,"));
    assert_eq!(context[1].source, "Before · L2");
    assert!(context[1].body.contains("Hello {name}"));
}

#[test]
fn transcript_search_opens_the_message_and_cycles_across_chats() {
    use crate::thread::{Item, Thread};
    for (theme, mode) in [("light", ColorMode::Light), ("dark", ColorMode::Dark)] {
        let mut rt = keyed_runtime();
        rt.update(|s, _| {
            s.settings.color_mode = mode;
            crate::scene_timeline(s);
            let mut t = Thread::new(2, "Network timeouts".into(), None);
            t.push(Item::Assistant { text: "Use a short backoff on reconnect.".into() });
            s.threads.push(t);
        });
        rt.frame(0.016);
        press(&mut rt, Key::Command('k'), cmd());
        press(&mut rt, Key::Text("BACKOFF".into()), Mods::default());
        assert_eq!(rt.state.search.hits.len(), 3);
        snap_window(&mut rt, &format!("matches-{theme}"));
        press(&mut rt, Key::Down, Mods::default());
        press(&mut rt, Key::Enter, Mods::default());
        for _ in 0..60 {
            rt.frame(0.016);
        }
        assert_eq!(rt.state.message_match().unwrap().item, 0);
        let (x, y) = rt.find("item-1-0").unwrap();
        assert!(y > 72.0 && !rt.elements_at(x, y).is_empty(), "message at {x},{y}");
        snap_window(&mut rt, &format!("match-{theme}"));
        let (_, y) = rt.find("matched-message").unwrap();
        assert!((90.0..550.0).contains(&y), "after settling {y}");
        press(&mut rt, Key::Command('g'), cmd());
        assert_eq!(rt.state.active_thread, Some(2));
        press(&mut rt, Key::Command('g'), Mods { shift: true, ..cmd() });
        assert_eq!(rt.state.active_thread, Some(1));
        click(&mut rt, "match-next");
        assert_eq!(rt.state.active_thread, Some(2));
        press(&mut rt, Key::Escape, Mods::default());
        assert!(rt.state.message_match().is_none());
    }
}

#[test]
fn transcript_search_opens_rendered_and_raw_markdown_matches() {
    use crate::thread::{Item, Thread};
    let mut rt = keyed_runtime();
    rt.update(|s, _| {
        let mut t = Thread::new(42, "Markdown search".into(), None);
        t.push(Item::Assistant {
            text: "Review **bold** `inline code` and [the guide](https://example.invalid/guide).".into(),
        });
        t.push(Item::Assistant { text: format!("{}Find **this** note.", "Earlier words. ".repeat(12)) });
        s.threads.push(t);
    });

    rt.update(|s, tx| {
        for (query, suffix) in [
            ("Review bold inline code and the guide.", "Review bold inline code and the guide."),
            ("**bold** `inline code`", "Review bold inline code and the guide."),
            ("https://example.invalid/guide", "inline code and the guide."),
        ] {
            s.palette_query.replace_text(query);
            s.search_messages();
            assert_eq!(s.search.previews.len(), 1, "{query}");
            assert!(s.search.previews[0].excerpt.ends_with(suffix), "{query}");
            s.jump_match(0, tx);
            let hit = s.message_match().expect("message result opens");
            assert_eq!((hit.chat, hit.item), (42, 0));
        }

        s.palette_query.replace_text("Find this");
        s.search_messages();
        let label = s.search.previews[0].excerpt.clone();
        assert_eq!(label, "words. Earlier words. Find this note.");
        s.palette_query.replace_text(&label);
        s.search_messages();
        assert_eq!(s.search.hits.len(), 1);
        s.jump_match(0, tx);
        assert_eq!(s.message_match().unwrap().item, 1);
    });
}

#[test]
fn workflows_can_be_created_reviewed_and_removed_from_search() {
    for (theme, mode) in [("light", ColorMode::Light), ("dark", ColorMode::Dark)] {
        let mut s = hermetic();
        crate::scene_timeline(&mut s);
        s.settings.color_mode = mode;
        let mut rt = Runtime::new(s, view, (840.0, 600.0), Env::new(false, 1.0));
        rt.frame(0.016);
        find_command(&mut rt, "Workflows");
        click(&mut rt, "cmd-workflows");
        click(&mut rt, "workflow-new");
        click(&mut rt, "workflow-save");
        assert!(rt.find("workflow-error").is_some());
        click(&mut rt, "workflow-add");
        click(&mut rt, "workflow-step-0");
        press(&mut rt, Key::Text("Review the retry logic for edge cases".into()), Mods::default());
        for _ in 0..20 {
            rt.frame(0.016);
        }
        click(&mut rt, "workflow-step-1");
        rt.update(|_, tx| assert!(tx.focus_within("workflow-step-1"), "{:?}", tx.focused()));
        press(&mut rt, Key::Text("Add a regression test for each case".into()), Mods::default());
        click(&mut rt, "wf-day");
        snap_window(&mut rt, &format!("editor-{theme}"));
        click(&mut rt, "workflow-save");
        let w = rt.state.threads[0].workflow.as_ref().unwrap();
        assert_eq!(w.steps.len(), 2);
        assert_eq!(w.interval, Some(86400));
        snap_window(&mut rt, &format!("workflows-{theme}"));
        assert!(rt.find("wf-Remove-1").is_none());
        click(&mut rt, "wf-summary-1");
        assert!(rt.find("wf-steps-1").is_some());
        for _ in 0..20 {
            rt.frame(0.016);
        }
        snap_window(&mut rt, &format!("workflows-open-{theme}"));
        click(&mut rt, "wf-Remove-1");
        click(&mut rt, "wf-delete");
        assert!(rt.state.threads[0].workflow.is_none());
        assert!(!rt.state.threads[0].items.is_empty());
    }
}

fn large_workspace(mode: ColorMode, width: f32, height: f32) -> Runtime<Molly> {
    use crate::thread::{Item, Thread};
    let mut s = hermetic();
    s.settings.color_mode = mode;
    let mut t = Thread::new(1, "Network resilience".into(), None);
    for n in 0..1500 {
        t.push(Item::User {
            text: format!("Review the timeout for request {n}"),
            attachments: vec![],
            context: vec![],
            checkpoint: None,
        });
        t.push(Item::Assistant {
            text: format!(
                "Request **{n}** uses `Duration::from_secs(30)`. Check the cancellation path before retrying."
            ),
        });
    }
    s.threads.push(t);
    s.active_thread = Some(1);
    let mut rt = Runtime::new(s, view, (width, height), Env::new(false, 1.0));
    rt.on_key = Some(crate::shell::on_key);
    rt.set_system_reduced_motion(true);
    rt
}

#[test]
fn long_transcripts_mount_a_window_and_reveal_remote_matches() {
    let mut rt = large_workspace(ColorMode::Dark, 1100.0, 720.0);
    let start = std::time::Instant::now();
    rt.frame(0.016);
    eprintln!("3000 messages, first frame {:?}, {} elements", start.elapsed(), rt.elements().len());
    let start = std::time::Instant::now();
    rt.update(|s, _| s.threads[0].streaming.push_str("More details"));
    rt.frame(0.016);
    eprintln!("streaming frame {:?}", start.elapsed());
    assert!(rt.elements().len() < 4000);
    assert!(rt.find("item-1-2999").is_some());
    let key = crate::pages::chat::timeline_key(1);
    let bottom = rt.scroll_offset_f64(&key).unwrap().1;
    press(&mut rt, Key::PageUp, Mods::default());
    for _ in 0..6 {
        rt.frame(0.016);
    }
    assert!(rt.scroll_offset_f64(&key).unwrap().1 < bottom - 100.0);
    press(&mut rt, Key::PageDown, Mods::default());
    rt.update(|s, tx| {
        s.palette_query = rune::TextEdit::new("request 726");
        s.search_messages();
        s.jump_match(0, tx);
    });
    for _ in 0..8 {
        rt.frame(0.016);
    }
    let (_, y) = rt.find("matched-message").expect("virtual result mounts");
    assert!((86.0..530.0).contains(&y), "match at {y}");
    press(&mut rt, Key::Escape, Mods::default());
    check_transcript_return(&mut rt);
}

#[test]
fn narrow_transcripts_restore_the_same_reading_position() {
    let mut rt = large_workspace(ColorMode::Light, 640.0, 600.0);
    rt.frame(0.016);
    check_transcript_return(&mut rt);
}

fn check_transcript_return(rt: &mut Runtime<Molly>) {
    let key = crate::pages::chat::timeline_key(1);
    rt.update(|_, tx| tx.scroll_to_instant(&key, 0.0, 4000.0));
    for _ in 0..8 {
        rt.frame(0.016);
    }
    let before = rt.scroll_offset_f64(&key).unwrap().1;
    rt.update(|s, _| {
        s.threads.push(crate::thread::Thread::new(2, "Other".into(), None));
        s.open_chat(2);
    });
    rt.frame(0.016);
    rt.update(|s, _| s.open_chat(1));
    for _ in 0..8 {
        rt.frame(0.016);
    }
    let after = rt.scroll_offset_f64(&key).unwrap().1;
    assert!((before - after).abs() < 1.0, "offset {before} became {after}");
}

#[test]
fn workspace_stress_matrix_keeps_scrolling_content_inside_the_panes() {
    use crate::state::{RailTab, TreeNode};
    use rune_kit::diff::FileDiff;
    for (width, height) in [(840.0, 600.0), (1100.0, 720.0), (1440.0, 900.0)] {
        for (theme, mode) in [("light", ColorMode::Light), ("dark", ColorMode::Dark)] {
            let mut rt = large_workspace(mode, width, height);
            let capture = |rt: &mut Runtime<Molly>, name: &str| {
                for _ in 0..4 {
                    rt.frame(0.016);
                }
                snap_window(rt, &format!("stress-{width}-{theme}-{name}"));
            };
            capture(&mut rt, "chat");
            rt.update(|s, _| {
                crate::scene_changes(s);
                s.rail_req += 1;
                s.rail_tab = RailTab::Files;
                s.rail_tree = (0..2000)
                    .map(|i| TreeNode {
                        name: format!("network_timeout_{i}.rs"),
                        path: format!("src/network_timeout_{i}.rs"),
                        depth: 1,
                        following: 0,
                        is_dir: false,
                        expanded: false,
                        note: None,
                    })
                    .collect();
            });
            capture(&mut rt, "files");
            let minimum = (width - crate::theme::SIDEBAR_MIN_W - crate::theme::RAIL_MIN_W - crate::theme::GUTTER)
                .min(crate::theme::CHAT_MIN_W);
            assert!(rect_of(&rt, "main-sheet")[2] >= minimum);
            assert_eq!(rt.state.sidebar.width(), 240.0);
            let before = rect_of(&rt, "files-filter-bar");
            rt.update(|_, tx| tx.scroll_to_bottom_instant("files-list"));
            for _ in 0..5 {
                rt.frame(0.016);
            }
            assert_eq!(rect_of(&rt, "files-filter-bar"), before);
            assert!(rt.find("tree-node-1999").is_some());
            assert!(rt.find("tree-node-0").is_none());
            rt.update(|s, _| {
                s.rail_tab = RailTab::Changes;
                let lines = "let _ = client.send(request).await?;\n".repeat(40);
                let files = (0..400)
                    .map(|i| FileDiff::from_texts(format!("src/client/reconnect_{i}.rs"), "", &lines))
                    .collect();
                s.land_changes(
                    s.rail_req,
                    &s.workspace_root().unwrap(),
                    "feature/reconnect".into(),
                    files,
                    431,
                    Vec::new(),
                );
            });
            capture(&mut rt, "changes");
            assert!(texts_in(&rt, "changes-head").iter().any(|t| t.contains("400 of 431")));
            rt.update(|s, tx| {
                s.rail_tab = RailTab::Terminal;
                for _ in 0..crate::terminal::MAX_FOLDER_SHELLS {
                    s.new_terminal();
                }
                s.term_find_open = true;
                s.term_find = rune::TextEdit::new("molly");
                s.reveal_active_tab(tx);
            });
            capture(&mut rt, "terminal");
            for key in ["terminal-find-bar", "terminal-screen", "terminal-tab-add"] {
                let [x, y, w, h] = rect_of(&rt, key);
                assert!(x >= 0.0 && x + w <= width && y >= 0.0 && y + h <= height, "{width} {key}: {x} {y} {w} {h}");
            }
        }
    }
}

#[test]
fn form_defaults_and_expired_edits_survive_without_disclosing_secrets() {
    use crate::agent::forms::{FormDraft, form_content, form_fields};
    use crate::thread::{FormState, Item, Thread};
    use serde_json::json;
    let fields = form_fields(&json!({"properties": {
        "name": {"type":"string","default":"example"},
        "count": {"type":"integer","default":7},
        "code": {"type":"integer","writeOnly":true},
        "password": {"type":"string","format":"password"}
    }}));
    let mut draft = FormDraft::default();
    draft.texts.insert("code".into(), rune::TextEdit::new("193456"));
    draft.texts.insert("password".into(), rune::TextEdit::new(" preserve spaces "));
    let (content, shown) = form_content(&fields, &draft).unwrap();
    assert_eq!(content, json!({"name":"example","count":7,"code":193456,"password":" preserve spaces "}));
    assert_eq!(shown.iter().filter(|(_, v)| v == "••••••").count(), 2);
    draft.texts.insert("name".into(), rune::TextEdit::new(""));
    assert!(form_content(&fields, &draft).unwrap().0.get("name").is_none());

    let mut s = hermetic();
    let mut t = Thread::new(1, "Chat".into(), None);
    t.push(Item::Form {
        request_id: "input".into(),
        source: "Tool".into(),
        fields,
        message: "Details".into(),
        url: None,
        state: FormState::Pending,
        answers: Vec::new(),
    });
    s.threads.push(t);
    s.form_text(1, "input", "name").unwrap().replace_text("work in progress");
    s.form_text(1, "input", "code").unwrap().replace_text("193456");
    s.form_text(1, "input", "password").unwrap().replace_text("private input");
    let root = std::env::temp_dir().join(format!("molly-form-{}", std::process::id()));
    let (store, _) = crate::store::Store::open_at(root.clone());
    s.store = Some(store);
    s.persist_now();
    assert!(s.store.as_ref().unwrap().barrier().recv().unwrap());
    let json = std::fs::read_to_string(root.join("workspace.json")).unwrap();
    assert!(!json.contains("193456") && !json.contains("private input"));
    // Crash recovery has no opportunity to call shutdown on the original process.
    let mut recovered = hermetic();
    recovered.apply_workspace(crate::store::Store::open_at(root.clone()).1);
    assert!(matches!(&recovered.threads[0].items[0], Item::Form { state: FormState::Expired, answers, .. }
        if answers == &[("Name".into(), "work in progress".into())]));
    assert!(recovered.form_drafts.is_empty());
    s.shutdown();
    assert!(s.form_drafts.is_empty());
    drop(s);
    let (_, loaded) = crate::store::Store::open_at(root.clone());
    let items = &loaded.timelines[&1];
    let saved = serde_json::to_string(items).unwrap();
    assert!(!saved.contains("193456") && !saved.contains("private input"));
    let _ = std::fs::remove_dir_all(root);
    assert!(matches!(&items[0], Item::Form { state: FormState::Expired, answers, .. }
        if answers == &[("Name".into(), "work in progress".into())]));
}

/// The line of work is over what the agent said, so a long answer would leave its end above the page.
#[test]
fn trouble_is_said_where_the_reading_stopped() {
    for (scene, under) in [
        (crate::pages::trail_scenes::trouble_long as fn(&mut Molly), true),
        (|s| crate::scene_trouble(s, false, 2), false),
    ] {
        let mut s = hermetic();
        scene(&mut s);
        let mut rt = Runtime::new(s, view, (1240.0, 780.0), Env::new(false, 1.0));
        rt.settle_all();
        rt.frame(0.0);
        let button = rt.find("notice-continue-4").or_else(|| rt.find("notice-continue-3")).expect("one way on");
        let words = rt.find("said-3").or_else(|| rt.find("said-2")).expect("what it had said");
        assert_eq!(button.1 > words.1, under);
    }
}

/// The connection dropped in the middle of an answer and came back: both halves are the answer, and
/// the line over the work is about the work again.
#[test]
fn an_answer_that_was_cut_off_is_read_whole_once_it_goes_on() {
    use crate::thread::{Item, NoticeAction, Thread};
    let mut s = hermetic();
    let mut t = Thread::new(1, "Tides".into(), None);
    let says = |text: &str| Item::Assistant { text: text.into() };
    t.push(Item::User { text: "tides".into(), attachments: Vec::new(), context: Vec::new(), checkpoint: None });
    t.push(says("The tide turns at noon, and"));
    t.push(Item::Notice {
        text: "API Error: Connection refused (ECONNREFUSED)".into(),
        error: true,
        action: Some(NoticeAction::SendAgain),
    });
    s.threads.push(t);
    s.active_thread = Some(1);
    let mut rt = Runtime::new(s, view, (1100.0, 780.0), Env::new(false, 1.0));
    let shown = |rt: &mut Runtime<Molly>| {
        rt.settle_all();
        rt.frame(0.0);
        rt.accessibility_json().to_string()
    };
    let page = shown(&mut rt);
    assert!(page.contains("The tide turns at noon, and") && page.contains("connect"));
    rt.update(|s, _| {
        let t = &mut s.threads[0];
        if let Some(Item::Notice { action, .. }) = t.items.last_mut() {
            *action = None;
        }
        t.push(says("the boats go out with it."));
    });
    let page = shown(&mut rt);
    assert!(page.contains("The tide turns at noon, and") && page.contains("the boats go out with it."));
    assert!(!page.contains("Check your internet connection"));
}

#[test]
fn interrupted_chats_keep_their_recovery_actions_at_each_width() {
    for (width, height) in [(840.0, 600.0), (1100.0, 720.0), (1440.0, 900.0)] {
        for (theme, mode) in [("light", ColorMode::Light), ("dark", ColorMode::Dark)] {
            for (name, action) in [
                ("missing", "Choose a folder"),
                ("silent", "Continue"),
                ("signin", "Finish signing in"),
                ("retry", "Trying again"),
                ("form", "Decline"),
                ("draft", "Unsent draft"),
            ] {
                let mut s = hermetic();
                match name {
                    "missing" => crate::scene_folder_missing(&mut s, false),
                    "silent" => crate::scene_agent_silent(&mut s, false),
                    "signin" => crate::scene_agent_sign_in(&mut s, false),
                    "retry" => {
                        crate::scene_agent_retrying(&mut s, false);
                        s.agents.fake_busy(1, "claude");
                    }
                    _ => {
                        crate::scene_form(&mut s);
                        if name == "draft" {
                            s.form_text(1, "f1", "repo").unwrap().replace_text("acme/client");
                            s.retire_form_drafts();
                        }
                    }
                }
                s.settings.color_mode = mode;
                let mut rt = Runtime::new(s, view, (width, height), Env::new(false, 1.0));
                rt.set_system_reduced_motion(true);
                for _ in 0..4 {
                    rt.frame(0.016);
                }
                snap_window(&mut rt, &format!("recovery-{width}-{theme}-{name}"));
                if name == "retry" {
                    assert!(rt.find("composer-stop").is_some());
                }
                let words = texts_in(&rt, "main-sheet");
                assert!(words.iter().any(|t| t.contains(action)), "{name} {width} {words:?}");
            }
        }
    }
}

#[test]
fn folded_projects_stay_out_of_ranges_and_keyboard_switching() {
    use crate::thread::Thread;
    let mut rt = keyed_runtime();
    rt.update(|s, _| {
        for id in [3, 2, 1] {
            s.projects.push(crate::state::Project {
                id,
                name: format!("Project {id}"),
                path: format!("/missing-{id}"),
            });
            s.threads.push(Thread::new(id, format!("Review {id}"), Some(id)));
        }
        s.threads.push(Thread::new(4, "Notes".into(), None));
        s.collapsed_projects.insert(2);
        s.open_chat(3);
        assert_eq!(s.sidebar_order(), [3, 1, 4]);
        s.click_chat(4, Mods { shift: true, ..Mods::default() });
        assert_eq!(s.selected_chats.iter().copied().collect::<Vec<_>>(), [1, 3, 4]);
    });
    rt.frame(0.0);
    let chord = Mods { alt: true, ..cmd() };
    press(&mut rt, Key::Down, chord);
    assert_eq!((rt.state.active_thread, rt.state.active_project), (Some(1), Some(1)));
    assert!(rt.state.selected_chats.is_empty());
    press(&mut rt, Key::Down, chord);
    assert_eq!((rt.state.active_thread, rt.state.active_project), (Some(4), None));
    press(&mut rt, Key::Up, chord);
    assert_eq!(rt.state.active_thread, Some(1));
}

#[test]
fn unread_survives_settings_and_opening_from_search_follows_the_project() {
    let mut rt = runtime();
    rt.update(|s, _| {
        s.projects.push(crate::state::Project { id: 7, name: "Client".into(), path: "/missing-client".into() });
        s.threads.push(crate::thread::Thread::new(1, "Fix login".into(), Some(7)));
        s.active_thread = Some(1);
        s.open_settings(SettingsSection::General);
        s.threads[0].unread = true;
        s.drain_agent_events();
        assert!(s.threads[0].unread);
        let saved = serde_json::to_string(&s.threads[0]).unwrap();
        assert!(serde_json::from_str::<crate::thread::Thread>(&saved).unwrap().unread);
        s.open_palette();
    });
    rt.frame(0.0);
    click(&mut rt, "cmd-thread-1");
    assert_eq!(rt.state.active_project, Some(7));
    assert!(!rt.state.threads[0].unread);
}

fn work_in_flight() -> Molly {
    use crate::thread::{Item, Thread, ThreadStatus};
    let mut s = hermetic();
    crate::scene_models(&mut s);
    s.projects.push(crate::state::Project { id: 1, name: "Client".into(), path: "/missing-client".into() });
    s.active_project = Some(1);
    let mut request = Thread::new(1, "Move sign-in to the system browser".into(), Some(1));
    request.provider = "claude".into();
    request.status = ThreadStatus::Waiting;
    request.push(Item::Approval {
        request_id: "1".into(),
        tool: "Bash".into(),
        summary: "Run tests".into(),
        detail: String::new(),
        state: crate::thread::ApprovalState::Pending,
        options: vec![],
        diffs: vec![],
        choice: None,
    });
    let mut busy = Thread::new(2, "Check keyboard navigation".into(), Some(1));
    busy.status = ThreadStatus::Working;
    busy.provider = "codex".into();
    busy.turn_since = Some(crate::clock::now() - 140);
    busy.preparing = Some("Making its own copy".into());
    let mut reply = Thread::new(3, "Retry interrupted downloads".into(), Some(1));
    reply.provider = "opencode".into();
    reply.unread = true;
    reply.push(Item::Assistant { text: "The download now resumes at the first missing byte.".into() });
    s.threads.extend([reply, busy, request]);
    s
}

#[test]
fn resume_prioritizes_the_request_and_returns_to_the_chat() {
    let mut rt = Runtime::new(work_in_flight(), view, (840.0, 600.0), Env::new(false, 1.0));
    rt.on_key = Some(crate::shell::on_key);
    rt.poll = Some(crate::poll);
    rt.set_system_reduced_motion(true);
    rt.frame(0.0);
    assert!(rt.find("launch-recent").is_none(), "the sidebar shows all three");
    rt.update(|s, _| s.sidebar.set_open(false));
    rt.frame(0.016);
    assert!(rect_of(&rt, "resume-1")[1] < rect_of(&rt, "resume-2")[1]);
    assert!(rect_of(&rt, "resume-1")[1] < rect_of(&rt, "resume-3")[1]);
    let row = texts_in(&rt, "resume-1");
    assert!(row.iter().any(|t| t.contains("Run this command?")), "{row:?}");
    assert!(a11y_node(&rt, "resume-1")["name"].as_str().unwrap().contains("Run this command?"));
    let composer = rect_of(&rt, "composer-surface");
    assert!(composer[2] <= crate::theme::DRAFT_W + 0.5, "the new-chat box matches the reply width: {composer:?}");
    snap_window(&mut rt, "launch-resume");
    rt.update(|_, tx| tx.focus("resume-1", true));
    rt.frame(0.016);
    press(&mut rt, Key::Text(" ".into()), Mods::default());
    assert_eq!(rt.state.active_thread, Some(1));
    click(&mut rt, "composer-input");
    press(&mut rt, Key::Down, Mods::default());
    assert!(composer_focused(&mut rt));
}

#[test]
fn navigation_icons_share_a_center_line_and_label_inset() {
    let rt = runtime();
    let elements = rt.elements();
    for key in ["nav-new-chat", "nav-search", "nav-pull-requests", "sidebar-open-folder", "sidebar-clone-github"] {
        let [x, y, _, h] = rect_of(&rt, key);
        let prefix = format!("/{key}/");
        let child = |role: &str| elements.iter().find(|e| e.role == role && e.path.contains(&prefix)).unwrap().rect;
        let [left, top, w, height] = child("icon");
        assert_eq!([w, height], [16.0, 16.0], "{key}");
        assert_eq!(top + height / 2.0, y + h / 2.0, "{key}");
        assert_eq!(left - x, 8.0, "{key}");
        assert_eq!(child("text")[0] - left - w, 8.0, "{key}");
    }
}

#[test]
fn navigation_fits_the_smallest_sidebar_and_returns_to_new_chat() {
    let empty = runtime();
    let [x, y, w, h] = rect_of(&empty, "nav-new-chat");
    for (i, key) in ["nav-search", "nav-pull-requests", "sidebar-open-folder"].iter().enumerate() {
        assert_eq!(rect_of(&empty, key), [x, y + (i + 1) as f32 * 32.0, w, h]);
    }
    for light in [false, true] {
        let mut s = hermetic();
        crate::scene_subagents(&mut s, light);
        let mut rt = Runtime::new(s, view, (840.0, 600.0), Env::new(false, 1.0));
        rt.set_system_reduced_motion(true);
        rt.frame(0.0);
        let sheet = rect_of(&rt, "main-sheet");
        let [_, _, w, h] = rect_of(&rt, "subagents-1");
        assert!(w >= 24.0 && h >= 24.0);
        for key in ["nav-new-chat", "nav-search", "nav-pull-requests", "sidebar-settings"] {
            let [x, y, w, h] = rect_of(&rt, key);
            assert!(w >= 24.0 && h >= 24.0 && x >= 0.0 && y >= 0.0);
            assert!(x + w <= crate::theme::SIDEBAR_MIN_W && y + h <= 600.0, "{key}");
        }
        click(&mut rt, "nav-new-chat");
        assert_eq!(rect_of(&rt, "main-sheet"), sheet);
        assert!(rt.state.active_thread.is_none());
        assert!(rt.find("composer-input").is_some());
    }
}

#[test]
fn workspace_and_setup_adapt_to_the_available_space() {
    for (width, height) in [(840.0, 600.0), (1100.0, 720.0), (1440.0, 900.0)] {
        for (theme, mode) in [("light", ColorMode::Light), ("dark", ColorMode::Dark)] {
            let mut s = work_in_flight();
            s.settings.color_mode = mode;
            let mut rt = Runtime::new(s, view, (width, height), Env::new(false, 1.0));
            rt.set_system_reduced_motion(true);
            let capture = |rt: &mut Runtime<Molly>, name: &str| {
                for _ in 0..3 {
                    rt.frame(0.016);
                }
                snap_window(rt, &format!("desk-{width}-{theme}-{name}"));
            };
            capture(&mut rt, "home");
            rt.update(|s, _| {
                s.threads.clear();
                s.projects.clear();
                s.active_project = None;
            });
            capture(&mut rt, "new");
            rt.update(|s, _| {
                crate::onboarding::scenes::signed_out(s);
                s.settings.color_mode = mode;
            });
            capture(&mut rt, "no-agent");
            rt.update(|s, _| crate::onboarding::scenes::sheet(s));
            capture(&mut rt, "agents");
        }
    }
}

#[test]
fn resuming_a_pending_worktree_keeps_held_messages_in_order() {
    use crate::thread::{Prompt, Thread};
    let mut s = hermetic();
    s.defer_jobs();
    let mut t = Thread::new(1, "Pending checkout".into(), None);
    t.worktree_pending = true;
    t.held.extend(["first", "second", "third"].map(|text| Prompt::new(text, vec![])));
    s.threads.push(t);
    s.resume_held();
    let t = &s.threads[0];
    assert!(t.preparing.is_some());
    assert_eq!(t.held.iter().map(|prompt| prompt.text.as_str()).collect::<Vec<_>>(), ["first", "second", "third"]);
}

#[test]
fn worktree_turns_never_fall_back_to_home_or_the_project_without_consent() {
    use crate::thread::{Item, NoticeAction};
    let mut s = hermetic();
    s.env_mode = EnvMode::Worktree;
    s.composer.text = "Make changes".into();
    s.send_composer();
    assert!(s.threads.is_empty() && s.pick_folder);
    assert_eq!(s.composer.text, "Make changes");
    s.pick_folder = false;
    let dir = std::env::temp_dir().join(format!("molly-new-worktree-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    s.open_project_folder(&dir);
    s.defer_jobs();
    s.send_composer();
    let id = s.threads[0].id;
    assert!(s.threads[0].worktree_pending && s.threads[0].cwd.is_none());
    let serialized = serde_json::to_string(&s.threads[0]).unwrap();
    s.threads[0] = serde_json::from_str(&serialized).unwrap();
    s.resume_held();
    assert!(s.threads[0].preparing.is_some() && s.threads[0].cwd.is_none());
    s.worktree_ready(id, 0, Err("Checkout failed.".into()));
    let t = &s.threads[0];
    assert!(t.waiting_for_folder() && t.held.len() == 1 && !s.agents.is_running(id));
    let notice = t
        .items
        .iter()
        .position(|i| matches!(i, Item::Notice { action: Some(NoticeAction::WorktreeFailed), .. }))
        .unwrap();
    assert_eq!(s.workspace_root(), None);
    assert_eq!(s.terminal_cwd(), None);
    s.new_terminal();
    assert!(s.shells.is_empty());
    s.retry_worktree(id, notice);
    s.cancel_held_message(id, notice);
    assert_eq!(s.threads[0].held.len(), 1);
    s.work_in_project(id, notice);
    assert!(s.threads[0].worktree_pending && s.threads[0].cwd.is_none());
    s.worktree_ready(id, 0, Err("Checkout failed.".into()));
    s.work_in_project(id, s.threads[0].items.len() - 1);
    assert_eq!(s.threads[0].cwd.as_deref(), dir.to_str());
    assert!(!s.threads[0].worktree_pending);
    assert_eq!(s.workspace_root().as_deref(), dir.to_str());
    assert_eq!(s.terminal_cwd().as_deref(), dir.to_str());
    let _ = std::fs::remove_dir(&dir);
}

#[test]
fn worktree_mode_is_disabled_for_a_known_non_git_project() {
    let root = std::env::temp_dir().join(format!("molly-no-worktree-{}", std::process::id()));
    std::fs::create_dir(&root).unwrap();
    for (theme, mode) in [("light", ColorMode::Light), ("dark", ColorMode::Dark)] {
        let mut rt = keyed_runtime();
        rt.update(|s, _| {
            agents_on(s);
            s.settings.color_mode = mode;
            s.projects.push(crate::state::Project {
                id: 1,
                name: "Plain folder".into(),
                path: root.to_string_lossy().into_owned(),
            });
            s.select_project(Some(1));
        });
        rt.frame(0.0);
        click(&mut rt, "launch-own-copy");
        assert_eq!(rt.state.env_mode, EnvMode::Local);
        snap_window(&mut rt, &format!("worktree-disabled-{theme}"));
        // On from Settings, it can still be turned off here.
        rt.update(|s, _| s.env_mode = EnvMode::Worktree);
        rt.frame(0.0);
        click(&mut rt, "launch-own-copy");
        assert_eq!(rt.state.env_mode, EnvMode::Local);
        // The home folder has nothing to copy.
        rt.update(|s, _| s.select_project(None));
        rt.frame(0.0);
        assert!(rt.find("launch-own-copy").is_none());
    }
    std::fs::remove_dir(&root).unwrap();
}

#[test]
fn destination_filter_appears_above_eight_projects_and_resets_on_reopen() {
    for (theme, mode) in [("light", ColorMode::Light), ("dark", ColorMode::Dark)] {
        let mut rt = keyed_runtime();
        rt.update(|s, _| {
            agents_on(s);
            s.settings.color_mode = mode;
            s.projects.extend((1..=8).map(|id| crate::state::Project {
                id,
                name: format!("Project {id}"),
                path: format!("/scratch/project-{id}"),
            }));
        });
        rt.frame(0.0);
        click(&mut rt, "launch-project");
        assert!(rt.find("env-project-filter").is_none());
        press(&mut rt, Key::Escape, Mods::default());
        rt.update(|s, _| {
            s.projects.push(crate::state::Project {
                id: 9,
                name: "Release Tools".into(),
                path: "/scratch/release-tools".into(),
            })
        });
        rt.frame(0.0);
        click(&mut rt, "launch-project");
        assert!(rt.find("env-project-filter").is_some());
        press(&mut rt, Key::Text("RELEASE".into()), Mods::default());
        assert!(rt.find("env-proj-1").is_none());
        assert!(rt.find("env-proj-9").is_some());
        snap_window(&mut rt, &format!("destination-filter-{theme}"));
        click(&mut rt, "env-proj-9");
        assert_eq!(rt.state.active_project, Some(9));
        click(&mut rt, "launch-project");
        assert!(rt.find("env-proj-1").is_some());
    }
}

#[test]
fn launch_switches_projects_without_losing_the_draft_or_showing_hidden_chats() {
    use crate::state::Project;
    let mut rt = Runtime::new(work_in_flight(), view, (840.0, 600.0), Env::new(false, 1.0));
    rt.set_system_reduced_motion(true);
    rt.update(|s, _| {
        s.defer_jobs();
        s.composer.text = "Review these files".into();
        for id in 2..=40 {
            s.projects.push(Project {
                id,
                name: format!("Long folder name {id} {}", "x".repeat(80)),
                path: format!("/missing-{id}"),
            });
        }
        let mut chat = crate::thread::Thread::new(9, "Archive".into(), Some(40));
        chat.archived = true;
        s.threads.push(chat);
    });
    rt.frame(0.0);
    assert!(rt.find("resume-1").is_none(), "the sidebar shows it");
    rt.update(|s, _| s.sidebar.set_open(false));
    rt.frame(0.016);
    assert!(a11y_node(&rt, "resume-1")["name"].as_str().unwrap().contains("Run this command?"));
    click(&mut rt, "launch-project");
    let [_, y, _, h] = rect_of(&rt, "popover-env");
    assert!(y >= 0.0 && y + h <= 600.0);
    click(&mut rt, "env-proj-40");
    assert_eq!(rt.state.active_project, Some(40));
    assert!(rt.find("launch-recent").is_none());
    assert_eq!(rt.state.composer.text, "Review these files");
    click(&mut rt, "launch-project");
    click(&mut rt, "env-proj-1");
    click(&mut rt, "resume-3");
    assert_eq!(rt.state.active_thread, Some(3));
}

#[test]
fn reviews_surface_failed_checks_and_change_requests_once_and_recover_from_long_queries() {
    for (width, height) in [(840.0, 600.0), (1100.0, 720.0), (1440.0, 900.0)] {
        for (theme, mode) in [("light", ColorMode::Light), ("dark", ColorMode::Dark)] {
            let mut s = hermetic();
            crate::pull_requests::scene(&mut s, false);
            s.settings.color_mode = mode;
            let mut rt = Runtime::new(s, view, (width, height), Env::new(false, 1.0));
            rt.set_system_reduced_motion(true);
            for _ in 0..3 {
                rt.frame(0.016);
            }
            snap_window(&mut rt, &format!("desk-{width}-{theme}-prs"));
            let normal = rect_of(&rt, "pr-row-401")[1];
            for id in [412, 409, 388] {
                assert!(
                    rect_of(&rt, &format!("pr-row-{id}"))[1] < normal,
                    "a draft of someone else's waits below what needs you"
                );
            }
            rt.update(|s, _| s.pr_search = rune::TextEdit::new("字".repeat(8000)));
            rt.frame(0.016);
            let [x, _, w, _] = rect_of(&rt, "pr-refresh");
            assert!(x + w < width);
            click(&mut rt, "pr-clear-search");
            assert!(rt.find("pr-row-409").is_some());
        }
    }
}

#[test]
fn file_mentions_scroll_with_the_keyboard_and_follow_the_checkout_with_files_closed() {
    for (width, height) in [(840.0, 600.0), (1100.0, 720.0), (1440.0, 900.0)] {
        for (theme, mode) in [("light", ColorMode::Light), ("dark", ColorMode::Dark)] {
            let mut s = hermetic();
            s.settings.color_mode = mode;
            s.threads.push(crate::thread::Thread::new(1, "Checkout".into(), None));
            s.active_thread = Some(1);
            s.files_index = (0..2000).map(|n| format!("src/feature_{n:04}.rs")).collect();
            s.composer = rune::TextEdit::new("@feature");
            let mut rt = Runtime::new(s, view, (width, height), Env::new(false, 1.0));
            rt.set_system_reduced_motion(true);
            rt.frame(0.016);
            rt.update(|_, tx| tx.focus(crate::browser::COMPOSER_KEY, false));
            rt.frame(0.016);
            for _ in 0..7 {
                press(&mut rt, Key::Down, Mods::default());
            }
            for _ in 0..12 {
                rt.frame(0.016);
            }
            snap_window(&mut rt, &format!("desk-{width}-{theme}-mentions"));
            assert_eq!(rt.state.mention_sel, 7);
            let [_, top, _, h] = rect_of(&rt, "file-mentions");
            let [_, y, _, row_h] = rect_of(&rt, "mention-src/feature_0007.rs");
            assert!(
                top > 0.0 && h <= crate::theme::SUGGESTIONS_H && y >= top && y + row_h <= top + h + 1.0,
                "{top} {h} {y} {row_h}"
            );
            press(&mut rt, Key::Enter, Mods::default());
            assert_eq!(rt.state.composer.text, "@src/feature_0007.rs ");
            assert!(!rt.state.rail.is_open());
            rt.state.rail_tree_root = Some("/old".into());
            rt.state.threads[0].worktree_pending = true;
            assert!(rt.state.sync_files());
            assert!(rt.state.files_index.is_empty());
        }
    }
}

#[test]
fn broad_search_keeps_previews_bounded_and_reaches_the_last_result() {
    let mut rt = large_workspace(ColorMode::Light, 840.0, 600.0);
    rt.frame(0.016);
    rt.update(|s, tx| {
        s.palette_query = rune::TextEdit::new("request");
        s.search_messages();
        assert_eq!(s.search.hits.len(), 3000);
        assert_eq!(s.search.previews.len(), 40);
        s.jump_match(0, tx);
        s.step_match(true, tx);
        assert_eq!(s.message_match().unwrap().item, 0);
    });
    for _ in 0..10 {
        rt.frame(0.016);
    }
    let (_, y) = rt.find("matched-message").expect("the last match is mounted");
    assert!((0.0..600.0).contains(&y));
    rt.update(|s, _| {
        s.threads[0].push(crate::thread::Item::Assistant { text: format!("{} marker", "İ".repeat(140)) });
        s.palette_query = rune::TextEdit::new("marker");
        s.search_messages();
        assert!(s.search.previews[0].excerpt.contains("marker"));
    });
}

#[test]
fn file_states_keep_the_latest_request_and_recover_from_a_missing_folder() {
    use crate::files::PreviewState;
    let root = std::env::temp_dir().join(format!("molly-file-states-{}", std::process::id()));
    let path = root.join("report.rs");
    for (theme, mode) in [("light", ColorMode::Light), ("dark", ColorMode::Dark)] {
        let mut s = hermetic();
        s.settings.color_mode = mode;
        s.projects.push(crate::state::Project {
            id: 1,
            name: "Reports".into(),
            path: root.to_string_lossy().into_owned(),
        });
        s.select_project(Some(1));
        s.rail_tab = RailTab::Files;
        if !s.rail.is_open() {
            s.rail.toggle();
        }
        let mut rt = Runtime::new(s, view, (840.0, 600.0), Env::new(false, 1.0));
        rt.frame(0.016);
        assert!(rt.state.tree_issue.is_some());
        rt.update(|s, _| s.files_filter = rune::TextEdit::new("report"));
        rt.frame(0.016);
        assert!(rt.find("files-clear").is_none());
        std::fs::create_dir_all(&root).unwrap();
        std::fs::write(&path, "test").unwrap();
        click(&mut rt, "files-retry-search");
        rt.update(|s, _| {
            s.defer_jobs();
            s.open_rail_file(path.to_str().unwrap());
            s.open_rail_file(root.join("gone.rs").to_str().unwrap());
            s.finish_first_job();
        });
        rt.frame(0.016);
        assert_eq!(rt.state.rail_preview.as_ref().unwrap().state, PreviewState::Loading);
        assert!(rt.find("files-read-again").is_none());
        rt.update(|s, _| s.finish_jobs());
        rt.frame(0.016);
        snap_window(&mut rt, &format!("file-failure-{theme}"));
        assert!(matches!(rt.state.rail_preview.as_ref().unwrap().state, PreviewState::Failed(_)));
        std::fs::write(root.join("gone.rs"), "back").unwrap();
        click(&mut rt, "files-read-again");
        assert_eq!(rt.state.rail_preview.as_ref().unwrap().edit.text, "back");
        rt.update(|s, _| s.open_rail_file_at(path.to_str().unwrap(), Some(200)));
        rt.frame(0.016);
        assert!(rt.find("files-note").is_some());
        std::fs::remove_dir_all(&root).unwrap();
    }
}

#[test]
fn pull_request_refresh_distinguishes_previous_results_from_an_empty_answer() {
    use crate::pull_requests::PrError;
    for width in [840, 1100, 1440] {
        for (theme, mode) in [("light", ColorMode::Light), ("dark", ColorMode::Dark)] {
            let mut s = hermetic();
            crate::pull_requests::scene(&mut s, false);
            s.settings.color_mode = mode;
            let key = s.pr_key().unwrap();
            s.prs.pending.insert(key.clone());
            let mut rt = Runtime::new(s, view, (width as f32, 640.0), Env::new(false, 1.0));
            rt.frame(0.016);
            assert!(
                rt.find("pr-cached").is_none() && rt.find("pr-row-412").is_some(),
                "the rows stay, and nothing pushes them down"
            );
            rt.update(|s, _| {
                s.prs.finish(
                    key.clone(),
                    Err(PrError::Failed("Can’t reach GitHub. Check your connection or VPN and try again.".into())),
                )
            });
            rt.frame(0.016);
            assert!(rt.find("pr-row-412").is_some() && rt.find("pr-cached").is_some());
            snap_window(&mut rt, &format!("stale-{width}-{theme}"));
            rt.update(|s, _| s.prs.finish(key.clone(), Ok(vec![])));
            rt.frame(0.016);
            assert!(rt.find("pr-cached").is_none() && rt.find("pr-empty").is_some());
            rt.update(|s, _| {
                s.prs.pending.insert(key.clone());
            });
            rt.frame(0.016);
            assert!(rt.find("pr-loading").is_some() && rt.find("pr-empty").is_none());
            rt.update(|s, _| s.prs.finish(key.clone(), Err(PrError::SignedOut)));
            rt.frame(0.016);
            assert!(rt.find("pr-sign-in").is_some());
        }
    }
}

#[test]
fn keyboard_pairing_reveals_failure_at_minimum_size() {
    let mut s = hermetic();
    s.open_settings(SettingsSection::Providers);
    s.defer_jobs();
    let mut rt = minimum_window(s);
    rt.poll = Some(crate::poll);
    click(&mut rt, "host-setup");
    rt.update(|s, tx| {
        s.host_address = rune::TextEdit::new("/missing/molly-test-host.sock");
        s.host_code = rune::TextEdit::new("123456");
        tx.focus("host-code", true);
    });
    rt.frame(0.016);
    press(&mut rt, Key::Enter, Mods::default());
    assert!(matches!(rt.state.pairing, crate::hosts::Pairing::Waiting));
    rt.update(|s, _| s.finish_jobs());
    for _ in 0..4 {
        rt.frame(0.016);
    }
    let error = rect_of(&rt, "host-error");
    let pane = rect_of(&rt, "settings-scroll-Agents");
    assert!(
        error[1] >= pane[1] && error[1] + error[3] <= pane[1] + pane[3] + 0.5,
        "pairing failure {error:?} must be visible inside Agents {pane:?}"
    );
}

#[test]
fn pairing_validates_waits_and_recovers_without_retaining_the_code() {
    let mut rt = runtime();
    rt.update(|s, _| {
        s.open_settings(SettingsSection::Providers);
        s.defer_jobs();
    });
    rt.frame(0.016);
    assert!(rt.find("host-code").is_none());
    click(&mut rt, "host-setup");
    click(&mut rt, "host-pair");
    assert!(rt.find("host-error").is_some());
    rt.update(|s, _| {
        s.host_address = rune::TextEdit::new("/missing/molly-test-host.sock");
        s.host_code = rune::TextEdit::new("123456");
        s.pair_host();
        s.pair_host();
    });
    rt.frame(0.016);
    assert!(rt.find("host-waiting").is_some() && rt.find("host-pair").is_none());
    assert!(rt.state.host_code.text.is_empty());
    rt.update(|s, _| s.finish_jobs());
    rt.frame(0.016);
    assert!(rt.find("host-error").is_some() && rt.find("host-pair").is_some());
    assert_eq!(rt.state.host_address.text, "/missing/molly-test-host.sock");
    assert!(rt.state.hosts.is_empty());
}

#[test]
fn an_agent_that_signs_in_with_the_first_message_needs_no_setup() {
    use crate::pages::welcome::AgentAuth;
    let mut s = hermetic();
    let p = s.providers.iter_mut().find(|p| p.id == "opencode").unwrap();
    p.enabled = true;
    p.installed = true;
    p.path = Some("/fixture/opencode".into());
    s.agent_auth.insert("opencode", AgentAuth { signed_in: Some(false), checking: false });
    s.sign_in_agent("opencode");
    assert_eq!(s.composer_agent(), Some("opencode"));
    assert_eq!(s.missing_agent(None), None);
    s.providers.iter_mut().find(|p| p.id == "opencode").unwrap().enabled = false;
    assert_eq!(s.missing_agent(None), Some(crate::onboarding::sheet::Missing::Any));
}

#[test]
fn recovery_toasts_clear_the_alert_on_every_frame() {
    for (width, height) in [(560.0, 480.0), (1024.0, 640.0), (1440.0, 900.0)] {
        let mut s = hermetic();
        crate::scene_newer_workspace(&mut s);
        let mut rt = Runtime::new(s, view, (width, height), Env::new(false, 1.0));
        rt.frame(0.0);
        rt.settle_all();
        rt.update(|s, _| {
            s.composer = rune::TextEdit::new("Keep this message.");
            s.submit_composer();
        });
        for frame in 0..24 {
            rt.frame(1.0 / 60.0);
            let [_, y, _, h] = rect_of(&rt, "chat-news");
            let [_, top, _, tall] = rect_of(&rt, "workspace-save-error");
            assert!(
                y + h <= top || y >= top + tall,
                "toast at {y} to {} covers the alert at {top} to {} on frame {frame}",
                y + h,
                top + tall
            );
        }
    }
}

#[test]
fn checking_for_an_update_keeps_keyboard_focus_on_the_recovery_action() {
    let mut s = hermetic();
    crate::scene_newer_workspace(&mut s);
    let mut rt = Runtime::new(s, view, (1024.0, 640.0), Env::new(false, 1.0));
    rt.set_full_keyboard_access(false);
    rt.set_tab_visits_controls(false);
    rt.frame(0.0);
    rt.update(|_, tx| tx.focus("storage-reveal", true));
    press(&mut rt, Key::Tab, Mods::default());
    for checking in [false, true, false] {
        rt.update(|s, _| s.update_checking = checking);
        rt.frame(0.0);
        rt.update(|_, tx| assert_eq!(tx.focused(), Some("storage-update"), "checking={checking}"));
    }
    rt.update(|s, tx| {
        s.update_checking = true;
        tx.focus("storage-reveal", true);
    });
    rt.frame(0.0);
    press(&mut rt, Key::Tab, Mods::default());
    rt.update(|_, tx| assert_ne!(tx.focused(), Some("storage-update")));
}

#[test]
fn read_only_workspaces_offer_draft_copy_and_an_update_without_agent_setup() {
    for width in [560.0, 1024.0, 1440.0] {
        let mut s = hermetic();
        crate::scene_newer_workspace(&mut s);
        s.update_fetch = || {
            Ok(Some(crate::updates::Update {
                version: "9.0.0".into(),
                url: "https://github.com/trymolly-ai/molly/releases/tag/v9.0.0".into(),
                installer: None,
            }))
        };
        let mut rt = Runtime::new(s, view, (width, 640.0), Env::new(false, 1.0));
        rt.frame(0.0);
        rt.settle_all();
        assert!(rt.find("launch-heading").is_some() && rt.find("launch-project").is_none());
        assert!(rt.find("storage-reveal").is_some());
        assert!(rt.find("copy-draft").is_none());
        let before = rect_of(&rt, "storage-update");
        let draft = "Keep the original text.\n  Including spaces.";
        rt.state.composer = rune::TextEdit::new(draft);
        rt.frame(0.0);
        click(&mut rt, "copy-draft");
        assert_eq!(rt.state.pending_copy.as_deref(), Some(draft));
        assert_eq!(rt.state.composer.text, draft);
        // Text typed in other chats is just as unsaved.
        rt.state.drafts.insert(
            Some(99),
            crate::drafts::Draft { thread: Some(99), text: "No such chat".into(), ..Default::default() },
        );
        let mut other = crate::thread::Thread::new(41, "Other chat".into(), None);
        other.notice("History", false);
        rt.state.threads.push(other);
        rt.state
            .drafts
            .insert(Some(41), crate::drafts::Draft { thread: Some(41), text: "And this".into(), ..Default::default() });
        rt.frame(0.0);
        click(&mut rt, "copy-draft");
        let copied = rt.state.pending_copy.clone().unwrap();
        assert!(
            copied.contains(draft) && copied.contains("Other chat\nAnd this") && !copied.contains("No such chat"),
            "{copied}"
        );
        rt.state.threads.retain(|t| t.id != 41);
        rt.state.drafts.clear();
        rt.frame(0.0);
        click(&mut rt, "storage-update");
        assert!(rt.state.update.is_some());
        assert!(rt.find("sidebar-update").is_none());
        assert!(rt.find("toast-view-update").is_none());
        rt.settle_all();
        rt.frame(0.0);
        rt.settle_all();
        assert_eq!(rect_of(&rt, "storage-update"), before);
        click(&mut rt, "storage-update");
        assert_eq!(rt.state.overlay, Some(Overlay::Update));
        assert!(rt.state.store.as_ref().unwrap().write_protected());
    }
}

#[test]
fn unsaved_changes_remain_visible_alongside_undo() {
    for (width, height) in [(840, 600), (1100, 720), (1440, 900)] {
        for (theme, mode) in [("light", ColorMode::Light), ("dark", ColorMode::Dark)] {
            let mut rt = large_workspace(mode, width as f32, height as f32);
            let root = std::env::temp_dir().join(format!("molly-full-{}", uuid::Uuid::now_v7()));
            let (mut store, _) = crate::store::Store::open_at(root);
            store.failed = true;
            rt.state.store = Some(store);
            rt.state.notify_undo("Chat archived");
            rt.frame(0.0);
            snap_window(&mut rt, &format!("save-{width}-{theme}"));
            let [x, y, w, h] = rect_of(&rt, "workspace-save-error");
            assert!(x >= 0.0 && x + w <= width as f32 && y >= 0.0 && h >= 24.0);
            let [_, top, _, height] = rect_of(&rt, "chat-news");
            assert!(top + height <= y || top >= y + h, "one under the other");
            let [_, top, _, height] = rect_of(&rt, "timeline-stack");
            assert!(top + height <= y);
        }
    }
}

#[test]
#[ignore = "manual timing of streamed updates through Rune's chat surface"]
fn measure_streaming_frames() {
    use std::time::Instant;
    for pairs in [1500, 12_000] {
        let mut rt = large_workspace(ColorMode::Dark, 1100.0, 720.0);
        let t = &mut rt.state.threads[0];
        for i in 1500..pairs {
            t.push(crate::thread::Item::User {
                text: format!("Question {i}"),
                attachments: vec![],
                context: vec![],
                checkpoint: None,
            });
            t.push(crate::thread::Item::Assistant { text: format!("Answer {i} with some text.") });
        }
        t.status = crate::thread::ThreadStatus::Working;
        rt.state.agents.fake_busy(1, "claude");
        let mut samples = vec![];
        for i in 0..110 {
            let start = Instant::now();
            rt.update(|s, _| s.threads[0].streaming.push_str(" word"));
            rt.frame(0.016);
            if i >= 10 {
                samples.push(start.elapsed().as_micros());
            }
        }
        assert!(rt.find(&format!("msg-{}", rt.state.threads[0].items.len())).is_some());
        samples.sort_unstable();
        eprintln!("{} messages, Rune frame microseconds median {} p95 {}", pairs * 2, samples[49], samples[94]);
    }
}

#[test]
#[ignore = "manual four-pane streaming frame timing"]
fn measure_split_streaming_frames() {
    use crate::thread::Item;
    let mut s = hermetic();
    crate::panes::scenes::grid(&mut s);
    for t in s.threads.iter_mut().take(4) {
        for i in 0..3000 {
            t.push(Item::Assistant { text: format!("Completed step {i}.") });
        }
        t.status = crate::thread::ThreadStatus::Working;
        s.agents.fake_busy(t.id, "claude");
    }
    let mut rt = Runtime::new(s, view, (1440.0, 900.0), Env::new(false, 1.0));
    let mut samples = Vec::new();
    for i in 0..120 {
        let start = std::time::Instant::now();
        rt.update(|s, _| {
            for t in s.threads.iter_mut().take(4) {
                t.streaming.push_str(" word");
            }
            s.composer.replace_text(format!("Draft {i}"));
        });
        rt.frame(1.0 / 60.0);
        if i >= 20 {
            samples.push(start.elapsed().as_micros());
        }
    }
    samples.sort_unstable();
    eprintln!("Four streaming panes with typing, frame us median {} p95 {}", samples[49], samples[94]);
}

#[test]
fn a_narrow_file_preview_can_browse_and_return_without_reopening_the_file() {
    let mut s = hermetic();
    crate::scene_files(&mut s, true);
    let mut rt = Runtime::new(s, view, (840.0, 600.0), Env::new(false, 1.0));
    rt.frame(0.016);
    assert!(rt.find("files-tree-pane").is_none());
    assert!(rt.find("nav-search").is_some() && rt.find("sidebar-add-project").is_some());
    assert!(rt.find("launch-search").is_none() && rt.find("launch-folder").is_none());
    let request = rt.state.rail_preview_req;
    click(&mut rt, "files-tree-toggle");
    assert!(rt.find("files-filter").is_some() && rt.find("files-viewer-head").is_none());
    click(&mut rt, "files-back-to-preview");
    assert!(rt.find("files-viewer-head").is_some());
    assert_eq!(rt.state.rail_preview_req, request);
    click(&mut rt, "files-tree-toggle");
    rt.update(|s, _| s.open_indexed_file("Cargo.toml"));
    rt.frame(0.016);
    assert!(rt.find("files-viewer-head").is_some());
    assert_eq!(rt.state.rail_preview.as_ref().unwrap().name, "Cargo.toml");
}

#[test]
fn file_tree_arrows_follow_the_hierarchy_and_enter_opens_the_focused_file() {
    let mut s = hermetic();
    crate::scene_files(&mut s, false);
    let root = std::env::temp_dir().join(format!("molly-tree-keys-{}", uuid::Uuid::now_v7()));
    let parent = root.join("client");
    std::fs::create_dir_all(&parent).unwrap();
    std::fs::write(parent.join("view.rs"), "// file tree target").unwrap();
    for n in 0..75 {
        std::fs::write(parent.join(format!("z{n:02}.rs")), "").unwrap();
    }
    s.projects[0].path = root.to_string_lossy().into();
    s.rebuild_rail_tree();
    let mut rt = Runtime::new(s, view, (840.0, 600.0), Env::new(false, 1.0));
    rt.frame(0.016);
    rt.update(|_, tx| tx.focus("files-filter", true));
    rt.frame(0.016);
    for key in [Key::Down, Key::Right, Key::Right, Key::Left, Key::Left] {
        press(&mut rt, key, Mods::default());
    }
    assert!(!rt.state.rail_tree[0].expanded);
    rt.update(|_, tx| assert_eq!(tx.focused(), Some("tree-node-0"), "focus after collapsing"));
    for key in [Key::Right, Key::End] {
        press(&mut rt, key, Mods::default());
    }
    for _ in 0..3 {
        rt.frame(0.016);
    }
    assert!(rt.find("tree-node-76").is_some(), "the last row was mounted");
    rt.update(|_, tx| assert_eq!(tx.focused(), Some("tree-node-76")));
    press(&mut rt, Key::Home, Mods::default());
    for _ in 0..3 {
        rt.frame(0.016);
    }
    rt.update(|_, tx| assert_eq!(tx.focused(), Some("tree-node-0")));
    press(&mut rt, Key::End, Mods::default());
    for _ in 0..3 {
        rt.frame(0.016);
    }
    press(&mut rt, Key::Left, Mods::default());
    for _ in 0..3 {
        rt.frame(0.016);
    }
    rt.update(|_, tx| assert_eq!(tx.focused(), Some("tree-node-0")));
    for key in [Key::Down, Key::Up, Key::Right, Key::Enter] {
        press(&mut rt, key, Mods::default());
    }
    assert_eq!(rt.state.rail_preview.as_ref().unwrap().name, "view.rs");
    std::fs::remove_dir_all(root).unwrap();
}

#[test]
fn file_search_opens_the_first_or_keyboard_focused_result() {
    let mut s = hermetic();
    crate::scene_files(&mut s, false);
    s.files_index = ["src/files.rs", "src/files_note.rs"].map(String::from).into_iter().collect();
    s.files_filter = rune::TextEdit::new("files");
    let mut rt = Runtime::new(s, view, (1240.0, 780.0), Env::new(false, 1.0));
    rt.frame(0.016);
    rt.update(|_, tx| tx.focus("files-filter", true));
    rt.frame(0.016);
    assert!(rt.find("files-match-0").is_some());
    for key in [Key::Down, Key::Up, Key::Enter] {
        press(&mut rt, key, Mods::default());
    }
    assert_eq!(rt.state.rail_preview.as_ref().unwrap().name, "files.rs");
    // The rail has no room for both, so the file took the list's place.
    click(&mut rt, "files-tree-toggle");
    rt.update(|_, tx| tx.focus("files-filter", true));
    rt.frame(0.016);
    for key in [Key::Down, Key::Down, Key::Down, Key::Enter] {
        press(&mut rt, key, Mods::default());
    }
    assert_eq!(rt.state.rail_preview.as_ref().unwrap().name, "files_note.rs");
    assert_eq!(rt.state.files_filter.text, "files");
    click(&mut rt, "files-tree-toggle");
    rt.update(|_, tx| tx.focus("files-filter", true));
    rt.frame(0.016);
    press(&mut rt, Key::Tab, Mods::default());
    rt.update(|_, tx| assert_eq!(tx.focused(), Some("files-filter-clear-button")));
    press(&mut rt, Key::Enter, Mods::default());
    assert!(rt.state.files_filter.text.is_empty());
    press(&mut rt, Key::Text("note".into()), Mods::default());
    assert_eq!(rt.state.files_filter.text, "note", "clearing returns focus to the field");
    click(&mut rt, "files-filter-clear-button");
    assert!(rt.state.files_filter.text.is_empty());
}

#[test]
fn folder_reads_ignore_old_projects_and_respect_edits_while_a_read_is_pending() {
    use crate::state::Project;
    let root = std::env::temp_dir().join(format!("molly-tree-{}", uuid::Uuid::now_v7()));
    let first = root.join("first");
    let second = root.join("second");
    let folder = second.join("nested");
    std::fs::create_dir_all(&first).unwrap();
    std::fs::create_dir_all(&folder).unwrap();
    std::fs::write(first.join("old.rs"), "").unwrap();
    std::fs::write(folder.join("new.rs"), "").unwrap();
    let mut s = hermetic();
    for (id, p) in [(1, &first), (2, &second)] {
        s.projects.push(Project { id, name: format!("Project {id}"), path: p.to_string_lossy().into() });
    }
    s.defer_jobs();
    s.active_project = Some(1);
    s.rebuild_rail_tree();
    s.active_project = Some(2);
    s.rebuild_rail_tree();
    s.finish_first_job();
    assert!(s.tree_read.is_some() && s.rail_tree.is_empty());
    s.finish_jobs();
    assert_eq!(s.rail_tree.len(), 1);
    assert_eq!(s.rail_tree[0].name, "nested");

    let path = folder.to_str().unwrap();
    s.defer_jobs();
    s.toggle_tree_dir(path);
    assert!(s.tree_read.is_some() && s.rail_tree[0].expanded);
    s.toggle_tree_dir(path);
    s.finish_first_job();
    assert!(!s.rail_tree[0].expanded && s.rail_tree.len() == 1);
    s.finish_jobs();
    assert!(s.tree_read.is_none());
    s.toggle_tree_dir(path);
    assert_eq!(s.rail_tree[1].name, "new.rs");

    s.defer_jobs();
    s.rebuild_rail_tree();
    assert_eq!(s.rail_tree[1].name, "new.rs", "refresh keeps the current rows visible");
    s.active_project = None;
    s.rebuild_rail_tree();
    s.finish_jobs();
    assert!(s.tree_read.is_none() && s.rail_tree.is_empty());
    std::fs::remove_dir_all(root).unwrap();
}

#[test]
#[ignore = "manual Files timings"]
fn measure_files_surface() {
    let dir = std::env::temp_dir().join(format!("molly-files-{}", uuid::Uuid::now_v7()));
    let child = dir.join("src");
    std::fs::create_dir_all(&child).unwrap();
    for i in 0..1800 {
        std::fs::write(dir.join(format!("file{i}")), "").unwrap();
    }
    for i in 0..40 {
        std::fs::write(child.join(format!("mod{i}")), "").unwrap();
    }
    let mut s = hermetic();
    s.projects.push(crate::state::Project { id: 1, name: "Workspace".into(), path: dir.to_string_lossy().into() });
    s.active_project = Some(1);
    s.rebuild_rail_tree();
    s.files_index = (0..crate::files::INDEX_LIMIT).map(|i| format!("src/feature_{i:05}.rs")).collect();
    for (name, op) in [("tree open+close", 0), ("filter change", 1), ("filter repeat", 2)] {
        let mut times = Vec::new();
        for i in 0..23 {
            let start = std::time::Instant::now();
            if op == 0 {
                s.toggle_tree_dir(child.to_str().unwrap());
                assert_eq!(s.rail_tree.len(), 1841);
                s.toggle_tree_dir(child.to_str().unwrap());
                assert_eq!(s.rail_tree.len(), 1801);
            } else {
                let q = if op == 1 && i % 2 == 0 { "feat" } else { "feature" };
                let (page, count) = s.files_index.search_page(q);
                assert_eq!((page.len(), count), (200, 50_000));
            }
            if i >= 2 {
                times.push(start.elapsed().as_nanos());
            }
        }
        times.sort_unstable();
        eprintln!("{name} ns median {} p95 {}", times[10], times[19]);
    }
    std::fs::remove_dir_all(dir).unwrap();
}

#[test]
#[ignore = "manual launch initialization timing"]
fn measure_launch_init() {
    let mut times = Vec::new();
    for i in 0..23 {
        let start = std::time::Instant::now();
        let mut s = Molly::default();
        s.providers = crate::state::detect_providers();
        let init = start.elapsed();
        s.rescan_agents(crate::agent::tool_finder());
        if i >= 2 {
            times.push((init.as_micros(), start.elapsed().as_micros()));
        }
    }
    times.sort_unstable();
    eprintln!("launch state us median {} p95 {}", times[10].0, times[19].0);
    times.sort_unstable_by_key(|x| x.1);
    eprintln!("launch state plus rescan us median {} p95 {}", times[10].1, times[19].1);
}

fn chats_open(n: usize) -> Runtime<Molly> {
    let mut rt = runtime();
    rt.update(|s, _| {
        crate::panes::scenes::chats(s);
        s.threads.truncate(n);
        agents_on(s);
    });
    rt.frame(0.0);
    rt
}

#[test]
fn keyboard_selects_sidebar_chats_without_opening_them() {
    for (theme, mode) in [("light", ColorMode::Light), ("dark", ColorMode::Dark)] {
        let mut rt = chats_open(3);
        rt.update(|s, _| s.settings.color_mode = mode);
        let order = rt.state.sidebar_order();
        let keys: Vec<_> = order.iter().map(|id| format!("thread-{id}")).collect();
        let opened = rt.state.active_thread;
        rt.update(|_, tx| tx.focus(&keys[0], true));
        rt.frame(0.0);
        let shift = Mods { shift: true, ..Mods::default() };
        press(&mut rt, Key::Down, shift);
        assert_eq!(rt.presented_focus_key(), Some(keys[1].as_str()));
        assert_eq!(rt.state.selected_chats, [order[0], order[1]].into_iter().collect());
        press(&mut rt, Key::Down, shift);
        assert_eq!(rt.state.selected_chats.len(), 3);
        snap_window(&mut rt, &format!("sidebar-keyboard-selection-{theme}"));
        press(&mut rt, Key::Up, shift);
        assert_eq!(rt.state.selected_chats, [order[0], order[1]].into_iter().collect());
        press(&mut rt, Key::Text(" ".into()), Mods::default());
        assert_eq!(rt.state.selected_chats, [order[0]].into_iter().collect());
        press(&mut rt, Key::Command(' '), cmd());
        assert_eq!(rt.state.selected_chats, [order[0], order[1]].into_iter().collect());
        assert_eq!(rt.state.active_thread, opened);
    }
}

#[cfg(target_os = "linux")]
#[test]
fn adjacent_chat_chords_work_with_the_composer_focused() {
    let size = (560.0, 480.0);
    let mut spec = rune::AppSpec::new("Molly", size, hermetic, view);
    spec.on_key = Some(crate::shell::on_key);
    let mut rt = crate::molly_app(spec)
        .on_key_capture(crate::shell::on_key_capture)
        .headless_runtime(size, Env::new(false, 1.0));
    rt.update(|s, _| crate::panes::scenes::chats(s));
    rt.frame(0.0);
    rt.update(|_, tx| tx.focus(crate::browser::COMPOSER_KEY, true));
    rt.frame(0.0);
    rt.update(|_, tx| assert!(tx.text_focused() && tx.focus_within(crate::browser::COMPOSER_KEY)));
    let mods = Mods { cmd: true, ctrl: true, alt: true, ..Default::default() };
    press(&mut rt, Key::Down, mods);
    assert_eq!(rt.state.active_thread, Some(2));
    press(&mut rt, Key::Up, mods);
    assert_eq!(rt.state.active_thread, Some(1));
}

/// Presses a sidebar row and drags it until the pane `target`'s drop layer is up; returns the
/// layer's rect as [x, y, w, h].
fn start_drag(rt: &mut Runtime<Molly>, row: &str, target: usize) -> [f32; 4] {
    let (x, y) = rt.find(row).expect("the row is listed");
    rt.pointer_down(x, y);
    rt.pointer_move(x + 20.0, y + 8.0);
    rt.frame(1.0 / 60.0);
    rt.frame(1.0 / 60.0);
    rect_of(rt, &format!("dock-layer-{target}"))
}

/// Moves the dragged chat to a point `fx`, `fy` of the way across a rect, and lets go if `drop`.
fn drag_over(rt: &mut Runtime<Molly>, r: [f32; 4], fx: f32, fy: f32, drop: bool) {
    let (x, y) = (r[0] + r[2] * fx, r[1] + r[3] * fy);
    rt.pointer_move(x, y);
    rt.frame(1.0 / 60.0);
    if drop {
        rt.pointer_up(x, y);
        rt.frame(1.0 / 60.0);
    }
}

fn tree(rt: &Runtime<Molly>) -> Option<crate::panes::Node> {
    rt.state.panes.tree.clone()
}

#[test]
fn a_pointer_aims_at_the_nearest_edge_and_the_middle_aims_at_none() {
    use crate::panes::{Edge, edge_at};
    assert_eq!(edge_at(10.0, 50.0, 100.0, 100.0), Some(Edge::Left));
    assert_eq!(edge_at(90.0, 50.0, 100.0, 100.0), Some(Edge::Right));
    assert_eq!(edge_at(50.0, 10.0, 100.0, 100.0), Some(Edge::Top));
    assert_eq!(edge_at(50.0, 95.0, 100.0, 100.0), Some(Edge::Bottom));
    assert_eq!(edge_at(50.0, 50.0, 100.0, 100.0), None, "the middle takes no drop");
    assert_eq!(edge_at(35.0, 65.0, 100.0, 100.0), None);
    assert_eq!(edge_at(5.0, 20.0, 100.0, 200.0), Some(Edge::Left), "a corner goes to the nearer side");
    assert_eq!(edge_at(20.0, 60.0, 200.0, 100.0), Some(Edge::Left));
}

#[test]
fn dropping_on_an_edge_splits_that_chat_and_the_outline_is_where_it_lands() {
    use crate::panes::{Axis::*, Node::*};
    for (fx, fy, want) in [
        (0.9, 0.5, Split(Row, vec![Pane(1), Pane(2)], Vec::new())),
        (0.1, 0.5, Split(Row, vec![Pane(2), Pane(1)], Vec::new())),
        (0.5, 0.1, Split(Column, vec![Pane(2), Pane(1)], Vec::new())),
        (0.5, 0.9, Split(Column, vec![Pane(1), Pane(2)], Vec::new())),
    ] {
        let mut rt = chats_open(5);
        let layer = start_drag(&mut rt, "thread-2", 1);
        drag_over(&mut rt, layer, fx, fy, false);
        let preview = rect_of(&rt, "dock-cell-1-0");
        // The outline is half of the chat, on the side the pointer is.
        assert!(
            (preview[2] - layer[2] / 2.0).abs() < layer[2] * 0.1
                || (preview[3] - layer[3] / 2.0).abs() < layer[3] * 0.1,
            "half of the chat: {preview:?} in {layer:?}"
        );
        rt.pointer_up(layer[0] + layer[2] * fx, layer[1] + layer[3] * fy);
        rt.frame(1.0 / 60.0);
        assert_eq!(tree(&rt), Some(want), "dropped at {fx},{fy}");
        assert_eq!(rt.state.active_thread, Some(1), "the open chat keeps focus");
        assert!(rt.find("dock-layer-1").is_none() && rt.state.panes.drag.is_none(), "the outline goes away");
        // After the drop, the new pane sits where the outline was.
        let after = rect_of(&rt, "pane-2");
        assert!(
            (after[0] - preview[0]).abs() < 12.0 && (after[2] - preview[2]).abs() < 24.0,
            "pane at {after:?}, outline was {preview:?}"
        );
    }
}

#[test]
fn the_outline_divides_by_how_many_chats_are_dragged() {
    use crate::panes::{Axis::*, Node::*};
    let mut rt = chats_open(5);
    rt.update(|s, _| s.selected_chats.extend([2, 3]));
    rt.frame(0.0);
    let layer = start_drag(&mut rt, "thread-2", 1);
    drag_over(&mut rt, layer, 0.9, 0.5, false);
    let (a, b) = (rect_of(&rt, "dock-cell-1-0"), rect_of(&rt, "dock-cell-1-1"));
    assert!((a[0] - b[0]).abs() < 1.0 && b[1] > a[1], "beside the chat, two cells stack in its half");
    assert!(a[0] > layer[0] + layer[2] / 2.0 - 1.0, "and sit in the right half");
    rt.pointer_up(layer[0] + layer[2] * 0.9, layer[1] + layer[3] * 0.5);
    rt.frame(1.0 / 60.0);
    assert_eq!(
        tree(&rt),
        Some(Split(Row, vec![Pane(1), Split(Column, vec![Pane(2), Pane(3)], Vec::new())], Vec::new()))
    );
    // Above the chat the two sit side by side instead.
    let mut rt = chats_open(5);
    rt.update(|s, _| s.selected_chats.extend([2, 3]));
    rt.frame(0.0);
    let layer = start_drag(&mut rt, "thread-3", 1);
    drag_over(&mut rt, layer, 0.5, 0.1, false);
    let (a, b) = (rect_of(&rt, "dock-cell-1-0"), rect_of(&rt, "dock-cell-1-1"));
    assert!((a[1] - b[1]).abs() < 1.0 && b[0] > a[0], "above the chat, two cells share the top half");
    rt.pointer_up(layer[0] + layer[2] * 0.5, layer[1] + layer[3] * 0.1);
}

#[test]
fn a_drop_on_one_pane_of_a_split_splits_only_that_pane() {
    use crate::panes::{Axis::*, Node::*};
    let mut rt = chats_open(5);
    rt.update(|s, _| s.dock_chats(&[2], crate::panes::Edge::Right));
    rt.frame(0.0);
    let layer = start_drag(&mut rt, "thread-3", 2);
    drag_over(&mut rt, layer, 0.5, 0.9, true);
    assert_eq!(
        tree(&rt),
        Some(Split(Row, vec![Pane(1), Split(Column, vec![Pane(2), Pane(3)], Vec::new())], Vec::new()))
    );
    // Every pane offers the drop while dragging.
    let mut rt = chats_open(5);
    rt.update(|s, _| s.dock_chats(&[2], crate::panes::Edge::Right));
    rt.frame(0.0);
    start_drag(&mut rt, "thread-3", 1);
    assert!(rt.find("dock-layer-1").is_some() && rt.find("dock-layer-2").is_some());
    rt.pointer_up(0.0, 0.0);
}

#[test]
fn the_middle_of_a_pane_takes_no_drop() {
    let mut rt = chats_open(5);
    let layer = start_drag(&mut rt, "thread-2", 1);
    drag_over(&mut rt, layer, 0.5, 0.5, false);
    assert!(rt.find("dock-cell-1-0").is_none(), "no outline in the middle");
    rt.pointer_up(layer[0] + layer[2] * 0.5, layer[1] + layer[3] * 0.5);
    rt.frame(1.0 / 60.0);
    assert!(tree(&rt).is_none(), "nothing docked");
    assert!(rt.state.panes.drag.is_none());
}

#[test]
fn four_panes_is_the_most_and_extra_chats_are_left_out_with_a_word() {
    let mut rt = chats_open(5);
    rt.update(|s, _| s.selected_chats.extend([2, 3, 4, 5]));
    rt.frame(0.0);
    assert_eq!(rt.state.dragged_chats(3), [2, 3, 4, 5], "a selected row carries the whole selection");
    let layer = start_drag(&mut rt, "thread-3", 1);
    drag_over(&mut rt, layer, 0.9, 0.5, false);
    assert!(rt.find("dock-cell-1-2").is_some() && rt.find("dock-cell-1-3").is_none(), "three fit beside the open chat");
    assert!(rt.find("dock-hint").is_some(), "the hint says some are left out");
    rt.pointer_up(layer[0] + layer[2] * 0.9, layer[1] + layer[3] * 0.5);
    rt.frame(1.0 / 60.0);
    assert_eq!(rt.state.split_chats().map(|c| c.len()), Some(4));
    // Full: nothing takes a drop.
    let (x, y) = rt.find("thread-5").unwrap();
    rt.pointer_down(x, y);
    rt.pointer_move(x + 20.0, y + 8.0);
    rt.frame(1.0 / 60.0);
    rt.frame(1.0 / 60.0);
    assert!((1..=5).all(|id| rt.find(&format!("dock-layer-{id}")).is_none()), "four panes are full");
    assert!(rt.find("dock-hint").is_some());
    rt.pointer_up(x + 20.0, y + 8.0);
    rt.frame(1.0 / 60.0);
}

#[test]
fn a_narrow_split_keeps_its_chats_reachable_and_restores_the_grid() {
    let mut rt = chats_open(5);
    rt.update(|s, _| {
        s.dock_chats(&[2, 3], crate::panes::Edge::Right);
        s.rail.toggle();
    });
    let layout = tree(&rt);
    rt.set_viewport((840.0, 600.0), 1.0);
    rt.frame(0.0);
    click(&mut rt, "split-tab-3");
    assert_eq!(rt.state.active_thread, Some(3));
    let mods = Mods { cmd: true, alt: true, ..Default::default() };
    rt.update(|s, tx| assert!(crate::shell::on_key_capture(s, &rune::KeyEvent { key: Key::Right, mods }, tx)));
    assert_eq!(rt.state.active_thread, Some(1));
    let last = rect_of(&rt, "rail-tab-terminal");
    assert!(last[0] + last[2] <= rect_of(&rt, "rail-close")[0]);
    rt.set_viewport((1600.0, 900.0), 1.0);
    rt.frame(0.0);
    click(&mut rt, "pane-locator");
    assert_eq!(rt.state.active_thread, Some(2));
    assert!(rt.find("split-tabs").is_none());
    assert_eq!(tree(&rt), layout);
}

#[test]
fn grid_actions_follow_focus_without_taking_another_header() {
    let mut s = hermetic();
    crate::panes::scenes::grid(&mut s);
    let mut rt = Runtime::new(s, view, (840.0, 600.0), Env::new(false, 1.0));
    rt.set_system_reduced_motion(true);
    rt.frame(0.0);
    let sheet = rect_of(&rt, "main-sheet");
    let toggle = rect_of(&rt, "rail-toggle");
    assert_eq!(rect_of(&rt, "pane-bar-1")[1], sheet[1]);
    assert_eq!(rect_of(&rt, "pane-bar-2")[1], sheet[1]);
    assert!(toggle[0] + toggle[2] <= sheet[0] + sheet[2]);
    for id in [4, 2, 1] {
        click(&mut rt, &format!("pane-name-{id}"));
        assert_eq!(rt.state.active_thread, Some(id));
        assert_eq!(rect_of(&rt, "rail-toggle"), toggle);
        let bar = rect_of(&rt, &format!("pane-bar-{id}"));
        let menu = rect_of(&rt, "thread-menu-trigger");
        assert!(menu[0] >= bar[0] && menu[1] >= bar[1] && menu[1] + menu[3] <= bar[1] + bar[3]);
        let close = rect_of(&rt, &format!("pane-close-{id}"));
        assert!(menu[0] + menu[2] <= close[0]);
        if id == 2 {
            assert!(close[0] + close[2] <= rect_of(&rt, "pane-locator")[0]);
        }
    }
}

#[test]
fn closing_and_focusing_panes_keeps_one_chat_in_focus() {
    let mut rt = chats_open(5);
    rt.update(|s, _| s.dock_chats(&[2, 3], crate::panes::Edge::Right));
    rt.frame(0.0);
    assert_eq!(rt.state.split_chats(), Some(vec![1, 2, 3]));
    // Clicking a docked chat's title focuses it; it then holds the full composer.
    click(&mut rt, "pane-name-3");
    assert_eq!(rt.state.active_thread, Some(3));
    // Opening another chat from the sidebar shows it in the focused pane.
    rt.update(|s, _| s.open_chat(4));
    rt.frame(0.0);
    assert_eq!(rt.state.split_chats(), Some(vec![1, 2, 4]));
    // Closing the focused pane hands focus on; closing down to one chat ends the split.
    click(&mut rt, "pane-close-4");
    assert_eq!(rt.state.split_chats().map(|c| c.len()), Some(2));
    let open = rt.state.active_thread.unwrap();
    assert!(open == 1 || open == 2);
    click(&mut rt, &format!("pane-close-{}", if open == 1 { 2 } else { 1 }));
    assert!(rt.state.split_chats().is_none());
    assert_eq!(rt.state.active_thread, Some(open));
}

#[test]
fn a_docked_pane_sends_its_own_message_and_keeps_its_draft_when_focus_moves() {
    let mut rt = chats_open(3);
    rt.update(|s, _| s.dock_chats(&[2], crate::panes::Edge::Right));
    rt.frame(0.0);
    rt.update(|s, _| {
        s.window_text.insert(crate::panes::text_key(2), rune::TextEdit::new("hello from the side"));
    });
    rt.frame(0.0);
    let before = rt.state.threads.iter().find(|t| t.id == 2).map_or(0, |t| t.items.len());
    rt.update(|s, _| s.send_pane_message(2));
    let after = rt.state.threads.iter().find(|t| t.id == 2).map_or(0, |t| t.items.len());
    assert!(after > before, "the message lands in the docked chat");
    assert_eq!(rt.state.active_thread, Some(1), "the open chat was not touched");
    // A draft typed in a pane follows it into the full composer when it takes focus.
    rt.update(|s, _| {
        s.window_text.insert(crate::panes::text_key(2), rune::TextEdit::new("half a thought"));
    });
    rt.update(|s, _| {
        s.focus_pane(2);
        s.sync_draft(); // what `poll` does before each view
    });
    assert_eq!(rt.state.composer.text, "half a thought");
    // …and returns to the pane when focus leaves again.
    rt.update(|s, _| {
        s.focus_pane(1);
        s.sync_draft();
    });
    assert_eq!(
        rt.state.window_text.get(&crate::panes::text_key(2)).map(|e| e.text.clone()).as_deref(),
        Some("half a thought")
    );
}

#[test]
fn a_docked_pane_sends_the_files_its_draft_holds() {
    let file = std::env::temp_dir().join(format!("molly-pane-file-{}.md", std::process::id()));
    std::fs::write(&file, b"notes").unwrap();
    let a = crate::thread::Attachment::from_path(&file).unwrap();
    let mut rt = chats_open(3);
    rt.update(|s, _| {
        s.drafts.insert(
            Some(2),
            crate::drafts::Draft {
                thread: Some(2),
                text: "read these".into(),
                attachments: vec![a.clone()],
                ..Default::default()
            },
        );
        s.dock_chats(&[2], crate::panes::Edge::Right);
    });
    rt.frame(0.0);
    assert_eq!(rt.state.window_text[&crate::panes::text_key(2)].text, "read these");
    assert!(rt.find("pane-2-tile-0").is_some(), "the pane shows the file that goes along");
    snap_window(&mut rt, "pane-files");
    let sent = |s: &Molly| {
        s.threads.iter().find(|t| t.id == 2).unwrap().items.iter().find_map(|i| match i {
            crate::thread::Item::User { text, attachments, .. } if text == "read these" => Some(attachments.clone()),
            _ => None,
        })
    };
    // While the file can't be found, nothing goes and nothing is lost.
    std::fs::remove_file(&file).unwrap();
    rt.update(|s, _| s.send_pane_message(2));
    assert_eq!(sent(&rt.state), None);
    assert_eq!(rt.state.window_text[&crate::panes::text_key(2)].text, "read these");
    std::fs::write(&file, b"notes").unwrap();
    rt.update(|s, _| s.send_pane_message(2));
    assert_eq!(sent(&rt.state), Some(vec![a]));
    assert!(!rt.state.drafts.contains_key(&Some(2)), "the files don't wait for the next message");
    std::fs::remove_file(&file).unwrap();
}

#[test]
fn queued_messages_show_their_files_and_name_their_buttons() {
    let mut rt = chats_open(1);
    rt.update(|s, _| {
        let file =
            |name: &str| crate::thread::Attachment { path: format!("/tmp/{name}"), name: name.into(), image: None };
        let t = &mut s.threads[0];
        t.followups = vec![
            crate::drafts::Draft {
                thread: Some(1),
                text: "First".into(),
                attachments: vec![file("a.md"), file("b.md")],
                ..Default::default()
            },
            crate::drafts::Draft { thread: Some(1), text: "Second".into(), ..Default::default() },
            crate::drafts::Draft {
                thread: Some(1),
                text: "Third".into(),
                attachments: ["c", "d", "e", "f", "g"].map(file).to_vec(),
                ..Default::default()
            },
        ];
        t.touch();
    });
    rt.frame(0.0);
    let name = |key: &str| a11y_node(&rt, key)["name"].as_str().unwrap().to_owned();
    assert_eq!(name("waiting-1-0-edit"), "Edit: First");
    assert_eq!(name("waiting-1-1-up"), "Move up: Second");
    assert_eq!(name("waiting-1-2-remove"), "Remove: Third");
    assert_eq!(name("waiting-1-0"), "Your message. Not sent yet");
    assert!(rt.find("waiting-1-0-file-1").is_some(), "its files stand over it, as they will once it's sent");
    assert!(rt.find("waiting-1-1-files").is_none());
    assert!(rt.find("waiting-1-1-send").is_none(), "only the first one says Send");
    snap_window(&mut rt, "queue-files");
    rt.update(|s, _| {
        s.agents.fake_busy(1, "claude");
        s.refresh_thread_status(1);
        s.threads[0].queue_access = Some((s.permission, false));
    });
    rt.settle_all();
    rt.frame(0.016);
    let name = |key: &str| a11y_node(&rt, key)["name"].as_str().unwrap().to_owned();
    assert_eq!(name("waiting-1-0"), "Your message. Sends when this answer is done");
    assert_eq!(name("waiting-1-1"), "Your message. Sends after the message above");
    assert_eq!(name("waiting-1-1-send"), "Send now: Second");
    // Its turn starts: the bubble fills in where it stands in its row, and nothing glides.
    let in_row = |rt: &Runtime<Molly>, words: &str| {
        let ([x, y, w, h], [_, top, _, tall]) = (rect_of(rt, words), rect_of(rt, "row-1-said-1"));
        [x, y - top, w, h, tall]
    };
    let waits = in_row(&rt, "waiting-1-0-words");
    rt.update(|s, _| {
        let t = &mut s.threads[0];
        let draft = t.followups.remove(0);
        t.push(crate::thread::Item::User {
            text: draft.text,
            attachments: draft.attachments,
            context: draft.context,
            checkpoint: None,
        });
        t.waited = Some(t.items.len() - 1);
    });
    rt.frame(0.016);
    let at = rt.state.threads[0].items.len() - 1;
    assert_eq!(in_row(&rt, &format!("msg-{at}-prompt")), waits);
    assert_eq!(a11y_node(&rt, "waiting-1-0-edit")["name"], "Edit: Second", "the next one is first now");
}

#[test]
fn pressing_in_any_docked_pane_focuses_it_even_right_after_another_took_focus() {
    for rail in [false, true] {
        for (first, second) in [(2usize, 4usize), (4, 2), (3, 2), (2, 3)] {
            let mut rt = chats_open(5);
            rt.update(|s, _| {
                s.dock_chats(&[2, 3, 4], crate::panes::Edge::Right);
                if rail {
                    s.rail.toggle();
                }
            });
            rt.frame(0.0);
            for target in [first, second] {
                click(&mut rt, &format!("pane-{target}-composer-input"));
                for _ in 0..10 {
                    rt.frame(1.0 / 60.0);
                }
                assert_eq!(rt.state.active_thread, Some(target), "rail {rail}: {first} then {second}");
            }
        }
    }
}

#[test]
fn archived_chats_leave_the_split_and_a_lone_pane_ends_it() {
    use crate::panes::{Axis::*, Node::*};
    let node = Split(Row, vec![Pane(1), Split(Column, vec![Pane(2), Pane(3)], Vec::new())], Vec::new());
    assert_eq!(node.ids(), [1, 2, 3]);
    let mut rt = chats_open(4);
    rt.update(|s, _| s.dock_chats(&[2, 3], crate::panes::Edge::Right));
    rt.frame(0.0);
    rt.update(|s, _| s.threads.iter_mut().find(|t| t.id == 3).unwrap().archived = true);
    rt.frame(0.0);
    assert_eq!(rt.state.split_chats(), Some(vec![1, 2]), "the archived chat's pane is gone");
    rt.update(|s, _| s.threads.iter_mut().find(|t| t.id == 2).unwrap().archived = true);
    rt.frame(0.0);
    assert!(rt.state.split_chats().is_none(), "one chat left is no split");
}

#[test]
fn the_workspace_rail_never_squeezes_the_panes_below_their_minimum() {
    let mut rt = chats_open(5);
    rt.update(|s, _| {
        crate::panes::scenes::grid(s);
        s.rail.toggle();
        s.rail.set_width(760.0);
    });
    rt.frame(0.0);
    for _ in 0..90 {
        rt.frame(1.0 / 60.0);
    }
    assert!(rt.state.rail.is_open());
    let min = crate::theme::PANE_MIN_W;
    for id in [1, 2, 3, 4] {
        let [_, _, w, _] = rect_of(&rt, &format!("pane-{id}"));
        assert!(w >= min - 1.0, "pane {id} is {w}pt wide with the rail open");
    }
    use crate::panes::{Axis::*, Node::*};
    let row_of_two = Split(Row, vec![Pane(1), Pane(2)], Vec::new());
    assert!(row_of_two.min_width() >= 2.0 * min);
    assert_eq!(
        Split(Column, vec![Pane(1), Pane(2)], Vec::new()).min_width(),
        min,
        "stacked panes need one pane's width"
    );
}

#[test]
fn the_terminal_opens_where_the_focused_pane_works() {
    let mut rt = chats_open(3);
    rt.update(|s, _| {
        s.projects.push(crate::state::Project { id: 1, name: "Alpha".into(), path: "/tmp/alpha".into() });
        s.projects.push(crate::state::Project { id: 2, name: "Beta".into(), path: "/tmp/beta".into() });
        s.next_project_id = 3;
        s.threads[0].project = Some(1);
        s.threads[1].project = Some(2);
        s.open_chat(1);
        s.dock_chats(&[2], crate::panes::Edge::Right);
    });
    rt.frame(0.0);
    assert_eq!(rt.state.terminal_cwd().as_deref(), Some("/tmp/alpha"));
    rt.update(|s, _| s.focus_pane(2));
    rt.frame(0.0);
    assert_eq!(rt.state.terminal_cwd().as_deref(), Some("/tmp/beta"), "focus moves the tools to that chat's folder");
    assert_eq!(rt.state.split_chats(), Some(vec![1, 2]), "both chats stay open");
    rt.update(|s, _| s.focus_pane(1));
    rt.frame(0.0);
    assert_eq!(rt.state.terminal_cwd().as_deref(), Some("/tmp/alpha"));
}

/// A word with no break in it wraps inside the reply instead of running out of the window, and
/// Markdown the renderer has no syntax for is drawn as something readable.
#[test]
fn a_long_unbreakable_word_wraps_and_extended_markdown_is_drawn() {
    let mut rt = runtime();
    rt.update(|s, _| {
        crate::panes::scenes::chats(s);
        let long = "a".repeat(400);
        let text = format!("{long}\n\n> [!NOTE]\n> Mind the gap.\n\nShip it :rocket: now.[^1]\n\n[^1]: Done.");
        if let Some(t) = s.threads.iter_mut().find(|t| t.id == 1) {
            t.items.clear();
            t.push(crate::thread::Item::Assistant { text });
        }
    });
    rt.frame(0.0);
    rt.frame(0.0);
    let window_w = 1240.0;
    let els = rt.elements();
    let long = els.iter().filter(|e| e.text.as_deref().is_some_and(|t| t.contains("aaaa"))).collect::<Vec<_>>();
    assert!(!long.is_empty(), "the long word is drawn");
    for e in long {
        assert!(e.rect[0] + e.rect[2] <= window_w, "the word stays inside the window: {:?}", e.rect);
        assert!(e.rect[3] > 44.0, "the word wraps onto several lines: {:?}", e.rect);
    }
    let any = |needle: &str| els.iter().any(|e| e.text.as_deref().is_some_and(|t| t.contains(needle)));
    assert!(any("Note"), "an alert gets its title");
    assert!(!any("[!NOTE]"), "the alert marker is not shown");
    assert!(any("🚀"), "an emoji shortcode becomes the emoji");
    assert!(!any("[^1]"), "a footnote mark becomes a number");
}

/// A table with more columns than a small window holds scrolls to its last one, and a long path
/// never squeezes the words beside it.
#[test]
fn a_wide_table_keeps_every_column_in_a_small_window() {
    for width in [520.0, 1240.0] {
        let mut s = hermetic();
        crate::pages::reading_scenes::wide_tables(&mut s);
        let mut rt = Runtime::new(s, view, (width, 900.0), Env::new(false, 1.0));
        for _ in 0..3 {
            rt.frame(0.016);
        }
        let cell = |rt: &Runtime<Molly>, words: &str| {
            rt.elements()
                .into_iter()
                .find(|e| e.text.as_deref().is_some_and(|t| t.contains(words)))
                .unwrap_or_else(|| panic!("{words} is drawn at {width}"))
                .rect
        };
        assert!(cell(&rt, "Sends a reminder")[2] >= 140.0, "the words keep room beside the path at {width}");
        let last = cell(&rt, "99.99%");
        assert_eq!(last[3], 24.0, "the last column's words stay whole at {width}");
        if last[0] + last[2] > width {
            rt.wheel_xy(width / 2.0, last[1] + 8.0, -600.0, 0.0);
            for _ in 0..60 {
                rt.frame(0.016);
            }
            let last = cell(&rt, "99.99%");
            assert!(last[0] + last[2] <= width, "the last column can be scrolled to: {last:?}");
        }
    }
}

/// A `#section` link in a reply names the block its heading is drawn as, so pressing it can
/// scroll there: checked against the real tree for a reply that exercises every kind of block.
#[test]
fn a_section_link_points_at_the_block_its_heading_is_drawn_in() {
    let src = include_str!("../fixtures/markdown-test.md");
    let mut rt = runtime();
    rt.update(|s, _| {
        crate::panes::scenes::chats(s);
        if let Some(t) = s.threads.iter_mut().find(|t| t.id == 1) {
            t.items.clear();
            t.push(crate::thread::Item::Assistant { text: src.into() });
        }
    });
    rt.frame(0.0);
    rt.frame(0.0);
    let drawn = crate::md_prep::prepare(src);
    let els = rt.elements();
    for (link, title) in [
        ("#headings", "Headings"),
        ("#text-styles", "Text Styles"),
        ("#links-and-images", "Links and Images"),
        ("#lists", "Lists"),
        ("#code", "Code"),
        ("#tables", "Tables"),
        ("#blockquotes-and-alerts", "Blockquotes and Alerts"),
    ] {
        let b = crate::md_prep::heading_block(&drawn, link).unwrap_or_else(|| panic!("{link} names a heading"));
        let at = els
            .iter()
            .find(|e| e.path.contains("item-1-") && e.path.ends_with(&format!("/b{b}")))
            .unwrap_or_else(|| panic!("block b{b} is drawn for {link}"));
        assert_eq!(at.role, "heading", "{link} lands on a heading");
        assert_eq!(at.text.as_deref(), Some(title), "{link} lands on {title}");
    }
}

/// Pressing a contents link scrolls its heading into view (the reply is far taller than the pane).
#[test]
fn reply_images_show_in_place_and_external_images_wait_for_a_click() {
    for (theme, mode) in [("light", ColorMode::Light), ("dark", ColorMode::Dark)] {
        let root = std::env::temp_dir().join(format!("molly-inline-{}", uuid::Uuid::now_v7()));
        std::fs::create_dir(&root).unwrap();
        let path = root.join("local.svg");
        std::fs::write(&path, br#"<svg xmlns="http://www.w3.org/2000/svg" width="640" height="320"><rect width="640" height="320" fill="steelblue"/></svg>"#).unwrap();
        let mut rt = runtime();
        rt.update(|s, _| {
            s.settings.color_mode = mode;
            crate::panes::scenes::chats(s);
            let t = s.threads.iter_mut().find(|t| t.id == 1).unwrap();
            t.items.clear();
            t.cwd = Some(root.to_string_lossy().into_owned());
            t.push(crate::thread::Item::Assistant { text: "Before.\n\n![Local diagram](local.svg)\n\nAfter.".into() });
            s.defer_jobs();
        });
        for _ in 0..4 {
            rt.frame(0.016);
        }
        let rect = |rt: &Runtime<Molly>, name| {
            rt.elements().into_iter().find(|e| e.label.as_deref() == Some(name)).unwrap().rect
        };
        let frame = rect(&rt, "Local diagram");
        assert!(frame[2] <= 360.0 && frame[3] <= 280.0);
        rt.update(|s, _| {
            let image = s.picture(path.canonicalize().unwrap().to_str().unwrap(), 360.0);
            image.wait().unwrap();
            s.sync_pictures();
        });
        rt.frame(0.016);
        assert!(
            rt.find("reply-image-open").is_some(),
            "{:?}",
            rt.elements()
                .into_iter()
                .filter(|e| e.path.contains("reply-image") || e.label.as_deref() == Some("Local diagram"))
                .map(|e| (e.path, e.label, e.rect))
                .collect::<Vec<_>>()
        );
        assert_eq!(rect(&rt, "Local diagram")[2..], frame[2..]);
        snap_window(&mut rt, &format!("reply-image-local-{theme}"));
        rt.update(|s, _| {
            let t = s.threads.iter_mut().find(|t| t.id == 1).unwrap();
            t.items.clear();
            t.push(crate::thread::Item::Assistant {
                text: "![Remote diagram](https://example.invalid/diagram.png)".into(),
            });
        });
        rt.frame(0.016);
        assert!(rt.find("reply-image-load").is_some());
        snap_window(&mut rt, &format!("reply-image-click-to-load-{theme}"));
        click(&mut rt, "reply-image-load");
        assert!(rt.find("reply-image-loading").is_some());
        snap_window(&mut rt, &format!("reply-image-loading-{theme}"));
        rt.update(|s, _| {
            let t = s.threads.iter_mut().find(|t| t.id == 1).unwrap();
            t.items.clear();
            t.push(crate::thread::Item::Assistant { text: "![Missing diagram](missing.svg)".into() });
        });
        rt.frame(0.016);
        assert!(rt.find("reply-image-unavailable").is_some());
        snap_window(&mut rt, &format!("reply-image-unavailable-{theme}"));
        std::fs::remove_dir_all(root).unwrap();
    }
}

#[test]
fn pressing_a_section_link_scrolls_to_its_heading() {
    let mut rt = runtime();
    rt.update(|s, _| {
        crate::panes::scenes::chats(s);
        if let Some(t) = s.threads.iter_mut().find(|t| t.id == 1) {
            t.items.clear();
            t.push(crate::thread::Item::Assistant { text: include_str!("../fixtures/markdown-test.md").into() });
        }
    });
    for _ in 0..4 {
        rt.frame(1.0 / 60.0);
    }
    let heading_y = |rt: &Runtime<Molly>, title: &str| {
        rt.elements().into_iter().find(|e| e.role == "heading" && e.text.as_deref() == Some(title)).map(|e| e.rect[1])
    };
    // The reply opens scrolled to its foot. Scroll the pane to the top so the contents are on screen, then press the link.
    rt.update(|_, tx| tx.scroll_to(crate::pages::chat::timeline_key(1), 0.0, 0.0));
    for _ in 0..30 {
        rt.frame(1.0 / 60.0);
    }
    let link =
        rt.elements().into_iter().find(|e| e.text.as_deref() == Some("Tables") && e.role != "heading").expect("link");
    let (x, y) = (link.rect[0] + link.rect[2] / 2.0, link.rect[1] + link.rect[3] / 2.0);
    rt.pointer_move(x, y);
    rt.frame(1.0 / 60.0);
    rt.pointer_down(x, y);
    rt.pointer_up(x, y);
    for _ in 0..90 {
        rt.frame(1.0 / 60.0);
    }
    let y = heading_y(&rt, "Tables").expect("Tables heading drawn");
    assert!((0.0..780.0).contains(&y), "the Tables heading is on screen, at y {y}");
}

/// Glass: the window asks for a transparent surface once, the ground shows the system material
/// across the whole window, and it goes solid again for Reduce transparency or the switch.
#[cfg(target_os = "macos")]
#[test]
fn glass_puts_a_system_material_under_the_whole_window_and_gives_way() {
    let mut rt = runtime();
    rt.frame(0.0);
    // Solid until the window has been asked to be transparent.
    assert!(rt.find("glass-material").is_none(), "no material before the window is transparent");
    rt.update(crate::glass::sync);
    assert!(rt.state.glass_applied, "the window was asked for transparency");
    rt.set_transparent(true);
    rt.frame(0.0);
    let all = rt.elements();
    let root = rect_of(&rt, "molly-root");
    let size = (root[2], root[3]);
    let glass =
        all.iter().find(|e| e.key.as_deref() == Some("glass-material")).expect("the material is under the ground");
    assert_eq!(glass.rect, [0.0, 0.0, size.0, size.1], "the material covers the window");
    // The chat card stays solid on top of it.
    let sheet = all.iter().find(|e| e.key.as_deref() == Some("main-sheet")).expect("the chat card");
    assert!(sheet.rect[2] > 0.0);

    // Reduce transparency turns the material off.
    rt.set_system_reduced_transparency(true);
    rt.frame(0.0);
    assert!(rt.find("glass-material").is_none(), "Reduce transparency draws the solid ground");
    rt.set_system_reduced_transparency(false);

    // The switch in Appearance takes the transparency back.
    rt.update(|s, _| s.open_settings(SettingsSection::Appearance));
    rt.frame(0.0);
    click(&mut rt, "glass");
    assert!(!rt.state.settings.glass);
    rt.update(crate::glass::sync);
    assert!(!rt.state.glass_applied, "the window was given its opaque surface back");
    rt.frame(0.0);
    assert!(rt.find("glass-material").is_none());
}

#[test]
fn a_missing_composer_attachment_holds_the_message_and_its_files() {
    let mut rt = runtime();
    let path = std::env::temp_dir().join(format!("molly-missing-attachment-{}.png", std::process::id()));
    rt.update(|s, _| {
        image::RgbImage::new(2, 2).save(&path).unwrap();
        s.attach_files(std::slice::from_ref(&path));
        std::fs::remove_file(&path).unwrap();
        s.composer.text = "Describe this image".into();
        s.submit_composer();
    });
    assert_eq!(rt.state.composer.text, "Describe this image");
    assert_eq!(rt.state.composer_files.len(), 1);
    assert!(rt.state.threads.is_empty());
    assert!(rt.state.missing_attachments.contains(path.to_str().unwrap()));
    rt.frame(0.0);
    assert!(rt.find(&format!("file-{}", path.display())).is_some());
    image::RgbImage::new(2, 2).save(&path).unwrap();
    rt.state.attach_files(std::slice::from_ref(&path));
    assert!(rt.state.missing_attachments.is_empty());
    assert_eq!(rt.state.composer_files.len(), 1, "reattaching replaces the failed chip");
    std::fs::remove_file(&path).unwrap();
    rt.state.submit_composer();
    assert!(!rt.state.missing_attachments.is_empty());
    std::fs::write(&path, b"back").unwrap();
    assert!(rt.state.composer_ready(), "a file that is back no longer blocks the message");
    assert!(rt.state.missing_attachments.is_empty());
    std::fs::remove_file(&path).unwrap();
    rt.state.submit_composer();
    rt.state.remove_attachment(path.to_str().unwrap());
    assert!(rt.state.missing_attachments.is_empty());
    assert_eq!(rt.state.composer.text, "Describe this image");
}

/// Everything that rides along with the next message sits in one strip of equal squares,
/// whatever it is, and a key clears them all once there are several.
#[test]
fn a_narrow_attachment_list_scrolls_without_losing_clear_or_send() {
    let mut s = hermetic();
    crate::panes::scenes::above_box(&mut s);
    agents_on(&mut s);
    let mut rt = Runtime::new(s, view, (550.0, 600.0), Env::new(false, 1.0));
    rt.frame(0.0);
    let [_, _, content, _] = rect_of(&rt, "composer-files");
    let [_, y, viewport, height] = rect_of(&rt, "attachment-strip");
    assert!(content > viewport && y + height <= rect_of(&rt, "composer-input")[1]);
    let [x, y, w, h] = rect_of(&rt, "composer-send");
    assert!(x + w <= 550.0 && y + h <= 600.0);
    click(&mut rt, "composer-clear-attachments");
    assert!(rt.state.composer_files.is_empty() && rt.state.composer_context.is_empty());
}

#[test]
fn attachments_are_equal_squares_with_a_clear_all() {
    let mut rt = runtime();
    rt.update(|s, _| crate::panes::scenes::above_box(s));
    rt.frame(0.0);
    rt.frame(0.0);
    let els = rt.elements();
    let chips: Vec<_> = els
        .iter()
        .filter(|e| {
            e.key.as_deref().is_some_and(|k| {
                k.starts_with("composer-context-") && !k.contains("remove")
                    || k.starts_with("file-") && !k.contains("remove")
            })
        })
        .collect();
    assert_eq!(chips.len(), 7, "four pieces of context and three files");
    for c in &chips {
        assert_eq!(
            (c.rect[1], c.rect[2], c.rect[3]),
            (chips[0].rect[1], 80.0, 80.0),
            "{:?} is a square in the one row",
            c.key
        );
    }
    let (strip, writing) = (rect_of(&rt, "attachment-strip"), rect_of(&rt, "composer-writing"));
    assert!(strip[0] >= writing[0] && strip[0] + strip[2] <= writing[0] + writing[2], "the row scrolls inside the box");
    click(&mut rt, "composer-clear-attachments");
    assert!(rt.state.composer_context.is_empty() && rt.state.composer_files.is_empty());
    rt.frame(0.0);
    assert!(rt.find("composer-files").is_none(), "no empty strip is left behind");
}

#[test]
fn a_context_chip_editor_keeps_its_actions_on_screen_at_minimum_size() {
    // The last two are the same window at an Interface size of 150% and 200%.
    for (width, height) in [(560.0, 480.0), (374.0, 320.0), (280.0, 240.0)] {
        let mut rt = Runtime::new(hermetic(), view, (width, height), Env::new(false, 1.0));
        rt.update(|s, _| crate::panes::scenes::above_box_edit(s));
        rt.frame(0.0);
        rt.frame(0.0);
        let (note, done) = (rect_of(&rt, "chip-note"), rect_of(&rt, "chip-done"));
        assert!(note[1] >= 0.0 && note[1] + 24.0 <= done[1], "{note:?} over {done:?} at {height}");
        assert!(done[1] + done[3] <= height && done[0] + done[2] <= width, "{done:?} at {height}");
        click(&mut rt, "chip-done");
        assert!(rt.state.overlay.is_none());
    }
}

#[test]
fn pressing_a_chip_opens_it_to_edit_its_note_remove_it_or_find_its_file() {
    let mut rt = runtime();
    rt.update(|s, _| crate::panes::scenes::above_box(s));
    rt.frame(0.0);
    rt.frame(0.0);

    // The whole chip is the key: pressing it opens the editor, anchored beside it.
    click(&mut rt, "composer-context-2");
    rt.frame(0.0);
    rt.frame(0.0);
    assert_eq!(rt.state.overlay, Some(Overlay::ComposerMenu(ComposerMenuKind::Chip(ChipRef::Context(2)))));
    assert!(rt.find("popover-chip").is_some() && rt.find("chip-note").is_some());
    assert_eq!(rt.state.chip_note.text, "", "an unnoted chip opens an empty field");

    // What is typed is kept on the chip as it goes, and shows on the chip.
    rt.update(|s, _| {
        s.chip_note = rune::TextEdit::new("make it round");
        s.sync_chip_note();
    });
    assert_eq!(rt.state.composer_context[2].note, "make it round");
    click(&mut rt, "chip-done");
    rt.frame(0.0);
    rt.frame(0.0);
    assert!(rt.state.overlay.is_none() && rt.find("popover-chip").is_none());
    assert_eq!(rt.state.composer_context.len(), 4, "closing keeps the chip");

    // Esc closes it too, and the remove key still removes without opening anything.
    click(&mut rt, "composer-context-0");
    rt.frame(0.0);
    assert!(rt.state.overlay.is_some());
    assert_eq!(rt.state.chip_note.text, "testing testing testing", "an existing note is loaded");
    rt.update(|s, _| s.close_composer_menu());
    rt.frame(0.0);
    rt.frame(0.0);
    click(&mut rt, "composer-context-remove-3");
    assert!(rt.state.overlay.is_none(), "the remove key takes its own press");
    assert_eq!(rt.state.composer_context.len(), 3);

    // Removing from inside the editor.
    click(&mut rt, "composer-context-1");
    rt.frame(0.0);
    click(&mut rt, "chip-remove");
    assert_eq!(rt.state.composer_context.len(), 2);
    assert!(rt.state.overlay.is_none());

    // A file opens with its path and a way to find it.
    rt.frame(0.0);
    rt.frame(0.0);
    click(&mut rt, "file-/tmp/notes.md");
    rt.frame(0.0);
    assert_eq!(rt.state.overlay, Some(Overlay::ComposerMenu(ComposerMenuKind::Chip(ChipRef::File(2)))));
    assert!(rt.find("chip-reveal").is_some());
    click(&mut rt, "chip-remove");
    assert_eq!(rt.state.composer_files.len(), 2);
}

#[test]
fn a_closing_sidebar_fades_out_under_the_chat_card_not_over_it() {
    let mut rt = runtime();
    rt.update(|s, _| crate::panes::scenes::above_box(s));
    rt.frame(0.0);
    rt.frame(0.0);
    let [_, row_y, _, row_h] = rect_of(&rt, "thread-1");
    let row = (row_y + row_h / 2.0) as usize;
    rt.update(|s, _| s.sidebar.toggle());
    rt.frame(0.04);
    rt.frame(0.04);
    let px = rt.capture_subtree_pixels("molly-root").expect("draws");
    let (width, _, rgba) = px.to_rgba().expect("pixels");
    let at = |x: usize, y: usize| rgba[(y * width as usize + x) * 4..][..3].to_vec();
    // The card has reached x ≈ 118 by now: the sidebar's selected row (out to x 236) must not
    // show through it, so the card is the same colour there as on a bare stretch of it.
    let sheet = rect_of(&rt, "main-sheet");
    assert!(sheet[0] < 200.0, "the card has glided over the row's end ({})", sheet[0]);
    assert_eq!(at(200, row), at(200, 330), "a fading sidebar row is drawn over the chat card");
}

/// The "agent is using this browser" strip sits above the page, so it never covers the page's
/// first row.
#[test]
#[ignore = "requires the installed Chromium engine"]
fn the_agent_strip_sits_above_the_page_not_over_it() {
    let _engine = BROWSER_ENGINE.lock().unwrap_or_else(|e| e.into_inner());
    let (mut rt, profile, _) = real_browser(1100.0, ColorMode::Dark);
    let page = rect_of(&rt, "browser-surface");
    rt.update(|s, _| {
        s.browser_agent.controlling =
            Some(crate::browser_agent::Controlling { thread: 1, since: std::time::Instant::now() })
    });
    rt.frame(0.016);
    let (strip, moved) = (rect_of(&rt, "browser-agent-control"), rect_of(&rt, "browser-surface"));
    assert!(strip[1] + strip[3] <= moved[1], "the strip ends above the page: {strip:?} vs {moved:?}");
    assert!(moved[1] > page[1], "the page starts lower while the strip shows: {page:?} vs {moved:?}");
    eprintln!("strip {strip:?} page {page:?} -> {moved:?}");
    rt.state.browser.shutdown();
    let _ = std::fs::remove_dir_all(profile);
}

#[test]
fn subagent_chats_nest_under_their_parent_and_open_when_they_matter() {
    use crate::thread::Thread;
    let mut rt = keyed_runtime();
    rt.update(|s, _| {
        s.threads.push(Thread::new(1, "Parent".into(), None));
        for id in [2, 3] {
            let mut child = Thread::new(id, format!("Child {id}"), None);
            child.delegated_from = Some(1);
            s.threads.push(child);
        }
        // A subagent chat whose parent is gone stands on its own.
        let mut orphan = Thread::new(4, "Orphan".into(), None);
        orphan.delegated_from = Some(99);
        s.threads.push(orphan);
        assert_eq!(s.sidebar_order(), [4, 1], "children are under their parent, shut");
        s.expanded_chats.insert(1);
        assert_eq!(s.sidebar_order(), [4, 1, 2, 3]);
        s.expanded_chats.clear();
        s.open_chat(3);
        assert_eq!(s.sidebar_order(), [4, 1, 2, 3], "the open subagent chat is never hidden");
        s.open_chat(4);
        assert_eq!(s.sidebar_order(), [4, 1]);
        s.threads.iter_mut().find(|t| t.id == 1).unwrap().archived = true;
        assert_eq!(s.sidebar_order(), [4, 3, 2], "with the parent archived they stand on their own");
    });
    rt.frame(0.0);
}

#[test]
fn a_chat_with_agents_has_one_mark_and_room_for_its_name() {
    let mut s = hermetic();
    crate::pages::trail_scenes::team(&mut s);
    let mut rt = Runtime::new(s, view, (1240.0, 780.0), Env::new(false, 1.0));
    rt.frame(0.0);
    let marks = |rt: &Runtime<Molly>| texts_in(rt, "thread-1").join("|");
    assert!(marks(&rt).contains("Launch the pricing page") && marks(&rt).contains("2 chats"), "{}", marks(&rt));
    let count =
        |rt: &Runtime<Molly>, what: &str| rt.elements().iter().filter(|e| e.key.as_deref() == Some(what)).count();
    assert_eq!(count(&rt, "status-working"), 1, "the chat and its agents share one mark");
    // Its agents' work is its own, also while it only waits for them.
    rt.update(|s, _| s.threads[0].status = crate::thread::ThreadStatus::Idle);
    rt.frame(0.0);
    assert_eq!(count(&rt, "status-working"), 1);
    // Its rows keep their two lines and their height, also with a result nobody has read.
    let row = rect_of(&rt, "thread-1");
    assert_eq!(row[3], crate::theme::CHAT_ROW_H);
    rt.update(|s, _| {
        s.active_thread = None;
        s.threads[0].unread = true;
        s.threads[0].push(crate::thread::Item::Assistant { text: "The pricing page is ready.".into() });
    });
    rt.frame(0.0);
    assert_eq!(rect_of(&rt, "thread-1"), row);
    assert!(marks(&rt).contains("The pricing page is ready") && !marks(&rt).contains("2 chats"), "{}", marks(&rt));
    rt.update(|s, _| s.threads[0].unread = false);
    rt.frame(0.0);
    // Open, each row has its own.
    click(&mut rt, "subagents-1");
    rt.settle_all();
    rt.frame(1.0);
    assert_eq!(count(&rt, "status-working"), 2);
}

/// An agent's question is on the box of the chat that started it. The sidebar unfolds only when
/// that chat isn't there to ask.
#[test]
fn an_agents_question_unfolds_the_sidebar_only_away_from_its_chat() {
    let mut s = hermetic();
    crate::pages::trail_scenes::team_asks(&mut s);
    let mut rt = Runtime::new(s, view, (1240.0, 780.0), Env::new(false, 1.0));
    rt.frame(0.0);
    let count =
        |rt: &Runtime<Molly>, what: &str| rt.elements().iter().filter(|e| e.key.as_deref() == Some(what)).count();
    assert!(!rt.state.subagents_open(1));
    assert_eq!((count(&rt, "status-waiting"), count(&rt, "status-working")), (1, 0), "the chat's one mark says it");
    // Someone who wants to see them still can, and shut them again.
    click(&mut rt, "subagents-1");
    rt.frame(1.0);
    assert!(rt.state.subagents_open(1));
    click(&mut rt, "subagents-1");
    rt.update(|s, _| s.start_new_chat());
    rt.settle_all();
    rt.frame(1.0);
    assert!(rt.state.subagents_open(1));
    assert_eq!(
        (count(&rt, "status-waiting"), count(&rt, "status-working")),
        (1, 2),
        "each row has its own: the chat, and its two agents"
    );
}

#[test]
fn keyboard_toggling_subagent_chats_keeps_focus_on_the_disclosure() {
    let mut s = hermetic();
    crate::scene_subagents(&mut s, true);
    s.expanded_chats.clear();
    let mut rt = Runtime::new(s, view, (560.0, 480.0), Env::new(false, 1.0));
    rt.frame(0.0);
    click(&mut rt, "sidebar-toggle");
    rt.update(|_, tx| tx.focus("subagents-1", true));
    rt.frame(0.0);
    assert_eq!(rt.presented_focus_key(), Some("subagents-1"));

    for open in [true, false] {
        press(&mut rt, Key::Text(" ".into()), Mods::default());
        assert_eq!(rt.state.subagents_open(1), open);
        assert_eq!(rt.presented_focus_key(), Some("subagents-1"));
    }
}

#[test]
fn chat_rows_always_show_their_provider_logo() {
    use crate::state::Project;
    use crate::thread::Thread;
    let mut rt = runtime();
    rt.update(|s, _| {
        s.projects.push(Project { id: 1, name: "Briar".into(), path: "/tmp/briar".into() });
        let mut t1 = Thread::new(1, "Chat 1".into(), None);
        t1.provider = "opencode".into();
        let mut t2 = Thread::new(2, "Chat 2".into(), Some(1));
        t2.provider = "opencode".into();
        s.threads.push(t1);
        s.threads.push(t2);
    });
    rt.frame(0.0);
    assert!(rt.find("thread-1").is_some());
    let top_logo = rect_of(&rt, "chat-agent-1");
    let nested_logo = rect_of(&rt, "chat-agent-2");
    assert!(
        (top_logo[0] - nested_logo[0]).abs() < 0.5,
        "nested chat logos line up on the same vertical rail ({top_logo:?} vs {nested_logo:?})"
    );
    rt.update(|s, _| s.threads[1].provider = "codex".into());
    rt.frame(0.0);
    assert!(
        rt.find("chat-agent-1").is_some() && rt.find("chat-agent-2").is_some(),
        "two agents: each row still carries its logo"
    );
}

#[test]
fn work_group_unifies_turn_steps_live_and_folds_cleanly_without_thought_duplication() {
    use crate::thread::{Item, Thread, ThreadStatus, ToolState};
    let mut rt = runtime();
    let thought_1 = "Let me explore the repository layout first.";
    let thought_2 = "Let me inspect package.json and README next.";
    let live_thought = "Checking the component styles before summarizing.";
    rt.update(|s, _| {
        let mut t = Thread::new(93, "Analyze repo".into(), None);
        t.status = ThreadStatus::Working;
        t.turn_since = Some(crate::clock::now() - 20);
        t.thinking = live_thought.into();
        t.push(Item::User {
            text: "Analyze repo".into(),
            attachments: Vec::new(),
            context: Vec::new(),
            checkpoint: None,
        });
        t.push(Item::Thought { text: thought_1.into() });
        t.push(Item::Tool {
            id: "a".into(),
            name: "Shell".into(),
            summary: "ls -la".into(),
            state: ToolState::Done,
            output: "ok".into(),
            diffs: Vec::new(),
            steps: Vec::new(),
        });
        t.push(Item::Thought { text: thought_2.into() });
        t.push(Item::Tool {
            id: "b".into(),
            name: "Read".into(),
            summary: "README.md".into(),
            state: ToolState::Running,
            output: String::new(),
            diffs: Vec::new(),
            steps: Vec::new(),
        });
        s.threads.push(t);
        s.active_thread = Some(93);
    });
    rt.frame(0.0);

    // While it works: one line that says what is happening. The steps so far are one press away.
    assert_eq!(texts_in(&rt, "run-1").first().map(String::as_str), Some("Thinking"));
    assert!(rt.find("thought-1").is_none() && rt.find("tool-2-a").is_none());
    click(&mut rt, "run-1");
    assert!(
        rt.find("thought-1").is_some() && rt.find("tool-2-a").is_some() && rt.find("thought-3").is_some(),
        "the steps so far show in order"
    );
    assert!(rt.find("tool-4-b").is_none(), "a quick call joins the steps once it is done");
    assert!(rt.find("thought-5").is_some(), "the thought still arriving is the last step");

    // A short thought is all there: nothing to open, and nothing said twice.
    let title = thought_1.trim_end_matches('.');
    assert_eq!(rt.elements().iter().filter(|e| e.text.as_deref().is_some_and(|t| t.starts_with(title))).count(), 1);

    click(&mut rt, "run-1");
    assert!(rt.find("thought-1").is_none(), "another press folds them");

    // Once the turn finishes, the entire multi-thought + multi-tool turn folds to ONE summary line.
    rt.update(|s, _| {
        let t = &mut s.threads[0];
        t.status = ThreadStatus::Idle;
        t.thinking.clear();
        t.push(Item::Assistant { text: "Briar is a component library.".into() });
    });
    rt.frame(0.0);
    assert!(rt.find("run-1").is_some(), "settled turn folds into one single work summary line");
    assert!(rt.find("run-2").is_none() && rt.find("run-4").is_none(), "no alternating Thought/tool-call ladder");
    assert!(rt.find("tool-2-a").is_none(), "settled work group starts collapsed");

    click(&mut rt, "run-1");
    assert!(
        rt.find("thought-1").is_some() && rt.find("tool-2-a").is_some() && rt.find("tool-4-b").is_some(),
        "clicking the summary opens the full chronological trace"
    );
}

#[test]
fn expanding_a_tool_call_keeps_its_header_in_place_instead_of_jumping_to_the_end() {
    use crate::thread::{Item, Thread, ThreadStatus, ToolState};
    let mut rt = runtime();
    let long_output = (0..40).map(|n| format!("output line {n}")).collect::<Vec<_>>().join("\n");
    rt.update(|s, _| {
        let mut t = Thread::new(95, "Long live trace".into(), None);
        t.status = ThreadStatus::Working;
        t.turn_since = Some(crate::clock::now() - 12);
        t.push(Item::User {
            text: "Run checks".into(),
            attachments: Vec::new(),
            context: Vec::new(),
            checkpoint: None,
        });
        for idx in 0..12 {
            t.push(Item::Tool {
                id: format!("c{idx}"),
                name: "Shell".into(),
                summary: format!("step {idx}"),
                state: ToolState::Done,
                output: long_output.clone(),
                diffs: Vec::new(),
                steps: Vec::new(),
            });
        }
        s.threads.push(t);
        s.active_thread = Some(95);
    });
    rt.frame(0.0);
    rt.frame(0.1);

    // Twelve commands are one step; open it to its calls first.
    click(&mut rt, "run-1");
    rt.settle_all();
    click(&mut rt, "step-1");
    rt.settle_all();
    rt.frame(0.1);
    let feed = rect_of(&rt, "run-feed-1");
    let target = "tool-8-c7";
    let before = rect_of(&rt, target);
    assert!(
        before[1] >= feed[1] - 1.0 && before[1] + before[3] <= feed[1] + feed[3] + 1.0,
        "target starts visible: {before:?} in {feed:?}"
    );

    click(&mut rt, target);
    rt.frame(0.1);
    let after = rect_of(&rt, target);
    assert!(
        (after[1] - before[1]).abs() <= 4.0,
        "expanding {target} must keep its header where it was instead of scrolling to the end: before={before:?} after={after:?}",
    );
}

#[test]
fn live_thinking_stays_calm_on_header_and_expands_on_click() {
    use crate::thread::{Item, Thread, ThreadStatus};
    let mut rt = runtime();
    let live_text = "The user wants me to explore the repository layout first. ".repeat(6);
    rt.update(|s, _| {
        let mut t = Thread::new(94, "Explore".into(), None);
        t.status = ThreadStatus::Working;
        t.turn_since = Some(crate::clock::now() - 6);
        t.thinking = live_text.clone();
        t.push(Item::User { text: "Explore".into(), attachments: Vec::new(), context: Vec::new(), checkpoint: None });
        s.threads.push(t);
        s.active_thread = Some(94);
    });
    rt.frame(0.0);
    let key = "thought-1";
    assert_eq!(
        texts_in(&rt, "run-1").first().map(String::as_str),
        Some("Thinking"),
        "the line never follows the raw reasoning"
    );
    assert!(rt.find(key).is_none(), "the reasoning waits behind the line");
    click(&mut rt, "run-1");
    assert!(rt.find("thought-body-1").is_none(), "a thought starts as its title and a short preview");

    click(&mut rt, key);
    assert!(rt.find("thought-body-1").is_some(), "clicking it opens the reasoning so far");
    assert!(texts_in(&rt, "thought-body-1").join(" ").contains("repository layout"));
}

#[test]
fn the_rail_is_resized_from_its_edge_without_crowding_the_chat() {
    let mut rt = runtime();
    rt.update(|s, _| {
        s.route = crate::state::Route::Chat;
        if !s.rail.is_open() {
            s.rail.toggle();
        }
        s.rail.reset_width();
    });
    rt.frame(0.0);
    rt.frame(1.0);
    let start = rt.state.rail.width();
    let (x, y) = rt.find("rail-edge").expect("the rail has an edge to drag");
    let sheet = rect_of(&rt, "main-sheet");
    let rail = rect_of(&rt, "rail-sheet");
    let bar = rect_of(&rt, "rail-edge-bar");
    assert_eq!([bar[2], bar[3]], [6.0, 42.0]);
    assert!(bar[0] > sheet[0] + sheet[2] && bar[0] + bar[2] < rail[0], "the grip rests inside the 8pt gutter");
    assert!((bar[1] + bar[3] / 2.0 - rail[1] - rail[3] / 2.0).abs() <= 1.0, "halfway down the seam");

    // Dragging left widens it by the distance travelled.
    rt.pointer_move(x, y);
    rt.pointer_down(x, y);
    rt.pointer_move(x - 20.0, y);
    rt.pointer_up(x - 20.0, y);
    rt.frame(0.0);
    assert_eq!(rt.state.rail.width(), start + 20.0);

    // Dragging far past the window's room stops where the chat keeps its comfortable column.
    let (x, y) = rt.find("rail-edge").unwrap();
    rt.pointer_down(x, y);
    rt.pointer_move(x - 2000.0, y);
    rt.pointer_up(x - 2000.0, y);
    rt.frame(0.0);
    let sheet_w = 1240.0 - rt.state.rail.width() - crate::theme::GUTTER - rt.state.sidebar.shown_width();
    assert!(sheet_w >= crate::theme::CHAT_COMFORT_W - 1.0, "the chat keeps its column: {sheet_w}");

    // And past the other way stops at the rail's minimum, never collapsing it.
    let (x, y) = rt.find("rail-edge").unwrap();
    rt.pointer_down(x, y);
    rt.pointer_move(x + 2000.0, y);
    rt.pointer_up(x + 2000.0, y);
    rt.frame(0.0);
    assert_eq!(rt.state.rail.width(), crate::theme::RAIL_MIN_W);
    assert!(rt.state.rail.is_open());

    // A double-click on the edge goes back to the default.
    let (x, y) = rt.find("rail-edge").unwrap();
    rt.pointer_down(x, y);
    rt.pointer_up(x, y);
    rt.pointer_down(x, y);
    rt.pointer_up(x, y);
    rt.frame(0.0);
    assert_eq!(rt.state.rail.width(), rt.state.rail.default_width());
}

#[test]
fn sidebar_resize_clamps_without_losing_its_preference_on_relaunch() {
    let mut rt = chats_open(2);
    rt.set_system_reduced_motion(true);
    rt.frame(0.0);
    let (x, y) = rt.find("sidebar-edge").unwrap();
    let edge = rect_of(&rt, "sidebar-edge");
    let bar = rect_of(&rt, "sidebar-edge-bar");
    let help = rect_of(&rt, "sidebar-help");
    let sheet = rect_of(&rt, "main-sheet");
    assert_eq!(edge[2], crate::shell::RESIZE_TARGET);
    assert!(help[0] + help[2] <= edge[0], "sidebar resize handle must not overlap sidebar controls");
    assert_eq!([bar[2], bar[3]], [6.0, 42.0]);
    assert!(bar[0] > 240.0 && bar[0] + bar[2] < sheet[0], "the grip rests strictly inside the 8pt gutter");
    assert!((bar[1] + bar[3] / 2.0 - sheet[1] - sheet[3] / 2.0).abs() <= 1.0, "halfway down the seam");
    rt.pointer_down(x, y);
    rt.pointer_move(x + 76.0, y);
    rt.frame(0.0);
    rt.pointer_up(x + 76.0, y);
    assert_eq!(rt.state.sidebar.width(), 316.0);

    let saved = serde_json::to_vec(&crate::store::ui_prefs(&rt.state)).unwrap();
    let mut recovered = hermetic();
    recovered.apply_workspace(crate::store::Loaded {
        workspace: crate::store::Workspace { ui: serde_json::from_slice(&saved).unwrap(), ..Default::default() },
        timelines: Default::default(),
        backfilled: false,
        recovery: Default::default(),
        themes: Ok(Vec::new()),
    });
    let mut narrow = Runtime::new(recovered, view, (560.0, 480.0), Env::new(false, 1.0));
    narrow.set_system_reduced_motion(true);
    narrow.frame(0.0);
    assert_eq!(narrow.state.sidebar.width(), 316.0);
    assert!(narrow.find("back-left-page").is_none());
    assert_eq!(rect_of(&narrow, "main-sheet")[2], 560.0 - 2.0 * crate::theme::GUTTER);
    click(&mut narrow, "sidebar-toggle");
    assert_eq!(rect_of(&narrow, "main-sheet")[2], crate::theme::CHAT_MIN_W);
    click(&mut narrow, "sidebar-toggle");
    narrow.set_viewport((1240.0, 780.0), 1.0);
    narrow.frame(0.0);
    assert_eq!(rect_of(&narrow, "back-left-page")[2], 316.0);
    narrow.update(|_, tx| tx.focus("sidebar-edge", true));
    narrow.frame(0.0);
    press(&mut narrow, Key::Right, Mods::default());
    assert_eq!(narrow.state.sidebar.width(), 332.0);
    press(&mut narrow, Key::End, Mods::default());
    assert_eq!(narrow.state.sidebar.width(), crate::theme::SIDEBAR_MAX_W);
}

#[test]
fn split_dividers_resize_both_axes_and_restore_after_compacting() {
    use crate::panes::{Edge, Node};
    let mut rt = chats_open(3);
    rt.set_system_reduced_motion(true);
    rt.update(|s, _| {
        s.dock_at(1, &[2], Edge::Right);
        s.dock_at(2, &[3], Edge::Bottom);
    });
    rt.frame(0.0);
    for (handle, pane, axis, dx, dy) in
        [("split-divider-[]-0", "pane-1", 2, 60.0_f32, 0.0_f32), ("split-divider-[1]-0", "pane-2", 3, 0.0, 44.0)]
    {
        let start = rect_of(&rt, pane)[axis];
        let edge = rect_of(&rt, handle);
        assert_eq!(edge[axis], crate::shell::RESIZE_TARGET);
        assert_eq!(rect_of(&rt, &format!("{handle}-bar"))[axis], 2.0);
        // Grab off-centre inside the hit target, not just on the one-point visible divider.
        let (x, y) = (
            edge[0] + if dx != 0.0 { edge[2] / 2.0 + 3.0 } else { edge[2] / 4.0 },
            edge[1] + if dy != 0.0 { edge[3] / 2.0 + 3.0 } else { edge[3] / 4.0 },
        );
        rt.pointer_down(x, y);
        rt.pointer_move(x + dx / 2.0, y + dy / 2.0);
        rt.frame(0.0);
        rt.pointer_move(x + dx, y + dy);
        rt.frame(0.0);
        rt.pointer_up(x + dx, y + dy);
        rt.frame(0.0);
        let resized = rect_of(&rt, pane)[axis];
        assert!((resized - start - dx - dy).abs() <= 1.0, "{handle}: {start} -> {resized}");
    }
    rt.update(|_, tx| tx.focus("split-divider-[1]-0", true));
    rt.frame(0.0);
    let before = rect_of(&rt, "pane-2")[3];
    press(&mut rt, Key::Down, Mods::default());
    assert!((rect_of(&rt, "pane-2")[3] - before - 16.0).abs() <= 1.0);
    press(&mut rt, Key::End, Mods::default());
    assert!((rect_of(&rt, "pane-3")[3] - crate::theme::PANE_MIN_H).abs() <= 1.0);
    let resized = rect_of(&rt, "pane-2");
    let saved = serde_json::to_vec(&crate::store::ui_prefs(&rt.state)).unwrap();
    rt.update(|s, _| {
        let ui: crate::store::UiPrefs = serde_json::from_slice(&saved).unwrap();
        s.panes.tree = None;
        s.restore_panes(ui.split);
    });
    rt.set_viewport((560.0, 480.0), 1.0);
    rt.frame(0.0);
    assert!(rt.find("split-tabs").is_some() && rt.find("split-divider-[]-0").is_none());
    rt.set_viewport((1240.0, 780.0), 1.0);
    rt.frame(0.0);
    assert_eq!(rect_of(&rt, "pane-2"), resized);
    let old: Node = serde_json::from_str(r#"{"Split":["Row",[{"Pane":1},{"Pane":2}]]}"#).unwrap();
    assert_eq!(old, Node::Split(crate::panes::Axis::Row, vec![Node::Pane(1), Node::Pane(2)], Vec::new()));
}

#[test]
fn escape_closes_only_the_floating_rail_and_returns_focus() {
    for (theme, mode) in [("light", ColorMode::Light), ("dark", ColorMode::Dark)] {
        let mut rt = keyed_runtime();
        rt.update(|s, _| s.settings.color_mode = mode);
        rt.set_system_reduced_motion(true);
        click(&mut rt, "rail-toggle");
        press(&mut rt, Key::Escape, Mods::default());
        assert!(rt.state.rail.is_open());
        rt.set_viewport((560.0, 480.0), 1.0);
        rt.frame(0.016);
        rt.update(|_, tx| tx.focus("rail-close", true));
        rt.frame(0.016);
        snap_window(&mut rt, &format!("floating-rail-open-{theme}"));
        press(&mut rt, Key::Escape, Mods::default());
        assert!(!rt.state.rail.is_open());
        assert_eq!(rt.presented_focus_key(), Some("rail-toggle"));
        snap_window(&mut rt, &format!("floating-rail-dismissed-{theme}"));
    }
}

#[test]
fn the_rail_and_sidebar_give_way_in_order_as_the_window_narrows() {
    use crate::shell::Extents;
    use crate::theme::*;
    let chat = CHAT_MIN_W;
    // Room to spare: every pane keeps the width it was given.
    let wide = Extents::fit(1600.0, Some(260.0), 260.0, Some(520.0), chat);
    assert_eq!((wide.sidebar, wide.rail), (260.0, 520.0));
    assert!(wide.rail_max <= RAIL_MAX_W && wide.rail_max >= 520.0);
    // The chat never loses its minimum while the panes can still shrink.
    for window in [1240.0, 1100.0, 1000.0, 900.0, 800.0, 700.0, 600.0, 560.0] {
        let e = Extents::fit(window, Some(260.0), 260.0, Some(760.0), chat);
        if e.rail_floats {
            // Too narrow for both: the rail lies over the chat, which keeps its own minimum.
            assert!(window < GUTTER + SIDEBAR_MIN_W + chat + RAIL_FLOOR_W, "{window}: {e:?}");
            assert!(window - 2.0 * GUTTER - e.sidebar >= chat - 0.5 && e.rail <= window - e.sidebar, "{window}: {e:?}");
            continue;
        }
        let left = window - GUTTER - e.sidebar - e.rail;
        assert!(e.rail >= RAIL_FLOOR_W && e.sidebar >= SIDEBAR_MIN_W.min(260.0));
        if e.rail > RAIL_FLOOR_W {
            assert!(left >= chat - 0.5, "{window}: chat has {left}");
        }
        assert!(e.rail_max >= RAIL_MIN_W && e.rail_max <= RAIL_MAX_W);
    }
    // The saved width is only a preference: a roomy window draws all of it again.
    let narrow = Extents::fit(800.0, Some(260.0), 260.0, Some(760.0), chat);
    assert!(narrow.rail < 760.0);
    assert_eq!(Extents::fit(1700.0, Some(260.0), 260.0, Some(760.0), chat).rail, 760.0);
    // A split chat asks for more, and the rail leaves it.
    let split = Extents::fit(1240.0, Some(260.0), 260.0, Some(520.0), 2.0 * chat);
    assert!(split.rail <= 1240.0 - GUTTER - 260.0 - 2.0 * chat + 0.5 || split.rail == RAIL_FLOOR_W);
    // A closed rail takes nothing.
    assert_eq!(Extents::fit(1240.0, Some(260.0), 260.0, None, chat).rail, 0.0);
    // A small window never squeezes the chat to nothing: the rail floats over it instead, at
    // most its minimum width and never over the sidebar, and docks again once there is room.
    let small = Extents::fit(560.0, Some(240.0), 240.0, Some(520.0), chat);
    assert!(small.rail_floats && small.rail == 560.0 - 240.0 && small.sidebar == 240.0, "{small:?}");
    let roomier = Extents::fit(700.0, Some(240.0), 240.0, Some(520.0), chat);
    assert!(roomier.rail_floats && roomier.rail == RAIL_MIN_W, "{roomier:?}");
    let closed_sidebar = Extents::fit(700.0, None, 240.0, Some(520.0), chat);
    assert!(!closed_sidebar.rail_floats && 700.0 - GUTTER - closed_sidebar.rail >= chat - 0.5, "{closed_sidebar:?}");
    assert!(
        !Extents::fit(1240.0, Some(240.0), 240.0, Some(520.0), 3.0 * chat).rail_floats,
        "a split gives way as before"
    );
}

#[test]
fn keyboard_line_comments_work_in_both_workspace_views() {
    for files in [false, true] {
        let mut s = hermetic();
        let (view_key, note) = if files {
            crate::scene_files(&mut s, true);
            ("files-code", "file-note")
        } else {
            crate::scene_changes(&mut s);
            ("changes-diff", "diff-note")
        };
        let mut rt = Runtime::new(s, view, (1240.0, 780.0), Env::new(false, 1.0));
        rt.on_key = Some(crate::shell::on_key);
        rt.frame(0.016);
        rt.update(|_, tx| tx.focus(view_key, true));
        rt.frame(0.016);
        press(&mut rt, Key::Home, Mods::default());
        press(&mut rt, Key::Enter, Mods::default());
        assert!(rt.find(note).is_some(), "{view_key}: Return comments on the cursor line");
        press(&mut rt, Key::Escape, Mods::default());
        assert!(rt.find(note).is_none());
        assert!(rt.state.composer_context.is_empty());
        press(&mut rt, Key::Down, Mods::default());
        press(&mut rt, Key::Enter, Mods::default());
        assert!(rt.find(note).is_some(), "{view_key}: Escape returns to the code");
    }
}

#[test]
fn changes_refresh_keeps_unfinished_comments_visible_and_unsent() {
    use rune_kit::diff::{FileDiff, FileStatus, LineRange, LineRef, Side};
    for (theme, mode) in [("light", ColorMode::Light), ("dark", ColorMode::Dark)] {
        let original = FileDiff::from_texts("a.rs", "first\nold\nlast\n", "first\nselected\nlast\n");
        let mut removed = FileDiff::from_texts("a.rs", "first\nold\nlast\n", "");
        removed.status = FileStatus::Deleted;
        removed.new_path = None;
        for (case, new, line) in [
            ("edited", vec![FileDiff::from_texts("a.rs", "first\nold\nlast\n", "first\nedited\nlast\n")], None),
            (
                "moved",
                vec![FileDiff::from_texts("a.rs", "first\nold\nlast\n", "first\ninserted\nselected\nlast\n")],
                Some(3),
            ),
            ("deleted", vec![FileDiff::from_texts("a.rs", "first\nold\nlast\n", "first\nlast\n")], None),
            ("removed", vec![removed.clone()], None),
            ("reverted", Vec::new(), None),
        ] {
            let mut s = hermetic();
            s.settings.color_mode = mode;
            crate::scene_changes(&mut s);
            s.rail_diffs.set_files(vec![original.clone()]);
            let mut rt = Runtime::new(s, view, (1240.0, 780.0), Env::new(mode == ColorMode::Dark, 1.0));
            rt.frame(0.016);
            rt.update(|s, tx| {
                crate::rail::open_diff_note(s, LineRange::line(0, LineRef::new(Side::New, 2)), tx);
                s.diff_note.as_mut().unwrap().edit = rune::TextEdit::new("Please clarify this.");
                s.land_changes(s.rail_req, &s.workspace_root().unwrap(), "main".into(), new, 1, Vec::new());
            });
            rt.frame(0.016);
            assert!(rt.find("diff-note-notice").is_some(), "{case}: show the in-card notice");
            assert_eq!(rt.state.rail_diffs.annotations().first().map(|a| a.at.line), line);
            assert_eq!(rt.state.diff_note.as_ref().unwrap().edit.text, "Please clarify this.");
            assert!(rt.state.composer_context.is_empty());
            snap_window(&mut rt, &format!("comment-refresh-{case}-{theme}"));
            click(&mut rt, "diff-note-cancel");
            assert!(rt.state.diff_note.is_none());
        }
    }
}

#[test]
fn a_comment_on_diff_lines_opens_under_them_and_goes_to_the_chat_with_its_words() {
    use rune_kit::diff::{FileDiff, LineRange, LineRef, Side};
    let mut s = hermetic();
    crate::scene_changes(&mut s);
    s.rail_diffs.set_files(vec![FileDiff::from_texts("a.rs", "one\ntwo\n", "one\n2\n")]);
    let mut rt = Runtime::new(s, view, (1240.0, 780.0), Env::new(false, 1.0));
    rt.on_key = Some(crate::shell::on_key);
    rt.frame(0.016);
    assert!(rt.find("diff-note").is_none());
    rt.update(|s, tx| crate::rail::open_diff_note(s, LineRange::line(0, LineRef::new(Side::New, 2)), tx));
    rt.frame(0.0);
    assert!(rt.find("diff-note").is_some(), "the box opens under the line");
    // Escape puts it away without sending anything.
    rt.update(|s, tx| crate::rail::open_diff_note(s, LineRange::line(0, LineRef::new(Side::New, 1)), tx));
    rt.frame(0.0);
    press(&mut rt, Key::Escape, Mods::default());
    assert!(rt.state.diff_note.is_none(), "state");
    assert!(rt.find("diff-note").is_none(), "view");
    assert!(rt.state.composer_context.is_empty());
    rt.update(|s, tx| crate::rail::open_diff_note(s, LineRange::line(0, LineRef::new(Side::New, 2)), tx));
    rt.frame(0.0);
    // Typing goes to the box, and Enter hands the lines and the words to the composer.
    rt.key(KeyEvent { key: Key::Text("rename this".into()), mods: Mods::default() });
    rt.frame(0.0);
    press(&mut rt, Key::Enter, Mods::default());
    rt.frame(0.0);
    assert!(rt.find("diff-note").is_none() && rt.state.diff_note.is_none());
    let chip = rt.state.composer_context.last().expect("the lines are on the composer");
    assert_eq!((chip.source.as_str(), chip.note.as_str()), ("After · L2", "rename this"));
}

#[test]
fn a_wide_rail_sets_the_diff_side_by_side_and_a_narrow_one_stacks_it() {
    use rune_kit::diff::DiffMode;
    let mut s = hermetic();
    crate::scene_changes(&mut s);
    assert_eq!(s.rail_diffs.mode(), DiffMode::Unified);
    s.rail.set_width(crate::theme::RAIL_SPLIT_W);
    let mut rt = Runtime::new(s, view, (1600.0, 780.0), Env::new(false, 1.0));
    rt.set_system_reduced_motion(true);
    for (width, mode) in [(1600.0, DiffMode::Split), (990.0, DiffMode::Unified), (1600.0, DiffMode::Split)] {
        rt.set_viewport((width, 780.0), 1.0);
        rt.frame(0.016);
        rt.frame(0.016);
        assert_eq!(rt.state.rail_diffs.mode(), mode, "window width {width}");
        assert_eq!(rt.state.rail.width(), crate::theme::RAIL_SPLIT_W);
    }
}

#[test]
fn consecutive_switches_read_as_one_centred_divider() {
    use crate::thread::Item;
    let mut s = hermetic();
    crate::scene_changes(&mut s);
    crate::checkpoints::scene(&mut s);
    crate::git_actions::scene_status(&mut s);
    agents_on(&mut s);
    s.checkpoints.turn_scope = false;
    s.rail_branch = "design/settings".into();
    s.auto_refresh.total_files = s.rail_diffs.files().len();
    s.rail.set_width(556.0);
    s.settings.color_mode = ColorMode::Light;
    s.threads[0].push(Item::Switch {
        from: "OpenCode · Muse Ember".into(),
        to: "Claude Code · Opus".into(),
        handoff: true,
    });
    s.threads[0].push(Item::Switch {
        from: "Claude Code · Opus".into(),
        to: "Claude Code · Haiku 5.5".into(),
        handoff: false,
    });
    let checkpoint = s.threads[0].items.iter().find_map(|it| match it {
        Item::User { checkpoint, .. } => checkpoint.clone(),
        _ => None,
    });
    s.threads[0].push(Item::User { text: "Check the tests".into(), attachments: vec![], context: vec![], checkpoint });
    let mut rt = Runtime::new(s, view, (1240.0, 780.0), Env::new(false, 1.0));
    rt.frame(0.016);
    let collapsed = texts_in(&rt, "timeline");
    assert!(collapsed.iter().any(|v| v == "Handed off to Claude Code · Haiku 5.5"));
    assert!(!collapsed.iter().any(|v| v.contains("Opus")));
    let toolbar = rect_of(&rt, "composer-controls");
    for key in ["composer-add", "composer-send"] {
        let control = rect_of(&rt, key);
        assert!(control[1] >= toolbar[1] && control[1] + control[3] <= toolbar[1] + toolbar[3]);
    }
    snap_window(&mut rt, "review-thread");
    // A divider, not a disclosure: hairlines either side of the centred destination.
    let divider =
        rt.elements().into_iter().find(|e| e.key.as_deref() == Some("switches-1-2")).expect("the divider shows");
    assert!(!divider.focusable && divider.role != "button", "nothing to open");
    let [x, _, w, _] = divider.rect;
    let label = rt
        .elements()
        .into_iter()
        .find(|e| e.text.as_deref() == Some("Handed off to Claude Code · Haiku 5.5"))
        .expect("the destination")
        .rect;
    assert!((label[0] + label[2] / 2.0 - (x + w / 2.0)).abs() < 1.0, "centred: {label:?} in {x} + {w}");
    assert!(collapsed.iter().any(|v| v == "Check the tests"));
}

#[test]
fn only_expanded_files_contribute_to_horizontal_diff_scroll() {
    use rune_kit::diff::FileDiff;
    for width in [990.0, 1600.0] {
        let mut s = hermetic();
        crate::scene_changes(&mut s);
        s.rail.set_width(crate::theme::RAIL_SPLIT_W);
        s.rail_diffs.set_files(vec![
            FileDiff::from_texts("wide.rs", "old", &"x".repeat(500)),
            FileDiff::from_texts("small.rs", "a", "b"),
        ]);
        let mut rt = Runtime::new(s, view, (width, 780.0), Env::new(false, 1.0));
        rt.set_system_reduced_motion(true);
        let extent = |rt: &mut Runtime<Molly>| {
            for _ in 0..3 {
                rt.frame(0.016);
            }
            rt.scroll_max_f64("changes-diff/scroll-scroll-area/scroll").unwrap().0
        };
        assert!(extent(&mut rt) > 0.0);
        rt.update(|s, _| s.rail_diffs.set_collapsed(0, true));
        assert_eq!(extent(&mut rt), 0.0);
        click(&mut rt, "changes-summary");
        click(&mut rt, "changes-fold-all");
        assert_eq!(extent(&mut rt), 0.0);
        assert!((0..2).all(|i| rt.state.rail_diffs.collapsed(i)), "both files folded at {width}");
        assert!(
            !rt.elements()
                .iter()
                .any(|e| !e.exiting && e.path.ends_with("changes-diff/scroll-scroll-area/scroll-bar-x")),
            "horizontal bar at {width}"
        );
        click(&mut rt, "changes-summary");
        click(&mut rt, "changes-fold-all");
        assert!(extent(&mut rt) > 0.0);
    }
}

#[test]
fn narrow_changes_scrolls_code_without_moving_the_numbers() {
    let mut s = hermetic();
    crate::scene_changes(&mut s);
    let mut rt = Runtime::new(s, view, (990.0, 680.0), Env::new(false, 1.0));
    rt.set_system_reduced_motion(true);
    rt.frame(0.016);
    rt.frame(0.016);
    let first = rect_of(&rt, "gutter");
    let code = rect_of(&rt, "code");
    let gutters: Vec<_> =
        rt.elements().into_iter().filter(|e| e.key.as_deref() == Some("gutter")).take(7).map(|e| e.rect).collect();
    assert_eq!(gutters.len(), 7);
    for (i, r) in gutters.iter().enumerate() {
        assert_eq!(r[1], first[1] + i as f32 * 20.0, "one 20pt row per source line");
    }
    rt.wheel_xy(code[0] + 32.0, first[1] + 10.0, -80.0, 0.0);
    rt.frame(0.016);
    rt.frame(0.016);
    assert!(rect_of(&rt, "code")[0] < code[0]);
    assert_eq!(rect_of(&rt, "gutter"), first);
    click(&mut rt, "changes-summary");
    click(&mut rt, "changes-wrap");
    rt.settle_all();
    assert!(rt.state.settings.diff_line_wrap && rect_of(&rt, "gutter")[3] > first[3]);
    click(&mut rt, "changes-summary");
    click(&mut rt, "changes-wrap");
    rt.settle_all();
    assert_eq!(rect_of(&rt, "gutter"), first);
}

#[test]
fn changes_does_not_call_an_unavailable_preview_empty() {
    use rune_kit::diff::{FileDiff, FileStatus};
    let mut s = hermetic();
    crate::scene_changes(&mut s);
    let mut file = FileDiff::from_texts("large.txt", "", "");
    file.status = FileStatus::Added;
    file.old_path = None;
    let root = s.workspace_root().unwrap();
    s.land_changes(s.rail_req, &root, "main".into(), vec![file], 1, vec!["large.txt can’t be read".into()]);
    let mut rt = Runtime::new(s, view, (1240.0, 780.0), Env::new(false, 1.0));
    rt.frame(0.016);
    assert_eq!(texts_in(&rt, "changes-diff").last().map(String::as_str), Some("No lines to show"));
}

#[test]
fn unified_diff_has_one_address_per_row_and_comments_on_the_displayed_side() {
    let mut s = hermetic();
    crate::scene_changes(&mut s);
    s.rail_diffs.set_files(vec![rune_kit::diff::FileDiff::from_texts(
        "a.rs",
        "first\nremoved\nlast\n",
        "first\nlast\n",
    )]);
    let mut rt = Runtime::new(s, view, (1240.0, 780.0), Env::new(false, 1.0));
    rt.on_key = Some(crate::shell::on_key);
    rt.frame(0.016);
    let numbers: Vec<_> = texts_in(&rt, "changes-diff").iter().filter_map(|t| t.parse::<u32>().ok()).collect();
    assert_eq!(numbers, [1, 2, 2], "context follows the new file; removed lines use the old one");
    for (line, source) in [("removed", "Before · L2"), ("last", "After · L2")] {
        let y = rt
            .elements()
            .iter()
            .find(|e| e.text.as_deref() == Some(line))
            .map(|e| e.rect[1] + e.rect[3] / 2.0)
            .unwrap();
        let x = rect_of(&rt, "gutter")[0];
        rt.pointer_move(x + 72.0, y);
        rt.frame(0.016);
        let plus = rt
            .elements()
            .into_iter()
            .find(|e| e.key.as_deref() == Some("plus") && (e.rect[1] + e.rect[3] / 2.0 - y).abs() < 1.0)
            .unwrap()
            .rect;
        assert!(plus[0] >= x && plus[0] + plus[2] <= x + rect_of(&rt, "gutter")[2]);
        let px = plus[0] + plus[2] / 2.0;
        rt.pointer_move(px, y);
        rt.pointer_down(px, y);
        rt.pointer_up(px, y);
        rt.frame(0.016);
        assert_eq!(rt.state.diff_note.as_ref().unwrap().context.source, source);
        press(&mut rt, Key::Escape, Mods::default());
        rt.settle_all();
    }
}

#[test]
fn the_comment_plus_takes_the_place_of_the_line_number_it_comments_on() {
    let mut s = hermetic();
    crate::scene_changes(&mut s);
    let mut rt = Runtime::new(s, view, (1240.0, 780.0), Env::new(false, 1.0));
    rt.frame(0.016);
    // Over the code of the added `format!` line (the fixture's line 4), its gutter shows a +.
    rt.pointer_move(1000.0, 310.0);
    for _ in 0..30 {
        rt.frame(1.0 / 60.0);
    }
    assert!(rt.find("plus").is_some(), "hovering a line shows its +");
    snap_window(&mut rt, "diff-plus");
}

/// The middle of the + of the line at `y`. Every line has one, centred on its own number, so where it
/// is depends on how many digits that has and how wide the system's font draws them.
fn plus_at(rt: &Runtime<Molly>, y: f32) -> (f32, f32) {
    rt.elements()
        .iter()
        .find(|e| e.key.as_deref() == Some("plus") && (e.rect[1]..=e.rect[1] + e.rect[3]).contains(&y))
        .map(|e| (e.rect[0] + e.rect[2] / 2.0, e.rect[1] + e.rect[3] / 2.0))
        .expect("the line has a +")
}

#[test]
fn a_file_line_takes_a_comment_from_the_same_plus_as_a_diff_line() {
    let mut s = hermetic();
    crate::scene_files(&mut s, true);
    let mut rt = Runtime::new(s, view, (1240.0, 780.0), Env::new(false, 1.0));
    rt.on_key = Some(crate::shell::on_key);
    for _ in 0..40 {
        rt.frame(1.0 / 60.0);
    }
    // Line 6 of the file, 20pt lines from 100.
    let (x, y) = (900.0, 210.0);
    rt.pointer_move(x, y);
    for _ in 0..30 {
        rt.frame(1.0 / 60.0);
    }
    snap_window(&mut rt, "file-plus");
    let (px, py) = plus_at(&rt, y);
    rt.pointer_down(px, py);
    rt.pointer_up(px, py);
    for _ in 0..8 {
        rt.frame(1.0 / 60.0);
    }
    let (_, card) = rt.find("file-note").expect("the box opens under the line");
    assert!(card > y && card < y + 80.0, "right under the line: {card} vs {y}");
    snap_window(&mut rt, "file-note");
    rt.key(KeyEvent { key: Key::Text("why is this here".into()), mods: Mods::default() });
    rt.frame(0.0);
    press(&mut rt, Key::Enter, Mods::default());
    assert!(rt.find("file-note").is_none() && rt.state.file_note.is_none());
    let chip = rt.state.composer_context.last().expect("the line is on the composer");
    assert_eq!(
        (chip.kind, chip.source.as_str(), chip.note.as_str()),
        (crate::thread::ContextKind::File, "L6", "why is this here")
    );
    assert!(chip.body.contains("src/files.rs"));
}

#[test]
fn a_file_comment_opens_in_place_in_a_scrolled_file_and_closes_back() {
    let mut s = hermetic();
    crate::scene_files(&mut s, true);
    let mut rt = Runtime::new(s, view, (1240.0, 780.0), Env::new(false, 1.0));
    rt.on_key = Some(crate::shell::on_key);
    for _ in 0..40 {
        rt.frame(1.0 / 60.0);
    }
    rt.update(|_, tx| tx.scroll_to_instant("files-code/scroll-scroll-area/scroll", 0.0, 400.0));
    for _ in 0..10 {
        rt.frame(1.0 / 60.0);
    }
    let (px, py) = plus_at(&rt, 310.0);
    rt.pointer_move(px, py);
    rt.pointer_down(px, py);
    rt.pointer_up(px, py);
    for _ in 0..8 {
        rt.frame(1.0 / 60.0);
    }
    let (_, card) = rt.find("file-note").expect("the box is open");
    assert!(
        card > py && card < py + 80.0,
        "the box opened by its line, not at the top of the file: box {card}, line {py}"
    );
    rt.update(|s, _| s.close_file_note());
    for _ in 0..8 {
        rt.frame(1.0 / 60.0);
    }
    assert!(rt.find("file-note").is_none());
    // The lines are back where they were: the same one is under the pointer, so its + opens the same box.
    rt.pointer_move(px, py);
    rt.pointer_down(px, py);
    rt.pointer_up(px, py);
    for _ in 0..8 {
        rt.frame(1.0 / 60.0);
    }
    let (_, again) = rt.find("file-note").expect("the same line opens again");
    assert!((again - card).abs() < 2.0, "scrolled back: {again} vs {card}");
}

#[test]
fn pressing_the_open_project_to_fold_its_chats_leaves_the_rail_alone() {
    let mut s = hermetic();
    crate::scene_files(&mut s, true);
    assert!(s.rail_preview.is_some() && !s.rail_tree.is_empty());
    let (req, tree) = (s.rail_preview_req, s.rail_tree.len());
    s.select_project(Some(900));
    assert!(s.rail_preview.is_some(), "the open file stays open");
    assert_eq!((s.rail_preview_req, s.rail_tree.len()), (req, tree), "nothing reloads");
}

#[test]
fn the_files_header_toggles_line_wrapping() {
    let mut s = hermetic();
    crate::scene_files(&mut s, true);
    let mut rt = Runtime::new(s, view, (1240.0, 780.0), Env::new(false, 1.0));
    for _ in 0..30 {
        rt.frame(1.0 / 60.0);
    }
    assert!(!rt.state.files_diff.wrap());
    click(&mut rt, "files-wrap-toggle");
    assert!(rt.state.files_diff.wrap());
    click(&mut rt, "files-wrap-toggle");
    assert!(!rt.state.files_diff.wrap());
}

#[test]
fn a_rail_dragged_wide_gives_back_as_the_window_narrows_and_regrows() {
    use crate::shell::Extents;
    let wide = Extents::fit(1800.0, Some(260.0), 260.0, Some(960.0), 288.0);
    assert_eq!(wide.rail, 960.0);
    let narrow = Extents::fit(1100.0, Some(260.0), 260.0, Some(960.0), 288.0);
    assert!(
        narrow.rail < 960.0 && 1100.0 - 8.0 - narrow.sidebar - narrow.rail >= crate::theme::CHAT_COMFORT_W - 0.5,
        "{narrow:?}"
    );
    assert_eq!(Extents::fit(1800.0, Some(260.0), 260.0, Some(960.0), 288.0).rail, 960.0, "the preference comes back");
}

#[test]
fn a_new_chat_names_its_folder_on_the_box_and_picks_it_there() {
    for (theme, mode) in [("light", ColorMode::Light), ("dark", ColorMode::Dark)] {
        let mut s = hermetic();
        agents_on(&mut s);
        s.settings.color_mode = mode;
        s.projects.push(crate::state::Project { id: 1, name: "Molly".into(), path: "/tmp/molly".into() });
        s.projects.push(crate::state::Project { id: 2, name: "Client".into(), path: "/tmp/client".into() });
        s.select_project(Some(1));
        let mut rt = Runtime::new(s, view, (1240.0, 780.0), Env::new(false, 1.0));
        rt.set_system_reduced_motion(true);
        rt.frame(0.0);
        assert_eq!(texts_in(&rt, "launch-heading"), ["What should Molly work on?"]);
        assert_eq!(texts_in(&rt, "launch-project"), ["Molly"]);
        assert!(rt.find("composer-env").is_none(), "the folder is named once");
        let [_, head_y, _, head_h] = rect_of(&rt, "launch-heading");
        let [_, box_y, _, box_h] = rect_of(&rt, "composer-surface");
        assert!(head_y + head_h <= box_y, "the heading sits above the box");
        // The folder is in the box's bottom row.
        let [_, name_y, _, name_h] = rect_of(&rt, "launch-project");
        let [_, tray_y, _, tray_h] = rect_of(&rt, "composer-controls");
        assert!(name_y >= tray_y && name_y + name_h <= tray_y + tray_h, "{name_y} vs {tray_y}");
        // A longer message grows the box downward; the heading keeps its place.
        rt.update(|s, _| s.composer = rune::TextEdit::new("one\ntwo\nthree\nfour"));
        rt.settle_all();
        rt.frame(0.016);
        assert!(rect_of(&rt, "composer-surface")[3] > box_h);
        assert_eq!(rect_of(&rt, "launch-heading")[1], head_y);
        rt.update(|s, _| s.composer = rune::TextEdit::new(""));
        rt.settle_all();
        snap_window(&mut rt, &format!("launch-heading-{theme}"));
        // The name opens the folder and workspace picker under itself.
        click(&mut rt, "launch-project");
        assert_eq!(rt.state.overlay, Some(Overlay::ComposerMenu(ComposerMenuKind::Environment)));
        let [_, menu_y, _, _] = rect_of(&rt, "popover-env");
        assert!(menu_y >= name_y + name_h, "the picker opens under the name: {menu_y} vs {}", name_y + name_h);
        snap_window(&mut rt, &format!("launch-heading-picker-{theme}"));
        click(&mut rt, "env-proj-2");
        assert_eq!(texts_in(&rt, "launch-project"), ["Client"]);
        // Its own copy is a switch beside it, and the folder keeps its name.
        click(&mut rt, "launch-own-copy");
        assert_eq!(
            (rt.state.env_mode, texts_in(&rt, "launch-project")),
            (EnvMode::Worktree, vec!["Client".to_owned()])
        );
        rt.update(|s, _| {
            s.env_mode = EnvMode::Local;
            s.select_project(None);
        });
        rt.frame(0.0);
        assert_eq!(texts_in(&rt, "launch-project"), ["Home folder"]);
    }
}

#[test]
fn a_permission_has_two_answers_and_an_arrow_to_the_ones_that_last() {
    use crate::thread::{ApprovalOption, Item, OptionKind};
    let keys = ["approval-r1-deny", "approval-r1-allow", "ask-more"];
    let long = [
        "Yes, and don't ask again for npm commands in this project",
        "Yes, just this once",
        "No, and tell it what to do instead",
    ];
    for (size, text) in [((1240.0, 780.0), 1.0), ((560.0, 480.0), 1.0), ((560.0, 700.0), 1.5)] {
        for labels in [None, Some(long)] {
            let mut s = hermetic();
            crate::scene_review(&mut s);
            let Some(Item::Approval { options, .. }) = s.threads[0].items.last_mut() else { unreachable!() };
            let covers = options.iter().find_map(|o| o.rule.clone()).unwrap();
            if let Some([always, once, no]) = labels {
                *options = vec![
                    ApprovalOption::new("allow", once, OptionKind::AllowOnce),
                    ApprovalOption { label: always.into(), ..ApprovalOption::always("allow_always", &covers) },
                    ApprovalOption::new("deny", no, OptionKind::RejectOnce),
                ];
            }
            let mut rt = Runtime::new(s, view, size, Env::new(false, 1.0));
            rt.set_system_reduced_motion(true);
            rt.set_system_text_scale(text);
            rt.frame(0.0);
            rt.settle_all();
            let what = format!("{size:?} at {text}, {labels:?}");
            let card = rect_of(&rt, "approval-r1");
            let rects = keys.map(|key| rect_of(&rt, key));
            let beside =
                |[x, y, w, h]: [f32; 4], [next, top, _, tall]: [f32; 4]| x + w < next && y < top + tall && top < y + h;
            let [no, yes, arrow] = rects;
            assert!(beside(yes, arrow), "one line, not touching: {what} {rects:?}");
            // Words that would break give each answer the whole width instead.
            let under = no[1] + no[3] < yes[1] && no[0] == yes[0] && (no[0] + no[2] - arrow[0] - arrow[2]).abs() < 0.5;
            assert!(if labels.is_some() && text > 1.0 { under } else { beside(no, yes) }, "{what} {rects:?}");
            assert!(
                rects[0][0] >= card[0] && rects[2][0] + rects[2][2] <= card[0] + card[2],
                "inside the card: {what} {rects:?}"
            );
            assert!(rects.iter().all(|r| r[2] >= 28.0 && r[3] >= 28.0), "{what} {rects:?}");
            snap_window(&mut rt, &format!("permission-{}-{text}-{}", size.0, labels.is_some()));
            // What lasts says what it covers where it's picked, inside the window.
            click(&mut rt, "ask-more");
            rt.settle_all();
            let said = texts_in(&rt, "answers-menu").join("\n");
            assert!(
                said.contains(labels.map_or("Always allow", |l| l[0]))
                    && said.to_lowercase().contains(&covers.to_lowercase()),
                "{what}: {said}"
            );
            let [x, y, w, h] = rect_of(&rt, "answers-menu");
            assert!(x >= 0.0 && y >= 0.0 && x + w <= size.0 && y + h <= size.1, "{what}: {:?}", [x, y, w, h]);
            snap_window(&mut rt, &format!("permission-menu-{}-{text}-{}", size.0, labels.is_some()));
        }
    }
}

#[test]
fn a_permission_waits_for_a_press_however_it_is_reached() {
    for full in [true, false] {
        let mut s = hermetic();
        crate::scene_review(&mut s);
        let mut rt = Runtime::new(s, view, (1024.0, 640.0), Env::new(false, 1.0));
        rt.set_full_keyboard_access(full);
        rt.set_tab_visits_controls(full);
        rt.frame(0.0);
        rt.settle_all();
        rt.update(|_, tx| tx.focus("approval-r1-deny", true));
        for key in ["ask-more", "approval-r1-allow"] {
            press(&mut rt, Key::Tab, Mods::default());
            rt.update(|_, tx| assert_eq!(tx.focused(), Some(key)));
        }
        assert!(rt.state.current_thread().unwrap().has_pending_approval(), "going past an answer isn't giving it");
        let [_, y, _, h] = rect_of(&rt, "approval-r1-allow");
        assert!(y + h <= rect_of(&rt, "composer-surface")[1], "decisions hidden below composer");
    }
}

#[test]
fn letting_an_agent_use_molly_is_one_press() {
    let mut s = hermetic();
    crate::scene_permission_molly(&mut s, false);
    let mut rt = Runtime::new(s, view, (1024.0, 640.0), Env::new(false, 1.0));
    rt.frame(0.0);
    rt.settle_all();
    let shown = texts_in(&rt, "approval-browser-1").join("\n");
    assert!(
        shown.contains("Let this agent use Molly?")
            && shown.contains("Don't allow")
            && shown.contains("Allow in this chat"),
        "{shown}"
    );
    click(&mut rt, "approval-browser-1-allow");
    assert!(matches!(
        rt.state.threads[0].items.last(),
        Some(crate::thread::Item::Approval { state: crate::thread::ApprovalState::Allowed, .. })
    ));
}

#[test]
fn interface_scale_honors_the_system_and_can_be_reset_from_appearance() {
    let mut s = hermetic();
    s.open_settings(SettingsSection::Appearance);
    let mut rt = minimum_window(s);
    rt.set_system_text_scale(2.0);
    rt.frame(0.0);
    assert_eq!(rt.zoom(), 2.0);
    click(&mut rt, "sidebar-toggle");
    assert!(rt.find("sidebar-dismiss").is_some());
    click(&mut rt, "sidebar-toggle");
    assert!(rt.find("sidebar-dismiss").is_none());
    click(&mut rt, "interface-scale");
    rt.settle_all();
    click(&mut rt, "scale-100");
    assert_eq!(rt.zoom(), 1.0);
    click(&mut rt, "interface-scale");
    rt.settle_all();
    click(&mut rt, "scale-system");
    assert_eq!(rt.zoom(), 2.0);
}

#[test]
fn model_paths_keep_the_model_first_and_preserve_the_source() {
    use crate::agent::models::display_parts;
    assert_eq!(display_parts("main / 6.2 Astra"), ("6.2 Astra", Some("main")));
    assert_eq!(display_parts("60db / DeepSeek V4.1 Flash"), ("DeepSeek V4.1 Flash", Some("60db")));
    assert_eq!(display_parts("org/model"), ("org/model", None));
}

#[test]
fn what_an_agent_made_opens_from_the_chat() {
    use crate::thread::{FileDiff, Item, ShownKind, Thread, ToolState};
    let dir = std::env::temp_dir().join(format!("molly-made-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let at = |name: &str| dir.join(name).to_string_lossy().into_owned();
    std::fs::write(at("tides.html"), "<h1>Tides</h1>").unwrap();
    std::fs::write(at("times.txt"), "Low water 14:40").unwrap();
    let wrote = |id: &str, patch: &str| Item::Tool {
        id: id.into(),
        name: "Edit".into(),
        summary: "tides.html".into(),
        state: ToolState::Done,
        output: String::new(),
        diffs: vec![FileDiff { path: "tides.html".into(), patch: patch.into() }],
        steps: Vec::new(),
    };
    let user =
        |text: &str| Item::User { text: text.into(), context: Vec::new(), attachments: Vec::new(), checkpoint: None };
    let shown = |name: &str| Item::Shown {
        what: ShownKind::File,
        target: at(name),
        name: name.into(),
        caption: String::new(),
        detail: String::new(),
        size: None,
    };
    let mut rt = runtime();
    let mut t = Thread::new(1, "Tide table".into(), None);
    t.cwd = Some(dir.to_string_lossy().into_owned());
    for item in [
        user("Make a page for the tide table"),
        wrote("new", "+<h1>Tides</h1>"),
        Item::Assistant { text: "Done.".into() },
        user("Make the heading blue"),
        wrote("edit", "-<h1>Tides</h1>\n+<h1 class=blue>Tides</h1>"),
        Item::Assistant { text: "Done.".into() },
        shown("tides.html"),
        shown("times.txt"),
    ] {
        t.push(item);
    }
    rt.update(|s, _| {
        s.threads.push(t);
        s.active_thread = Some(1);
        s.route = Route::Chat;
    });
    rt.frame(0.016);
    // Both turns lead to the page; only the one that made it offers it to the board.
    let keys = |rt: &Runtime<Molly>, what: &str| {
        rt.elements().into_iter().filter_map(|e| e.key.clone()).filter(|k| k.starts_with(what)).collect::<Vec<_>>()
    };
    let open: Vec<String> = [2, 5].map(|i| format!("msg-{i}-file-0")).into();
    let boards: Vec<_> = keys(&rt, "msg-").into_iter().filter(|k| k.ends_with("-board")).collect();
    assert_eq!(boards, ["msg-2-file-0-board"]);
    assert!(keys(&rt, "open-page-run-").is_empty(), "the list has it, so the line of work doesn't");
    // With no browser set up a page goes to the computer's own.
    let asked = |rt: &mut Runtime<Molly>| rt.take_path_requests().into_iter().map(|r| r.path).collect::<Vec<_>>();
    for key in open.iter().map(String::as_str).chain(["shown-6"]) {
        click(&mut rt, key);
        assert_eq!(asked(&mut rt), [dir.join("tides.html")], "{key}");
    }
    // So does its name in what the agent says. With a line it is about the code.
    rt.update(|s, tx| s.open_reply_link(1, "tides.html", tx));
    assert_eq!(asked(&mut rt), [dir.join("tides.html")]);
    rt.update(|s, tx| s.open_reply_link(1, "tides.html:1", tx));
    assert!(asked(&mut rt).is_empty());
    assert_eq!(rt.state.rail_preview.as_ref().map(|p| p.name.as_str()), Some("tides.html"));
    // With no app for it either, its code is there and says why.
    rt.update(|s, _| s.rail_tab = RailTab::Changes);
    let page = at("tides.html");
    rt.update(move |s, _| s.read_page_instead(&page));
    assert_eq!((rt.state.rail_tab, rt.state.toast.is_some()), (RailTab::Files, true));
    // Any other file is read beside the chat.
    click(&mut rt, "shown-7");
    assert!(asked(&mut rt).is_empty());
    assert_eq!(rt.state.rail_tab, RailTab::Files);
    assert_eq!(rt.state.rail_preview.as_ref().map(|p| p.name.as_str()), Some("times.txt"));
    std::fs::remove_dir_all(&dir).unwrap();
}

#[test]
fn more_contrast_asked_for_by_the_computer_is_drawn_and_said() {
    use crate::state::Contrast;
    let edge =
        |rt: &Runtime<Molly>| crate::theme::with_appearance(&rt.state, || crate::theme::colors(false).card_edge.a);
    let mut s = hermetic();
    s.open_settings(SettingsSection::Appearance);
    let mut rt = Runtime::new(s, view, (1240.0, 780.0), Env::new(false, 1.0));
    rt.frame(0.0);
    let plain = edge(&rt);
    let said = |rt: &Runtime<Molly>| texts_in(rt, "appearance-contrast").iter().any(|t| t == "High (system)");
    assert!(!said(&rt));
    rt.set_system_increased_contrast(true);
    rt.frame(0.016);
    assert!(edge(&rt) > plain, "lines are stronger");
    assert_eq!(rt.state.contrast(), Contrast::High);
    assert_eq!(rt.state.settings.contrast, Contrast::Standard, "the choice made here is kept for later");
    assert!(said(&rt));
    rt.update(|s, _| s.settings.contrast = Contrast::Maximum);
    rt.frame(0.016);
    assert_eq!(rt.state.contrast(), Contrast::Maximum, "asking for more never gives less");
    assert!(!said(&rt));
}

/// Every label, hint and status Molly writes itself. A literal that only puts dots after what it was
/// given ("{}…") cuts words short, which is allowed.
#[test]
fn nothing_molly_says_trails_off() {
    fn read(dir: &std::path::Path, found: &mut Vec<String>) {
        for entry in std::fs::read_dir(dir).unwrap().flatten() {
            let path = entry.path();
            if path.is_dir() {
                read(&path, found);
                continue;
            }
            let name = path.file_name().unwrap().to_string_lossy().into_owned();
            if !name.ends_with(".rs") || name.ends_with("tests.rs") {
                continue;
            }
            let code = std::fs::read_to_string(&path).unwrap();
            let code = code.split("#[cfg(test)]\nmod tests {").next().unwrap();
            for (n, line) in code.lines().enumerate().filter(|(_, line)| !line.trim_start().starts_with("//")) {
                let trails = |said: &str| {
                    let said = said.replace("\\n", "");
                    let Some(words) = said.strip_suffix('…').or_else(|| said.strip_suffix("...")) else {
                        return false;
                    };
                    let own = words.split('{').enumerate().map(|(i, part)| {
                        if i == 0 { part } else { part.split_once('}').map_or("", |(_, after)| after) }
                    });
                    words.ends_with(|c: char| c.is_alphanumeric() || c == '}')
                        && own.flat_map(str::chars).any(char::is_alphabetic)
                };
                if line.split('"').skip(1).step_by(2).any(trails) {
                    found.push(format!("{name}:{}: {}", n + 1, line.trim()));
                }
            }
        }
    }
    let mut found = Vec::new();
    read(&std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("src"), &mut found);
    assert!(found.is_empty(), "say it without the dots:\n{}", found.join("\n"));
}

/// Two timers with one number are one timer: whichever is set last puts the other off.
#[test]
fn every_timer_has_its_own_number() {
    fn read(dir: &std::path::Path, found: &mut Vec<(String, String)>) {
        for entry in std::fs::read_dir(dir).unwrap().flatten() {
            let path = entry.path();
            if path.is_dir() {
                read(&path, found);
                continue;
            }
            if path.extension().is_none_or(|e| e != "rs") {
                continue;
            }
            let code = std::fs::read_to_string(&path).unwrap();
            for part in code.split("WakeKey::new(0x").skip(1) {
                let number = part.chars().take_while(|c| *c != ')').filter(|c| *c != '_').collect();
                found.push((number, path.file_name().unwrap().to_string_lossy().into_owned()));
            }
        }
    }
    let mut found = Vec::new();
    read(&std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("src"), &mut found);
    assert!(found.len() > 10, "timers are written as WakeKey::new(0x…)");
    found.sort();
    let shared: Vec<_> = found.windows(2).filter(|two| two[0].0 == two[1].0).collect();
    assert!(shared.is_empty(), "{shared:?}");
}

#[test]
fn storage_messages_sit_on_the_chat_box() {
    let window = |s| {
        let mut rt = Runtime::new(s, view, (1024.0, 640.0), Env::new(false, 1.0));
        rt.frame(0.0);
        rt.settle_all();
        rt
    };
    // A damaged list of chats is said on the box, and is over once closed.
    let mut s = hermetic();
    crate::scene_damaged_workspace(&mut s);
    let mut rt = window(s);
    let (line, field) = (rect_of(&rt, "workspace-save-error"), rect_of(&rt, "composer"));
    assert!(line[1] + line[3] <= field[1] && field[1] - line[1] - line[3] < 40.0, "{line:?} on {field:?}");
    rt.update(|s, _| s.route = crate::state::Route::PullRequests);
    rt.frame(0.0);
    assert!(rt.find("workspace-save-error").is_none(), "it waits at the box");
    rt.update(|s, _| s.route = crate::state::Route::Chat);
    rt.frame(0.0);
    rt.settle_all();
    click(&mut rt, "storage-close");
    rt.settle_all();
    assert!(rt.find("workspace-save-error").is_none());
    // A save that fails after that is still said, and can't be closed.
    rt.update(|s, _| s.store.as_mut().unwrap().failed = true);
    rt.frame(0.0);
    assert!(rt.find("workspace-save-error").is_some() && rt.find("storage-close").is_none());
    // Pages without a box say it at their top.
    for route in
        [crate::state::Route::PullRequests, crate::state::Route::Settings(crate::state::SettingsSection::General)]
    {
        rt.update(|s, _| s.route = route);
        rt.frame(0.0);
        rt.settle_all();
        assert!(rect_of(&rt, "workspace-save-error")[1] < 160.0, "{route:?}");
    }
}

/// Switching the theme from the command palette puts the keyboard back in the box, though the new
/// theme's picture behind New chat only comes a moment later.
#[test]
fn typing_goes_on_after_the_palette_switches_the_theme() {
    let dir = std::env::temp_dir().join(format!("molly-theme-focus-{}", std::process::id()));
    let backdrop = crate::backdrop::Settings {
        source: crate::backdrop::Source::Preset(crate::backdrop::Preset::Shore),
        ..Default::default()
    };
    let prepared = crate::backdrop::prepare(&backdrop, true, &dir).unwrap();
    let mut rt = polled_runtime();
    rt.update(|s, _| {
        s.settings.color_mode = ColorMode::Dark;
        s.settings.backdrop_prepared[1] = prepared;
        s.settings.backdrop = backdrop;
        s.start_new_chat();
    });
    let begun = std::time::Instant::now();
    while rt.find("backdrop").is_none() && begun.elapsed() < std::time::Duration::from_secs(30) {
        std::thread::sleep(std::time::Duration::from_millis(5));
        rt.update(|_, _| {});
        rt.frame(0.1);
    }
    std::fs::remove_dir_all(&dir).unwrap();
    assert!(rt.find("backdrop").is_some() && composer_focused(&mut rt));
    rt.update(|s, _| s.overlay = Some(Overlay::CommandPalette));
    rt.settle_all();
    rt.frame(0.1);
    assert!(!composer_focused(&mut rt));
    rt.update(|s, _| {
        s.set_color_mode(ColorMode::Light);
        s.overlay = None;
    });
    rt.settle_all();
    rt.frame(0.1);
    assert!(composer_focused(&mut rt));
}

#[test]
fn a_screen_with_too_little_room_for_the_window_is_told_apart() {
    // Free of the taskbar, in pixels.
    for (free, scale) in [((1366, 720), 1.0), ((1920, 1032), 1.5), ((1280, 1000), 1.25)] {
        assert!(!crate::fits_screen(free, scale), "{free:?} at {scale}");
    }
    for (free, scale) in [((1920, 1032), 1.0), ((1440, 875), 1.0), ((2560, 1392), 1.5)] {
        assert!(crate::fits_screen(free, scale), "{free:?} at {scale}");
    }
}

/// A menu's rows scroll in a short window, and what scrolls is cut at its edge.
#[test]
fn a_menu_leaves_room_for_the_ring_around_the_row_the_keyboard_is_on() {
    for (overlay, edge) in [
        (Overlay::ComposerMenu(ComposerMenuKind::Environment), "project-choices"),
        (Overlay::HelpMenu, "help-menu-card-scroll"),
        (Overlay::SidebarSortMenu, "sort-menu-card-scroll"),
    ] {
        let mut s = hermetic();
        agents_on(&mut s);
        s.projects.push(crate::state::Project { id: 1, name: "Alpha".into(), path: "/tmp/alpha".into() });
        s.overlay = Some(overlay);
        let mut rt = Runtime::new(s, crate::shell::view, (900.0, 700.0), Env::new(true, 1.0));
        rt.frame(0.0);
        rt.settle_all();
        let all = rt.elements();
        let around = all.iter().find(|e| e.key.as_deref() == Some(edge)).unwrap_or_else(|| panic!("{edge}"));
        let rows: Vec<_> =
            all.iter().filter(|e| e.role.starts_with("menuitem") && e.path.starts_with(&around.path)).collect();
        assert!(!rows.is_empty(), "{edge}");
        let ([x, y, w, h], ring) = (around.rect, 2.0);
        for r in rows {
            let [a, b, c, d] = r.rect;
            assert!(
                a - ring >= x && b - ring >= y && a + c + ring <= x + w && b + d + ring <= y + h,
                "{:?} {:?} {:?}",
                r.key,
                r.rect,
                around.rect
            );
        }
    }
}
