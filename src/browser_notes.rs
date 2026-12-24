//! Comments on a page for the chat. In comment mode every click on an element, dragged region or
//! drawing leaves a numbered pin and a short comment; they gather in a list (`browser_notes_view.rs`)
//! until the person adds the ticked ones to the chat box together.
//!
//! The comments live here, one [`Set`] for each browser tab and chat. The page only draws pins:
//! `browser_notes.js` runs on the verified document, takes the whole state with `apply` and
//! answers through `next`, a promise it keeps until something happens. Everything it says is a
//! page's word, so it can propose a mark or a place and nothing else.

use std::cell::Cell;
use std::collections::{HashSet, VecDeque};
use std::sync::Arc;
use std::time::{Duration, Instant};

use rune::{Key, KeyEvent, TextEdit, Tx};
use serde_json::{Value, json};

use crate::browser::{Browser, NOTE_KEY, SURFACE_KEY};
use crate::browser_agent::Devtools;
use crate::browser_annotate::{context_ref, save_picture};
use crate::browser_document::{self as document, Document};
use crate::browser_pick::{is_page, snippet};
use crate::state::Molly;

/// Most comments kept for one tab and chat.
pub const MAX_NOTES: usize = 40;
/// The longest a page may take to stand for its picture.
const PICTURE_WAIT: Duration = Duration::from_secs(4);
/// A picture's longest edge, in pixels: every provider takes it, and it still reads.
const PICTURE_EDGE: f64 = 2000.0;
const NO_PICTURE: &str = "Molly couldn’t take a picture of that part of the page. Your comment is saved without it.";
const SCRIPT: &str = include_str!("browser_notes.js");

/// What a press on the page does.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Tool {
    /// The page gets its own clicks; the pins stay.
    Use,
    #[default]
    Point,
    Draw,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    Element,
    Region,
    Drawing,
    /// The visible page as a whole: a picture and no pin.
    Page,
}

/// What a comment points at: enough to say it to the agent, and to find it again after a reload.
#[derive(Clone, Debug, PartialEq)]
pub struct Mark {
    pub kind: Kind,
    /// The way back to the element, exact but long, with its tag and first words to check it by.
    path: String,
    tag: String,
    words: String,
    /// The pin's place across and down the element or box (0 to 1).
    at: [f32; 2],
    /// A region or drawing in its element: across and wide by the element's width, down and tall
    /// in page points.
    area: Option<[f32; 4]>,
    /// Each line's points across and down that box.
    pub strokes: Vec<Vec<[f32; 2]>>,
    /// A short selector and the words on it, for the agent.
    pub selector: String,
    pub name: String,
    pub text: String,
}

impl Mark {
    fn page() -> Self {
        Self {
            kind: Kind::Page,
            path: String::new(),
            tag: String::new(),
            words: String::new(),
            at: [0.0; 2],
            area: None,
            strokes: Vec::new(),
            selector: String::new(),
            name: String::new(),
            text: String::new(),
        }
    }

    /// The element in a few words: `button "Sign in"`.
    pub fn element(&self) -> String {
        let said = if self.name.is_empty() { &self.text } else { &self.name };
        if said.is_empty() { self.tag.clone() } else { format!("{} \"{}\"", self.tag, snippet(said, 40)) }
    }

    /// Whether the element says something about where the mark is (the whole page's body doesn't).
    pub fn placed(&self) -> bool {
        !self.tag.is_empty() && !matches!(self.tag.as_str(), "body" | "html")
    }

    /// What the comment is on, for its row, its card and its chip.
    pub fn label(&self) -> String {
        let drawings = match self.strokes.len() {
            0 => None,
            1 => Some("1 drawing".to_owned()),
            n => Some(format!("{n} drawings")),
        };
        match (self.kind, drawings) {
            (Kind::Element, _) => self.element(),
            (Kind::Region, Some(d)) => format!("Region with {d}"),
            (Kind::Region, None) => "Marked region".to_owned(),
            (Kind::Drawing, d) => d.unwrap_or_else(|| "Drawing".to_owned()),
            (Kind::Page, _) => "Visible page".to_owned(),
        }
    }

    fn pictured(&self) -> bool {
        self.kind != Kind::Element
    }

    /// Reads a mark out of a page's event; `None` for one that makes no sense.
    fn read(v: &Value) -> Option<Self> {
        let kind = match v["kind"].as_str()? {
            "element" => Kind::Element,
            "region" => Kind::Region,
            "drawing" => Kind::Drawing,
            _ => return None,
        };
        let (anchor, about) = (&v["anchor"], &v["about"]);
        let path = anchor["path"].as_str().filter(|p| !p.is_empty() && p.len() <= 4000)?;
        let area = match numbers::<4>(&v["box"], 1e6) {
            Some(a) if a[2] > 0.0 && a[3] > 0.0 => Some(a),
            _ if kind == Kind::Element => None,
            _ => return None,
        };
        Some(Self {
            kind,
            path: path.to_owned(),
            tag: clean(&anchor["tag"], 40),
            words: anchor["text"].as_str().map(|t| t.chars().take(80).collect()).unwrap_or_default(),
            at: numbers::<2>(&v["at"], 1.0)?,
            area,
            strokes: strokes(&v["strokes"]),
            // A backtick would end the code the agent reads it in.
            selector: clean(&about["selector"], 300).replace('`', ""),
            name: clean(&about["name"], 80),
            text: clean(&about["text"], 160),
        })
    }
}

/// `N` finite numbers, each held within `limit` either way.
fn numbers<const N: usize>(v: &Value, limit: f64) -> Option<[f32; N]> {
    let list = v.as_array().filter(|a| a.len() == N)?;
    let mut out = [0.0; N];
    for (slot, n) in out.iter_mut().zip(list) {
        *slot = n.as_f64().filter(|n| n.is_finite())?.clamp(-limit, limit) as f32;
    }
    Some(out)
}

fn strokes(v: &Value) -> Vec<Vec<[f32; 2]>> {
    let points = |s: &Value| -> Vec<[f32; 2]> {
        s.as_array().into_iter().flatten().take(400).filter_map(|p| numbers::<2>(p, 1e4)).collect()
    };
    v.as_array().into_iter().flatten().take(40).map(points).filter(|s| !s.is_empty()).collect()
}

/// A page's words on one line, without anything that could pass for Molly's own framing around
/// them or turn the text about.
fn clean(v: &Value, max: usize) -> String {
    let plain: String = v
        .as_str()
        .unwrap_or_default()
        .chars()
        .filter(
            |c| !matches!(c, '\u{200b}'..='\u{200f}' | '\u{202a}'..='\u{202e}' | '\u{2060}'..='\u{2069}' | '\u{feff}'),
        )
        .map(|c| if c.is_control() { ' ' } else { c })
        .collect();
    snippet(&plain, max).replace("</", "< /")
}

/// Whether a comment's element is on the page now.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Place {
    #[default]
    Here,
    /// Still there, but folded away or scrolled out of its pane.
    Hidden,
    Gone,
}

/// A picture of the page as it was marked, kept in memory until its comment goes to the chat.
#[derive(Clone, PartialEq)]
pub struct Picture(pub Arc<[u8]>);

impl std::fmt::Debug for Picture {
    fn fmt(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
        write!(f, "Picture({} bytes)", self.0.len())
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct Note {
    pub id: u64,
    pub url: String,
    pub title: String,
    pub mark: Mark,
    pub text: String,
    /// Ticked: goes to the chat with the rest.
    pub on: bool,
    pub picture: Option<Picture>,
    pub place: Place,
    /// The page script's own number for a mark it just made; it knows older ones by `id`.
    fresh: u32,
}

impl Note {
    fn on(id: u64, url: &str, mark: &Value, text: &str) -> Option<Self> {
        let mark = Mark::read(mark)?;
        Some(Self {
            id,
            url: url.to_owned(),
            title: String::new(),
            mark,
            text: text.to_owned(),
            on: true,
            picture: None,
            place: Place::Here,
            fresh: 0,
        })
    }
}

/// The comment being written: a new mark, or one opened again.
pub struct Open {
    pub id: u64,
    /// A mark that joins the list only once it's saved.
    pub new: Option<Note>,
    /// Its box and its pin on the page (page points): `x, y, w, h, pin x, pin y`.
    pub at: Option<[f32; 6]>,
    /// Edited in its row of the list, not on a card by its pin.
    pub in_list: bool,
    /// Lines were added, so the picture is out of date.
    redrawn: bool,
}

impl Open {
    /// Editing a comment in its row of the list.
    pub(crate) fn row(id: u64) -> Self {
        Self { id, new: None, at: None, in_list: true, redrawn: false }
    }
}

/// One tab's comments for one chat (`None` is a chat not started yet).
pub struct Set {
    pub tab: u64,
    pub chat: Option<usize>,
    /// Comment mode is on: the toolbar shows and the page has its pins.
    pub on: bool,
    pub tool: Tool,
    pub list: bool,
    pub notes: Vec<Note>,
    pub open: Option<Open>,
    pub edit: TextEdit,
    /// The comment under the pointer, on the page or in the list.
    pub lit: Option<u64>,
    /// Waiting for the last picture before going to the chat.
    adding: bool,
}

impl Set {
    pub(crate) fn new(tab: u64, chat: Option<usize>) -> Self {
        Self {
            tab,
            chat,
            on: true,
            tool: Tool::Point,
            list: false,
            notes: Vec::new(),
            open: None,
            edit: TextEdit::new(""),
            lit: None,
            adding: false,
        }
    }

    pub fn ticked(&self) -> usize {
        self.notes.iter().filter(|n| n.on).count()
    }

    /// The open comment, whether or not it's in the list yet.
    pub fn opened(&self) -> Option<&Note> {
        let open = self.open.as_ref()?;
        open.new.as_ref().or_else(|| self.notes.iter().find(|n| n.id == open.id))
    }

    /// The comments as they'd go to the chat, with the one being written if it has words. Their
    /// pictures are only in memory.
    pub(crate) fn contexts(&self) -> Vec<crate::thread::ContextRef> {
        let writing = self.open.as_ref().map(|open| open.id);
        let begun = self.open.as_ref().and_then(|open| open.new.as_ref()).filter(|_| !self.edit.text.trim().is_empty());
        self.notes
            .iter()
            .chain(begun)
            .map(|n| {
                crate::half_written::with_note(
                    context_ref(n, None),
                    if writing == Some(n.id) { &self.edit.text } else { &n.text },
                )
            })
            .collect()
    }

    /// The number on a comment's pin.
    pub fn number(&self, id: u64) -> usize {
        self.notes.iter().position(|n| n.id == id).unwrap_or(self.notes.len()) + 1
    }

    /// Puts a finished comment in the list, for scenes and tests.
    pub(crate) fn keep(&mut self, id: u64, url: &str, mark: &Value, text: &str) {
        self.notes.extend(Note::on(id, url, mark, text));
    }

    /// Opens a new comment with its box and pin at `at`, for scenes and tests.
    pub(crate) fn draft(&mut self, id: u64, url: &str, mark: &Value, at: [f32; 6]) {
        self.open = Some(Open { id, new: Note::on(id, url, mark, ""), at: Some(at), in_list: false, redrawn: false });
    }

    /// Closes the open comment, keeping what was typed. A new one with no words is kept only when
    /// the person asked for it (`keep_empty`): a stray click leaves nothing. Returns the comment
    /// that wants a new picture.
    fn settle(&mut self, keep_empty: bool) -> Option<u64> {
        let open = self.open.take()?;
        let words = std::mem::replace(&mut self.edit, TextEdit::new("")).text.trim().to_owned();
        let shoot = match open.new {
            Some(_) if words.is_empty() && !keep_empty => return None,
            Some(note) => {
                let pictured = note.mark.pictured();
                self.notes.push(Note { text: words, ..note });
                pictured
            }
            None => {
                let note = self.notes.iter_mut().find(|n| n.id == open.id)?;
                note.text = words;
                open.redrawn
            }
        };
        self.lit = None;
        shoot.then_some(open.id)
    }
}

/// Comments taken off a page, so ⌘Z can put them back.
#[derive(Clone, Debug, PartialEq)]
pub struct Taken {
    tab: u64,
    chat: Option<usize>,
    /// The page the tab was on, to open it again if it was closed.
    url: String,
    /// Each comment and where it was in the list.
    notes: Vec<(usize, Note)>,
}

pub fn count(n: usize) -> String {
    if n == 1 { "1 comment".to_owned() } else { format!("{n} comments") }
}

/// The page on screen, as the engine reports it.
#[derive(Clone, Debug, PartialEq)]
pub struct Shown {
    pub tab: u64,
    pub url: String,
    pub title: String,
    pub loading: bool,
    /// Drawn and running: not the start page, not one that failed to load.
    pub usable: bool,
}

/// Two addresses of one page: only the fragment differs, and it isn't a route.
pub(crate) fn same_page(a: &str, b: &str) -> bool {
    fn page(url: &str) -> &str {
        match url.split_once('#') {
            Some((page, tail)) if !tail.starts_with(['/', '!']) => page,
            _ => url,
        }
    }
    page(a) == page(b)
}

enum Stage {
    Finding(Document),
    Installing(u64),
    Ready,
}

#[derive(Clone, Copy, Debug, PartialEq)]
enum Ask {
    Apply,
    Alive,
    Walk,
    Other,
    /// The page clears for a picture of this comment.
    Pose(u64),
    Shoot(u64),
}

/// The script in one page, from finding the document to taking it out again.
struct Link {
    tab: u64,
    chat: Option<usize>,
    /// What it was drawn for; a stand-in's page draws nothing.
    look: Option<(bool, bool)>,
    /// The property the script keeps itself under: nothing a page could be looking for.
    key: String,
    doc: String,
    stage: Stage,
    next: Option<u64>,
    asked: Vec<(u64, Ask)>,
    /// What the page was last told, and the comments it has.
    told: String,
    known: HashSet<u64>,
    /// The latest mark taken from it.
    seen: u32,
    was_loading: bool,
}

impl Link {
    fn call(&mut self, dev: &mut impl Devtools, what: &str, ask: Ask) -> Result<(), String> {
        let req = document::call(dev, self.tab, &self.doc, &format!("this[{}]?.{what}", json!(self.key)))?;
        self.asked.push((req, ask));
        Ok(())
    }

    /// Takes the script out of the page and forgets it.
    fn close(mut self, dev: &mut impl Devtools) {
        match self.stage {
            Stage::Finding(doc) => dev.discard(doc.req),
            Stage::Installing(req) => dev.discard(req),
            Stage::Ready => {}
        }
        for req in self.next.take().into_iter().chain(self.asked.drain(..).map(|(req, _)| req)) {
            dev.discard(req);
        }
        if self.doc.is_empty() {
            return;
        }
        if let Ok(req) = document::call(dev, self.tab, &self.doc, &format!("this[{}]?.remove()", json!(self.key))) {
            dev.discard(req);
        }
        document::release(dev, self.tab, &self.doc);
    }
}

/// What one [`Notes::step`] leaves for the window.
#[derive(Default)]
pub struct Out {
    pub changed: bool,
    pub toast: Option<String>,
    /// The comment field should take the keyboard.
    pub focus: bool,
    /// Something new to show came from the person's press on the page.
    pub pressed: bool,
    /// Words for a screen reader.
    pub say: Option<String>,
    /// The page a comment asked for is another one.
    pub go: Option<String>,
    /// The pictures are in: the ticked comments can go to the chat.
    pub add: bool,
    /// Bring this row of the list into view.
    pub row: Option<u64>,
    pub wake: Option<Duration>,
}

#[derive(Default)]
pub struct Notes {
    pub sets: Vec<Set>,
    /// The chat on screen, kept by [`Molly::sync_notes`].
    pub chat: Option<usize>,
    /// The next chat's number at the last look: a chat from here on just started.
    from: usize,
    /// Molly's look, as last drawn: dark, and Reduce Motion.
    pub look: Cell<(bool, bool)>,
    link: Option<Link>,
    /// Pages that wouldn't take the script since the last load.
    tries: u32,
    last_id: u64,
    /// Comments waiting for their picture, the first one being taken since `posed`.
    poses: VecDeque<u64>,
    posed: Option<Instant>,
    /// Asks for the page, sent when the script is ready.
    wants: Vec<(String, Ask)>,
    /// A comment to show once its page is here, and whether Molly has gone to that page.
    jump: Option<(u64, bool)>,
    /// Comments in tabs that closed, for undo.
    pub closed: Vec<Taken>,
    spare: TextEdit,
}

impl Notes {
    pub fn find(&self, tab: u64, chat: Option<usize>) -> Option<&Set> {
        self.sets.iter().find(|s| s.tab == tab && s.chat == chat)
    }

    fn here(&mut self, tab: Option<u64>) -> Option<&mut Set> {
        let (tab, chat) = (tab?, self.chat);
        self.sets.iter_mut().find(|s| s.tab == tab && s.chat == chat)
    }

    fn id(&mut self) -> u64 {
        self.last_id += 1;
        self.last_id
    }

    fn want(&mut self, what: impl Into<String>, ask: Ask) {
        self.wants.push((what.into(), ask));
    }

    /// Stands in for a page that has taken the script, for scenes without an engine.
    pub(crate) fn stand_in(&mut self, tab: u64) {
        self.last_id = 99;
        self.link = Some(Link {
            tab,
            chat: self.chat,
            look: None,
            key: "stand-in".to_owned(),
            doc: "page".to_owned(),
            stage: Stage::Ready,
            next: Some(0),
            asked: Vec::new(),
            told: String::new(),
            known: HashSet::new(),
            seen: 0,
            was_loading: false,
        });
    }

    /// Whether the page is ready for clicks in comment mode.
    pub fn ready(&self) -> bool {
        matches!(self.link, Some(Link { stage: Stage::Ready, .. }))
    }

    fn settle(&mut self, tab: Option<u64>, keep_empty: bool) {
        if let Some(id) = self.here(tab).and_then(|s| s.settle(keep_empty)) {
            self.poses.push_back(id);
        }
    }

    /// Follows the chat on screen. A new chat's comments go with it once it starts, and a deleted
    /// chat's go with it too.
    fn follow(&mut self, chat: Option<usize>, started: bool, exists: impl Fn(usize) -> bool) {
        if self.chat != chat {
            if started && self.chat.is_none() {
                for set in self.sets.iter_mut().filter(|s| s.chat.is_none()) {
                    set.chat = chat;
                }
                if let Some(link) = self.link.as_mut().filter(|l| l.chat.is_none()) {
                    link.chat = chat;
                }
            }
            self.chat = chat;
        }
        self.sets.retain(|s| s.chat.is_none_or(&exists));
    }

    /// Moves the script, its pins and their pictures along. `page` is what's on screen.
    pub fn step(&mut self, dev: &mut impl Devtools, page: Option<&Shown>) -> Out {
        let mut out = Out::default();
        let chat = self.chat;
        if self.link.as_ref().is_some_and(|l| l.look.is_none()) {
            self.poses.clear();
            return out;
        }
        // A set left behind waits for the person again, not for a picture.
        for set in self.sets.iter_mut().filter(|s| s.chat != chat || page.is_none_or(|p| p.tab != s.tab)) {
            set.adding = false;
        }
        // A comment saved while leaving still gets its picture before the page is let go.
        let set_on = |n: &Self, tab| {
            n.find(tab, chat).is_some_and(|s| s.on || s.notes.iter().any(|note| n.poses.contains(&note.id)))
        };
        let target = page.filter(|p| p.usable && set_on(self, p.tab));
        let stale = |l: &Link| {
            target.is_none_or(|p| p.tab != l.tab)
                || l.chat != chat
                || l.look.is_some_and(|look| look != self.look.get())
        };
        if self.link.as_ref().is_some_and(stale) {
            self.unlink(dev);
        }
        let Some(page) = target else {
            self.forget_poses(&mut out);
            return out;
        };
        // A comment left open on a page that's gone keeps its words in the list.
        let left = |s: &&mut Set| {
            !page.loading
                && s.open.as_ref().is_some_and(|o| !o.in_list)
                && s.opened().is_some_and(|n| !same_page(&n.url, &page.url))
        };
        if self.here(Some(page.tab)).filter(left).is_some() {
            self.settle(Some(page.tab), false);
            out.changed = true;
        }
        if page.loading {
            self.tries = 0;
        }
        if self.advance(dev, page, &mut out).is_err() {
            self.unlink(dev);
            out.changed = true;
            self.tries += 1;
            // Leaving a page ends its script with an error, so the next one gets a few goes.
            if self.tries > 3 {
                self.tries = 0;
                self.forget_poses(&mut out);
                if let Some(set) = self.here(Some(page.tab)) {
                    set.on = false;
                    set.list = false;
                }
                out.toast = Some("Molly couldn’t put comments on this page. Reload it and try again.".to_owned());
            }
        }
        if let Some(since) = self.posed {
            let left = PICTURE_WAIT.saturating_sub(since.elapsed());
            if left.is_zero() {
                self.drop_pose(&mut out);
                self.want("unshoot()", Ask::Other);
            }
            out.wake = Some(left.max(Duration::from_millis(50)));
        }
        if self.poses.is_empty()
            && let Some(set) = self.here(Some(page.tab)).filter(|s| s.adding)
        {
            set.adding = false;
            out.add = true;
            out.changed = true;
        }
        out
    }

    fn unlink(&mut self, dev: &mut impl Devtools) {
        self.posed = None;
        self.wants.clear();
        if let Some(link) = self.link.take() {
            // Every place it gave is from a page that may be gone.
            for set in self.sets.iter_mut().filter(|s| s.tab == link.tab) {
                set.lit = None;
                let open = set.open.as_mut();
                let fresh = open.into_iter().filter_map(|o| {
                    o.at = None;
                    o.new.as_mut()
                });
                for note in set.notes.iter_mut().chain(fresh) {
                    note.fresh = 0;
                }
            }
            link.close(dev);
        }
    }

    /// Pictures that can't be taken any more; the comments keep their words.
    fn forget_poses(&mut self, out: &mut Out) {
        while !self.poses.is_empty() {
            self.drop_pose(out);
        }
    }

    fn drop_pose(&mut self, out: &mut Out) {
        self.poses.pop_front();
        self.posed = None;
        out.toast = Some(NO_PICTURE.to_owned());
        out.changed = true;
    }

    fn advance(&mut self, dev: &mut impl Devtools, page: &Shown, out: &mut Out) -> Result<(), String> {
        let Some(link) = self.link.as_mut() else {
            if page.loading {
                return Ok(());
            }
            let doc = Document::start(dev, page.tab)?;
            self.link = Some(Link {
                tab: page.tab,
                chat: self.chat,
                look: Some(self.look.get()),
                key: format!("_{:x}", u128::from_le_bytes(random())),
                doc: String::new(),
                stage: Stage::Finding(doc),
                next: None,
                asked: Vec::new(),
                told: String::new(),
                known: HashSet::new(),
                seen: 0,
                was_loading: false,
            });
            return Ok(());
        };
        match &mut link.stage {
            Stage::Finding(doc) => {
                let Some(id) = doc.poll(dev)? else { return Ok(()) };
                link.doc = id;
                let look = crate::theme::annotate_css(self.look.get().0);
                let look = json!({ "ink": look.ink, "tint": look.tint, "dim": look.dim, "number": look.number, "ring": look.ring, "shadow": look.shadow });
                let script = format!("({})(this, {}, {look})", SCRIPT.trim(), json!(link.key));
                link.stage = Stage::Installing(document::call(dev, link.tab, &link.doc, &script)?);
                return Ok(());
            }
            Stage::Installing(req) => {
                let Some(reply) = dev.take(*req) else { return Ok(()) };
                if value(reply)? != Value::Bool(true) {
                    return Err("no script in the page".to_owned());
                }
                link.stage = Stage::Ready;
                out.changed = true;
            }
            Stage::Ready => {}
        }
        // A finished load may have brought a new document without a word to the old one's script.
        if std::mem::replace(&mut link.was_loading, page.loading) && !page.loading {
            link.call(dev, "next && true", Ask::Alive)?;
        }
        if let Some(req) = link.next
            && let Some(reply) = dev.take(req)
        {
            link.next = None;
            let events = value(reply)?;
            let events = events.as_array().ok_or("no script in the page")?;
            for event in events.iter().take(200) {
                self.hear(event, page, out);
            }
        }
        self.answers(dev, page, out)?;
        self.jump_to(page, out);
        self.tell(dev, page, out)?;
        let link = self.link.as_mut().expect("checked above");
        if link.next.is_none() {
            link.next = Some(document::call(dev, link.tab, &link.doc, &format!("this[{}]?.next()", json!(link.key)))?);
        }
        Ok(())
    }

    /// Takes one thing the page says happened.
    fn hear(&mut self, event: &Value, page: &Shown, out: &mut Out) {
        let id = event["id"].as_u64().unwrap_or(0);
        let new_id = self.last_id + 1;
        match event["t"].as_str() {
            Some("mark") => {
                let fresh = event["mark"].as_u64().unwrap_or(0) as u32;
                if let Some(link) = &mut self.link {
                    link.seen = link.seen.max(fresh);
                }
                self.settle(Some(page.tab), false);
                out.changed = true;
                let Some(mark) = Mark::read(event) else { return };
                let at = numbers::<6>(&event["where"], 1e6);
                let Some(set) = self.here(Some(page.tab)) else { return };
                if set.notes.len() >= MAX_NOTES {
                    out.toast =
                        Some(format!("{MAX_NOTES} comments is the most for one page. Add some to the chat first."));
                    return;
                }
                let note = Note {
                    id: new_id,
                    url: page.url.clone(),
                    title: page.title.clone(),
                    mark,
                    text: String::new(),
                    on: true,
                    picture: None,
                    place: Place::Here,
                    fresh,
                };
                set.open = Some(Open { id: new_id, new: Some(note), at, in_list: false, redrawn: false });
                set.list = false;
                set.lit = None;
                self.last_id = new_id;
                (out.focus, out.pressed) = (true, true);
            }
            Some("strokes") => {
                let drawn = strokes(&event["strokes"]);
                let mark = event["mark"].as_u64().unwrap_or(0) as u32;
                let Some(set) = self.here(Some(page.tab)) else { return };
                let Some(open) = set.open.as_mut() else { return };
                if open.id != id && open.new.as_ref().is_none_or(|n| mark == 0 || n.fresh != mark) || drawn.is_empty() {
                    return;
                }
                let note = match open.new.as_mut() {
                    Some(note) => Some(note),
                    None => set.notes.iter_mut().find(|n| n.id == id),
                };
                if let Some(note) = note {
                    note.mark.strokes = drawn;
                    open.redrawn = true;
                    (out.changed, out.focus) = (true, true);
                }
            }
            Some("where") => {
                let Some(set) = self.here(Some(page.tab)) else { return };
                let place = match event["state"].as_str() {
                    Some("here") => Place::Here,
                    Some("hidden") => Place::Hidden,
                    _ => Place::Gone,
                };
                if let Some(note) = set.notes.iter_mut().find(|n| n.id == id) {
                    note.place = place;
                }
                // A card whose element went away stays where it last was.
                if let Some(open) = set.open.as_mut().filter(|o| o.id == id) {
                    open.at = numbers::<6>(&event["at"], 1e6).or(open.at);
                    if let Some(note) = &mut open.new {
                        note.place = place;
                    }
                }
                out.changed = true;
            }
            Some("press") => {
                // Pressing the pin of the comment that's open goes back to its words.
                let open =
                    self.here(Some(page.tab)).and_then(|s| s.open.as_ref()).is_some_and(|o| o.id == id && !o.in_list);
                if open || self.edit(page.tab, id, false) {
                    (out.focus, out.pressed) = (true, true);
                }
                out.changed = true;
            }
            Some("over") => {
                let Some(set) = self.here(Some(page.tab)) else { return };
                set.lit = set.notes.iter().any(|n| n.id == id).then_some(id);
                out.row = set.lit.filter(|_| set.list);
                out.changed = true;
            }
            _ => {}
        }
    }

    /// Takes the page's answers to what Molly asked.
    fn answers(&mut self, dev: &mut impl Devtools, page: &Shown, out: &mut Out) -> Result<(), String> {
        let asked = std::mem::take(&mut self.link.as_mut().expect("linked").asked);
        for (req, ask) in asked {
            let Some(reply) = dev.take(req) else {
                self.link.as_mut().expect("linked").asked.push((req, ask));
                continue;
            };
            match ask {
                Ask::Apply | Ask::Alive => {
                    if value(reply)? != Value::Bool(true) {
                        return Err("no script in the page".to_owned());
                    }
                }
                Ask::Walk => {
                    let about = value(reply)?;
                    let name = clean(&about["name"], 80);
                    let words = if name.is_empty() { clean(&about["text"], 80) } else { name };
                    let role = clean(&about["role"], 40);
                    out.say = Some([words, role].into_iter().filter(|s| !s.is_empty()).collect::<Vec<_>>().join(", "))
                        .filter(|s| !s.is_empty());
                }
                Ask::Other => {
                    value(reply)?;
                }
                Ask::Pose(id) if self.poses.front() == Some(&id) => {
                    let posed = value(reply).ok().and_then(|v| shot(&v));
                    let link = self.link.as_mut().expect("linked");
                    match posed.and_then(|params| dev.send(page.tab, "Page.captureScreenshot", params).ok()) {
                        Some(req) => link.asked.push((req, Ask::Shoot(id))),
                        None => {
                            link.call(dev, "unshoot()", Ask::Other)?;
                            self.drop_pose(out);
                        }
                    }
                }
                Ask::Shoot(id) if self.poses.front() == Some(&id) => {
                    self.link.as_mut().expect("linked").call(dev, "unshoot()", Ask::Other)?;
                    let png = reply.ok().and_then(|v| {
                        base64::Engine::decode(&base64::engine::general_purpose::STANDARD, v["data"].as_str()?).ok()
                    });
                    match png.filter(|png| png.starts_with(b"\x89PNG\r\n\x1a\n")) {
                        Some(png) => {
                            if let Some(note) =
                                self.sets.iter_mut().flat_map(|s| s.notes.iter_mut()).find(|n| n.id == id)
                            {
                                note.picture = Some(Picture(png.into()));
                            }
                            self.poses.pop_front();
                            self.posed = None;
                            out.changed = true;
                        }
                        None => self.drop_pose(out),
                    }
                }
                Ask::Pose(_) | Ask::Shoot(_) => {}
            }
        }
        Ok(())
    }

    /// Shows the comment a row was pressed for: here, or on its own page.
    fn jump_to(&mut self, page: &Shown, out: &mut Out) {
        let Some((id, went)) = self.jump.filter(|_| !page.loading) else { return };
        let Some(note) = self.find(page.tab, self.chat).and_then(|s| s.notes.iter().find(|n| n.id == id)) else {
            self.jump = None;
            return;
        };
        if !same_page(&note.url, &page.url) {
            if !went {
                out.go = Some(note.url.clone());
                self.jump = Some((id, true));
            }
        } else if note.mark.kind == Kind::Page {
            self.jump = None;
        } else if self.link.as_ref().is_some_and(|l| l.known.contains(&id)) {
            // The page has heard of it, which it hasn't when it only just loaded.
            self.want(format!("show({id})"), Ask::Other);
            self.jump = None;
        }
    }

    /// Tells the page what changed: the tool, the comments that belong on it, and any asks.
    fn tell(&mut self, dev: &mut impl Devtools, page: &Shown, out: &mut Out) -> Result<(), String> {
        let chat = self.chat;
        let Some(set) = self.sets.iter().find(|s| s.tab == page.tab && s.chat == chat) else { return Ok(()) };
        let link = self.link.as_mut().expect("linked");
        let fresh = set.open.as_ref().and_then(|o| o.new.as_ref());
        let notes: Vec<(usize, &Note)> = set
            .notes
            .iter()
            .chain(fresh)
            .enumerate()
            .filter(|(_, n)| n.mark.kind != Kind::Page && same_page(&n.url, &page.url))
            .collect();
        let tool = match set.tool {
            Tool::Use => "use",
            Tool::Point => "note",
            Tool::Draw => "draw",
        };
        let state = (set.open.as_ref().map_or(0, |o| o.id), set.lit.unwrap_or(0), link.seen);
        let told = format!("{tool} {state:?} {:?}", notes.iter().map(|(i, n)| (i, n.id)).collect::<Vec<_>>());
        if told != link.told {
            let pins: Vec<Value> = notes
                .iter()
                .map(|(i, n)| {
                    if link.known.contains(&n.id) {
                        return json!({ "id": n.id, "n": i + 1 });
                    }
                    let kind = match n.mark.kind {
                        Kind::Element | Kind::Page => "element",
                        Kind::Region => "region",
                        Kind::Drawing => "drawing",
                    };
                    json!({
                        "id": n.id, "mark": n.fresh, "n": i + 1, "kind": kind, "at": n.mark.at, "box": n.mark.area, "strokes": n.mark.strokes,
                        "anchor": { "path": n.mark.path, "tag": n.mark.tag, "text": n.mark.words },
                    })
                })
                .collect();
            let state = json!({ "tool": tool, "open": state.0, "lit": state.1, "seen": link.seen, "still": self.look.get().1, "pins": pins });
            link.known = notes.iter().map(|(_, n)| n.id).collect();
            link.told = told;
            link.call(dev, &format!("apply({state})"), Ask::Apply)?;
        }
        for (what, ask) in self.wants.drain(..) {
            link.call(dev, &what, ask)?;
        }
        // One picture at a time, each with only its own lines on the page.
        while self.posed.is_none()
            && let Some(&id) = self.poses.front()
        {
            let Some(note) = set.notes.iter().find(|n| n.id == id && same_page(&n.url, &page.url)) else {
                self.poses.pop_front();
                out.toast = Some(NO_PICTURE.to_owned());
                continue;
            };
            let id = if note.mark.kind == Kind::Page { 0 } else { id };
            link.call(dev, &format!("shoot({id})"), Ask::Pose(note.id))?;
            self.posed = Some(Instant::now());
        }
        Ok(())
    }

    /// Opens a comment to change its words, on a card by its pin or in its row.
    fn edit(&mut self, tab: u64, id: u64, in_list: bool) -> bool {
        self.settle(Some(tab), false);
        let Some(set) = self.here(Some(tab)) else { return false };
        let Some(note) = set.notes.iter().find(|n| n.id == id) else { return false };
        set.edit = TextEdit::new(note.text.clone());
        let end = set.edit.text.len();
        set.edit.set_caret(end);
        set.open = Some(Open { id, new: None, at: None, in_list, redrawn: false });
        set.list = in_list;
        true
    }

    /// Takes comments out of a set; `None` when none were there.
    fn take(&mut self, tab: u64, url: String, which: impl Fn(&Note) -> bool) -> Option<Taken> {
        let chat = self.chat;
        let set = self.here(Some(tab))?;
        let mut notes = Vec::new();
        let mut at = 0;
        set.notes.retain(|n| {
            let out = which(n);
            if out {
                notes.push((at, Note { fresh: 0, ..n.clone() }));
            }
            at += 1;
            !out
        });
        if set.open.as_ref().is_some_and(|o| notes.iter().any(|(_, n)| n.id == o.id)) {
            set.open = None;
            set.edit = TextEdit::new("");
        }
        set.lit = None;
        set.list &= !set.notes.is_empty();
        self.poses.retain(|id| !notes.iter().any(|(_, n)| n.id == *id));
        if self.poses.is_empty() {
            self.posed = None;
        }
        (!notes.is_empty()).then_some(Taken { tab, chat, url, notes })
    }

    /// Lets go of a closed tab, keeping its comments for undo.
    pub fn close_tab(&mut self, tab: u64, url: &str) {
        self.sets.retain_mut(|set| {
            if set.tab != tab {
                return true;
            }
            set.settle(false);
            if let Some(first) = set.notes.first() {
                let url = if url.is_empty() { first.url.clone() } else { url.to_owned() };
                let notes = set.notes.drain(..).map(|n| Note { fresh: 0, ..n }).enumerate().collect();
                self.closed.push(Taken { tab, chat: set.chat, url, notes });
            }
            false
        });
    }
}

fn random() -> [u8; 16] {
    use std::hash::{BuildHasher, Hasher, RandomState};
    let word = || RandomState::new().build_hasher().finish().to_le_bytes();
    let mut out = [0; 16];
    out[..8].copy_from_slice(&word());
    out[8..].copy_from_slice(&word());
    out
}

/// What a call returned, or why it couldn't run.
fn value(reply: Result<Value, Value>) -> Result<Value, String> {
    let mut reply = reply.map_err(document::page_error)?;
    if reply.get("exceptionDetails").is_some() {
        return Err("no script in the page".to_owned());
    }
    Ok(reply.pointer_mut("/result/value").map(Value::take).unwrap_or_default())
}

/// The screenshot a posed page asks for, no larger than it needs to be.
fn shot(v: &Value) -> Option<Value> {
    let [x, y, w, h] = numbers::<4>(&v["clip"], 1e6)?.map(f64::from);
    if w < 1.0 || h < 1.0 {
        return None;
    }
    let dpr = v["dpr"].as_f64().filter(|d| d.is_finite()).unwrap_or(1.0).clamp(0.25, 8.0);
    let scale = (PICTURE_EDGE / (w.max(h) * dpr)).min(1.0);
    Some(
        json!({ "format": "png", "clip": { "x": x, "y": y, "width": w.min(8000.0), "height": h.min(8000.0), "scale": scale } }),
    )
}

impl Browser {
    /// This tab's comments for the chat on screen.
    pub fn notes_here(&self) -> Option<&Set> {
        self.notes.find(self.active?, self.notes.chat)
    }

    /// Whether comment mode is on for the page on screen.
    pub fn commenting(&self) -> bool {
        self.notes_here().is_some_and(|s| s.on)
    }

    pub(crate) fn set_here(&mut self) -> Option<&mut Set> {
        self.notes.here(self.active)
    }

    fn shown_page(&self) -> Option<Shown> {
        let t = self.active_tab()?;
        let usable = is_page(&t.url) && t.load_error.is_none();
        Some(Shown { tab: t.id, url: t.url.clone(), title: t.title.clone(), loading: t.loading, usable })
    }

    /// Page points to points on the page's surface: the page's own zoom, and a pretend device's fit.
    pub fn page_scale(&self) -> f32 {
        let Some(t) = self.active_tab() else { return 1.0 };
        let zoom = if t.zoom > 0.0 { t.zoom as f32 } else { 1.0 };
        zoom * t.emulation_info().0 as f32
    }

    /// Turns comment mode on or off. Comments not in the chat yet stay with the tab.
    pub fn toggle_notes(&mut self) -> Result<(), &'static str> {
        if self.commenting() {
            self.stop_notes();
            return Ok(());
        }
        let page = self.shown_page().filter(|p| p.usable).ok_or("Open a page before commenting on it.")?;
        let chat = self.notes.chat;
        self.notes.tries = 0;
        match self.notes.here(Some(page.tab)) {
            Some(set) => (set.on, set.tool) = (true, Tool::Point),
            None => self.notes.sets.push(Set::new(page.tab, chat)),
        }
        Ok(())
    }

    pub fn stop_notes(&mut self) {
        self.notes.settle(self.active, false);
        self.notes.jump = None;
        if let Some(set) = self.set_here() {
            (set.on, set.list, set.lit, set.adding) = (false, false, None, false);
        }
        self.notes.sets.retain(|s| s.on || !s.notes.is_empty());
    }

    pub fn note_edit(&mut self) -> &mut TextEdit {
        let (tab, chat) = (self.active, self.notes.chat);
        match self.notes.sets.iter().position(|s| Some(s.tab) == tab && s.chat == chat) {
            Some(i) => &mut self.notes.sets[i].edit,
            None => &mut self.notes.spare,
        }
    }

    /// Closes the open comment without its changes.
    pub fn cancel_note(&mut self) {
        if let Some(set) = self.set_here() {
            set.open = None;
            set.edit = TextEdit::new("");
        }
    }

    /// A comment on everything on screen, with a picture of it.
    pub fn note_page(&mut self) -> Result<(), String> {
        let Some(page) = self.shown_page().filter(|p| p.usable) else { return Ok(()) };
        self.notes.settle(self.active, false);
        if self.set_here().is_some_and(|s| s.notes.len() >= MAX_NOTES) {
            return Err(format!("{MAX_NOTES} comments is the most for one page. Add some to the chat first."));
        }
        let id = self.notes.id();
        if let Some(set) = self.set_here() {
            let note = Note {
                id,
                url: page.url,
                title: page.title,
                mark: Mark::page(),
                text: String::new(),
                on: true,
                picture: None,
                place: Place::Here,
                fresh: 0,
            };
            set.open = Some(Open { id, new: Some(note), at: None, in_list: false, redrawn: false });
            set.list = false;
        }
        Ok(())
    }

    pub fn light_note(&mut self, id: u64, on: bool) {
        if let Some(set) = self.set_here() {
            if on {
                set.lit = Some(id);
            } else if set.lit == Some(id) {
                set.lit = None;
            }
        }
    }

    /// Moves the page's outline by keyboard, or puts a comment on what it's around.
    fn walk(&mut self, ev: &KeyEvent) -> bool {
        if ev.mods != rune::Mods::default()
            || !self.notes.ready()
            || self.set_here().is_none_or(|s| s.tool != Tool::Point)
        {
            return false;
        }
        let way = match ev.key {
            Key::Down => "next",
            Key::Up => "back",
            Key::Left => "out",
            Key::Right => "in",
            Key::Enter => {
                self.notes.want("mark()", Ask::Other);
                return true;
            }
            _ => return false,
        };
        self.notes.want(format!("step('{way}')"), Ask::Walk);
        true
    }

    pub(crate) fn step_notes(&mut self) -> Out {
        if self.notes.sets.is_empty() && self.notes.link.is_none() {
            return Out::default();
        }
        let page = self.shown_page();
        let out = self.notes.step(&mut self.host, page.as_ref());
        if let Some(url) = &out.go
            && let Some(tab) = self.active
        {
            self.host.navigate(tab, url);
        }
        out
    }
}

impl Molly {
    /// Whose comments show follows the chat on screen.
    pub(crate) fn sync_notes(&mut self) {
        let chat = self.active_thread;
        // A chat numbered since the last look began in the empty chat it replaces.
        let started = chat.is_some_and(|id| id >= self.browser.notes.from);
        self.browser.notes.from = self.next_thread_id;
        if self.browser.notes.chat == chat && self.browser.notes.sets.is_empty() {
            return;
        }
        let threads = &self.threads;
        self.browser.notes.follow(chat, started, |id| threads.iter().any(|t| t.id == id));
    }

    pub fn toggle_page_notes(&mut self, tx: &mut Tx) {
        self.sync_notes();
        match self.browser.toggle_notes() {
            Ok(()) if self.browser.commenting() => tx.focus(SURFACE_KEY, false),
            Ok(()) => {}
            Err(why) => self.notify(why),
        }
    }

    pub fn note_whole_page(&mut self, tx: &mut Tx) {
        match self.browser.note_page() {
            Ok(()) => tx.focus_when_shown(NOTE_KEY, false),
            Err(why) => self.notify(why),
        }
    }

    /// Saves the open comment; the page keeps the keyboard, ready for the next one.
    pub fn save_page_note(&mut self, tx: &mut Tx) {
        let back = self.browser.set_here().and_then(|s| s.open.as_ref().map(|o| (o.id, o.in_list, o.new.is_some())));
        let Some((id, in_list, new)) = back else { return };
        self.browser.notes.settle(self.browser.active, true);
        if new && let Some(set) = self.browser.notes_here() {
            tx.announce(format!("Saved. {} on this page.", count(set.notes.len())), rune::LiveRegion::Polite);
        }
        if in_list {
            self.browser.light_note(id, true);
            tx.focus(row_key(id), true);
        } else {
            tx.focus(SURFACE_KEY, false);
        }
    }

    /// Opens or closes the list; a comment being written is saved first.
    pub fn toggle_note_list(&mut self, tx: &mut Tx) {
        self.browser.notes.settle(self.browser.active, false);
        let Some(set) = self.browser.set_here() else { return };
        set.list = !set.list && !set.notes.is_empty();
        if let Some(first) = set.notes.first().filter(|_| set.list) {
            tx.focus_when_shown(row_key(first.id), false);
        }
    }

    /// Opens a comment's words in its row, and shows its pin.
    pub fn open_page_note(&mut self, id: u64, tx: &mut Tx) {
        let Some(tab) = self.browser.active else { return };
        if self.browser.notes.edit(tab, id, true) {
            self.browser.notes.jump = Some((id, false));
            tx.focus_when_shown(NOTE_KEY, false);
        }
    }

    pub fn cancel_page_note(&mut self, tx: &mut Tx) {
        let row = self.browser.set_here().and_then(|s| s.open.as_ref()).filter(|o| o.in_list).map(|o| o.id);
        self.browser.cancel_note();
        match row {
            Some(id) => tx.focus(row_key(id), true),
            None => tx.focus(SURFACE_KEY, false),
        }
    }

    /// Removes one comment; the keyboard goes to the row that takes its place, with its ring
    /// when a key (`by_key`) removed it.
    pub fn remove_page_note(&mut self, id: u64, by_key: bool, tx: &mut Tx) {
        let next = self.browser.notes_here().and_then(|s| {
            let at = s.notes.iter().position(|n| n.id == id)?;
            s.notes.get(at + 1).or_else(|| s.notes.get(at.checked_sub(1)?)).map(|n| n.id)
        });
        self.take_page_notes(|n| n.id == id, "Removed");
        match next {
            Some(id) => tx.focus(row_key(id), by_key),
            None => tx.focus(SURFACE_KEY, false),
        }
    }

    pub fn clear_page_notes(&mut self, tx: &mut Tx) {
        self.take_page_notes(|_| true, "Cleared");
        tx.focus(SURFACE_KEY, false);
    }

    fn take_page_notes(&mut self, which: impl Fn(&Note) -> bool, did: &str) {
        let Some((tab, url)) = self.browser.active_tab().map(|t| (t.id, t.url.clone())) else { return };
        if let Some(taken) = self.browser.notes.take(tab, url, which) {
            let message = format!("{did} {}", count(taken.notes.len()));
            self.push_undo(crate::chat_org::Undo::Comments(Box::new(taken)), message);
        }
    }

    /// Puts comments back where they were, in their tab or a new one on their page.
    pub(crate) fn restore_page_notes(&mut self, taken: Taken) -> String {
        let Taken { mut tab, chat, url, notes } = taken;
        if chat.is_some_and(|id| !self.threads.iter().any(|t| t.id == id)) {
            return "Can’t restore the comments because their chat was deleted.".to_owned();
        }
        let b = &mut self.browser;
        if !b.tabs.contains(&tab) {
            let Some(new) = b.open_again(&url) else { return crate::browser::TAB_LIMIT.to_owned() };
            tab = new;
        }
        let set = match b.notes.sets.iter().position(|s| s.tab == tab && s.chat == chat) {
            Some(i) => &mut b.notes.sets[i],
            None => {
                b.notes.sets.push(Set::new(tab, chat));
                b.notes.sets.last_mut().expect("just pushed")
            }
        };
        set.on = true;
        let back = count(notes.len());
        for (at, note) in notes {
            set.notes.insert(at.min(set.notes.len()), note);
        }
        format!("Restored {back}")
    }

    /// Puts the ticked comments in the chat box, each as its own attachment with its words and,
    /// for a region, drawing or page, its picture. The rest stay in the list.
    pub fn add_page_notes(&mut self, tx: &mut Tx) {
        self.sync_notes();
        // Pointing without a word is a comment only when it's the only one.
        let alone = self.browser.notes_here().is_some_and(|s| s.ticked() == 0);
        self.browser.notes.settle(self.browser.active, alone);
        let waiting = self.browser.notes.poses.clone();
        let Some(set) = self.browser.set_here() else { return };
        // A picture still on its way goes with its comment.
        if set.notes.iter().any(|n| n.on && waiting.contains(&n.id)) {
            set.adding = true;
            return;
        }
        let remote = self
            .active_thread
            .and_then(|id| self.threads.iter().find(|t| t.id == id))
            .is_some_and(|t| t.host.is_some());
        let preparing = self.preparing_attachments.len();
        let mut room = crate::agent::MAX_ATTACHMENTS.saturating_sub(self.composer_files.len() + preparing);
        let (mut kept, mut left_out, mut unsaved, mut added) = (0, 0, 0, 0);
        let ticked: Vec<Note> =
            self.browser.notes_here().into_iter().flat_map(|s| s.notes.iter()).filter(|n| n.on).cloned().collect();
        let mut gone = Vec::new();
        for note in ticked {
            let mut file = None;
            if let Some(picture) = &note.picture {
                if remote {
                    left_out += 1;
                } else if room == 0 {
                    kept += 1;
                    continue;
                } else {
                    file = save_picture(&picture.0);
                    match &file {
                        Some(file) => {
                            room -= 1;
                            self.composer_files.push(file.clone());
                        }
                        None => unsaved += 1,
                    }
                }
            }
            let mut context = context_ref(&note, file.as_ref().map(|f| f.name.as_str()));
            context.note = note.text.clone();
            // Two comments on one element are two requests, so only a repeat is dropped.
            if !self.composer_context.contains(&context) {
                self.composer_context.push(context);
            }
            gone.push(note.id);
            added += 1;
        }
        if let Some(tab) = self.browser.active {
            self.browser.notes.take(tab, String::new(), |n| gone.contains(&n.id));
        }
        if self.browser.notes_here().is_some_and(|s| s.notes.is_empty()) {
            self.browser.stop_notes();
        } else if let Some(set) = self.browser.set_here() {
            set.list = false;
        }
        if kept > 0 {
            self.notify(format!(
                "A message takes {} files, so {} stayed on the page.",
                crate::agent::MAX_ATTACHMENTS,
                count(kept)
            ));
        } else if left_out > 0 {
            self.notify("This chat runs on another machine, so the comments were added without their pictures.");
        } else if unsaved > 0 {
            self.notify("Molly couldn’t save every picture. The comments were added without them.");
        }
        if added > 0 {
            self.show_composer(tx);
        }
    }

    /// Keys while comment mode is on: Escape steps back out, ⌘↵ adds to the chat, and with the
    /// page focused the arrows move over its elements.
    pub(crate) fn notes_key(&mut self, ev: &KeyEvent, tx: &mut Tx) -> bool {
        if !self.browser.commenting() {
            return false;
        }
        let plain = ev.mods == rune::Mods::default();
        let command = if cfg!(target_os = "macos") { ev.mods.cmd } else { ev.mods.ctrl };
        if ev.key == Key::Enter && command && !ev.mods.alt && !ev.mods.shift {
            self.add_page_notes(tx);
            return true;
        }
        if ev.key != Key::Escape || !plain {
            return false;
        }
        let Some(set) = self.browser.set_here() else { return false };
        if set.open.is_some() {
            self.cancel_page_note(tx);
        } else if set.list {
            set.list = false;
            tx.focus(PILL_KEY, true);
        } else {
            self.browser.stop_notes();
            tx.focus(SURFACE_KEY, false);
        }
        true
    }

    /// Keys on the page itself: arrows and Enter pick an element, Tab goes on to the toolbar, and
    /// typing doesn't reach the page.
    pub(crate) fn notes_page_key(&mut self, ev: &KeyEvent, tx: &mut Tx) -> bool {
        if self.browser.notes_here().is_none_or(|s| !s.on || s.tool == Tool::Use) {
            return false;
        }
        if ev.key == Key::Tab && !ev.mods.cmd && !ev.mods.ctrl && !ev.mods.alt {
            tx.focus(TOOLS_KEY, true);
            return true;
        }
        self.browser.walk(ev) || matches!(ev.key, Key::Text(_))
    }

    /// Carries out what a step of the page's comments left to do; whether anything changed.
    pub(crate) fn land_notes(&mut self, out: Out, tx: &mut Tx) -> bool {
        if out.pressed {
            tx.animated();
        }
        if out.focus {
            tx.focus_when_shown(NOTE_KEY, false);
        }
        if let Some(words) = out.say {
            tx.announce(words, rune::LiveRegion::Polite);
        }
        if let Some(id) = out.row {
            tx.scroll_into_view(row_key(id));
        }
        if out.add {
            self.add_page_notes(tx);
        }
        for taken in std::mem::take(&mut self.browser.notes.closed) {
            let message = format!("Closed a tab with {}", count(taken.notes.len()));
            self.push_undo(crate::chat_org::Undo::Comments(Box::new(taken)), message);
        }
        out.changed
    }
}

pub const PILL_KEY: &str = "browser-notes-pill";
/// The toolbar's first button, where Tab from the page lands.
pub const TOOLS_KEY: &str = "browser-notes-use";

pub fn row_key(id: u64) -> String {
    format!("browser-note-{id}")
}

#[cfg(test)]
#[path = "browser_notes_tests.rs"]
pub(crate) mod tests;
