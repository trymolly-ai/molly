//! Molly's side of the channel, and a small site, for driving the real engine.

use std::collections::{HashMap, VecDeque};
use std::io::{BufRead, BufReader, Read, Write};
use std::net::{TcpListener, TcpStream};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::mpsc::{Receiver, channel};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant, SystemTime};

use browser_shared::message::*;
use browser_shared::{ENGINE_REVISION, wire};
use serde_json::Value;

#[cfg_attr(unix, path = "unix.rs")]
#[cfg_attr(windows, path = "windows.rs")]
mod system;

pub use system::{end, pages, runs};

/// How long anything may take on a busy machine.
const PATIENCE: Duration = Duration::from_secs(30);

pub struct Molly {
    pub engine: Child,
    pub channel: Option<system::Channel>,
    said: Receiver<(ToMolly, Vec<u8>)>,
    /// What came and nobody asked for yet.
    kept: VecDeque<(ToMolly, Vec<u8>)>,
    last: u64,
    screen: Option<(Child, String)>,
    pub profile: PathBuf,
    /// What the engine and Chromium write to their standard error.
    log: PathBuf,
    began: SystemTime,
}

/// The engine with a profile of its own, that has said hello.
pub fn start() -> Molly {
    let mut molly = begin(&folder());
    molly.hello(SiteAnswers::new());
    molly
}

/// The same on a screen, which on Linux is one that nobody sees. Without any, Chromium refuses all
/// permissions itself. None where there's no `Xvfb` to make one.
pub fn on_a_screen(sites: SiteAnswers) -> Option<Molly> {
    on_a_screen_with(sites, |_| {})
}

/// The same, started as `change` says.
pub fn on_a_screen_with(sites: SiteAnswers, change: impl FnOnce(&mut Command)) -> Option<Molly> {
    if !cfg!(target_os = "linux") {
        let mut molly = begin_with(&folder(), change);
        molly.hello(sites);
        return Some(molly);
    }
    let made = Command::new("Xvfb")
        .args(["-displayfd", "1", "-screen", "0", "800x600x24"])
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn();
    let Ok(mut screen) = made else {
        eprintln!("not tested: there's no Xvfb");
        return None;
    };
    let mut number = String::new();
    BufReader::new(screen.stdout.take().unwrap()).read_line(&mut number).unwrap();
    let mut molly = begin_with(&folder(), |command| {
        change(command.env("DISPLAY", format!(":{}", number.trim())));
    });
    molly.screen = Some((screen, format!(":{}", number.trim())));
    molly.hello(sites);
    Some(molly)
}

/// A new folder that's gone when the test is over.
pub fn folder() -> PathBuf {
    static LAST: AtomicU32 = AtomicU32::new(0);
    let folder = std::env::temp_dir().join(format!(
        "molly-pages-{}-{}",
        std::process::id(),
        LAST.fetch_add(1, Ordering::Relaxed)
    ));
    std::fs::create_dir_all(&folder).unwrap();
    let whole = folder.canonicalize().unwrap();
    // Windows gives its long way of writing it, which no address has.
    whole.to_str().unwrap().trim_start_matches(r"\\?\").into()
}

/// How a page's address names a folder, for one whose name needs no escaping.
pub fn address(folder: &Path) -> String {
    format!("file:///{}", folder.to_str().unwrap().replace('\\', "/").trim_start_matches('/'))
}

/// Starts the program and says nothing yet.
pub fn begin(profile: &Path) -> Molly {
    begin_with(profile, |_| {})
}

/// The same, started as `change` says.
pub fn begin_with(profile: &Path, change: impl FnOnce(&mut Command)) -> Molly {
    let program = std::env::var_os("MOLLY_ENGINE").unwrap_or_else(|| env!("CARGO_BIN_EXE_molly-browser-engine").into());
    let trace = std::env::var_os("MOLLY_BROWSER_ENGINE_TRACE").is_some();
    let mut command = Command::new(program);
    static LAST: AtomicU32 = AtomicU32::new(0);
    let log = format!("molly-pages-{}-{}.log", std::process::id(), LAST.fetch_add(1, Ordering::Relaxed));
    let log = std::env::temp_dir().join(log);
    let errors = if trace { Stdio::inherit() } else { std::fs::File::create(&log).unwrap().into() };
    command.stdout(Stdio::null()).stderr(errors);
    command
        .env("MOLLY_BROWSER_PROFILE", profile)
        .env("MOLLY_BROWSER_LANGUAGE", "en-US")
        .env_remove("DISPLAY")
        .env_remove("WAYLAND_DISPLAY")
        .env_remove("WAYLAND_SOCKET");
    change(&mut command);
    let began = SystemTime::now();
    let (engine, mut from, ours) = system::start(command);
    let (to, said) = channel();
    std::thread::spawn(move || {
        while let Ok(message) = wire::read(&mut from) {
            if let Some(message) = message
                && to.send(message).is_err()
            {
                return;
            }
        }
    });
    Molly {
        engine,
        channel: Some(ours),
        said,
        kept: VecDeque::new(),
        last: 0,
        screen: None,
        profile: profile.into(),
        log,
        began,
    }
}

/// What a picture is of.
fn pictured(message: &ToMolly) -> Option<(Tab, Layer)> {
    if let ToMolly::Frame { tab, layer, .. } = message { Some((*tab, *layer)) } else { None }
}

impl Drop for Molly {
    fn drop(&mut self) {
        drop(self.channel.take());
        if self.left(Duration::from_secs(8)).is_none() {
            let _ = self.engine.kill();
        }
        let _ = self.engine.wait();
        if let Some((mut screen, _)) = self.screen.take() {
            let _ = screen.kill();
            let _ = screen.wait();
        }
        let _ = std::fs::remove_dir_all(&self.profile);
        let _ = std::fs::remove_file(&self.log);
    }
}

pub const SIZE: Size = Size { w: 400, h: 300, scale: 1.0 };

impl Molly {
    /// The screen it's on.
    #[cfg(target_os = "linux")]
    pub fn display(&self) -> String {
        self.screen.as_ref().map(|(_, name)| name.clone()).unwrap_or_default()
    }

    pub fn hello(&mut self, sites: SiteAnswers) {
        self.say(ToEngine::Hello { revision: ENGINE_REVISION, dark: false, rate: 60, sites, frames: Frames::Bytes });
        self.wait("hello", |m, _| matches!(m, ToMolly::Hello { revision: ENGINE_REVISION }).then_some(()));
    }

    /// The program's end, if it comes in time.
    pub fn left(&mut self, patience: Duration) -> Option<std::process::ExitStatus> {
        let until = Instant::now() + patience;
        while Instant::now() < until {
            if let Ok(Some(status)) = self.engine.try_wait() {
                return Some(status);
            }
            std::thread::sleep(Duration::from_millis(10));
        }
        None
    }

    /// How the engine is, or how it ended, and the last it said. A test that fails has no other trace of it.
    pub fn how_it_went(&mut self) -> String {
        const LONGEST: usize = 6000;
        let end = match self.left(Duration::from_secs(1)) {
            Some(status) => format!("The engine ended with {status}. {}", system::crash(self.began)),
            None => "The engine still runs.".into(),
        };
        let said = String::from_utf8_lossy(&std::fs::read(&self.log).unwrap_or_default()).into_owned();
        let from = said.ceil_char_boundary(said.len().saturating_sub(LONGEST));
        format!("{end} It said: {}", &said[from..])
    }

    pub fn say(&mut self, message: ToEngine) {
        self.say_with(message, b"");
    }

    pub fn say_with(&mut self, message: ToEngine, bytes: &[u8]) {
        if let Err(e) = wire::write(self.channel.as_mut().unwrap(), &message, bytes) {
            panic!("the channel is closed: {e}. {}", self.how_it_went());
        }
    }

    pub fn id(&mut self) -> Id {
        self.last += 1;
        self.last
    }

    /// The number and `status` of the engine's process that has a thread of this name. Most are copies of one
    /// that Chromium made first, and all keep its arguments.
    #[cfg(target_os = "linux")]
    pub fn process_with(&self, thread: &str) -> Option<(String, String)> {
        let profile = self.profile.to_str()?;
        std::fs::read_dir("/proc").ok()?.flatten().map(|process| process.path()).find_map(|process| {
            let started = std::fs::read(process.join("cmdline")).ok()?;
            if !String::from_utf8_lossy(&started).contains(profile) {
                return None;
            }
            let mut threads = std::fs::read_dir(process.join("task")).ok()?.flatten();
            let has =
                threads.any(|t| std::fs::read_to_string(t.path().join("comm")).is_ok_and(|name| name.trim() == thread));
            let status = std::fs::read_to_string(process.join("status")).ok().filter(|_| has)?;
            Some((process.file_name()?.to_str()?.into(), status))
        })
    }

    /// Holds back the processes that Chromium copies its pages' from, or lets them go on.
    #[cfg(target_os = "linux")]
    pub fn hold_pages(&self, hold: bool) {
        let profile = self.profile.to_str().unwrap();
        let ours = std::fs::read_dir("/proc").unwrap().flatten().filter(|process| {
            let started = std::fs::read(process.path().join("cmdline")).unwrap_or_default();
            let started = String::from_utf8_lossy(&started);
            started.contains("--type=zygote") && started.contains(profile)
        });
        let ours: Vec<_> = ours.map(|process| process.file_name()).collect();
        assert!(!ours.is_empty());
        let _ = Command::new("kill").arg(if hold { "-STOP" } else { "-CONT" }).args(ours).status().unwrap();
    }

    /// Ends the page's process. A page can be asked for before it has one, so this goes on until it's told of.
    pub fn crash(&mut self, tab: Tab) {
        let until = Instant::now() + PATIENCE;
        loop {
            pages(self.engine.id()).into_iter().for_each(end);
            let told = |m: &ToMolly, _: &[u8]| matches!(m, ToMolly::Crashed { tab: t } if *t == tab).then_some(());
            if self.look(Duration::from_millis(500), told).is_some() {
                return;
            }
            assert!(Instant::now() < until, "tab {tab} never crashed. {}", self.how_it_went());
        }
    }

    /// The first message, of those that came or will, that `pick` takes something from.
    pub fn wait<T>(&mut self, what: &str, pick: impl FnMut(&ToMolly, &[u8]) -> Option<T>) -> T {
        self.look(PATIENCE, pick).unwrap_or_else(|| {
            let kept: Vec<_> =
                self.kept.iter().map(|(m, _)| m).filter(|m| !matches!(m, ToMolly::Frame { .. })).collect();
            let kept = format!("{kept:#?}");
            panic!("no {what}. What came: {kept}. {}", self.how_it_went())
        })
    }

    pub fn look<T>(&mut self, patience: Duration, mut pick: impl FnMut(&ToMolly, &[u8]) -> Option<T>) -> Option<T> {
        let until = Instant::now() + patience;
        let mut at = 0;
        loop {
            while let Some((message, bytes)) = self.kept.get(at) {
                if let Some(picked) = pick(message, bytes) {
                    self.kept.remove(at);
                    return Some(picked);
                }
                at += 1;
            }
            let new = self.said.recv_timeout(until.saturating_duration_since(Instant::now())).ok()?;
            // A page that stands still is drawn once, maybe before anyone asks. Only a newer picture replaces it.
            if let Some(of) = pictured(&new.0) {
                self.kept.retain(|(m, _)| pictured(m) != Some(of));
                at = self.kept.len();
            }
            self.kept.push_back(new);
        }
    }

    /// Whether nothing like it comes for a while.
    pub fn never(&mut self, mut like: impl FnMut(&ToMolly) -> bool) -> bool {
        self.look(Duration::from_millis(700), |m, _| like(m).then_some(())).is_none()
    }

    /// Forgets all that came so far.
    pub fn drain(&mut self) {
        self.never(|_| false);
        self.kept.clear();
    }

    pub fn open(&mut self, tab: Tab, source: Source) {
        self.say(ToEngine::Open { tab, source, size: SIZE, zoom: 1.0, shown: true });
    }

    /// Opens a web page and waits until it's there.
    pub fn web(&mut self, tab: Tab, url: &str) {
        self.open(tab, Source::Web(url.into()));
        self.loaded(tab, url);
        self.drawn(tab);
    }

    pub fn go(&mut self, tab: Tab, url: &str) {
        self.kept.retain(|(m, _)| !matches!(m, ToMolly::At { .. }));
        self.say(ToEngine::Go { tab, url: url.into() });
        self.wait("start", |m, _| matches!(m, ToMolly::At { tab: t, at } if *t == tab && at.loading).then_some(()));
        self.loaded(tab, url);
        self.drawn(tab);
    }

    /// Chromium passes over presses on a page that nobody could see yet, and learns a moment after
    /// the page does that it was shown. A page with nothing on it never says so.
    fn drawn(&mut self, tab: Tab) {
        let _ = self.try_run(tab, "async () => {
            for (let i = 0; i < 30 && !performance.getEntriesByType('paint').length; i++) await new Promise(done => setTimeout(done, 20));
            await new Promise(done => setTimeout(done, 60));
        }");
    }

    pub fn loaded(&mut self, tab: Tab, url: &str) -> At {
        self.wait(&format!("page at {url}"), |m, _| match m {
            ToMolly::At { tab: t, at } if *t == tab && at.url == url && !at.loading => Some(at.clone()),
            _ => None,
        })
    }

    pub fn title(&mut self, tab: Tab, title: &str) {
        self.wait(&format!("title {title:?}"), |m, _| match m {
            ToMolly::At { tab: t, at } if *t == tab && at.title == title => Some(()),
            _ => None,
        });
    }

    pub fn try_run(&mut self, tab: Tab, function: &str) -> Result<Value, String> {
        let id = self.id();
        self.say(ToEngine::Run { tab, id, function: function.into() });
        self.ran(id)
    }

    pub fn ran(&mut self, id: Id) -> Result<Value, String> {
        self.wait("answer to a script", |m, _| match m {
            ToMolly::Ran { id: i, answer } if *i == id => Some(answer.clone()),
            _ => None,
        })
        .map(|a| serde_json::from_str(&a).unwrap())
    }

    /// What an expression is in the page.
    pub fn run(&mut self, tab: Tab, expression: &str) -> Value {
        self.try_run(tab, &format!("async () => ({expression})")).unwrap_or_else(|e| panic!("{expression}: {e}"))
    }

    pub fn until(&mut self, tab: Tab, expression: &str) {
        let until = Instant::now() + PATIENCE;
        while self.run(tab, &format!("!!({expression})")) != true {
            if Instant::now() > until {
                let field =
                    self.try_run(tab, "() => document.activeElement?.value ?? document.activeElement?.localName");
                panic!("never true: {expression}. The keyboard is in {field:?}");
            }
            std::thread::sleep(Duration::from_millis(30));
        }
    }

    /// Waits for a picture that has a color at a pixel. Gives its size.
    pub fn sees(&mut self, tab: Tab, layer: Layer, at: (u32, u32), color: [u8; 3]) -> (u32, u32) {
        self.wait(&format!("{color:?} at {at:?} in {layer:?}"), |m, bytes| match m {
            ToMolly::Frame { tab: t, w, h, layer: l, .. } if *t == tab && *l == layer && at.0 < *w && at.1 < *h => {
                assert_eq!(bytes.len(), (*w * *h * 4) as usize);
                let from = ((at.1 * *w + at.0) * 4) as usize;
                let near = |i: usize| bytes[from + 2 - i].abs_diff(color[i]) < 8;
                (0..3).all(near).then_some((*w, *h))
            }
            _ => None,
        })
    }

    pub fn click(&mut self, tab: Tab, x: f64, y: f64) {
        self.press(tab, x, y, Button::Left, Held::default());
    }

    pub fn press(&mut self, tab: Tab, x: f64, y: f64, button: Button, held: Held) {
        let mut point = |what, held| self.say(ToEngine::Pointer { tab, x, y, what, held });
        point(Pointer::Move, held);
        point(
            Pointer::Down { button, clicks: 1 },
            Held {
                left: button == Button::Left,
                right: button == Button::Right,
                middle: button == Button::Middle,
                ..held
            },
        );
        point(Pointer::Up { button, clicks: 1 }, held);
    }

    pub fn key(&mut self, tab: Tab, key: KeyName, text: Option<&str>) {
        self.chord(tab, key, text, Held::default());
    }

    pub fn chord(&mut self, tab: Tab, key: KeyName, text: Option<&str>, held: Held) {
        let key = Key { key, text: text.map(Into::into), again: false };
        for down in [true, false] {
            self.say(ToEngine::Key { tab, key: key.clone(), down, held });
        }
    }

    pub fn types(&mut self, tab: Tab, text: &str) {
        for c in text.chars() {
            self.key(tab, KeyName::Char(c.to_ascii_lowercase()), Some(&c.to_string()));
        }
    }

    pub fn picture(&mut self, tab: Tab, part: Option<Rect>, scale: f64) -> Result<Png, String> {
        let id = self.id();
        self.say(ToEngine::Picture { tab, id, part, scale });
        self.wait("picture", |m, bytes| match m {
            ToMolly::Pictured { id: i, error } if *i == id => Some(error.clone().map_or_else(|| Ok(png(bytes)), Err)),
            _ => None,
        })
    }
}

pub struct Png {
    pub w: u32,
    pub h: u32,
    pixels: Vec<u8>,
    each: usize,
}

impl Png {
    pub fn at(&self, x: u32, y: u32) -> [u8; 3] {
        let from = (y * self.w + x) as usize * self.each;
        self.pixels[from..from + 3].try_into().unwrap()
    }
}

pub fn png(bytes: &[u8]) -> Png {
    let mut reader = png::Decoder::new(std::io::Cursor::new(bytes)).read_info().unwrap();
    let mut pixels = vec![0; reader.output_buffer_size().unwrap()];
    let info = reader.next_frame(&mut pixels).unwrap();
    Png { w: info.width, h: info.height, pixels, each: info.color_type.samples() }
}

type Pages = Arc<Mutex<HashMap<String, Answer>>>;

#[derive(Clone)]
struct Answer {
    status: u32,
    headers: String,
    body: Vec<u8>,
}

/// A web server on this machine. It keeps what it was asked.
pub struct Server {
    pub port: u16,
    pages: Pages,
    asked: Arc<Mutex<Vec<String>>>,
}

impl Server {
    pub fn start() -> Self {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let server =
            Self { port: listener.local_addr().unwrap().port(), pages: Pages::default(), asked: Arc::default() };
        let (pages, asked) = (server.pages.clone(), server.asked.clone());
        std::thread::spawn(move || {
            for stream in listener.incoming().flatten() {
                let (pages, asked) = (pages.clone(), asked.clone());
                std::thread::spawn(move || answer(stream, &pages, &asked));
            }
        });
        server
    }

    /// An address on it. The same page is at two origins: by number, and by name.
    pub fn url(&self, path: &str) -> String {
        format!("http://127.0.0.1:{}{path}", self.port)
    }

    pub fn other(&self, path: &str) -> String {
        format!("http://localhost:{}{path}", self.port)
    }

    pub fn page(&self, path: &str, html: &str) -> String {
        self.gives(path, 200, "Content-Type: text/html; charset=utf-8", format!("<!doctype html>{html}").as_bytes())
    }

    pub fn gives(&self, path: &str, status: u32, headers: &str, body: &[u8]) -> String {
        self.pages.lock().unwrap().insert(path.into(), Answer { status, headers: headers.into(), body: body.into() });
        self.url(path)
    }

    pub fn sends_to(&self, path: &str, to: &str) -> String {
        self.gives(path, 302, &format!("Location: {to}"), b"")
    }

    /// The requests so far, each with its headers.
    pub fn asked(&self) -> Vec<String> {
        self.asked.lock().unwrap().clone()
    }
}

fn answer(mut stream: TcpStream, pages: &Pages, asked: &Mutex<Vec<String>>) -> Option<()> {
    let mut lines = BufReader::new(stream.try_clone().ok()?);
    let mut request = String::new();
    loop {
        let mut line = String::new();
        if lines.read_line(&mut line).ok()? == 0 {
            return None;
        }
        if line == "\r\n" {
            break;
        }
        request += &line;
    }
    let length = request
        .lines()
        .find_map(|l| l.to_ascii_lowercase().strip_prefix("content-length: ")?.parse().ok())
        .unwrap_or(0);
    let mut body = vec![0; length];
    lines.read_exact(&mut body).ok()?;
    let path = request.split(' ').nth(1)?.split('?').next()?.to_owned();
    let signed_in = request.contains("Basic YW5hOnNlY3JldA=="); // ana:secret
    asked.lock().unwrap().push(request);
    let page = pages.lock().unwrap().get(&path).cloned().unwrap_or(Answer {
        status: 404,
        headers: "Content-Type: text/plain".into(),
        body: b"none".to_vec(),
    });
    let page = if page.status == 401 && signed_in {
        Answer { status: 200, headers: "Content-Type: text/html".into(), ..page }
    } else {
        page
    };
    write!(
        stream,
        "HTTP/1.1 {} X\r\n{}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
        page.status,
        page.headers,
        page.body.len()
    )
    .ok()?;
    stream.write_all(&page.body).ok()
}
