use browser_shared::message::{At, Cursor, Dialog, DialogKind, Permission, Pointer, ToMolly};

use super::*;
use crate::engine::End;
use crate::{Event, News, StandIn};

fn started() -> (Pages, StandIn) {
    let mut pages = Pages::default();
    let engine = pages.stand_in();
    engine.heard();
    (pages, engine)
}

fn later(seconds: f32) -> Instant {
    Instant::now() + Duration::from_secs_f32(seconds)
}

fn at(tab: u64, url: &str, loading: bool) -> ToMolly {
    ToMolly::At { tab, at: At { url: url.into(), loading, ..At::default() } }
}

#[test]
fn a_tab_opens_goes_somewhere_and_closes() {
    let (mut pages, engine) = started();
    let tab = pages.open("https://example.com/");
    let number = pages.engine_number(tab).unwrap();
    assert!(
        matches!(&engine.heard()[..], [ToEngine::Open { tab, source: Source::Web(url), zoom: 1.0, shown: false, .. }] if *tab == number && url == "https://example.com/")
    );
    pages.say(ToMolly::At {
        tab: number,
        at: At {
            url: "https://example.com/tea".into(),
            title: "Tea".into(),
            loading: false,
            back: true,
            forward: false,
        },
    });
    let it = pages.tab(tab).unwrap();
    assert_eq!((it.label(), it.loading, it.back, it.forward), ("Tea".into(), false, true, false));
    // A message about a tab nobody has changes nothing.
    assert!(pages.say(at(999, "https://other.example/", false)).is_empty());
    pages.go(tab, "https://example.com/coffee");
    pages.go(tab, "file:///etc/passwd");
    assert!(pages.tab(tab).unwrap().refused && pages.tab(tab).unwrap().url == "https://example.com/coffee");
    assert_eq!(engine.heard(), [ToEngine::Go { tab: number, url: "https://example.com/coffee".into() }]);
    pages.close(tab);
    assert_eq!(engine.heard(), [ToEngine::Close { tab: number }]);
}

#[test]
fn a_page_that_didnt_load_says_so_until_something_is_done_about_it() {
    let (mut pages, _engine) = started();
    let tab = pages.open("https://example.com/");
    let number = pages.engine_number(tab).unwrap();
    let (here, there) = ("https://example.com/", "https://gone.example/");
    let seen = |pages: &Pages| pages.tab(tab).map(|it| (it.url.clone(), it.broke.is_some())).unwrap();
    pages.say(at(number, here, false));
    pages.go(tab, there);
    pages.say(at(number, here, true));
    assert_eq!(seen(&pages), (there.into(), false), "the address asked for stands while it loads");
    pages.say(ToMolly::LoadFailed { tab: number, url: there.into(), why: "ERR_NAME_NOT_RESOLVED".into() });
    pages.say(at(number, here, false));
    // Chromium tries again by itself.
    pages.say(at(number, here, true));
    pages.say(at(number, here, false));
    assert_eq!(seen(&pages), (there.into(), true));
    pages.reload(tab, false);
    pages.say(at(number, here, true));
    pages.say(at(number, there, true));
    assert_eq!(seen(&pages), (there.into(), false));
    pages.say(ToMolly::LoadFailed { tab: number, url: here.into(), why: "ERR_TIMED_OUT".into() });
    pages.back(tab);
    pages.say(at(number, here, false));
    assert_eq!(seen(&pages), (here.into(), false));
}

#[test]
fn a_page_that_turns_into_a_download_leaves_the_address_as_it_was() {
    let (mut pages, _engine) = started();
    let tab = pages.open("https://example.com/");
    let number = pages.engine_number(tab).unwrap();
    pages.say(at(number, "https://example.com/", false));
    pages.go(tab, "https://example.com/tea.zip");
    pages.say(at(number, "https://example.com/", true));
    pages.say(at(number, "https://example.com/", false));
    assert_eq!(pages.tab(tab).unwrap().url, "https://example.com/");
}

#[test]
fn a_computer_that_cant_draw_pages_isnt_asked_again() {
    let (mut pages, _engine) = started();
    let tab = pages.open("https://example.com/");
    pages.fail(Why::Drawing.into());
    pages.close(tab);
    pages.open("https://example.com/");
    assert!(matches!(pages.state(), State::Failed(Failure { why: Why::Drawing, .. })));
}

#[test]
fn a_tab_is_named_by_its_title_or_where_it_is() {
    let name = |title: &str, url: &str| {
        let mut tab = Tab::new(1, Source::Web(url.into()), url.into(), sized(1.0, 1.0, 1.0));
        tab.title = title.into();
        tab.label()
    };
    assert_eq!(name("Tea", "https://example.com/"), "Tea");
    assert_eq!(name("", "https://example.com/tea/"), "example.com/tea");
    assert_eq!(name("", "http://localhost:3000"), "localhost:3000");
    assert_eq!((name("", ""), name("", "about:blank")), ("New tab".into(), "New tab".into()));
}

#[test]
fn a_file_makes_room_for_the_web_in_a_tab_of_its_own_to_the_engine() {
    let (mut pages, engine) = started();
    let tab =
        pages.open_as(Source::File { folder: "/tea".into(), name: "tea.html".into() }, "file:///tea/tea.html", None);
    let number = pages.engine_number(tab).unwrap();
    engine.heard();
    pages.go(tab, "https://example.com/");
    assert!(
        matches!(&engine.heard()[..], [ToEngine::Close { tab }, ToEngine::Open { tab: new, source: Source::Web(_), .. }] if *tab == number && *new != number)
    );
}

#[test]
fn a_crash_leaves_the_tabs_for_the_next_engine_and_nothing_starts_by_itself() {
    let (mut pages, engine) = started();
    let tab = pages.open("https://example.com/");
    pages.say(at(pages.engine_number(tab).unwrap(), "https://example.com/tea", false));
    let asked = pages.run(tab, "function() {}").unwrap();
    pages.fail(Failure { why: Why::Stopped, said: "a bad day".into() });
    assert!(matches!(pages.take_answer(asked), Some(Err(_))));
    assert!(matches!(pages.state(), State::Failed(_)) && pages.engine.is_none());
    drop(engine);
    let engine = pages.stand_in();
    let said = engine.heard();
    assert!(
        matches!(&said[..], [ToEngine::Hello { .. }, ToEngine::Open { source: Source::Web(url), .. }] if url == "https://example.com/tea"),
        "{said:?}"
    );
    pages.fail(Why::Stopped.into());
    pages.close(tab);
    assert_eq!(*pages.state(), State::Idle, "with the last tab the failure goes too");
}

#[test]
fn an_engine_of_another_version_is_damaged() {
    let mut pages = Pages::default();
    let _engine = pages.stand_in();
    pages.say(ToMolly::Hello { revision: ENGINE_REVISION + 1 });
    assert_eq!(*pages.state(), State::Failed(Why::Damaged.into()));
}

#[test]
fn an_engine_that_doesnt_answer_hangs_until_it_says_something() {
    let (mut pages, _engine) = started();
    pages.patient = false;
    let tab = pages.open("https://example.com/");
    pages.news_at(later(4.0));
    assert_eq!(*pages.state(), State::Running);
    let news = pages.news_at(later(6.0));
    assert!(news.changed && *pages.state() == State::Failed(Why::Hung.into()));
    assert!(pages.tab(tab).is_some());
    pages.say(ToMolly::Pong);
    assert_eq!(*pages.state(), State::Running);
    // It owes nothing now, however long nobody does anything.
    pages.news_at(later(50.0));
    assert_eq!(*pages.state(), State::Running);
}

#[test]
fn an_engine_that_never_says_hello_is_given_up() {
    let mut pages = Pages::default();
    let (engine, _said) = Engine::played(Arc::new(|| {}));
    pages.greet(engine);
    pages.open("https://example.com/");
    assert_eq!(pages.news_at(later(80.0)).wake.map(|wait| wait.as_secs() < 11), Some(true));
    pages.news_at(later(91.0));
    assert_eq!(*pages.state(), State::Failed(Why::Hung.into()));
}

/// Pages whose engine plays `part`, and the folder it all goes in.
fn playing(part: &'static str) -> (Pages, std::path::PathBuf) {
    static LAST: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);
    let n = LAST.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    let folder = std::env::temp_dir().join(format!("molly-pages-{part}-{}-{n}", std::process::id()));
    let _ = std::fs::remove_dir_all(&folder);
    let home = Home { state: folder.join("state"), data: folder.join("data") };
    let mut pages = Pages { plays: Some(part), blank_matters: false, ..Pages::default() };
    pages.set_up(home, Arc::new(|| {}), |_| false);
    (pages, folder)
}

/// Waits until the engine runs, or Molly says that it doesn't.
fn settles(pages: &mut Pages) {
    let until = later(30.0);
    while *pages.state() == State::Starting {
        assert!(Instant::now() < until, "it still starts");
        std::thread::sleep(Duration::from_millis(5));
        pages.news();
    }
}

/// What's in a file of the engine's folder, line by line.
fn lines(folder: &std::path::Path, name: &str) -> Vec<String> {
    let profile = std::fs::read_dir(folder.join("state")).unwrap().next().unwrap().unwrap().path();
    std::fs::read_to_string(profile.join(name)).unwrap_or_default().lines().map(str::to_owned).collect()
}

#[test]
fn an_engine_that_quits_before_its_first_word_is_started_once_more() {
    let (mut pages, folder) = playing("quits-first");
    pages.open("https://example.com/");
    settles(&mut pages);
    assert_eq!((pages.state().clone(), lines(&folder, "starts").len()), (State::Running, 2));
    // Neither what it said nor that there was a first start is lost.
    let log = lines(&folder, crate::log::THIS_RUN);
    let first = "molly: a second start, since the browser engine quit while starting: ";
    assert!(log[0].starts_with(first) && log[0].contains("no room for a browser here"), "{log:?}");
    pages.quit();
    let _ = std::fs::remove_dir_all(folder);
}

#[test]
fn an_engine_that_quits_twice_is_left_until_the_person_asks() {
    let (mut pages, folder) = playing("quits");
    for starts in [2, 4] {
        if starts == 2 {
            pages.warm()
        } else {
            pages.restart()
        }
        settles(&mut pages);
        let State::Failed(failure) = pages.state() else { panic!("{:?}", pages.state()) };
        assert_eq!(failure.why, Why::QuitStarting);
        for _ in 0..20 {
            pages.news();
            std::thread::sleep(Duration::from_millis(5));
        }
        assert_eq!(lines(&folder, "starts"), vec!["as usual"; starts]);
    }
    let _ = std::fs::remove_dir_all(folder);
}

#[test]
fn where_the_graphics_card_may_be_to_blame_the_second_start_is_without_it() {
    let (mut pages, folder) = playing("quits");
    pages.blank_matters = true;
    pages.open("https://example.com/");
    settles(&mut pages);
    assert_eq!(*pages.state(), State::Failed(Why::Drawing.into()));
    assert_eq!(lines(&folder, "starts"), ["as usual", "without the card"]);
    let _ = std::fs::remove_dir_all(folder);

    // A tab that opens between the two gives no third.
    let (mut pages, folder) = playing("quits");
    pages.blank_matters = true;
    pages.warm();
    while !pages.again {
        std::thread::sleep(Duration::from_millis(5));
        pages.news();
    }
    pages.open("https://example.com/");
    settles(&mut pages);
    assert!(matches!(pages.state(), State::Failed(Failure { why: Why::QuitStarting, .. })));
    assert_eq!(lines(&folder, "starts").len(), 2);
    let _ = std::fs::remove_dir_all(folder);
}

#[test]
fn what_wont_change_by_itself_gets_no_second_start() {
    for why in [Why::Damaged, Why::CouldntStart, Why::OutOfMemory, Why::DiskFull, Why::CouldntSave] {
        let mut pages = Pages::default();
        let (engine, _said) = Engine::played(Arc::new(|| {}));
        pages.greet(engine);
        pages.engine.as_ref().unwrap().inbox.finish(End::Failed(why.into()));
        pages.news();
        assert_eq!((pages.state().clone(), pages.again), (State::Failed(why.into()), false));
    }
}

#[test]
fn an_engine_without_tabs_leaves_after_a_minute() {
    let (mut pages, engine) = started();
    let tab = pages.open("https://example.com/");
    pages.news_at(later(70.0));
    pages.say(ToMolly::Pong);
    pages.close(tab);
    engine.heard();
    pages.say(ToMolly::Pong);
    pages.news_at(later(50.0));
    assert_eq!(*pages.state(), State::Running);
    pages.news_at(later(61.0));
    assert_eq!((pages.state().clone(), engine.heard()), (State::Idle, vec![ToEngine::Quit]));
}

#[test]
fn a_page_with_nothing_to_show_gets_one_start_without_the_graphics_card() {
    let (mut pages, _engine) = started();
    pages.blank_matters = true;
    let tab = pages.open("https://example.com/");
    pages.say(ToMolly::Pong);
    pages.show(&[tab]);
    pages.say(ToMolly::Pong);
    pages.news_at(later(14.0));
    assert!(!pages.plain);
    pages.news_at(later(30.0));
    assert!(pages.plain);
    let _engine = pages.stand_in();
    pages.say(ToMolly::Pong);
    pages.news();
    pages.news_at(later(16.0));
    assert_eq!(*pages.state(), State::Failed(Why::Drawing.into()), "it isn't tried for ever");
}

#[test]
fn a_page_that_crashed_or_asks_says_nothing_about_the_graphics_card() {
    let (mut pages, _engine) = started();
    pages.blank_matters = true;
    let tab = pages.open("https://example.com/");
    let number = pages.engine_number(tab).unwrap();
    pages.show(&[tab]);
    pages.say(ToMolly::AsksSignIn {
        tab: number,
        id: 3,
        origin: "https://example.com".into(),
        realm: String::new(),
        tries: 0,
    });
    pages.news_at(later(30.0));
    assert!(!pages.plain, "it waits for the person");
    pages.say(ToMolly::Withdrawn { tab: number, id: 3 });
    pages.say(ToMolly::Crashed { tab: number });
    pages.news_at(later(60.0));
    assert!(!pages.plain && *pages.state() == State::Running);
    pages.say_picture(tab, 1, 1, vec![0; 4]);
    let other = pages.open("https://example.com/two");
    pages.show(&[other]);
    pages.news_at(later(90.0));
    pages.news_at(later(120.0));
    assert!(!pages.plain, "the card has drawn before");
}

#[test]
fn a_link_for_another_app_opens_only_after_it_showed_for_a_moment() {
    let (mut pages, _engine) = started();
    let tab = pages.open("https://example.com/");
    let number = pages.engine_number(tab).unwrap();
    pages.show(&[tab]);
    let link = "mailto:ada@example.com";
    pages.say(ToMolly::AppLink { tab: number, url: link.into() });
    assert_eq!(pages.take_app_link(tab, true), None);
    pages.news_at(later(1.0));
    assert_eq!(pages.take_app_link(tab, true).as_deref(), Some(link));
    pages.say(ToMolly::AppLink { tab: number, url: link.into() });
    assert_eq!(pages.take_app_link(tab, false), None);
    assert!(pages.tab(tab).unwrap().app_link.is_none());
    // It goes with the page that asked, also when the next one doesn't load.
    pages.say(ToMolly::AppLink { tab: number, url: link.into() });
    pages.say(ToMolly::LoadFailed { tab: number, url: "https://example.org/".into(), why: "ERR_TIMED_OUT".into() });
    assert!(pages.tab(tab).unwrap().app_link.is_none());
}

#[test]
fn a_question_cant_be_answered_by_a_click_that_was_already_on_its_way() {
    let (mut pages, engine) = started();
    let tab = pages.open("https://example.com/");
    let number = pages.engine_number(tab).unwrap();
    pages.show(&[tab]);
    let asks = |id, of| ToMolly::AsksPermission {
        tab: number,
        id,
        origin: "https://example.com".into(),
        permissions: vec![of],
    };
    pages.say(asks(5, Permission::Camera));
    pages.say(asks(6, Permission::Location));
    engine.heard();
    pages.answer_permission(tab, 5, PermissionAnswer::AllowNow);
    assert!(engine.heard().is_empty());
    assert!(pages.news_at(later(0.6)).changed);
    pages.answer_permission(tab, 6, PermissionAnswer::AllowNow);
    assert!(engine.heard().is_empty(), "one at a time");
    pages.answer_permission(tab, 5, PermissionAnswer::Block);
    assert_eq!(engine.heard(), [ToEngine::AnswerPermission { tab: number, id: 5, answer: PermissionAnswer::Block }]);
    pages.answer_permission(tab, 6, PermissionAnswer::AllowNow);
    assert!(engine.heard().is_empty(), "the next one has only just come up");
    pages.news_at(later(0.6));
    pages.show(&[]);
    pages.show(&[tab]);
    engine.heard();
    pages.answer_permission(tab, 6, PermissionAnswer::AllowNow);
    assert!(engine.heard().is_empty(), "the tab has only just come into sight");
    pages.say(ToMolly::Withdrawn { tab: number, id: 6 });
    assert!(pages.tab(tab).unwrap().permissions.is_empty());
}

#[test]
fn a_dialog_goes_back_with_what_was_typed() {
    let (mut pages, engine) = started();
    let tab = pages.open("https://example.com/");
    let number = pages.engine_number(tab).unwrap();
    pages.show(&[tab]);
    let dialog = Dialog {
        kind: DialogKind::Prompt,
        origin: "https://example.com".into(),
        text: "é".repeat(5000),
        typed: "Ada".into(),
        can_stop: true,
    };
    pages.say(ToMolly::AsksDialog { tab: number, id: 7, dialog });
    assert_eq!(pages.tab(tab).unwrap().dialog.as_ref().unwrap().asks.text.chars().count(), 2000);
    pages.news_at(later(1.0));
    engine.heard();
    pages.answer_dialog(tab, 8, DialogAnswer::No);
    pages.answer_dialog(tab, 7, DialogAnswer::Yes("Ada".into()));
    pages.answer_dialog(tab, 7, DialogAnswer::No);
    assert_eq!(
        engine.heard(),
        [ToEngine::AnswerDialog { tab: number, id: 7, answer: DialogAnswer::Yes("Ada".into()) }]
    );
}

#[test]
fn what_the_app_has_to_do_comes_as_events() {
    let (mut pages, _engine) = started();
    let tab = pages.open("https://example.com/");
    let number = pages.engine_number(tab).unwrap();
    let opens = pages.say(ToMolly::OpensTab { from: number, url: "https://tea.example/".into(), behind: true });
    assert_eq!(opens, [Event::Opens { from: tab, url: "https://tea.example/".into(), behind: true }]);
    assert_eq!(pages.say_with(ToMolly::CopiedPicture, b"png".to_vec()), [Event::CopyPicture(b"png".to_vec())]);
    let download = pages.say(ToMolly::AsksDownload { tab: number, id: 3, name: "tea.pdf".into() });
    assert_eq!(download, [Event::Download { tab, id: 3, name: "tea.pdf".into() }]);
    pages.answer_download(tab, 3, Some("/downloads/tea.pdf".into()));
    assert!(pages.saves_to("/downloads/tea.pdf".as_ref()));
    pages.say(ToMolly::Downloaded { tab: number, id: 3, whole: true });
    assert!(!pages.saves_to("/downloads/tea.pdf".as_ref()));
}

#[test]
fn an_answer_is_given_once_and_one_nobody_wants_is_dropped() {
    let (mut pages, engine) = started();
    let tab = pages.open("https://example.com/");
    engine.heard();
    let (first, second) = (pages.run(tab, "function() { return 1 }").unwrap(), pages.picture(tab, None, 2.0).unwrap());
    assert_eq!(engine.heard().len(), 2);
    assert_eq!(pages.take_answer(first), None);
    pages.say(ToMolly::Ran { id: first, answer: Ok("{\"a\":1}".into()) });
    pages.say(ToMolly::Ran { id: first, answer: Ok("2".into()) });
    assert_eq!(pages.take_answer(first), Some(Ok(Answer::Said(serde_json::json!({ "a": 1 })))));
    assert_eq!(pages.take_answer(first), None);
    pages.forget(second);
    assert_eq!(engine.heard(), [ToEngine::Forget { id: second }]);
    pages.say_with(ToMolly::Pictured { id: second, error: None }, vec![1]);
    assert_eq!(pages.take_answer(second), None);
    assert!(pages.answers.is_empty());
}

#[test]
fn a_size_is_told_when_it_differs_and_the_page_is_in_sight() {
    let (mut pages, engine) = started();
    let tab = pages.open("https://example.com/");
    let number = pages.engine_number(tab).unwrap();
    engine.heard();
    pages.resize(tab, 640.4, 480.0, 2.0);
    assert!(engine.heard().is_empty(), "out of sight it only remembers");
    pages.show(&[tab]);
    let size = Size { w: 640, h: 480, scale: 2.0 };
    assert_eq!(engine.heard(), [ToEngine::Show { tab: number, shown: true }, ToEngine::Resize { tab: number, size }]);
    pages.resize(tab, 640.1, 479.8, 2.004);
    assert!(engine.heard().is_empty(), "that's rounding");
    pages.resize(tab, f32::NAN, 480.0, 2.0);
    pages.resize(tab, 640.0, 480.0, 0.5);
    assert_eq!(
        engine.heard(),
        [ToEngine::Resize { tab: number, size: Size { scale: 1.0, ..size } }],
        "a page never has less than a pixel to a point"
    );
}

#[test]
fn a_tab_thats_kept_awake_draws_out_of_sight() {
    let (mut pages, engine) = started();
    let tab = pages.open("https://example.com/");
    let number = pages.engine_number(tab).unwrap();
    engine.heard();
    pages.keep_awake(tab, true);
    pages.keep_awake(tab, true);
    pages.show(&[tab]);
    pages.keep_awake(tab, false);
    assert_eq!(engine.heard(), [ToEngine::Show { tab: number, shown: true }]);
    pages.show(&[]);
    assert_eq!(engine.heard(), [ToEngine::Show { tab: number, shown: false }]);
}

#[test]
fn a_hidden_tab_takes_no_picture_and_only_a_few_keep_their_last() {
    let (mut pages, _engine) = started();
    let tabs: Vec<TabId> = (0..9).map(|_| pages.open("https://example.com/")).collect();
    pages.say_picture(tabs[0], 2, 2, vec![0; 16]);
    assert_eq!(pages.tab(tabs[0]).unwrap().drawn(), None);
    for tab in &tabs {
        pages.show(&[*tab]);
        pages.say_picture(*tab, 2, 2, vec![0; 16]);
        assert_eq!(pages.tab(*tab).unwrap().drawn(), Some((2, 2)));
    }
    let kept: Vec<bool> = tabs.iter().map(|tab| pages.tab(*tab).unwrap().drawn().is_some()).collect();
    assert_eq!(kept, [false, false, true, true, true, true, true, true, true]);
}

#[test]
fn a_list_goes_when_the_page_does() {
    let (mut pages, _engine) = started();
    let tab = pages.open("https://example.com/");
    let number = pages.engine_number(tab).unwrap();
    pages.show(&[tab]);
    let at_list = Rect { x: 1.0, y: 1.0, w: 1.0, h: 1.0 };
    let opens = |pages: &mut Pages| {
        pages.say_list(tab, at_list, 1, 1, vec![0; 4]);
        assert!(pages.tab(tab).unwrap().list_at.is_some() && pages.tab(tab).unwrap().list.size().is_some());
    };
    let closed =
        |pages: &Pages| pages.tab(tab).unwrap().list_at.is_none() && pages.tab(tab).unwrap().list.size().is_none();
    opens(&mut pages);
    pages.say(ToMolly::List { tab: number, at: None });
    assert!(closed(&pages));
    opens(&mut pages);
    pages.say(at(number, "https://example.com/next", true));
    assert!(closed(&pages));
    opens(&mut pages);
    pages.say(ToMolly::Crashed { tab: number });
    assert!(closed(&pages) && pages.tab(tab).unwrap().broke == Some(crate::Broke::Crashed));
    opens(&mut pages);
    pages.show(&[]);
    assert!(closed(&pages));
}

#[test]
fn the_pointer_keeps_its_look_while_the_page_scrolls() {
    let (mut pages, _engine) = started();
    let tab = pages.open("https://example.com/");
    let number = pages.engine_number(tab).unwrap();
    pages.show(&[tab]);
    pages.pointer(tab, 1.0, 1.0, Pointer::Wheel { dx: 0.0, dy: 10.0 }, rune::Mods::default());
    pages.say(ToMolly::Cursor { tab: number, cursor: Cursor::Hand });
    assert_eq!(pages.tab(tab).unwrap().cursor, Cursor::Arrow);
    assert!(pages.news_at(later(0.2)).changed);
    assert_eq!(pages.tab(tab).unwrap().cursor, Cursor::Hand);
    pages.say(ToMolly::Cursor { tab: number, cursor: Cursor::Text });
    assert_eq!(pages.tab(tab).unwrap().cursor, Cursor::Text);
}

#[test]
fn a_files_zoom_stays_when_it_is_loaded_again_and_doesnt_go_to_a_site() {
    let (mut pages, engine) = started();
    let file = || Source::File { folder: "/w".into(), name: "tea.html".into() };
    let tab = pages.open_as(file(), "file:///w/tea.html", None);
    pages.zoom(tab, Some(true));
    engine.heard();
    pages.show_instead(tab, file(), "file:///w/tea.html");
    assert!(matches!(&engine.heard()[..], [ToEngine::Close { .. }, ToEngine::Open { zoom: 1.1, .. }]));
    pages.go(tab, "https://example.com/");
    assert_eq!(pages.tab(tab).unwrap().zoom, 1.0);
    pages.zoom(tab, Some(true));
    pages.show_instead(tab, file(), "file:///w/tea.html");
    assert_eq!(pages.tab(tab).unwrap().zoom, 1.0);
}

#[test]
fn a_zoomed_site_stays_so_in_every_tab() {
    let (mut pages, engine) = started();
    let (first, second) = (pages.open("https://example.com/a"), pages.open("https://example.com/b"));
    let other = pages.open("https://other.example/");
    engine.heard();
    pages.zoom(first, Some(true));
    let numbers = [first, second].map(|tab| pages.engine_number(tab).unwrap());
    assert_eq!(engine.heard(), numbers.map(|tab| ToEngine::Zoom { tab, factor: 1.1 }));
    assert_eq!(pages.tab(other).unwrap().zoom, 1.0);
    pages.go(other, "https://example.com/c");
    assert_eq!(pages.tab(other).unwrap().zoom, 1.1);
}

#[test]
fn a_page_molly_holds_is_given_each_time_its_wanted() {
    let (mut pages, engine) = started();
    let tab = pages.open_as(Source::Held { address: "design".into() }, "design", Some(([320.0, 200.0], 2.0)));
    let number = pages.engine_number(tab).unwrap();
    engine.heard();
    assert!(!pages.wants_page(tab));
    pages.say(ToMolly::WantsPage { tab: number, id: 4 });
    assert!(pages.wants_page(tab));
    pages.give_page(tab, "<p>Tea</p>".into());
    pages.give_page(tab, "again".into());
    assert_eq!(
        engine.heard_whole(),
        [(ToEngine::HeldPage { tab: number, id: 4, found: true }, b"<p>Tea</p>".to_vec())]
    );
}

#[test]
fn a_flood_of_news_is_taken_a_part_at_a_time() {
    let (mut pages, _engine) = started();
    let tab = pages.open("https://example.com/");
    let number = pages.engine_number(tab).unwrap();
    let say = |pages: &Pages, message| pages.engine.as_ref().unwrap().inbox.put(message, vec![]);
    for i in 0..200 {
        say(&pages, at(number, &format!("https://example.com/{i}"), false));
        say(&pages, ToMolly::Refused { tab: number });
    }
    // However little time there is, something is done, and the rest comes at once.
    let mut news = News::default();
    pages.hear(Duration::ZERO, &mut news);
    assert_eq!(news.wake, Some(Duration::ZERO));
    assert_eq!(pages.tab(tab).unwrap().url, "https://example.com/0");
    let mut news = News::default();
    pages.hear(Duration::from_secs(60), &mut news);
    assert_eq!(news.wake, None);
    assert_eq!(pages.tab(tab).unwrap().url, "https://example.com/199");
    // What only says how a page is now takes the place of what was said before.
    for i in 200..100_000 {
        say(&pages, at(number, &format!("https://example.com/{i}"), false));
    }
    pages.hear(Duration::ZERO, &mut News::default());
    assert_eq!(pages.tab(tab).unwrap().url, "https://example.com/99999");
}

#[test]
fn a_long_paste_is_cut_between_two_letters() {
    let (mut pages, engine) = started();
    let tab = pages.open("https://example.com/");
    engine.heard();
    pages.paste(tab, &"é".repeat(LONGEST_PASTE));
    pages.paste(tab, "");
    let [(ToEngine::Insert { .. }, text)] = &engine.heard_whole()[..] else { panic!("one text") };
    assert_eq!(text.len(), LONGEST_PASTE);
}

#[test]
fn pages_are_drawn_as_often_as_the_screen_shows_them() {
    let (mut pages, engine) = started();
    // Windows says 0 or 1 when it means "the usual".
    for (screen, told) in [(144.0, 144), (359.8, 360), (1.0, 60), (f64::NAN, 60), (1e9, 1000)] {
        pages.set_rate(screen);
        pages.news();
        let mut rates =
            engine.heard().into_iter().filter_map(|m| if let ToEngine::Rate { rate } = m { Some(rate) } else { None });
        assert!(rates.next_back().is_none_or(|rate| rate == told) && pages.told_rate == told, "{screen}");
    }
}
