use rune::{Env, Runtime};

use super::*;
use crate::browser::COMPOSER_KEY;
use crate::state::Overlay;
use crate::tests::{hermetic, press};

fn cmd() -> Mods {
    Mods { cmd: true, ctrl: !MAC, logo: MAC, ..Mods::default() }
}
fn shift() -> Mods {
    Mods { shift: true, ..cmd() }
}
fn alt() -> Mods {
    Mods { alt: true, ..cmd() }
}
fn key(c: char, mods: Mods) -> KeyEvent {
    KeyEvent { key: Key::Command(c), mods }
}

fn with(changes: &[(&str, &str)]) -> Keymap {
    let mut keys = Keymap::default();
    for (id, now) in changes {
        keys.set(id, now);
    }
    keys
}

fn ids() -> Vec<&'static str> {
    let mut ids: Vec<_> =
        SHORTCUTS.iter().flat_map(|sh| sh.keys.iter().copied().filter(move |own| changeable(sh, own))).collect();
    ids.sort_unstable();
    ids.dedup();
    ids
}

fn window(set: fn(&mut Molly)) -> Runtime<Molly> {
    let size = (1240.0, 1400.0);
    let mut spec = rune::AppSpec::new("Molly", size, hermetic, crate::shell::view);
    spec.on_key = Some(crate::shell::on_key);
    let mut rt =
        crate::molly_app(spec).on_key_capture(crate::shell::on_key_capture).headless_runtime(size, Env::new(true, 1.0));
    rt.update(|s, _| set(s));
    rt.frame(0.0);
    rt
}

fn settings() -> Runtime<Molly> {
    window(|s| s.open_settings(SettingsSection::Shortcuts))
}

/// A screen reader goes through the page by its headings: its name, then the title of every group.
#[test]
fn every_group_is_a_heading() {
    fn headings(n: &serde_json::Value, found: &mut Vec<String>) {
        if n["role"] == "heading" {
            found.push(n["name"].as_str().unwrap_or_default().to_owned());
        }
        for c in n["children"].as_array().into_iter().flatten() {
            headings(c, found);
        }
    }
    let mut found = Vec::new();
    headings(&settings().accessibility_json(), &mut found);
    assert_eq!(found[..3], ["Shortcuts", "App", "Chat"], "{found:?}");
}

/// At a large interface size in a small window, the line over the shortcuts goes on under itself
/// instead of beneath the button beside it.
#[test]
fn the_line_over_the_shortcuts_leaves_the_button_room() {
    let mut s = hermetic();
    s.open_settings(SettingsSection::Shortcuts);
    s.settings.keys.set("⌘N", "⌘P");
    s.settings.interface_scale = Some(200);
    let mut rt = Runtime::new(s, crate::shell::view, (560.0, 480.0), Env::new(true, 1.0));
    rt.settle_all();
    rt.frame(0.0);
    let all = rt.elements();
    let line = all.iter().find(|e| e.text.as_deref().is_some_and(|text| text.starts_with("Press a shortcut"))).unwrap();
    let button = all.iter().find(|e| e.key.as_deref() == Some("shortcuts-reset")).unwrap().rect;
    assert!(
        line.rect[0] + line.text_size.unwrap()[0] <= button[0] && button[2] > 60.0,
        "{:?} {:?} beside {button:?}",
        line.rect,
        line.text_size
    );
}

fn row_of(name: &str) -> usize {
    SHORTCUTS.iter().position(|sh| sh.name == name).unwrap()
}

fn change(rt: &mut Runtime<Molly>, name: &str, id: &str) {
    crate::tests::click(rt, &button_key(row_of(name), id));
}

fn says(rt: &Runtime<Molly>, words: &str) -> bool {
    rt.elements().iter().any(|e| e.text.as_deref().is_some_and(|text| text.contains(words)))
}

#[test]
fn every_changed_shortcut_comes_out_as_the_one_it_was() {
    assert!(ids().len() > 15, "{:?}", ids());
    assert!(!ids().contains(&"⌘Z") && !ids().contains(&"⌘1–9") && !ids().contains(&"Esc"));
    for id in ids() {
        let keys = with(&[(id, "⇧⌘P")]);
        assert_eq!(keys.meant(&key('p', shift()), Some('p')), event(id), "{id}");
        let was = event(id).unwrap();
        assert_eq!(keys.meant(&was, None), None, "{id} does nothing once it's moved");
        assert_eq!(keys.label(id), keys::label("⇧⌘P"));
        assert_eq!(Keymap::default().meant(&was, None), Some(was.clone()));
        assert_eq!(keys.meant(&key('u', cmd()), None), Some(key('u', cmd())), "any other key is left alone");
    }
}

#[test]
fn keys_another_shortcut_has_change_places_and_a_reset_changes_them_back() {
    let mut keys = with(&[("⌘N", "⌘K")]);
    assert_eq!((keys.now("⌘N"), keys.now("⌘K")), (Some("⌘K"), Some("⌘N")));
    keys.set("⌘N", "⌘P");
    assert_eq!((keys.now("⌘N"), keys.now("⌘K")), (Some("⌘P"), Some("⌘N")));
    keys.reset("⌘N");
    assert_eq!((keys.now("⌘N"), keys.now("⌘K")), (Some("⌘N"), Some("⌘P")), "each always has keys");
    keys.reset("⌘K");
    assert!(keys.is_empty());
    // However they're changed about, no two have the same keys and none is without.
    let (all, mut keys) = (ids(), Keymap::default());
    for n in 0..400 {
        let (a, b) = (all[n * 7 % all.len()], all[n * 11 % all.len()]);
        let to = keys.now(b).unwrap().to_owned();
        if n % 5 == 0 {
            keys.reset(a)
        } else {
            keys.set(a, &to)
        }
        let mut now: Vec<_> = all.iter().map(|id| keys.now(id).unwrap_or_else(|| panic!("{id} has keys"))).collect();
        now.sort_unstable();
        now.dedup();
        assert_eq!(now.len(), all.len());
    }
}

#[test]
fn saved_shortcuts_that_make_no_sense_are_left_out() {
    let keys: Keymap = serde_json::from_str(r#"{"⌘N":"⌘C","⌘K":"nonsense","⌘Y":"⌘P","⌘L":"","⌘.":"⇧⌘P"}"#).unwrap();
    assert_eq!(["⌘N", "⌘K", "⌘L", "⌘."].map(|id| keys.now(id)), [Some("⌘N"), Some("⌘K"), Some("⌘L"), Some("⇧⌘P")]);
    // A newer Molly's shortcut, on keys already given away: the person's choice stands.
    let keys: Keymap = serde_json::from_str(r#"{"⌘N":"⌘K"}"#).unwrap();
    assert_eq!((keys.now("⌘K"), keys.label("⌘K"), keys.aside("⌘K")), (None, String::new(), String::new()));
    assert_eq!(keys.meant(&key('k', cmd()), None), event("⌘N"));
    assert!(keys.caps("⌘K").is_empty());
}

#[test]
fn a_layout_that_needs_shift_for_a_symbol_finds_it_either_way() {
    // On a German keyboard / is ⇧7.
    let german = key('/', shift());
    assert_eq!(Keymap::default().meant(&german, Some('7')), Some(german.clone()));
    assert_eq!(with(&[("⌘/", "⌘P")]).meant(&german, Some('7')), None);
    // ⇧⌘; types : on a US one.
    let keys = with(&[("⌘N", "⇧⌘;")]);
    assert_eq!(keys.meant(&key(':', shift()), Some(';')), event("⌘N"));
    assert_eq!(keys.meant(&key(':', shift()), None), event("⌘N"));
}

#[test]
fn new_keys_work_at_once_and_everything_shows_them() {
    let mut rt = settings();
    change(&mut rt, "New chat", "⌘N");
    assert!(says(&rt, "Press new keys"));
    press(&mut rt, Key::Command('p'), cmd());
    assert_eq!(rt.state.settings.keys.now("⌘N"), Some("⌘P"));
    assert_eq!(rt.state.changing_keys, None);
    assert!(says(&rt, &keys::label("⌘P")));
    rt.update(|_, tx| assert_eq!(tx.focused(), Some(button_key(row_of("New chat"), "⌘N").as_str())));
    press(&mut rt, Key::Command('n'), cmd());
    assert!(matches!(rt.state.route, Route::Settings(_)), "the old keys do nothing");
    press(&mut rt, Key::Command('p'), cmd());
    assert_eq!(rt.state.route, Route::Chat);
    press(&mut rt, Key::Command('k'), cmd());
    assert!(says(&rt, &keys::label("⌘P")), "⌘K shows the new keys");
    // They're saved with the other settings.
    let saved = serde_json::to_string(&rt.state.settings).unwrap();
    let back: crate::state::SettingsState = serde_json::from_str(&saved).unwrap();
    assert_eq!(back.keys, rt.state.settings.keys);
}

#[test]
fn keys_that_are_taken_say_by_what_and_can_be_swapped() {
    let mut rt = settings();
    change(&mut rt, "New chat", "⌘N");
    press(&mut rt, Key::Command('k'), cmd());
    assert_eq!(rt.state.overlay, None, "⌘K opened nothing");
    assert!(says(&rt, "is taken by Search chats"));
    assert!(rt.state.settings.keys.is_empty());
    rt.frame(0.016);
    rt.update(|_, tx| assert_eq!(tx.focused(), Some(SWAP_KEY)));
    press(&mut rt, Key::Enter, Mods::default());
    let keys = &rt.state.settings.keys;
    assert_eq!((keys.now("⌘N"), keys.now("⌘K")), (Some("⌘K"), Some("⌘N")));
    press(&mut rt, Key::Command('n'), cmd());
    assert_eq!(rt.state.overlay, Some(Overlay::CommandPalette));
    press(&mut rt, Key::Escape, Mods::default());
    let changed = rt.state.settings.keys.clone();
    rt.update(|_, tx| tx.scroll_into_view("shortcuts-reset"));
    rt.poll = Some(crate::poll);
    rt.frame(0.5);
    // Undo stands where "Reset all" was, and the rest of a double click doesn't press it.
    let (x, y) = rt.find("shortcuts-reset").map(|(x, y)| (x + 20.0, y)).unwrap();
    for _ in 0..2 {
        rt.pointer_down(x, y);
        rt.pointer_up(x, y);
        for _ in 0..8 {
            rt.frame(0.02);
        }
        assert!(
            rt.state.settings.keys.is_empty() && rt.find("shortcuts-undo").is_some_and(|(at, _)| (at - x).abs() < 24.0)
        );
    }
    rt.frame(0.5);
    crate::tests::click(&mut rt, "shortcuts-undo");
    assert_eq!(rt.state.settings.keys, changed, "one press doesn't lose keys someone chose");
    rt.frame(0.5);
    crate::tests::click(&mut rt, "shortcuts-reset");
    change(&mut rt, "New chat", "⌘N");
    press(&mut rt, Key::Command('p'), cmd());
    rt.frame(0.5);
    assert!(
        rt.find("shortcuts-undo").is_none() && rt.find("shortcuts-reset").is_some(),
        "keys chosen since aren't put aside"
    );
}

#[test]
fn keys_no_shortcut_can_have_say_why() {
    let mut rt = settings();
    change(&mut rt, "Settings", "⌘,");
    let plain = Mods::default();
    for (k, mods, why) in [
        (Key::Text("p".into()), plain, "Hold"),
        (Key::Command('c'), cmd(), "editing text"),
        (Key::Command('z'), shift(), "undo"),
        (Key::Command('3'), cmd(), "Numbers"),
        (Key::Command('='), cmd(), "zooms"),
        (Key::Left, cmd(), "moves around"),
    ] {
        press(&mut rt, k.clone(), mods);
        assert!(says(&rt, why), "{k:?}: {why}");
        assert!(rt.state.settings.keys.is_empty() && rt.state.changing_keys.is_some());
    }
    // AZERTY's 1 types &.
    rt.key_with(key('&', cmd()), PhysicalKeyCode::Digit1, Some('&'));
    rt.frame(0.0);
    assert!(says(&rt, "Numbers"));
    press(&mut rt, Key::Escape, plain);
    assert_eq!(rt.state.changing_keys, None);
    assert!(matches!(rt.state.route, Route::Settings(_)));
    // Pressing elsewhere is a change of mind too, and so is going on with Tab.
    change(&mut rt, "Settings", "⌘,");
    crate::tests::click(&mut rt, "settings-shortcuts-search");
    assert_eq!(rt.state.changing_keys, None);
    change(&mut rt, "Settings", "⌘,");
    press(&mut rt, Key::Tab, plain);
    assert_eq!(rt.state.changing_keys, None);
}

/// A changed shortcut works from the message box whatever the new keys do in a text field.
#[test]
fn every_key_that_can_be_given_works_from_the_message_box() {
    let mut tried = 0;
    let mut rt = window(|_| {});
    for (glyphs, mods) in [("⌘", cmd()), ("⇧⌘", shift()), ("⌥⌘", alt())] {
        for c in ('a'..='z').chain("[]\\/.,;'".chars()) {
            let chord = format!("{glyphs}{}", c.to_ascii_uppercase());
            if refusal(&chord).is_some() {
                continue;
            }
            rt.update(|s, tx| {
                s.route = Route::Chat;
                s.settings.rich_text_composer = true;
                s.settings.keys.reset_all();
                s.settings.keys.set("⌘/", &chord);
                tx.focus(COMPOSER_KEY, false);
            });
            rt.frame(0.0);
            press(&mut rt, Key::Command(c), mods);
            assert_eq!(rt.state.route, Route::Settings(SettingsSection::Shortcuts), "{chord}");
            tried += 1;
        }
    }
    assert!(tried > 80);
    rt.update(|s, tx| {
        s.route = Route::Chat;
        s.settings.keys.reset_all();
        s.settings.keys.set("⌘/", "⌥⌘↑");
        tx.focus(COMPOSER_KEY, false);
    });
    rt.frame(0.0);
    press(&mut rt, Key::Up, alt());
    assert_eq!(rt.state.route, Route::Settings(SettingsSection::Shortcuts));
}

/// Bold stays bold in a note, and the page in the browser keeps its own keys, with a shortcut there too.
#[test]
fn a_place_keeps_the_keys_it_uses_and_the_row_says_so() {
    assert_eq!(elsewhere("⌘B"), ["Notes"]);
    assert!(elsewhere("⌘P").is_empty());
    let mut rt = settings();
    change(&mut rt, "Toggle sidebar", "⇧⌘B");
    press(&mut rt, Key::Command('b'), cmd());
    assert_eq!(rt.state.settings.keys.now("⇧⌘B"), Some("⌘B"));
    assert!(says(&rt, &format!("In Notes, {} keeps", keys::label("⌘B"))));
    let open = rt.state.sidebar_visible();
    press(&mut rt, Key::Command('b'), cmd());
    assert_ne!(rt.state.sidebar_visible(), open);
    for _ in 0..60 {
        rt.frame(0.016);
    }
    crate::tests::click(&mut rt, &format!("shortcut-reset-{}", row_of("Toggle sidebar")));
    assert!(rt.state.settings.keys.is_empty());
}

#[test]
fn a_page_opened_by_a_key_says_its_name() {
    let mut rt = window(|_| {});
    let told = |rt: &mut Runtime<Molly>, at: KeyEvent| {
        rt.key(at);
        rt.frame(0.0);
        rt.state.said = None;
        rt.state.tell_place();
        rt.state.said.take()
    };
    let board = KeyEvent { key: Key::Command('b'), mods: alt() };
    rt.state.tell_place();
    assert_eq!(rt.state.said, None, "Molly opens without a word about where it is");
    assert_eq!(told(&mut rt, board.clone()).as_deref(), Some("Board"));
    assert_eq!(told(&mut rt, board).as_deref(), Some("Chat"));
    assert_eq!(told(&mut rt, key(',', cmd())).as_deref(), Some("Settings, General"));
    rt.state.open_settings(SettingsSection::Appearance);
    rt.state.tell_place();
    assert_eq!(rt.state.said.take().as_deref(), Some("Appearance"));
    assert_eq!(told(&mut rt, key(',', cmd())), None, "the message box says its own name");
}

#[test]
fn f6_goes_between_the_sidebar_the_page_and_the_tools() {
    let mut rt = window(|s| {
        if !s.rail.is_open() {
            s.rail.toggle()
        }
    });
    let next = |rt: &mut Runtime<Molly>, back: bool| {
        press(rt, Key::Function(6), Mods { shift: back, ..Mods::default() });
        let at = rt.presented_focus_key().expect("F6 lands somewhere");
        ["back-left-page", "main-sheet", "rail-sheet"]
            .into_iter()
            .find(|area| {
                let (x, y) = rt.find(at).unwrap();
                let [left, top, w, h] = crate::tests::rect_of(rt, area);
                (left..left + w).contains(&x) && (top..top + h).contains(&y)
            })
            .unwrap_or_else(|| panic!("{at} is outside all three"))
    };
    rt.update(|_, tx| tx.focus(COMPOSER_KEY, false));
    rt.frame(0.0);
    assert_eq!(
        [next(&mut rt, false), next(&mut rt, false), next(&mut rt, false)],
        ["back-left-page", "rail-sheet", "main-sheet"]
    );
    assert_eq!(rt.presented_focus_key(), Some("input"), "back in the message box, not at the top of the page");
    assert_eq!(next(&mut rt, true), "rail-sheet");
    assert_eq!(SHORTCUTS[row_of("Next part of the window")].keys, ["F6", "⇧F6"], "and Settings says so");
}
