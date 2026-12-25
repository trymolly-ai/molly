use serde_json::json;

use super::*;
use crate::board::agent::tests::{chats, edit, mine};
use crate::board::input::tests::{press_key, runtime, settle as rest, ui, with};
use crate::design::DESKTOP;

const PAGE: &str = "<!doctype html><html><head><title>Tides</title><style>:root{--ink:#102030;--gap:16px}</style></head><body><h1>High water</h1><p>At nine</p></body></html>";
const AT: [f32; 4] = [0.0, 0.0, 400.0, 300.0];

fn none() -> Kind {
    Kind::Design { page: None, title: String::new(), was: Vec::new() }
}

fn design(s: &mut Molly, html: &str) -> CardId {
    let page = s.designs.store.keep(&source::whole(html)).unwrap();
    mine(s, Kind::Design { page: Some(page), title: "Tides".into(), was: Vec::new() }, AT)
}

fn html(s: &Molly, id: CardId) -> String {
    let (_, page) = shown(s, Some(1), id).expect("a page");
    s.designs.store.html(page).expect("kept").to_string()
}

fn was(s: &Molly, id: CardId) -> Vec<PageId> {
    match &s.board(Some(1)).unwrap().get(id).unwrap().kind {
        Kind::Design { was, .. } => was.clone(),
        other => panic!("{other:?}"),
    }
}

fn now(s: &Molly, id: CardId) -> PageId {
    shown(s, Some(1), id).unwrap().1.clone()
}

#[test]
fn changes_by_hand_count_as_one_version_after_the_agents() {
    let mut s = chats();
    let id = design(&mut s, PAGE);
    s.boards.entry(Some(1)).or_default();
    let made = now(&s, id);
    tune(&mut s, Some(1), id, "--gap", "24px".into(), true);
    let first = now(&s, id);
    tune(&mut s, Some(1), id, "--gap", "32px".into(), true);
    assert!(html(&s, id).contains("--gap:32px") || html(&s, id).contains("--gap: 32px"), "{}", html(&s, id));
    assert_eq!(was(&s, id), std::slice::from_ref(&made), "only what the agent made is worth going back to");
    // Each is a step of its own to undo.
    s.step_board(Some(1), false).unwrap();
    assert_eq!(now(&s, id), first);
    s.step_board(Some(1), false).unwrap();
    assert_eq!((now(&s, id), was(&s, id)), (made, vec![]));
}

#[test]
fn a_value_that_is_only_being_dragged_is_not_kept() {
    let mut s = chats();
    let id = design(&mut s, PAGE);
    let page = now(&s, id);
    s.boards.entry(Some(1)).or_default();
    tune(&mut s, Some(1), id, "--gap", "20px".into(), false);
    assert_eq!(now(&s, id), page);
    assert_eq!(s.boards[&Some(1)].tuning, Some(("--gap".into(), "20px".into())));
    tune(&mut s, Some(1), id, "--gap", "16px".into(), true);
    assert_eq!(now(&s, id), page, "back where it was is no change");
    assert!(s.boards[&Some(1)].tuning.is_none() && s.boards[&Some(1)].history.steps().count() == 1);
}

#[test]
fn going_back_keeps_the_page_it_left() {
    let mut s = chats();
    let id = design(&mut s, PAGE);
    let first = now(&s, id);
    s.settings.design = true;
    edit(&mut s, json!([{ "do": "set", "id": id, "html": PAGE.replace("nine", "ten") }])).unwrap();
    let second = now(&s, id);
    assert_eq!(was(&s, id), std::slice::from_ref(&first));
    go_back(&mut s, Some(1), id, first.clone());
    assert_eq!((now(&s, id), was(&s, id)), (first, vec![second]));
}

#[test]
fn words_edited_in_place_become_the_page_and_ones_that_moved_on_do_not() {
    let mut s = chats();
    let id = design(&mut s, PAGE);
    s.boards.entry(Some(1)).or_default();
    let n = (0..12).find(|n| source::words(&html(&s, id), *n).is_some_and(|w| w == "At nine")).expect("the paragraph");
    let mut rt = runtime(s);
    let typed = |was: &str, text: &str| Event::Typed { at: (Some(1), id), n, was: was.into(), text: text.into() };
    rt.update(|s, tx| s.design_events(vec![typed("At nine", "At ten")], tx));
    assert!(html(&rt.state, id).contains("<p>At ten</p>"));
    let page = now(&rt.state, id);
    rt.update(|s, tx| s.design_events(vec![typed("Something a script wrote", "No")], tx));
    assert_eq!(now(&rt.state, id), page);
}

#[test]
fn asking_turns_the_skill_on_and_says_where_the_design_goes() {
    let mut s = chats();
    let id = mine(&mut s, none(), AT);
    wish(&mut s, Some(1), id);
    assert!(!s.settings.design && s.threads[0].items.is_empty(), "nothing was asked for");
    s.window_text.insert(wish_key(Some(1), id), rune::TextEdit::new("A tide table"));
    wish(&mut s, Some(1), id);
    assert!(s.settings.design);
    let said = s.threads[0].items.iter().rev().find_map(|i| match i {
        crate::thread::Item::User { text, .. } => Some(text.clone()),
        _ => None,
    });
    let said = said.or_else(|| s.threads[0].followups.first().map(|f| f.text.clone())).expect("sent");
    assert!(
        said.starts_with("/design A tide table")
            && said.contains(&format!("design {id}"))
            && said.contains("400 × 300"),
        "{said}"
    );
}

#[test]
fn the_words_of_a_wish_stay_until_there_is_a_page() {
    let mut s = chats();
    let id = mine(&mut s, none(), AT);
    let key = wish_key(Some(1), id);
    s.window_text.insert(key.clone(), rune::TextEdit::new("A tide table"));
    s.boards.entry(Some(1)).or_default().asked.insert(id);
    // The turn is over and nothing came: it can be asked for again.
    assert!(settle(&mut s, Some(1)) && s.window_text.contains_key(&key) && !on_its_way(&s, Some(1), id));
    s.boards.get_mut(&Some(1)).unwrap().asked.insert(id);
    s.settings.design = true;
    edit(&mut s, json!([{ "do": "set", "id": id, "html": PAGE }])).unwrap();
    assert!(settle(&mut s, Some(1)) && !s.window_text.contains_key(&key));
    assert!(!settle(&mut s, Some(1)));
}

#[test]
fn a_design_that_goes_away_lets_go_of_whoever_is_inside() {
    let mut s = chats();
    let id = design(&mut s, PAGE);
    let mut rt = runtime(s);
    rt.update(|s, tx| {
        s.threads[0].board.open = true;
        s.open_chat(1);
        enter(s, Some(1), id, Inside::Edit, tx)
    });
    assert_eq!(rt.state.boards[&Some(1)].inside, Some((id, Inside::Edit)));
    rt.update(|s, tx| enter(s, Some(1), id, Inside::Try, tx));
    assert_eq!(rt.state.boards[&Some(1)].inside, Some((id, Inside::Try)));
    rt.update(|s, _| {
        s.edit_board(Some(1), Author::You, "Delete", |b| b.remove(&BTreeSet::from([id])));
        settle(s, Some(1));
    });
    assert_eq!(rt.state.boards[&Some(1)].inside, None);
}

#[test]
fn an_empty_design_is_not_gone_into() {
    let mut rt = with(vec![(none(), AT)]);
    rt.update(|s, tx| enter(s, Some(1), 1, Inside::Edit, tx));
    assert_eq!(ui(&rt).inside, None);
}

#[test]
fn a_whole_page_is_told_from_words_about_one() {
    assert!(is_page(PAGE) && is_page("\n  <!DOCTYPE HTML>\n<html>") && is_page("<HTML lang=en>"));
    assert!(!is_page("<p>Hello</p>") && !is_page("Use <!doctype html> first") && !is_page(""));
    assert!(
        is_page_file(Path::new("a/Tides.HTML")) && is_page_file(Path::new("b.htm")) && !is_page_file(Path::new("html"))
    );
}

#[test]
fn a_file_becomes_a_design_named_after_its_title_or_itself() {
    let dir = std::env::temp_dir().join(format!("molly-design-file-{}", uuid::Uuid::now_v7()));
    std::fs::create_dir_all(&dir).unwrap();
    let (titled, bare, long) = (dir.join("a.html"), dir.join("Harbour list.html"), dir.join("long.html"));
    std::fs::write(&titled, PAGE).unwrap();
    std::fs::write(
        &bare,
        "<link rel=stylesheet href='own.css'><link rel=stylesheet href='../away.css'><h1>Harbours</h1>",
    )
    .unwrap();
    std::fs::write(dir.join("own.css"), "h1{color:teal}").unwrap();
    std::fs::write(&long, "x".repeat(store::MAX_PAGE + 1)).unwrap();
    let mut rt = with(vec![]);
    rt.update(|s, tx| {
        for p in [&titled, &bare] {
            add_page_file(s, Some(1), p, None, tx).unwrap();
        }
    });
    let titles: Vec<String> = rt.state.threads[0].board.cards.iter().map(|c| cards::title(&rt.state, c)).collect();
    assert_eq!(titles, ["Tides", "Harbour list"]);
    assert!(rt.state.threads[0].board.cards.iter().all(|c| [c.w, c.h] == DESKTOP));
    let bare = html(&rt.state, 2);
    assert!(bare.contains("h1{color:teal}") && bare.contains("../away.css"), "{bare}");
    assert!(
        own_file(&dir, "own.css?v=2", &|_: &Path| true).is_some()
            && own_file(&dir.join("sub"), "../own.css", &|_: &Path| true).is_none()
            && own_file(&dir, "https://x.dev/own.css", &|_: &Path| true).is_none()
    );
    rt.update(|s, tx| {
        assert!(add_page_file(s, Some(1), &long, None, tx).unwrap_err().contains("KB"));
        assert!(add_page_file(s, Some(1), &dir.join("gone.html"), None, tx).is_err());
    });
    std::fs::remove_dir_all(dir).unwrap();
}

#[test]
fn a_file_that_isnt_utf8_keeps_its_letters() {
    let file = std::env::temp_dir().join(format!("molly-design-letters-{}.html", uuid::Uuid::now_v7()));
    std::fs::write(&file, b"<html><head><title>Caf\xe9</title></head><body><h1>Caf\xe9</h1></body></html>").unwrap();
    let mut rt = with(vec![]);
    rt.update(|s, tx| add_page_file(s, Some(1), &file, None, tx).map(|_| ()).unwrap());
    std::fs::remove_file(&file).unwrap();
    let card = &rt.state.threads[0].board.cards[0];
    assert_eq!(cards::title(&rt.state, card), "Café");
    assert!(html(&rt.state, card.id).contains("<h1>Café</h1>"));
}

#[test]
fn a_design_sent_along_says_how_to_change_it_only_where_that_works() {
    let mut s = chats();
    let id = design(&mut s, PAGE);
    let here = about(&s, Some(1), id, None).unwrap();
    assert!(
        here.body.contains(&format!("Design {id} on this chat's board"))
            && here.body.contains("board_edit")
            && here.kind == ContextKind::Page,
        "{}",
        here.body
    );
    let all = std::collections::BTreeSet::from([id]);
    let [attached, away] = [true, false].map(|here| s.board_part(Some(1), &all, here));
    assert!(attached.contains("Never write to its file") && attached.contains(".html"), "{attached}");
    assert!(!away.contains("board_edit") && away.contains(".html"), "{away}");
    let n = (0..12).find(|n| source::words(&html(&s, id), *n).is_some_and(|w| w == "At nine"));
    let element = Picked {
        n,
        tag: "p".into(),
        text: "At nine".into(),
        rect: [0.0; 4],
        selector: "body > p".into(),
        ..Default::default()
    };
    let part = about(&s, Some(1), id, Some(&element)).unwrap();
    assert!(
        part.kind == ContextKind::Element && part.title == "p “At nine”" && part.body.contains("<p>At nine</p>"),
        "{part:?}"
    );
}

#[test]
fn a_page_added_from_the_chat_fills_a_board_nobody_has_opened() {
    let mut s = chats();
    s.threads[0].board = Default::default();
    s.open_chat(1);
    let file = std::env::temp_dir().join(format!("molly-tides-{}.html", std::process::id()));
    std::fs::write(&file, PAGE).unwrap();
    let mut rt = runtime(s);
    assert!(!rt.state.board_showing() && rt.state.boards.get(&Some(1)).is_none_or(|ui| ui.size.get() == [0.0; 2]));
    rt.update(|s, tx| s.add_design_file(1, file.to_str().unwrap(), tx).unwrap());
    rest(&mut rt);
    std::fs::remove_file(&file).unwrap();
    let ui = ui(&rt);
    let ([w, _], id) = (ui.size.get(), *ui.selected.first().unwrap());
    let wide = rt.state.threads[0].board.get(id).unwrap().w * ui.view().scale;
    assert!(rt.state.board_showing() && wide > w / 3.0, "{wide} of {w}");
}

#[test]
fn a_page_is_saved_as_a_picture_once_its_taken_and_has_somewhere_to_go() {
    let mut s = chats();
    let id = design(&mut s, PAGE);
    let (page, file) = (now(&s, id), std::env::temp_dir().join(format!("molly-tides-{}.png", std::process::id())));
    let mut rt = runtime(s);
    let taken = |screens: Result<Vec<live::Screen>, String>| Event::Whole { page: page.clone(), screens };
    let screen = |top: u32| {
        let mut png = std::io::Cursor::new(Vec::new());
        image::RgbImage::new(8, 6).write_to(&mut png, image::ImageFormat::Png).unwrap();
        live::Screen { top, png: png.into_inner() }
    };
    rt.update(|s, tx| save_picture(s, Some(1), id, tx));
    assert_eq!(rt.file_dialog().and_then(|(_, options)| options.file_name.clone()).as_deref(), Some("Tides.png"));
    rt.update(|s, tx| s.design_events(vec![taken(Ok(vec![screen(0), screen(4)]))], tx));
    assert!(rt.state.designs.saving.is_some(), "it waits to hear where it goes");
    rt.resolve_file_dialog(Some(file.clone())).unwrap();
    rest(&mut rt);
    assert!(rt.state.designs.saving.is_none());
    let until = std::time::Instant::now() + std::time::Duration::from_secs(5);
    while image::image_dimensions(&file).is_err() && std::time::Instant::now() < until {
        std::thread::sleep(std::time::Duration::from_millis(5));
    }
    assert_eq!(image::image_dimensions(&file).unwrap(), (8, 10));
    std::fs::remove_file(&file).unwrap();
    // It says why when there's none, and nothing is kept for someone who changes their mind.
    rt.update(|s, tx| save_picture(s, Some(1), id, tx));
    rt.update(|s, tx| s.design_events(vec![taken(Err("The browser engine isn't running.".into()))], tx));
    assert!(rt.state.designs.saving.is_none() && rt.state.toast.is_some());
    rt.resolve_file_dialog(None).unwrap();
    rt.update(|s, tx| save_picture(s, Some(1), id, tx));
    rt.resolve_file_dialog(None).unwrap();
    rest(&mut rt);
    assert!(rt.state.designs.saving.is_none());
}

#[test]
fn saving_or_opening_a_page_that_is_gone_says_so() {
    let mut s = chats();
    let id = design(&mut s, PAGE);
    std::fs::remove_file(s.designs.store.file(&now(&s, id)).unwrap()).unwrap();
    s.designs.store = store::Store::default();
    let mut rt = runtime(s);
    for act in [save, open_outside] {
        rt.state.toast = None;
        rt.update(|s, tx| act(s, Some(1), id, tx));
        assert!(rt.state.toast.as_ref().is_some_and(|t| t.message == NOT_HERE));
        assert!(rt.file_dialog().is_none() && rt.take_path_requests().is_empty());
    }
}

#[test]
fn a_page_is_joined_out_of_its_screenfuls() {
    let screen = |top: u32, ink: u8| {
        let mut png = std::io::Cursor::new(Vec::new());
        image::RgbImage::from_pixel(4, 10, image::Rgb([ink; 3])).write_to(&mut png, image::ImageFormat::Png).unwrap();
        live::Screen { top, png: png.into_inner() }
    };
    let page = image::load_from_memory(&joined(&[screen(0, 10), screen(10, 20), screen(13, 30)]).unwrap())
        .unwrap()
        .into_rgb8();
    assert_eq!(page.dimensions(), (4, 23));
    assert_eq!(
        [0, 9, 10, 12, 13, 22].map(|y| page.get_pixel(3, y).0[0]),
        [10, 10, 20, 20, 30, 30],
        "the last lies over the one before"
    );
    assert!(joined(&[]).is_err());
}

#[test]
fn a_design_is_renamed_over_it_in_one_step() {
    let mut s = chats();
    let id = design(&mut s, PAGE);
    let first = element(&s, id, "<h1");
    inside(&mut s, id, first);
    s.open_chat(1);
    s.show_board(true);
    let mut rt = runtime(s);
    let named = |rt: &rune::Runtime<Molly>| cards::title(&rt.state, rt.state.threads[0].board.get(id).unwrap());
    let was = named(&rt);
    let write = |rt: &mut rune::Runtime<Molly>, words: &str| {
        rt.update(|s, tx| rename(s, Some(1), id, tx));
        rest(rt);
        rt.key(rune::KeyEvent { key: rune::Key::Text(words.into()), mods: Default::default() });
        rt.key(rune::KeyEvent { key: rune::Key::Enter, mods: Default::default() });
        rest(rt);
    };
    write(&mut rt, "Shop  front");
    assert_eq!(
        (named(&rt).as_str(), ui(&rt).editing.is_none(), ui(&rt).inside.is_none()),
        ("Shop front", true, true),
        "typing takes the place of the old name"
    );
    rt.update(|s, _| {
        s.step_board(Some(1), false).unwrap();
    });
    assert_eq!(named(&rt), was);
    write(&mut rt, "  ");
    assert_eq!(named(&rt), was, "it's never left without one");
}

#[test]
fn what_went_wrong_is_remembered_until_the_page_runs_clean() {
    let mut s = chats();
    let id = design(&mut s, PAGE);
    let page = now(&s, id);
    let mut rt = runtime(s);
    let trouble = |lines: &[&str]| Event::Trouble {
        at: None,
        page: page.clone(),
        lines: lines.iter().map(|l| l.to_string()).collect(),
    };
    rt.update(|s, tx| s.design_events(vec![trouble(&["x is not defined"])], tx));
    assert_eq!(rt.state.designs.trouble[&page].lines(), ["x is not defined"]);
    rt.update(|s, tx| s.design_events(vec![trouble(&[])], tx));
    assert!(rt.state.designs.trouble.is_empty());
    // What fails once it's in use stays known when it loads again without trouble, each once.
    let wrong = |line: &str| Event::Wrong { page: page.clone(), line: line.into() };
    rt.update(|s, tx| s.design_events(vec![wrong("late"), wrong("late"), trouble(&["early"])], tx));
    assert_eq!(rt.state.designs.trouble[&page].lines(), ["early", "late"]);
    rt.update(|s, tx| s.design_events(vec![trouble(&[])], tx));
    assert_eq!(rt.state.designs.trouble[&page].lines(), ["late"]);
    rt.update(|s, tx| s.design_events((0..9).map(|n| wrong(&format!("late {n}"))).collect(), tx));
    assert_eq!(rt.state.designs.trouble[&page].lines().len(), LATER);
}

#[test]
fn a_design_that_cannot_run_or_has_errors_offers_a_way_on() {
    let mut s = chats();
    let id = design(&mut s, PAGE);
    let page = now(&s, id);
    s.open_chat(1);
    s.show_board(true);
    s.browser.pages.pretend(::browser::State::Unsupported);
    let mut rt = runtime(s);
    let says = |rt: &rune::Runtime<Molly>, words: &str| rt.elements().iter().any(|e| e.text.as_deref() == Some(words));
    assert!(
        says(&rt, "Your design is ready") && rt.find(&format!("board-outside-{id}")).is_some(),
        "with no browser of Molly's it can still be seen"
    );
    press_key(&mut rt, &format!("board-outside-{id}"));
    let file = rt.state.designs.store.file(&page).unwrap();
    assert_eq!(rt.take_path_requests().into_iter().map(|r| r.path).collect::<Vec<_>>(), [file]);
    let select = |s: &mut Molly| s.boards.get_mut(&Some(1)).unwrap().selected = BTreeSet::from([id]);
    rt.update(|s, _| select(s));
    rest(&mut rt);
    assert!(!says(&rt, "Errors") && rt.find("board-design-fix").is_none());
    rt.update(|s, tx| {
        s.design_events(vec![Event::Trouble { at: None, page, lines: vec!["total is not defined".into()] }], tx)
    });
    rest(&mut rt);
    assert!(says(&rt, "Errors"));
    press_key(&mut rt, "board-design-fix");
    let asked = rt.state.threads[0].items.iter().rev().find_map(|i| match i {
        crate::thread::Item::User { text, .. } => Some(text.clone()),
        _ => None,
    });
    assert!(asked.is_some_and(|asked| asked.contains("total is not defined")));
}

#[test]
fn a_design_is_left_when_a_tool_is_taken_or_something_else_selected() {
    let mut s = chats();
    let (a, b) = (design(&mut s, PAGE), design(&mut s, PAGE));
    for how in 0..3 {
        let ui = s.boards.entry(Some(1)).or_default();
        (ui.selected, ui.inside, ui.tool) = (BTreeSet::from([a]), Some((a, Inside::Try)), Tool::Select);
        assert!(!settle(&mut s, Some(1)));
        let ui = s.boards.get_mut(&Some(1)).unwrap();
        match how {
            0 => ui.tool = Tool::Text,
            1 => ui.selected = BTreeSet::from([b]),
            _ => ui.selected.clear(),
        }
        assert!(settle(&mut s, Some(1)) && s.boards[&Some(1)].inside.is_none());
    }
}

/// Someone inside a design with element `n` of its page picked.
fn inside(s: &mut Molly, id: CardId, picked: Picked) {
    let page = now(s, id);
    s.designs.live.stand((Some(1), id), page, picked);
    let ui = s.boards.entry(Some(1)).or_default();
    (ui.selected, ui.inside) = (BTreeSet::from([id]), Some((id, Inside::Edit)));
}

/// The element that starts with `tag`, as it would be picked.
fn element(s: &Molly, id: CardId, tag: &str) -> Picked {
    let html = html(s, id);
    let n = (0..20).find(|n| source::snippet(&html, *n, 200).is_some_and(|text| text.starts_with(tag)));
    let look = live::Look {
        words: true,
        corner: Some(0.0),
        color: "rgb(0, 0, 0)".into(),
        back: "rgba(0, 0, 0, 0)".into(),
        ..Default::default()
    };
    Picked { n, tag: tag[1..].into(), rect: [20.0, 20.0, 200.0, 40.0], look, ..Default::default() }
}

#[test]
fn someone_new_to_editing_is_told_what_to_do_until_they_pick_something() {
    let mut s = chats();
    let id = design(&mut s, PAGE);
    s.open_chat(1);
    s.show_board(true);
    let ui = s.boards.get_mut(&Some(1)).unwrap();
    (ui.selected, ui.inside) = (BTreeSet::from([id]), Some((id, Inside::Edit)));
    let mut rt = runtime(s);
    let told = |rt: &rune::Runtime<Molly>| {
        rt.elements().iter().any(|e| e.text.as_deref() == Some("Click a part to change it"))
    };
    assert!(told(&rt));
    let (page, heading) = (now(&rt.state, id), element(&rt.state, id, "<h1"));
    rt.update(|s, _| s.designs.live.stand((Some(1), id), page, heading));
    rest(&mut rt);
    rt.frame(1.0);
    assert!(!told(&rt));
}

#[test]
fn return_presses_a_key_beside_a_part_and_escape_goes_back_to_the_page() {
    let mut s = chats();
    let id = design(&mut s, PAGE);
    let mut heading = element(&s, id, "<h1");
    heading.look.font = 32.0;
    inside(&mut s, id, heading);
    s.open_chat(1);
    s.show_board(true);
    let mut rt = runtime(s);
    rt.update(|_, tx| tx.focus("board-words-larger", true));
    rest(&mut rt);
    let at = |rt: &mut rune::Runtime<Molly>| {
        let mut on = None;
        rt.update(|_, tx| on = tx.focused().map(str::to_owned));
        on
    };
    assert_eq!(at(&mut rt).as_deref(), Some("board-words-larger"));
    rt.key(rune::KeyEvent { key: rune::Key::Escape, mods: Default::default() });
    rest(&mut rt);
    assert_eq!(at(&mut rt), Some(live::focus_key((Some(1), id))));
    rt.update(|_, tx| tx.focus("board-words-larger", true));
    rest(&mut rt);
    rt.key(rune::KeyEvent { key: rune::Key::Enter, mods: Default::default() });
    rest(&mut rt);
    assert!(html(&rt.state, id).contains("font-size: 36px"), "{}", html(&rt.state, id));
}

#[test]
fn what_is_picked_is_said_in_words_people_use() {
    let part = |tag: &str, text: &str, words: bool| {
        spoken(&Picked {
            tag: tag.into(),
            text: text.into(),
            look: crate::design::live::Look { words, ..Default::default() },
            ..Default::default()
        })
    };
    assert_eq!(
        [part("h2", "Low water", true), part("p", "At nine", true), part("section", "", false), part("img", "", false)],
        ["Heading: Low water", "Text: At nine", "Part", "Picture"]
    );
}

#[test]
fn a_picked_element_goes_doubles_and_moves_each_in_one_step() {
    let mut s = chats();
    let id = design(&mut s, PAGE);
    let (first, heading, line) = (html(&s, id), element(&s, id, "<h1"), element(&s, id, "<p"));
    let (Some(h), Some(p)) = (heading.n, line.n) else { panic!("both are there") };
    let cases = [
        (Part::Remove, "<body><p>At nine</p></body>", None),
        (Part::Copy, "<h1>High water</h1><h1>High water</h1><p>", Some(h + 1)),
        (Part::After, "<body><p>At nine</p><h1>High water</h1></body>", Some(p)),
    ];
    for (part, made, next) in cases {
        inside(&mut s, id, Picked { after: line.n, ..heading.clone() });
        s.overlay = Some(Overlay::BoardPart);
        rearrange(&mut s, Some(1), part);
        assert!(html(&s, id).contains(made), "{part:?}: {}", html(&s, id));
        assert_eq!(
            s.designs.live.next_pick((Some(1), id)).and_then(|v| v["n"].as_u64()).map(|n| n as usize),
            next,
            "{part:?}"
        );
        assert!(
            picked(&s, Some(1)).is_none() && s.overlay.is_none(),
            "until the page is there again nothing is picked"
        );
        s.step_board(Some(1), false).unwrap();
        assert_eq!(html(&s, id), first);
        s.designs.live = Default::default();
    }
    inside(&mut s, id, heading);
    rearrange(&mut s, Some(1), Part::Before);
    assert_eq!(html(&s, id), first, "nothing stands before it");
}

#[test]
fn a_picked_element_is_styled_from_its_menu() {
    let mut s = chats();
    let id = design(&mut s, PAGE);
    let heading = element(&s, id, "<h1");
    inside(&mut s, id, heading);
    s.threads[0].board.open = true;
    s.open_chat(1);
    let mut rt = runtime(s);
    for (key, style) in [
        ("board-look-700", "font-weight: 700"),
        ("board-look-center", "text-align: center"),
        ("board-look-corner-more", "border-radius: 2px"),
        ("board-look-inside-more", "padding: 2px"),
    ] {
        rt.update(|s, _| s.overlay = Some(Overlay::BoardLook));
        rt.frame(1.0);
        rt.click(key);
        assert!(html(&rt.state, id).contains(style), "{key}: {}", html(&rt.state, id));
    }
    assert!(rt.find("board-look-between-more").is_none(), "it sets nothing out");
}

#[test]
fn lengths_go_in_steps_and_end_where_they_do_nothing_more() {
    assert_eq!(
        (step(10.0, true), step(10.0, false), step(0.0, false), step(200.0, true)),
        (Some(12.0), Some(8.0), None, None)
    );
    assert_eq!((rounder(Some(12.0), 40.0, true), rounder(Some(16.0), 40.0, true)), (Some(16.0), Some(ROUND)));
    assert_eq!((rounder(Some(ROUND), 40.0, true), rounder(Some(ROUND), 40.0, false)), (None, Some(16.0)));
    assert_eq!(rounder(None, 40.0, true), Some(2.0));
    assert_eq!(inset([12.0, 20.0, 12.0, 20.0], true).map(sides).as_deref(), Some("16px 24px"));
    assert_eq!(inset([0.0, 20.0, 0.0, 20.0], false), Some([0.0, 16.0, 0.0, 16.0]));
    assert_eq!((inset([0.0; 4], false), sides([1.0, 2.0, 3.0, 2.0]).as_str()), (None, "1px 2px 3px 2px"));
}

#[test]
fn a_page_to_start_from_stands_on_its_own_and_can_be_tuned() {
    for (name, page) in STARTERS {
        assert_eq!(source::whole(page), page, "{name} is a whole page");
        assert_eq!(source::title(page).as_deref(), Some(name));
        assert!(source::outside(page).is_empty() && source::beside(page).is_empty(), "{name} needs nothing else");
        let tokens = source::tokens(page);
        assert!(
            (4..=10).contains(&tokens.len()) && tokens.iter().all(|t| t.kind != source::TokenKind::Other),
            "{name}: {tokens:?}"
        );
        // Without the agent, what a page says is changed in place.
        assert!(
            (0..200).filter(|n| source::words(page, *n).is_some_and(|w| !w.trim().is_empty())).count() >= 8,
            "{name}"
        );
    }
}

#[test]
fn an_empty_design_starts_from_a_page_with_no_agent_and_at_any_size() {
    let mut s = chats();
    let id = mine(&mut s, none(), [0.0, 0.0, DESKTOP[0], DESKTOP[1]]);
    s.open_chat(1);
    s.threads[0].board.open = true;
    let mut rt = runtime(s);
    rt.update(|s, tx| begin(s, Some(1), id, tx));
    rt.frame(1.0);
    rt.click("board-phone");
    let c = rt.state.board(Some(1)).unwrap().get(id).unwrap().clone();
    assert_eq!([c.w, c.h], PHONE);
    rt.frame(1.0);
    assert!(rt.find(&field_key(id)).is_some(), "a phone leaves room to write");
    rt.click(&format!("board-start-{id}-3"));
    let kept = html(&rt.state, id);
    assert_eq!(
        (kept.as_str(), rt.state.settings.design, rt.state.threads[0].items.len()),
        (STARTERS[3].1, false, 0),
        "nothing is asked of an agent"
    );
    rt.frame(1.0);
    assert!(rt.find("board-phone").is_none() && rt.find(view::ADJUST_KEY).is_some(), "it has a page's own keys now");
    rt.update(|s, _| {
        s.step_board(Some(1), false);
    });
    assert!(shown(&rt.state, Some(1), id).is_none(), "one Undo and it's empty again");
    // One that has a page keeps it.
    rt.update(|s, tx| start_from(s, Some(1), id, 0, tx));
    rt.update(|s, tx| start_from(s, Some(1), id, 1, tx));
    assert_eq!(html(&rt.state, id), STARTERS[0].1);
}

#[test]
fn what_a_design_should_be_is_kept_for_as_long_as_there_is_none() {
    let mut s = chats();
    let (empty, made) = (mine(&mut s, none(), [0.0, 0.0, 390.0, 844.0]), design(&mut s, PAGE));
    for id in [empty, made, 99] {
        s.window_text.insert(wish_key(Some(1), id), rune::TextEdit::new("a tide clock"));
    }
    let kept = wish_key(Some(1), empty);
    assert_eq!(wishes(&s), BTreeMap::from([(kept.as_str(), "a tide clock")]));
    assert_eq!(
        (wish_of(&kept), wish_of(&wish_key(None, 7)), wish_of(&field_key(7))),
        (Some((Some(1), empty)), Some((None, 7)), None)
    );
}

#[test]
fn a_design_says_edit_and_try_it_and_has_only_done_and_adjust_from_inside() {
    let mut s = chats();
    let id = design(&mut s, PAGE);
    s.open_chat(1);
    s.show_board(true);
    s.boards.get_mut(&Some(1)).unwrap().selected = BTreeSet::from([id]);
    let mut rt = runtime(s);
    let keys = |rt: &rune::Runtime<Molly>| -> Vec<String> {
        rt.elements()
            .into_iter()
            .filter(|e| !e.exiting && e.path.contains("/board-keys/") && e.role == "button")
            .filter_map(|e| e.key)
            .collect()
    };
    let how = |rt: &rune::Runtime<Molly>| ui(rt).inside.map(|(_, how)| how);
    assert_eq!(keys(&rt), [view::EDIT_KEY, "board-design-try", view::MORE_KEY]);
    press_key(&mut rt, view::EDIT_KEY);
    rest(&mut rt);
    assert_eq!(
        (keys(&rt), how(&rt)),
        (vec![view::DONE_KEY.to_owned(), view::ADJUST_KEY.to_owned()], Some(Inside::Edit))
    );
    press_key(&mut rt, view::ADJUST_KEY);
    rest(&mut rt);
    assert!(rt.state.overlay == Some(Overlay::BoardAdjust) && rt.find("board-adjust-menu").is_some());
    rt.update(|s, _| s.overlay = None);
    press_key(&mut rt, view::DONE_KEY);
    rest(&mut rt);
    assert_eq!((keys(&rt).len(), how(&rt)), (3, None));
    press_key(&mut rt, "board-design-try");
    rest(&mut rt);
    assert_eq!((keys(&rt), how(&rt)), (vec![view::DONE_KEY.to_owned()], Some(Inside::Try)));
    press_key(&mut rt, view::DONE_KEY);
    press_key(&mut rt, view::MORE_KEY);
    rest(&mut rt);
    assert!(rt.find("board-menu-copy").is_none() && rt.find("board-menu-try").is_none(), "those have a place already");
    press_key(&mut rt, "board-menu-adjust");
    rest(&mut rt);
    assert!(rt.find("board-adjust-menu").is_some());
}

#[test]
fn a_design_right_clicked_has_a_menu_like_any_other_and_its_own_under_more() {
    let mut s = chats();
    let id = design(&mut s, PAGE);
    s.open_chat(1);
    s.show_board(true);
    let mut rt = runtime(s);
    let (x, y) = rt.find(&view::card_key(id)).unwrap();
    rt.secondary_down(x, y);
    rt.secondary_up(x, y);
    rest(&mut rt);
    let rows = |rt: &rune::Runtime<Molly>| -> Vec<String> {
        rt.elements().into_iter().filter(|e| !e.exiting && e.role == "menuitem").filter_map(|e| e.label).collect()
    };
    assert_eq!(rows(&rt), ["Use in chat", "Start a chat", "Edit", "More", "Copy", "Duplicate", "Delete"]);
    press_key(&mut rt, "board-menu-more");
    rest(&mut rt);
    assert!(rows(&rt).starts_with(&["Try it".to_owned(), "Adjust".to_owned(), "Rename".to_owned()]), "{:?}", rows(&rt));
    assert!(!rt.elements().iter().any(|e| !e.exiting && e.key.as_deref() == Some("board-keys")), "one menu at a time");
    press_key(&mut rt, "board-menu-adjust");
    rest(&mut rt);
    rt.frame(1.0);
    assert!(
        rt.find("board-adjust-menu").is_some() && rt.find(view::MORE_KEY).is_some(),
        "it opens under the design's keys"
    );
}
