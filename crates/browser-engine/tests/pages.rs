//! The real engine, driven over its channel as Molly does, against a site on this machine.
//!
//! On macOS and Windows it only runs from inside its app or beside its loader, so there
//! `scripts/build-engine.sh --test` makes that first.

mod molly;

use browser_shared::message::*;
use molly::{Server, start};

const RED: [u8; 3] = [255, 0, 0];
const BLUE: [u8; 3] = [0, 0, 255];
const GREEN: [u8; 3] = [0, 128, 0];

#[test]
fn a_page_loads_with_its_title_and_is_drawn_at_both_scales() {
    let (site, mut molly) = (Server::start(), start());
    let url = site.page("/", "<title>Hello</title><body style='margin:0;background:red'><div style='position:absolute;left:100px;top:0;width:100px;height:100px;background:blue'>");
    molly.open(1, Source::Web(url.clone()));
    molly.title(1, "Hello");
    assert_eq!(molly.sees(1, Layer::Page, (150, 50), BLUE), (400, 300));
    molly.say(ToEngine::Resize { tab: 1, size: Size { w: 300, h: 200, scale: 2.0 } });
    // One picture on the way there can still have the old size. The right one has to follow.
    while molly.sees(1, Layer::Page, (201, 50), BLUE) != (600, 400) {}
    molly.say(ToEngine::Show { tab: 1, shown: false });
    molly.drain();
    molly.say(ToEngine::Show { tab: 1, shown: true });
    molly.sees(1, Layer::Page, (10, 10), RED);
}

#[test]
fn a_page_follows_the_theme_and_the_engine_answers_a_ping() {
    let (site, mut molly) = (Server::start(), start());
    molly.web(1, &site.page("/", "<style>@media (prefers-color-scheme: dark) { body { background: blue } }</style>"));
    assert_eq!(molly.run(1, "matchMedia('(prefers-color-scheme: dark)').matches"), false);
    molly.say(ToEngine::Dark { dark: true });
    molly.sees(1, Layer::Page, (5, 5), BLUE);
    molly.say(ToEngine::Ping);
    molly.wait("pong", |m, _| (*m == ToMolly::Pong).then_some(()));
}

#[test]
fn a_page_is_clicked_typed_in_selected_and_scrolled() {
    let _alone = clipboard();
    let (site, mut molly) = (Server::start(), start());
    molly.web(1, &site.page("/", "<body style='margin:0;height:3000px;font:20px monospace'>
        <form onsubmit='window.sent = i.value; return false'><input id=i style='position:absolute;left:10px;top:10px;width:200px;height:30px'></form>
        <p style='position:absolute;left:10px;top:60px;width:300px;margin:0'>words to select</p>
        <button style='position:absolute;left:10px;top:120px;width:80px;height:30px' onclick='window.clicks = (window.clicks || 0) + 1' ondblclick='window.twice = 1'>b</button>
        <div id=o style='position:absolute;left:10px;top:200px;width:80px;height:30px;cursor:pointer'></div>"));
    molly.say(ToEngine::Focus { tab: 1, focused: true });
    molly.click(1, 50.0, 130.0);
    molly.until(1, "window.clicks == 1");
    molly.click(1, 50.0, 25.0);
    molly.until(1, "document.activeElement == i && document.hasFocus()");
    molly.types(1, "aB");
    molly.key(1, KeyName::Space, None);
    molly.key(1, KeyName::Char('e'), Some("€"));
    molly.key(1, KeyName::Char('x'), Some("x"));
    molly.key(1, KeyName::Backspace, None);
    molly.until(1, "i.value == 'aB €'");
    molly.chord(1, KeyName::Char('c'), Some("c"), Held { ctrl: true, ..Held::default() });
    molly.say(ToEngine::Compose { tab: 1, text: "に".into() });
    molly.until(1, "i.value == 'aB €に'");
    molly.say_with(ToEngine::Insert { tab: 1 }, "日".as_bytes());
    molly.until(1, "i.value == 'aB €日'");
    molly.key(1, KeyName::Enter, None);
    molly.until(1, "window.sent == 'aB €日'");
    molly.say(ToEngine::Edit { tab: 1, edit: Edit::SelectAll });
    molly.until(1, "i.selectionEnd - i.selectionStart == 5");
    molly.say(ToEngine::Edit { tab: 1, edit: Edit::Cut });
    molly.until(1, "i.value == ''");
    copied(&mut molly, "aB €日");
    molly.say(ToEngine::Edit { tab: 1, edit: Edit::Undo });
    molly.until(1, "i.value == 'aB €日'");

    // Pressed, moved and let go, it selects.
    let left = Held { left: true, ..Held::default() };
    for (x, what, held) in [
        (12.0, Pointer::Move, Held::default()),
        (12.0, Pointer::Down { button: Button::Left, clicks: 1 }, left),
        (40.0, Pointer::Move, left),
        (290.0, Pointer::Move, left),
        (290.0, Pointer::Up { button: Button::Left, clicks: 1 }, Held::default()),
    ] {
        molly.say(ToEngine::Pointer { tab: 1, x, y: 72.0, what, held });
    }
    molly.until(1, "getSelection().toString().trim() == 'words to select'");
    molly.say(ToEngine::Edit { tab: 1, edit: Edit::Copy });
    copied(&mut molly, "words to select");

    molly.say(ToEngine::Pointer { tab: 1, x: 50.0, y: 215.0, what: Pointer::Move, held: Held::default() });
    molly.wait("a hand", |m, _| matches!(m, ToMolly::Cursor { cursor: Cursor::Hand, .. }).then_some(()));
    let wheel = |molly: &mut molly::Molly, dy: f64| {
        let what = Pointer::Wheel { dx: 0.0, dy };
        molly.say(ToEngine::Pointer { tab: 1, x: 300.0, y: 200.0, what, held: Held::default() });
    };
    for _ in 0..4 {
        wheel(&mut molly, -25.5);
    }
    molly.until(1, "scrollY == 102");
    // A slow finger gets there too.
    for _ in 0..40 {
        wheel(&mut molly, -0.5);
    }
    molly.until(1, "scrollY == 122");
}

#[test]
fn a_list_is_a_picture_of_its_own() {
    let (site, mut molly) = (Server::start(), start());
    molly.web(1, &site.page("/", "<body style='margin:0'><select id=s style='position:absolute;left:20px;top:20px;width:100px;height:24px'><option>one<option>two<option>three</select>"));
    molly.say(ToEngine::Focus { tab: 1, focused: true });
    molly.click(1, 60.0, 32.0);
    let at = molly.wait("where the list is", |m, _| match m {
        ToMolly::List { at: Some(at), .. } => Some(*at),
        _ => None,
    });
    assert!(at.x >= 15.0 && at.y >= 40.0 && at.w >= 100.0, "{at:?}");
    let size = molly.wait("the list's picture", |m, _| match m {
        ToMolly::Frame { layer: Layer::List, w, h, .. } => Some((*w, *h)),
        _ => None,
    });
    assert_eq!(size, (at.w as u32, at.h as u32));
    molly.click(1, at.x + 20.0, at.y + at.h / 2.0);
    molly.wait("the list to close", |m, _| matches!(m, ToMolly::List { at: None, .. }).then_some(()));
    molly.until(1, "s.value == 'two'");
}

#[test]
fn going_back_and_forward_keeps_the_zoom_and_opens_no_blank_page() {
    let (site, mut molly) = (Server::start(), start());
    let one = site.page("/one", "<title>1</title>one");
    site.page("/two", "<title>2</title>two");
    molly.open(1, Source::Web(one.clone()));
    let at = molly.loaded(1, &one);
    assert!(!at.back && !at.forward, "{at:?}");
    molly.say(ToEngine::Zoom { tab: 1, factor: 2.0 });
    molly.until(1, "innerWidth == 200");
    let two_there = site.other("/two");
    molly.go(1, &two_there);
    assert_eq!(molly.run(1, "innerWidth"), 200);
    molly.say(ToEngine::Back { tab: 1 });
    molly.wait("the first page", |m, _| {
        matches!(m, ToMolly::At { at, .. } if at.url == one && at.forward && !at.back && !at.loading).then_some(())
    });
    molly.say(ToEngine::Forward { tab: 1 });
    molly.wait("the second page", |m, _| {
        matches!(m, ToMolly::At { at, .. } if at.url == two_there && at.back && !at.forward && !at.loading)
            .then_some(())
    });
    let before = site.asked().len();
    molly.say(ToEngine::Reload { tab: 1, fresh: true });
    molly.drain();
    assert!(site.asked().len() > before);
    assert_eq!(molly.run(1, "innerWidth"), 200);
}

fn refuses(molly: &mut molly::Molly, what: &str) {
    molly.wait(&format!("refusal of {what}"), |m, _| matches!(m, ToMolly::Refused { tab: 1 }).then_some(()));
}

#[test]
fn addresses_that_arent_the_webs_dont_open_and_the_page_stays() {
    let (site, mut molly) = (Server::start(), start());
    let home = site.page("/", "<title>home</title><p>home");
    molly.web(1, &home);
    let signed = format!("http://ana:secret@127.0.0.1:{}/", site.port);
    let bad = [
        "file:///etc/passwd",
        "javascript:document.title='x'",
        "data:text/html,x",
        "chrome://version",
        "chrome://gpu/",
        "view-source:http://127.0.0.1/",
        "devtools://devtools/x",
        "chrome-extension://mhjfbmdgcfjbbpaeojofohoefgiehjai/index.html",
        "molly-page://x/",
        "blob:http://127.0.0.1/x",
        "filesystem:http://a/x",
        "ftp://a.com/",
        "about:settings",
        "",
        &signed,
    ];
    for url in bad {
        molly.say(ToEngine::Go { tab: 1, url: url.into() });
        refuses(&mut molly, url);
    }
    for (n, url) in [
        "file:///etc/passwd",
        "data:text/html,x",
        "chrome://version/",
        "molly-page://x/",
        "javascript:1",
        "about:blank",
    ]
    .iter()
    .enumerate()
    {
        let there = site.sends_to(&format!("/sent{n}"), url);
        molly.say(ToEngine::Go { tab: 1, url: there });
        molly.wait(&format!("refusal of a redirect to {url}"), |m, _| {
            matches!(m, ToMolly::Refused { .. } | ToMolly::LoadFailed { .. }).then_some(())
        });
        // An address of its own, or word of an earlier visit passes for this one.
        molly.go(1, &format!("{home}?{n}"));
    }
    for url in [
        "file:///etc/passwd",
        "data:text/html,x",
        "chrome://version/",
        "view-source:http://127.0.0.1/",
        "molly-page://x/",
    ] {
        molly.run(1, &format!("location.href = {url:?}, 1"));
        std::thread::sleep(std::time::Duration::from_millis(100));
        assert_eq!(molly.run(1, "document.title"), "home", "{url}");
    }
    molly.say(ToEngine::Open {
        tab: 2,
        source: Source::Web("file:///etc/passwd".into()),
        size: molly::SIZE,
        zoom: 1.0,
        shown: true,
    });
    molly.wait("refusal in a new tab", |m, _| matches!(m, ToMolly::Refused { tab: 2 }).then_some(()));
    molly.loaded(2, "about:blank");
    assert_eq!(molly.run(2, "document.URL"), "about:blank");
}

#[test]
fn a_page_reads_nothing_from_the_disk_or_chromium() {
    let (site, mut molly) = (Server::start(), start());
    molly.web(1, &site.page("/", "x"));
    for url in [
        "file:///etc/passwd",
        "chrome://resources/images/icon_clear.svg",
        "molly-page://x/",
        "chrome-extension://mhjfbmdgcfjbbpaeojofohoefgiehjai/index.html",
    ] {
        assert_eq!(molly.run(1, &format!("await fetch({url:?}).then(() => 'read', () => 'no')")), "no", "{url}");
        assert_eq!(molly.run(1, &format!("await new Promise(done => {{ const i = new Image; i.onload = () => done('read'); i.onerror = () => done('no'); i.src = {url:?} }})")), "no", "{url}");
    }
    let worker = "await new Promise(done => { const w = new Worker(URL.createObjectURL(new Blob([`fetch('file:///etc/passwd').then(() => postMessage('read'), () => postMessage('no'))`]))); w.onmessage = e => done(e.data) })";
    assert_eq!(molly.run(1, worker), "no");
}

#[test]
fn a_press_opens_one_tab_and_the_rest_wait() {
    let (site, mut molly) = (Server::start(), start());
    molly.web(1, &site.page("/", "<body style='margin:0'><button style='position:absolute;left:0;top:0;width:100px;height:50px' onclick='window.open(\"/a\"); window.open(\"/b\")'>x</button>
        <a href='/c' style='position:absolute;left:0;top:100px;width:100px;height:50px'>c</a>
        <a href='mailto:ana@example.com' style='position:absolute;left:0;top:200px;width:100px;height:50px'>m</a>
        <a href='/d' target=_blank style='position:absolute;left:200px;top:100px;width:100px;height:50px'>d</a>"));
    molly.say(ToEngine::Focus { tab: 1, focused: true });
    molly.run(1, "open('/none'), location.href = 'mailto:ana@example.com', 1");
    molly.wait("a blocked one", |m, _| matches!(m, ToMolly::Blocked { tab: 1, count: 1 }).then_some(()));
    let opens = |molly: &mut molly::Molly, url: String, behind: bool| {
        molly.wait(&url, |m, _| {
            matches!(m, ToMolly::OpensTab { from: 1, url: u, behind: b } if *u == url && *b == behind).then_some(())
        })
    };
    molly.click(1, 50.0, 25.0);
    opens(&mut molly, site.url("/a"), false);
    molly.wait("two blocked", |m, _| matches!(m, ToMolly::Blocked { tab: 1, count: 2 }).then_some(()));
    molly.say(ToEngine::OpenBlocked { tab: 1 });
    opens(&mut molly, site.url("/b"), false);
    molly.press(1, 5.0, 110.0, Button::Middle, Held::default());
    opens(&mut molly, site.url("/c"), true);
    // On a Mac, Ctrl and a click is a right click.
    let mac = cfg!(target_os = "macos");
    molly.press(1, 5.0, 110.0, Button::Left, Held { ctrl: !mac, meta: mac, ..Held::default() });
    opens(&mut molly, site.url("/c"), true);
    molly.click(1, 205.0, 110.0);
    opens(&mut molly, site.url("/d"), false);
    assert!(molly.never(|m| matches!(m, ToMolly::AppLink { .. } | ToMolly::OpensTab { .. })));
    molly.click(1, 5.0, 210.0);
    molly.wait("the mail link", |m, _| {
        matches!(m, ToMolly::AppLink { url, .. } if url == "mailto:ana@example.com").then_some(())
    });
}

fn asks(molly: &mut molly::Molly) -> (Id, Dialog) {
    molly.wait("a dialog", |m, _| match m {
        ToMolly::AsksDialog { id, dialog, .. } => Some((*id, dialog.clone())),
        _ => None,
    })
}

#[test]
fn dialogs_wait_for_their_answer_and_can_be_stopped() {
    let (site, mut molly) = (Server::start(), start());
    let url = site.page("/", "<body style='margin:0'><button style='position:absolute;left:0;top:0;width:100px;height:50px' onclick='window.pressed = 1'>x");
    molly.web(1, &url);
    let origin = url.trim_end_matches('/');
    let run = |molly: &mut molly::Molly, code: &str| {
        let id = molly.id();
        molly.say(ToEngine::Run { tab: 1, id, function: format!("() => {code}") });
        id
    };
    let first = run(&mut molly, "alert('hi\\n\\u202ethere')");
    let (id, dialog) = asks(&mut molly);
    assert_eq!((dialog.kind, &*dialog.origin, dialog.can_stop), (DialogKind::Alert, origin, false));
    assert!(dialog.text.starts_with("hi\n") && !dialog.text.contains('\u{202e}'));
    molly.click(1, 50.0, 25.0);
    molly.say(ToEngine::AnswerDialog { tab: 1, id, answer: DialogAnswer::Yes(String::new()) });
    molly.ran(first).unwrap();
    assert_eq!(molly.run(1, "window.pressed"), serde_json::Value::Null);
    let second = run(&mut molly, "prompt('name?', 'ana')");
    let (id, dialog) = asks(&mut molly);
    assert_eq!((dialog.kind, &*dialog.typed, dialog.can_stop), (DialogKind::Prompt, "ana", true));
    molly.say(ToEngine::AnswerDialog { tab: 1, id, answer: DialogAnswer::Yes("bo".into()) });
    assert_eq!(molly.ran(second).unwrap(), "bo");
    let third = run(&mut molly, "[confirm('a'), confirm('b'), prompt('c')]");
    let (id, _) = asks(&mut molly);
    molly.say(ToEngine::AnswerDialog { tab: 1, id, answer: DialogAnswer::NoMore });
    assert_eq!(molly.ran(third).unwrap(), serde_json::json!([false, false, null]));
    // Another page may ask again.
    let other = site.page("/other", "<script>setTimeout(() => window.said = confirm('leave?'))</script>");
    molly.say(ToEngine::Go { tab: 1, url: other });
    let (id, _) = asks(&mut molly);
    molly.say(ToEngine::AnswerDialog { tab: 1, id, answer: DialogAnswer::Yes(String::new()) });
    molly.until(1, "window.said");
}

#[test]
fn a_page_can_ask_before_its_left() {
    let (site, mut molly) = (Server::start(), start());
    let url = site.page("/", "<body style='margin:0' onclick='window.pressed = 1'><script>onbeforeunload = e => e.preventDefault()</script><p style='height:200px'>text");
    let next = site.page("/next", "next");
    molly.web(1, &url);
    molly.click(1, 50.0, 25.0);
    molly.until(1, "window.pressed");
    for (answer, there) in [(DialogAnswer::No, &url), (DialogAnswer::Yes(String::new()), &next)] {
        molly.say(ToEngine::Go { tab: 1, url: next.clone() });
        let (id, dialog) = asks(&mut molly);
        assert_eq!(dialog.kind, DialogKind::Leave);
        molly.say(ToEngine::AnswerDialog { tab: 1, id, answer });
        molly.drain();
        assert_eq!(molly.run(1, "document.URL"), **there);
    }
}

/// The system has one clipboard for every test.
fn clipboard() -> std::sync::MutexGuard<'static, ()> {
    static ONE: std::sync::Mutex<()> = std::sync::Mutex::new(());
    ONE.lock().unwrap_or_else(std::sync::PoisonError::into_inner)
}

/// Molly gets the words a page copied where it keeps the clipboard. Elsewhere Chromium does it all,
/// as `copied_words_keep_their_look` tries.
fn copied(molly: &mut molly::Molly, words: &str) {
    if cfg!(target_os = "linux") {
        molly.wait("the copied words", |m, text| {
            (matches!(m, ToMolly::CopiedText) && text.trim_ascii() == words.as_bytes()).then_some(())
        });
    }
}

fn permission(molly: &mut molly::Molly) -> (Id, String, Vec<Permission>) {
    molly.wait("a permission question", |m, _| match m {
        ToMolly::AsksPermission { id, origin, permissions, .. } => Some((*id, origin.clone(), permissions.clone())),
        _ => None,
    })
}

/// Asks where the person is, and says how it ended: 1 is a no, and the rest is the place not being known.
/// The computer may still refuse what the person allowed.
const WHERE: &str = "window.where = 0, navigator.geolocation.getCurrentPosition(() => window.where = 'known', e => window.where = e.code, { timeout: 1000 }), 1";

/// Reads the clipboard, which no computer refuses by itself.
const READ: &str =
    "window.read = 0, navigator.clipboard.readText().then(() => window.read = 'yes', e => window.read = e.name), 1";

#[test]
fn a_permission_is_asked_for_and_holds_for_the_visit() {
    let site = Server::start();
    let _alone = clipboard();
    let Some(mut molly) = molly::on_a_screen(Vec::new()) else { return };
    let (home, away) = (site.page("/", "home"), site.other("/"));
    molly.web(1, &home);
    molly.say(ToEngine::Focus { tab: 1, focused: true });
    let origin = home.trim_end_matches('/');
    let asks_state = "(await navigator.permissions.query({ name: 'clipboard-read' })).state";
    molly.run(1, WHERE);
    let (id, from, what) = permission(&mut molly);
    assert_eq!((&*from, &*what), (origin, &[Permission::Location][..]));
    molly.say(ToEngine::AnswerPermission { tab: 1, id, answer: PermissionAnswer::Block });
    molly.until(1, "window.where == 1");
    molly.run(1, WHERE);
    molly.until(1, "window.where == 1");
    assert!(molly.never(|m| matches!(m, ToMolly::AsksPermission { .. })));
    molly.go(1, &away);
    molly.go(1, &home);
    molly.run(1, WHERE);
    let (id, ..) = permission(&mut molly);
    molly.say(ToEngine::AnswerPermission { tab: 1, id, answer: PermissionAnswer::Dismiss });
    molly.run(1, READ);
    let (id, _, what) = permission(&mut molly);
    assert_eq!(what, [Permission::ClipboardRead]);
    molly.say(ToEngine::AnswerPermission { tab: 1, id, answer: PermissionAnswer::AllowNow });
    molly.until(1, "window.read == 'yes'");
    assert_eq!(molly.run(1, asks_state), "granted");
    molly.go(1, &away);
    molly.go(1, &home);
    assert_eq!(molly.run(1, asks_state), "prompt");
    // A question goes with its page.
    molly.run(1, WHERE);
    let (id, ..) = permission(&mut molly);
    molly.go(1, &away);
    molly.wait("the question to go", |m, _| matches!(m, ToMolly::Withdrawn { id: i, .. } if *i == id).then_some(()));
}

/// Chromium would stop asking after three.
#[test]
fn a_question_that_was_closed_often_is_still_asked() {
    let site = Server::start();
    let Some(mut molly) = molly::on_a_screen(Vec::new()) else { return };
    molly.web(1, &site.page("/", "home"));
    for _ in 0..5 {
        molly.run(1, WHERE);
        let (id, ..) = permission(&mut molly);
        molly.say(ToEngine::AnswerPermission { tab: 1, id, answer: PermissionAnswer::Dismiss });
        molly.until(1, "window.where == 1");
    }
}

#[test]
fn lasting_answers_hold_from_the_start_and_strangers_in_a_page_never_ask() {
    let site = Server::start();
    let origin = |url: String| url.trim_end_matches('/').to_string();
    let rule = |origin, allow| SiteRule { origin, permission: Permission::ClipboardRead, allow };
    let Some(mut molly) =
        molly::on_a_screen(vec![rule(origin(site.url("/")), true), rule(origin(site.other("/")), false)])
    else {
        return;
    };
    let _alone = clipboard();
    site.page("/", "x");
    molly.web(1, &site.url("/"));
    molly.say(ToEngine::Focus { tab: 1, focused: true });
    molly.run(1, READ);
    molly.until(1, "window.read == 'yes'");
    molly.go(1, &site.other("/"));
    molly.run(1, READ);
    molly.until(1, "window.read == 'NotAllowedError'");
    assert!(molly.never(|m| matches!(m, ToMolly::AsksPermission { .. })));
    let Some(mut fresh) = molly::on_a_screen(Vec::new()) else { return };
    site.page("/holds", &format!("<iframe src='{}'></iframe>", site.other("/inside")));
    site.page(
        "/inside",
        &format!("<script>{}; setInterval(() => parent.postMessage(window.where, '*'), 50)</script>", WHERE),
    );
    fresh.web(1, &site.url("/holds"));
    assert_eq!(fresh.run(1, "await new Promise(done => onmessage = e => e.data && done(e.data))"), 1);
    assert!(fresh.never(|m| matches!(m, ToMolly::AsksPermission { .. })));
}

#[test]
fn a_server_can_ask_for_a_name_and_password() {
    let (site, mut molly) = (Server::start(), start());
    let url = site.gives(
        "/",
        401,
        "WWW-Authenticate: Basic realm=\"the vault\"\r\nContent-Type: text/html",
        b"<title>in</title>",
    );
    let ask = |molly: &mut molly::Molly| {
        molly.wait("a sign-in", |m, _| match m {
            ToMolly::AsksSignIn { id, origin, realm, tries, .. } => Some((*id, origin.clone(), realm.clone(), *tries)),
            _ => None,
        })
    };
    let with = |user: &str, password: &str| Some(SignIn { user: user.into(), password: password.into() });
    molly.open(1, Source::Web(url.clone()));
    let (id, origin, realm, tries) = ask(&mut molly);
    assert_eq!((&*origin, &*realm, tries), (url.trim_end_matches('/'), "the vault", 0));
    molly.say(ToEngine::AnswerSignIn { tab: 1, id, with: with("ana", "wrong") });
    let (id, .., tries) = ask(&mut molly);
    assert_eq!(tries, 1);
    molly.say(ToEngine::AnswerSignIn { tab: 1, id, with: with("ana", "secret") });
    molly.title(1, "in");
    // A picture from another server doesn't get to ask over a page.
    let other = Server::start();
    other.gives("/pic", 401, "WWW-Authenticate: Basic realm=\"trap\"", b"");
    let page = other.page("/page", &format!("<img src='{}'><img src='{}'>", site.url("/pic"), other.other("/pic")));
    molly.open(2, Source::Web(page));
    assert!(molly.never(|m| matches!(m, ToMolly::AsksSignIn { .. })));
}

fn download(molly: &mut molly::Molly, which: &str) -> (Id, String) {
    molly.wait(which, |m, _| match m {
        ToMolly::AsksDownload { id, name, .. } => Some((*id, name.clone())),
        _ => None,
    })
}

#[test]
fn a_download_goes_where_molly_says_under_a_safe_name() {
    let (site, mut molly) = (Server::start(), start());
    let folder = molly::folder();
    site.gives(
        "/file",
        200,
        "Content-Type: application/octet-stream\r\nContent-Disposition: attachment; filename=\"../../.bashrc\"",
        b"bytes",
    );
    let page = site.page("/", "<a id=a href='/file' download>get</a>");
    molly.web(1, &page);
    molly.say(ToEngine::Focus { tab: 1, focused: true });
    molly.run(1, "a.click(), 1");
    let (id, name) = download(&mut molly, "first download");
    assert!(name.ends_with("bashrc") && !name.contains('/') && !name.starts_with('.'), "{name}");
    let to = folder.join("got.txt");
    molly.say(ToEngine::AnswerDownload { tab: 1, id, to: Some(to.clone()) });
    let ended = |molly: &mut molly::Molly, id: Id| {
        molly.wait("the download's end", |m, _| match m {
            ToMolly::Downloaded { id: i, whole, .. } if *i == id => Some(*whole),
            _ => None,
        })
    };
    assert!(ended(&mut molly, id));
    assert_eq!(std::fs::read(&to).unwrap(), b"bytes");
    // Never into the browser's own folder, whoever says so.
    let inside = molly.profile.join("got.txt");
    molly.click(1, 20.0, 18.0);
    let (id, _) = download(&mut molly, "clicked download");
    molly.say(ToEngine::AnswerDownload { tab: 1, id, to: Some(inside.clone()) });
    assert!(!ended(&mut molly, id));
    assert!(!inside.exists());
    // A tab that's only a download has nothing to show.
    molly.open(2, Source::Web(site.url("/file")));
    let (id, _) = download(&mut molly, "download of its own");
    molly.say(ToEngine::AnswerDownload { tab: 2, id, to: None });
    molly.wait("the tab to be needless", |m, _| matches!(m, ToMolly::OnlyDownloaded { tab: 2 }).then_some(()));
    let _ = std::fs::remove_dir_all(folder);
}

/// A page of 200 by 200 points, all red.
const PDF: &[u8] = b"%PDF-1.4\n1 0 obj<</Type/Catalog/Pages 2 0 R>>endobj\n2 0 obj<</Type/Pages/Kids[3 0 R]/Count 1>>endobj\n3 0 obj<</Type/Page/Parent 2 0 R/MediaBox[0 0 200 200]/Contents 4 0 R>>endobj\n4 0 obj<</Length 27>>stream\n1 0 0 rg 0 0 200 200 re f  \nendstream endobj\ntrailer<</Root 1 0 R/Size 5>>\n%%EOF";

#[test]
fn a_pdf_opens_in_the_page() {
    let (site, mut molly) = (Server::start(), start());
    molly.web(1, &site.gives("/a.pdf", 200, "Content-Type: application/pdf", PDF));
    molly.sees(1, Layer::Page, (300, 200), RED);
}

/// One red pixel.
const DOT: &str = "iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAYAAAAfFcSJAAAADUlEQVR42mP8z8DwHwAFBQIAX8jx0gAAAABJRU5ErkJggg==";

#[test]
fn a_right_click_tells_whats_there_and_its_choices_work() {
    let (site, mut molly) = (Server::start(), start());
    molly.web(1, &site.page("/", &format!("<body style='margin:0;font:20px monospace'><a href='/to' style='position:absolute;left:10px;top:10px'>link</a>
        <img src='data:image/png;base64,{DOT}' style='position:absolute;left:10px;top:100px;width:50px;height:50px'>
        <img src=\"data:image/svg+xml,<svg xmlns='http://www.w3.org/2000/svg' width='60000' height='60000'/>\" style='position:absolute;left:10px;top:250px;width:50px;height:50px'>
        <input id=i value=words style='position:absolute;left:10px;top:200px;width:100px;height:30px'>")));
    let ask = |molly: &mut molly::Molly, y: f64| {
        molly.press(1, 20.0, y, Button::Right, Held::default());
        molly.wait("a menu", |m, _| match m {
            ToMolly::AsksMenu { id, menu, .. } => Some((*id, menu.clone())),
            _ => None,
        })
    };
    let (_, menu) = ask(&mut molly, 20.0);
    assert_eq!((menu.link, menu.image, menu.editable), (Some(site.url("/to")), false, false));
    let (id, menu) = ask(&mut molly, 120.0);
    assert_eq!((menu.link, menu.image, menu.image_address), (None, true, None));
    molly.say(ToEngine::AnswerMenu { tab: 1, id, choice: Some(MenuChoice::CopyImage) });
    let copied = molly.wait("the picture", |m, bytes| matches!(m, ToMolly::CopiedPicture).then(|| molly::png(bytes)));
    assert_eq!((copied.w, copied.h, copied.at(0, 0)), (1, 1, RED));
    // It takes a hundred bytes and claims more than there's memory for.
    let (id, _) = ask(&mut molly, 270.0);
    molly.say(ToEngine::AnswerMenu { tab: 1, id, choice: Some(MenuChoice::CopyImage) });
    assert!(molly.never(|m| matches!(m, ToMolly::CopiedPicture)));
    let (id, menu) = ask(&mut molly, 215.0);
    assert!(menu.editable && menu.select_all);
    molly.say(ToEngine::AnswerMenu { tab: 1, id, choice: Some(MenuChoice::Edit(Edit::SelectAll)) });
    molly.until(1, "i.selectionEnd == 5 && i.selectionStart == 0");
    // The page is still there for the person when a menu was only closed.
    let (id, _) = ask(&mut molly, 20.0);
    molly.say(ToEngine::AnswerMenu { tab: 1, id, choice: None });
    molly.click(1, 20.0, 20.0);
    molly.loaded(1, &site.url("/to"));
}

#[test]
fn a_files_page_has_its_own_folder_and_nothing_else() {
    let (site, mut molly) = (Server::start(), start());
    let folder = molly::folder();
    let page = folder.join("page");
    std::fs::create_dir_all(page.join("in")).unwrap();
    let write = |name: &str, text: &str| std::fs::write(page.join(name), text).unwrap();
    write(
        "a b.html",
        "<title>file</title><link rel=stylesheet href='in/look.css'><body><script src='in/code.js'></script>",
    );
    write("in/look.css", "body { margin: 0; background: blue }");
    write("in/code.js", "window.ran = 1");
    write("sound.txt", "0123456789");
    write(".env", "KEY=1");
    std::fs::write(folder.join("outside.txt"), "outside").unwrap();
    #[cfg(unix)]
    std::os::unix::fs::symlink(folder.join("outside.txt"), page.join("link.txt")).unwrap();
    molly.open(1, Source::File { folder: page.clone(), name: "a b.html".into() });
    let shown = format!("{}/a%20b.html", molly::address(&page));
    molly.loaded(1, &shown);
    molly.sees(1, Layer::Page, (5, 5), BLUE);
    assert_eq!(
        molly.run(1, "[window.ran, await (await fetch('sound.txt')).text()]"),
        serde_json::json!([1, "0123456789"])
    );
    assert_eq!(
        molly.run(
            1,
            "await fetch('sound.txt', { headers: { Range: 'bytes=2-4' } }).then(async r => [r.status, await r.text()])"
        ),
        serde_json::json!([206, "234"])
    );
    for name in [
        ".env",
        "%2eenv",
        "link.txt",
        "../outside.txt",
        "%2e%2e/outside.txt",
        "..%2foutside.txt",
        "in/..%5c..%5coutside.txt",
        "in",
        "",
        "none.txt",
    ] {
        assert_eq!(
            molly.run(1, &format!("await fetch('/{name}').then(async r => r.ok && await r.text(), () => false)")),
            false,
            "{name}"
        );
    }
    assert_no_network(&mut molly, &site);
    // Where it goes stays in the folder, and is shown as its file.
    write("next.html", "<title>next</title>");
    molly.run(1, "setTimeout(() => location.href = 'next.html?a#b'), 1");
    molly.loaded(1, &format!("{}/next.html?a#b", molly::address(&page)));
    // A file that isn't there is told in words.
    molly.say(ToEngine::Open {
        tab: 2,
        source: Source::File { folder: folder.join("none"), name: "a.html".into() },
        size: molly::SIZE,
        zoom: 1.0,
        shown: true,
    });
    molly.wait("the failure", |m, _| matches!(m, ToMolly::LoadFailed { tab: 2, .. }).then_some(()));
    let _ = std::fs::remove_dir_all(folder);
}

/// Has the page in tab 1 try every way out, and looks at whether anything arrived.
fn assert_no_network(molly: &mut molly::Molly, site: &Server) {
    let there = site.url("/leak");
    let socket = there.replace("http", "ws");
    molly.run(1, &format!("(async () => {{
        const ways = [
            () => fetch({there:?}), () => fetch({there:?}, {{ mode: 'no-cors' }}), () => navigator.sendBeacon({there:?}, 'x'), () => new WebSocket({socket:?}), () => new EventSource({there:?}),
            () => new Image().src = {there:?}, () => new Audio({there:?}).play(), () => import({there:?}), () => window.open({there:?}), () => new Worker({there:?}),
            () => new FontFace('x', 'url({there})').load(), () => document.body.style.backgroundImage = 'url({there})',
            () => new Worker(URL.createObjectURL(new Blob([`fetch('{there}', {{ mode: 'no-cors' }}); importScripts('{there}')`]))),
            () => {{ const f = document.createElement('iframe'); f.src = {there:?}; document.body.append(f) }},
            () => {{ const f = document.createElement('iframe'); f.srcdoc = `<img src='{there}'>`; document.body.append(f) }},
            () => {{ const f = document.createElement('form'); f.action = {there:?}; document.body.append(f); f.submit() }},
            () => {{ const l = document.createElement('link'); l.rel = 'prefetch'; l.href = {there:?}; document.head.append(l) }},
            () => {{ const l = document.createElement('link'); l.rel = 'stylesheet'; l.href = {there:?}; document.head.append(l) }},
            () => {{ const l = document.createElement('meta'); l.httpEquiv = 'refresh'; l.content = '0;url={there}'; document.head.append(l) }},
            () => {{ const a = document.createElement('a'); a.href = {there:?}; a.download = 'x'; document.body.append(a); a.click(); a.removeAttribute('download'); a.click() }},
            () => location.href = {there:?},
        ];
        for (const way of ways) try {{ await Promise.race([way(), new Promise(done => setTimeout(done, 30))]) }} catch {{ }}
    }})(), 1"));
    std::thread::sleep(std::time::Duration::from_millis(1500));
    // Calls between pages would go past every rule for loading. A frame has them no more than its page.
    let calls = "typeof RTCPeerConnection + typeof webkitRTCPeerConnection";
    let framed = "(sandbox, page) => new Promise((yes, no) => {
        const f = document.createElement('iframe');
        if (sandbox) f.sandbox = sandbox;
        onmessage = e => yes(e.data);
        setTimeout(() => no(Error('a frame said nothing')), 9000);
        f.srcdoc = page;
        document.body.append(f);
    })";
    let page = format!("<script>parent.postMessage({calls}, '*')</script>");
    let none = "undefinedundefined";
    assert_eq!(molly.run(1, calls), none);
    assert_eq!(molly.run(1, "(() => { const f = document.createElement('iframe'); document.body.append(f); return typeof f.contentWindow.RTCPeerConnection })()"), "undefined");
    for sandbox in ["", "allow-scripts"] {
        assert_eq!(molly.run(1, &format!("await ({framed})({sandbox:?}, {page:?})")), none, "{sandbox:?}");
    }
    // Other programs on this machine may look at the server's first page.
    assert_eq!(
        site.asked().into_iter().filter(|asked| asked.contains("/leak")).collect::<Vec<_>>(),
        Vec::<String>::new()
    );
    assert!(
        molly.never(|m| matches!(
            m,
            ToMolly::OpensTab { .. } | ToMolly::AsksDownload { .. } | ToMolly::AsksDialog { .. }
        ))
    );
}

#[test]
fn a_held_page_is_what_molly_gives_and_nothing_else() {
    let (site, mut molly) = (Server::start(), start());
    let wants = |molly: &mut molly::Molly| {
        molly.wait("the wish for a page", |m, _| match m {
            ToMolly::WantsPage { tab: 1, id } => Some(*id),
            _ => None,
        })
    };
    molly.open(1, Source::Held { address: "design:7".into() });
    let id = wants(&mut molly);
    molly.say_with(
        ToEngine::HeldPage { tab: 1, id, found: true },
        b"<!doctype html><title>held</title><body style='margin:0;background:red'><script>window.ran = 1</script>",
    );
    molly.loaded(1, "design:7");
    molly.sees(1, Layer::Page, (5, 5), RED);
    assert_eq!(
        molly.run(1, "[window.ran, document.title, await fetch('/x').then(r => r.status)]"),
        serde_json::json!([1, "held", 404])
    );
    assert_no_network(&mut molly, &site);
    molly.say(ToEngine::Go { tab: 1, url: site.url("/") });
    refuses(&mut molly, "the web in a preview");
    molly.say(ToEngine::Reload { tab: 1, fresh: false });
    let id = wants(&mut molly);
    molly.say_with(ToEngine::HeldPage { tab: 1, id, found: true }, b"<!doctype html><title>held again</title>");
    molly.title(1, "held again");
    molly.say(ToEngine::Reload { tab: 1, fresh: false });
    let id = wants(&mut molly);
    molly.say(ToEngine::HeldPage { tab: 1, id, found: false });
    molly.wait("the failure", |m, _| {
        matches!(m, ToMolly::LoadFailed { tab: 1, url, .. } if url == "design:7").then_some(())
    });
}

#[test]
fn a_scripts_answer_has_its_limits() {
    let (site, mut molly) = (Server::start(), start());
    molly.web(1, &site.page("/", "<title>t</title>"));
    assert_eq!(molly.try_run(1, "function () { return this.title }").unwrap(), "t");
    assert_eq!(molly.try_run(1, "() => 'é' // the end").unwrap(), "é");
    assert_eq!(molly.try_run(1, "() => {}").unwrap(), serde_json::Value::Null);
    assert!(molly.try_run(1, "() => { throw new Error('my words') }").unwrap_err().contains("my words"));
    assert!(molly.try_run(1, "async () => { throw 'just words' }").unwrap_err().contains("just words"));
    assert!(molly.try_run(1, "this is no code").unwrap_err().contains("SyntaxError"));
    assert_eq!(molly.try_run(1, "() => 'x'.repeat(2 << 20)").unwrap_err(), "The answer is too long.");
    assert_eq!(molly.run(1, "'x'.repeat(500000).length"), 500_000);
    // The page goes before it answers.
    let id = molly.id();
    molly.say(ToEngine::Run { tab: 1, id, function: "() => new Promise(() => {})".into() });
    molly.go(1, &site.other("/"));
    assert_eq!(molly.ran(id).unwrap_err(), "The page changed.");
    let id = molly.id();
    molly.say(ToEngine::Run { tab: 1, id, function: "() => new Promise(done => setTimeout(done, 200))".into() });
    molly.say(ToEngine::Forget { id });
    assert!(molly.never(|m| matches!(m, ToMolly::Ran { .. })));
    let id = molly.id();
    molly.say(ToEngine::Run { tab: 1, id, function: "() => new Promise(() => {})".into() });
    molly.say(ToEngine::Close { tab: 1 });
    assert!(molly.ran(id).is_err());
    assert!(molly.try_run(1, "() => 1").is_err());
    molly.web(2, &site.gives("/a.pdf", 200, "Content-Type: application/pdf", PDF));
    assert_eq!(molly.try_run(2, "() => 1").unwrap_err(), "This isn't a web page.");
}

#[test]
fn a_picture_shows_the_part_asked_for_also_scrolled_zoomed_and_hidden() {
    let (site, mut molly) = (Server::start(), start());
    molly.web(1, &site.page("/", "<body style='margin:0;height:4000px;background:red'><div style='position:absolute;left:100px;top:1000px;width:100px;height:100px;background:blue'></div>
        <div style='position:absolute;left:100px;top:100px;width:100px;height:100px;background:green'></div>"));
    let whole = molly.picture(1, None, 1.0).unwrap();
    assert_eq!((whole.w, whole.h, whole.at(150, 150), whole.at(250, 150)), (400, 300, GREEN, RED));
    let part = Rect { x: 90.0, y: 90.0, w: 50.0, h: 40.0 };
    let twice = molly.picture(1, Some(part), 2.0).unwrap();
    assert_eq!((twice.w, twice.h, twice.at(10, 10), twice.at(24, 24)), (100, 80, RED, GREEN));
    molly.run(1, "scrollTo(0, 950), 1");
    let scrolled = molly.picture(1, Some(Rect { x: 100.0, y: 50.0, w: 50.0, h: 50.0 }), 1.0).unwrap();
    assert_eq!((scrolled.w, scrolled.at(1, 1)), (50, BLUE));
    molly.say(ToEngine::Zoom { tab: 1, factor: 2.0 });
    molly.until(1, "innerWidth == 200");
    molly.run(1, "scrollTo(0, 950), 1");
    let zoomed = molly.picture(1, Some(Rect { x: 200.0, y: 100.0, w: 50.0, h: 50.0 }), 1.0).unwrap();
    assert_eq!((zoomed.w, zoomed.h, zoomed.at(2, 2)), (50, 50, BLUE));
    let above = molly.picture(1, Some(Rect { x: 200.0, y: 90.0, w: 50.0, h: 50.0 }), 1.0).unwrap();
    assert_eq!((above.at(5, 5), above.at(5, 15)), (RED, BLUE));
    molly.say(ToEngine::Zoom { tab: 1, factor: 1.0 });
    molly.say(ToEngine::Resize { tab: 1, size: Size { w: 300, h: 200, scale: 2.0 } });
    molly.until(1, "innerWidth == 300 && devicePixelRatio == 2");
    molly.run(1, "scrollTo(0, 0), 1");
    let fine = molly.picture(1, Some(part), 2.0).unwrap();
    assert_eq!((fine.w, fine.h, fine.at(10, 10), fine.at(24, 24)), (100, 80, RED, GREEN));
    molly.say(ToEngine::Show { tab: 1, shown: false });
    assert_eq!(molly.picture(1, None, 1.0).unwrap().at(150, 150), GREEN);
    for (part, scale) in [
        (Rect { w: 0.0, ..part }, 1.0),
        (Rect { x: f64::MAX, ..part }, 0.0),
        (Rect { w: 8000.0, h: 8000.0, ..part }, 2.0),
    ] {
        assert!(molly.picture(1, Some(part), scale).is_err());
    }
}

#[test]
fn searching_counts_and_moves() {
    let (site, mut molly) = (Server::start(), start());
    molly.web(1, &site.page("/", "<p>one two one two one</p>"));
    let find = |molly: &mut molly::Molly, text: &str, forward, again, expected: (u32, u32)| {
        molly.say(ToEngine::Find { tab: 1, text: text.into(), forward, again });
        molly.wait(&format!("{expected:?} of {text}"), |m, _| {
            matches!(m, ToMolly::Found { current, total, .. } if (*current, *total) == expected).then_some(())
        });
    };
    find(&mut molly, "one", true, false, (1, 3));
    find(&mut molly, "one", true, true, (2, 3));
    find(&mut molly, "one", false, true, (1, 3));
    find(&mut molly, "none", true, false, (0, 0));
    molly.say(ToEngine::StopFind { tab: 1 });
}

#[test]
fn a_frozen_page_stands_still_but_still_answers() {
    let (site, mut molly) = (Server::start(), start());
    molly.web(1, &site.page("/", "<script>window.n = 0; setInterval(() => n++, 10)</script>"));
    molly.until(1, "n > 3");
    molly.say(ToEngine::Show { tab: 1, shown: false });
    molly.say(ToEngine::Freeze { tab: 1, frozen: true });
    std::thread::sleep(std::time::Duration::from_millis(300));
    let before = molly.run(1, "n").as_u64().unwrap();
    std::thread::sleep(std::time::Duration::from_millis(1000));
    let after = molly.run(1, "n").as_u64().unwrap();
    assert!(after - before < 20, "it went on from {before} to {after}");
    molly.say(ToEngine::Show { tab: 1, shown: true });
    molly.say(ToEngine::Freeze { tab: 1, frozen: false });
    molly.until(1, &format!("n > {}", after + 20));
}

#[test]
fn a_page_that_crashes_is_told_and_opens_again() {
    let (site, mut molly) = (Server::start(), start());
    let url = site.page("/", "<title>alive</title><p>alive");
    molly.web(1, &url);
    let id = molly.id();
    molly.say(ToEngine::Run { tab: 1, id, function: "() => new Promise(() => {})".into() });
    std::thread::sleep(std::time::Duration::from_millis(200));
    for page in molly::pages(molly.engine.id()) {
        molly::end(page);
    }
    molly.wait("the crash", |m, _| matches!(m, ToMolly::Crashed { tab: 1 }).then_some(()));
    assert!(molly.ran(id).is_err());
    molly.drain();
    molly.say(ToEngine::Reload { tab: 1, fresh: false });
    molly.loaded(1, &url);
    assert_eq!(molly.run(1, "document.title"), "alive");
}

/// Where Molly and Chromium share a clipboard, what's copied keeps its look.
#[test]
fn copied_words_keep_their_look() {
    let _alone = clipboard();
    let Some(mut molly) = molly::on_a_screen(Vec::new()) else { return };
    let site = Server::start();
    molly.web(1, &site.page("/", "<p id=from>some <b>bold</b> words</p><div id=to contenteditable>x</div>"));
    molly.say(ToEngine::Focus { tab: 1, focused: true });
    molly.run(1, "getSelection().selectAllChildren(document.getElementById('from')), 1");
    molly.say(ToEngine::Edit { tab: 1, edit: Edit::Copy });
    std::thread::sleep(std::time::Duration::from_millis(500));
    molly.run(
        1,
        "document.getElementById('to').focus(), getSelection().selectAllChildren(document.getElementById('to')), 1",
    );
    molly.say(ToEngine::Edit { tab: 1, edit: Edit::Paste });
    molly.until(1, "/bold/.test(document.getElementById('to').textContent)");
    assert!(molly.run(1, "document.getElementById('to').innerHTML").as_str().unwrap().contains("<b"));
}

#[test]
fn a_page_that_floods_the_engine_with_titles_is_ended() {
    let (site, mut molly) = (Server::start(), start());
    molly.web(2, &site.other("/"));
    molly.web(1, &site.page("/", "<script>const c = new MessageChannel; let n = 0; c.port1.onmessage = () => { for (let i = 0; i < 500; i++) document.title = n++; c.port2.postMessage(0) }; onclick = () => c.port2.postMessage(0)</script>"));
    assert_eq!(molly.run(1, "typeof RTCPeerConnection"), "function");
    molly.click(1, 50.0, 50.0);
    molly.wait("the end of it", |m, _| matches!(m, ToMolly::Crashed { tab: 1 }).then_some(()));
    assert_eq!(molly.run(2, "1 + 1"), 2);
}

#[test]
fn an_endless_loop_holds_up_no_other_page_and_can_be_left() {
    let (site, mut molly) = (Server::start(), start());
    let url = site.page("/", "<title>fine</title><body style='margin:0'><p style='height:200px'>text");
    molly.web(1, &url);
    molly.web(2, &site.other("/"));
    let id = molly.id();
    molly.say(ToEngine::Run { tab: 1, id, function: "() => { for (;;); }".into() });
    std::thread::sleep(std::time::Duration::from_millis(300));
    assert_eq!(molly.run(2, "1 + 1"), 2);
    molly.click(1, 50.0, 50.0);
    molly.go(1, &url);
    assert_eq!(molly.run(1, "document.title"), "fine");
    molly.run(1, "setTimeout(() => { for (;;); }), 1");
    molly.say(ToEngine::Close { tab: 1 });
    assert_eq!(molly.run(2, "1 + 1"), 2);
}

#[test]
fn cookies_outlast_the_engine_but_a_previews_dont_exist() {
    let site = Server::start();
    let url = site.gives("/", 200, "Content-Type: text/html\r\nSet-Cookie: kept=1; Max-Age=9999", b"x");
    let profile = molly::folder();
    let mut molly = molly::begin(&profile);
    molly.hello(Vec::new());
    molly.web(1, &url);
    molly.say(ToEngine::Quit);
    assert!(molly.left(std::time::Duration::from_secs(10)).unwrap().success());
    molly.profile = "/nowhere".into();
    drop(molly);
    let mut molly = molly::begin(&profile);
    molly.hello(Vec::new());
    molly.web(1, &url);
    assert_eq!(molly.run(1, "document.cookie"), "kept=1");
}

#[test]
fn the_engine_goes_when_molly_does() {
    let (site, mut molly) = (Server::start(), start());
    molly.web(1, &site.page("/", "x"));
    let pages = molly::pages(molly.engine.id());
    assert!(!pages.is_empty());
    drop(molly.channel.take());
    assert!(molly.left(std::time::Duration::from_secs(10)).unwrap().success());
    std::thread::sleep(std::time::Duration::from_millis(500));
    assert!(!pages.into_iter().any(molly::runs));
}

#[test]
fn a_second_engine_on_one_profile_works_beside_the_first() {
    let site = Server::start();
    let url = site.page("/", "<title>there</title>");
    let mut first = start();
    first.web(1, &url);
    let mut second = molly::begin(&first.profile);
    second.hello(Vec::new());
    second.web(1, &url);
    first.go(1, &site.other("/"));
    assert_eq!(first.run(1, "document.title"), "there");
    drop(second.channel.take());
    assert!(second.left(std::time::Duration::from_secs(10)).unwrap().success());
    second.profile = "/nowhere".into();
}

#[test]
fn nonsense_on_the_channel_is_passed_over() {
    use std::io::Write;
    let (site, mut molly) = (Server::start(), start());
    let send = |molly: &mut molly::Molly, message: &[u8], length: u32, bytes: u32| {
        let channel = molly.channel.as_mut().unwrap();
        channel.write_all(&length.to_le_bytes()).unwrap();
        channel.write_all(&bytes.to_le_bytes()).unwrap();
        channel.write_all(message).unwrap();
    };
    send(&mut molly, b"no json", 7, 0);
    send(&mut molly, br#"{"Unknown":{"tab":1}}"#, 21, 0);
    send(&mut molly, &vec![b'['; 3 << 20], 3 << 20, 0);
    send(&mut molly, &vec![b'['; 1 << 20], 1 << 20, 0);
    for tab in [0, 99, u64::MAX] {
        for message in [ToEngine::Back { tab }, ToEngine::Zoom { tab, factor: f64::NAN }, ToEngine::Close { tab }] {
            molly.say(message);
        }
    }
    molly.web(1, &site.page("/", "<title>still here</title>"));
    molly.say(ToEngine::Zoom { tab: 1, factor: -1e300 });
    molly.say(ToEngine::Resize { tab: 1, size: Size { w: u32::MAX, h: 0, scale: 1e300 } });
    molly.say(ToEngine::Pointer {
        tab: 1,
        x: f64::INFINITY,
        y: -1e300,
        what: Pointer::Wheel { dx: 1e300, dy: 0.0 },
        held: Held::default(),
    });
    molly.say(ToEngine::AnswerDialog { tab: 1, id: 7, answer: DialogAnswer::NoMore });
    assert_eq!(molly.run(1, "document.title"), "still here");
    // A length with nothing behind it is the end, and takes no memory.
    molly.channel.take().unwrap().write_all(&[0xff; 8]).unwrap();
    assert!(molly.left(std::time::Duration::from_secs(10)).unwrap().success());
}

#[test]
fn another_mollys_engine_goes_at_once() {
    let mut molly = molly::begin(&molly::folder());
    molly.say(ToEngine::Hello {
        revision: browser_shared::ENGINE_REVISION + 1,
        dark: false,
        rate: 60,
        sites: Vec::new(),
        frames: Frames::Bytes,
    });
    molly.wait("its revision", |m, _| matches!(m, ToMolly::Hello { .. }).then_some(()));
    assert!(molly.left(std::time::Duration::from_secs(10)).unwrap().success());
}
