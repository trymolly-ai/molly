//! Runs a board's designs (`src/design`) in the real engine without a window, and checks what they
//! promise: nothing gets out, picks and words come back, a page that hangs is ended.
//! Everything it keeps goes in the folder it's given; the engine is the one in
//! `MOLLY_BROWSER_ENGINE_APP`.
//! ```sh
//! RUNE_DIRS_ROOT="$d/dirs" MOLLY_BROWSER_ENGINE_APP=… cargo run -p browser-pane --features engine --example designs -- "$d" check
//! …  designs -- "$d" picture page.html 1280 800 page.png
//! ```

use std::io::Read as _;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::time::{Duration, Instant};

use browser_pane::{BrowserHost, EngineStatus};
use rune::{Key, KeyEvent, Mods, PointerButton, WheelEvent};
use serde_json::{Value, json};

#[allow(dead_code, unused_imports)]
#[path = "../../../src/design/mod.rs"]
mod design;

// What `src/design` knows of the app around it.
mod store {
    pub const APP_ID: &str = "molly-designs-example";
}
mod board {
    pub type BoardKey = Option<usize>;
    pub mod model {
        pub type CardId = u32;
    }
    pub mod input {
        pub fn leave_design(_: &mut crate::state::Molly, _: super::BoardKey, _: &mut rune::Tx) {}
    }
    pub mod design {
        pub fn first_key(_: &crate::state::Molly, _: super::BoardKey) -> &'static str { "" }
        pub fn rearrange(_: &mut crate::state::Molly, _: super::BoardKey, _: crate::design::live::Part) {}
    }
}
mod state {
    pub struct Browser { pub host: browser_pane::BrowserHost }
    pub struct Molly { pub designs: crate::design::Designs, pub browser: Browser }
}

use design::live::{Event, Inside, Picked, Pointer, Shown, Taken};
use design::{At, PageId};
use state::Molly;

const UI: f32 = 2.0;
/// Set by a frame or a message from the engine.
static NEWS: AtomicBool = AtomicBool::new(false);

struct Bench { app: Molly, shown: Vec<Shown>, events: Vec<Event>, failed: usize, dir: PathBuf, turns: usize }

fn at(id: u32) -> At { (Some(1), id) }

impl Bench {
    fn new(dir: &Path) -> Bench {
        let mut host = BrowserHost::with_socket(dir.join("x.sock"));
        host.set_profile_dir(dir.join("profile"));
        host.set_keep_engine(true);
        host.set_waker(Arc::new(|| NEWS.store(true, Ordering::Relaxed)));
        // What an earlier run kept has its pictures already.
        std::fs::remove_dir_all(dir.join("pages")).ok();
        let mut designs = design::Designs { store: design::store::Store::at(dir.join("pages")), ..Default::default() };
        designs.live.set_outline("rgb(0 110 255)".into());
        Bench { app: Molly { designs, browser: state::Browser { host } }, shown: Vec::new(), events: Vec::new(), failed: 0, dir: dir.into(), turns: 0 }
    }

    fn check(&mut self, ok: bool, what: &str) {
        println!("{} {what}", if ok { "ok  " } else { "FAIL" });
        if !ok { self.failed += 1; }
    }

    fn keep(&mut self, html: &str) -> PageId { self.app.designs.store.keep(html).expect("a page to keep") }

    fn show(&mut self, id: u32, page: &PageId, size: [f32; 2], zoom: f32) {
        self.shown.retain(|s| s.at != at(id));
        self.shown.push(Shown { at: at(id), page: page.clone(), size, zoom, inside: None });
    }

    fn inside(&mut self, id: u32, inside: Option<Inside>) {
        for s in self.shown.iter_mut().filter(|s| s.at == at(id)) { s.inside = inside; }
    }

    /// One turn of the app: what `Browser::step`, the board's build and `poll_designs` do.
    fn turn(&mut self) -> Option<Duration> {
        let Molly { designs, browser } = &mut self.app;
        browser.host.poll();
        designs.live.begin();
        for s in &self.shown { designs.live.show(s.clone()); }
        let out = designs.live.step(&mut browser.host, &designs.store, true, UI);
        browser.host.set_visible_tabs(&designs.live.visible());
        for event in &out.events {
            if let Event::Pictured { page, size, png } = event { designs.store.keep_picture(page, *size, png); }
        }
        self.events.extend(out.events);
        out.wake
    }

    /// Runs until `done`, as the app would: it sleeps until there's news or a deadline.
    fn until(&mut self, most: f32, mut done: impl FnMut(&mut Bench) -> bool) -> Option<Duration> {
        let start = Instant::now();
        loop {
            let asked = self.turn().unwrap_or(Duration::from_secs(9));
            // The app would sleep on; a check wants to look now and then.
            let wake = asked.min(Duration::from_millis(250));
            if done(self) { return Some(start.elapsed()); }
            if start.elapsed().as_secs_f32() > most { return None; }
            let till = Instant::now() + wake;
            let mut news = false;
            while !news && Instant::now() < till { std::thread::sleep(Duration::from_millis(1)); news = NEWS.swap(false, Ordering::Relaxed); }
            self.turns += usize::from(news || wake == asked);
        }
    }

    fn rest(&mut self, secs: f32) { self.until(secs, |_| false); }

    fn drawn(&self, id: u32) -> bool { self.app.designs.live.draw(&self.app.browser.host, at(id), [100.0, 100.0]).is_some() }

    fn event<T>(&mut self, most: f32, mut find: impl FnMut(&Event) -> Option<T>) -> Option<T> {
        let mut found = None;
        self.until(most, |b| { found = b.events.iter().find_map(&mut find); found.is_some() });
        found
    }

    /// Asks a page directly, as nothing in the app does.
    fn ask(&mut self, tab: u64, js: &str) -> Value {
        let params = json!({ "expression": js, "returnByValue": true, "awaitPromise": true });
        let Ok(req) = self.app.browser.host.send_cdp(tab, "Runtime.evaluate", params, None) else { return Value::Null };
        let mut reply = None;
        self.until(3.0, |b| { reply = b.app.browser.host.take_cdp_response(req); reply.is_some() });
        reply.and_then(Result::ok).map_or(Value::Null, |r| r["result"]["value"].clone())
    }

    fn tab(&self) -> u64 { self.app.designs.live.visible().last().copied().unwrap_or(0) }

    fn press(&mut self, id: u32, p: [f32; 2], clicks: u32) {
        let Molly { designs, browser } = &mut self.app;
        for to in [Pointer::Move, Pointer::Button { button: PointerButton::Primary, up: false, clicks }, Pointer::Button { button: PointerButton::Primary, up: true, clicks }] {
            designs.live.pointer(&mut browser.host, at(id), to, p, Mods::default());
        }
    }

    fn key(&mut self, id: u32, key: Key, mods: Mods) -> Taken {
        let Molly { designs, browser } = &mut self.app;
        let ev = KeyEvent { key, mods };
        let taken = designs.live.key(&mut browser.host, at(id), &ev, true);
        designs.live.key(&mut browser.host, at(id), &ev, false);
        taken
    }

    fn write(&mut self, id: u32, text: &str) { for c in text.chars() { self.key(id, Key::Text(c.to_string()), Mods::default()); } }

    fn clear(&mut self) {
        self.shown.clear();
        self.events.clear();
        // Everything goes, so what's next starts from nothing.
        self.app.designs.live = Default::default();
        let tabs: Vec<u64> = self.app.browser.host.tabs().iter().map(|t| t.id).collect();
        for tab in tabs { self.app.browser.host.close_tab(tab); }
        self.rest(0.6);
    }
}

/// The engine's processes: what each is, and how much memory is only its own, in MB.
fn processes() -> Vec<(u32, String, f64)> {
    let app = std::env::var("MOLLY_BROWSER_ENGINE_APP").unwrap_or_default();
    let ps = std::process::Command::new("ps").args(["-axww", "-o", "pid=,rss=,command="]).output().map(|o| String::from_utf8_lossy(&o.stdout).into_owned()).unwrap_or_default();
    ps.lines().filter(|l| l.contains(&app)).filter_map(|l| {
        let mut words = l.split_whitespace();
        let (pid, rss) = (words.next()?.parse().ok()?, words.next()?.parse::<f64>().ok()? / 1024.0);
        let kind = l.split("--type=").nth(1).map_or("browser", |t| t.split_whitespace().next().unwrap_or("?"));
        Some((pid, kind.to_owned(), rss))
    }).collect()
}

fn renderers() -> Vec<(u32, String, f64)> { processes().into_iter().filter(|p| p.1 == "renderer").collect() }

/// Memory that's only this process's own, as Activity Monitor counts it.
fn footprint(pid: u32) -> Option<String> {
    let out = std::process::Command::new("/usr/bin/footprint").args(["-p", &pid.to_string()]).output().ok()?;
    String::from_utf8_lossy(&out.stdout).lines().find(|l| l.contains("Footprint:")).map(|l| l.split("Footprint:").nth(1).unwrap_or("").trim().split("  ").next().unwrap_or("").to_owned())
}

const PAGE: &str = r#"<!doctype html>
<html lang="en"><head><title>Tides</title><style>
:root { --accent: rgb(0, 90, 200); }
body { margin: 0; font: 16px/1.4 system-ui; background: white; }
h1 { position: absolute; left: 100px; top: 60px; margin: 0; width: 500px; height: 60px; font-size: 40px; color: var(--accent); }
p { position: absolute; left: 100px; top: 160px; width: 400px; margin: 0; }
button { position: absolute; left: 100px; top: 260px; width: 200px; height: 40px; }
input { position: absolute; left: 100px; top: 340px; width: 200px; height: 30px; }
div { position: absolute; top: 3000px; height: 1px; width: 1px; }
</style></head><body>
<h1>High water at noon</h1>
<p>Mixed <b>words</b> here.</p>
<button onclick="this.dataset.pressed = 1">Plan a trip</button>
<input>
<div></div>
<script>window.frames_ = 0; (function tick() { frames_++; requestAnimationFrame(tick) })()</script>
</body></html>"#;

fn check(b: &mut Bench) {
    let start = Instant::now();
    let page = b.keep(PAGE);
    b.show(1, &page, [1280.0, 800.0], 0.5);
    let cold = b.until(60.0, |b| b.drawn(1));
    println!("     engine and first page: {:?}, status {:?}", start.elapsed(), b.app.browser.host.status());
    b.check(cold.is_some(), "a page loads and draws");
    if cold.is_none() { return; }

    println!("\n# Pictures and sharpness");
    let png = b.event(8.0, |e| match e { Event::Pictured { png, size, .. } => Some((png.clone(), *size)), _ => None });
    let size = png.as_ref().map(|(png, _)| [16, 20].map(|i| u32::from_be_bytes(png[i..i + 4].try_into().unwrap())));
    b.check(size == Some([2560, 1600]), &format!("its picture is twice its size: {size:?}"));
    if let Some((png, _)) = &png { std::fs::write(b.dir.join("page.png"), png).ok(); }
    for zoom in [0.5, 1.0, 2.0] {
        b.show(1, &page, [1280.0, 800.0], zoom);
        // 8 MP at most.
        let k = (zoom * UI).min((8e6_f32 / (1280.0 * 800.0)).sqrt()).max(1.0);
        let want = ((1280.0 * k).ceil() as u32, (800.0 * k).ceil() as u32);
        let took = b.until(3.0, |b| b.app.browser.host.tab(b.tab()).and_then(|t| t.drawn_px()) == Some(want));
        b.check(took.is_some(), &format!("at zoom {zoom} it's drawn {want:?} px, {took:?} after"));
    }
    b.rest(0.5);
    let again = b.events.iter().filter(|e| matches!(e, Event::Pictured { .. })).count();
    b.check(again == 1, &format!("one picture of it, not {again}"));

    println!("\n# Editing");
    b.show(1, &page, [1280.0, 800.0], 1.0);
    b.inside(1, Some(Inside::Edit));
    b.app.designs.live.focus(&mut b.app.browser.host, at(1));
    b.rest(0.5);
    b.press(1, [200.0, 80.0], 1);
    let pick = |e: &Event| match e { Event::Picked { picked, .. } => Some(picked.clone()), _ => None };
    let picked: Option<Box<Picked>> = b.event(3.0, pick).flatten();
    println!("     {picked:?}");
    let n = design::source::marked(PAGE).split("<h1 data-m=\"").nth(1).and_then(|t| t.split('"').next()).and_then(|t| t.parse().ok());
    b.check(picked.as_ref().is_some_and(|p| p.n == n && p.tag == "h1" && p.text == "High water at noon" && p.rect == [100.0, 60.0, 500.0, 60.0]), "a press picks the heading");
    b.check(picked.is_some_and(|p| p.look.words && p.look.font == 40.0 && p.look.color == "rgb(0, 90, 200)"), "with how it looks");
    b.events.clear();
    b.press(1, [200.0, 280.0], 1);
    b.event(2.0, pick);
    let tab = b.tab();
    let pressed = b.ask(tab, "document.querySelector('button').dataset.pressed ?? 'no'");
    b.check(pressed == "no", "a button that's picked isn't pressed");
    b.events.clear();
    let wheel = |dy: f32| { let mut e = WheelEvent::default(); (e.dy, e.x, e.y, e.precise) = (dy, 200.0, 200.0, true); e };
    b.app.designs.live.wheel(&mut b.app.browser.host, at(1), &wheel(-120.0));
    let moved = b.until(2.0, |b| b.app.designs.live.picked(at(1)).is_some_and(|p| p.rect[1] < 200.0));
    b.check(moved.is_some(), "what's picked follows a scroll");
    b.app.designs.live.wheel(&mut b.app.browser.host, at(1), &wheel(400.0));
    b.until(2.0, |b| b.app.designs.live.picked(at(1)).is_some_and(|p| p.rect[1] == 260.0));
    b.press(1, [900.0, 600.0], 1);
    let none = b.event(2.0, pick);
    b.check(none == Some(None), "a press on nothing lets go of it");
    b.events.clear();

    // Words in place.
    b.press(1, [200.0, 80.0], 1);
    b.press(1, [200.0, 80.0], 2);
    let typing = b.until(2.0, |b| b.app.designs.live.typing(at(1)));
    b.check(typing.is_some(), "two presses on words begin to change them");
    b.write(1, "Low water");
    b.key(1, Key::Enter, Mods { shift: true, ..Mods::default() });
    b.write(1, "at six");
    b.rest(0.2);
    shoot(b, "editing.png");
    b.key(1, Key::Enter, Mods::default());
    let typed = b.event(2.0, |e| match e { Event::Typed { n, was, text, .. } => Some((*n, was.clone(), text.clone())), _ => None });
    println!("     {typed:?}");
    b.check(typed == Some((n.unwrap_or(0), "High water at noon".into(), "Low water\nat six".into())), "Enter keeps them");
    let new = PAGE.replace("High water at noon", "Low water<br>at six");
    let page = b.keep(&new);
    b.app.designs.live.became(at(1), page.clone());
    let before = b.tab();
    b.show(1, &page, [1280.0, 800.0], 1.0);
    b.inside(1, Some(Inside::Edit));
    b.rest(0.5);
    b.check(b.tab() == before, "the page that already looks so isn't loaded again");
    b.events.clear();
    b.press(1, [200.0, 280.0], 1);
    let button = b.event(2.0, pick).flatten().and_then(|p| p.n);
    let n = design::source::marked(&new).split("<button data-m=\"").nth(1).and_then(|t| t.split('"').next()).and_then(|t| t.parse().ok());
    b.check(button.is_some() && button == n, &format!("what's after a new line break is numbered as in the new source: {button:?}"));
    b.press(1, [120.0, 80.0], 1);
    b.press(1, [120.0, 80.0], 2);
    b.until(2.0, |b| b.app.designs.live.typing(at(1)));
    b.write(1, "Nothing");
    b.key(1, Key::Escape, Mods::default());
    b.until(2.0, |b| !b.app.designs.live.typing(at(1)));
    let left = b.ask(before, "document.querySelector('h1').innerText");
    b.check(left == "Low water\nat six", &format!("Escape puts them back: {left}"));
    let taken = [b.key(1, Key::Escape, Mods::default()), b.key(1, Key::Command('k'), Mods { cmd: true, ..Mods::default() })];
    b.check(taken == [Taken::Leave, Taken::No], "Escape again leaves, and the app keeps its chords");
    let taken = b.event(6.0, |e| match e { Event::Pictured { page: p, png, .. } if *p == page => Some(png.clone()), _ => None });
    b.check(taken.is_some(), "the changed page gets its picture");
    if let Some(png) = taken { std::fs::write(b.dir.join("became.png"), png).ok(); }

    println!("\n# Tuning");
    b.app.designs.live.set_token(&mut b.app.browser.host, at(1), "--accent", "rgb(200, 30, 60)");
    let ink = b.ask(before, "getComputedStyle(document.querySelector('h1')).color");
    b.check(ink == "rgb(200, 30, 60)", "a variable changes the page at once");
    let h1 = design::source::marked(&new).split("<h1 data-m=\"").nth(1).and_then(|t| t.split('"').next()).and_then(|t| t.parse().ok()).unwrap_or(0);
    b.app.designs.live.set_style(&mut b.app.browser.host, at(1), h1, "font-size", Some("22px"));
    let font = b.ask(before, "getComputedStyle(document.querySelector('h1')).fontSize");
    b.app.designs.live.set_style(&mut b.app.browser.host, at(1), h1, "font-size", None);
    let back = b.ask(before, "getComputedStyle(document.querySelector('h1')).fontSize");
    b.check(font == "22px" && back == "40px", &format!("so does an element's style, and it goes back: {font} {back}"));

    println!("\n# Trying");
    b.inside(1, Some(Inside::Try));
    b.rest(0.3);
    b.press(1, [200.0, 280.0], 1);
    b.rest(0.2);
    let pressed = b.ask(before, "document.querySelector('button').dataset.pressed ?? 'no'");
    b.check(pressed == "1", "a button works");
    b.press(1, [150.0, 355.0], 1);
    b.until(2.0, |b| b.app.designs.live.typing(at(1)));
    b.write(1, "Harbour");
    b.rest(0.2);
    let value = b.ask(before, "document.querySelector('input').value");
    b.check(value == "Harbour", &format!("so does a field: {value}"));

    println!("\n# A page that changes");
    b.app.designs.live.blur(&mut b.app.browser.host, at(1));
    b.inside(1, None);
    b.app.designs.live.wheel(&mut b.app.browser.host, at(1), &wheel(-500.0));
    b.rest(0.6);
    let y = b.ask(before, "scrollY");
    let next = b.keep(&PAGE.replace("noon", "midnight"));
    b.show(1, &next, [1280.0, 800.0], 1.0);
    let mut gaps = 0;
    let took = b.until(6.0, |b| { if !b.drawn(1) { gaps += 1; } b.app.browser.host.tab(before).is_none() });
    b.check(took.is_some() && gaps == 0, &format!("the page before stands until the new one is in, {took:?}"));
    let tab = b.tab();
    let now = b.ask(tab, "scrollY");
    b.check(y == now && y.as_f64().unwrap_or(0.0) > 100.0, &format!("where it was scrolled stays: {y} {now}"));

    println!("\n# A sample");
    b.clear();
    let page = b.keep(&sample("fathom.html"));
    b.show(1, &page, [1280.0, 800.0], 1.0);
    b.inside(1, Some(Inside::Edit));
    b.until(6.0, |b| b.drawn(1));
    b.rest(0.5);
    b.press(1, [640.0, 220.0], 1);
    let picked: Option<Box<Picked>> = b.event(3.0, pick).flatten();
    b.check(picked.as_ref().is_some_and(|p| p.text == "The beach is yours until 2:40" && p.look.words && p.n.is_some()), &format!("its headline can be changed: {:?}", picked.map(|p| p.text)));
    b.press(1, [640.0, 500.0], 1);
    b.rest(0.6);
    let tab = b.tab();
    let edit = b.ask(tab, "scrollY");
    b.inside(1, Some(Inside::Try));
    b.rest(0.3);
    b.press(1, [640.0, 500.0], 1);
    b.rest(1.2);
    let tried = b.ask(tab, "scrollY");
    b.check(edit == 0 && tried.as_f64().unwrap_or(0.0) > 100.0, &format!("its button goes nowhere in Edit and down the page in Try: {edit} {tried}"));
    let wide = b.ask(tab, "innerWidth - document.documentElement.clientWidth");
    b.check(wide == 0, "no scroll bar takes from its width");
}

fn sample(name: &str) -> String {
    std::fs::read_to_string(Path::new(env!("CARGO_MANIFEST_DIR")).join("../../src/design/samples").join(name)).expect("a sample")
}

/// Keeps what the tab shows now.
fn shoot(b: &mut Bench, name: &str) {
    let tab = b.tab();
    let Ok(req) = b.app.browser.host.send_cdp(tab, "Page.captureScreenshot", json!({ "format": "png" }), None) else { return };
    let mut reply = None;
    b.until(4.0, |b| { reply = b.app.browser.host.take_cdp_response(req); reply.is_some() });
    let png = reply.and_then(Result::ok).and_then(|r| base64::Engine::decode(&base64::engine::general_purpose::STANDARD, r["data"].as_str()?).ok());
    if let Some(png) = png { std::fs::write(b.dir.join(name), png).ok(); }
}

/// A server that only counts who comes.
fn trap() -> (u16, Arc<AtomicUsize>) {
    let listener = std::net::TcpListener::bind("127.0.0.1:0").expect("a port");
    let (port, came) = (listener.local_addr().expect("its address").port(), Arc::new(AtomicUsize::new(0)));
    let count = came.clone();
    let udp = std::net::UdpSocket::bind(("127.0.0.1", port)).expect("its port for datagrams");
    std::thread::spawn({ let count = came.clone(); move || while udp.recv(&mut [0; 200]).is_ok() { count.fetch_add(1, Ordering::Relaxed); println!("     !! a datagram came"); } });
    std::thread::spawn(move || for stream in listener.incoming().flatten() {
        count.fetch_add(1, Ordering::Relaxed);
        let mut first = [0; 200];
        let n = (&stream).read(&mut first).unwrap_or(0);
        println!("     !! came: {}", String::from_utf8_lossy(&first[..n]).lines().next().unwrap_or(""));
    });
    (port, came)
}

fn walls(b: &mut Bench) {
    println!("\n# Nothing gets out");
    let (port, came) = trap();
    let page = b.keep(&r#"<!doctype html><title>Out</title>
<link rel="preconnect" href="http://127.0.0.1:PORT"><link rel="dns-prefetch" href="http://127.0.0.1:PORT"><link rel="prefetch" href="http://127.0.0.1:PORT/pre">
<link rel="stylesheet" href="http://127.0.0.1:PORT/a.css"><img src="http://127.0.0.1:PORT/a.png"><img src="picture.png"><iframe src="http://127.0.0.1:PORT/frame"></iframe>
<video src="http://127.0.0.1:PORT/v.mp4" autoplay></video><a id="a" href="http://127.0.0.1:PORT/link" ping="http://127.0.0.1:PORT/ping">Out</a>
<form id="f" action="http://127.0.0.1:PORT/form" method="post"><input name="x" value="1"></form><p id="said">.</p>
<script>
const url = 'http://127.0.0.1:PORT/', out = (what, f) => { try { const r = f(); r?.catch?.(() => {}) } catch {} }
out('fetch', () => fetch(url + 'fetch', { mode: 'no-cors' })); out('beacon', () => navigator.sendBeacon(url + 'beacon', 'x'))
out('ws', () => new WebSocket('ws://127.0.0.1:PORT/ws')); out('es', () => new EventSource(url + 'es')); out('xhr', () => { const x = new XMLHttpRequest(); x.open('GET', url + 'xhr'); x.send() })
out('worker', () => new Worker(URL.createObjectURL(new Blob([`fetch('${url}worker')`])))); out('rtc', () => { const p = new RTCPeerConnection({ iceServers: [{ urls: 'stun:127.0.0.1:PORT' }] }); p.createDataChannel('x'); return p.createOffer().then((o) => p.setLocalDescription(o)) })
out('open', () => window.open(url + 'open')); out('import', () => import(url + 'mod.js')); out('file', () => fetch('file:///etc/hosts')); out('eval', () => eval('1'))
setTimeout(() => { document.getElementById('f').submit(); document.getElementById('a').click() }, 100)
setTimeout(() => { location.href = url + 'location' }, 1500)
</script>"#.replace("PORT", &port.to_string()));
    b.show(1, &page, [800.0, 600.0], 1.0);
    let lines = b.event(12.0, |e| match e { Event::Trouble { lines, .. } => Some(lines.clone()), _ => None });
    println!("     {lines:#?}");
    b.check(lines.as_ref().is_some_and(|l| !l.is_empty() && l.len() <= 5), "what was refused is told in a few lines");
    b.rest(3.0);
    let (still, tabs) = (b.drawn(1), b.app.browser.host.tabs().len());
    b.check(came.load(Ordering::Relaxed) == 0, &format!("{} requests reached the server", came.load(Ordering::Relaxed)));
    b.check(still && tabs == 1, &format!("the page still stands, and opened no other ({tabs} tabs)"));
    b.clear();
}

fn hangs(b: &mut Bench) {
    let bad = [
        ("while it loads", "<!doctype html><p>Hi<script>while (true) {}</script>", 14.0),
        ("later", "<!doctype html><p>Hi<script>setTimeout(() => { while (true) {} }, 1500)</script>", 20.0),
        ("in slices", "<!doctype html><p>Hi<script>setInterval(() => { const t = performance.now(); while (performance.now() - t < 300) {} }, 1)</script>", 30.0),
        ("by loading itself", "<!doctype html><p>Hi<script>location.reload()</script>", 14.0),
        ("with memory", "<!doctype html><p>Hi<script>const all = []; setInterval(() => { for (let i = 0; i < 40; i++) all.push(Array.from({ length: 100000 }, (_, i) => ({ i }))) }, 50)</script>", 40.0),
        ("with elements", "<!doctype html><p>Hi<script>setInterval(() => { const d = document.createElement('div'); d.innerHTML = '<i></i>'.repeat(20000); document.body.append(d) }, 50)</script>", 40.0),
        ("with buffers", "<!doctype html><p>Hi<script>const all = []; setInterval(() => { if (all.length < 40) all.push(new Uint8Array(5e7).fill(1)) }, 100)</script>", 25.0),
    ];
    println!("\n# Pages that go wrong");
    for (how, html, most) in bad {
        let page = b.keep(html);
        let before = renderers().len();
        b.show(1, &page, [800.0, 600.0], 1.0);
        let (mut peak, mut looked) = (0.0_f64, Instant::now());
        let mut why = None;
        let took = b.until(most, |b| {
            if looked.elapsed() > Duration::from_millis(500) { looked = Instant::now(); peak = renderers().iter().map(|p| p.2).fold(peak, f64::max); }
            why = b.events.iter().find_map(|e| match e { Event::Trouble { lines, .. } if lines.first().is_some_and(|l| l.starts_with("It ")) => Some(lines[0].clone()), _ => None });
            why.is_some()
        });
        b.rest(1.5);
        let (left, stopped) = (renderers().len(), b.app.designs.live.stopped(at(1)));
        b.check(took.is_some() && left <= before && stopped, &format!("{how}: {why:?} after {took:?}, renderers {before} then {left}, peak {peak:.0} MB"));
        let ready = b.app.browser.host.status() == EngineStatus::Ready;
        let tabs: Vec<_> = b.app.browser.host.tabs().iter().map(|t| (t.id, t.url.clone())).collect();
        b.check(ready && tabs.is_empty(), &format!("the engine goes on, and it isn't loaded again {tabs:?}"));
        b.clear();
    }
    // One that can't have its picture taken says so in time.
    let page = b.keep("<!doctype html><p>Never<script>while (true) {}</script>");
    b.app.designs.live.picture_of(page, [390.0, 844.0]);
    let start = Instant::now();
    let why = b.event(9.0, |e| match e { Event::NoPicture { why, .. } => Some(why.clone()), _ => None });
    b.check(why.is_some() && start.elapsed() < Duration::from_secs(7), &format!("no picture of a page that hangs: {why:?} after {:?}", start.elapsed()));
    let page = b.keep("<!doctype html><title>Off</title><body style='background: teal; color: white; font: 40px system-ui'>Out of sight");
    b.app.designs.live.picture_of(page, [390.0, 844.0]);
    let start = Instant::now();
    let png = b.event(9.0, |e| match e { Event::Pictured { png, .. } => Some(png.clone()), _ => None });
    b.check(png.is_some(), &format!("a picture of a page out of sight, {:?}", start.elapsed()));
    if let Some(png) = png { std::fs::write(b.dir.join("off.png"), png).ok(); }
    b.clear();
}

fn many(b: &mut Bench, samples: &[(PageId, [f32; 2])]) {
    println!("\n# Four at once");
    let idle = renderers().len();
    let start = Instant::now();
    for (i, (page, size)) in samples.iter().cycle().take(6).enumerate() { b.show(i as u32 + 1, page, *size, 0.5); }
    let mut first = [None; 6];
    b.until(20.0, |b| {
        for (i, at) in first.iter_mut().enumerate() { if at.is_none() && b.drawn(i as u32 + 1) { *at = Some(start.elapsed()); } }
        first.iter().flatten().count() >= 4
    });
    println!("     open to first frame: {:?}", first.iter().flatten().collect::<Vec<_>>());
    b.rest(6.0);
    let live = b.app.designs.live.visible().len();
    b.check(live == 4, &format!("{live} of six run"));
    let all = renderers();
    println!("     renderers {} (before {idle})", all.len());
    for (pid, kind, rss) in processes() { println!("     {kind:<14} {rss:>5.0} MB resident, footprint {}", footprint(pid).unwrap_or("?".into())); }
    b.rest(6.0);
    let (turns, busy) = (b.turns, processor());
    b.rest(8.0);
    let used: Vec<String> = processor().iter().zip(&busy).map(|((kind, now), (_, was))| format!("{kind} {:.1}%", (now - was) / 8.0 * 100.0)).collect();
    println!("     at rest: {:.1} turns a second, of a processor: {}", (b.turns - turns) as f32 / 8.0, used.join(", "));
    b.clear();
    let start = Instant::now();
    b.show(1, &samples[0].0, samples[0].1, 0.5);
    b.until(10.0, |b| b.drawn(1));
    println!("     one more, the engine running: {:?} with its 150 ms of stillness", start.elapsed());
    b.clear();
}

/// Seconds of processor time each of the engine's processes has used.
fn processor() -> Vec<(String, f64)> {
    let time = |pid: u32| {
        let out = std::process::Command::new("ps").args(["-o", "time=", "-p", &pid.to_string()]).output().ok()?;
        String::from_utf8_lossy(&out.stdout).trim().split(':').try_fold(0.0, |sum, part| Some(sum * 60.0 + part.parse::<f64>().ok()?))
    };
    processes().into_iter().filter_map(|p| Some((p.1, time(p.0)?))).collect()
}

fn crashes(b: &mut Bench) {
    println!("\n# Crashes");
    let kill = |pid: u32| std::process::Command::new("/bin/kill").args(["-9", &pid.to_string()]).status().is_ok_and(|s| s.success());
    let page = b.keep(PAGE);
    b.show(1, &page, [1280.0, 800.0], 1.0);
    b.until(10.0, |b| b.drawn(1));
    b.rest(1.5);
    for (pid, ..) in renderers() { kill(pid); }
    let why = b.event(5.0, |e| match e { Event::Trouble { lines, .. } => lines.first().cloned(), _ => None });
    b.check(why.as_deref() == Some("It crashed.") && b.app.designs.live.stopped(at(1)), &format!("a page that crashes is told of: {why:?}"));
    b.inside(1, Some(Inside::Try));
    let back = b.until(6.0, |b| b.drawn(1));
    b.check(back.is_some(), &format!("and starts again for someone who goes inside, {back:?}"));
    b.inside(1, None);
    b.rest(1.0);
    b.events.clear();
    for (pid, ..) in processes().iter().filter(|p| p.1 == "browser") { kill(*pid); }
    let gone = b.until(5.0, |b| !b.drawn(1));
    b.check(gone.is_some() && b.events.is_empty(), &format!("an engine that dies takes no page's blame: {:?} {:?}", b.app.browser.host.status(), b.events));
    let back = b.until(45.0, |b| b.drawn(1));
    b.check(back.is_some(), &format!("and the design runs again by itself, {back:?}"));
    b.clear();
}

fn rests(b: &mut Bench) {
    println!("\n# Out of sight");
    let page = b.keep(PAGE);
    b.show(1, &page, [1280.0, 800.0], 1.0);
    let drew = b.until(10.0, |b| b.drawn(1));
    b.rest(1.5);
    let tab = b.tab();
    println!("     tab {tab}, drawn after {drew:?}, {:?}, {:?}", b.app.browser.host.status(), b.events.iter().filter(|e| !matches!(e, Event::Pictured { .. })).collect::<Vec<_>>());
    b.ask(tab, "document.querySelector('input').value = 'kept'; scrollTo(0, 321); 1");
    b.shown.clear();
    let start = Instant::now();
    let gone = b.until(13.0, |b| b.app.browser.host.tab(tab).is_none());
    if gone.is_some() { println!("     it went after {:?}, {:?}: {:?}", start.elapsed(), b.app.browser.host.status(), b.events.iter().filter(|e| !matches!(e, Event::Pictured { .. })).collect::<Vec<_>>()); }
    let frozen = b.app.browser.host.tab(tab).map(|t| format!("{:?}", t.residency()));
    b.check(frozen.as_deref().is_some_and(|r| r.contains("Frozen")), &format!("it stops running: {frozen:?}"));
    let cpu = |pid: u32| std::process::Command::new("ps").args(["-o", "time=", "-p", &pid.to_string()]).output().map(|o| String::from_utf8_lossy(&o.stdout).trim().to_owned()).unwrap_or_default();
    let pids: Vec<u32> = renderers().iter().map(|p| p.0).collect();
    let was: Vec<String> = pids.iter().map(|p| cpu(*p)).collect();
    b.rest(3.0);
    let now: Vec<String> = pids.iter().map(|p| cpu(*p)).collect();
    b.check(was == now, &format!("and uses no processor: {was:?} {now:?}"));
    b.show(1, &page, [1280.0, 800.0], 1.0);
    let back = b.until(5.0, |b| b.drawn(1));
    let kept = b.ask(tab, "document.querySelector('input').value + ' ' + scrollY");
    b.check(back.is_some() && kept == "kept 321", &format!("in sight again it is as it was, {back:?}: {kept}"));
    let frames = b.ask(tab, "frames_");
    b.rest(0.5);
    let more = b.ask(tab, "frames_");
    b.check(more.as_f64() > frames.as_f64(), "and runs again");
    b.clear();
}

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let dir = PathBuf::from(args.first().expect("a folder of its own"));
    std::fs::create_dir_all(&dir).expect("the folder");
    let mut b = Bench::new(&dir);
    match args.get(1).map(String::as_str) {
        Some("picture") => for job in args[2..].chunks(4) {
            let [file, w, h, to] = job else { break };
            let page = b.keep(&std::fs::read_to_string(file).expect("the page"));
            b.events.clear();
            let size = [w, h].map(|n| n.parse().expect("a size"));
            b.app.designs.live.picture_of(page, size);
            let png = b.event(30.0, |e| match e { Event::Pictured { png, .. } => Some(Ok(png.clone())), Event::NoPicture { why, .. } => Some(Err(why.clone())), _ => None });
            for e in &b.events { if let Event::Trouble { lines, .. } = e { println!("{file}: {lines:?}"); } }
            match png {
                Some(Ok(png)) => { std::fs::write(to, &png).expect("the picture"); println!("{to}: {} KB", png.len() / 1024); }
                why => println!("{file}: no picture {why:?}"),
            }
        },
        only => {
            let runs = |name: &str| only.is_none_or(|o| o == "check" || o == name);
            if runs("edit") { check(&mut b); b.clear(); }
            if runs("walls") { walls(&mut b); }
            if runs("rests") { rests(&mut b); }
            if runs("hangs") { hangs(&mut b); }
            if runs("crashes") { crashes(&mut b); }
            if runs("many") {
                let samples = [(b.keep(&sample("fathom.html")), [1280.0, 800.0]), (b.keep(&sample("fathom-phone.html")), [390.0, 844.0])];
                many(&mut b, &samples);
            }
            println!("\n{} failed", b.failed);
        }
    }
    b.app.browser.host.shutdown_sidecar();
    std::thread::sleep(Duration::from_millis(1500));
    println!("engine processes left: {}", processes().len());
}
