//! `board_look`: a picture of a chat's board for its agent, to see what it arranged.
//!
//! A second, short-lived Molly draws it off screen (`molly --board-picture`, `draw`), so the
//! window never waits and a board that isn't open can be seen too. That Molly knows only what
//! it's handed on stdin (`Request`), and its data folder is its own and gone when it ends. Other
//! chats are handed over by title and state alone: an agent can put any chat on its board, and a
//! look must not become a way to read one.
//!
//! What a person attaches from a board goes to the agent with the same kind of picture (`attach`),
//! and a larger one is theirs to copy or save (`take_picture`).

use std::collections::BTreeSet;
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::sync::OnceLock;
use std::time::{Duration, Instant};

use rune::{App, AppSpec, Cx, El, Tx, Waker, col};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use super::cards::{self, FAR};
use super::model::{Board, Card, CardId, Kind, bounds};
use super::{BoardKey, BoardUi, agent, view};
use crate::browser_agent::{self, Call};
use crate::design::PageId;
use crate::design::store::Store;
use crate::state::{ColorMode, Contrast, Molly};
use crate::streamer;
use crate::theme;
use crate::thread::{ContextRef, Thread, ThreadStatus};
use crate::vsx_themes::InstalledTheme;

pub(crate) const NAME: &str = "board_look";
/// What starts the Molly that draws.
pub(crate) const FLAG: &str = "--board-picture";
/// The longest side of a picture and the most pixels in it: about 1,500 tokens. Larger ones are
/// made smaller before a model sees them, and cost as much.
const FOR_AGENT: Room = Room { side: 1_400.0, pixels: 1_100_000.0, whole: 1.0 };
/// The same for a picture a person takes: words are sharp up to a board some 4,000 points wide,
/// and every graphics card can draw it in one go.
const FOR_PERSON: Room = Room { side: 8_000.0, pixels: 24_000_000.0, whole: CLOSE };
/// Around what a picture is of, in the board's points. Never fewer pixels: a design's name stands
/// over it, as large at any scale.
const AROUND: f32 = 24.0;
/// The most pixels to a point for some of a board.
const CLOSE: f32 = 2.0;
/// How long a look waits for designs that haven't been drawn at their size, and how long the
/// drawing Molly waits for pictures.
const DESIGNS: Duration = Duration::from_secs(6);
const PICTURES: Duration = Duration::from_secs(5);
/// How long the drawing Molly has before it's stopped.
const DRAWING: Duration = Duration::from_secs(15);
const DRAWING_LARGE: Duration = Duration::from_secs(60);
/// How many pictures are kept, for agents that open them by path.
const KEPT: usize = 20;

pub(crate) fn tool() -> Value {
    browser_agent::tool(
        NAME,
        "A picture of the board, or of ids close up. Costs about 1-1.5k tokens: look after bigger changes, not each one.",
        json!({ "ids": { "type": "array", "items": {} } }),
        json!([]),
    )
}

// ── What a look is of ──

/// The longest side of a picture, the most pixels in it, and the most to a point when it's of all
/// of the board.
#[derive(Clone, Copy)]
struct Room {
    side: f32,
    pixels: f32,
    whole: f32,
}

/// The part of the board a picture shows, in its points, and how many pixels a point gets.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
struct Shot {
    area: [f32; 4],
    scale: f32,
}

impl Shot {
    fn of([x, y, w, h]: [f32; 4], most: f32, room: Room) -> Shot {
        let scale = |[w, h]: [f32; 2]| most.min(room.side / w.max(h)).min((room.pixels / (w * h)).sqrt());
        let around = |by: f32| [w, h].map(|v| v + 2.0 * by);
        let by = AROUND / scale(around(AROUND)).min(1.0);
        let [w, h] = around(by);
        Shot { area: [x - by, y - by, w, h], scale: scale([w, h]) }
    }

    fn pixels(self) -> [u32; 2] {
        [self.area[2], self.area[3]].map(|v| (v * self.scale).round().max(1.0) as u32)
    }
}

/// The ids a call names that are on the board, and what it names that isn't. `None`: it's a look
/// at everything.
fn named(board: &Board, args: &Value) -> Option<(BTreeSet<CardId>, Vec<String>)> {
    let ids = args.get("ids").filter(|v| !v.is_null())?;
    let ids = ids.as_array().map_or(std::slice::from_ref(ids), Vec::as_slice);
    if ids.is_empty() {
        return None;
    }
    let (mut there, mut missing) = (BTreeSet::new(), Vec::new());
    for v in ids {
        let said = v.as_str().map_or_else(|| v.to_string(), |v| v.trim().to_owned());
        match said.parse().ok().filter(|id| board.get(*id).is_some()) {
            Some(id) => {
                there.insert(id);
            }
            None => missing.push(said),
        }
    }
    Some((there, missing))
}

/// `ids` with what the groups among them hold, what the arrows among them join, and every arrow
/// that joins two of them.
pub(super) fn with_arrows(board: &Board, ids: &BTreeSet<CardId>) -> BTreeSet<CardId> {
    let ends = |c: &Card| match &c.kind {
        Kind::Arrow { from, to, .. } => Some([from.card(), to.card()]),
        _ => None,
    };
    let joined = board.cards.iter().filter(|c| ids.contains(&c.id)).filter_map(ends).flatten().flatten();
    let mut all = board.with_held(&ids.iter().copied().chain(joined).collect());
    let joins = |c: &&Card| ends(c).is_some_and(|ends| ends.iter().all(|end| end.is_some_and(|id| all.contains(&id))));
    let arrows: Vec<CardId> = board.cards.iter().filter(joins).map(|c| c.id).collect();
    all.extend(arrows);
    all
}

/// What one look shows.
#[derive(Debug)]
struct Shown {
    ids: BTreeSet<CardId>,
    /// How many things the board has, when these are only some of them.
    of: Option<usize>,
    missing: Vec<String>,
    shot: Shot,
    /// The designs in it that haven't been drawn at their size.
    undrawn: Vec<(CardId, PageId, [f32; 2])>,
    /// The designs in it that went wrong, or haven't run, and what's known of that.
    trouble: Vec<(CardId, String)>,
    chats: bool,
}

impl Shown {
    fn new(s: &Molly, key: BoardKey, args: &Value, room: Room) -> Result<Shown, String> {
        let board = s.board(key).ok_or("That chat is gone.")?;
        let (ids, of, missing) = match named(board, args) {
            None => (board.cards.iter().map(|c| c.id).collect(), None, Vec::new()),
            Some((ids, _)) if ids.is_empty() => {
                return Err("None of those ids are on the board. board_read lists them.".into());
            }
            Some((ids, missing)) => (with_arrows(board, &ids), Some(board.cards.len()), missing),
        };
        let cards: Vec<&Card> = board.cards.iter().filter(|c| ids.contains(&c.id)).collect();
        let drawn = |c: &Card| [c.x, c.y, c.w, cards::shown_height(s, key, c)];
        let wires = board.wires();
        let area = bounds(cards.iter().filter_map(|c| match c.kind {
            Kind::Arrow { .. } => wires.of(c, drawn).map(|wire| wire.bounds()),
            _ => Some(drawn(c)),
        }));
        let shot = Shot::of(area.ok_or("The board is empty.")?, if of.is_some() { CLOSE } else { room.whole }, room);
        let store = &s.designs.store;
        let undrawn = cards
            .iter()
            .filter_map(|c| match &c.kind {
                Kind::Design { page: Some(page), .. } if store.html(page).is_some() => {
                    Some((c.id, page.clone(), [c.w, c.h]))
                }
                _ => None,
            })
            .filter(|(_, page, size)| {
                store.pictured(page, *size).is_none_or(|(_, there)| there != size.map(f32::round))
            })
            .collect();
        let trouble = cards
            .iter()
            .filter_map(|c| match &c.kind {
                Kind::Design { page: Some(page), .. } => Some((c.id, s.design_trouble(page)?)),
                _ => None,
            })
            .collect();
        let chats = cards.iter().any(|c| matches!(c.kind, Kind::Chat { .. }));
        Ok(Shown { of, missing, shot, undrawn, trouble, chats, ids })
    }

    /// What the agent reads beside the picture at `path`, `size` pixels large.
    fn said(&self, size: [u32; 2], path: &Path) -> String {
        let [x, y, w, h] = self.shot.area.map(|v| v.round() as i32);
        let scale = size[0] as f32 / self.shot.area[2];
        let what = match self.of {
            None => format!("Everything on the board ({})", self.ids.len()),
            Some(all) => format!("{} of the {all} things on the board", self.ids.len()),
        };
        let mut out = format!(
            "{what}. The top left is {x},{y} on the board, the picture is {w}×{h} points at {} px a point.",
            (scale * 1_000.0).round() / 1_000.0
        );
        if !self.missing.is_empty() {
            out.push_str(&format!(" Not on the board: {}.", self.missing.join(", ")));
        }
        if scale < FAR {
            out.push_str(" That small, things show only their first line. Give ids to see some close up.");
        }
        if self.chats {
            out.push_str(" Chats are shown without their messages.");
        }
        if !self.undrawn.is_empty() {
            let ids: Vec<String> = self.undrawn.iter().map(|(id, ..)| id.to_string()).collect();
            out.push_str(&format!(
                " Not drawn yet, or drawn at an earlier size: design {}. Look again later.",
                ids.join(", ")
            ));
        }
        for (id, trouble) in &self.trouble {
            out.push_str(&format!("\nDesign {id}: {trouble}"));
        }
        out.push_str(&format!("\nThe picture: {}", path.display()));
        out
    }
}

// ── What the drawing Molly is handed ──

/// A chat as another chat's agent may see it: `board_read` says no more.
#[derive(Debug, Serialize, Deserialize)]
struct Chat {
    id: usize,
    title: String,
    agent: String,
    status: String,
}

impl Chat {
    fn of(t: &Thread) -> Chat {
        let status = if t.archived { "archived" } else { agent::status(t) };
        Chat { id: t.id, title: t.title.clone(), agent: t.provider.clone(), status: status.into() }
    }

    /// A chat whose card says just this: the words a busy chat has for what it does are the line
    /// under its title.
    fn stand_in(self) -> Thread {
        let mut t = Thread::new(self.id, self.title, None);
        t.provider = self.agent;
        t.status = ThreadStatus::Working;
        t.agent_status = Some(self.status[..1].to_uppercase() + &self.status[1..]);
        t
    }
}

/// Everything the drawing Molly gets to know.
#[derive(Debug, Serialize, Deserialize)]
struct Request {
    shot: Shot,
    board: Board,
    chats: Vec<Chat>,
    dark: bool,
    contrast: Contrast,
    theme: Option<InstalledTheme>,
    /// Email addresses are blurred, as they are for the person.
    streamer_mode: bool,
    /// Where designs' pictures are.
    designs: Option<PathBuf>,
}

impl Request {
    fn new(s: &Molly, key: BoardKey, shown: &Shown) -> Option<Request> {
        let board = s.board(key)?;
        let mut cards: Vec<Card> = board.cards.iter().filter(|c| shown.ids.contains(&c.id)).cloned().collect();
        // A note's tile has the name of what came with it, not what's in it.
        for c in &mut cards {
            if let Kind::Note { context, .. } = &mut c.kind {
                context.iter_mut().for_each(|ctx| ctx.body.clear());
            }
        }
        let on_it = |t: &&Thread| cards.iter().any(|c| matches!(c.kind, Kind::Chat { chat } if chat == t.id));
        let dark = s.is_dark(s.theme_reveal.seen.get().is_some_and(|seen| seen.system_dark));
        Some(Request {
            shot: shown.shot,
            chats: s.threads.iter().filter(on_it).map(Chat::of).collect(),
            board: Board { open: true, last: board.last, cards, view: None },
            dark,
            contrast: s.contrast(),
            theme: s.themes_in_use()[usize::from(dark)].cloned(),
            streamer_mode: s.settings.streamer_mode,
            designs: s.designs.store.dir().map(Path::to_owned),
        })
    }

    /// A Molly with this board as its new chat's, and nothing else.
    fn open(self) -> Molly {
        let mut s = Molly::default();
        for p in &mut s.providers {
            p.path = None;
        }
        s.settings.color_mode = if self.dark { ColorMode::Dark } else { ColorMode::Light };
        s.settings.contrast = self.contrast;
        s.settings.streamer_mode = self.streamer_mode;
        s.settings.themes[usize::from(self.dark)] = self.theme.as_ref().map(|theme| theme.id.clone());
        s.vsx_themes.installed = self.theme.into_iter().collect();
        if let Some(dir) = self.designs {
            s.designs.store = Store::at(dir);
        }
        s.threads = self.chats.into_iter().map(Chat::stand_in).collect();
        s.new_board = self.board;
        s.boards.insert(None, BoardUi::default());
        s
    }
}

// ── The drawing Molly ──

static SHOT: OnceLock<Shot> = OnceLock::new();

/// The data folder of the drawing Molly that is process `pid`.
fn root(pid: u32) -> PathBuf {
    std::env::temp_dir().join(format!("molly-look-{pid}"))
}

/// `molly --board-picture --snap FILE --settle --size WxH --scale 1`: draws the board on stdin to
/// FILE and ends. Rune reads its own part of that line. Called before any thread exists.
pub(crate) fn draw() -> i32 {
    let root = root(std::process::id());
    // SAFETY: nothing else runs yet.
    unsafe { std::env::set_var(rune::dirs::ROOT_ENV, &root) };
    let mut said = String::new();
    let read = std::io::stdin().read_to_string(&mut said).map_err(|e| e.to_string());
    let done =
        read.and_then(|_| serde_json::from_str::<Request>(&said).map_err(|e| e.to_string())).and_then(|request| {
            SHOT.set(request.shot).ok();
            App::new(AppSpec {
                setup: Some(setup),
                poll: Some(poll),
                ..AppSpec::new("Board", (800.0, 600.0), Molly::default, page)
            })
            .init(move || request.open())
            .settle_ready(PICTURES, Molly::pictures_landed)
            .try_run()
        });
    let _ = std::fs::remove_dir_all(&root);
    match done {
        Ok(()) => 0,
        Err(why) => {
            eprintln!("molly {FLAG}: {why}");
            1
        }
    }
}

fn setup(s: &mut Molly, waker: Waker) {
    s.images = rune::ImageCache::new(waker.clone());
    s.jobs.set_waker(waker);
}

fn poll(s: &mut Molly, t: f64, tx: &mut Tx) -> bool {
    s.ui_scale = tx.scale();
    s.poll_board_files(t, tx) | s.sync_pictures()
}

/// The board as the app draws it, without what stands over it.
fn page(s: &Molly, cx: &mut Cx<Molly>) -> El {
    let (Some(shot), Some(ui)) = (SHOT.get(), s.boards.get(&None)) else { return col() };
    let size = cx.window_size();
    theme::on_solid(s, || {
        streamer::begin(s, cx);
        let dark = s.is_dark(cx.system_dark());
        let k = theme::kit(dark, true);
        ui.size.set([size.0, size.1]);
        let at = view::Place {
            scale: shot.scale,
            zero: [-shot.area[0] * shot.scale, -shot.area[1] * shot.scale],
            picture: true,
        };
        col().w_full().h_full().fill(theme::board_ground(&theme::colors(dark))).child(view::canvas(
            s,
            None,
            &s.new_board,
            ui,
            at,
            &k,
            dark,
        ))
    })
}

// ── The app's side ──

const NO: &str = "Molly couldn't draw the board.";

/// Has `request` drawn, in no more than `time`: where the picture is, and its size in pixels.
/// Never on the UI thread.
fn drawn(request: &Request, time: Duration) -> Result<(PathBuf, [u32; 2]), String> {
    // The program that runs the tests isn't Molly.
    if cfg!(test) {
        return Err(NO.into());
    }
    let handed = serde_json::to_vec(request).map_err(|_| NO)?;
    let path = browser_agent::shot_path("board").ok_or("Molly has nowhere to keep the picture.")?;
    let [w, h] = request.shot.pixels();
    let mut child = crate::desktop::command(std::env::current_exe().map_err(|_| NO)?)
        .args([FLAG, "--settle", "--scale", "1", "--size", &format!("{w}x{h}"), "--snap"])
        .arg(&path)
        .stdin(Stdio::piped())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .map_err(|_| NO)?;
    // Written beside the wait: one that never reads would hold a large board up for good.
    if let Some(mut to) = child.stdin.take() {
        std::thread::spawn(move || to.write_all(&handed));
    }
    let began = Instant::now();
    let ended = loop {
        match child.try_wait() {
            Ok(None) if began.elapsed() < time => std::thread::sleep(Duration::from_millis(15)),
            Ok(ended) => break ended,
            Err(_) => break None,
        }
    };
    if ended.is_none() {
        let _ = child.kill();
        let _ = child.wait();
        let _ = std::fs::remove_dir_all(root(child.id()));
        let _ = std::fs::remove_file(&path);
        return Err("Drawing the board took too long. Try less of it.".into());
    }
    if !path.exists() {
        return Err(NO.into());
    }
    forget_old(&path);
    Ok((path, [w, h]))
}

/// `drawn`, small enough for an agent.
fn drawn_small(request: &Request) -> Result<(PathBuf, [u32; 2]), String> {
    let (path, drawn) = drawn(request, DRAWING)?;
    let (png, size) = std::fs::read(&path).ok().and_then(browser_agent::fitted).ok_or(NO)?;
    if size != drawn {
        std::fs::write(&path, png).map_err(|_| NO)?;
    }
    Ok((path, size))
}

/// Removes all but the newest pictures beside `path`. Their names go by time.
fn forget_old(path: &Path) {
    let Some(files) = path.parent().and_then(|dir| std::fs::read_dir(dir).ok()) else { return };
    let mut all: Vec<PathBuf> = files
        .flatten()
        .map(|f| f.path())
        .filter(|p| p.file_name().is_some_and(|name| name.to_string_lossy().starts_with("board-")))
        .collect();
    all.sort();
    for old in all.iter().rev().skip(KEPT) {
        let _ = std::fs::remove_file(old);
    }
}

/// Keeps a picture for as long as a chat, draft or board has it, like one pasted there.
fn keep(shot: &Path) -> Option<String> {
    let dir = crate::agent::pasted_dir()?;
    std::fs::create_dir_all(&dir).ok()?;
    let to = dir.join(format!("board-{}.png", uuid::Uuid::now_v7()));
    std::fs::rename(shot, &to).ok()?;
    crate::attachment_image::record_copy(&to);
    Some(to.to_string_lossy().into_owned())
}

/// What a person attached from the board `from`, on its way to the draft that waits for `picture`.
#[derive(Clone)]
struct Attached {
    picture: uuid::Uuid,
    from: BoardKey,
    ids: Value,
    about: ContextRef,
}

/// A picture a person takes of a board, or of `ids` on it: to a file, or else the clipboard.
#[derive(Clone)]
struct Taken {
    from: BoardKey,
    ids: Value,
    to: Option<PathBuf>,
}

impl Taken {
    /// Puts the picture `made` where it goes. Never on the UI thread.
    fn put(&self, made: Result<(PathBuf, [u32; 2]), String>) -> Result<Option<rune::ClipboardImage>, String> {
        let (path, _) = made?;
        let put = match &self.to {
            Some(to) => std::fs::copy(&path, to).map(|_| None).map_err(|e| e.to_string()),
            None => std::fs::read(&path).map_err(|e| e.to_string()).and_then(|png| {
                rune::ClipboardImage::from_png(png).ok_or_else(|| "It’s too large to copy.".into()).map(Some)
            }),
        };
        let _ = std::fs::remove_file(&path);
        put
    }

    fn landed(&self, s: &mut Molly, put: Result<Option<rune::ClipboardImage>, String>) {
        match put {
            Ok(Some(picture)) => s.pending_picture = Some(picture),
            Ok(None) => s.notify("Picture saved"),
            Err(why) => {
                s.notify(format!("Couldn’t {} the picture. {why}", if self.to.is_some() { "save" } else { "copy" }))
            }
        }
    }
}

/// Who a look is for.
#[derive(Clone)]
enum For {
    Agent(Call),
    Draft(Box<Attached>),
    Person(Box<Taken>),
}

impl For {
    fn board(&self) -> BoardKey {
        match self {
            For::Agent(call) => Some(call.thread),
            For::Draft(it) => it.from,
            For::Person(it) => it.from,
        }
    }

    fn shown(&self, s: &Molly) -> Result<Shown, String> {
        let (args, room) = match self {
            For::Agent(call) => (&call.args, FOR_AGENT),
            For::Draft(it) => (&it.ids, FOR_AGENT),
            For::Person(it) => (&it.ids, FOR_PERSON),
        };
        Shown::new(s, self.board(), args, room)
    }

    /// There's no picture, and `why`.
    fn fail(self, s: &mut Molly, why: String) {
        match self {
            For::Agent(call) => call.answer(Err(why)),
            For::Draft(it) => s.land_attached(*it, None),
            For::Person(it) => it.landed(s, Err(why)),
        }
    }
}

/// The looks agents and drafts wait for, and since when. One is drawn at a time; the rest wait.
#[derive(Default)]
pub(crate) struct Looks {
    waiting: Vec<(For, Instant)>,
    /// The pages they wait for, and the size each has to be drawn at.
    wanted: Vec<(PageId, [f32; 2])>,
    drawing: bool,
}

impl Looks {
    /// The first look that's ready: the designs it shows are drawn, or have taken too long.
    fn next(&mut self, s: &mut Molly) -> Option<(For, Shown)> {
        self.wanted.clear();
        let mut next = None;
        for (whose, since) in std::mem::take(&mut self.waiting) {
            let shown = match whose.shown(s) {
                Ok(shown) => shown,
                Err(why) => {
                    whose.fail(s, why);
                    continue;
                }
            };
            let ready = shown.undrawn.is_empty() || since.elapsed() >= DESIGNS;
            if !ready {
                self.wanted.extend(shown.undrawn.iter().map(|(_, page, size)| (page.clone(), *size)));
            }
            if ready && !self.drawing && next.is_none() {
                next = Some((whose, shown));
            } else {
                self.waiting.push((whose, since));
            }
        }
        next
    }
}

impl Molly {
    /// `board_look`: answered once its picture is drawn.
    pub(crate) fn agent_board_look(&mut self, call: Call) {
        self.wait_for_look(For::Agent(call));
    }

    /// Attaches `ids` of a board to the draft in the chat box: `about` says what they are, and a
    /// picture of them is drawn to go with it.
    pub(super) fn attach(&mut self, from: BoardKey, ids: &BTreeSet<CardId>, about: ContextRef) {
        let picture = uuid::Uuid::now_v7();
        self.preparing_attachments.push(picture);
        self.wait_for_look(For::Draft(Box::new(Attached { picture, from, ids: json!({ "ids": ids }), about })));
    }

    /// Takes a picture of `ids` on a board, or of all of it for none: to the file `to`, or else the
    /// clipboard.
    pub(super) fn take_picture(&mut self, from: BoardKey, ids: &BTreeSet<CardId>, to: Option<PathBuf>) {
        self.wait_for_look(For::Person(Box::new(Taken { from, ids: json!({ "ids": ids }), to })));
    }

    /// What was attached is in its draft from here on, with its picture if there is one.
    fn land_attached(&mut self, it: Attached, picture: Option<String>) {
        let mut spare = picture.clone();
        if let Some((_, context)) = self.draft_waiting_for(it.picture) {
            match context.iter_mut().find(|c| c.same_target(&it.about)) {
                // Attached again: one is enough, with the picture as it is now.
                Some(there) => {
                    if picture.is_some() {
                        spare = std::mem::replace(&mut there.picture, picture.clone());
                    }
                }
                None => {
                    context.push(ContextRef { picture: picture.clone(), ..it.about });
                    spare = None;
                }
            }
            if picture.is_none() {
                self.notify("Molly couldn’t draw this part of the board, so it was added without its picture.");
            }
        }
        if let Some(path) = spare {
            self.discard_unused_image(&path);
        }
    }

    fn wait_for_look(&mut self, whose: For) {
        self.browser_agent.looks.waiting.push((whose, Instant::now()));
        self.step_looks();
        if self.browser_agent.looks.wanted.is_empty() {
            return;
        }
        // Nothing else may wake Molly once it has waited long enough.
        if let (_, Some(wake)) = self.jobs.sender() {
            std::thread::spawn(move || {
                std::thread::sleep(DESIGNS);
                wake();
            });
        }
    }

    /// Moves the looks along, on every poll. Whether one began.
    pub(crate) fn step_looks(&mut self) -> bool {
        let mut looks = std::mem::take(&mut self.browser_agent.looks);
        let before = looks.wanted.clone();
        let next = looks.next(self);
        for (page, size) in looks.wanted.iter().filter(|want| !before.contains(want)) {
            self.designs.live.picture_of(page.clone(), *size);
        }
        self.browser_agent.looks = looks;
        let Some((whose, shown)) = next else { return false };
        let Some(request) = Request::new(self, whose.board(), &shown) else { return false };
        self.browser_agent.looks.drawing = true;
        let started = self.try_spawn_job({
            let whose = whose.clone();
            move || {
                let landed: Box<dyn FnOnce(&mut Molly) + Send> = match whose {
                    For::Agent(call) => {
                        call.answer(drawn_small(&request).map(|(path, size)| json!({ "text": shown.said(size, &path), "image": { "path": path, "mime": "image/png" } })));
                        Box::new(|_| {})
                    }
                    For::Draft(it) => {
                        let picture = drawn_small(&request).ok().and_then(|(path, _)| keep(&path));
                        Box::new(|s| s.land_attached(*it, picture))
                    }
                    For::Person(it) => {
                        let put = it.put(drawn(&request, DRAWING_LARGE));
                        Box::new(move |s| it.landed(s, put))
                    }
                };
                Box::new(|s| {
                    s.browser_agent.looks.drawing = false;
                    landed(s);
                    s.step_looks();
                })
            }
        });
        if !started {
            self.browser_agent.looks.drawing = false;
            whose.fail(self, "Molly couldn't start drawing the board.".into());
        }
        started
    }
}

#[cfg(test)]
mod tests {
    use super::super::agent::tests::{Answer, call, chats, mine, text};
    use super::super::model::{End, Heads};
    use super::*;
    use crate::thread::{ApprovalState, Item};

    /// Molly with looks held where the drawing Molly would start.
    fn board() -> Molly {
        let mut s = chats();
        s.defer_jobs();
        s
    }

    fn note(s: &mut Molly, words: &str, x: f32) -> CardId {
        mine(s, Kind::note(words), [x, 0.0, 240.0, 40.0])
    }

    fn arrow(s: &mut Molly, from: CardId, to: CardId) -> CardId {
        mine(
            s,
            Kind::Arrow { from: End::Card(from), to: End::Card(to), text: String::new(), heads: Heads::default() },
            [0.0, 0.0, 40.0, 40.0],
        )
    }

    fn look(s: &mut Molly, args: Value) -> Answer {
        call(s, NAME, args)
    }

    fn shown(s: &Molly, args: Value) -> Shown {
        Shown::new(s, Some(1), &args, FOR_AGENT).expect("something to look at")
    }

    fn ids(s: &Molly, args: Value) -> Vec<CardId> {
        shown(s, args).ids.into_iter().collect()
    }

    #[test]
    fn a_picture_is_never_larger_than_who_its_for_can_use() {
        for size in [[40.0, 40.0], [600.0, 400.0], [9_000.0, 700.0], [500.0, 20_000.0], [6_000.0, 6_000.0]] {
            for (most, room) in [(FOR_AGENT.whole, FOR_AGENT), (CLOSE, FOR_AGENT), (CLOSE, FOR_PERSON)] {
                let shot = Shot::of([-50.0, 80.0, size[0], size[1]], most, room);
                let [w, h] = shot.pixels();
                assert!(w.max(h) <= room.side as u32 && (w * h) as f32 <= room.pixels * 1.01, "{size:?}: {w}×{h}");
                assert!(shot.scale <= most);
                // Room for the name over a design at the top, which is 22 pixels tall at any scale.
                let around = -50.0 - shot.area[0];
                assert!(around >= AROUND && around * shot.scale >= 22.0, "{size:?}: {around} around at {}", shot.scale);
            }
        }
        assert_eq!(
            Shot::of([0.0, 0.0, 200.0, 100.0], CLOSE, FOR_AGENT),
            Shot { area: [-24.0, -24.0, 248.0, 148.0], scale: 2.0 }
        );
    }

    #[test]
    fn a_look_at_some_things_has_what_they_hold_and_the_arrows_between_them() {
        let mut s = board();
        let (a, b, c) = (note(&mut s, "a", 0.0), note(&mut s, "b", 400.0), note(&mut s, "c", 800.0));
        let (ab, bc) = (arrow(&mut s, a, b), arrow(&mut s, b, c));
        assert_eq!(ids(&s, json!({})), [a, b, c, ab, bc]);
        assert_eq!(ids(&s, json!({ "ids": [] })), [a, b, c, ab, bc], "none named is everything");
        assert_eq!(ids(&s, json!({ "ids": [a, b] })), [a, b, ab]);
        assert_eq!(ids(&s, json!({ "ids": [a, c] })), [a, c]);
        assert_eq!(ids(&s, json!({ "ids": [bc] })), [b, c, bc], "an arrow brings what it joins");
        assert_eq!(ids(&s, json!({ "ids": a.to_string() })), [a], "as text, and without a list");
        let group = mine(&mut s, Kind::Group { title: "Both".into() }, [-40.0, -60.0, 700.0, 200.0]);
        assert_eq!(ids(&s, json!({ "ids": [group] })), [a, b, ab, group]);
    }

    #[test]
    fn a_look_at_nothing_says_so_at_once() {
        let mut s = board();
        let answer = look(&mut s, json!({}));
        assert_eq!(text(answer).unwrap_err(), "The board is empty.");
        note(&mut s, "a", 0.0);
        let answer = look(&mut s, json!({ "ids": [77] }));
        assert!(text(answer).unwrap_err().starts_with("None of those ids"));
        assert!(!s.browser_agent.looks.drawing);
    }

    #[test]
    fn the_answer_says_what_the_picture_is_of() {
        let mut s = board();
        let a = note(&mut s, "a", 0.0);
        note(&mut s, "b", 9_000.0);
        let whole = shown(&s, json!({}));
        let said = whole.said(whole.shot.pixels(), Path::new("/shots/board-1.png"));
        assert!(said.starts_with("Everything on the board (2). The top left is -"), "{said}");
        assert!(
            said.contains("only their first line") && said.ends_with("\nThe picture: /shots/board-1.png"),
            "{said}"
        );
        assert!(!said.contains("Chats"), "{said}");
        let one = shown(&s, json!({ "ids": [a, 77] }));
        let said = one.said(one.shot.pixels(), Path::new("/shots/board-2.png"));
        assert!(said.starts_with("1 of the 2 things on the board. The top left is -24,-24 on the board"), "{said}");
        assert!(said.contains("at 2 px a point. Not on the board: 77."), "{said}");
        assert!(!said.contains("first line"), "{said}");
    }

    #[test]
    fn other_chats_are_handed_over_without_what_was_said_in_them() {
        let mut s = board();
        let t = &mut s.threads[1];
        t.provider = "codex".into();
        t.status = ThreadStatus::Waiting;
        t.streaming = "HALF-AN-ANSWER".into();
        t.preparing = Some("PREPARING".into());
        t.agent_status = Some("BUSY-WITH".into());
        t.items.extend([
            Item::Assistant { text: "THE-LAST-ANSWER".into() },
            Item::Approval {
                request_id: "REQUEST".into(),
                tool: "Bash".into(),
                summary: "THE-QUESTION".into(),
                detail: "ITS-COMMAND".into(),
                state: ApprovalState::Pending,
                options: Vec::new(),
                diffs: Vec::new(),
                choice: None,
            },
        ]);
        s.window_text.insert(crate::panes::text_key(2), rune::TextEdit::new("A-DRAFT"));
        s.threads.push(Thread::new(3, "NOT-ON-THE-BOARD".into(), None));
        mine(&mut s, Kind::Chat { chat: 2 }, [0.0, 0.0, 320.0, 248.0]);
        let one = shown(&s, json!({}));
        let request = serde_json::to_string(&Request::new(&s, Some(1), &one).unwrap()).unwrap();
        for private in [
            "HALF-AN-ANSWER",
            "PREPARING",
            "BUSY-WITH",
            "THE-LAST-ANSWER",
            "REQUEST",
            "Bash",
            "THE-QUESTION",
            "ITS-COMMAND",
            "A-DRAFT",
            "NOT-ON-THE-BOARD",
        ] {
            assert!(!request.contains(private), "{private} in {request}");
        }
        assert!(one.said([10, 10], Path::new("p")).contains("Chats are shown without their messages."));
        let part = s.board_part(Some(1), &one.ids, true);
        assert!(
            part.contains("“Fix the cart” (chat 2, ") && !part.contains("BUSY-WITH") && !part.contains("Bash"),
            "{part}"
        );
        // What's drawn from it says what `board_read` says.
        let drawn = serde_json::from_str::<Request>(&request).unwrap().open();
        let [t] = &drawn.threads[..] else { panic!("one chat") };
        assert_eq!((t.id, &*t.title, &*t.provider, &t.items[..]), (2, "Fix the cart", "codex", &[][..]));
        assert_eq!(t.activity_detail(true), "Needs input");
        assert_eq!(drawn.new_board.cards, s.threads[0].board.cards);
    }

    #[test]
    fn a_look_waits_for_the_designs_it_shows() {
        let mut s = board();
        let page = s.designs.store.keep("<h1>Hello</h1>").unwrap();
        let size = [390.0, 844.0];
        let design = mine(
            &mut s,
            Kind::Design { page: Some(page.clone()), title: String::new(), was: Vec::new() },
            [0.0, 0.0, size[0], size[1]],
        );
        let a = note(&mut s, "a", 600.0);
        let answer = look(&mut s, json!({}));
        assert_eq!(s.browser_agent.looks.wanted, [(page.clone(), size)]);
        // One of something else needn't wait.
        let other = look(&mut s, json!({ "ids": [a] }));
        assert_eq!((s.browser_agent.looks.waiting.len(), s.browser_agent.looks.drawing), (1, true));
        assert!(shown(&s, json!({})).said([10, 10], Path::new("p")).contains(&format!("design {design}.")));
        s.designs.store.keep_picture(&page, size, b"png").unwrap();
        assert!(!s.step_looks(), "the other is still being drawn");
        assert!(s.browser_agent.looks.wanted.is_empty());
        s.browser_agent.looks.drawing = false;
        assert!(s.step_looks());
        assert!(s.browser_agent.looks.waiting.is_empty() && s.browser_agent.looks.drawing);
        assert!(answer.try_recv().is_err() && other.try_recv().is_err(), "both are with the drawing Molly");
    }

    #[test]
    fn a_picture_a_person_takes_goes_to_the_clipboard_or_their_file() {
        let mut s = board();
        let (a, _) = (note(&mut s, "a", 0.0), note(&mut s, "b", 3_000.0));
        let of = |s: &Molly, ids: Value| {
            For::Person(Box::new(Taken { from: Some(1), ids: json!({ "ids": ids }), to: None })).shown(s).unwrap()
        };
        let (one, all) = (of(&s, json!([a])), of(&s, json!([])));
        assert_eq!(
            (one.ids.len(), one.shot.scale, all.ids.len(), all.shot.scale),
            (1, 2.0, 2, 2.0),
            "sharp, even all of it"
        );
        s.take_picture(Some(1), &BTreeSet::new(), None);
        assert!(s.browser_agent.looks.drawing, "it's being drawn");

        let dir = std::env::temp_dir().join(format!("molly-taken-{}", uuid::Uuid::now_v7()));
        std::fs::create_dir_all(&dir).unwrap();
        let png = rune::ClipboardImage::from_rgba(2, 2, &[200; 16]).unwrap().png().to_vec();
        let drawn = |to: Option<PathBuf>| {
            let made = dir.join("board-1.png");
            std::fs::write(&made, &png).unwrap();
            let it = Taken { from: Some(1), ids: json!({}), to };
            let put = it.put(Ok((made.clone(), [2, 2])));
            assert!(!made.exists(), "nothing is left behind");
            (it, put)
        };
        let (it, put) = drawn(None);
        it.landed(&mut s, put);
        assert_eq!(s.pending_picture.take().map(|p| p.png().to_vec()), Some(png.clone()));
        let to = dir.join("Launch.png");
        let (it, put) = drawn(Some(to.clone()));
        it.landed(&mut s, put);
        assert_eq!(
            (std::fs::read(&to).unwrap(), s.toast.take().unwrap().message),
            (png.clone(), "Picture saved".into())
        );
        let (it, put) = drawn(Some(dir.join("gone/Launch.png")));
        it.landed(&mut s, put);
        assert!(
            s.pending_picture.is_none() && s.toast.take().unwrap().message.starts_with("Couldn’t save the picture. ")
        );
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn a_look_stops_waiting_for_designs_that_never_come() {
        let mut s = board();
        let page = s.designs.store.keep("<p>Slow</p>").unwrap();
        mine(
            &mut s,
            Kind::Design { page: Some(page), title: String::new(), was: Vec::new() },
            [0.0, 0.0, 390.0, 844.0],
        );
        let _answer = look(&mut s, json!({}));
        assert!(!s.step_looks());
        s.browser_agent.looks.waiting[0].1 -= DESIGNS;
        assert!(s.step_looks());
        assert!(s.browser_agent.looks.wanted.is_empty());
    }

    #[test]
    fn looks_are_drawn_one_at_a_time_and_a_deleted_chats_is_answered() {
        let mut s = board();
        note(&mut s, "a", 0.0);
        let _first = look(&mut s, json!({}));
        let second = look(&mut s, json!({}));
        assert_eq!((s.browser_agent.looks.waiting.len(), s.browser_agent.looks.drawing), (1, true));
        s.delete_thread(1);
        s.poll_browser_agent();
        assert_eq!(second.try_recv().unwrap().unwrap_err(), "That chat is gone.");
        assert!(s.browser_agent.looks.waiting.is_empty());
    }

    #[test]
    fn what_is_attached_waits_for_its_picture_and_takes_it_along() {
        let mut s = board();
        let a = note(&mut s, "a", 0.0);
        let about = || ContextRef::new(crate::thread::ContextKind::Board, "a", "Board", "note 1: a");
        s.attach(Some(1), &BTreeSet::from([a]), about());
        assert!(s.browser_agent.looks.drawing && s.composer_context.is_empty());
        assert_eq!(s.preparing_attachments.len(), 1, "the message waits for it");
        let shot = |n: usize| {
            let path = std::env::temp_dir().join(format!("molly-attached-{}-{n}.png", uuid::Uuid::now_v7()));
            std::fs::write(&path, b"png").unwrap();
            keep(&path).unwrap()
        };
        let land = |s: &mut Molly, picture: uuid::Uuid, path: Option<String>| {
            s.land_attached(Attached { picture, from: Some(1), ids: json!({}), about: about() }, path)
        };
        let first = shot(1);
        let due = s.preparing_attachments[0];
        land(&mut s, due, Some(first.clone()));
        assert_eq!((s.preparing_attachments.len(), s.composer_context.len()), (0, 1));
        let sent = crate::thread::Prompt::of("Build it", &s.composer_files, &s.composer_context);
        assert_eq!(sent.files.iter().map(|f| &f.path).collect::<Vec<_>>(), [&first]);
        assert!(
            sent.files[0].image.is_some()
                && sent.text.contains(&format!("attached as {}.", sent.files[0].name))
                && sent.text.ends_with("Build it"),
            "{}",
            sent.text
        );

        // The same again is one attachment with the newer picture, and none is left behind.
        let second = shot(2);
        s.attach(Some(1), &BTreeSet::from([a]), about());
        let due = s.preparing_attachments[0];
        land(&mut s, due, Some(second.clone()));
        assert_eq!(s.composer_context.iter().filter_map(|c| c.picture.as_ref()).collect::<Vec<_>>(), [&second]);
        assert!(!Path::new(&first).exists() && Path::new(&second).exists());
        s.remove_context(0);
        assert!(!Path::new(&second).exists());

        // One taken out before its picture came leaves nothing, and one that can't be drawn still goes.
        let late = shot(3);
        land(&mut s, uuid::Uuid::now_v7(), Some(late.clone()));
        assert!(s.composer_context.is_empty() && !Path::new(&late).exists());
        s.attach(Some(1), &BTreeSet::from([a]), about());
        let due = s.preparing_attachments[0];
        land(&mut s, due, None);
        assert!(s.composer_context[0].picture.is_none() && s.toast.is_some());
        assert!(!s.composer_context[0].for_agent().contains("picture"));
    }

    #[test]
    fn only_the_newest_pictures_are_kept() {
        let dir = std::env::temp_dir().join(format!("molly-looks-{}", uuid::Uuid::now_v7()));
        std::fs::create_dir_all(&dir).unwrap();
        for n in 100..100 + KEPT + 3 {
            std::fs::write(dir.join(format!("board-{n}.png")), "").unwrap();
        }
        std::fs::write(dir.join("shot-1.png"), "").unwrap();
        forget_old(&dir.join("board-122.png"));
        let mut left: Vec<String> =
            std::fs::read_dir(&dir).unwrap().flatten().map(|f| f.file_name().to_string_lossy().into_owned()).collect();
        left.sort();
        assert_eq!((left.len(), &*left[0], &*left[KEPT]), (KEPT + 1, "board-103.png", "shot-1.png"));
        let _ = std::fs::remove_dir_all(&dir);
    }
}
