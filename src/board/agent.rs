//! What the chat's agent can do with its board: read it, and change it as one step of Undo.
//!
//! `board_edit` works on a copy, so either all of its edits land or none do. One that would delete
//! or rewrite what the person made waits on a card in the chat, and is worked out again on the
//! board as it is once they answer.

use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;

use serde_json::{Map, Value, json};

use super::cards::art;
use super::model::{
    Author, Board, By, Card, CardId, End, Form, GAP, GROUP_HEAD, Heads, Kind, Lay, Layout, MAX_CARDS, MAX_TEXT,
    MAX_TITLE, MIN_H, NOTE_W, REACH, Side, TextSize, Tone, View, bounds, in_reading_order, snap,
};
use super::widget::Widget;
use super::{BoardKey, BoardUi, cards, input, view};
use crate::browser_agent::{Call, tool};
use crate::design::{self, PageId, source};
use crate::state::Molly;
use crate::thread::{ApprovalOption, ApprovalState, Attachment, Item, OptionKind, ShownKind, ThreadStatus};
use crate::workspace_agent::{PendingSend, SendKind, visible_text};

const MAX_EDITS: usize = 100;
/// What `board_read` says of every card together, and of one at most and at least.
const LIST_WORDS: usize = 12_000;
const CARD_WORDS: (usize, usize) = (12, 160);
/// Most characters of whole cards in one answer.
const WHOLE_WORDS: usize = 30_000;
/// Most characters of one thing on the card that asks the person.
const ASKED_WORDS: usize = 400;
/// How many words of a note tell which one it is.
const NAMED_WORDS: usize = 6;
const CLASHES: usize = 12;
/// Most characters of a design's page in one answer.
const PAGE_WORDS: usize = 40_000;
/// Most things a line about where they went, or what they are in, names.
const NAMED: usize = 30;
/// How long the long side of a new drawing is.
const DRAWING: f32 = 320.0;
/// How much of a board shows at its full size, for one that hasn't been on the page yet.
const PAGE: [f32; 2] = [960.0, 560.0];
/// How many new groups go in one row.
const COLUMNS: usize = 5;
/// How many characters a note has at most to be a step in a flow, and what makes it more than that.
const STEP_WORDS: usize = 40;
const MARKS: [char; 8] = ['\n', '`', '*', '_', '[', '#', '$', '|'];
/// A new group's size, which fits a note.
const GROUP: [f32; 2] = [NOTE_W + 2.0 * GAP, GROUP_HEAD + 64.0 + GAP];

/// What an agent asks for before it makes something that should look good.
const GUIDE: &str = "text has a size: small, medium, large, huge. shape has a form (box, oval, diamond) and a few words in its middle. \
arrow goes from and to an id, a name or [x,y], follows what it joins, and takes text and heads (none, end, both). \
tone colours a note, group, text, shape or arrow: plain, yellow, green, blue, purple, pink. Let a colour mean something and keep most things plain. In a flow with no tones, diamonds turn yellow and ovals green.
drawing takes svg with a viewBox and no <text>: words go on the board. Name its colours so they're right in light and dark: var(--text), var(--muted), var(--line), var(--card), var(--page), \
var(--blue) with var(--blue-soft), and so for each tone.
arrange takes ids, or one group for what's in it, and how: flow follows the arrows; gap (16, or 64 when an arrow joins two of them), side (start, middle, end) and across, how many beside each other in a grid. It leaves pen lines where they are.
Start with one large title and a clear order. The same width for things of a kind, 16 inside a set, 48 or more between sets, edges lined up, room around what matters. Then board_look.";

/// An id has no type in these: it's a number in `board_read` and may be a name, and an agent's own
/// check of its call would turn one of them down.
pub(crate) fn tools() -> [Value; 2] {
    [
        tool(
            "board_read",
            "This chat's board: what the user and you put there, each with its id, place and size. ids: those in full. guide: how to make things look good (look), a widget or a design; read it before your first.",
            json!({ "ids": { "type": "array", "items": {} }, "guide": { "enum": ["look", "widget", "design"] } }),
            json!([]),
        ),
        tool(
            "board_edit",
            "Change the board: edits run in order, all or none, as one Undo. note to design add one; \"as\" names it for later edits in this call, and a group can take ids to hold. \
design is a live HTML page (html, or path to a file to copy): only when the user asks for one. set changes any of these, and a page in part with find and replace. \
move takes x and y, or into: a group, or \"out\". A thing is in the group its middle lies in. remove on a group keeps what it held. undo, alone, takes back your last call. \
Places are top-left corners on the board, inside groups too, in points; without one Molly finds room. The user is asked before you delete or rewrite what they made.",
            json!({ "edits": { "type": "array", "items": { "type": "object", "properties": {
                "do": { "enum": EDITS.map(|(name, _)| name) },
                "id": {},
                "ids": { "type": "array", "items": {} },
                "as": { "type": "string" },
                "into": {},
                "text": { "type": "string" },
                "title": { "type": "string" },
                "path": { "type": "string" },
                "chat": { "type": "integer" },
                "widget": { "type": "object" },
                "tone": { "type": "string" }, "size": { "type": "string" }, "form": { "type": "string" }, "heads": { "type": "string" },
                "from": {}, "to": {},
                "svg": { "type": "string" }, "html": { "type": "string" }, "find": { "type": "string" }, "replace": { "type": "string" },
                "how": { "enum": ["flow", "row", "column", "grid"] },
                "gap": { "type": "number" }, "side": { "type": "string" }, "across": { "type": "integer" },
                "x": { "type": "number" }, "y": { "type": "number" }, "w": { "type": "number" }, "h": { "type": "number" }
            }, "required": ["do"] } } }),
            json!(["edits"]),
        ),
    ]
}

/// Each edit and what it takes.
const EDITS: [(&str, &[&str]); 17] = [
    ("note", &["title", "text", "tone", "x", "y", "w", "into", "as"]),
    ("text", &["text", "size", "tone", "x", "y", "w", "into", "as"]),
    ("shape", &["form", "text", "tone", "x", "y", "w", "h", "into", "as"]),
    ("arrow", &["from", "to", "text", "heads", "tone", "as"]),
    ("drawing", &["svg", "title", "x", "y", "w", "h", "into", "as"]),
    ("file", &["path", "x", "y", "w", "h", "into", "as"]),
    ("chat", &["chat", "x", "y", "w", "h", "into", "as"]),
    ("group", &["title", "tone", "id", "ids", "x", "y", "w", "h", "into", "as"]),
    ("widget", &["widget", "title", "x", "y", "w", "into", "as"]),
    ("design", &["html", "path", "title", "x", "y", "w", "h", "into", "as"]),
    (
        "set",
        &[
            "id", "ids", "text", "title", "tone", "size", "form", "heads", "from", "to", "widget", "svg", "html",
            "path", "find", "replace", "w", "h",
        ],
    ),
    ("move", &["id", "ids", "x", "y", "into"]),
    ("arrange", &["id", "ids", "how", "gap", "side", "across", "x", "y"]),
    ("front", &["id", "ids"]),
    ("back", &["id", "ids"]),
    ("remove", &["id", "ids"]),
    ("undo", &[]),
];

/// Other words agents use for what an edit takes, and what they mean by them. One counts only where
/// the edit has no field of that name and isn't given the one it stands for.
const MEANT: [(&str, &str); 14] = [
    ("id", "as"),
    ("name", "as"),
    ("name", "title"),
    ("content", "text"),
    ("label", "text"),
    ("title", "text"),
    ("text", "title"),
    ("color", "tone"),
    ("colour", "tone"),
    ("shape", "form"),
    ("width", "w"),
    ("height", "h"),
    ("group", "into"),
    ("parent", "into"),
];

/// What agents often give for things that have none of it. It's left out, and the answer says so.
const SPARE: [&str; 3] = ["h", "height", "size"];

/// How the places in a list of things read.
const PLACES: &str = "Each: x,y of its top-left corner, w×h; x goes right, y down.";

/// What `into` says to leave a group rather than go in one.
const OUT: &str = "out";

fn name(kind: &Kind) -> &'static str {
    match kind {
        Kind::Note { .. } => "note",
        Kind::File { .. } => "file",
        Kind::Chat { .. } => "chat",
        Kind::Group { .. } => "group",
        Kind::Widget(_) => "widget",
        Kind::Text { .. } => "text",
        Kind::Shape { .. } => "shape",
        Kind::Arrow { .. } => "arrow",
        Kind::Ink { .. } => "ink",
        Kind::Drawing { .. } => "drawing",
        Kind::Design { .. } => "design",
        Kind::Later(_) => "thing",
    }
}

/// `text` on one line, within `max` characters.
fn brief(text: &str, max: usize) -> String {
    let line = text.split_whitespace().collect::<Vec<_>>().join(" ");
    clipped(&line, max)
}

fn clipped(text: &str, max: usize) -> String {
    match text.char_indices().nth(max) {
        Some((at, _)) => format!("{}…", text[..at].trim_end()),
        None => text.to_owned(),
    }
}

/// A card's place and size, as an agent reads and writes them.
fn place(c: &Card) -> String {
    let [x, y, w, h] = c.rect().map(|v| v.round() as i32);
    format!("{x},{y} {w}×{h}")
}

/// How something looks, where that isn't the usual.
fn looks(c: &Card) -> String {
    let end = |end: &End| match end {
        End::Card(id) => id.to_string(),
        End::At([x, y]) => format!("[{},{}]", x.round(), y.round()),
    };
    let kind = match &c.kind {
        Kind::Text { size, .. } if *size != TextSize::default() => format!(" · {}", size.name()),
        Kind::Shape { form, .. } => format!(" · {}", form.name()),
        Kind::Arrow { from, to, heads, .. } => format!(
            " · {} to {}{}",
            end(from),
            end(to),
            if *heads == Heads::default() { String::new() } else { format!(" · heads {}", heads.name()) }
        ),
        Kind::Design { page: None, .. } => " · waiting for its page".into(),
        _ => String::new(),
    };
    if c.tone == Tone::Plain { kind } else { format!("{kind} · {}", c.tone.name()) }
}

/// `all` with `between` them, the first `NAMED` of them.
fn some_of(all: &[String], between: &str) -> String {
    let more = if all.len() > NAMED { format!("{between}and {} more", all.len() - NAMED) } else { String::new() };
    format!("{}{more}", all[..all.len().min(NAMED)].join(between))
}

/// What has another place or size on `now` than it had on `was`. An arrow only follows what it
/// joins, and what a group took along is said by the group.
fn moved<'a>(was: &Board, now: &'a Board) -> Vec<&'a Card> {
    let gone = |c: &Card| {
        was.get(c.id).map(|old| [c.x - old.x, c.y - old.y, c.w - old.w, c.h - old.h]).filter(|by| *by != [0.0; 4])
    };
    now.cards
        .iter()
        .filter(|c| !matches!(c.kind, Kind::Arrow { .. }))
        .filter(|c| {
            let Some(by) = gone(c) else { return false };
            let along = now
                .group_of(c.id)
                .filter(|&group| was.group_of(c.id) == Some(group))
                .and_then(|group| gone(now.get(group)?));
            along.is_none_or(|[dx, dy, ..]| by != [dx, dy, 0.0, 0.0])
        })
        .collect()
}

/// What changed on a board since an agent was last told of it, on one line.
fn since(told: &Board, now: &Board) -> Option<String> {
    let ids = |all: Vec<CardId>| some_of(&all.iter().map(CardId::to_string).collect::<Vec<_>>(), " ");
    let added: Vec<CardId> = now.cards.iter().filter(|c| told.get(c.id).is_none()).map(|c| c.id).collect();
    let changed: Vec<CardId> = now
        .cards
        .iter()
        .filter(|c| told.get(c.id).is_some_and(|old| (&old.kind, old.tone) != (&c.kind, c.tone)))
        .map(|c| c.id)
        .collect();
    let moved: Vec<CardId> = moved(told, now).into_iter().map(|c| c.id).collect();
    let gone: Vec<String> =
        told.cards.iter().filter(|c| now.get(c.id).is_none()).map(|c| format!("{} {}", name(&c.kind), c.id)).collect();
    let mut parts = Vec::new();
    for (did, which) in [
        ("added", ids(added)),
        ("changed", ids(changed)),
        ("moved or sized", ids(moved)),
        ("removed", some_of(&gone, ", ")),
    ] {
        if !which.is_empty() {
            parts.push(format!("{did} {which}"));
        }
    }
    (!parts.is_empty()).then(|| format!("Since you last looked: {}.", parts.join("; ")))
}

/// What's on a board in reading order and how deep in groups: the groups with what they hold under
/// them, then the rest.
fn nested(board: &Board) -> Vec<(&Card, usize)> {
    let held: BTreeMap<CardId, CardId> =
        board.cards.iter().filter_map(|c| Some((c.id, board.group_of(c.id)?))).collect();
    let inside = |group: Option<CardId>| {
        in_reading_order(board.cards.iter().filter(|c| held.get(&c.id).copied() == group).collect())
    };
    let mut next: Vec<(&Card, usize)> = inside(None).into_iter().rev().map(|c| (c, 0)).collect();
    next.sort_by_key(|(c, _)| c.kind.is_group());
    let mut out = Vec::new();
    while let Some((c, deep)) = next.pop() {
        out.push((c, deep));
        if c.kind.is_group() {
            next.extend(inside(Some(c.id)).into_iter().rev().map(|c| (c, deep + 1)));
        }
    }
    out
}

fn listed(ids: impl IntoIterator<Item = CardId>) -> String {
    ids.into_iter().map(|id| id.to_string()).collect::<Vec<_>>().join(" ")
}

/// Something of the person's that a change takes away: what it was, and what it becomes (`None`:
/// it goes).
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct Loss {
    pub(super) id: CardId,
    was: Kind,
    pub(super) becomes: Option<Kind>,
}

/// A `board_edit` as it's worked out, on a copy of the board.
struct Work<'a> {
    s: &'a Molly,
    thread: usize,
    was: &'a Board,
    now: Board,
    /// The middle of what the person sees.
    near: [f32; 2],
    /// What it comes in line with: what the person sees, and what the agent did since they asked.
    by: By,
    /// The note being written in, which nothing changes.
    writing: Option<CardId>,
    /// What the person has in hand, which nothing takes from them.
    hand: BTreeSet<CardId>,
    /// What the agent called the cards it added.
    named: BTreeMap<String, CardId>,
    /// Added without a place. They are laid out together once the rest is done.
    loose: Vec<CardId>,
    /// What an edit took away by name.
    removed: BTreeSet<CardId>,
    /// Pen lines that were to be arranged.
    left: BTreeSet<CardId>,
    /// Designs made from a file, and the file.
    copied: Vec<(CardId, String)>,
    /// Empty designs that took a page meant for a new one.
    filled: Vec<CardId>,
    /// What edits were given and did without.
    spare: BTreeSet<&'static str>,
}

/// Whether a call keeps to its chat's own board. Another chat put on it would say what that one
/// is about, which is more than work on a board.
pub(crate) fn own_board(tool: &str, args: &Value) -> bool {
    match tool {
        "board_read" | super::look::NAME => true,
        "board_edit" => edits(args).as_array().is_none_or(|all| all.iter().all(|edit| edit["do"] != "chat")),
        _ => false,
    }
}

/// The edits of a call. Some agents send a nested list as the text of one.
fn edits(args: &Value) -> std::borrow::Cow<'_, Value> {
    let read = args["edits"].as_str().and_then(|text| serde_json::from_str(text).ok());
    read.map_or(std::borrow::Cow::Borrowed(&args["edits"]), std::borrow::Cow::Owned)
}

/// One edit as the agent sent it.
struct Edit<'a> {
    what: &'a str,
    takes: &'static [&'static str],
    given: &'a Map<String, Value>,
}

impl<'a> Edit<'a> {
    fn read(v: &'a Value) -> Result<Edit<'a>, String> {
        let all = || EDITS.map(|(name, _)| name).join(", ");
        let given = v.as_object().ok_or(r#"an edit is an object like {"do":"note","text":"Hello"}."#)?;
        let what = given.get("do").and_then(Value::as_str).ok_or_else(|| format!("say what to do: {}.", all()))?;
        let Some((_, takes)) = EDITS.iter().find(|(name, _)| *name == what) else {
            return Err(format!("there's no “{what}”. Do one of {}.", all()));
        };
        let edit = Edit { what, takes, given };
        if let Some(odd) = edit.odd().find(|key| !SPARE.contains(key)) {
            return Err(format!("it doesn't take “{odd}”. It takes {}.", takes.join(", ")));
        }
        Ok(edit)
    }

    /// What it's given that it doesn't take.
    fn odd(&self) -> impl Iterator<Item = &'a str> {
        let read: Vec<&str> = self.takes.iter().filter_map(|key| self.said(key)).map(|(key, _)| key).collect();
        self.given
            .iter()
            .filter(|(_, v)| !v.is_null())
            .map(|(key, _)| key.as_str())
            .filter(move |key| *key != "do" && !read.contains(key))
    }

    fn get(&self, key: &str) -> Option<&'a Value> {
        self.said(key).map(|(_, v)| v)
    }

    /// What it's given for `key`, and the word that was given under.
    fn said(&self, key: &str) -> Option<(&'a str, &'a Value)> {
        let given =
            |key: &str| self.given.get_key_value(key).filter(|(_, v)| !v.is_null()).map(|(key, v)| (key.as_str(), v));
        let other = |&(word, means): &(&str, &str)| {
            if means == key && !self.takes.contains(&word) { given(word) } else { None }
        };
        given(key).or_else(|| MEANT.iter().find_map(other))
    }

    fn text(&self, key: &str) -> Result<Option<&'a str>, String> {
        self.get(key).map(|v| v.as_str().ok_or_else(|| format!("{key} is text."))).transpose()
    }

    fn number(&self, key: &str) -> Result<Option<f32>, String> {
        let read = |v: &Value| v.as_f64().or_else(|| v.as_str()?.trim().parse().ok()).filter(|n| n.is_finite());
        self.get(key).map(|v| read(v).map(|n| n as f32).ok_or_else(|| format!("{key} is a number."))).transpose()
    }

    /// Where it says to put something, on the board's grid.
    fn place(&self) -> Result<Option<[f32; 2]>, String> {
        match (self.number("x")?, self.number("y")?) {
            (Some(x), Some(y)) => Ok(Some([x, y].map(|v| snap(v.clamp(-REACH, REACH))))),
            (None, None) => Ok(None),
            _ => Err("give both x and y, or neither.".into()),
        }
    }

    fn note_text(&self) -> Result<Option<String>, String> {
        let Some(text) = self.text("text")? else { return Ok(None) };
        if text.trim().is_empty() {
            return Err("a note needs some text.".into());
        }
        let long = text.chars().count();
        if long > MAX_TEXT {
            return Err(format!("that's {long} characters; a note holds {MAX_TEXT}. Split it."));
        }
        // In code it may be meant.
        Ok(Some(if text.contains('`') { text.to_owned() } else { source::decode(text) }.trim_end().to_owned()))
    }

    /// A new note's words, with its title as the heading over them.
    fn note(&self) -> Result<Option<String>, String> {
        // Not what `name` means, which names the note for later edits.
        let title = if self.given.contains_key("title") { self.title()?.filter(|t| !t.is_empty()) } else { None };
        let text = self.note_text()?.map(bulleted);
        let Some(title) = title else { return text.map(fits).transpose() };
        let said = |first: &str| first.trim_matches(['#', '*', ' ']).eq_ignore_ascii_case(&title);
        text.map_or_else(|| Ok(title.clone()), |text| fits(headed(&title, &text, said))).map(Some)
    }

    /// A few words on one thing: a shape's or an arrow's.
    fn few_words(&self) -> Result<Option<String>, String> {
        let Some(text) = self.text("text")? else { return Ok(None) };
        if text.chars().count() > MAX_TITLE {
            return Err(format!("it holds {MAX_TITLE} characters. Put more in a note."));
        }
        Ok(Some(source::decode(text).trim().to_owned()))
    }

    /// One of `all`, by its name.
    fn one_of<T: Copy, const N: usize>(
        &self,
        key: &str,
        all: [T; N],
        name: fn(T) -> &'static str,
    ) -> Result<Option<T>, String> {
        let Some(said) = self.text(key)? else { return Ok(None) };
        all.into_iter()
            .find(|&one| name(one).eq_ignore_ascii_case(said.trim()))
            .map(Some)
            .ok_or_else(|| format!("{key} is one of {}, not “{said}”.", all.map(name).join(", ")))
    }

    fn tone(&self) -> Result<Option<Tone>, String> {
        self.one_of("tone", Tone::ALL, Tone::name)
    }

    fn title(&self) -> Result<Option<String>, String> {
        let title = self.text("title")?.map(|t| source::decode(t).split_whitespace().collect::<Vec<_>>().join(" "));
        if title.as_ref().is_some_and(|t| t.chars().count() > MAX_TITLE) {
            return Err(format!("a title is at most {MAX_TITLE} characters."));
        }
        Ok(title)
    }
}

/// A note's words with the bullets agents write as the ones a note has.
fn bulleted(text: String) -> String {
    if text.contains("```") { text } else { cards::tidied(&text) }
}

/// `text`, if a note holds it: its title and its lists' marks count too.
fn fits(text: String) -> Result<String, String> {
    match text.chars().count() {
        long if long > MAX_TEXT => {
            Err(format!("with its title and list marks that's {long} characters; a note holds {MAX_TEXT}. Split it."))
        }
        _ => Ok(text),
    }
}

/// `text` with `title` as its heading, in place of a first line that's one by `own`.
fn headed(title: &str, text: &str, own: impl Fn(&str) -> bool) -> String {
    let (first, rest) = text.split_once('\n').unwrap_or((text, ""));
    format!("# {title}\n{}", if own(first) { rest } else { text }).trim_end().to_owned()
}

/// How large something of `from`'s size is once it's given a new `w` or `h`: as tall as what's on
/// it, or for a picture in the same shape.
fn resized(kind: &Kind, from: [f32; 2], w: Option<f32>, h: Option<f32>) -> [f32; 2] {
    let ([least_w, least_h], [most_w, most_h]) = (kind.least(), kind.most());
    let [mut w, mut h] = match (w, h) {
        (Some(w), None) if input::keeps_shape(kind) => [w, from[1] * w / from[0]],
        (None, Some(h)) if input::keeps_shape(kind) => [from[0] * h / from[1], h],
        (w, h) => [w.unwrap_or(from[0]), h.unwrap_or(from[1])],
    };
    w = w.clamp(least_w, most_w);
    h = cards::natural_height(kind, w).unwrap_or(h.max(cards::least_height(kind, w)));
    [w, h.clamp(least_h, most_h)]
}

/// Whether `now` says something else than `was` did. How it looks is no loss, words where there
/// were none are none either, and a design keeps every page it showed.
fn rewritten(was: &Kind, now: &Kind) -> bool {
    match (was, now) {
        (Kind::Text { text: a, .. }, Kind::Text { text: b, .. })
        | (Kind::Shape { text: a, .. }, Kind::Shape { text: b, .. }) => a != b && !a.trim().is_empty(),
        (Kind::Arrow { from: f, to: t, text: a, .. }, Kind::Arrow { from, to, text: b, .. }) => {
            (f, t) != (from, to) || (a != b && !a.is_empty())
        }
        (Kind::Design { .. }, Kind::Design { .. }) => false,
        _ => was != now,
    }
}

impl Work<'_> {
    fn find(&self, v: &Value) -> Result<CardId, String> {
        let said = match v {
            Value::String(s) => s.trim().trim_start_matches('#').to_owned(),
            Value::Number(n) => n.to_string(),
            _ => return Err("an id is a number from board_read, or a name you gave with \"as\".".into()),
        };
        let id = match self.named.get(&said) {
            Some(&id) => id,
            None => said
                .parse()
                .map_err(|_| format!("nothing is named “{said}”. Give the edit that adds it \"as\": \"{said}\"."))?,
        };
        if self.now.get(id).is_none() {
            return Err(format!("“{said}” isn't on the board. board_read lists what is."));
        }
        Ok(id)
    }

    /// The cards an edit names in `id` and `ids`, each once.
    fn ids(&self, edit: &Edit) -> Result<Vec<CardId>, String> {
        let many = match edit.get("ids") {
            Some(Value::Array(many)) => many.as_slice(),
            Some(one) => std::slice::from_ref(one),
            None => &[],
        };
        let mut ids = Vec::new();
        let one = edit.get("id").filter(|_| self.group_name(edit).is_none());
        for v in one.into_iter().chain(many) {
            let id = self.find(v)?;
            if !ids.contains(&id) {
                ids.push(id);
            }
        }
        Ok(ids)
    }

    fn some_ids(&self, edit: &Edit) -> Result<Vec<CardId>, String> {
        let ids = self.ids(edit)?;
        if ids.is_empty() { Err("say which with ids.".into()) } else { Ok(ids) }
    }

    fn put_in(&mut self, id: CardId, group: CardId, at: Option<[f32; 2]>) -> Result<(), String> {
        let loose = at.is_none() && self.loose.contains(&self.now.outermost(group));
        if if loose { self.now.put_in_loose(id, group, self.near) } else { self.now.put_in(id, group, at) } {
            return Ok(());
        }
        Err(match self.now.get(group) {
            Some(c) if c.kind.is_group() => format!("{id} can't go inside itself."),
            Some(c) => format!("{group} is a {}, not a group.", name(&c.kind)),
            None => format!("{group} isn't on the board."),
        })
    }

    fn add(&mut self, edit: &Edit, kind: Kind) -> Result<(), String> {
        let into = edit.get("into").map(|v| self.find(v)).transpose()?;
        let at = edit.place()?;
        let first = match &kind {
            Kind::Group { .. } => GROUP,
            Kind::Text { text, size } => {
                let w = cards::page::text_width(text, *size, cards::TEXT_W);
                [w, cards::natural_height(&kind, w).unwrap_or(MIN_H)]
            }
            Kind::Drawing { svg, .. } => {
                let [w, h] = art::check(self.s, svg)?;
                let fit = DRAWING / w.max(h);
                [w * fit, h * fit]
            }
            _ => input::first_size(&kind),
        };
        let tone = edit.tone()?;
        if tone.is_some() && !kind.takes_tone() {
            return Err(format!("a {} has no tone.", name(&kind)));
        }
        let (w, h) = (edit.number("w")?, edit.number("h")?);
        let size = if w.or(h).is_some() { resized(&kind, first, w, h) } else { first };
        let [x, y] = at.unwrap_or_else(|| self.now.free_spot_for(&kind, size, self.near, None));
        // An arrow has no place of its own: its ends give it one.
        let takes_room = kind.takes_room();
        let id = self.now.add(kind, [x, y, size[0], size[1]], Author::Agent).ok_or_else(full)?;
        if let (Some(tone), Some(card)) = (tone, self.now.get_mut(id)) {
            card.tone = tone;
        }
        match into {
            Some(group) => {
                if let Some(at) = at {
                    self.keep_place(group, at);
                }
                self.put_in(id, group, at)?;
            }
            None if at.is_none() && takes_room => self.loose.push(id),
            None => {}
        }
        self.name(edit, id)
    }

    /// Something going in `group` was given a place, `at`, which gives a group without one its own.
    fn keep_place(&mut self, group: CardId, [x, y]: [f32; 2]) {
        let top = self.now.outermost(group);
        let Some(at) = self.loose.iter().position(|&id| id == top) else { return };
        self.loose.remove(at);
        if let Some(g) = self.now.get(top).filter(|_| self.now.held_by(top).is_empty()) {
            let (dx, dy) = (x - GAP - g.x, y - GROUP_HEAD - g.y);
            self.now.shift(&BTreeSet::from([top]), dx, dy);
        }
    }

    /// What a new group is called by its `id`. That's a thing to hold, but for a name nothing has.
    fn group_name<'a>(&self, edit: &Edit<'a>) -> Option<&'a str> {
        let id = edit.get("id").filter(|_| edit.what == "group" && !edit.given.contains_key("as"))?.as_str()?.trim();
        (!id.is_empty() && !self.named.contains_key(id) && id.trim_start_matches('#').parse::<f64>().is_err())
            .then_some(id)
    }

    fn name(&mut self, edit: &Edit, id: CardId) -> Result<(), String> {
        let given = match (self.group_name(edit), edit.get("as")) {
            (Some(own), _) => Some(own.to_owned()),
            (None, Some(Value::Number(n))) => Some(n.to_string()),
            _ => edit.text("as")?.map(str::to_owned),
        };
        let Some(name) = given.as_deref().map(str::trim).filter(|n| !n.is_empty()) else { return Ok(()) };
        if name == OUT {
            return Err(format!("“{OUT}” is how a thing leaves a group. Give \"as\" another word."));
        }
        if name.parse::<f64>().is_ok() {
            return Err(format!(
                "“{name}” would be taken for an id. Give \"as\" a word, or change what's there with set."
            ));
        }
        if self.named.insert(name.to_owned(), id).is_some() {
            return Err(format!("“{name}” already names another. Pick a different one."));
        }
        Ok(())
    }

    fn add_group(&mut self, edit: &Edit) -> Result<(), String> {
        let kind = Kind::Group { title: edit.title()?.unwrap_or_default() };
        let ids = self.ids(edit)?;
        if ids.is_empty() {
            return self.add(edit, kind);
        }
        if ["x", "y", "w", "h"].iter().any(|key| edit.get(key).is_some()) {
            return Err("a group with ids goes around them. Leave out x, y, w and h, and move it after.".into());
        }
        let into = edit.get("into").map(|v| self.find(v)).transpose()?;
        // Cards nobody has given a place yet are put together first, and the group with them.
        let loose = ids.iter().all(|id| self.loose.contains(id));
        if loose {
            self.now.gather(&ids, Layout::Grid, self.near, &self.by);
        }
        self.loose.retain(|id| !ids.contains(id));
        let Kind::Group { title } = kind else { return Ok(()) };
        let id = self.now.group(title, &ids.into_iter().collect(), Author::Agent).ok_or_else(full)?;
        if let (Some(tone), Some(card)) = (edit.tone()?, self.now.get_mut(id)) {
            card.tone = tone;
        }
        match into {
            Some(group) => self.put_in(id, group, None)?,
            None if loose => self.loose.push(id),
            None => {}
        }
        self.name(edit, id)
    }

    /// What an arrow's end holds on to.
    fn end(&self, edit: &Edit, key: &str) -> Result<Option<End>, String> {
        let Some(v) = edit.get(key) else { return Ok(None) };
        if let Some(p) = v.as_array() {
            let at: Vec<f32> = p.iter().filter_map(Value::as_f64).map(|v| (v as f32).clamp(-REACH, REACH)).collect();
            return match at[..] {
                [x, y] => Ok(Some(End::At([x, y]))),
                _ => Err(format!("{key} is an id, a name or [x,y].")),
            };
        }
        let id = self.find(v)?;
        if self.now.get(id).is_some_and(|c| !c.kind.takes_room()) {
            return Err(format!("{id} is a line; an arrow can't hold on to it."));
        }
        Ok(Some(End::Card(id)))
    }

    /// The empty design someone asked for one in and still waits at. What comes goes there.
    fn awaited(&self) -> Option<CardId> {
        let ui = self.s.boards.get(&Some(self.thread))?;
        ui.asked
            .iter()
            .copied()
            .find(|&id| matches!(self.now.get(id).map(|c| &c.kind), Some(Kind::Design { page: None, .. })))
    }

    /// The page an edit gives a design, whole or as a change to the one it shows.
    fn page(&self, edit: &Edit, now: Option<&PageId>) -> Result<Option<PageId>, String> {
        let html = match (edit.text("html")?, edit.text("path")?, edit.text("find")?) {
            (Some(html), None, None) => source::whole(html),
            (None, Some(path), None) => {
                let file = self.s.board_file(self.thread, path)?;
                let long = std::fs::metadata(&file.path).map_err(|e| e.to_string())?.len();
                if long > design::store::MAX_PAGE as u64 {
                    return Err(format!(
                        "{path} is {} KB; a design holds {} KB.",
                        long / 1000,
                        design::store::MAX_PAGE / 1000
                    ));
                }
                // Only what's in the chat's own folder comes along with it.
                let folder = self.s.chat_folder_path(self.thread).and_then(|folder| std::fs::canonicalize(folder).ok());
                source::whole(
                    &super::design::file_page(Path::new(&file.path), |own| {
                        folder.as_ref().is_some_and(|folder| own.starts_with(folder))
                    })
                    .map_err(|e| e.to_string())?,
                )
            }
            (None, None, Some(find)) => {
                let html =
                    now.and_then(|page| self.s.designs.store.html(page)).ok_or("it has no page yet. Give html.")?;
                let replace = edit.text("replace")?.ok_or("give replace too. Empty, it takes away what find finds.")?;
                source::edit(&html, find, replace)?
            }
            (None, None, None) if edit.get("replace").is_some() => return Err("give what to find too.".into()),
            (None, None, None) => return Ok(None),
            _ => return Err("give one of html, path, or find with replace.".into()),
        };
        self.s.designs.store.keep(&html).map(Some)
    }

    fn set(&mut self, edit: &Edit) -> Result<(), String> {
        let ids = self.some_ids(edit)?;
        let alone = ["text", "title", "widget", "svg", "html", "path", "find", "from", "to"]
            .into_iter()
            .find(|key| edit.get(key).is_some());
        if let Some(key) = alone.filter(|_| ids.len() > 1) {
            return Err(format!("{key} is for one thing at a time."));
        }
        if edit.given.keys().all(|key| matches!(key.as_str(), "do" | "id" | "ids")) {
            return Err("say what to change.".into());
        }
        ids.into_iter().try_for_each(|id| self.set_one(edit, id))
    }

    fn set_one(&mut self, edit: &Edit, id: CardId) -> Result<(), String> {
        let Some(card) = self.now.get(id) else { return Ok(()) };
        let (mut card, group) = (card.clone(), self.now.group_of(id));
        let (called, was) = (name(&card.kind), card.rect());
        let not = |what: &str| Err(format!("{id} is a {called}: it has no {what}."));
        let (mut w, h) = (edit.number("w")?, edit.number("h")?);
        match &card.kind {
            Kind::Arrow { .. } if w.or(h).is_some() => {
                return not("w or h: it goes from one end to the other. Set from and to");
            }
            Kind::Ink { .. } if w.or(h).is_some() => return not("w or h: a pen line stays the size it was drawn"),
            Kind::Note { .. } | Kind::Text { .. } | Kind::Widget(_) if h.is_some() => {
                return not("h of its own: it's as tall as what's on it. Set w, or leave h out");
            }
            _ => {}
        }
        if edit.get("text").is_some() {
            let words = if matches!(card.kind, Kind::Shape { .. } | Kind::Arrow { .. }) {
                edit.few_words()?
            } else {
                edit.note_text()?
            };
            let words = words.unwrap_or_default();
            if matches!(card.kind, Kind::Text { .. }) {
                w = w.or(Some(cards::fitted(&card, &words)));
            }
            match &mut card.kind {
                Kind::Note { text, .. } => *text = bulleted(words),
                Kind::Text { text, .. } | Kind::Shape { text, .. } | Kind::Arrow { text, .. } => *text = words,
                Kind::Design { .. } => return not("text. Change the words in its page with find and replace"),
                Kind::Group { .. } => return not("text. Its words are its title"),
                _ => return not("text"),
            }
        }
        if let Some(new) = edit.get("widget").map(Widget::from_json).transpose()? {
            let Kind::Widget(old) = &mut card.kind else { return Err(format!("{id} is a {called}, not a widget.")) };
            let mut new = new;
            if new.title.is_empty() {
                new.title = std::mem::take(&mut old.title);
            }
            new.keep(old);
            *old = new;
        }
        if let Some(new) = edit.title()? {
            match &mut card.kind {
                Kind::Group { title } | Kind::Drawing { title, .. } | Kind::Design { title, .. } => *title = new,
                Kind::Widget(w) => w.title = new,
                Kind::Note { text, .. } => {
                    *text = headed(&new, text, |first| {
                        first.trim_start_matches('#').starts_with(' ') && first.starts_with('#')
                    })
                }
                _ => return not("title"),
            }
        }
        if let Kind::Note { text, .. } = &mut card.kind {
            *text = fits(std::mem::take(text))?;
        }
        if let Some(tone) = edit.tone()? {
            if !card.kind.takes_tone() {
                return not("tone");
            }
            card.tone = tone;
        }
        if let Some(new) = edit.one_of("size", TextSize::ALL, TextSize::name)? {
            let Kind::Text { text, size } = &mut card.kind else { return not("size; use w and h") };
            *size = new;
            // Asked of the card as it was: its words may be new too.
            let as_it_was = self.now.get(id).filter(|was| cards::narrowed(was)).map(|was| was.w);
            w = edit.number("w")?.or(as_it_was).or(Some(cards::page::text_width(text, new, cards::TEXT_W)));
        }
        if let Some(new) = edit.one_of("form", Form::ALL, Form::name)? {
            let Kind::Shape { form, .. } = &mut card.kind else { return not("form") };
            *form = new;
        }
        if let Some(new) = edit.one_of("heads", Heads::ALL, Heads::name)? {
            let Kind::Arrow { heads, .. } = &mut card.kind else { return not("heads") };
            *heads = new;
        }
        let (new_from, new_to) = (self.end(edit, "from")?, self.end(edit, "to")?);
        if new_from.or(new_to).is_some() {
            let Kind::Arrow { from, to, .. } = &mut card.kind else { return not("from or to") };
            (*from, *to) = (new_from.unwrap_or(*from), new_to.unwrap_or(*to));
            if from == to {
                return Err("an arrow goes from one thing to another.".into());
            }
        }
        if let Some(new) = edit.text("svg")? {
            let [sw, sh] = art::check(self.s, new)?;
            let Kind::Drawing { svg, .. } = &mut card.kind else { return not("svg") };
            *svg = new.to_owned();
            card.h = card.w * sh / sw;
        }
        if ["html", "path", "find", "replace"].iter().any(|key| edit.get(key).is_some()) {
            let Kind::Design { page, title, was } = &mut card.kind else { return not("page") };
            if let Some(new) = self.page(edit, page.as_ref())?.filter(|new| page.as_ref() != Some(new)) {
                if title.is_empty() {
                    *title = self.s.designs.store.html(&new).and_then(|html| source::title(&html)).unwrap_or_default();
                }
                was.extend(page.replace(new));
            }
        }
        if card.kind.takes_room() {
            [card.w, card.h] = resized(&card.kind, [card.w, card.h], w, h);
        }
        let moved = card.rect() != was;
        if let Some(place) = self.now.get_mut(id) {
            *place = card;
        }
        if moved && let Some(group) = group {
            self.put_in(id, group, Some([was[0], was[1]]))?;
        }
        Ok(())
    }

    fn shift_to(&mut self, edit: &Edit) -> Result<(), String> {
        let ids = self.some_ids(edit)?;
        let out = edit.get("into").and_then(Value::as_str).is_some_and(|into| into.trim() == OUT);
        let into = edit.get("into").filter(|_| !out).map(|v| self.find(v)).transpose()?;
        let at = edit.place()?;
        let held: Vec<(CardId, Option<CardId>)> = ids.iter().map(|&id| (id, self.now.group_of(id))).collect();
        if let Some((id, _)) = held.iter().find(|(_, group)| out && group.is_none()) {
            return Err(format!("{id} isn't in a group."));
        }
        self.loose.retain(|id| !ids.contains(id));
        if let Some([x, y]) = at {
            let from = bounds(ids.iter().filter_map(|&id| self.now.get(id).map(Card::rect)));
            if let Some([left, top, ..]) = from {
                self.now.shift(&ids.iter().copied().collect(), x - left, y - top);
            }
        }
        if out {
            for (id, group) in held {
                if at.is_none() && !self.now.take_out(id) {
                    return Err(format!("{id} goes where what it joins goes."));
                }
                if self.now.group_of(id) == group {
                    return Err(format!(
                        "{id} is still in {} there. Leave out x and y, and it goes beside it.",
                        listed(group)
                    ));
                }
            }
            return Ok(());
        }
        let Some(group) = into else { return if at.is_some() { Ok(()) } else { Err("give x and y, or into.".into()) } };
        if let Some(at) = at {
            self.keep_place(group, at);
        }
        for id in ids {
            let at = at.and_then(|_| self.now.get(id)).map(|c| [c.x, c.y]);
            self.put_in(id, group, at)?;
        }
        Ok(())
    }

    fn arrange(&mut self, edit: &Edit) -> Result<(), String> {
        let ids = self.some_ids(edit)?;
        let how = match edit.text("how")? {
            None => None,
            Some("flow") => Some(Layout::Flow),
            Some("grid") => Some(Layout::Grid),
            Some("row") => Some(Layout::Row),
            Some("column") => Some(Layout::Column),
            Some(other) => return Err(format!("how is flow, row, column or grid, not “{other}”.")),
        };
        let side = match edit.text("side")? {
            None | Some("start") => Side::Start,
            Some("middle" | "center" | "centre") => Side::Middle,
            Some("end") => Side::End,
            Some(other) => return Err(format!("side is start, middle or end, not “{other}”.")),
        };
        let across = edit.number("across")?.map(|n| n.max(1.0) as usize);
        let laid = match ids.as_slice() {
            &[only] if self.now.get(only).is_some_and(|c| c.kind.is_group()) => self.now.held_by(only),
            _ => ids.clone(),
        };
        // Joined by arrows it's a flow, which a grid would tie in knots.
        let how =
            how.unwrap_or_else(|| if across.is_none() && self.now.joined(&laid) { Layout::Flow } else { Layout::Grid });
        let gap = edit.number("gap")?.unwrap_or_else(|| self.now.gap_between(&laid));
        let how = Lay { how, gap: gap.clamp(0.0, 2_000.0), side, across };
        let at = edit.place()?;
        let ink = |id: &CardId| self.now.get(*id).is_some_and(|c| matches!(c.kind, Kind::Ink { .. }));
        let held = if let &[only] = ids.as_slice() { self.now.held_by(only) } else { Vec::new() };
        let left: Vec<CardId> = ids.iter().chain(&held).copied().filter(ink).collect();
        self.left.extend(left);
        // A group by itself: what it holds.
        if let &[only] = ids.as_slice()
            && self.now.get(only).is_some_and(|c| c.kind.is_group())
        {
            if !self.now.arrange_in(only, how) {
                return Err(format!("{only} holds nothing to arrange."));
            }
            if at.is_none() {
                return Ok(());
            }
            return self.shift_to(edit);
        }
        if at.is_none() && ids.iter().all(|id| self.loose.contains(id)) {
            self.now.gather(&ids, how, self.near, &self.by);
        } else {
            self.now.arrange(&ids, how, at);
        }
        self.loose.retain(|id| !ids.contains(id));
        Ok(())
    }

    fn run(&mut self, edit: &Edit) -> Result<(), String> {
        match edit.what {
            "note" => {
                let text = edit.note()?.ok_or("give the note's text.")?;
                self.add(edit, Kind::note(text))
            }
            "text" => {
                let text = edit.note_text()?.ok_or("give its text.")?;
                self.add(
                    edit,
                    Kind::Text { text, size: edit.one_of("size", TextSize::ALL, TextSize::name)?.unwrap_or_default() },
                )
            }
            "shape" => self.add(
                edit,
                Kind::Shape {
                    form: edit.one_of("form", Form::ALL, Form::name)?.unwrap_or_default(),
                    text: edit.few_words()?.unwrap_or_default(),
                },
            ),
            "arrow" => {
                let (from, to) = (
                    self.end(edit, "from")?.ok_or("say what it comes from.")?,
                    self.end(edit, "to")?.ok_or("say what it goes to.")?,
                );
                if from == to {
                    return Err("an arrow goes from one thing to another.".into());
                }
                self.add(
                    edit,
                    Kind::Arrow {
                        from,
                        to,
                        text: edit.few_words()?.unwrap_or_default(),
                        heads: edit.one_of("heads", Heads::ALL, Heads::name)?.unwrap_or_default(),
                    },
                )
            }
            "drawing" => {
                let svg = edit.text("svg")?.ok_or("give its svg.")?.trim().to_owned();
                self.add(edit, Kind::Drawing { svg, title: edit.title()?.unwrap_or_default() })
            }
            "design" => {
                if !self.s.settings.design {
                    return Err(NO_DESIGNS.into());
                }
                let page = self.page(edit, None)?.ok_or("give its html, or the path of an HTML file.")?;
                let title = match edit.title()? {
                    Some(title) => title,
                    None => self.s.designs.store.html(&page).and_then(|html| source::title(&html)).unwrap_or_default(),
                };
                let kind = Kind::Design { page: Some(page), title, was: Vec::new() };
                let id = match self.awaited() {
                    Some(id) => {
                        if let Some(card) = self.now.get_mut(id) {
                            card.kind = kind;
                        }
                        self.filled.push(id);
                        self.name(edit, id)?;
                        id
                    }
                    None => {
                        self.add(edit, kind)?;
                        self.now.last
                    }
                };
                if let Some(path) = edit.text("path")? {
                    self.copied.push((id, path.to_owned()));
                }
                Ok(())
            }
            "file" => {
                let path = edit.text("path")?.ok_or("give the file's path.")?;
                let file = self.s.board_file(self.thread, path)?;
                self.add(edit, Kind::File { path: file.path })
            }
            "chat" => {
                let id = edit
                    .get("chat")
                    .and_then(|v| v.as_u64().or_else(|| v.as_str()?.trim().parse().ok()))
                    .and_then(|id| usize::try_from(id).ok())
                    .ok_or("give the chat's id, from chats.")?;
                if id == self.thread {
                    return Err("that's this chat.".into());
                }
                if !self.s.threads.iter().any(|t| t.id == id && !t.archived) {
                    return Err(format!("there's no chat {id}. chats lists them."));
                }
                self.add(edit, Kind::Chat { chat: id })
            }
            "group" => self.add_group(edit),
            "widget" => {
                let mut widget = Widget::from_json(
                    edit.get("widget").ok_or("give the widget; board_read with guide widget shows how.")?,
                )?;
                if let Some(title) = edit.title()? {
                    widget.title = title;
                }
                self.add(edit, Kind::Widget(widget))
            }
            "set" => self.set(edit),
            "move" => self.shift_to(edit),
            "arrange" => self.arrange(edit),
            "front" => {
                let ids = self.now.with_held(&self.some_ids(edit)?.into_iter().collect());
                self.now.raise(&ids);
                Ok(())
            }
            "back" => {
                let ids = self.now.with_held(&self.some_ids(edit)?.into_iter().collect());
                self.now.lower(&ids);
                Ok(())
            }
            "undo" => Err("undo goes in a call of its own.".into()),
            _ => {
                let ids: BTreeSet<CardId> = self.some_ids(edit)?.into_iter().collect();
                self.now.remove(&ids);
                self.removed.extend(&ids);
                self.loose.retain(|id| !ids.contains(id));
                Ok(())
            }
        }
    }

    /// A flow the agent gave no colours says by them where a choice is made and where it starts and
    /// ends.
    fn tint(&mut self) {
        let new: Vec<CardId> = self.now.cards.iter().filter(|c| self.was.get(c.id).is_none()).map(|c| c.id).collect();
        let form = |c: &Card| match c.kind {
            Kind::Shape { form, .. } => Some(form),
            Kind::Note { .. } => Some(Form::Box),
            _ => None,
        };
        let steps: Vec<(CardId, Form, Tone)> = self
            .now
            .cards
            .iter()
            .filter(|c| new.contains(&c.id))
            .filter_map(|c| Some((c.id, form(c)?, c.tone)))
            .collect();
        let alike = steps.windows(2).all(|two| two[0].1 == two[1].1);
        if alike || steps.iter().any(|(.., tone)| *tone != Tone::Plain) || !self.now.joined(&new) {
            return;
        }
        for (id, form, _) in steps {
            let tone = match form {
                Form::Box => continue,
                Form::Diamond => Tone::Yellow,
                Form::Oval => Tone::Green,
            };
            if let Some(card) = self.now.get_mut(id) {
                card.tone = tone;
            }
        }
    }

    /// A few words on a note, as a step among a flow's shapes, go in a box like the other steps.
    fn even_out(&mut self) {
        let ends: BTreeSet<CardId> = self
            .now
            .cards
            .iter()
            .filter_map(|c| match c.kind {
                Kind::Arrow { from, to, .. } if self.was.get(c.id).is_none() => Some([from.card(), to.card()]),
                _ => None,
            })
            .flatten()
            .flatten()
            .collect();
        // One with a place of its own was sized by the agent to fit there.
        let ours: BTreeSet<CardId> = self
            .loose
            .iter()
            .flat_map(|&id| [vec![id], self.now.held_by(id)].concat())
            .filter(|id| ends.contains(id))
            .collect();
        if !self.now.cards.iter().any(|c| ours.contains(&c.id) && matches!(c.kind, Kind::Shape { .. })) {
            return;
        }
        for c in self.now.cards.iter_mut().filter(|c| ours.contains(&c.id) && self.was.get(c.id).is_none()) {
            let Kind::Note { text, .. } = &c.kind else { continue };
            if text.chars().count() > STEP_WORDS || text.contains(MARKS) {
                continue;
            }
            c.kind = Kind::Shape { form: Form::Box, text: text.clone() };
            [c.w, c.h] = input::first_size(&c.kind);
        }
    }

    fn finish(&mut self) {
        self.even_out();
        self.tint();
        let loose = std::mem::take(&mut self.loose);
        let is_group = |b: &Board, id: CardId| b.get(id).is_some_and(|c| c.kind.is_group());
        // The arrows between what a group holds are only known now.
        for &group in loose.iter().filter(|id| is_group(&self.now, **id)).collect::<Vec<_>>() {
            if self.now.joined(&self.now.held_by(group)) {
                self.now.arrange_in(group, Layout::Flow);
            }
        }
        // A few groups are columns to read side by side, however long each is.
        let columns = loose.len() <= COLUMNS && loose.iter().all(|&id| is_group(&self.now, id));
        let how = if self.now.joined(&loose) {
            Layout::Flow
        } else if columns {
            Layout::Row
        } else {
            Layout::Grid
        };
        self.now.gather(&loose, Lay { gap: self.now.gap_between(&loose), ..how.into() }, self.near, &self.by);
        self.now.tidy();
        if self.now.close_up(self.was) {
            self.now.tidy();
        }
        // An agent can't know how tall its words come out: what it added counts as one line that grew.
        let new =
            self.now.cards.iter().filter(|c| self.was.get(c.id).is_none()).map(|c| Card { h: MIN_H, ..c.clone() });
        let was: Vec<Card> = self.was.cards.iter().cloned().chain(new).collect();
        if self.now.make_room(&was) {
            self.now.tidy();
        }
    }

    /// What of the person's this deletes or rewrites.
    fn losses(&self) -> Vec<Loss> {
        in_reading_order(self.was.cards.iter().filter(|c| c.by == Author::You).collect())
            .into_iter()
            .filter_map(|c| {
                let becomes = self.now.get(c.id).map(|now| now.kind.clone());
                becomes.as_ref().is_none_or(|now| rewritten(&c.kind, now)).then(|| Loss {
                    id: c.id,
                    was: c.kind.clone(),
                    becomes,
                })
            })
            .collect()
    }

    /// What the agent hears: what it added and where, what else has another place or group now, and
    /// what lies over something else.
    fn report(&self) -> String {
        let changed: BTreeSet<CardId> =
            self.now.cards.iter().filter(|c| self.was.get(c.id) != Some(c)).map(|c| c.id).collect();
        if changed.is_empty() && self.now.cards.len() == self.was.cards.len() {
            return "Nothing changed: the board was already like that.".into();
        }
        let mut out = vec!["Done, as one Undo.".to_owned()];
        for c in self.now.cards.iter().filter(|c| self.was.get(c.id).is_none()) {
            let known = self
                .named
                .iter()
                .find(|(_, id)| **id == c.id)
                .map(|(name, _)| format!("{name} = "))
                .unwrap_or_default();
            let held = self.now.held_by(c.id);
            let holds = if held.is_empty() { String::new() } else { format!(" holds {}", listed(held)) };
            out.push(format!("{known}{} {} {}{holds}", name(&c.kind), c.id, place(c)));
        }
        for c in self.filled.iter().filter_map(|&id| self.now.get(id)) {
            let known = self
                .named
                .iter()
                .find(|(_, id)| **id == c.id)
                .map(|(name, _)| format!("{name} = "))
                .unwrap_or_default();
            out.push(format!(
                "{known}design {} {}, the empty one the user asked for it in. It kept its size.",
                c.id,
                place(c)
            ));
        }
        let moved: Vec<String> = moved(self.was, &self.now)
            .into_iter()
            .map(|c| format!("{} {} {}", name(&c.kind), c.id, place(c)))
            .collect();
        if !moved.is_empty() {
            out.push(format!("Now at: {}.", some_of(&moved, "; ")));
        }
        out.extend(self.regrouped());
        let arrows: Vec<CardId> = self
            .was
            .cards
            .iter()
            .filter(|c| {
                matches!(c.kind, Kind::Arrow { .. }) && self.now.get(c.id).is_none() && !self.removed.contains(&c.id)
            })
            .map(|c| c.id)
            .collect();
        if !arrows.is_empty() {
            out.push(format!("Gone with what they joined: arrow {}.", listed(arrows)));
        }
        let left: Vec<CardId> = self.left.iter().copied().filter(|&id| self.now.get(id).is_some()).collect();
        if !left.is_empty() {
            out.push(format!(
                "Pen lines aren't arranged and stay where they are: {}. Move them yourself.",
                listed(left)
            ));
        }
        if !self.spare.is_empty() {
            let spare: Vec<&str> = self.spare.iter().copied().collect();
            out.push(format!(
                "Left out: {}. A note, text and widget are as tall as what's in them, and only text has a size.",
                spare.join(", ")
            ));
        }
        for (id, path) in self.copied.iter().filter(|(id, _)| self.now.get(*id).is_some()) {
            out.push(format!("Design {id} is a copy of {path}: what changes in the file later doesn't change it."));
        }
        // What a page asks the web for, it doesn't get.
        for c in self.now.cards.iter().filter(|c| changed.contains(&c.id)) {
            let Kind::Design { page: Some(page), .. } = &c.kind else { continue };
            let missing = self
                .s
                .designs
                .store
                .html(page)
                .map(|html| [source::outside(&html), source::beside(&html)].concat())
                .unwrap_or_default();
            if !missing.is_empty() {
                out.push(format!(
                    "Design {} has no network and no files, so this is missing from it: {}. Put it in the page itself.",
                    c.id,
                    missing.join(", ")
                ));
            }
        }
        for group in self.was.cards.iter().filter(|c| c.kind.is_group() && self.now.get(c.id).is_none()) {
            let left: Vec<CardId> =
                self.was.held_by(group.id).into_iter().filter(|&id| self.now.get(id).is_some()).collect();
            if !left.is_empty() {
                out.push(format!("Group {} is gone; what it held stays: {}.", group.id, listed(left)));
            }
        }
        let clashes = self.now.clashes(&changed);
        if !clashes.is_empty() {
            let pairs: Vec<String> = clashes.iter().take(CLASHES).map(|[a, b]| format!("{a} and {b}")).collect();
            let more =
                if clashes.len() > CLASHES { format!(" and {} more", clashes.len() - CLASHES) } else { String::new() };
            out.push(format!("Lying over each other: {}{more}.", pairs.join(", ")));
        }
        out.join("\n")
    }
}

impl Work<'_> {
    /// What came into a group that was there before, or left one, whether or not it was meant to.
    fn regrouped(&self) -> Option<String> {
        let both =
            self.now.cards.iter().filter(|c| !matches!(c.kind, Kind::Arrow { .. }) && self.was.get(c.id).is_some());
        let there = |b: &Board, group: Option<CardId>| group.filter(|&group| b.get(group).is_some());
        let lines: Vec<String> = both
            .filter_map(|c| {
                let (from, to) = (self.was.group_of(c.id), self.now.group_of(c.id));
                if from == to {
                    return None;
                }
                // A new group says what it holds, and one that's gone what it leaves.
                match (there(self.was, to), there(&self.now, from)) {
                    (Some(to), _) => Some(format!("{} is now in {to}", c.id)),
                    (None, Some(from)) if to.is_none() => Some(format!("{} left {from}", c.id)),
                    _ => None,
                }
            })
            .collect();
        (!lines.is_empty()).then(|| format!("{}.", some_of(&lines, "; ")))
    }
}

/// Why an agent can't make a design yet.
const NO_DESIGNS: &str = "the user hasn't added Design to Molly, so agents don't make designs. They can add it with + in the chat box. Offer another way, or stop here.";

fn full() -> String {
    format!("the board is full ({MAX_CARDS} things). Remove something first.")
}

/// What the person's things are in a word: "note", or "thing" when they are of several kinds.
fn noun(losses: &[&Loss]) -> &'static str {
    let word = |l: &Loss| if matches!(l.was, Kind::Widget(_)) { "thing" } else { name(&l.was) };
    let first = losses.first().map_or("thing", |l| word(l));
    if losses.iter().all(|l| word(l) == first) { first } else { "thing" }
}

/// The question on the card, what goes in words, and its two answers.
fn asking(s: &Molly, losses: &[Loss]) -> (String, String, [String; 2]) {
    let yours = |n: usize, noun: &str| match (n, noun) {
        (1, "thing") => "something of yours".to_owned(),
        (1, noun) => format!("your {noun}"),
        (n, noun) => format!("{n} of your {noun}s"),
    };
    let them = if losses.len() == 1 { "it" } else { "them" };
    // A file or a chat only leaves the board: it isn't deleted itself.
    let deletes = |noun: &str| matches!(noun, "note" | "group");
    let (gone, new): (Vec<&Loss>, Vec<&Loss>) = losses.iter().partition(|l| l.becomes.is_none());
    let (going, changing) = (noun(&gone), noun(&new));
    let go = if deletes(going) {
        format!("Delete {}", yours(gone.len(), going))
    } else {
        format!("Take {} off the board", yours(gone.len(), going))
    };
    let verb = if changing == "group" { "Rename" } else { "Rewrite" };
    let (summary, yes) = match (gone.len(), new.len()) {
        (_, 0) => (go, if deletes(going) { format!("Delete {them}") } else { format!("Take {them} off") }),
        (0, n) => (format!("{verb} {}", yours(n, changing)), format!("{verb} {them}")),
        (_, n) => {
            let others = match n {
                _ if going != changing => yours(n, changing),
                1 => "another".into(),
                n => format!("{n} more"),
            };
            (format!("{go} and {} {others}", verb.to_lowercase()), "Change them".into())
        }
    };
    let said = |k: &Kind| said(s, k);
    // What goes comes before what's only rewritten.
    let lines: Vec<String> = gone
        .iter()
        .chain(&new)
        .map(|l| {
            let was = said(&l.was);
            // Beside something rewritten, what goes says that it goes.
            let mark = if new.is_empty() {
                ""
            } else if deletes(name(&l.was)) {
                "Delete "
            } else {
                "Take off "
            };
            match l.becomes.as_ref().map(said) {
                None if l.was.is_group() => format!("{mark}{was} (what's in it stays)"),
                None => format!("{mark}{was}"),
                Some(now) if now == was => format!("{was} is rewritten"),
                Some(now) if l.was.is_group() => format!("Rename {was}\nto {now}"),
                Some(now) => format!("Rewrite {was}\nas {now}"),
            }
        })
        .collect();
    // One of several lines stands apart from the next.
    let detail = lines.join(if lines.iter().any(|l| l.contains('\n')) { "\n\n" } else { "\n" });
    (summary, detail, [yes, format!("Keep {them}")])
}

/// What becomes of each thing that's rewritten and not taken away, for beside the things
/// themselves: what it was can be read there.
pub(super) fn becoming(s: &Molly, losses: &[Loss]) -> Vec<String> {
    // A note goes by its first few words.
    let short = |was: &Kind| match was {
        Kind::Note { text, .. } => text.lines().map(crate::activity::plain).find(|l| !l.is_empty()).map_or_else(
            || said(s, was),
            |line| {
                format!(
                    "“{}”",
                    visible_text(&line.split_whitespace().take(NAMED_WORDS).collect::<Vec<_>>().join(" "), "\n")
                )
            },
        ),
        was => said(s, was),
    };
    let changing: Vec<(&Kind, &Kind)> = losses.iter().filter_map(|l| Some((&l.was, l.becomes.as_ref()?))).collect();
    // The only one whose words are faint needs no name.
    let one = changing.len() == 1;
    changing
        .into_iter()
        .map(|(was, now)| {
            let words = said(s, now);
            if words == said(s, was) {
                format!("{} is rewritten", short(was))
            } else if !one {
                format!("{} becomes {words}", short(was))
            } else if was.is_group() {
                format!("Its new name: {words}")
            } else {
                format!("Its new words: {words}")
            }
        })
        .collect()
}

/// What someone wrote, for the card that asks: as much of it as there's room for.
fn quoted(words: &str) -> String {
    let (words, more) =
        words.char_indices().nth(ASKED_WORDS).map_or((words, ""), |(at, _)| (words[..at].trim_end(), " and more"));
    format!("“{}”{more}", visible_text(words, "\n"))
}

/// A thing on the board in a few words: what it says, or what it is.
fn said(s: &Molly, kind: &Kind) -> String {
    match kind {
        Kind::Note { text, files, .. } => {
            let with: Vec<&str> = files.iter().map(|f| f.name.as_str()).collect();
            // As the note reads, without its marks.
            let read: Vec<String> = text.lines().map(crate::activity::plain).filter(|l| !l.is_empty()).collect();
            let read = if read.is_empty() { text.trim().to_owned() } else { read.join(" · ") };
            let words = if read.is_empty() { "A note".to_owned() } else { quoted(&read) };
            if with.is_empty() { words } else { format!("{words} with {}", with.join(", ")) }
        }
        Kind::File { path } => file_name(path).to_owned(),
        Kind::Chat { chat } => {
            s.threads.iter().find(|t| t.id == *chat).map_or("A deleted chat".into(), |t| format!("“{}”", t.title))
        }
        Kind::Group { title } if title.is_empty() => "A group with no title".into(),
        Kind::Group { title } => format!("“{title}”"),
        Kind::Text { text, .. } => quoted(text),
        Kind::Shape { text, .. }
        | Kind::Arrow { text, .. }
        | Kind::Drawing { title: text, .. }
        | Kind::Design { title: text, .. }
            if !text.trim().is_empty() =>
        {
            format!("“{}”", visible_text(text, "\n"))
        }
        Kind::Shape { .. } => "A shape".into(),
        Kind::Arrow { .. } => "An arrow".into(),
        Kind::Ink { .. } => "A pen line".into(),
        Kind::Drawing { .. } => "A drawing".into(),
        Kind::Design { .. } => "A design".into(),
        Kind::Later(_) => "Something made in a newer Molly".into(),
        Kind::Widget(w) if w.title.is_empty() => quoted(&w.plain()),
        Kind::Widget(w) => format!("“{}”", w.title),
    }
}

fn file_name(path: &str) -> &str {
    Path::new(path).file_name().and_then(|n| n.to_str()).unwrap_or(path)
}

impl Molly {
    /// A file the chat's agent may put on its board: one in the chat's folder, or one the chat
    /// already has.
    fn board_file(&self, thread: usize, path: &str) -> Result<Attachment, String> {
        let folder = self.chat_folder_path(thread);
        let file = self
            .attachments_arg(Some(&json!([path])), folder.as_deref())
            .map(|mut files| files.pop())
            .ok()
            .flatten()
            .ok_or_else(|| format!("{path} isn't a file Molly can read."))?;
        let real = |path: &str| std::fs::canonicalize(path).ok();
        let at = real(&file.path);
        let inside =
            folder.as_deref().and_then(real).zip(at.as_ref()).is_some_and(|(folder, at)| at.starts_with(folder));
        let same = |path: &str| path == file.path;
        let has = |t: &crate::thread::Thread| {
            t.items.iter().any(|i| match i {
                Item::User { attachments, .. } => attachments.iter().any(|a| same(&a.path)),
                Item::Shown { what: ShownKind::Image | ShownKind::File, target, .. } => same(target),
                _ => false,
            }) || t.board.cards.iter().any(|c| match &c.kind {
                Kind::File { path } => same(path),
                Kind::Note { files, .. } => files.iter().any(|f| same(&f.path)),
                _ => false,
            })
        };
        if !inside && !self.threads.iter().find(|t| t.id == thread).is_some_and(has) {
            return Err(format!(
                "{path} is outside this chat's folder. show it in the chat first, then use the path that gives you."
            ));
        }
        Ok(file)
    }

    /// The line `molly_context` has for the board.
    pub(crate) fn board_line(&self, thread: usize) -> Option<String> {
        let count = self.board(Some(thread))?.cards.len();
        let shown = if self.board_shown_for(thread) { ", on screen" } else { "" };
        let selected: Vec<String> =
            self.boards.get(&Some(thread)).into_iter().flat_map(|ui| &ui.selected).map(CardId::to_string).collect();
        let selected = if selected.is_empty() {
            String::new()
        } else {
            format!(", the user has selected {}", some_of(&selected, " "))
        };
        Some(match count {
            0 => format!("board: empty{shown}"),
            1 => format!("board: 1 card{shown}{selected}"),
            n => format!("board: {n} cards{shown}{selected}"),
        })
    }

    fn board_shown_for(&self, thread: usize) -> bool {
        self.board_showing() && self.board_key() == Some(thread)
    }

    /// What a card is, where, and whose.
    fn card_head(&self, thread: usize, c: &Card) -> String {
        let ui = self.boards.get(&Some(thread));
        let whose = if c.by == Author::You { "user" } else { "you" };
        let selected = if ui.is_some_and(|ui| ui.selected.contains(&c.id)) { " · selected" } else { "" };
        let written = if writing(ui) == Some(c.id) { " · being written" } else { "" };
        format!("{} {} · {}{} · {whose}{selected}{written}", name(&c.kind), c.id, place(c), looks(c))
    }

    /// All an agent gets to know of another chat.
    fn chat_says(&self, chat: usize, words: usize) -> String {
        match self.threads.iter().find(|t| t.id == chat) {
            Some(t) => format!(
                "“{}” (chat {chat}, {})",
                brief(&t.title, words),
                if t.archived { "archived" } else { status(t) }
            ),
            None => format!("chat {chat}, which was deleted"),
        }
    }

    /// The same with what it says, on one line.
    fn card_line(&self, thread: usize, c: &Card, words: usize) -> String {
        let head = self.card_head(thread, c);
        let says = match &c.kind {
            Kind::File { path } => {
                let folder = self.chat_folder_path(thread);
                let name = folder
                    .and_then(|folder| Some(Path::new(path).strip_prefix(folder).ok()?.to_string_lossy().into_owned()))
                    .unwrap_or_else(|| path.clone());
                if Path::new(path).is_file() { name } else { format!("{name} (isn't there any more)") }
            }
            Kind::Chat { chat } => self.chat_says(*chat, words),
            Kind::Ink { .. } => format!("a pen line; {} shows it", super::look::NAME),
            _ => brief(&cards::words(self, c), words),
        };
        if says.is_empty() { head } else { format!("{head}: {says}") }
    }

    /// `board_read`.
    pub(crate) fn agent_board_read(&mut self, call: Call) {
        let read = self.agent_board(call.thread, &call.args);
        let since = self.since_told(call.thread).filter(|_| read.is_ok());
        let (thread, right) = (call.thread, read.is_ok());
        let heard = call
            .heard(read.map(|text| json!({ "text": since.into_iter().chain([text]).collect::<Vec<_>>().join("\n") })));
        if heard && right {
            self.told(thread);
        }
    }

    /// What changed on the board since its agent was last told how it is.
    fn since_told(&self, thread: usize) -> Option<String> {
        since(self.boards.get(&Some(thread))?.told.as_ref()?, self.board(Some(thread))?)
    }

    /// The agent knows the board as it is now.
    fn told(&mut self, thread: usize) {
        let Some(cards) = self.board(Some(thread)).map(|b| b.cards.clone()) else { return };
        self.boards.entry(Some(thread)).or_default().told = Some(Board { cards, ..Board::default() });
    }

    fn agent_board(&self, thread: usize, args: &Value) -> Result<String, String> {
        let board = self.board(Some(thread)).ok_or("That chat is gone.")?;
        let mut out = match args.get("ids").filter(|v| !v.is_null()) {
            Some(ids) => self.whole_cards(thread, board, ids)?,
            None => self.board_list(thread, board),
        };
        match args["guide"].as_str() {
            None => {}
            Some("look") => out.push_str(&format!("\n\n{GUIDE}")),
            Some("widget") => out.push_str(&format!("\n\nA widget:\n{}", Widget::GUIDE)),
            Some("design") if self.settings.design => out.push_str(&format!(
                "\n\n{}",
                self.skills.guide("design").ok_or("Molly's Design skill can't be read.")?
            )),
            Some("design") => out.push_str(&format!("\n\nNo designs: {NO_DESIGNS}")),
            Some(other) => return Err(format!("guide is look, widget or design, not “{other}”.")),
        }
        Ok(out)
    }

    fn board_list(&self, thread: usize, board: &Board) -> String {
        let seen = match self.boards.get(&Some(thread)).filter(|ui| ui.placed.get()).map(BoardUi::seen) {
            Some(r) if self.board_shown_for(thread) => {
                let [x, y, w, h] = r.map(|v| v.round() as i32);
                format!("On screen: {x},{y} {w}×{h}.")
            }
            _ => {
                let [x, y] = self.board_middle(Some(thread)).map(|v| v.round() as i32);
                format!("Not on screen. The user will see it around {x},{y}.")
            }
        };
        if board.cards.is_empty() {
            return format!("{seen}\nThe board is empty.");
        }
        let count = board.cards.len();
        let words = (LIST_WORDS / count).clamp(CARD_WORDS.0, CARD_WORDS.1);
        let mut out = vec![seen, format!("{count} in all. {PLACES}")];
        out.extend(
            nested(board)
                .into_iter()
                .map(|(c, deep)| format!("{}{}", "  ".repeat(deep), self.card_line(thread, c, words))),
        );
        out.join("\n")
    }

    /// `ids` of a board in words, to go with a picture of them: what each is, where, what it says,
    /// and what the arrows join. `here`: for the agent whose board it is, which can change it.
    pub(super) fn board_part(&self, key: BoardKey, ids: &BTreeSet<CardId>, here: bool) -> String {
        let Some(board) = self.board(key) else { return String::new() };
        let part =
            Board { cards: board.cards.iter().filter(|c| ids.contains(&c.id)).cloned().collect(), ..Board::default() };
        let line = |c: &Card, deep: usize, most: Option<usize>| {
            let says = match &c.kind {
                Kind::Chat { chat } => self.chat_says(*chat, MAX_TITLE),
                Kind::Ink { .. } => "a pen line, which only the picture shows".into(),
                _ => cards::words(self, c),
            };
            let says = most.map_or_else(|| says.trim_end().to_owned(), |most| brief(&says, most));
            let indent = "  ".repeat(deep);
            let head = format!("{indent}{} {} · {}{}", name(&c.kind), c.id, place(c), looks(c));
            let page = match &c.kind {
                Kind::Design { page: Some(page), .. } => self.designs.store.file(page),
                _ => None,
            };
            let page = page.map(|file| format!("\n{indent}  Its page: {}", file.display())).unwrap_or_default();
            // More than one line goes under what says it, so none reads as another thing.
            let says = if says.is_empty() {
                says
            } else if says.contains('\n') {
                format!(":\n{indent}  {}", says.replace('\n', &format!("\n{indent}  ")))
            } else {
                format!(": {says}")
            };
            format!("{head}{says}{page}")
        };
        let cards = nested(&part);
        let mut lines: Vec<String> = cards.iter().map(|(c, deep)| line(c, *deep, None)).collect();
        let cut = lines.iter().map(|l| l.chars().count()).sum::<usize>() > WHOLE_WORDS;
        if cut {
            let most = (WHOLE_WORDS / lines.len()).clamp(CARD_WORDS.0, ASKED_WORDS);
            lines = cards.iter().map(|(c, deep)| line(c, *deep, Some(most))).collect();
        }
        let whose = if here { "this chat's board" } else { "a board in Molly" };
        let all = if ids.len() == board.cards.len() { "Everything" } else { "Part of what's" };
        let mut out = format!(
            "{all} on {whose}, as it was when the user attached it. {PLACES} What's in a group is under it. An arrow has the ids it joins.\n{}",
            lines.join("\n")
        );
        if cut {
            out.push_str("\nLong words are cut short here.");
        }
        if here {
            out.push_str("\nThese ids are the board's own: board_read has the rest of each and how it is now, board_look draws it closer, and board_edit changes it.");
            if cards.iter().any(|(c, _)| matches!(c.kind, Kind::Design { .. })) {
                out.push_str(" Change a design with board_edit's set, with find and replace. Never write to its file.");
            }
        }
        out
    }

    /// Cards with everything on them.
    fn whole_cards(&self, thread: usize, board: &Board, ids: &Value) -> Result<String, String> {
        let one = std::slice::from_ref(ids);
        let ids = ids.as_array().map_or(one, Vec::as_slice);
        let mut out = String::new();
        for (n, v) in ids.iter().enumerate() {
            let id = v.as_u64().or_else(|| v.as_str()?.trim().parse().ok()).and_then(|id| CardId::try_from(id).ok());
            let Some(c) = id.and_then(|id| board.get(id)) else {
                out.push_str(&format!("{v} isn't on the board.\n"));
                continue;
            };
            let head = self.card_head(thread, c);
            let whole = match &c.kind {
                Kind::Note { .. } => format!("{head}\n{}", cards::words(self, c)),
                Kind::Widget(w) => {
                    let made = json!({ "title": w.title, "parts": w.parts });
                    format!("{head}\n{}\nAs written: {made}", w.plain())
                }
                Kind::Drawing { svg, .. } => format!("{}\n{svg}", self.card_line(thread, c, MAX_TITLE)),
                Kind::Design { page: Some(page), .. } => {
                    format!("{}\n{}", self.card_line(thread, c, MAX_TITLE), self.whole_page(page))
                }
                Kind::Group { .. } => {
                    format!("{}\nholds {}", self.card_line(thread, c, MAX_TITLE), listed(board.held_by(c.id)))
                }
                _ => self.card_line(thread, c, MAX_TEXT),
            };
            if !out.is_empty() && out.chars().count() + whole.chars().count() > WHOLE_WORDS {
                out.push_str(&format!("…and {} more. Ask for fewer at a time.\n", ids.len() - n));
                break;
            }
            out.push_str(&whole);
            out.push_str("\n\n");
        }
        if out.is_empty() {
            return Err("Give the ids to read.".into());
        }
        Ok(out.trim_end().to_owned())
    }

    /// A design's page: all of it, or when it's long its outline and where to read the rest. What
    /// went wrong when it ran comes first.
    fn whole_page(&self, page: &PageId) -> String {
        let Some(html) = self.designs.store.html(page) else { return "Its page is gone from this computer.".into() };
        let wrong = match self.design_trouble(page) {
            Some(trouble) => format!("{trouble}\n"),
            None => String::new(),
        };
        if html.chars().count() <= PAGE_WORDS {
            return format!("{wrong}{html}");
        }
        let file = self.designs.store.file(page).map(|path| path.display().to_string()).unwrap_or_default();
        format!(
            "{wrong}It's long ({} KB). Read what you need of {file}, but change it only with board_edit.\n{}",
            html.len() / 1000,
            Some(source::outline(&html, 4_000))
                .filter(|o| !o.is_empty())
                .unwrap_or_else(|| "It has no headings, links or buttons.".into())
        )
    }

    /// What went wrong when a page ran, or that it hasn't run since Molly started and nobody knows.
    pub(super) fn design_trouble(&self, page: &PageId) -> Option<String> {
        match self.designs.trouble.get(page) {
            Some(trouble) => Some(format!("Went wrong when it ran:\n{}", trouble.lines().join("\n"))),
            None => (!self.designs.live.has_run(page))
                .then(|| "It hasn't run since Molly started, so whether anything goes wrong in it isn't known.".into()),
        }
    }

    /// What's there for new things to come in line with.
    fn board_by(&self, key: BoardKey) -> By {
        let Some(ui) = self.boards.get(&key).filter(|ui| ui.placed.get()) else {
            let ([x, y], [w, h]) = (self.board_middle(key), PAGE);
            return By { seen: [x - w / 2.0, y - h / 2.0, w, h], ids: BTreeSet::new(), page: PAGE };
        };
        let [.., w, h] = view::clear(ui, View { scale: 1.0, ..ui.view() });
        By { seen: ui.seen(), ids: ui.arrive.done().clone(), page: [w.max(1.0), h.max(1.0)] }
    }

    fn work_out(&self, thread: usize, args: &Value) -> Result<Work<'_>, String> {
        let was = self.board(Some(thread)).ok_or("That chat is gone.")?;
        let edits = edits(args);
        let edits = edits
            .as_array()
            .filter(|e| !e.is_empty())
            .ok_or(r#"Give edits: a list like [{"do":"note","text":"Hello"}]."#)?;
        if edits.len() > MAX_EDITS {
            return Err(format!("At most {MAX_EDITS} edits at a time; this has {}.", edits.len()));
        }
        let mut work = Work {
            s: self,
            thread,
            was,
            now: was.clone(),
            near: self.board_middle(Some(thread)),
            by: self.board_by(Some(thread)),
            writing: writing(self.boards.get(&Some(thread))),
            hand: was.with_held(&holding(self.boards.get(&Some(thread)))),
            named: BTreeMap::new(),
            loose: Vec::new(),
            removed: BTreeSet::new(),
            left: BTreeSet::new(),
            copied: Vec::new(),
            filled: Vec::new(),
            spare: BTreeSet::new(),
        };
        for (n, v) in edits.iter().enumerate() {
            let done = Edit::read(v)
                .and_then(|edit| {
                    work.spare.extend(SPARE.into_iter().filter(|key| edit.odd().any(|odd| odd == *key)));
                    work.run(&edit)
                })
                .and_then(|()| match work.writing {
                    Some(id) if work.now.get(id) != was.get(id) || work.now.adrift(id) => {
                        Err(format!("the user is writing in {id} right now. Leave it as it is, or try again later."))
                    }
                    _ => match work.hand.iter().find(|id| was.get(**id).is_some() && work.now.get(**id).is_none()) {
                        Some(id) => {
                            Err(format!("the user is moving {id} right now. Leave it as it is, or try again later."))
                        }
                        None => Ok(()),
                    },
                });
            if let Err(why) = done {
                let what = v["do"]
                    .as_str()
                    .filter(|what| EDITS.iter().any(|(name, _)| name == what))
                    .map(|what| format!(" ({what})"))
                    .unwrap_or_default();
                return Err(format!("Edit {}{what}: {why} Nothing was changed.", n + 1));
            }
        }
        work.finish();
        Ok(work)
    }

    /// `board_edit`. `agreed` is what the person has already said may go.
    pub(crate) fn agent_board_edit(&mut self, call: Call, agreed: Option<Vec<Loss>>) {
        if only_undo(&call.args) {
            return self.agent_board_undo(call);
        }
        let work = match self.work_out(call.thread, &call.args) {
            Ok(work) => work,
            Err(why) => return call.answer(Err(why)),
        };
        let losses = work.losses();
        let free = self.never_asks(call.thread);
        match agreed {
            _ if losses.is_empty() => {}
            Some(agreed) if agreed == losses => {}
            Some(_) => {
                return call.answer(Err(
                    "The board changed while the user was deciding, so nothing was done. Read it, then try again."
                        .into(),
                ));
            }
            None if free => {}
            None => return self.ask_board_edit(call, losses),
        }
        let mut said = work.report();
        if let Some(since) = self.since_told(call.thread) {
            said = format!("{since}\n{said}");
        }
        let Board { cards, last, .. } = work.now;
        if !self.board_shown_for(call.thread) {
            said.push_str("\nIt isn't on screen: the user opens it with this chat's Board tab.");
        }
        let thread = call.thread;
        let was = self.board(Some(thread)).map(|board| board.cards.clone()).unwrap_or_default();
        self.edit_board(Some(thread), Author::Agent, "Agent's changes", |board| {
            board.cards = cards;
            board.last = last;
        });
        super::told::tell(self, thread, &was);
        // One who stopped waiting for the person's yes finds out when it looks again.
        if call.heard(Ok(json!({ "text": said }))) {
            self.told(thread);
        }
    }

    /// Takes back the agent's own last step, when nothing has happened to the board since.
    fn agent_board_undo(&mut self, call: Call) {
        let (thread, key) = (call.thread, Some(call.thread));
        let ui = self.boards.get(&key);
        let why = match ui.and_then(|ui| ui.history.last()) {
            _ if writing(ui).is_some() => Some("The user is writing on the board right now. Try again later."),
            _ if !holding(ui).is_empty() => {
                Some("The user is moving something on the board right now. Try again later.")
            }
            None => Some("There's nothing to undo."),
            Some(step) if step.by != Author::Agent => Some(
                "The user has changed the board since your last edit, so undo would take back their change. Edit the board instead.",
            ),
            Some(_) => None,
        };
        if let Some(why) = why {
            return call.answer(Err(why.into()));
        }
        let was = self.board(key).cloned().unwrap_or_default();
        self.step_board(key, false);
        if let Some(ui) = self.boards.get_mut(&key) {
            ui.arrived = true;
        }
        let done = self
            .board(key)
            .and_then(|now| since(&was, now))
            .map(|line| line.replacen("Since you last looked", "Your last call is taken back", 1));
        if call.heard(Ok(json!({ "text": done.unwrap_or_else(|| "Your last call is taken back.".into()) }))) {
            self.told(thread);
        }
    }

    /// What of the person's the change behind a request would take away or rewrite.
    pub(super) fn board_losses(&self, request_id: &str) -> &[Loss] {
        let sent = self.browser_agent.sends.iter().find(|send| send.request_id == request_id).map(|send| &send.kind);
        if let Some(SendKind::Board(losses)) = sent { losses } else { &[] }
    }

    fn ask_board_edit(&mut self, call: Call, losses: Vec<Loss>) {
        if let Some(ui) = self.boards.get_mut(&Some(call.thread)) {
            ui.arrive.add(losses.iter().map(|loss| loss.id));
        }
        let (summary, detail, [yes, no]) = asking(self, &losses);
        self.browser_agent.send_seq += 1;
        let request_id = format!("send-{}", self.browser_agent.send_seq);
        if let Some(t) = self.threads.iter_mut().find(|t| t.id == call.thread) {
            t.push(Item::Approval {
                request_id: request_id.clone(),
                tool: "Board".into(),
                summary,
                detail,
                state: ApprovalState::Pending,
                options: vec![
                    ApprovalOption::new("allow", &yes, OptionKind::AllowOnce),
                    ApprovalOption::new("deny", &no, OptionKind::RejectOnce),
                ],
                diffs: Vec::new(),
                choice: None,
            });
        }
        self.browser_agent.sends.push(PendingSend::new(request_id, call, SendKind::Board(losses)));
    }
}

/// Whether a call asks for one thing: to take back the last.
fn only_undo(args: &Value) -> bool {
    matches!(edits(args).as_array().map(Vec::as_slice), Some([one]) if one["do"] == "undo" && Edit::read(one).is_ok())
}

fn writing(ui: Option<&BoardUi>) -> Option<CardId> {
    ui?.editing.as_ref().map(|(id, _)| *id)
}

fn holding(ui: Option<&BoardUi>) -> BTreeSet<CardId> {
    ui.map(|ui| ui.gesture.holds()).unwrap_or_default()
}

/// What a chat is doing, in a word or two.
pub(crate) fn status(t: &crate::thread::Thread) -> &'static str {
    match t.status {
        ThreadStatus::Working => "running",
        ThreadStatus::Waiting => "needs input",
        ThreadStatus::Idle if t.unread => "unread",
        ThreadStatus::Idle => "idle",
    }
}

#[cfg(test)]
pub(super) mod tests {
    use std::sync::mpsc::Receiver;

    use proptest::prelude::*;

    use super::super::model::{contains, overlaps};
    use super::*;
    use crate::board::model::ARROW_GAP;
    use crate::thread::Thread;

    pub type Answer = Receiver<Result<Value, String>>;

    /// Molly with chat 1, which may use its tools, and an idle chat 2.
    pub fn chats() -> Molly {
        let mut s = crate::tests::hermetic();
        for (id, title) in [(1, "Mine"), (2, "Fix the cart")] {
            s.threads.push(Thread::new(id, title.into(), None));
        }
        s.browser_agent.allowed.insert(1, true);
        s
    }

    pub fn call(s: &mut Molly, tool: &str, args: Value) -> Answer {
        let (call, answer) = Call::new(1, tool, args);
        s.run_workspace(call);
        answer
    }

    pub fn text(answer: Answer) -> Result<String, String> {
        answer.try_recv().expect("answered at once").map(|v| v["text"].as_str().expect("text").to_owned())
    }

    pub fn edit(s: &mut Molly, edits: Value) -> Result<String, String> {
        text(call(s, "board_edit", json!({ "edits": edits })))
    }

    fn read(s: &mut Molly, args: Value) -> String {
        text(call(s, "board_read", args)).expect("read")
    }

    pub fn cards_of(s: &Molly) -> &[Card] {
        &s.board(Some(1)).expect("the chat").cards
    }

    fn card(s: &Molly, id: CardId) -> &Card {
        s.board(Some(1)).and_then(|b| b.get(id)).expect("on the board")
    }

    /// Something the person puts there themselves.
    pub fn mine(s: &mut Molly, kind: Kind, r: [f32; 4]) -> CardId {
        s.edit_board(Some(1), Author::You, "Add", |b| b.add(kind, r, Author::You)).flatten().expect("room")
    }

    /// The card that waits for the person: its id, title, details and answers.
    pub fn asked(s: &Molly) -> Option<(String, String, String, Vec<String>)> {
        s.threads.iter().find(|t| t.id == 1)?.items.iter().rev().find_map(|i| match i {
            Item::Approval { request_id, summary, detail, options, state: ApprovalState::Pending, .. } => Some((
                request_id.clone(),
                summary.clone(),
                detail.clone(),
                options.iter().map(|o| o.label.clone()).collect(),
            )),
            _ => None,
        })
    }

    fn scratch(name: &str) -> std::path::PathBuf {
        let dir = std::env::temp_dir().join(format!("molly-board-{name}-{}", uuid::Uuid::now_v7()));
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn the_two_tools_stay_small() {
        let size = tools().iter().map(|t| t.to_string().len()).sum::<usize>();
        assert!(size <= 2_400, "every agent pays for {size} bytes on every turn");
        // What the list says an edit takes is what one can be given.
        let given = &tools()[1]["inputSchema"]["properties"]["edits"]["items"]["properties"];
        let listed: BTreeSet<&str> =
            given.as_object().unwrap().keys().map(String::as_str).filter(|key| *key != "do").collect();
        assert_eq!(listed, EDITS.iter().flat_map(|(_, takes)| takes.iter().copied()).collect());
    }

    #[test]
    fn a_note_takes_a_title_as_its_heading_and_any_bullet_as_a_list() {
        let mut s = chats();
        edit(&mut s, json!([
            { "do": "note", "title": "Monday", "text": "• Soup\n  • Bread\n☐ Buy leeks" }, { "do": "note", "title": "Tuesday", "text": "**Tuesday**\nFish" },
            { "do": "note", "title": "Wednesday" }, { "do": "note", "name": "thu", "text": "## Dinner\nEggs" }, { "do": "note", "text": "```\n• as it is\n```" },
        ])).unwrap();
        let texts = |s: &Molly| {
            cards_of(s)
                .iter()
                .map(|c| match &c.kind {
                    Kind::Note { text, .. } => text.clone(),
                    _ => String::new(),
                })
                .collect::<Vec<_>>()
        };
        assert_eq!(
            texts(&s),
            [
                "# Monday\n- Soup\n  - Bread\n- [ ] Buy leeks",
                "# Tuesday\nFish",
                "Wednesday",
                "## Dinner\nEggs",
                "```\n• as it is\n```"
            ]
        );
        edit(&mut s, json!([{ "do": "set", "id": 1, "title": "Sunday" }, { "do": "set", "id": 3, "title": "Midweek", "text": "• Rest" }])).unwrap();
        assert_eq!((texts(&s)[0].lines().next(), texts(&s)[2].as_str()), (Some("# Sunday"), "# Midweek\n- Rest"));
    }

    /// A note holds only so much, and a title over it takes some of that.
    #[test]
    fn a_title_never_pushes_a_notes_last_words_out() {
        let mut lost = Vec::new();
        let long = format!("{} The end", "word ".repeat(1_598).trim_end());
        assert!(long.chars().count() <= MAX_TEXT);
        let ends = |s: &Molly| cards_of(s).iter().all(|c| c.kind.text().is_some_and(|text| text.ends_with("The end")));
        // Given with its words, the agent hears that they don't fit.
        let mut s = chats();
        let new = edit(&mut s, json!([{ "do": "note", "title": "What to do next", "text": long }]));
        if new.is_ok() && !ends(&s) {
            lost.push(format!("a new note: {new:?}"));
        }
        // A box to tick is longer in a note than it was sent.
        let boxes = format!("{}\nThe end", "☐ a\n".repeat(1_990).trim_end());
        let mut s = chats();
        let new = edit(&mut s, json!([{ "do": "note", "text": boxes }]));
        if new.is_ok() && !ends(&s) {
            lost.push(format!("a new note with boxes: {new:?}"));
        }
        // Given later, to a note the person wrote.
        let mut s = chats();
        s.permission = crate::state::Permission::FullAccess;
        let id = mine(&mut s, Kind::note(long), [0.0, 0.0, 240.0, 40.0]);
        let set = edit(&mut s, json!([{ "do": "set", "id": id, "title": "What to do next" }]));
        if !ends(&s) {
            lost.push(format!("the person's note: {set:?}"));
        }
        // With both, a title takes the place of the heading in the words.
        let id = cards_of(&s)[0].id;
        let boxes = format!("# {}\n{}\nThe end", "old ".repeat(40), "☐ a\n".repeat(980).trim_end());
        edit(&mut s, json!([{ "do": "set", "id": id, "title": "New", "text": boxes }])).unwrap();
        assert!(ends(&s) && cards_of(&s)[0].kind.text().is_some_and(|text| text.starts_with("# New\n- [ ] a")));
        assert!(lost.is_empty(), "last words cut, and what the agent heard: {lost:#?}");
    }

    #[test]
    fn a_height_or_size_a_note_has_no_use_for_stops_nothing() {
        let mut s = chats();
        let said = edit(&mut s, json!([
            { "do": "note", "text": "One", "h": 90, "size": "small", "as": "a" }, { "do": "text", "text": "Title", "size": "large", "height": 40 },
            { "do": "shape", "form": "box", "text": "Two", "x": 600, "y": 0, "w": 200, "height": 120 }, { "do": "set", "id": 1, "tone": "blue" },
        ])).unwrap();
        assert!(said.contains("Left out: h, height, size."), "{said}");
        let cards = cards_of(&s);
        assert!(cards[0].h < 90.0 && cards[0].tone == Tone::Blue, "{cards:?}");
        assert!(matches!(cards[1].kind, Kind::Text { size: TextSize::Large, .. }));
        assert_eq!(cards[2].h, 120.0, "a shape has a height of its own");
        assert!(!edit(&mut s, json!([{ "do": "note", "text": "Three" }])).unwrap().contains("Left out"));
    }

    #[test]
    fn one_call_builds_a_board_and_one_undo_takes_it_back() {
        let mut s = chats();
        let said = edit(&mut s, json!([
            { "do": "group", "title": "Launch", "as": "launch" },
            { "do": "note", "text": "Name it", "into": "launch", "as": "name" },
            { "do": "note", "text": "Ship it", "into": "launch" },
            { "do": "chat", "chat": 2, "x": 1000, "y": 0 },
            { "do": "widget", "widget": { "title": "Price", "parts": [{ "part": "slider", "id": "p", "label": "Price", "max": 9 }] }, "as": "price" },
            { "do": "set", "id": "price", "title": "Pricing" },
            { "do": "note", "text": "Later", "as": "later" },
            { "do": "remove", "ids": ["later"] },
        ])).unwrap();
        assert!(
            said.starts_with("Done")
                && said.contains("launch = group 1")
                && said.contains("holds 2 3")
                && said.contains("name = note 2"),
            "{said}"
        );
        assert!(
            said.contains("chat 4 1000,0 ")
                && said.contains("price = widget 5")
                && !said.contains("over each other")
                && !said.contains("later"),
            "{said}"
        );
        assert!(cards_of(&s).iter().all(|c| c.by == Author::Agent) && cards_of(&s).len() == 5);
        assert!(matches!(&card(&s, 5).kind, Kind::Widget(w) if w.title == "Pricing"));
        assert_eq!(s.board(Some(1)).unwrap().held_by(1), [2, 3]);
        assert!(card(&s, 3).y > card(&s, 2).y, "a group's notes go down it");
        assert_eq!(s.boards[&Some(1)].history.steps().count(), 1);
        assert_eq!(s.step_board(Some(1), false), Some("Agent's changes"));
        assert!(cards_of(&s).is_empty() && !s.boards[&Some(1)].history.can(false));
        s.step_board(Some(1), true);
        assert_eq!(cards_of(&s).len(), 5);
        // The ids of what was undone are never given to something else.
        s.step_board(Some(1), false);
        edit(&mut s, json!([{ "do": "note", "text": "New" }])).unwrap();
        assert!(cards_of(&s)[0].id > 6);
    }

    #[test]
    fn a_flow_left_plain_says_by_colour_where_a_choice_is_and_where_it_ends() {
        let tones = |edits: Value| {
            let mut s = chats();
            edit(&mut s, edits).unwrap();
            cards_of(&s).iter().filter(|c| !matches!(c.kind, Kind::Arrow { .. })).map(|c| c.tone).collect::<Vec<_>>()
        };
        let shape = |form: &str, name: &str| json!({ "do": "shape", "form": form, "text": name, "as": name });
        let to = |a: &str, b: &str| json!({ "do": "arrow", "from": a, "to": b });
        assert_eq!(
            tones(
                json!([{ "do": "note", "text": "Order", "as": "a" }, shape("diamond", "b"), shape("box", "c"), shape("oval", "d"), to("a", "b"), to("b", "c"), to("c", "d")])
            ),
            [Tone::Plain, Tone::Yellow, Tone::Plain, Tone::Green]
        );
        // A map of ovals alone, shapes nothing joins, and one the agent coloured are left as they are.
        assert_eq!(tones(json!([shape("oval", "a"), shape("oval", "b"), to("a", "b")])), [Tone::Plain; 2]);
        assert_eq!(tones(json!([shape("oval", "a"), shape("diamond", "b")])), [Tone::Plain; 2]);
        let mut pink = shape("box", "a");
        pink["tone"] = json!("pink");
        assert_eq!(tones(json!([pink, shape("diamond", "b"), to("a", "b")])), [Tone::Pink, Tone::Plain]);
    }

    #[test]
    fn a_few_words_on_a_note_go_in_a_box_among_a_flows_shapes() {
        let flow = |first: Value, last: &str| {
            let mut s = chats();
            let mut first = first;
            first["as"] = json!("a");
            edit(&mut s, json!([first, { "do": "note", "text": "Bake", "as": "b" }, { "do": last, "text": "Pick up", "as": "c" }, { "do": "arrow", "from": "a", "to": "b" }, { "do": "arrow", "from": "b", "to": "c" }])).unwrap();
            [1, 2, 3].map(|id| (name(&card(&s, id).kind), card(&s, id).w))
        };
        assert_eq!(flow(json!({ "do": "note", "text": "Order comes in" }), "shape"), [("shape", 160.0); 3]);
        // Notes alone are alike already, and one that says more stays a note.
        assert_eq!(flow(json!({ "do": "note", "text": "Order comes in" }), "note"), [("note", 240.0); 3]);
        let long = "Someone orders bread, online or in the shop, before nine";
        assert_eq!(
            flow(json!({ "do": "note", "text": long }), "shape").map(|(kind, _)| kind),
            ["note", "shape", "shape"]
        );
        assert_eq!(
            flow(json!({ "do": "note", "text": "Order", "x": 0, "y": 0 }), "shape").map(|(kind, _)| kind),
            ["note", "shape", "shape"]
        );
    }

    #[test]
    fn a_flow_without_places_is_laid_out_along_its_arrows() {
        let mut s = chats();
        edit(&mut s, json!([
            { "do": "text", "text": "Order to pickup", "size": "large" },
            { "do": "note", "text": "Order", "as": "a" }, { "do": "note", "text": "Bake", "as": "b" }, { "do": "shape", "form": "oval", "text": "Pick up", "as": "c" },
            { "do": "arrow", "from": "a", "to": "b" }, { "do": "arrow", "from": "b", "to": "c", "text": "ready" },
        ])).unwrap();
        let [title, a, b, c] = [1, 2, 3, 4].map(|id| card(&s, id).rect());
        assert!(title[1] + title[3] < a[1] && title[0] == a[0], "{title:?} {a:?}");
        assert!(
            b[0] == a[0] + a[2] + ARROW_GAP && c[0] > b[0] + b[2] + ARROW_GAP,
            "one after another, with room for the word: {b:?} {c:?}"
        );
        let middle = |r: [f32; 4]| r[1] + r[3] / 2.0;
        assert!((middle(a) - middle(b)).abs() <= 1.0 && (middle(b) - middle(c)).abs() <= 1.0);
        // In a group the arrows only come after it.
        let mut s = chats();
        edit(&mut s, json!([
            { "do": "note", "text": "One", "as": "a" }, { "do": "note", "text": "Two", "as": "b" }, { "do": "group", "ids": ["a", "b"], "title": "Steps" }, { "do": "arrow", "from": "a", "to": "b" },
        ])).unwrap();
        let [a, b] = [1, 2].map(|id| card(&s, id).rect());
        assert_eq!((b[0], b[1]), (a[0] + a[2] + ARROW_GAP, a[1]));
        assert_eq!(s.board(Some(1)).unwrap().held_by(3), [1, 2, 4], "with their arrow");
    }

    #[test]
    fn notes_put_too_close_for_their_words_end_up_clear_of_each_other() {
        let mut s = chats();
        let long = "Bake the bread\nOpen the shop\nCount the till\nSweep up";
        edit(&mut s, json!([
            { "do": "note", "text": long, "x": 0, "y": 0 }, { "do": "note", "text": long, "x": 0, "y": 64 }, { "do": "note", "text": "Later", "x": 0, "y": 128 },
            { "do": "note", "text": "Beside", "x": 300, "y": 64 },
        ])).unwrap();
        let r = |id: CardId| card(&s, id).rect();
        let feet = |id: CardId| r(id)[1] + r(id)[3];
        assert_eq!((r(1)[1], r(2)[1], r(3)[1], r(4)[1]), (0.0, feet(1) + GAP, feet(2) + GAP, 64.0));
    }

    #[test]
    fn things_without_a_place_are_laid_out_in_order_where_the_person_looks_and_clear_of_the_rest() {
        let mut s = chats();
        let there = mine(&mut s, Kind::note("Mine"), [-120.0, -40.0, 240.0, 40.0]);
        let notes: Vec<Value> = (0..8).map(|n| json!({ "do": "note", "text": format!("Note {n}") })).collect();
        edit(&mut s, json!(notes)).unwrap();
        let b = s.board(Some(1)).unwrap();
        let new: Vec<&Card> = in_reading_order(b.cards.iter().filter(|c| c.id != there).collect());
        assert_eq!(new.iter().map(|c| c.id).collect::<Vec<_>>(), (2..10).collect::<Vec<_>>());
        assert!(b.clashes(&b.cards.iter().map(|c| c.id).collect()).is_empty());
        assert_eq!(card(&s, there).rect()[..2], [-120.0, -40.0]);
        assert!(bounds(new.iter().map(|c| c.rect())).unwrap().iter().all(|v| v.abs() < 1_500.0), "near the middle");
        // Notes put in a group as they're made come as one block too.
        let said = edit(&mut s, json!([{ "do": "note", "text": "a", "as": "a" }, { "do": "note", "text": "b", "as": "b" }, { "do": "group", "ids": ["a", "b"], "title": "Both", "as": "g" }])).unwrap();
        assert!(said.contains("holds 10 11") && !said.contains("over each other"), "{said}");
    }

    #[test]
    fn what_comes_one_call_at_a_time_lines_up_as_if_it_came_at_once() {
        let group = |name: &str, notes: usize| {
            let held = (0..notes).map(|n| json!({ "do": "note", "text": format!("{name} {n}"), "into": name }));
            json!([json!({ "do": "group", "title": name, "as": name })].into_iter().chain(held).collect::<Vec<_>>())
        };
        // Groups are columns to read side by side, and the next row begins under the first.
        let mut s = chats();
        for (name, notes) in [("Food", 5), ("People", 3), ("Day", 4), ("Later", 2)] {
            edit(&mut s, group(name, notes)).unwrap();
        }
        let groups: BTreeMap<CardId, [f32; 4]> =
            cards_of(&s).iter().filter(|c| c.kind.is_group()).map(|c| (c.id, c.rect())).collect();
        let [a, b, c, d] = groups.values().copied().collect::<Vec<_>>()[..] else { panic!("four groups") };
        assert_eq!((a[1], b[1]), (b[1], c[1]), "their tops are in line: {groups:?}");
        assert_eq!((b[0], c[0]), (a[0] + a[2] + GAP, b[0] + b[2] + GAP));
        assert!(d[1] > a[1] && [a, b, c].iter().any(|up| up[0] == d[0]), "{groups:?}");
        // Something large goes beside all of it, in line with its top.
        let mut s = chats();
        for r in [[0.0, 0.0, 240.0, 40.0], [304.0, 104.0, 200.0, 200.0]] {
            mine(&mut s, Kind::Shape { form: Form::Box, text: "Mine".into() }, r);
        }
        edit(&mut s, json!([{ "do": "shape", "form": "box", "text": "Large", "w": 900, "h": 600 }])).unwrap();
        assert_eq!(card(&s, 3).rect()[..2], [504.0 + GAP, 0.0]);
        // Notes are a list to read down, and what the person put there stays.
        let mut s = chats();
        mine(&mut s, Kind::note("Mine"), [-120.0, -40.0, 240.0, 40.0]);
        for n in 0..14 {
            edit(&mut s, json!([{ "do": "note", "text": format!("Note {n}") }])).unwrap();
        }
        let notes: Vec<[f32; 4]> = cards_of(&s).iter().map(Card::rect).collect();
        let columns: BTreeSet<i32> = notes.iter().map(|r| r[0] as i32).collect();
        assert_eq!((notes.len(), columns.len()), (15, 3), "{notes:?}");
        assert!(
            notes
                .windows(2)
                .filter(|two| two[0][0] == two[1][0])
                .all(|two| (GAP..2.0 * GAP).contains(&(two[1][1] - two[0][1] - two[0][3]))),
            "one under the other: {notes:?}"
        );
        assert_eq!(notes[0][..2], [-120.0, -40.0]);
    }

    #[test]
    fn a_call_with_a_wrong_edit_changes_nothing_and_says_which_and_what_to_do() {
        let mut s = chats();
        let note = mine(&mut s, Kind::note("Mine"), [0.0, 0.0, 240.0, 40.0]);
        let group = mine(&mut s, Kind::Group { title: "G".into() }, [900.0, 0.0, 400.0, 400.0]);
        let inner = mine(&mut s, Kind::Group { title: "I".into() }, [950.0, 60.0, 200.0, 200.0]);
        let before = cards_of(&s).to_vec();
        let long = "x".repeat(MAX_TEXT + 1);
        for (wrong, says) in [
            (json!("note"), "an edit is an object"),
            (json!({}), "say what to do: note, text, shape"),
            (json!({ "do": "fly" }), "there's no “fly”"),
            (json!({ "do": "note" }), "give the note's text"),
            (json!({ "do": "note", "text": "  \n" }), "needs some text"),
            (json!({ "do": "note", "text": 5 }), "text is text"),
            (json!({ "do": "note", "text": long }), "a note holds 8000"),
            (json!({ "do": "note", "text": "a", "x": 5 }), "both x and y"),
            (json!({ "do": "note", "text": "a", "x": "left", "y": 0 }), "x is a number"),
            (
                json!({ "do": "note", "text": "a", "font": "Inter" }),
                "doesn't take “font”. It takes title, text, tone, x, y, w, into, as",
            ),
            (json!({ "do": "note", "text": "a", "as": "7" }), "taken for an id"),
            (json!({ "do": "note", "text": "a", "as": "fine" }), "already names another"),
            (json!({ "do": "note", "text": "a", "into": note }), "is a note, not a group"),
            (json!({ "do": "note", "text": "a", "into": "nowhere" }), "nothing is named “nowhere”"),
            (json!({ "do": "file" }), "give the file's path"),
            (json!({ "do": "file", "path": "/nowhere/a.png" }), "isn't a file Molly can read"),
            (json!({ "do": "chat", "chat": 9 }), "there's no chat 9. chats lists"),
            (json!({ "do": "chat", "chat": 1 }), "that's this chat"),
            (json!({ "do": "chat", "chat": -1 }), "give the chat's id"),
            (json!({ "do": "group", "ids": ["ok"], "x": 0, "y": 0 }), "Leave out x, y, w and h"),
            (json!({ "do": "group", "title": "x".repeat(MAX_TITLE + 1) }), "at most 200"),
            (json!({ "do": "widget" }), "give the widget"),
            (json!({ "do": "widget", "widget": { "parts": [{ "part": "video" }] } }), "Part 1"),
            (json!({ "do": "set", "id": note }), "say what to change"),
            (json!({ "do": "set", "text": "a" }), "say which with id"),
            (json!({ "do": "set", "id": "ok", "size": "large" }), "is a note: it has no size"),
            (json!({ "do": "set", "id": group, "text": "a" }), "is a group: it has no text"),
            (
                json!({ "do": "set", "id": note, "widget": { "parts": [{ "part": "text", "text": "a" }] } }),
                "not a widget",
            ),
            (json!({ "do": "move", "id": note }), "give x and y, or into"),
            (json!({ "do": "move", "x": 0, "y": 0 }), "say which with ids"),
            (json!({ "do": "move", "id": group, "into": group }), "can't go inside itself"),
            (json!({ "do": "move", "id": group, "into": inner }), "can't go inside itself"),
            (json!({ "do": "arrange", "ids": [note], "how": "spiral" }), "flow, row, column or grid, not “spiral”"),
            (json!({ "do": "arrange", "ids": [inner] }), "holds nothing"),
            (json!({ "do": "front", "ids": [] }), "say which with ids"),
            (json!({ "do": "remove", "ids": [77] }), "“77” isn't on the board. board_read"),
            (json!({ "do": "remove", "ids": [{}] }), "an id is a number"),
        ] {
            let why = edit(&mut s, json!([{ "do": "note", "text": "First", "as": "fine" }, { "do": "remove", "id": "fine" }, { "do": "note", "text": "Again", "as": "ok" }, wrong])).unwrap_err();
            assert!(
                why.starts_with("Edit 4") && why.contains(says) && why.ends_with("Nothing was changed."),
                "{wrong} said: {why}"
            );
            assert_eq!(cards_of(&s), before);
        }
        assert_eq!(s.boards[&Some(1)].history.steps().count(), 3, "only what the person did");
        assert!(asked(&s).is_none());
        for args in
            [json!({}), json!({ "edits": [] }), json!({ "edits": "none" }), json!({ "edits": { "do": "note" } })]
        {
            assert!(text(call(&mut s, "board_edit", args)).unwrap_err().starts_with("Give edits"));
        }
        let many: Vec<Value> = (0..=MAX_EDITS).map(|_| json!({ "do": "note", "text": "a" })).collect();
        assert!(edit(&mut s, json!(many)).unwrap_err().contains("this has 101"));
        edit(&mut s, json!(many[1..])).unwrap();
        // As text, with the fields a strict client fills in, and ids however they come.
        let said = text(call(
            &mut s,
            "board_edit",
            json!({ "edits": format!(r##"[{{"do":"front","id":"#{note}","ids":[{note}],"x":null,"text":null}}]"##) }),
        ))
        .unwrap();
        assert!(said.starts_with("Done") || said.starts_with("Nothing changed"), "{said}");
    }

    #[test]
    fn a_full_board_takes_no_more_until_something_goes() {
        let mut s = chats();
        s.edit_board(Some(1), Author::Agent, "Fill", |b| {
            for n in 0..MAX_CARDS {
                b.add(Kind::note("n"), [n as f32 * 260.0 - 40_000.0, 4_000.0, 240.0, 40.0], Author::Agent);
            }
        });
        let why = edit(&mut s, json!([{ "do": "note", "text": "one more" }])).unwrap_err();
        assert!(why.contains(&format!("the board is full ({MAX_CARDS} things). Remove something first.")), "{why}");
        assert!(edit(&mut s, json!([{ "do": "group", "ids": [1, 2] }])).unwrap_err().contains("full"));
        edit(&mut s, json!([{ "do": "remove", "ids": [1] }, { "do": "note", "text": "one more" }])).unwrap();
        assert_eq!(cards_of(&s).len(), MAX_CARDS);
    }

    #[test]
    fn files_come_from_the_chats_folder_or_the_chat_itself() {
        let root = scratch("files");
        let (work, other) = (root.join("work"), root.join("work-other"));
        for dir in [&work.join("src"), &other] {
            std::fs::create_dir_all(dir).unwrap();
        }
        for file in [work.join("src/a.txt"), work.join("b.txt"), other.join("secret.txt"), other.join("sent.txt")] {
            std::fs::write(file, "x").unwrap();
        }
        let mut s = chats();
        s.threads[0].cwd = Some(work.to_string_lossy().into_owned());
        let at = |p: &Path| p.to_string_lossy().into_owned();
        edit(&mut s, json!([{ "do": "file", "path": "src/a.txt" }, { "do": "file", "path": at(&work.join("b.txt")) }, { "do": "file", "path": "src/../b.txt" }])).unwrap();
        assert_eq!(cards_of(&s).len(), 3);
        for path in
            [at(&other.join("secret.txt")), "../work-other/secret.txt".into(), "src/../../work-other/secret.txt".into()]
        {
            let why = edit(&mut s, json!([{ "do": "file", "path": path }])).unwrap_err();
            assert!(why.contains("outside this chat's folder. show it"), "{why}");
        }
        for path in ["src", "", "missing.txt"] {
            assert!(
                edit(&mut s, json!([{ "do": "file", "path": path }])).unwrap_err().contains("isn't a file"),
                "{path}"
            );
        }
        #[cfg(unix)]
        {
            std::os::unix::fs::symlink(other.join("secret.txt"), work.join("link.txt")).unwrap();
            assert!(
                edit(&mut s, json!([{ "do": "file", "path": "link.txt" }])).unwrap_err().contains("outside"),
                "a link out of the folder is outside it"
            );
        }
        // The person sent this one, and the agent showed that one.
        let sent = other.join("sent.txt");
        s.threads[0].push(Item::User {
            text: "Look".into(),
            attachments: vec![Attachment::from_path(&sent).unwrap()],
            context: Vec::new(),
            checkpoint: None,
        });
        edit(&mut s, json!([{ "do": "file", "path": at(&sent) }])).unwrap();
        s.threads[0].push(Item::Shown {
            what: ShownKind::File,
            target: at(&other.join("secret.txt")),
            name: "secret.txt".into(),
            caption: String::new(),
            detail: String::new(),
            size: None,
        });
        edit(&mut s, json!([{ "do": "file", "path": at(&other.join("secret.txt")) }])).unwrap();
        // Another chat's folder is no help, and neither is no folder.
        s.threads[0].cwd = None;
        assert!(edit(&mut s, json!([{ "do": "file", "path": "b.txt" }])).is_err());
        assert!(read(&mut s, json!({})).contains(&at(&sent)));
        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn deleting_or_rewriting_what_the_person_made_waits_for_them() {
        let mut s = chats();
        let a = mine(&mut s, Kind::note("Call Sam"), [0.0, 0.0, 240.0, 40.0]);
        let b = mine(&mut s, Kind::note("Ship\nthe beta"), [0.0, 300.0, 240.0, 40.0]);
        let before = cards_of(&s).to_vec();
        let edits =
            json!({ "edits": [{ "do": "note", "text": "Sum", "as": "sum" }, { "do": "remove", "ids": [a, b] }] });
        let answer = call(&mut s, "board_edit", edits.clone());
        assert!(answer.try_recv().is_err(), "the whole call waits");
        assert_eq!(cards_of(&s), before);
        let (request, title, detail, options) = asked(&s).unwrap();
        assert_eq!((title.as_str(), detail.as_str()), ("Delete 2 of your notes", "“Call Sam”\n“Ship · the beta”"));
        assert_eq!(options, ["Delete them", "Keep them"]);
        s.answer_approval(1, &request, "deny");
        assert!(text(answer).unwrap_err().contains("keeping what they made"));
        assert_eq!(cards_of(&s), before);
        let answer = call(&mut s, "board_edit", edits);
        let request = asked(&s).unwrap().0;
        s.answer_approval(1, &request, "allow");
        let said = text(answer).unwrap();
        assert!(said.contains("sum = note 3"), "{said}");
        assert_eq!(cards_of(&s).iter().map(|c| c.id).collect::<Vec<_>>(), [3]);
        s.step_board(Some(1), false);
        assert_eq!(cards_of(&s), before, "one Undo brings them back");
        assert!(asked(&s).is_none() && s.browser_agent.sends.is_empty());
        // Pressed twice before the next frame, it answers once.
        s.answer_approval(1, &request, "allow");
        assert_eq!(cards_of(&s), before);
    }

    #[test]
    fn the_question_says_exactly_what_goes() {
        let mut s = chats();
        let note = mine(
            &mut s,
            Kind::Note {
                text: "Call Sam".into(),
                files: vec![Attachment { path: "/x/bill.pdf".into(), name: "bill.pdf".into(), image: None }],
                context: Vec::new(),
            },
            [0.0, 0.0, 240.0, 40.0],
        );
        let long = mine(&mut s, Kind::note(format!("{}\u{202e}", "é".repeat(900))), [0.0, 200.0, 240.0, 40.0]);
        let file = mine(&mut s, Kind::File { path: "/x/plan.md".into() }, [0.0, 4_800.0, 240.0, 40.0]);
        let chat = mine(&mut s, Kind::Chat { chat: 2 }, [600.0, 4_800.0, 240.0, 40.0]);
        let group = mine(&mut s, Kind::Group { title: "Launch".into() }, [0.0, 5_000.0, 400.0, 400.0]);
        let mut ask = |edits: Value| {
            let answer = call(&mut s, "board_edit", json!({ "edits": edits }));
            assert!(answer.try_recv().is_err());
            let (request, title, detail, options) = asked(&s).unwrap();
            s.answer_approval(1, &request, "deny");
            (title, detail, options.join(" / "))
        };
        assert_eq!(
            ask(json!([{ "do": "remove", "id": note }])),
            ("Delete your note".into(), "“Call Sam” with bill.pdf".into(), "Delete it / Keep it".into())
        );
        assert_eq!(
            ask(json!([{ "do": "remove", "id": group }])),
            ("Delete your group".into(), "“Launch” (what's in it stays)".into(), "Delete it / Keep it".into())
        );
        assert_eq!(
            ask(json!([{ "do": "remove", "id": file }])),
            ("Take your file off the board".into(), "plan.md".into(), "Take it off / Keep it".into())
        );
        assert_eq!(ask(json!([{ "do": "remove", "ids": [file, chat] }])).0, "Take 2 of your things off the board");
        assert_eq!(ask(json!([{ "do": "remove", "id": chat }])).1, "“Fix the cart”");
        assert_eq!(
            ask(json!([{ "do": "set", "id": group, "title": "Release" }])),
            ("Rename your group".into(), "Rename “Launch”\nto “Release”".into(), "Rename it / Keep it".into())
        );
        let (title, detail, answers) =
            ask(json!([{ "do": "set", "id": note, "text": "Call Ana" }, { "do": "remove", "ids": [long] }]));
        assert_eq!(
            (title.as_str(), answers.as_str()),
            ("Delete your note and rewrite another", "Change them / Keep them")
        );
        assert!(
            detail.starts_with("Delete “ééé")
                && detail.ends_with("é” and more\n\nRewrite “Call Sam” with bill.pdf\nas “Call Ana” with bill.pdf"),
            "{detail}"
        );
        assert!(detail.chars().count() < ASKED_WORDS + 100);
        let (_, detail, _) = ask(json!([{ "do": "set", "id": long, "text": format!("{} and more", "é".repeat(900)) }]));
        assert!(detail.ends_with("é” and more is rewritten"), "a change past what's shown still says so: {detail}");
        let (title, detail, _) =
            ask(json!([{ "do": "set", "id": group, "title": "Release" }, { "do": "remove", "ids": [file, chat] }]));
        assert_eq!(title, "Take 2 of your things off the board and rename your group");
        assert!(detail.contains("Take off plan.md\n\nTake off “Fix the cart”"), "{detail}");
        assert_eq!(cards_of(&s).len(), 5);
    }

    #[test]
    fn moving_sizing_and_grouping_the_persons_things_and_changing_its_own_needs_no_asking() {
        let mut s = chats();
        let a = mine(&mut s, Kind::note("a"), [0.0, 0.0, 240.0, 40.0]);
        let b = mine(&mut s, Kind::note("b"), [0.0, 300.0, 240.0, 40.0]);
        let said = edit(&mut s, json!([
            { "do": "move", "id": a, "x": 101, "y": -50 }, { "do": "set", "id": b, "w": 320 }, { "do": "arrange", "ids": [a, b], "how": "row" },
            { "do": "group", "title": "Both", "ids": [a, b], "as": "g" }, { "do": "front", "ids": [a] }, { "do": "note", "text": "Own" , "as": "own"},
        ])).unwrap();
        assert!(said.contains(&format!("holds {b} {a}")), "{said}");
        assert_eq!(
            (card(&s, a).x, card(&s, a).y, card(&s, b).w),
            (0.0, -48.0, 320.0),
            "a row from their own top-left corner"
        );
        assert_eq!((card(&s, b).x, card(&s, b).y), (240.0 + GAP, -48.0));
        assert!([a, b].iter().all(|&id| card(&s, id).by == Author::You), "still the person's");
        edit(
            &mut s,
            json!([{ "do": "set", "id": 4, "text": "Its own words" }, { "do": "set", "id": 3, "title": "Pair" }]),
        )
        .unwrap();
        let said = edit(&mut s, json!([{ "do": "remove", "ids": [3, 4] }])).unwrap();
        assert!(said.contains("Group 3 is gone; what it held stays"), "{said}");
        assert_eq!(cards_of(&s).len(), 2);
        assert!(
            edit(&mut s, json!([{ "do": "set", "id": a, "text": "a" }])).unwrap().starts_with("Nothing changed"),
            "the same words are no rewrite"
        );
        assert!(asked(&s).is_none());
    }

    #[test]
    fn full_access_runs_it_without_asking_and_planning_still_asks() {
        let mut s = chats();
        s.permission = crate::state::Permission::FullAccess;
        let a = mine(&mut s, Kind::note("a"), [0.0, 0.0, 240.0, 40.0]);
        edit(&mut s, json!([{ "do": "remove", "id": a }])).unwrap();
        assert!(cards_of(&s).is_empty());
        s.step_board(Some(1), false);
        s.mode = crate::state::InteractionMode::Plan;
        assert!(call(&mut s, "board_edit", json!({ "edits": [{ "do": "remove", "id": a }] })).try_recv().is_err());
        assert!(asked(&s).is_some());
    }

    #[test]
    fn an_answer_only_covers_what_the_person_was_shown() {
        let mut s = chats();
        let a = mine(&mut s, Kind::note("a"), [0.0, 0.0, 240.0, 40.0]);
        let b = mine(&mut s, Kind::note("b"), [0.0, 300.0, 240.0, 40.0]);
        let wait = |s: &mut Molly| {
            let answer = call(
                s,
                "board_edit",
                json!({ "edits": [{ "do": "remove", "ids": [a, b] }, { "do": "note", "text": "New" }] }),
            );
            (answer, asked(s).unwrap().0)
        };
        // Its words changed: what the card showed isn't what would go.
        let (answer, request) = wait(&mut s);
        s.edit_board(Some(1), Author::You, "Edit note", |board| {
            board.get_mut(a).unwrap().kind = Kind::note("a, and more")
        });
        s.answer_approval(1, &request, "allow");
        assert!(text(answer).unwrap_err().contains("changed while the user was deciding"));
        assert_eq!(cards_of(&s).len(), 2);
        // It only moved, and something else came: still the same question.
        let (answer, request) = wait(&mut s);
        s.edit_board(Some(1), Author::You, "Move", |board| {
            board.shift(&BTreeSet::from([a]), 80.0, 0.0);
            board.add(Kind::note("c"), [900.0, 0.0, 240.0, 40.0], Author::You);
        });
        s.answer_approval(1, &request, "allow");
        text(answer).unwrap();
        assert_eq!(cards_of(&s).len(), 2);
        s.step_board(Some(1), false);
        // The person took one away themselves.
        let (answer, request) = wait(&mut s);
        s.edit_board(Some(1), Author::You, "Delete", |board| board.remove(&BTreeSet::from([a])));
        s.answer_approval(1, &request, "allow");
        assert!(text(answer).unwrap_err().contains("isn't on the board"));
        assert!(s.board(Some(1)).unwrap().get(b).is_some());
        // They went back to writing in it.
        let (answer, request) = wait2(&mut s, b);
        s.boards.entry(Some(1)).or_default().editing = Some((b, rune::TextEdit::new("b now")));
        s.answer_approval(1, &request, "allow");
        assert!(text(answer).unwrap_err().contains("is writing in"));
    }

    fn wait2(s: &mut Molly, id: CardId) -> (Answer, String) {
        let answer = call(s, "board_edit", json!({ "edits": [{ "do": "remove", "id": id }] }));
        (answer, asked(s).unwrap().0)
    }

    #[test]
    fn a_chat_that_goes_while_its_call_waits_answers_it() {
        for end in ["deleted", "archived", "stopped"] {
            let mut s = chats();
            let a = mine(&mut s, Kind::note("a"), [0.0, 0.0, 240.0, 40.0]);
            let (answer, request) = wait2(&mut s, a);
            s.poll_browser_agent();
            assert!(answer.try_recv().is_err(), "still waiting");
            match end {
                "deleted" => s.delete_thread(1),
                "archived" => s.archive_chats(&[1]),
                _ => s.threads[0].settle_turn(),
            }
            s.poll_browser_agent();
            let why = answer.try_recv().expect("answered").unwrap_err();
            assert!(
                why.contains(if end == "deleted" { "gone" } else { "stopped before the user answered" }),
                "{end}: {why}"
            );
            assert!(s.browser_agent.sends.is_empty());
            s.answer_approval(1, &request, "allow");
            assert_eq!(
                s.board(Some(1)).map(|b| b.cards.len()),
                (end != "deleted").then_some(1),
                "{end}: too late to change it"
            );
        }
    }

    #[test]
    fn the_note_being_written_stays_put_while_the_rest_changes() {
        let mut s = chats();
        let group = mine(&mut s, Kind::Group { title: "G".into() }, [0.0, 0.0, 400.0, 400.0]);
        let note = mine(&mut s, Kind::note("Half a th"), [16.0, 40.0, 240.0, 40.0]);
        s.boards.entry(Some(1)).or_default().editing = Some((note, rune::TextEdit::new("Half a thought")));
        let before = card(&s, note).clone();
        for wrong in [
            json!({ "do": "set", "id": note, "text": "Mine now" }),
            json!({ "do": "set", "id": note, "w": 400 }),
            json!({ "do": "remove", "ids": [note] }),
            json!({ "do": "move", "id": note, "x": 800, "y": 0 }),
            json!({ "do": "move", "id": group, "x": 800, "y": 0 }),
            json!({ "do": "arrange", "ids": [note], "x": 800, "y": 0 }),
        ] {
            let why = edit(&mut s, json!([wrong])).unwrap_err();
            assert!(
                why.starts_with("Edit 1 (") && why.contains(&format!("the user is writing in {note} right now")),
                "{why}"
            );
        }
        edit(&mut s, json!([{ "do": "note", "text": "Beside", "into": group }, { "do": "note", "text": "Out" }, { "do": "front", "id": note }])).unwrap();
        assert_eq!(card(&s, note), &before);
        let (id, words) = s.boards[&Some(1)].editing.as_ref().expect("still writing");
        assert_eq!((*id, words.text.as_str()), (note, "Half a thought"));
        assert!(
            read(&mut s, json!({})).contains(&format!("note {note} · 16,40 240×"))
                && read(&mut s, json!({})).contains("being written: Half a th")
        );
    }

    #[test]
    fn what_the_person_has_in_hand_is_not_taken_from_them() {
        use crate::board::input::Gesture;
        let mut s = chats();
        edit(&mut s, json!([{ "do": "group", "title": "G", "as": "g" }, { "do": "note", "text": "a", "into": "g" }, { "do": "note", "text": "b" }])).unwrap();
        s.boards.entry(Some(1)).or_default().gesture = Gesture::Move {
            ids: BTreeSet::from([1]),
            lead: 1,
            at: [0.0; 2],
            to: [0.0; 2],
            since: None,
            tied: false,
            copy: false,
        };
        for id in [1, 2] {
            let why = edit(&mut s, json!([{ "do": "remove", "ids": [id] }])).unwrap_err();
            assert!(why.contains("the user is moving"), "{why}");
        }
        assert!(edit(&mut s, json!([{ "do": "undo" }])).unwrap_err().contains("moving something"));
        edit(&mut s, json!([{ "do": "remove", "ids": [3] }, { "do": "note", "text": "c" }])).unwrap();
        s.boards.get_mut(&Some(1)).unwrap().gesture = Gesture::Idle;
        edit(&mut s, json!([{ "do": "remove", "ids": [2] }])).unwrap();
    }

    #[test]
    fn a_longer_note_says_what_it_now_covers_and_its_group_grows() {
        let mut s = chats();
        edit(&mut s, json!([{ "do": "group", "title": "G", "as": "g" }, { "do": "note", "text": "a", "into": "g" }, { "do": "note", "text": "b", "into": "g" }])).unwrap();
        let [x, y] = [card(&s, 2).x, card(&s, 2).y];
        let said = edit(&mut s, json!([{ "do": "note", "text": "Over", "x": x, "y": y }])).unwrap();
        assert!(said.contains("Lying over each other: 2 and 4."), "{said}");
        edit(&mut s, json!([{ "do": "remove", "id": 4 }, { "do": "set", "id": 3, "w": 480 }])).unwrap();
        let (group, wide) = (card(&s, 1).rect(), card(&s, 3).rect());
        assert!(wide[2] == 480.0 && group[0] + group[2] == wide[0] + wide[2] + GAP, "{group:?} {wide:?}");
        assert_eq!(s.board(Some(1)).unwrap().held_by(1), [2, 3]);
        // A place given to something in a new group is where it goes, and the group is around it.
        let said = edit(&mut s, json!([{ "do": "group", "as": "new" }, { "do": "note", "text": "There", "x": 2000, "y": 2000, "into": "new", "as": "n" }])).unwrap();
        assert!(said.contains("n = note 6 2000,2000 ") && said.contains("holds 6"), "{said}");
        assert_eq!(card(&s, 5).rect()[..3], [2000.0 - GAP, 2000.0 - GROUP_HEAD, GROUP[0]]);
        let said = edit(&mut s, json!([{ "do": "arrange", "id": 1, "how": "row", "x": 0, "y": 0 }])).unwrap();
        assert!(said.starts_with("Done") && card(&s, 1).rect()[..2] == [0.0, 0.0] && card(&s, 2).y == card(&s, 3).y);
        assert!(card(&s, 1).w == 240.0 + 480.0 + 3.0 * GAP);
    }

    #[test]
    fn reading_lists_groups_with_what_they_hold_then_the_rest() {
        let mut s = chats();
        assert!(read(&mut s, json!({})).ends_with("The board is empty."));
        let outer = mine(&mut s, Kind::Group { title: "Launch".into() }, [0.0, 0.0, 900.0, 900.0]);
        let inner = mine(&mut s, Kind::Group { title: String::new() }, [16.0, 40.0, 400.0, 400.0]);
        let deep = mine(&mut s, Kind::note(format!("Two\nlines {}", "word ".repeat(100))), [32.0, 80.0, 240.0, 40.0]);
        let chat = mine(&mut s, Kind::Chat { chat: 2 }, [-600.0, 0.0, 240.0, 40.0]);
        let gone = mine(&mut s, Kind::Chat { chat: 77 }, [-600.0, 600.0, 240.0, 40.0]);
        s.edit_board(Some(1), Author::Agent, "Add", |b| {
            b.add(Kind::File { path: "/nowhere/plan.md".into() }, [-900.0, 0.0, 240.0, 40.0], Author::Agent)
        });
        s.threads[1].status = ThreadStatus::Working;
        s.boards.get_mut(&Some(1)).unwrap().selected = BTreeSet::from([chat]);
        let list = read(&mut s, json!({}));
        let lines: Vec<&str> = list.lines().skip(3).collect();
        assert!(
            list.starts_with("Since you last looked: added 1 2 3 4 5 6.\nNot on screen.") && list.contains("6 in all"),
            "{list}"
        );
        assert_eq!(lines[0], format!("group {outer} · 0,0 900×900 · user: Launch"));
        assert_eq!(lines[1], format!("  group {inner} · 16,40 400×400 · user"));
        assert!(
            lines[2].starts_with(&format!("    note {deep} · 32,80 240×"))
                && lines[2].contains(": Two lines word")
                && lines[2].ends_with('…')
                && lines[2].chars().count() < 230,
            "{list}"
        );
        assert!(
            lines[3].starts_with("file 6 · -900,0 240×")
                && lines[3].ends_with("· you: /nowhere/plan.md (isn't there any more)"),
            "{list}"
        );
        assert!(
            lines[4].starts_with(&format!("chat {chat} · -600,0 "))
                && lines[4].ends_with("· user · selected: “Fix the cart” (chat 2, running)"),
            "{list}"
        );
        assert!(lines[5].starts_with(&format!("chat {gone} ")) && lines[5].ends_with("chat 77, which was deleted"));
        // Everything on one, however the id comes, and one that isn't there.
        let whole = read(&mut s, json!({ "ids": [deep, "99", inner.to_string()] }));
        assert!(
            whole.contains("Two\nlines word")
                && whole.contains(&"word ".repeat(90))
                && whole.contains("\"99\" isn't on the board")
                && whole.contains(&format!("holds {deep}")),
            "{whole}"
        );
        assert!(text(call(&mut s, "board_read", json!({ "ids": [] }))).unwrap_err().contains("Give the ids"));
        assert!(!list.contains("slider") && read(&mut s, json!({ "guide": "widget" })).ends_with(Widget::GUIDE));
        assert!(
            text(call(&mut s, "molly_context", json!({})))
                .unwrap()
                .contains(&format!("board: 6 cards, the user has selected {chat}"))
        );
    }

    #[test]
    fn an_edit_says_what_else_moved_or_changed_group_and_which_arrows_went() {
        let mut s = chats();
        let group = mine(&mut s, Kind::Group { title: "G".into() }, [0.0, 0.0, 400.0, 400.0]);
        let inside = mine(&mut s, Kind::note("in"), [16.0, 40.0, 240.0, 40.0]);
        let beside = mine(&mut s, Kind::note("out"), [600.0, 40.0, 240.0, 40.0]);
        let arrow = mine(
            &mut s,
            Kind::Arrow {
                from: End::Card(inside),
                to: End::Card(beside),
                text: String::new(),
                heads: Default::default(),
            },
            [0.0; 4],
        );
        let said = edit(&mut s, json!([{ "do": "move", "id": group, "x": 0, "y": 800 }])).unwrap();
        assert!(
            said.contains(&format!("Now at: group {group} 0,800 400×400."))
                && !said.contains(&format!("note {inside}"))
                && !said.contains("arrow"),
            "what it took along goes without saying: {said}"
        );
        let said = edit(&mut s, json!([{ "do": "set", "id": group, "w": 1000, "h": 1000 }, { "do": "move", "id": beside, "x": 600, "y": 1000 }])).unwrap();
        assert!(said.contains(&format!("{beside} is now in {group}.")), "{said}");
        let said = edit(&mut s, json!([{ "do": "set", "id": group, "w": 400, "h": 400 }])).unwrap();
        assert!(said.contains(&format!("{beside} left {group}.")), "{said}");
        for id in [inside, arrow] {
            s.board_mut(Some(1)).unwrap().get_mut(id).unwrap().by = Author::Agent;
        }
        let said = edit(&mut s, json!([{ "do": "remove", "id": inside }])).unwrap();
        assert!(said.contains(&format!("Gone with what they joined: arrow {arrow}.")), "{said}");
    }

    #[test]
    fn a_group_made_around_things_holds_those_and_nothing_between_them() {
        let mut s = chats();
        let row: Vec<CardId> =
            (0..3).map(|n| mine(&mut s, Kind::note("n"), [n as f32 * 300.0, 0.0, 240.0, 40.0])).collect();
        let said =
            edit(&mut s, json!([{ "do": "group", "title": "Ends", "ids": [row[0], row[2]], "as": "g" }])).unwrap();
        assert!(said.contains(&format!("holds {} {}", row[0], row[2])) && !said.contains("over each other"), "{said}");
        assert_eq!((s.board(Some(1)).unwrap().held_by(4), card(&s, row[1]).x), (vec![row[0], row[2]], 300.0));
    }

    #[test]
    fn a_thing_goes_out_of_its_group_to_the_page_or_the_group_around_it() {
        let mut s = chats();
        let outer = mine(&mut s, Kind::Group { title: "Outer".into() }, [0.0, 0.0, 1_000.0, 1_000.0]);
        let inner = mine(&mut s, Kind::Group { title: "Inner".into() }, [16.0, 40.0, 400.0, 400.0]);
        let note = mine(&mut s, Kind::note("n"), [32.0, 80.0, 240.0, 40.0]);
        let group_of = |s: &Molly| s.board(Some(1)).unwrap().group_of(note);
        edit(&mut s, json!([{ "do": "move", "id": note, "into": "out" }])).unwrap();
        assert_eq!(group_of(&s), Some(outer));
        let said = edit(&mut s, json!([{ "do": "move", "id": note, "into": "out" }])).unwrap();
        assert!(group_of(&s).is_none() && said.contains(&format!("{note} left {outer}.")), "{said}");
        assert!(
            edit(&mut s, json!([{ "do": "move", "id": note, "into": "out" }]))
                .unwrap_err()
                .contains("isn't in a group")
        );
        assert!(
            edit(&mut s, json!([{ "do": "move", "id": inner, "into": "out", "x": 500, "y": 500 }]))
                .unwrap_err()
                .contains(&format!("is still in {outer} there"))
        );
        edit(&mut s, json!([{ "do": "move", "id": inner, "into": "out", "x": 3000, "y": 0 }])).unwrap();
        assert_eq!(card(&s, inner).rect()[..2], [3_000.0, 0.0]);
        assert!(
            edit(&mut s, json!([{ "do": "note", "text": "a", "as": "out" }])).unwrap_err().contains("another word")
        );
    }

    #[test]
    fn the_agent_hears_what_the_person_did_since_it_last_looked() {
        let mut s = chats();
        edit(
            &mut s,
            json!([{ "do": "note", "text": "a" }, { "do": "note", "text": "b" }, { "do": "note", "text": "c" }]),
        )
        .unwrap();
        assert!(!read(&mut s, json!({})).contains("Since you last looked"), "it knows what it did itself");
        s.edit_board(Some(1), Author::You, "Change", |b| {
            b.shift(&BTreeSet::from([1]), 800.0, 0.0);
            b.get_mut(2).unwrap().kind = Kind::note("b, and more");
            b.remove(&BTreeSet::from([3]));
            b.add(Kind::note("Mine"), [0.0, 900.0, 240.0, 40.0], Author::You);
        });
        let line = "Since you last looked: added 4; changed 2; moved or sized 1; removed note 3.";
        assert!(edit(&mut s, json!([{ "do": "fly" }])).is_err());
        let said = edit(&mut s, json!([{ "do": "note", "text": "d" }])).unwrap();
        assert!(said.starts_with(line), "a call that changed nothing told it nothing: {said}");
        assert!(!read(&mut s, json!({})).contains("Since you last looked"));
        assert!(read(&mut s, json!({ "ids": 1 })).contains("note 1"));
    }

    #[test]
    fn undo_takes_back_the_agents_last_call_and_never_the_persons() {
        let mut s = chats();
        let undo = json!([{ "do": "undo" }]);
        assert!(edit(&mut s, undo.clone()).unwrap_err().contains("nothing to undo"));
        edit(&mut s, json!([{ "do": "note", "text": "a" }, { "do": "note", "text": "b" }])).unwrap();
        edit(&mut s, json!([{ "do": "move", "id": 1, "x": 900, "y": 900 }])).unwrap();
        let said = edit(&mut s, undo.clone()).unwrap();
        assert_eq!(said, "Your last call is taken back: moved or sized 1.");
        edit(&mut s, json!([{ "do": "front", "id": 1 }, { "do": "undo" }])).unwrap_err();
        mine(&mut s, Kind::note("Mine"), [0.0, 900.0, 240.0, 40.0]);
        assert!(edit(&mut s, undo.clone()).unwrap_err().contains("The user has changed the board"));
        s.step_board(Some(1), false);
        edit(&mut s, undo.clone()).unwrap();
        assert!(cards_of(&s).is_empty());
        edit(&mut s, undo).unwrap_err();
    }

    #[test]
    fn what_cant_be_set_says_why() {
        let mut s = chats();
        let note = mine(&mut s, Kind::note("n"), [0.0, 0.0, 240.0, 40.0]);
        let ink = mine(&mut s, Kind::Ink { path: "M0 0L40 40".into() }, [0.0, 200.0, 40.0, 40.0]);
        let arrow = mine(
            &mut s,
            Kind::Arrow {
                from: End::Card(note),
                to: End::At([600.0, 0.0]),
                text: String::new(),
                heads: Default::default(),
            },
            [0.0; 4],
        );
        let page = s.designs.store.keep("<!doctype html><title>T</title><p>Nine</p>").unwrap();
        let design = mine(
            &mut s,
            Kind::Design { page: Some(page), title: "T".into(), was: Vec::new() },
            [0.0, 600.0, 400.0, 300.0],
        );
        let group = mine(&mut s, Kind::Group { title: "G".into() }, [900.0, 0.0, 400.0, 400.0]);
        s.settings.design = true;
        for (set, says) in [
            (json!({ "id": note, "h": 90 }), "as tall as what's on it"),
            (json!({ "id": ink, "w": 90 }), "stays the size it was drawn"),
            (json!({ "id": arrow, "h": 90 }), "from one end to the other"),
            (json!({ "id": design, "text": "Ten" }), "find and replace"),
            (json!({ "id": group, "text": "a" }), "its title"),
            (json!({ "id": design, "find": "Nine" }), "give replace too"),
        ] {
            let mut one = set.clone();
            one["do"] = json!("set");
            let why = edit(&mut s, json!([one])).unwrap_err();
            assert!(why.contains(says), "{set} said: {why}");
        }
        assert!(read(&mut s, json!({})).contains("a pen line; board_look shows it"));
        let said = edit(&mut s, json!([{ "do": "arrange", "ids": [note, ink, group], "how": "column" }])).unwrap();
        assert!(said.contains(&format!("Pen lines aren't arranged and stay where they are: {ink}.")), "{said}");
        // Its page hasn't run in a test, and that's said rather than nothing.
        assert!(read(&mut s, json!({ "ids": design })).contains("It hasn't run since Molly started"));
    }

    #[test]
    fn a_new_size_of_words_keeps_the_width_someone_gave_them() {
        let mut s = chats();
        let words = "Some words that go on for a while";
        edit(&mut s, json!([{ "do": "text", "text": words }, { "do": "text", "text": words, "w": 120 }])).unwrap();
        let free = card(&s, 1).w;
        edit(
            &mut s,
            json!([{ "do": "set", "ids": [1], "id": 1, "size": "huge" }, { "do": "set", "id": 2, "size": "huge" }]),
        )
        .unwrap();
        assert!(card(&s, 1).w > free && card(&s, 2).w == 120.0, "{} {}", card(&s, 1).w, card(&s, 2).w);
    }

    #[test]
    fn a_group_comes_to_the_front_with_what_it_holds() {
        let mut s = chats();
        let group = mine(&mut s, Kind::Group { title: "G".into() }, [0.0, 0.0, 400.0, 400.0]);
        let inside = mine(&mut s, Kind::note("in"), [16.0, 40.0, 240.0, 40.0]);
        mine(&mut s, Kind::note("over"), [300.0, 40.0, 240.0, 40.0]);
        edit(&mut s, json!([{ "do": "front", "id": group }])).unwrap();
        assert_eq!(cards_of(&s).last().unwrap().id, inside);
    }

    #[test]
    fn a_thing_named_by_its_id_is_known_by_that_name() {
        let mut s = chats();
        edit(
            &mut s,
            json!([
                { "do": "shape", "id": "start", "label": "Order", "color": "green", "width": 200 },
                { "do": "shape", "id": "end", "title": "Pick up", "shape": "oval" },
                { "do": "arrow", "id": "way", "from": "start", "to": "end", "label": "then" },
                { "do": "group", "id": "flow", "name": "How it goes", "ids": ["start", "end"] },
                { "do": "note", "id": "why", "content": "It sells out by 9", "group": "flow" },
                { "do": "set", "id": "why", "colour": "pink" },
            ]),
        )
        .unwrap();
        let all = cards_of(&s);
        let of = |id: CardId| all.iter().find(|c| c.id == id).unwrap();
        assert!(
            matches!(&of(1).kind, Kind::Shape { text, .. } if text == "Order")
                && of(1).tone == Tone::Green
                && of(1).w == 200.0
        );
        assert!(matches!(&of(2).kind, Kind::Shape { form: Form::Oval, text } if text == "Pick up"));
        assert!(
            matches!(&of(3).kind, Kind::Arrow { from: End::Card(1), to: End::Card(2), text, .. } if text == "then")
        );
        let group = all.iter().find(|c| c.kind.is_group()).unwrap().id;
        assert!(matches!(&of(group).kind, Kind::Group { title } if title == "How it goes"));
        let note =
            all.iter().find(|c| matches!(&c.kind, Kind::Note { text, .. } if text == "It sells out by 9")).unwrap();
        assert_eq!((note.tone, s.board(Some(1)).unwrap().group_of(note.id)), (Tone::Pink, Some(group)));
        assert_eq!(s.board(Some(1)).unwrap().held_by(group).len(), 4, "with the arrow between them");

        // A group's id is still something to hold when there is such a thing.
        edit(
            &mut s,
            json!([{ "do": "note", "text": "Loose", "as": "loose" }, { "do": "group", "id": "loose", "title": "One" }]),
        )
        .unwrap();
        let one = cards_of(&s).iter().find(|c| matches!(&c.kind, Kind::Group { title } if title == "One")).unwrap().id;
        assert_eq!(s.board(Some(1)).unwrap().held_by(one).len(), 1);

        // Nothing given twice over is left out without a word.
        for (wrong, why) in [
            (json!({ "do": "note", "text": "a", "content": "b" }), "doesn't take “content”"),
            (json!({ "do": "note", "text": "a", "as": "x", "id": "y" }), "doesn't take “id”"),
            (json!({ "do": "note", "text": "a", "id": 1 }), "or change what's there with set"),
            (json!({ "do": "move", "id": 1, "x": 0, "y": 0, "width": 9 }), "doesn't take “width”"),
        ] {
            let said = edit(&mut s, json!([wrong])).unwrap_err();
            assert!(said.contains(why), "{said}");
        }
    }

    #[test]
    fn a_new_design_goes_in_the_empty_one_it_was_asked_for_in() {
        let mut s = chats();
        s.settings.design = true;
        let none = || Kind::Design { page: None, title: String::new(), was: Vec::new() };
        let (other, frame) =
            (mine(&mut s, none(), [0.0, 0.0, 390.0, 844.0]), mine(&mut s, none(), [480.0, 0.0, 820.0, 640.0]));
        s.boards.entry(Some(1)).or_default().asked.insert(frame);
        let said = edit(
            &mut s,
            json!([
                { "do": "design", "html": "<title>One</title><p>1", "w": 1280, "h": 800, "as": "one" },
                { "do": "design", "html": "<title>Two</title><p>2", "w": 390, "h": 844 },
            ]),
        )
        .unwrap();
        assert!(
            said.contains(&format!("one = design {frame} ")) && said.contains("the empty one the user asked for it in"),
            "{said}"
        );
        let title = |s: &Molly, id| match &card(s, id).kind {
            Kind::Design { page: Some(_), title, .. } => Some(title.clone()),
            _ => None,
        };
        assert_eq!((title(&s, frame).as_deref(), card(&s, frame).rect()), (Some("One"), [480.0, 0.0, 820.0, 640.0]));
        assert_eq!(title(&s, other), None, "nobody asked for one there");
        assert_eq!(
            cards_of(&s).iter().filter(|c| title(&s, c.id).as_deref() == Some("Two")).count(),
            1,
            "a second idea is a second design"
        );
        assert_eq!(cards_of(&s).len(), 3);
    }

    #[test]
    fn words_written_for_html_read_as_words() {
        let mut s = chats();
        edit(
            &mut s,
            json!([
                { "do": "group", "title": "Bread &amp; cakes" }, { "do": "note", "text": "Salt &amp; butter" },
                { "do": "shape", "text": "Q&amp;A" }, { "do": "note", "text": "Write `&amp;` for &" },
            ]),
        )
        .unwrap();
        let words: Vec<String> = cards_of(&s)
            .iter()
            .map(|c| match &c.kind {
                Kind::Group { title: words } | Kind::Note { text: words, .. } | Kind::Shape { text: words, .. } => {
                    words.clone()
                }
                _ => String::new(),
            })
            .collect();
        for said in ["Bread & cakes", "Salt & butter", "Q&A", "Write `&amp;` for &"] {
            assert!(words.iter().any(|w| w == said), "{said}: {words:?}");
        }
    }

    #[test]
    fn a_page_from_a_file_brings_its_own_files_from_the_chats_folder_only() {
        let root = scratch("page");
        let work = root.join("work");
        std::fs::create_dir_all(&work).unwrap();
        std::fs::write(work.join("own.css"), "h1{color:teal}").unwrap();
        std::fs::write(
            work.join("page.html"),
            "<!doctype html><title>P</title><link rel=\"stylesheet\" href=\"own.css\"><h1>Hi</h1>",
        )
        .unwrap();
        let mut s = chats();
        s.settings.design = true;
        s.threads[0].cwd = Some(work.to_string_lossy().into_owned());
        let said = edit(&mut s, json!([{ "do": "design", "path": "page.html" }])).unwrap();
        assert!(said.contains("Design 1 is a copy of page.html"), "{said}");
        let html = |s: &Molly, id| {
            let Kind::Design { page: Some(page), .. } = &card(s, id).kind else { panic!("a page") };
            s.designs.store.html(page).unwrap()
        };
        assert!(html(&s, 1).contains("h1{color:teal}"));
        // A page sent from another folder comes without what lies beside it there.
        let away = root.join("away");
        std::fs::create_dir_all(&away).unwrap();
        for file in ["own.css", "page.html"] {
            std::fs::copy(work.join(file), away.join(file)).unwrap();
        }
        s.threads[0].push(Item::User {
            text: "Look".into(),
            attachments: vec![Attachment::from_path(&away.join("page.html")).unwrap()],
            context: Vec::new(),
            checkpoint: None,
        });
        edit(&mut s, json!([{ "do": "design", "path": away.join("page.html").to_string_lossy() }])).unwrap();
        assert!(!html(&s, 2).contains("teal"), "{}", html(&s, 2));
        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn a_question_is_marked_as_asked_so_waiting_long_says_what_it_waits_for() {
        let mut s = chats();
        let a = mine(&mut s, Kind::note("a"), [0.0, 0.0, 240.0, 40.0]);
        let (answer, request) = wait2(&mut s, a);
        assert!(s.browser_agent.sends[0].call.is_asked());
        // The agent stopped waiting: a late yes still does it, and it hears of it when it looks.
        read(&mut s, json!({}));
        drop(answer);
        s.answer_approval(1, &request, "allow");
        assert!(cards_of(&s).is_empty());
        assert!(read(&mut s, json!({})).contains("Since you last looked: removed note 1."));
    }

    #[test]
    fn a_crowded_board_still_reads_in_one_answer() {
        let mut s = chats();
        s.edit_board(Some(1), Author::You, "Fill", |b| {
            for n in 0..MAX_CARDS {
                let kind =
                    if n % 4 == 0 { Kind::Group { title: "G".into() } } else { Kind::note("long words ".repeat(700)) };
                b.add(kind, [(n % 20) as f32 * 300.0, (n / 20) as f32 * 300.0, 240.0, 240.0], Author::You);
            }
        });
        let list = read(&mut s, json!({}));
        assert!(list.lines().count() >= MAX_CARDS && list.chars().count() < 50_000, "{}", list.chars().count());
        let ids: Vec<CardId> = cards_of(&s).iter().map(|c| c.id).collect();
        let whole = read(&mut s, json!({ "ids": ids }));
        assert!(whole.chars().count() < WHOLE_WORDS + 200 && whole.contains("Ask for fewer at a time."));
    }

    #[test]
    fn a_widget_reads_back_as_it_was_written_and_keeps_what_the_person_set() {
        let mut s = chats();
        let made = |title: &str, items: [&str; 2]| json!({ "title": title, "parts": [{ "part": "checklist", "id": "done", "items": items }] });
        edit(&mut s, json!([{ "do": "widget", "widget": made("Launch", ["Name", "Site"]).to_string() }])).unwrap();
        if let Some(Kind::Widget(w)) = s.board_mut(Some(1)).and_then(|b| b.get_mut(1)).map(|c| &mut c.kind) {
            w.tick("done", 1, true);
        }
        let whole = read(&mut s, json!({ "ids": 1 }));
        assert!(whole.contains("[x] Site") && whole.contains("As written: {"), "{whole}");
        edit(&mut s, json!([{ "do": "set", "id": 1, "widget": made("", ["Site", "Post"]) }])).unwrap();
        let Kind::Widget(w) = &card(&s, 1).kind else { panic!("still a widget") };
        assert!(w.title == "Launch" && w.ticked("done", 0) && !w.ticked("done", 1), "{w:?}");
    }

    #[test]
    fn the_calls_only_reach_their_own_chat() {
        let mut s = chats();
        s.new_board.add(Kind::note("New chat's"), [0.0, 0.0, 240.0, 40.0], Author::You);
        s.active_thread = Some(2);
        edit(&mut s, json!([{ "do": "note", "text": "Out of sight" }])).unwrap();
        assert!(s.threads[1].board.is_blank() && s.new_board.cards.len() == 1 && cards_of(&s).len() == 1);
        assert!(!s.board(Some(1)).unwrap().open, "it doesn't turn the page");
        let (call, answer) = Call::new(9, "board_read", json!({}));
        s.run_workspace(call);
        assert!(text(answer).unwrap_err().contains("gone"));
    }

    /// Edits as an agent might get them wrong: ids that aren't there, names used twice, numbers
    /// from nowhere.
    fn any_edit() -> impl Strategy<Value = Value> {
        let id = || prop_oneof![4 => (1u32..14).prop_map(|n| json!(n)), 2 => "[abc]".prop_map(|n| json!(n)), 1 => Just(json!(null))];
        let number = || prop_oneof![5 => (-900i32..900).prop_map(|n| json!(n)), 1 => any::<f64>().prop_map(|n| json!(n)), 4 => Just(json!(null))];
        let ids = proptest::collection::vec(id(), 0..5);
        let what = proptest::sample::select(EDITS.map(|(name, _)| name).to_vec());
        let how = proptest::sample::select(vec![json!("row"), json!("column"), json!("grid"), json!(null)]);
        (what, id(), ids, id(), "[abc]", "\\PC{1,40}", (number(), number(), number()), how).prop_map(|(what, id, ids, into, name, words, (x, y, w), how)| {
            let all = json!({ "id": id, "ids": ids, "into": into, "as": name, "text": words, "title": words, "chat": 2, "x": x, "y": y, "w": w, "how": how, "widget": { "parts": [{ "part": "text", "text": words }] } });
            let takes = EDITS.iter().find(|(name, _)| *name == what).unwrap().1;
            let mut edit: Map<String, Value> = all.as_object().unwrap().iter().filter(|(key, _)| takes.contains(&key.as_str())).map(|(k, v)| (k.clone(), v.clone())).collect();
            // What can only be given on its own.
            if what == "set" { for key in ["title", "widget"] { edit.remove(key); } }
            if what == "group" && !edit["ids"].as_array().unwrap().is_empty() { for key in ["x", "y", "w"] { edit.remove(key); } }
            edit.insert("do".into(), json!(what));
            Value::Object(edit)
        })
    }

    proptest! {
        #![proptest_config(ProptestConfig::with_cases(96))]

        #[test]
        fn whatever_an_agent_sends_lands_whole_or_not_at_all(calls in proptest::collection::vec(proptest::collection::vec(any_edit(), 1..5), 1..12)) {
            let mut s = chats();
            for n in 0..4 { mine(&mut s, if n == 0 { Kind::Group { title: "G".into() } } else { Kind::note("Mine") }, [n as f32 * 100.0, 0.0, 300.0, 300.0]); }
            for edits in calls {
                let before = s.board(Some(1)).unwrap().clone();
                let steps = s.boards[&Some(1)].history.done();
                let answer = call(&mut s, "board_edit", json!({ "edits": edits.clone() }));
                match answer.try_recv() {
                    // One step less, or a reason of its own.
                    Ok(_) if only_undo(&json!({ "edits": edits })) => {}
                    Ok(Ok(_)) => {
                        let board = s.board(Some(1)).unwrap();
                        let mut tidy = board.clone();
                        tidy.tidy();
                        prop_assert_eq!(&tidy, board);
                        for c in before.cards.iter().filter(|c| c.by == Author::You) {
                            prop_assert_eq!(board.get(c.id).map(|c| &c.kind), Some(&c.kind), "the person's own, unasked");
                        }
                        if board.cards != before.cards {
                            prop_assert_eq!(s.boards[&Some(1)].history.done(), steps + 1);
                            s.step_board(Some(1), false);
                            prop_assert_eq!(&s.board(Some(1)).unwrap().cards, &before.cards);
                            s.step_board(Some(1), true);
                        }
                    }
                    Ok(Err(why)) => { prop_assert!(why.starts_with("Edit "), "{}", why); prop_assert_eq!(s.board(Some(1)).unwrap(), &before); }
                    Err(_) => {
                        prop_assert_eq!(s.board(Some(1)).unwrap(), &before);
                        let request = asked(&s).expect("it waits on a card").0;
                        s.answer_approval(1, &request, "allow");
                        prop_assert!(answer.try_recv().unwrap().is_ok());
                    }
                }
                prop_assert!(s.board(Some(1)).unwrap().cards.iter().all(|c| contains([-REACH, -REACH, 2.0 * REACH, 2.0 * REACH], c.middle())));
            }
            let list = read(&mut s, json!({}));
            for c in cards_of(&s) { prop_assert!(list.contains(&format!("{} {} · ", name(&c.kind), c.id)), "{} isn't listed", c.id); }
        }
    }

    #[test]
    fn neighbours_keep_out_of_each_other_as_groups_fill() {
        let mut s = chats();
        let mut edits: Vec<Value> =
            ["To do", "Doing", "Done"].iter().map(|t| json!({ "do": "group", "title": t, "as": t })).collect();
        for n in 0..12 {
            edits.push(
                json!({ "do": "note", "text": format!("Task {n}"), "into": (["To do", "Doing", "Done"][n % 3]) }),
            );
        }
        let said = edit(&mut s, json!(edits)).unwrap();
        assert!(!said.contains("over each other"), "{said}");
        let groups: Vec<&Card> = cards_of(&s).iter().filter(|c| c.kind.is_group()).collect();
        assert!(groups.windows(2).all(|two| !overlaps(two[0].rect(), two[1].rect())));
        assert!(groups.windows(2).all(|two| two[0].y == two[1].y), "three columns side by side");
        assert!(
            groups.iter().all(|g| g.w == GROUP[0] && s.board(Some(1)).unwrap().held_by(g.id).len() == 4),
            "each one note wide"
        );
        assert_eq!(in_reading_order(groups).iter().map(|c| c.id).collect::<Vec<_>>(), [1, 2, 3]);
    }
}
