//! Designs running in the browser engine, drawn on the board.
//!
//! Each runs in a tab of its own that no other page, file or network can reach, and what it draws
//! goes into the board like any picture. Only a few run at once: the one someone is inside, then
//! the largest in sight. The rest show the picture that was taken when theirs last ran.
//!
//! `bridge.js` runs in every page ahead of its own code and says what a person does there. A page
//! can lie to it, so whatever it says is measured before it's used, and none of it opens or runs
//! anything.

use std::cell::RefCell;
use std::collections::{HashMap, HashSet};
use std::hash::{BuildHasher, Hasher};
use std::sync::Arc;
use std::sync::atomic::AtomicBool;
use std::time::{Duration, Instant};

use base64::Engine as _;
use browser_pane::{BrowserHost, EmbedKeyOutcome, EngineStatus, PreviewSpec};
use rune::{Cursor, Drag, El, Ime, Key, KeyEvent, Mods, Phase, PointerButton, PointerEvent, WheelEvent, el};
use serde_json::{Value, json};

use super::store::Store;
use super::{At, PageId, source};
use crate::state::Molly;

const BRIDGE: &str = include_str!("bridge.js");
/// The one file a design has.
const PAGE: &str = "index.html";
/// Most pages that run for the board at once.
const RENDERERS: usize = 4;
/// Narrower than this on the page, in points, a design shows its picture.
const LEAST: f32 = 160.0;
/// How long the zoom, or a design in sight, is still before anything is done about it.
const STILL: Duration = Duration::from_millis(150);
/// Most pixels one page draws.
const PIXELS: f32 = 8_000_000.0;
/// A picture's pixels to one of the page's.
const PICTURE: f32 = 2.0;
/// How long a page stays as it is before its picture is taken again.
const QUIET: Duration = Duration::from_millis(800);
/// How long someone who asked for a picture waits for it.
const WITHIN: Duration = Duration::from_secs(6);
/// How long after a page says it's drawn its frame is surely here.
const FRAMES: Duration = Duration::from_millis(50);
/// How soon a page that isn't there yet is asked again, and how often before it's given up.
const AGAIN: Duration = Duration::from_millis(40);
const TRIES: u32 = 100;
/// How often a page in sight is asked whether it still answers, how often one that has just begun
/// or grows, and how long it has to.
const BEAT: Duration = Duration::from_secs(4);
const SOON: Duration = Duration::from_secs(1);
const ANSWER: Duration = Duration::from_secs(5);
/// How long the engine has to take a picture: less than after which it's thought to hang itself.
const SHOT: Duration = Duration::from_secs(4);
/// How long someone who asked for a picture of a whole page waits for it: it's gone through first.
const WHOLE: Duration = Duration::from_secs(30);
/// Most pixels such a picture has. What's further down is left out.
const ALL: f32 = 60_000_000.0;
/// Out of sight, a page stops running after the first and ends after the second.
const REST: Duration = Duration::from_secs(10);
const END: Duration = Duration::from_secs(300);
/// How long a page may do nothing but work.
const TOIL: Duration = Duration::from_secs(10);
/// The most a page's scripts keep in memory, and the most elements it has.
const HEAP: f64 = 400_000_000.0;
const ELEMENTS: f64 = 100_000.0;
/// The most of one answer that's read.
const SAYS: usize = 256 * 1024;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Inside {
    Edit,
    Try,
}

/// One design in sight in this build. `size` is its page's, in CSS pixels, which are the board's
/// points; `zoom` is the board's.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct Shown {
    pub at: At,
    pub page: PageId,
    pub size: [f32; 2],
    pub zoom: f32,
    pub inside: Option<Inside>,
}

/// An element someone picked. `n` is its place in the source (`source::marked`); one a script made
/// has none. `rect` is in CSS pixels from the page's corner and can lie outside what shows.
#[derive(Clone, Debug, Default, PartialEq)]
pub(crate) struct Picked {
    pub n: Option<usize>,
    pub tag: String,
    pub text: String,
    pub rect: [f32; 4],
    pub selector: String,
    pub look: Look,
    /// It's in something else that can be picked.
    pub around: bool,
    /// What it stands beside, by its place in the source, and whether that's to its side rather
    /// than over or under it.
    pub before: Option<usize>,
    pub after: Option<usize>,
    pub across: bool,
}

/// What the browser made of an element's style. Colours are CSS, as the browser writes them.
#[derive(Clone, Debug, Default, PartialEq)]
pub(crate) struct Look {
    pub font: f32,
    pub weight: u16,
    pub color: String,
    pub back: String,
    /// It holds only text and line breaks.
    pub words: bool,
    /// Where its lines stand: `left`, `center` and so on.
    pub align: String,
    /// How round its corners are. None: not all the same.
    pub corner: Option<f32>,
    /// The space inside its edges: over, right, under and left.
    pub inside: [f32; 4],
    /// The space between what it sets out in a line or a grid.
    pub between: Option<f32>,
    /// It runs along in a line of text.
    pub run: bool,
    /// It's a picture or a part of a drawing.
    pub art: bool,
}

#[derive(Clone, Debug, PartialEq)]
pub(crate) enum Event {
    /// How the page looks, once for each of its sizes.
    Pictured {
        page: PageId,
        size: [f32; 2],
        png: Vec<u8>,
    },
    /// Answers `picture_of` when there's no picture to be had.
    NoPicture {
        page: PageId,
        size: [f32; 2],
        why: String,
    },
    /// Answers `whole_picture_of`: the page a screenful at a time, or why there's no picture.
    Whole {
        page: PageId,
        screens: Result<Vec<Screen>, String>,
    },
    Picked {
        at: At,
        picked: Option<Box<Picked>>,
    },
    /// Words changed in place. A line break is a `\n`.
    Typed {
        at: At,
        n: usize,
        was: String,
        text: String,
    },
    /// What went wrong as the page loaded, or why it was stopped. No lines: it had trouble before
    /// and now runs clean.
    Trouble {
        at: Option<At>,
        page: PageId,
        lines: Vec<String>,
    },
    /// Something went wrong after the page had loaded.
    Wrong {
        page: PageId,
        line: String,
    },
}

#[derive(Debug, Default)]
pub(crate) struct Out {
    pub changed: bool,
    pub events: Vec<Event>,
    pub wake: Option<Duration>,
}

impl Out {
    fn wake_in(&mut self, wait: Duration) {
        self.wake = Some(self.wake.map_or(wait, |w| w.min(wait)));
    }

    /// Wakes the app when `since` is `wait` ago. Whether it is already.
    fn past(&mut self, now: Instant, since: Instant, wait: Duration) -> bool {
        let gone = now.saturating_duration_since(since);
        if gone < wait {
            self.wake_in(wait - gone);
        }
        gone >= wait
    }
}

/// How a page is told to behave.
#[derive(Clone, Debug, PartialEq)]
struct Manner {
    inside: Option<Inside>,
    ink: String,
    px: f32,
}

impl Manner {
    fn said(&self) -> Value {
        let mode = match self.inside {
            None => "off",
            Some(Inside::Edit) => "edit",
            Some(Inside::Try) => "try",
        };
        json!({ "mode": mode, "ink": self.ink, "px": self.px })
    }
}

/// Where words are being written in a page: in place, or in a field of its own.
#[derive(Clone, Copy, Debug, PartialEq)]
struct Typing {
    place: bool,
    caret: [f32; 4],
}

/// One page running in a tab of the engine.
struct Run {
    tab: u64,
    /// The design it runs for. None: only its picture is wanted.
    at: Option<At>,
    page: PageId,
    html: Arc<str>,
    /// What `bridge.js` answers to in this page, and what its tab is called.
    key: String,
    /// The sizes and scales it was asked to draw at, newest last: a frame can be of an older one.
    sizes: Vec<([f32; 2], f32)>,
    manner: Manner,
    /// Something stands in its place, so it comes in finished.
    quick: bool,
    /// When its HTML was asked for, by itself again too.
    served: Vec<Instant>,
    /// The bridge has answered since.
    met: bool,
    misses: u32,
    /// The question it answers when something happens, and when to ask it next.
    hear: Option<u64>,
    hear_at: Instant,
    /// The question it answers at once, and when it was asked; or when to ask it.
    beat: Option<u64>,
    beat_at: Instant,
    /// When it last answered one, and for how long it has done nothing but work.
    beaten: Instant,
    toil: Duration,
    drawn: Option<Instant>,
    ready: bool,
    settled: bool,
    /// What it shows is `page` as it comes, and since when.
    plain: bool,
    quiet: Instant,
    /// It draws as large as a picture until one is taken.
    posing: bool,
    shot: Option<(u64, Instant)>,
    /// For a picture of all of it: the screenfuls so far, and the one it stands at, with how far
    /// down each is and whether it's the last.
    screens: Vec<Screen>,
    stands: Option<(f32, bool)>,
    /// Where it's scrolled: the page, or an element by its place in the source.
    scroll: Vec<(Option<u32>, f32, f32)>,
    picked: Option<Picked>,
    /// What to pick once it's drawn, as the bridge reads it.
    pick: Value,
    typing: Option<Typing>,
    /// It looks like a page it wasn't loaded from, and hasn't been told.
    renamed: bool,
    /// Its page is to load again.
    stale: bool,
    /// Since when it's out of sight.
    hidden: Option<Instant>,
    frozen: bool,
}

impl Run {
    fn size(&self) -> [f32; 2] {
        self.sizes.last().map_or([1.0; 2], |s| s.0)
    }
    fn scale(&self) -> f32 {
        self.sizes.last().map_or(1.0, |s| s.1)
    }

    /// Asks the bridge, which answers in `take_cdp_response`.
    fn ask(&self, host: &mut BrowserHost, what: &str) -> Option<u64> {
        let params = json!({ "expression": format!("window[{}]?.{what}", json!(self.key)), "awaitPromise": true, "returnByValue": true });
        host.send_cdp(self.tab, "Runtime.evaluate", params, None).ok()
    }

    /// Asks for a picture of what shows, which comes by `shot`.
    fn shoot(&mut self, host: &mut BrowserHost, now: Instant) {
        self.shot = host
            .send_cdp(self.tab, "Page.captureScreenshot", json!({ "format": "png" }), None)
            .ok()
            .map(|req| (req, now));
    }

    /// The answer to what `shot` asked, once it's there or was waited for long enough.
    fn shot(&mut self, host: &mut BrowserHost, now: Instant, out: &mut Out) -> Option<Option<Result<Value, Value>>> {
        let (req, since) = self.shot?;
        let reply = host.take_cdp_response(req);
        if reply.is_none() && !out.past(now, since, SHOT) {
            return None;
        }
        if reply.is_none() {
            host.cancel_cdp(req);
        }
        self.shot = None;
        Some(reply)
    }

    /// The picture in an answer, when it's of the page as large as it is.
    fn taken(&self, reply: Option<Result<Value, Value>>) -> Option<Vec<u8>> {
        let expected = self.size().map(|pt| (pt.round() * self.scale()).ceil());
        base64::engine::general_purpose::STANDARD
            .decode(reply?.ok()?["data"].as_str()?)
            .ok()
            .filter(|png| png_size(png).is_some_and(|px| (0..2).all(|i| (px[i] as f32 - expected[i]).abs() <= 2.0)))
    }

    /// Tells the bridge something, once it's there.
    fn tell(&self, host: &mut BrowserHost, what: &str) {
        if self.met
            && let Some(req) = self.ask(host, what)
        {
            host.cancel_cdp(req);
        }
    }

    /// The page begins, or begins again on its own.
    fn begin(&mut self, now: Instant) {
        self.served.retain(|at| now.saturating_duration_since(*at) < Duration::from_secs(10));
        self.served.push(now);
        (self.met, self.misses, self.hear_at, self.beat_at) = (false, 0, now, now);
        (self.settled, self.typing, self.toil, self.beaten) = (false, None, Duration::ZERO, now);
    }

    /// The page as it's served. The bridge goes after the doctype: ahead of it, it would undo it.
    fn dressed(&self) -> String {
        let html = source::marked(&self.html);
        let mut at = 0;
        loop {
            at += html[at..].len()
                - html[at..].trim_start_matches(|c: char| c.is_ascii_whitespace() || c == '\u{feff}').len();
            match html[at..].starts_with("<!--").then(|| html[at..].find("-->")).flatten() {
                Some(end) => at += end + 3,
                None => break,
            }
        }
        let doctype = html[at..].get(..9).is_some_and(|d| d.eq_ignore_ascii_case("<!doctype"));
        let at = html[at..].find('>').filter(|_| doctype).map_or(0, |end| at + end + 1);
        let mut start = self.manner.said();
        start["quick"] = self.quick.into();
        start["pick"] = self.pick.clone();
        start["lines"] = BRIDGE.matches('\n').count().into();
        start["scroll"] = self.scroll.iter().map(|(n, x, y)| json!([n.map_or(json!(""), Value::from), x, y])).collect();
        let start = start.to_string().replace('<', "\\u003c");
        format!(
            "{}<meta charset=\"utf-8\"><script>{BRIDGE}(\"{}\",{start})</script>{}",
            &html[..at],
            self.key,
            &html[at..]
        )
    }
}

/// A picture someone waits for, or one that's only missing.
#[derive(Clone, Debug)]
struct Want {
    at: Option<At>,
    page: PageId,
    size: [f32; 2],
    asked: Option<Instant>,
    all: bool,
}

impl Want {
    /// Whether it's of what the design shows of `page`, `size` large.
    fn is(&self, page: &PageId, size: [f32; 2]) -> bool {
        !self.all && self.page == *page && whole(self.size) == whole(size)
    }

    fn within(&self) -> Duration {
        if self.all { WHOLE } else { WITHIN }
    }

    /// What's said when it can't be had.
    fn missed(self, why: &str) -> Event {
        if self.all {
            Event::Whole { page: self.page, screens: Err(why.into()) }
        } else {
            Event::NoPicture { page: self.page, size: self.size, why: why.into() }
        }
    }
}

/// The designs that run, and what's wanted of them.
pub(crate) struct Live {
    shown: RefCell<Vec<Shown>>,
    runs: Vec<Run>,
    /// Since when each design in sight is as it is.
    since: HashMap<At, (Shown, Instant)>,
    zoom: (f32, Instant),
    ink: String,
    /// The design that has the keyboard.
    focused: Option<At>,
    wants: Vec<Want>,
    /// What's to be picked in a design's next page.
    picks: HashMap<At, Value>,
    /// The picture being taken out of sight, and since when.
    job: Option<(Want, Instant)>,
    /// Which pages have a picture at which size, or never will.
    pictured: HashMap<(PageId, [u32; 2]), bool>,
    /// Pages that were stopped, and whether someone was inside: they start again when the design
    /// shows another page or someone goes inside.
    stopped: HashMap<At, (PageId, bool)>,
    /// Pages that had trouble in this run of Molly.
    troubled: HashSet<PageId>,
    /// Pages that have loaded, or were stopped, in this run of Molly.
    ran: HashSet<PageId>,
    /// When the engine failed, and how often.
    down: Option<(Instant, u32)>,
    /// The person cancelled the browser's setup: no design starts it again.
    pub(crate) held: bool,
}

impl Default for Live {
    fn default() -> Self {
        Live {
            shown: RefCell::default(),
            runs: Vec::new(),
            since: HashMap::new(),
            zoom: (1.0, Instant::now()),
            ink: "rgb(0 110 255)".into(),
            focused: None,
            wants: Vec::new(),
            picks: HashMap::new(),
            job: None,
            pictured: HashMap::new(),
            stopped: HashMap::new(),
            troubled: HashSet::new(),
            ran: HashSet::new(),
            down: None,
            held: false,
        }
    }
}

fn whole([w, h]: [f32; 2]) -> [u32; 2] {
    [w.round() as u32, h.round() as u32]
}

/// The scale a `size` page is drawn at where `scale` is asked for.
fn fitted([w, h]: [f32; 2], scale: f32) -> f32 {
    scale.min((PIXELS / (w * h)).sqrt()).max(1.0)
}

/// A name no page can guess.
fn secret() -> String {
    let half = || std::hash::RandomState::new().build_hasher().finish();
    format!("{:016x}{:016x}", half(), half())
}

// What a page says, measured.

fn words(v: &Value, most: usize) -> String {
    v.as_str().unwrap_or_default().chars().filter(|c| !c.is_control() || *c == '\n').take(most).collect()
}

fn number(v: &Value) -> f32 {
    v.as_f64().filter(|n| n.is_finite()).unwrap_or_default().clamp(-1e6, 1e6) as f32
}

fn rect(v: &Value) -> [f32; 4] {
    std::array::from_fn(|i| number(&v[i]))
}

fn place(v: &Value) -> Option<u32> {
    v.as_u64().and_then(|n| u32::try_from(n).ok())
}

/// A length, where one below nothing says there is none.
fn least(v: &Value) -> Option<f32> {
    Some(number(v)).filter(|n| v.is_number() && *n >= 0.0)
}

fn look(v: &Value) -> Look {
    Look {
        font: number(&v["font"]).max(0.0),
        weight: number(&v["weight"]).clamp(1.0, 1000.0) as u16,
        color: words(&v["color"], 64),
        back: words(&v["back"], 64),
        words: v["words"] == true,
        align: words(&v["align"], 20),
        corner: least(&v["corner"]),
        inside: rect(&v["inside"]).map(|side| side.max(0.0)),
        between: least(&v["between"]),
        run: v["run"] == true,
        art: v["art"] == true,
    }
}

fn picked(v: &Value) -> Option<Picked> {
    v.is_object().then(|| Picked {
        n: place(&v["n"]).map(|n| n as usize),
        tag: words(&v["tag"], 40),
        text: words(&v["text"], 200),
        rect: rect(&v["rect"]),
        selector: words(&v["path"], 200),
        look: look(&v["look"]),
        around: v["around"] == true,
        before: place(&v["before"]).map(|n| n as usize),
        after: place(&v["after"]).map(|n| n as usize),
        across: v["across"] == true,
    })
}

/// What an answer holds: the text the bridge gave, when it gave one.
fn answered(reply: &Result<Value, Value>) -> Option<Value> {
    let said = reply.as_ref().ok()?["result"]["value"].as_str().filter(|s| s.len() <= SAYS)?;
    serde_json::from_str(said).ok()
}

/// A screenful of a page, and how many pixels down the page it is.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct Screen {
    pub top: u32,
    pub png: Vec<u8>,
}

/// A PNG's width and height.
fn png_size(png: &[u8]) -> Option<[u32; 2]> {
    let at = |i: usize| Some(u32::from_be_bytes(png.get(i..i + 4)?.try_into().ok()?));
    png.starts_with(b"\x89PNG\r\n\x1a\n").then(|| Some([at(16)?, at(20)?]))?
}

impl Live {
    /// The board's build starts.
    pub fn begin(&self) {
        self.shown.borrow_mut().clear();
    }

    /// One design in sight.
    pub fn show(&self, shown: Shown) {
        self.shown.borrow_mut().push(shown);
    }

    /// The page that shows at `at`: the newest that's ready.
    fn front(&self, at: At) -> Option<&Run> {
        self.runs.iter().rev().find(|r| r.at == Some(at) && r.ready)
    }

    fn front_mut(&mut self, at: At) -> Option<&mut Run> {
        self.runs.iter_mut().rev().find(|r| r.at == Some(at) && r.ready)
    }

    /// The tabs the engine draws at full speed.
    pub fn visible(&self) -> Vec<u64> {
        let mut tabs: Vec<u64> =
            self.runs.iter().filter(|r| r.at.is_some() && r.hidden.is_none()).map(|r| r.tab).collect();
        tabs.sort_unstable();
        tabs
    }

    /// Whether a design has the keyboard, which the Browser then leaves alone.
    pub fn has_keyboard(&self) -> bool {
        self.focused.is_some_and(|at| self.front(at).is_some())
    }

    /// Its newest frame, `size` large. None until there's one to show: its picture stands there.
    pub fn draw(&self, host: &BrowserHost, at: At, size: [f32; 2]) -> Option<El> {
        let run = self.front(at)?;
        let tab = host.tab(run.tab)?;
        let drawn = tab.drawn_px()?;
        // A frame that's behind a resize keeps its own size, so nothing on it stretches.
        let of = |[w, h]: [f32; 2], k: f32| [w, h].map(|pt| (pt.round() * k).ceil());
        let near = |px: [f32; 2]| (px[0] - drawn.0 as f32).abs() <= 2.0 && (px[1] - drawn.1 as f32).abs() <= 2.0;
        let [w, h] = run.sizes.iter().rev().find(|(size, k)| near(of(*size, *k))).map_or(size, |(size, _)| *size);
        let page = tab.draw(el().key("design-page").absolute(0.0, 0.0).size(w, h));
        Some(el().key(format!("design-live-{}", at.1)).size(size[0], size[1]).clip_x().clip_y().child(page))
    }

    /// What's picked there, its place following the page.
    pub fn picked(&self, at: At) -> Option<&Picked> {
        self.front(at)?.picked.as_ref()
    }

    /// Whether words are being written there: in place, or in a field of the page.
    pub fn typing(&self, at: At) -> bool {
        self.front(at).is_some_and(|r| r.typing.is_some())
    }

    /// Whether its page was stopped, and stays so until it changes or someone goes inside.
    pub fn stopped(&self, at: At) -> bool {
        self.stopped.contains_key(&at)
    }

    pub fn unpick(&mut self, host: &mut BrowserHost, at: At) {
        let Some(run) = self.front_mut(at) else { return };
        run.picked = None;
        run.tell(host, "unpick()");
    }

    /// Picks what the picked element is in.
    pub fn pick_around(&mut self, host: &mut BrowserHost, at: At) {
        if let Some(run) = self.front_mut(at) {
            run.tell(host, "step('out')");
        }
    }

    /// Has element `n`, a `tag`, picked in the page that shows there next.
    pub fn pick_next(&mut self, at: At, n: usize, tag: &str) {
        self.picks.insert(at, json!({ "n": n, "tag": tag }));
    }

    /// The page that runs there looks like `page` already, so it only takes the name. It's
    /// pictured once it has been left alone.
    pub fn became(&mut self, at: At, page: PageId) {
        // The design shows it from the next build on. Until then the last build isn't news.
        for shown in self.shown.get_mut().iter_mut().filter(|s| s.at == at) {
            shown.page = page.clone();
        }
        let Some(run) = self.front_mut(at) else { return };
        (run.page, run.plain, run.renamed, run.quiet) = (page, true, true, Instant::now());
    }

    /// Loads the page that shows there again. It stands as it is until then.
    pub fn reload(&mut self, at: At) {
        if let Some(run) = self.front_mut(at) {
            run.stale = true;
        }
    }

    /// Whether a page has loaded in this run of Molly, so what goes wrong in it is known.
    pub fn has_run(&self, page: &PageId) -> bool {
        self.ran.contains(page)
    }

    /// Wants a picture of a page that may not be in sight.
    pub fn picture_of(&mut self, page: PageId, size: [f32; 2]) {
        self.wants.retain(|w| !w.is(&page, size));
        self.wants.insert(0, Want { at: None, page, size, asked: Some(Instant::now()), all: false });
    }

    /// Wants a picture of all of a page, further down than its `size` shows too.
    pub fn whole_picture_of(&mut self, page: PageId, size: [f32; 2]) {
        self.wants.retain(|w| !w.all);
        self.wants.insert(0, Want { at: None, page, size, asked: Some(Instant::now()), all: true });
    }

    /// Whether a picture that was asked for is still to come.
    pub fn is_wanted(&self, page: &PageId, size: [f32; 2]) -> bool {
        self.wants.iter().chain(self.job.iter().map(|(want, _)| want)).any(|w| w.is(page, size) && w.asked.is_some())
    }

    /// The colour of the outline around what's under the pointer and what's picked, as CSS.
    pub fn set_outline(&mut self, css: String) {
        self.ink = css;
    }

    /// Shows the page with one of its variables changed. An empty value gives back its own.
    pub fn set_token(&mut self, host: &mut BrowserHost, at: At, name: &str, value: &str) {
        if !name.starts_with("--") {
            return;
        }
        self.tune(host, at, &format!("token({},{})", json!(name), json!(value)));
    }

    /// Shows the page with one property of element `n` changed, or as it was.
    pub fn set_style(&mut self, host: &mut BrowserHost, at: At, n: usize, prop: &str, value: Option<&str>) {
        self.tune(host, at, &format!("style({n},{},{})", json!(prop), json!(value)));
    }

    fn tune(&mut self, host: &mut BrowserHost, at: At, what: &str) {
        let Some(run) = self.front_mut(at) else { return };
        (run.plain, run.posing) = (false, false);
        run.tell(host, what);
    }

    /// Moves everything along. Called whenever the app wakes, whether or not a board shows.
    pub fn step(&mut self, host: &mut BrowserHost, store: &Store, on_screen: bool, ui_scale: f32) -> Out {
        let mut out = Out::default();
        // The engine never starts for a test, nor for a snapshot unless one is taken of it.
        if cfg!(test)
            || rune::is_headless() && !(cfg!(debug_assertions) && std::env::var_os("MOLLY_LIVE_DESIGNS").is_some())
        {
            return out;
        }
        let now = Instant::now();
        let seen = if on_screen { self.shown.borrow().clone() } else { Vec::new() };
        self.serve(host, now);
        self.hear(host, now, &mut out);
        self.watch(host, now, &mut out);
        self.arrange(host, store, &seen, ui_scale, now, &mut out);
        self.pictures(host, store, &seen, now, &mut out);
        self.rest(host, now, &mut out);
        out
    }

    /// Answers what the pages ask for: each has its own HTML and nothing else.
    fn serve(&mut self, host: &mut BrowserHost, now: Instant) {
        if !host.has_preview_fetches() {
            return;
        }
        for ask in host.drain_preview_fetches() {
            let answer = host.preview_responder();
            let run =
                self.runs.iter_mut().find(|r| r.tab == ask.tab_id && ask.path.ends_with(&format!("/view/{PAGE}")));
            let Some(run) = run else {
                answer.send_head(ask.req_id, false, 404, "text/plain".into(), None, None);
                continue;
            };
            run.begin(now);
            let html = run.dressed();
            // The engine takes it in pieces, and may be slow to.
            std::thread::spawn(move || {
                let alive = AtomicBool::new(true);
                let sent = answer.send_head(ask.req_id, true, 200, "text/html".into(), Some(html.len() as u64), None)
                    && html.as_bytes().chunks(48 * 1024).all(|part| {
                        answer.send_chunk(
                            ask.req_id,
                            part.len(),
                            base64::engine::general_purpose::STANDARD.encode(part),
                            &alive,
                        )
                    });
                answer.send_end(ask.req_id, sent);
            });
        }
    }

    /// What the pages say.
    fn hear(&mut self, host: &mut BrowserHost, now: Instant, out: &mut Out) {
        for run in &mut self.runs {
            if run.settled && !self.ran.contains(&run.page) {
                self.ran.insert(run.page.clone());
            }
            if let Some(reply) = run.hear.and_then(|req| host.take_cdp_response(req)) {
                run.hear = None;
                match answered(&reply) {
                    Some(Value::Array(said)) => {
                        (run.met, run.misses) = (true, 0);
                        for event in said.iter().take(64) {
                            heard(run, event, now, &mut self.troubled, out);
                        }
                    }
                    _ => {
                        run.hear_at = now + AGAIN;
                        run.misses += 1;
                    }
                }
            }
            if run.hear.is_some() || run.served.is_empty() || run.frozen {
                continue;
            }
            if now >= run.hear_at {
                run.hear = run.ask(host, "next()");
            }
            if run.hear.is_none() {
                out.wake_in(AGAIN);
            }
        }
    }

    /// Stops pages that hang, crash, eat memory or keep starting over.
    fn watch(&mut self, host: &mut BrowserHost, now: Instant, out: &mut Out) {
        if let EngineStatus::Failed(_) = host.status() {
            let times = self.down.map_or(0, |(_, n)| n + 1);
            if !self.runs.is_empty() {
                self.down = Some((now, times));
            }
            // One that never got as far as being drawn may be what ended it.
            while let Some(i) = self.runs.iter().position(|r| r.met && !r.settled) {
                self.stop(host, i, "The browser engine stopped while it loaded.", out);
            }
            for run in std::mem::take(&mut self.runs) {
                host.close_tab(run.tab);
                out.changed = true;
            }
        }
        let mut i = 0;
        while i < self.runs.len() {
            let run = &mut self.runs[i];
            match run.trouble(host, now, out) {
                Some(why) => self.stop(host, i, why, out),
                None => i += 1,
            }
        }
    }

    /// Ends a page for good, and says why.
    fn stop(&mut self, host: &mut BrowserHost, i: usize, why: &str, out: &mut Out) {
        let run = self.runs.remove(i);
        host.close_tab(run.tab);
        out.changed = true;
        self.troubled.insert(run.page.clone());
        self.ran.insert(run.page.clone());
        let at = run.at.or_else(|| self.job.as_ref().and_then(|(want, _)| want.at));
        out.events.push(Event::Trouble { at, page: run.page.clone(), lines: vec![why.to_owned()] });
        match run.at {
            None => self.no_picture(why, out),
            Some(at) => {
                self.stopped.insert(at, (run.page, run.manner.inside.is_some()));
                for old in self.runs.extract_if(.., |r| r.at == Some(at)) {
                    host.close_tab(old.tab);
                }
            }
        }
    }

    /// Who runs, how large, and what they're told.
    fn arrange(
        &mut self,
        host: &mut BrowserHost,
        store: &Store,
        seen: &[Shown],
        ui_scale: f32,
        now: Instant,
        out: &mut Out,
    ) {
        if let Some(s) = seen.first().filter(|s| (s.zoom - self.zoom.0).abs() > 1e-4) {
            self.zoom = (s.zoom, now);
        }
        let still = out.past(now, self.zoom.1, STILL);
        self.since.retain(|at, _| seen.iter().any(|s| s.at == *at));
        for s in seen {
            let was = self.since.entry(s.at).or_insert_with(|| (s.clone(), now));
            if was.0.page != s.page || whole(was.0.size) != whole(s.size) {
                *was = (s.clone(), now);
            }
            if let Some((page, inside)) = self.stopped.get_mut(&s.at) {
                let again = *page != s.page || s.inside.is_some() && !*inside;
                *inside = s.inside.is_some();
                if again {
                    self.stopped.remove(&s.at);
                }
            }
        }
        let live = self.chosen(seen);
        for s in &live {
            self.start(host, store, s, &live, ui_scale, still, now, out);
        }
        self.swap(host, now, out);
        for i in 0..self.runs.len() {
            let ink = self.ink.clone();
            let run = &mut self.runs[i];
            let Some(at) = run.at else { continue };
            let Some(s) = live.iter().find(|s| s.at == at) else {
                if run.hidden.is_none() {
                    run.hidden = Some(now);
                    out.changed = true;
                }
                run.manner.inside = None;
                continue;
            };
            if run.hidden.take().is_some() {
                out.changed = true;
                (run.beat, run.beat_at, run.beaten) = (None, now + SOON, now);
                if std::mem::take(&mut run.frozen) {
                    host.freeze_tab(run.tab, false);
                }
            }
            run.fit(host, s, ui_scale, still, now);
            let px = if still { (1.0 / s.zoom).clamp(0.05, 20.0) } else { run.manner.px };
            let manner = Manner { inside: s.inside, ink, px };
            if run.met && run.manner != manner {
                if manner.inside.is_none() {
                    (run.picked, run.typing) = (None, None);
                }
                run.manner = manner;
                run.tell(host, &format!("set({})", run.manner.said()));
            }
            if run.met && std::mem::take(&mut run.renamed) {
                run.tell(host, "became()");
                if let Some(html) = store.html(&run.page) {
                    run.html = html;
                }
            }
        }
    }

    /// The designs that run: the one someone is inside, then the largest on the screen. One that
    /// runs already gives way only to one a good deal larger.
    fn chosen(&self, seen: &[Shown]) -> Vec<Shown> {
        let runs = |s: &Shown| self.front(s.at).is_some();
        let rank = |s: &Shown| {
            let area = s.size[0] * s.size[1] * s.zoom * s.zoom;
            if s.inside.is_some() {
                f32::INFINITY
            } else if runs(s) {
                area * 1.5
            } else {
                area
            }
        };
        let mut live: Vec<Shown> = seen
            .iter()
            .filter(|s| {
                let sound = s.size.iter().chain([&s.zoom]).all(|n| n.is_finite() && *n > 0.0)
                    && !self.stopped.contains_key(&s.at);
                sound && (s.inside.is_some() || s.size[0] * s.zoom >= if runs(s) { LEAST * 0.9 } else { LEAST })
            })
            .cloned()
            .collect();
        live.sort_by(|a, b| rank(b).total_cmp(&rank(a)));
        live.truncate(RENDERERS);
        live
    }

    /// Opens the page `s` shows, unless it runs or loads already.
    fn start(
        &mut self,
        host: &mut BrowserHost,
        store: &Store,
        s: &Shown,
        live: &[Shown],
        ui_scale: f32,
        still: bool,
        now: Instant,
        out: &mut Out,
    ) {
        let front = self.front(s.at);
        let runs = front.is_some_and(|r| r.page == s.page && !r.stale);
        let (standing, scroll) = (front.is_some(), front.map(|r| r.scroll.clone()).unwrap_or_default());
        let loads = |r: &Run| r.at == Some(s.at) && !r.ready && r.page == s.page && !runs;
        // What loads for a page the design no longer shows is for nobody.
        for old in self.runs.extract_if(.., |r| r.at == Some(s.at) && !r.ready && !loads(r)) {
            host.close_tab(old.tab);
        }
        if runs || self.runs.iter().any(loads) {
            return;
        }
        let since = self.since.get(&s.at).map_or(now, |(_, at)| *at);
        if !standing && s.inside.is_none() && !(still && out.past(now, since, STILL)) {
            return;
        }
        if !self.may_open(host, now, out) {
            return;
        }
        let Some(html) = store.html(&s.page) else { return };
        // The ones out of sight make room, the longest gone first.
        while !standing && self.runs.iter().filter(|r| r.at.is_some()).count() >= RENDERERS {
            let gone = self
                .runs
                .iter()
                .enumerate()
                .filter(|(_, r)| r.at.is_some_and(|at| live.iter().all(|s| s.at != at)))
                .min_by_key(|(_, r)| r.hidden.unwrap_or(now));
            let Some(i) = gone.map(|(i, _)| i) else { break };
            host.close_tab(self.runs.remove(i).tab);
        }
        let pictured = self.has_picture(store, &s.page, s.size);
        let posing = !pictured && scroll.is_empty() && s.inside.is_none();
        let scale = fitted(s.size, if posing { PICTURE } else { s.zoom * ui_scale });
        let manner = Manner { inside: s.inside, ink: self.ink.clone(), px: 1.0 / s.zoom };
        let mut run = open(host, Some(s.at), s.page.clone(), html, s.size, scale, manner, now);
        (run.posing, run.quick, run.scroll) = (posing, standing || pictured, scroll);
        // What was picked stays so while it's the same.
        let kept = self
            .front(s.at)
            .and_then(|r| r.picked.as_ref())
            .and_then(|p| Some(json!({ "n": p.n?, "tag": p.tag, "text": p.text })));
        run.pick = self.picks.remove(&s.at).or(kept).unwrap_or_default();
        self.runs.push(run);
    }

    /// Whether the engine can be asked for a page now. One that failed is left alone for a while,
    /// longer each time.
    fn may_open(&mut self, host: &BrowserHost, now: Instant, out: &mut Out) -> bool {
        if host.status() == EngineStatus::Ready && self.runs.iter().any(|r| r.settled) {
            self.down = None;
        }
        !self.held
            && host.status() != EngineStatus::Unsupported
            && self.down.is_none_or(|(at, times)| out.past(now, at, Duration::from_secs(30) * 2_u32.pow(times.min(5))))
    }

    /// Shows pages whose frame has come, and ends the ones they take the place of.
    fn swap(&mut self, host: &mut BrowserHost, now: Instant, out: &mut Out) {
        for i in 0..self.runs.len() {
            // Words being written in the page before are finished first.
            let writing = self.runs[i]
                .at
                .and_then(|at| self.front(at))
                .is_some_and(|r| r.typing.is_some_and(|t| t.place) && r.tab != self.runs[i].tab);
            let run = &mut self.runs[i];
            if run.ready || writing {
                continue;
            }
            let here = run.drawn.is_some_and(|at| out.past(now, at, FRAMES))
                && host.tab(run.tab).is_some_and(|t| t.drawn_px().is_some());
            if !here {
                continue;
            }
            (run.ready, out.changed) = (true, true);
            if run.at.is_some() && self.focused == run.at {
                host.focus_embed_tab(run.tab);
            }
        }
        let mut i = 0;
        while i < self.runs.len() {
            let Some(at) = self.runs[i].at.filter(|_| {
                self.runs[i].ready && self.runs[i + 1..].iter().any(|r| r.at == self.runs[i].at && r.ready)
            }) else {
                i += 1;
                continue;
            };
            let old = self.runs.remove(i);
            host.close_tab(old.tab);
            let still = self.front(at).is_some_and(|r| r.picked.is_some());
            if old.picked.is_some() && old.manner.inside.is_some() && !still {
                out.events.push(Event::Picked { at, picked: None });
            }
        }
    }

    fn has_picture(&mut self, store: &Store, page: &PageId, size: [f32; 2]) -> bool {
        *self
            .pictured
            .entry((page.clone(), whole(size)))
            .or_insert_with(|| store.picture(page, size).is_some_and(|path| path.exists()))
    }

    /// Takes the pictures that are wanted: from the page in sight when it looks as it came, else
    /// from one that runs just for that.
    fn pictures(&mut self, host: &mut BrowserHost, store: &Store, seen: &[Shown], now: Instant, out: &mut Out) {
        for i in 0..self.runs.len() {
            let (page, size) = (self.runs[i].page.clone(), self.runs[i].size());
            let has = self.runs[i].at.is_some() && self.has_picture(store, &page, size);
            if self.runs[i].at.is_none() && self.job.as_ref().is_some_and(|(want, _)| want.all) {
                self.go_down(host, i, now, out);
                continue;
            }
            let run = &mut self.runs[i];
            if run.posing && has {
                run.posing = false;
            }
            if let Some(reply) = run.shot(host, now, out) {
                run.posing = false;
                let alone = run.at.is_none();
                match run.taken(reply) {
                    Some(png) => {
                        self.pictured.insert((page.clone(), whole(size)), true);
                        self.wants.retain(|w| !w.is(&page, size));
                        out.events.push(Event::Pictured { page, size, png });
                        if alone {
                            self.job = None;
                        }
                    }
                    None if alone => self.no_picture("The browser couldn't take its picture.", out),
                    None => {}
                }
            } else if run.shot.is_none() && run.posing && run.settled && run.met {
                run.shoot(host, now);
            }
        }
        if let Some((want, since)) = &self.job {
            let end = want.asked.map_or(*since + 2 * WITHIN, |at| at + want.within());
            if now >= end {
                self.no_picture("Its picture took too long.", out);
            } else {
                out.wake_in(end - now);
            }
        }
        // The page that ran for the last one goes when its picture is in.
        if self.job.is_none() {
            for old in self.runs.extract_if(.., |r| r.at.is_none()) {
                host.close_tab(old.tab);
            }
        }
        for s in seen {
            let (shown, since) = match self.since.get(&s.at) {
                Some(at) => at.clone(),
                None => continue,
            };
            let front = self.runs.iter().rev().find(|r| r.at == Some(s.at));
            let ours = front.is_some_and(|r| r.page != shown.page || r.posing || !r.settled || !r.plain);
            let quiet = front.map_or(since, |r| r.quiet.max(since));
            if ours || self.stopped.contains_key(&s.at) || self.wants.iter().any(|w| w.is(&s.page, s.size)) {
                continue;
            }
            if self.has_picture(store, &s.page, s.size) || !out.past(now, quiet, QUIET) {
                continue;
            }
            if self.job.as_ref().is_none_or(|(w, _)| !w.is(&s.page, s.size)) {
                self.wants.push(Want { at: Some(s.at), page: s.page.clone(), size: s.size, asked: None, all: false });
            }
        }
        for want in self.wants.extract_if(.., |w| w.asked.is_some_and(|at| now >= at + w.within())) {
            let why = if host.status() == EngineStatus::Ready {
                "Its picture took too long."
            } else {
                "The browser engine isn't running."
            };
            out.events.push(want.missed(why));
        }
        if let Some(end) = self.wants.iter().filter_map(|w| Some(w.asked? + w.within())).min() {
            out.wake_in(end.saturating_duration_since(now));
        }
        // One that's about to come from the board itself is waited for.
        let comes = |w: &Want| self.runs.iter().any(|r| r.posing && w.is(&r.page, r.size()));
        let next = if self.job.is_some() { None } else { self.wants.iter().position(|w| !comes(w)) };
        if next.is_none() || !self.may_open(host, now, out) {
            return;
        }
        let Some(want) = next.map(|i| self.wants.remove(i)) else { return };
        self.job = Some((want.clone(), now));
        let Some(html) = store.html(&want.page) else {
            return self.no_picture("Its page is gone from this computer.", out);
        };
        let manner = Manner { inside: None, ink: String::new(), px: 1.0 };
        let mut run = open(host, None, want.page.clone(), html, want.size, fitted(want.size, PICTURE), manner, now);
        (run.posing, run.quick) = (true, true);
        host.set_tab_unthrottled(run.tab, true);
        self.runs.push(run);
        out.wake_in(want.within());
    }

    /// Takes a page a screenful at a time: it stands at one, then its picture is taken.
    fn go_down(&mut self, host: &mut BrowserHost, i: usize, now: Instant, out: &mut Out) {
        let run = &mut self.runs[i];
        let reply = run.shot(host, now, out);
        if run.shot.is_some() || !run.settled || !run.met {
            return;
        }
        match (reply, run.stands) {
            (None, _) => {}
            (Some(said), None) => match said.as_ref().and_then(answered) {
                Some(at) => run.stands = Some((number(&at[0]).max(0.0), at[1] == true)),
                None => return self.no_picture("The page didn't hold still.", out),
            },
            (Some(reply), Some((top, last))) => {
                let Some(png) = run.taken(reply) else {
                    return self.no_picture("The browser couldn't take its picture.", out);
                };
                run.screens.push(Screen { top: (top * run.scale()).round() as u32, png });
                run.stands = None;
                let each: f32 = run.size().iter().map(|pt| pt * run.scale()).product();
                if last || (run.screens.len() + 1) as f32 * each > ALL {
                    out.events
                        .push(Event::Whole { page: run.page.clone(), screens: Ok(std::mem::take(&mut run.screens)) });
                    self.job = None;
                    return;
                }
            }
        }
        if run.stands.is_some() {
            return run.shoot(host, now);
        }
        run.shot = run.ask(host, &format!("all({})", run.screens.len())).map(|req| (req, now));
    }

    /// Gives up the picture being taken out of sight, for good.
    fn no_picture(&mut self, why: &str, out: &mut Out) {
        let Some((want, _)) = self.job.take() else { return };
        if !want.all {
            self.pictured.insert((want.page.clone(), whole(want.size)), true);
        }
        if want.asked.is_some() {
            out.events.push(want.missed(why));
        }
    }

    /// A page out of sight finishes what it's at, then stops running, and ends after a while.
    fn rest(&mut self, host: &mut BrowserHost, now: Instant, out: &mut Out) {
        for run in self.runs.iter_mut().filter(|r| r.at.is_some()) {
            let busy = run.hidden.is_some() && (!run.settled || run.posing || run.shot.is_some());
            host.set_tab_unthrottled(run.tab, busy);
            let Some(since) = run.hidden.filter(|_| !busy) else { continue };
            if !run.frozen && out.past(now, since, REST) {
                run.frozen = host.freeze_tab(run.tab, true);
            }
        }
        for old in self.runs.extract_if(.., |r| r.hidden.is_some_and(|since| out.past(now, since, END))) {
            host.close_tab(old.tab);
        }
    }

    // What someone inside does. Points are the page's own, from its corner.

    pub fn pointer(&mut self, host: &mut BrowserHost, at: At, to: Pointer, [x, y]: [f32; 2], mods: Mods) {
        let Some(run) = self.front_mut(at).filter(|r| r.manner.inside.is_some()) else { return };
        if run.manner.inside == Some(Inside::Try) && matches!(to, Pointer::Button { .. }) {
            (run.plain, run.posing) = (false, false);
        }
        match to {
            Pointer::Move => host.embed_mouse_move(run.tab, x, y, mods, false),
            Pointer::Leave => host.embed_mouse_move(run.tab, -1.0, -1.0, mods, true),
            Pointer::Button { button, up, clicks } => host.embed_mouse_button(run.tab, x, y, button, up, clicks, mods),
        }
    }

    /// Whether the page takes it: not a zoom, which is the board's.
    pub fn wheel(&mut self, host: &mut BrowserHost, at: At, e: &WheelEvent) -> bool {
        if e.mods.cmd || e.mods.ctrl {
            return false;
        }
        let zoom = self.zoom.0;
        // The page moves with the fingers however large it's drawn.
        if let Some(run) = self.front(at) {
            host.embed_wheel(run.tab, e.x, e.y, e.dx / zoom, e.dy / zoom, e.mods);
        }
        true
    }

    /// What the page does with a key.
    pub fn key(&mut self, host: &mut BrowserHost, at: At, ev: &KeyEvent, down: bool) -> Taken {
        let Some(run) = self.front_mut(at) else { return Taken::No };
        let (typing, trying) = (run.typing.is_some(), run.manner.inside == Some(Inside::Try));
        let place = run.typing.is_some_and(|t| t.place);
        let picked = !typing && !trying && run.picked.as_ref().is_some_and(|p| p.n.is_some());
        match ev.key {
            Key::Backspace | Key::Delete if picked => return if down { Taken::Part(Part::Remove) } else { Taken::Yes },
            Key::Command('d') if picked && !ev.mods.alt => {
                return if down { Taken::Part(Part::Copy) } else { Taken::Yes };
            }
            Key::Escape if !place => return if down { Taken::Leave } else { Taken::Yes },
            // Of the chords, only a text field's own, and what reads a selection.
            Key::Command(c) if ev.mods.alt || !(typing && "acvxz".contains(c) || trying && "ac".contains(c)) => {
                return Taken::No;
            }
            Key::Enter if !typing && !trying => {
                if down {
                    run.tell(host, "edit()");
                }
                return Taken::Yes;
            }
            // The page's parts in the order they're read, and out to what holds one.
            Key::Left | Key::Right | Key::Up | Key::Down
                if !typing && !trying && !(ev.mods.cmd || ev.mods.alt || ev.mods.shift || ev.mods.ctrl) =>
            {
                let way = match ev.key {
                    Key::Left => "out",
                    Key::Up => "back",
                    _ => "next",
                };
                if down {
                    run.tell(host, &format!("step('{way}')"));
                }
                return Taken::Yes;
            }
            // On to the keys beside it.
            Key::Tab if !typing && !trying => {
                return if ev.mods.shift {
                    Taken::No
                } else if down {
                    Taken::Beside
                } else {
                    Taken::Yes
                };
            }
            // Delete isn't the board's in here, nor is anything else that's only a key.
            _ if !typing && !trying => return if ev.mods.cmd { Taken::No } else { Taken::Yes },
            _ => {}
        }
        if trying {
            (run.plain, run.posing) = (false, false);
        }
        match host.embed_key(run.tab, ev, down) {
            EmbedKeyOutcome::Ignored => Taken::No,
            EmbedKeyOutcome::Handled => Taken::Yes,
            EmbedKeyOutcome::PasteHost => Taken::Paste(run.tab),
        }
    }

    pub fn ime(&mut self, host: &mut BrowserHost, at: At, ime: &Ime) -> bool {
        self.front(at).filter(|r| r.typing.is_some()).is_some_and(|run| host.embed_ime(run.tab, ime))
    }

    pub fn focus(&mut self, host: &mut BrowserHost, at: At) {
        self.focused = Some(at);
        if let Some(run) = self.front(at) {
            host.focus_embed_tab(run.tab);
        }
    }

    /// The keyboard goes elsewhere: words being written in place are kept.
    pub fn blur(&mut self, host: &mut BrowserHost, at: At) {
        if self.focused == Some(at) {
            self.focused = None;
        }
        if let Some(run) = self.front(at) {
            run.tell(host, "leave()");
        }
    }

    /// The page's own cursor in Try. In Edit nothing on it can be pressed, so it has none.
    pub fn cursor(&self, host: &BrowserHost, at: At) -> Cursor {
        let Some(run) = self.front(at) else { return Cursor::Default };
        let own = run.manner.inside == Some(Inside::Try) || run.typing.is_some();
        host.tab(run.tab).filter(|_| own).map_or(Cursor::Default, |t| t.cursor.to_rune())
    }
}

/// Opens `page` in a tab of its own.
fn open(
    host: &mut BrowserHost,
    at: Option<At>,
    page: PageId,
    html: Arc<str>,
    size: [f32; 2],
    scale: f32,
    manner: Manner,
    now: Instant,
) -> Run {
    let key = secret();
    let spec = PreviewSpec::Artifact { artifact_id: format!("art_{key}"), path: PAGE.into() };
    let tab = host.open_preview_beside(&format!("artifact://art_{key}/{PAGE}"), spec, (size[0], size[1]), scale);
    Run {
        tab,
        at,
        page,
        html,
        key,
        sizes: vec![(size, scale)],
        manner,
        quick: false,
        served: Vec::new(),
        met: false,
        misses: 0,
        hear: None,
        hear_at: now,
        beat: None,
        beat_at: now,
        beaten: now,
        toil: Duration::ZERO,
        drawn: None,
        ready: false,
        settled: false,
        plain: true,
        quiet: now,
        posing: false,
        shot: None,
        screens: Vec::new(),
        stands: None,
        scroll: Vec::new(),
        picked: None,
        pick: Value::Null,
        typing: None,
        renamed: false,
        stale: false,
        hidden: None,
        frozen: false,
    }
}

/// One thing a page said.
fn heard(run: &mut Run, e: &Value, now: Instant, troubled: &mut HashSet<PageId>, out: &mut Out) {
    let inside = run.at.filter(|_| run.manner.inside.is_some());
    match e["t"].as_str().unwrap_or_default() {
        "drawn" => run.drawn = Some(now),
        "settled" => {
            run.settled = true;
            run.quiet = now;
            let lines: Vec<String> = e["lines"]
                .as_array()
                .into_iter()
                .flatten()
                .take(5)
                .map(|l| words(l, 200))
                .filter(|l| !l.is_empty())
                .collect();
            let had = if lines.is_empty() { troubled.remove(&run.page) } else { !troubled.insert(run.page.clone()) };
            // Once for each page, however often it loads.
            if had == lines.is_empty() {
                out.events.push(Event::Trouble { at: run.at, page: run.page.clone(), lines });
            }
        }
        "wrong" => {
            let line = words(&e["line"], 200);
            if !line.is_empty() {
                out.events.push(Event::Wrong { page: run.page.clone(), line });
            }
        }
        "scroll" => {
            run.scroll = e["at"]
                .as_array()
                .into_iter()
                .flatten()
                .take(8)
                .map(|s| (place(&s[0]), number(&s[1]), number(&s[2])))
                .collect();
            if !run.scroll.is_empty() {
                run.posing = false;
            }
        }
        "picked" => {
            if let Some(at) = inside {
                run.picked = picked(&e["el"]);
                out.events.push(Event::Picked { at, picked: run.picked.clone().map(Box::new) });
                out.changed = true;
            }
        }
        "at" => {
            if let Some(p) = &mut run.picked {
                (p.rect, p.look) = (rect(&e["rect"]), look(&e["look"]));
                out.changed = true;
            }
        }
        "typing" => {
            run.typing = (e["on"] == true).then(|| Typing { place: e["place"] == true, caret: rect(&e["caret"]) });
            out.changed = true;
        }
        "typed" => {
            if let (Some(at), Some(n)) = (run.at, place(&e["n"])) {
                (run.plain, run.posing) = (false, false);
                out.events.push(Event::Typed {
                    at,
                    n: n as usize,
                    was: words(&e["was"], 20_000),
                    text: words(&e["text"], 20_000),
                });
            }
        }
        _ => {}
    }
}

impl Run {
    /// Draws it as large as `s` shows it: its size at once, its sharpness when the zoom is still.
    fn fit(&mut self, host: &mut BrowserHost, s: &Shown, ui_scale: f32, still: bool, now: Instant) {
        let size = s.size;
        if whole(size) != whole(self.size()) {
            (self.posing, self.quiet) = (false, now);
        }
        if s.inside.is_some() && self.shot.is_none() {
            self.posing = false;
        }
        let scale = if self.posing || self.shot.is_some() {
            fitted(size, PICTURE)
        } else if still {
            fitted(size, s.zoom * ui_scale)
        } else {
            fitted(size, self.scale())
        };
        if self.sizes.last().is_some_and(|(had, k)| *had == size && (k - scale).abs() < 0.01) {
            return;
        }
        self.sizes.push((size, scale));
        if self.sizes.len() > 8 {
            self.sizes.remove(0);
        }
        host.embed_resize(self.tab, size[0], size[1], scale);
    }

    /// Why this page has to go, when it has to.
    fn trouble(&mut self, host: &mut BrowserHost, now: Instant, out: &mut Out) -> Option<&'static str> {
        let Some(tab) = host.tab(self.tab) else { return Some("The browser closed it.") };
        if tab.load_error.as_deref() == Some("page_crashed") {
            return Some("It crashed.");
        }
        if self.served.is_empty() {
            return tab.refusal.is_some().then_some("This version of the browser engine can't show designs.");
        }
        if self.served.len() > 6 {
            return Some("It keeps loading itself again.");
        }
        if self.misses > TRIES {
            return Some("It left its own page.");
        }
        // One that's held still has nothing to say.
        if self.frozen || self.hidden.is_some() && self.settled {
            if let Some(req) = self.beat.take() {
                host.cancel_cdp(req);
            }
            return None;
        }
        if let Some(req) = self.beat {
            let Some(reply) = host.take_cdp_response(req) else {
                return out.past(now, self.beat_at, ANSWER).then_some("It stopped answering, so it was stopped.");
            };
            (self.beat, self.beat_at) = (None, now + SOON / 2);
            let said = answered(&reply)?;
            let [heap, elements, busy] = [0, 1, 2].map(|i| said[i].as_f64().unwrap_or_default());
            let since = now.saturating_duration_since(std::mem::replace(&mut self.beaten, now));
            let young = self.served.last().is_some_and(|at| now.saturating_duration_since(*at) < TOIL);
            if !young && heap < HEAP / 4.0 && elements < ELEMENTS / 4.0 {
                self.beat_at = now + BEAT;
            }
            if heap > HEAP {
                return Some("It used too much memory, so it was stopped.");
            }
            if elements > ELEMENTS {
                return Some("It has too many elements, so it was stopped.");
            }
            self.toil =
                if self.settled && busy > since.as_millis() as f64 * 0.8 { self.toil + since } else { Duration::ZERO };
            if self.toil >= TOIL {
                return Some("It never stops working, so it was stopped.");
            }
        } else if now >= self.beat_at {
            (self.beat, self.beat_at) = (self.ask(host, "beat()"), now);
            out.wake_in(if self.beat.is_some() { ANSWER } else { AGAIN });
            return None;
        }
        out.wake_in(self.beat_at.saturating_duration_since(now));
        None
    }
}

/// What the pointer does in a page.
#[derive(Clone, Copy, Debug)]
pub(crate) enum Pointer {
    Move,
    Leave,
    Button { button: PointerButton, up: bool, clicks: u32 },
}

/// What can be done with an element whole.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Part {
    Remove,
    Copy,
    Before,
    After,
}

/// What becomes of a key pressed inside a design.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Taken {
    Yes,
    /// It does this to what's picked.
    Part(Part),
    /// It's the board's, or the app's.
    No,
    /// It leaves the design.
    Leave,
    /// The keyboard goes on to the keys beside what's picked.
    Beside,
    /// The clipboard goes to the page in this tab.
    Paste(u64),
}

/// The element that has the keyboard while someone is inside a design.
pub(crate) fn focus_key(at: At) -> String {
    format!("board-design-{}", at.1)
}

/// What an input method writes, for the design that has the keyboard.
pub(crate) fn ime(s: &mut Molly, ime: &Ime) -> bool {
    let Molly { designs, browser, .. } = s;
    designs.live.focused.is_some_and(|at| designs.live.ime(&mut browser.host, at, ime))
}

/// `surface` with all a page needs while someone is inside it. The board keeps its zoom, the
/// middle button and the app's chords.
pub(crate) fn hands(s: &Molly, at: At, surface: El) -> El {
    let live = &s.designs.live;
    let trying = live.front(at).is_some_and(|r| r.manner.inside == Some(Inside::Try));
    let caret = live.front(at).and_then(|r| r.typing).filter(|_| live.focused == Some(at)).map(|t| t.caret);
    fn pointer(s: &mut Molly, at: At, to: Pointer, p: [f32; 2], mods: Mods) {
        s.designs.live.pointer(&mut s.browser.host, at, to, p, mods);
    }
    fn key(s: &mut Molly, at: At, ev: &KeyEvent, down: bool, tx: &mut rune::Tx) -> bool {
        match s.designs.live.key(&mut s.browser.host, at, ev, down) {
            Taken::No => return false,
            Taken::Yes => tx.live_only(),
            Taken::Leave => crate::board::input::leave_design(s, at.0, tx),
            Taken::Part(what) => crate::board::design::rearrange(s, at.0, what),
            Taken::Beside => tx.focus(crate::board::design::first_key(s, at.0), true),
            Taken::Paste(tab) => tx.read_clipboard(move |s: &mut Molly, content, _| {
                s.browser.host.paste_host_clipboard(tab, content.text())
            }),
        }
        true
    }
    let surface = surface
        .key(focus_key(at))
        .focusable(true)
        .no_focus_ring()
        .cursor(live.cursor(&s.browser.host, at))
        // Where the window puts what an input method offers.
        .children(caret.map(|[x, y, w, h]| {
            el().key("design-caret").absolute(x, y).size(w.max(1.0), h.max(1.0)).a11y_hidden().ime_cursor()
        }))
        .on_focus_change(move |s: &mut Molly, focused, _| {
            if focused {
                s.designs.live.focus(&mut s.browser.host, at);
            } else {
                s.designs.live.blur(&mut s.browser.host, at);
            }
        })
        .on_pointer_move_local(move |s: &mut Molly, p: PointerEvent, tx| {
            pointer(s, at, Pointer::Move, [p.x, p.y], tx.mods());
            tx.live_only();
        })
        .on_hover_change(move |s: &mut Molly, over, tx| {
            if !over {
                pointer(s, at, Pointer::Leave, [0.0; 2], tx.mods());
            }
            tx.live_only();
        })
        // Its own drag, so the board never takes the press for one of its cards.
        .on_drag(move |s: &mut Molly, d: &mut Drag, tx| {
            let to = match d.phase {
                Phase::Move => Pointer::Move,
                Phase::Down | Phase::Up => {
                    Pointer::Button { button: tx.button(), up: d.phase == Phase::Up, clicks: d.clicks }
                }
            };
            pointer(s, at, to, [d.x, d.y], tx.mods());
            tx.live_only();
        })
        .on_wheel(move |s: &mut Molly, e: WheelEvent, tx| {
            let taken = s.designs.live.wheel(&mut s.browser.host, at, &e);
            if taken {
                tx.live_only();
            }
            taken
        })
        .on_key(move |s: &mut Molly, ev, tx| key(s, at, ev, true, tx))
        .on_key_up(move |s: &mut Molly, ev, tx| key(s, at, ev, false, tx));
    if !trying {
        return surface;
    }
    surface.on_secondary_press_local(move |s: &mut Molly, p: PointerEvent, tx| {
        for up in [false, true] {
            pointer(s, at, Pointer::Button { button: PointerButton::Secondary, up, clicks: 1 }, [p.x, p.y], tx.mods());
        }
    })
}

#[cfg(test)]
#[path = "live_tests.rs"]
mod tests;
