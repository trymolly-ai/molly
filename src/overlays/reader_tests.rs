//! What a screen reader is told about Molly's menus: the name of each, which choice is in use, and
//! whether the control that opens it has it open.
use rune::{Env, Runtime};
use serde_json::Value;

use crate::overlays::Overlay;
use crate::pages::settings::Choice;
use crate::state::{ChatSort, ComposerMenuKind, Molly, SettingsSection};

type Window = Runtime<Molly>;

fn window(size: (f32, f32), change: impl FnOnce(&mut Molly)) -> Window {
    let mut s = crate::tests::hermetic();
    crate::chat_org::sidebar_scene(&mut s);
    crate::tests::agents_on(&mut s);
    s.active_thread = Some(1);
    change(&mut s);
    let mut rt = Runtime::new(s, crate::shell::view, size, Env::new(true, 1.0));
    rt.set_system_reduced_motion(true);
    rt.settle_all();
    rt.frame(0.016);
    rt
}

fn all(node: &Value, wanted: &mut impl FnMut(&Value) -> bool) -> Vec<Value> {
    let mut found: Vec<Value> = if wanted(node) { vec![node.clone()] } else { Vec::new() };
    for child in node["children"].as_array().into_iter().flatten() {
        found.extend(all(child, wanted));
    }
    found
}

/// Everything a reader finds with the role `role`.
fn with_role(rt: &Window, role: &str) -> Vec<Value> {
    all(&rt.accessibility_json(), &mut |node| node["role"].as_str().is_some_and(|r| r.starts_with(role)))
}

fn keyed(rt: &Window, key: &str) -> Value {
    all(&rt.accessibility_json(), &mut |node| node["key"] == key).pop().unwrap_or_else(|| panic!("no {key}"))
}

fn is(node: &Value, state: &str) -> bool {
    node["states"].as_array().is_some_and(|states| states.iter().any(|s| s == state))
}

fn name(node: &Value) -> &str {
    node["name"].as_str().or(node["label"].as_str()).unwrap_or_default()
}

#[test]
fn every_menu_says_what_it_is_for() {
    use Overlay::*;
    for (menu, page) in [
        (ThreadMenu, None),
        (SidebarSortMenu, None),
        (AddProjectMenu("sidebar-add-project"), None),
        (HelpMenu, None),
        (HeaderSnoozeMenu(1), None),
        (ComposerMenu(ComposerMenuKind::Permission), None),
        (WhenAgentsAskMenu, Some(SettingsSection::Chats)),
        (SettingMenu(Choice::InterfaceSize), Some(SettingsSection::Appearance)),
        (SettingMenu(Choice::Contrast), Some(SettingsSection::Appearance)),
    ] {
        let rt = window((1240.0, 780.0), |s| {
            if let Some(page) = page {
                s.open_settings(page);
            }
            s.overlay = Some(menu);
        });
        let menus = with_role(&rt, "menu");
        let menus: Vec<_> = menus.iter().filter(|node| node["role"] == "menu").collect();
        assert_eq!(menus.len(), 1, "{menu:?}");
        assert!(!name(menus[0]).is_empty(), "{menu:?} has no name");
    }
}

#[test]
fn a_menu_says_which_choice_is_ticked() {
    let rt = window((1240.0, 780.0), |s| {
        s.chat_sort = ChatSort::NewestFirst;
        s.chat_pinned_only = true;
        s.overlay = Some(Overlay::SidebarSortMenu);
    });
    for (key, role, ticked) in [
        ("sort-recent", "menu-item-radio", false),
        ("sort-newest", "menu-item-radio", true),
        ("filter-pinned", "menu-item-check-box", true),
    ] {
        let row = keyed(&rt, key);
        assert_eq!((row["role"].as_str(), is(&row, "checked")), (Some(role), ticked), "{key}");
    }

    let rt = window((1240.0, 780.0), |s| {
        s.overlay = Some(Overlay::ComposerMenu(ComposerMenuKind::Permission));
    });
    let answers = with_role(&rt, "menu-item-radio");
    assert!(answers.len() >= 3, "{answers:?}");
    assert_eq!(answers.iter().filter(|row| is(row, "checked")).count(), 1, "one of them is in use");
}

#[test]
fn a_setting_says_whether_its_menu_is_open() {
    for (menu, key, page) in [
        (Overlay::SettingMenu(Choice::Contrast), "appearance-contrast", SettingsSection::Appearance),
        (Overlay::WhenAgentsAskMenu, "when-agents-ask", SettingsSection::Chats),
    ] {
        let mut rt = window((1240.0, 780.0), |s| s.open_settings(page));
        assert!(is(&keyed(&rt, key), "collapsed"), "{key}");
        rt.update(|s, _| s.overlay = Some(menu));
        rt.frame(0.016);
        let row = rt.elements().into_iter().find(|e| e.key.as_deref() == Some(key));
        assert!(row.is_some() && is(&keyed(&rt, key), "expanded"), "{key}");
    }
}

/// A row that answers presses as a whole keeps to the button inside it, so nothing without a name is
/// read out before it.
#[test]
fn no_button_in_settings_goes_without_a_name() {
    for page in SettingsSection::ALL {
        let rt = window((1240.0, 2400.0), |s| {
            s.threads[1].archived = true;
            s.open_settings(*page);
        });
        for button in with_role(&rt, "button") {
            assert!(!name(&button).is_empty(), "{} has {button}", page.label());
        }
    }
}
