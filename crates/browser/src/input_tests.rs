use browser_shared::message::{Dialog, DialogKind, ToMolly};
use rune::Mods;

use super::*;
use crate::StandIn;

fn page() -> (Pages, StandIn, TabId) {
    let mut pages = Pages::default();
    let engine = pages.stand_in();
    let tab = pages.open("about:blank");
    engine.heard();
    (pages, engine, tab)
}

fn primary() -> Mods {
    Mods { cmd: true, ctrl: !cfg!(target_os = "macos"), logo: cfg!(target_os = "macos"), ..Mods::default() }
}

/// What the page hears of a key.
fn hears(key: Key, mods: Mods, plain: Option<char>) -> Option<(KeyName, Option<String>, bool)> {
    let (mut pages, engine, tab) = page();
    if pages.key(tab, &KeyEvent { key, mods }, plain, true, false) != Took::Yes {
        return None;
    }
    match &engine.heard()[..] {
        [ToEngine::Key { key, held, .. }] => Some((key.key, key.text.clone(), held.ctrl || held.alt)),
        other => panic!("{other:?}"),
    }
}

#[test]
fn keys_arrive_by_what_they_type_and_where_they_are() {
    let text = |s: &str| Key::Text(s.to_owned());
    let none = Mods::default();
    let shift = Mods { shift: true, ..none };
    assert_eq!(hears(text("a"), none, Some('a')), Some((KeyName::Char('a'), Some("a".into()), false)));
    assert_eq!(hears(text("("), shift, Some('9')), Some((KeyName::Char('9'), Some("(".into()), false)));
    assert_eq!(hears(text("Ä"), shift, None), Some((KeyName::Char('ä'), Some("Ä".into()), false)));
    assert_eq!(hears(text(" "), none, Some(' ')), Some((KeyName::Space, Some(" ".into()), false)));
    assert_eq!(hears(text("👋"), none, None).unwrap().1, Some("👋".into()));
    assert_eq!(hears(Key::Enter, none, None), Some((KeyName::Enter, None, false)));
    assert_eq!(hears(Key::Function(5), none, None), Some((KeyName::F(5), None, false)));
    assert_eq!(hears(Key::Escape, none, None), Some((KeyName::Escape, None, false)));
    assert_eq!(hears(Key::CapsLock, none, None), None);
}

#[test]
fn a_chord_types_nothing_unless_altgr_made_a_character() {
    let k = hears(Key::Command('k'), primary(), Some('k')).unwrap();
    assert_eq!((k.0, k.1), (KeyName::Char('k'), None));
    if cfg!(target_os = "macos") {
        return;
    }
    let altgr = Mods { ctrl: true, cmd: true, alt: true, ..Mods::default() };
    assert_eq!(hears(Key::Text("€".into()), altgr, Some('e')), Some((KeyName::Char('e'), Some("€".into()), false)));
    let alt = Mods { alt: true, ..Mods::default() };
    assert_eq!(hears(Key::Text("f".into()), alt, Some('f')), Some((KeyName::Char('f'), None, true)));
}

#[test]
fn chords_that_edit_zoom_and_reload_are_done_for_the_page() {
    let (mut pages, engine, tab) = page();
    pages.keeps = |ev| ev.key == Key::Command('l');
    let mut press =
        |key, shift| pages.key(tab, &KeyEvent { key, mods: Mods { shift, ..primary() } }, None, true, false);
    assert_eq!(press(Key::Command('l'), false), Took::No, "Molly's own");
    assert_eq!(press(Key::Command('v'), false), if !one_clipboard() { Took::Paste } else { Took::Yes });
    assert_eq!(press(Key::Command('v'), true), if !one_clipboard() { Took::Paste } else { Took::Yes });
    engine.heard();
    for (key, shift) in [('a', false), ('c', false), ('x', false), ('z', false), ('z', true)] {
        assert_eq!(press(Key::Command(key), shift), Took::Yes);
    }
    assert_eq!(engine.heard().len(), 5);
    assert_eq!(press(Key::Command('+'), false), Took::Yes);
    assert_eq!(press(Key::Command('0'), false), Took::Yes);
    assert!(matches!(engine.heard()[..], [ToEngine::Zoom { factor: 1.1, .. }, ToEngine::Zoom { factor: 1.0, .. }]));
    assert_eq!(press(Key::Function(5), false), Took::Yes);
    assert!(matches!(engine.heard()[..], [ToEngine::Reload { fresh: true, .. }]));
}

#[test]
fn a_press_gets_its_release_and_nothing_reaches_a_page_that_asks_something() {
    let (mut pages, engine, tab) = page();
    let (down, up) =
        (Pointer::Down { button: Button::Left, clicks: 1 }, Pointer::Up { button: Button::Left, clicks: 1 });
    let none = Mods::default();
    pages.pointer(tab, 5.0, 6.0, down, none);
    pages.pointer(tab, 7.0, 6.0, Pointer::Move, none);
    let said = engine.heard();
    assert!(matches!(said[0], ToEngine::Focus { focused: true, .. }), "the page has the keyboard before the press");
    assert!(
        matches!(said[2], ToEngine::Pointer { what: Pointer::Move, held: message::Held { left: true, .. }, .. }),
        "or no text could be selected"
    );
    let dialog = Dialog {
        kind: DialogKind::Confirm,
        origin: String::new(),
        text: "Sure?".into(),
        typed: String::new(),
        can_stop: false,
    };
    let number = pages.engine_number(tab).unwrap();
    pages.say(ToMolly::AsksDialog { tab: number, id: 9, dialog });
    assert!(matches!(engine.heard()[..], [ToEngine::Pointer { what: Pointer::Up { button: Button::Left, .. }, .. }]));
    for what in [down, up, Pointer::Move, Pointer::Wheel { dx: 0.0, dy: 9.0 }] {
        pages.pointer(tab, 5.0, 6.0, what, none);
    }
    assert_eq!(pages.key(tab, &KeyEvent { key: Key::Enter, mods: none }, None, true, false), Took::No);
    assert!(!pages.ime(tab, &Ime::Commit("yes".into())));
    assert!(engine.heard().is_empty());
    pages.pointer(tab, 0.0, 0.0, Pointer::Leave, none);
    pages.pointer(tab, 0.0, 0.0, Pointer::Leave, none);
    assert_eq!(engine.heard().len(), 1, "it left once");
}

#[test]
fn an_input_method_that_puts_nothing_together_says_nothing() {
    let (mut pages, engine, tab) = page();
    let preedit = |text: &str| Ime::Preedit(text.into(), None, vec![]);
    assert!(!pages.ime(tab, &preedit("")));
    assert!(engine.heard().is_empty());
    assert!(pages.ime(tab, &preedit("に")));
    assert!(pages.ime(tab, &preedit("")), "it gave up");
    pages.focus(Some(tab));
    pages.ime(tab, &preedit("にほ"));
    engine.heard();
    pages.focus(None);
    let number = pages.engine_number(tab).unwrap();
    assert_eq!(
        engine.heard(),
        [ToEngine::Compose { tab: number, text: String::new() }, ToEngine::Focus { tab: number, focused: false }]
    );
    pages.ime(tab, &Ime::Commit("日本".into()));
    assert_eq!(engine.heard_whole(), [(ToEngine::Insert { tab: number }, "日本".as_bytes().to_vec())]);
}
