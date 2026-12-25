//! A board's cards, where they lie, and how changes to them are remembered. Nothing here draws.
//!
//! Points are the board's own, y down, with no edges but `REACH`. `Board::cards` runs back to
//! front. Every number is finite and in range after `tidy`, and a board reads back from a
//! damaged file with whatever of it still makes sense: it's one part of the workspace, and must
//! never stop the rest from opening.

use std::cmp::Ordering;
use std::collections::{BTreeMap, BTreeSet, HashMap};

use serde::de::DeserializeOwned;
use serde::{Deserialize, Deserializer, Serialize};
use serde_json::{Map, Value};

use super::tidy::{self, Link};
use super::widget::Widget;
use super::wire;
use crate::design::PageId;
use crate::thread::{Attachment, ContextRef};

pub type CardId = u32;

/// Cards land on this grid, in points.
pub const GRID: f32 = 8.0;
/// Between cards that are laid out together, and between a group's edge and what it holds.
pub const GAP: f32 = 16.0;
/// The room between things joined by an arrow, so the arrow can be seen.
pub const ARROW_GAP: f32 = 64.0;
/// How far beside an arriving arrow one that leaves from the same place starts.
const BESIDE: f32 = 10.0;
/// Room over a design for its name, which stays the size it's read at when the page is far off.
const NAME_ROOM: f32 = 48.0;
/// A group's title line, above what it holds.
pub const GROUP_HEAD: f32 = 40.0;
pub const MAX_CARDS: usize = 1_000;
/// Most characters in one note.
pub const MAX_TEXT: usize = 8_000;
/// Most characters in a group's title, a shape or an arrow's words.
pub const MAX_TITLE: usize = 200;
/// Most characters of a drawing's or a pen line's source.
pub const MAX_ART: usize = 60_000;
/// Most earlier pages a design remembers.
pub const MAX_WAS: usize = 50;
/// How far from the middle a card can be.
pub const REACH: f32 = 50_000.0;
pub const MIN_W: f32 = 120.0;
pub const MAX_W: f32 = 1_600.0;
pub const MIN_H: f32 = 40.0;
pub const MAX_H: f32 = 4_000.0;
/// A new note's width.
pub const NOTE_W: f32 = 240.0;
/// How far down a group fills before what comes next goes beside: about a page.
const COLUMN_H: f32 = 720.0;
pub const UNDO_STEPS: usize = 60;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Author {
    #[default]
    You,
    Agent,
}

/// A colour by its name. What it looks like in each theme is `theme::toned`'s to say.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Tone {
    #[default]
    Plain,
    Yellow,
    Green,
    Blue,
    Purple,
    Pink,
}

impl Tone {
    pub const ALL: [Tone; 6] = [Tone::Plain, Tone::Yellow, Tone::Green, Tone::Blue, Tone::Purple, Tone::Pink];

    /// Its name in a file and to an agent; people read it with a capital.
    pub fn name(self) -> &'static str {
        match self {
            Tone::Plain => "plain",
            Tone::Yellow => "yellow",
            Tone::Green => "green",
            Tone::Blue => "blue",
            Tone::Purple => "purple",
            Tone::Pink => "pink",
        }
    }

    fn is_plain(&self) -> bool {
        *self == Tone::Plain
    }
}

/// How large words on the page are.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum TextSize {
    Small,
    #[default]
    Medium,
    Large,
    Huge,
}

impl TextSize {
    pub const ALL: [TextSize; 4] = [TextSize::Small, TextSize::Medium, TextSize::Large, TextSize::Huge];

    pub fn name(self) -> &'static str {
        match self {
            TextSize::Small => "small",
            TextSize::Medium => "medium",
            TextSize::Large => "large",
            TextSize::Huge => "huge",
        }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Form {
    #[default]
    Box,
    Oval,
    Diamond,
}

impl Form {
    pub const ALL: [Form; 3] = [Form::Box, Form::Oval, Form::Diamond];

    pub fn name(self) -> &'static str {
        match self {
            Form::Box => "box",
            Form::Oval => "oval",
            Form::Diamond => "diamond",
        }
    }
}

/// Which ends of an arrow have a head.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Heads {
    None,
    #[default]
    End,
    Both,
}

impl Heads {
    pub const ALL: [Heads; 3] = [Heads::None, Heads::End, Heads::Both];

    /// Whether the line has one where it starts and where it ends.
    pub fn ends(self) -> [bool; 2] {
        [self == Heads::Both, self != Heads::None]
    }

    pub fn name(self) -> &'static str {
        match self {
            Heads::None => "none",
            Heads::End => "end",
            Heads::Both => "both",
        }
    }

    fn is_usual(&self) -> bool {
        *self == Heads::End
    }
}

/// What an arrow's end holds on to: a card, wherever it goes, or a point of the board.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum End {
    Card(CardId),
    At([f32; 2]),
}

impl End {
    pub fn card(self) -> Option<CardId> {
        if let End::Card(id) = self { Some(id) } else { None }
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "lowercase")]
pub enum Kind {
    /// Words, with whatever files and context came with them from the chat box.
    Note {
        #[serde(default)]
        text: String,
        #[serde(default, deserialize_with = "sound_items", skip_serializing_if = "Vec::is_empty")]
        files: Vec<Attachment>,
        #[serde(default, deserialize_with = "sound_items", skip_serializing_if = "Vec::is_empty")]
        context: Vec<ContextRef>,
    },
    /// A file on disk; a picture shows itself.
    File { path: String },
    /// Another chat, live.
    Chat { chat: usize },
    /// A named area. Whatever's middle lies in it moves with it.
    Group {
        #[serde(default)]
        title: String,
    },
    /// Something to use, made of parts (`widget.rs`).
    Widget(Widget),
    /// Words straight on the page.
    Text {
        #[serde(default)]
        text: String,
        #[serde(default, deserialize_with = "or_default")]
        size: TextSize,
    },
    /// A figure with words in its middle.
    Shape {
        #[serde(default, deserialize_with = "or_default")]
        form: Form,
        #[serde(default, skip_serializing_if = "String::is_empty")]
        text: String,
    },
    /// A line from one thing to another. Its place is only what its ends make it.
    Arrow {
        from: End,
        to: End,
        #[serde(default, skip_serializing_if = "String::is_empty")]
        text: String,
        #[serde(default, deserialize_with = "or_default", skip_serializing_if = "Heads::is_usual")]
        heads: Heads,
    },
    /// A line drawn by hand: SVG path data, from the card's own corner.
    Ink { path: String },
    /// A picture made of SVG, which an agent can write.
    Drawing {
        svg: String,
        /// What it shows, for whoever can't see it.
        #[serde(default, skip_serializing_if = "String::is_empty")]
        title: String,
    },
    /// A live page of HTML, CSS and JavaScript (`crate::design`), as large as the window it runs
    /// in. Without a page yet, it waits for one to be asked for.
    Design {
        #[serde(default, deserialize_with = "or_default", skip_serializing_if = "Option::is_none")]
        page: Option<PageId>,
        #[serde(default, skip_serializing_if = "String::is_empty")]
        title: String,
        /// What it showed before, the oldest first.
        #[serde(default, deserialize_with = "sound_items", skip_serializing_if = "Vec::is_empty")]
        was: Vec<PageId>,
    },
    /// Something a later Molly made. It stays as it was written, so nothing is lost by opening a
    /// board here.
    #[serde(untagged)]
    Later(Map<String, Value>),
}

/// What `kind` says in the file for every kind there is here.
const KINDS: [&str; 11] =
    ["note", "file", "chat", "group", "widget", "text", "shape", "arrow", "ink", "drawing", "design"];

impl Kind {
    pub fn note(text: impl Into<String>) -> Kind {
        Kind::Note { text: text.into(), files: Vec::new(), context: Vec::new() }
    }

    /// Whether what was read is all there. A kind known here that didn't read as itself is
    /// damaged, not later.
    fn is_whole(&self) -> bool {
        let Kind::Later(all) = self else { return true };
        all.get("kind").and_then(Value::as_str).is_some_and(|kind| !kind.is_empty() && !KINDS.contains(&kind))
    }

    pub fn is_group(&self) -> bool {
        matches!(self, Kind::Group { .. })
    }

    /// Whether it needs a place of its own. Lines go over and between what does.
    pub fn takes_room(&self) -> bool {
        !matches!(self, Kind::Arrow { .. } | Kind::Ink { .. })
    }

    /// Whether it can have a colour.
    pub fn takes_tone(&self) -> bool {
        matches!(
            self,
            Kind::Note { .. }
                | Kind::Group { .. }
                | Kind::Text { .. }
                | Kind::Shape { .. }
                | Kind::Arrow { .. }
                | Kind::Ink { .. }
        )
    }

    /// The least it can be across and down.
    pub fn least(&self) -> [f32; 2] {
        match self {
            Kind::Text { .. } | Kind::Shape { .. } | Kind::Drawing { .. } => [24.0, 24.0],
            Kind::Arrow { .. } | Kind::Ink { .. } | Kind::Later(_) => [1.0, 1.0],
            Kind::Design { .. } => [200.0, 120.0],
            _ => [MIN_W, MIN_H],
        }
    }

    /// The most it can be. A group is only an area, as large as what it holds is spread out, and
    /// so is a line. What a later Molly made is as large as it says.
    pub fn most(&self) -> [f32; 2] {
        match self {
            Kind::Group { .. } | Kind::Arrow { .. } | Kind::Later(_) => [2.0 * REACH, 2.0 * REACH],
            Kind::Design { .. } => [2_560.0, MAX_H],
            _ => [MAX_W, MAX_H],
        }
    }

    /// The words a person can write on it.
    pub fn text(&self) -> Option<&String> {
        match self {
            Kind::Note { text, .. } | Kind::Text { text, .. } | Kind::Shape { text, .. } | Kind::Arrow { text, .. } => {
                Some(text)
            }
            Kind::Group { title } => Some(title),
            _ => None,
        }
    }

    pub fn text_mut(&mut self) -> Option<&mut String> {
        match self {
            Kind::Note { text, .. } | Kind::Text { text, .. } | Kind::Shape { text, .. } | Kind::Arrow { text, .. } => {
                Some(text)
            }
            Kind::Group { title } => Some(title),
            _ => None,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Card {
    /// Never 0, which `tidy` takes for "none".
    #[serde(default, deserialize_with = "or_default")]
    pub id: CardId,
    #[serde(default = "no_number", deserialize_with = "number")]
    pub x: f32,
    #[serde(default = "no_number", deserialize_with = "number")]
    pub y: f32,
    #[serde(default = "no_number", deserialize_with = "number")]
    pub w: f32,
    #[serde(default = "no_number", deserialize_with = "number")]
    pub h: f32,
    #[serde(default, deserialize_with = "or_default")]
    pub by: Author,
    #[serde(default, deserialize_with = "or_default", skip_serializing_if = "Tone::is_plain")]
    pub tone: Tone,
    #[serde(flatten)]
    pub kind: Kind,
}

impl Card {
    pub fn rect(&self) -> [f32; 4] {
        [self.x, self.y, self.w, self.h]
    }
    pub fn middle(&self) -> [f32; 2] {
        [self.x + self.w / 2.0, self.y + self.h / 2.0]
    }

    /// What an arrow holds on to while the card lies in `r`.
    pub fn held_at(&self, r: [f32; 4]) -> wire::Hold {
        if matches!(self.kind, Kind::Shape { form: Form::Oval | Form::Diamond, .. }) {
            wire::Hold::Round(r)
        } else {
            wire::Hold::Card(r)
        }
    }

    /// Moves it. An arrow's end on a card stays with the card.
    pub fn shift(&mut self, dx: f32, dy: f32) {
        self.x += dx;
        self.y += dy;
        let Kind::Arrow { from, to, .. } = &mut self.kind else { return };
        for end in [from, to] {
            if let End::At([x, y]) = end {
                (*x, *y) = (*x + dx, *y + dy);
            }
        }
    }

    /// Which of two groups can hold the other. Never equal, so groups can't hold each other.
    fn size_order(&self, other: &Card) -> Ordering {
        (self.w * self.h).total_cmp(&(other.w * other.h)).then(self.id.cmp(&other.id))
    }
}

fn no_number() -> f32 {
    f32::NAN
}

/// A number, or NaN for anything else (JSON writes a NaN as `null`): `tidy` finds it a sound one.
fn number<'de, D: Deserializer<'de>>(d: D) -> Result<f32, D::Error> {
    Ok(Value::deserialize(d)?.as_f64().map_or(f32::NAN, |n| n as f32))
}

fn or_default<'de, D: Deserializer<'de>, T: DeserializeOwned + Default>(d: D) -> Result<T, D::Error> {
    Ok(serde_json::from_value(Value::deserialize(d)?).unwrap_or_default())
}

/// The items of a list that can be read.
fn sound_items<'de, D: Deserializer<'de>, T: DeserializeOwned>(d: D) -> Result<Vec<T>, D::Error> {
    Ok(items_in(Value::deserialize(d)?))
}

fn items_in<T: DeserializeOwned>(list: Value) -> Vec<T> {
    let Value::Array(list) = list else { return Vec::new() };
    list.into_iter().filter_map(|item| serde_json::from_value(item).ok()).collect()
}

/// Where the page was looking: the board's point at its middle, and how large it drew.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct View {
    pub scale: f32,
    pub x: f32,
    pub y: f32,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize)]
pub struct Board {
    /// The chat shows its board, not its transcript.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub open: bool,
    /// The last id given out: an id is never used twice, so an agent's stale one finds nothing.
    pub last: CardId,
    pub cards: Vec<Card>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub view: Option<View>,
}

/// Reads each part by itself, so a damaged card costs that card and not every chat in the file.
impl<'de> Deserialize<'de> for Board {
    fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Board, D::Error> {
        let mut from = Value::deserialize(d)?;
        let mut part = |name: &str| from.get_mut(name).map(Value::take).unwrap_or_default();
        Ok(Board {
            open: part("open").as_bool().unwrap_or_default(),
            last: serde_json::from_value(part("last")).unwrap_or_default(),
            cards: items_in(part("cards")).into_iter().filter(|c: &Card| c.kind.is_whole()).collect(),
            view: serde_json::from_value(part("view")).ok(),
        })
    }
}

/// How `Board::arrange` lays cards out.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Layout {
    Row,
    Column,
    Grid,
    /** Each stays where it is against the others. */
    Kept,
    /** Along the arrows between them. */
    Flow,
}

/// Which side of its place in a layout a card keeps to.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Side {
    #[default]
    Start,
    Middle,
    End,
}

/// A layout, and how it's spaced.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Lay {
    pub how: Layout,
    pub gap: f32,
    pub side: Side,
    /** How many go beside each other in a grid. */
    pub across: Option<usize>,
}

impl From<Layout> for Lay {
    fn from(how: Layout) -> Lay {
        Lay { how, gap: GAP, side: Side::Start, across: None }
    }
}

pub fn overlaps(a: [f32; 4], b: [f32; 4]) -> bool {
    a[0] < b[0] + b[2] && b[0] < a[0] + a[2] && a[1] < b[1] + b[3] && b[1] < a[1] + a[3]
}

pub fn contains(r: [f32; 4], p: [f32; 2]) -> bool {
    p[0] >= r[0] && p[0] <= r[0] + r[2] && p[1] >= r[1] && p[1] <= r[1] + r[3]
}

/// The smallest rect around all of `rects`.
pub fn bounds(rects: impl IntoIterator<Item = [f32; 4]>) -> Option<[f32; 4]> {
    rects.into_iter().reduce(|a, b| {
        let (x, y) = (a[0].min(b[0]), a[1].min(b[1]));
        [x, y, (a[0] + a[2]).max(b[0] + b[2]) - x, (a[1] + a[3]).max(b[1] + b[3]) - y]
    })
}

/// Cards as they read: line by line, left to right. A line is cards whose tops are close.
pub fn in_reading_order(mut cards: Vec<&Card>) -> Vec<&Card> {
    cards.sort_by(|a, b| a.y.total_cmp(&b.y));
    let mut lines: Vec<Vec<&Card>> = Vec::new();
    for c in cards {
        match lines.last_mut() {
            Some(line) if c.y - line[0].y < MIN_H => line.push(c),
            _ => lines.push(vec![c]),
        }
    }
    for line in &mut lines {
        line.sort_by(|a, b| a.x.total_cmp(&b.x));
    }
    lines.concat()
}

pub fn snap(v: f32) -> f32 {
    (v / GRID).round() * GRID
}

/// `v` if it's a number, within `lo..=hi`; `or` when it isn't one.
fn sound(v: f32, or: f32, lo: f32, hi: f32) -> f32 {
    (if v.is_finite() { v } else { or }).clamp(lo, hi)
}

/// `text` cut to `max` characters.
pub fn cut(text: &mut String, max: usize) {
    if let Some((at, _)) = text.char_indices().nth(max) {
        text.truncate(at);
    }
}

/// Which group holds each card that's in one, as the board lies. Taken before cards move, it
/// still says where they belong while they do.
struct Holders(BTreeMap<CardId, CardId>);

impl Holders {
    /// The groups around a card, the nearest first.
    fn above(&self, id: CardId) -> impl Iterator<Item = CardId> + '_ {
        std::iter::successors(self.0.get(&id), |group| self.0.get(group)).copied()
    }

    /// `ids` with everything the groups among them hold, however deep.
    fn with_held(&self, ids: &BTreeSet<CardId>) -> BTreeSet<CardId> {
        let held = self.0.keys().copied().filter(|&id| self.above(id).any(|group| ids.contains(&group)));
        ids.iter().copied().chain(held).collect()
    }

    /// The group that holds every one of `ids`, if one does.
    fn shared(&self, ids: impl IntoIterator<Item = CardId>) -> Option<CardId> {
        let mut groups = ids.into_iter().map(|id| self.0.get(&id));
        let first = groups.next()??;
        groups.all(|group| group == Some(first)).then_some(*first)
    }
}

/// The groups of a board, the smallest first: looked up once for all of its cards.
struct Groups<'a>(Vec<&'a Card>);

impl Groups<'_> {
    /// The smallest group that would hold `card` with its middle at `at`. A group is only held by a
    /// larger one.
    fn around(&self, card: &Card, at: [f32; 2]) -> Option<CardId> {
        self.0
            .iter()
            .filter(|g| g.id != card.id && contains(g.rect(), at))
            .find(|g| !card.kind.is_group() || g.size_order(card).is_gt())
            .map(|g| g.id)
    }
}

/// What new things come in line with: what's in the part of the board that's `seen`, and `ids`
/// wherever they are. `page` is how much of a board shows at its full size.
pub struct By {
    pub seen: [f32; 4],
    pub ids: BTreeSet<CardId>,
    pub page: [f32; 2],
}

/// Where something `w` by `h` goes beside or under one of `there`, or all of it, its edge in line
/// with theirs and clear of all that's `taken`: where everything together shows largest on a `page`, then where
/// it takes the least of one, then nearest to `near`. The top `over` of it is room for a name.
fn in_line(
    there: &[[f32; 4]],
    taken: &[[f32; 4]],
    [w, h]: [f32; 2],
    over: f32,
    near: [f32; 2],
    page: [f32; 2],
) -> Option<[f32; 2]> {
    let all = bounds(there.iter().copied())?;
    let up = |v: f32| (v / GRID).ceil() * GRID;
    let mut spots: Vec<([f32; 2], [f32; 3])> = there
        .iter()
        .chain([&all])
        .flat_map(|&[x, y, tw, th]| [[up(x + tw + GAP), y - over], [x, up(y + th + GAP)]])
        .filter(|&[x, y]| x.min(y) >= -REACH && x + w <= REACH && y + h <= REACH)
        .map(|spot| {
            let [_, _, aw, ah] = bounds([all, [spot[0], spot[1], w, h]]).unwrap_or(all);
            let (across, down) = (aw / page[0], ah / page[1]);
            let far = (spot[0] + w / 2.0 - near[0]).hypot(spot[1] + h / 2.0 - near[1]);
            // How much smaller it shows counts in steps of a fiftieth: less than that nobody sees.
            (spot, [(across.max(down).max(1.0) * 50.0).round(), across + down, far])
        })
        .collect();
    spots.sort_by(|(_, a), (_, b)| {
        a.iter().zip(b).map(|(a, b)| a.total_cmp(b)).find(|o| o.is_ne()).unwrap_or(std::cmp::Ordering::Equal)
    });
    spots.into_iter().map(|(spot, _)| spot).find(|&[x, y]| {
        let room = [x - GAP, y - GAP, w + 2.0 * GAP, h + 2.0 * GAP];
        !taken.iter().any(|&r| overlaps(room, r))
    })
}

/// The room a group needs to hold `r`.
fn around([x, y, w, h]: [f32; 4]) -> [f32; 4] {
    [x - GAP, y - GROUP_HEAD, w + 2.0 * GAP, h + GROUP_HEAD + GAP]
}

fn name_room(kind: &Kind) -> f32 {
    if matches!(kind, Kind::Design { .. }) { NAME_ROOM } else { 0.0 }
}

/// `r` with the space between cards on every side.
fn spaced([x, y, w, h]: [f32; 4]) -> [f32; 4] {
    [x - GAP, y - GAP, w + 2.0 * GAP, h + 2.0 * GAP]
}

/// Where a `w` by `h` card lies nearest to having its middle at `near`, on the grid, within
/// reach, and with `GAP` to every rect of `taken`. When there's nowhere, simply `near`.
fn nearest_clear(taken: &[[f32; 4]], [w, h]: [f32; 2], near: [f32; 2]) -> [f32; 2] {
    let (w, h) = (sound(w, NOTE_W, 0.0, 2.0 * REACH), sound(h, MIN_H, 0.0, 2.0 * REACH));
    let down = |v: f32| (v / GRID).floor() * GRID;
    let up = |v: f32| (v / GRID).ceil() * GRID;
    let most = [down(REACH - w), down(REACH - h)];
    let at = [
        snap(sound(near[0], 0.0, -REACH, REACH) - w / 2.0).clamp(-REACH, most[0]),
        snap(sound(near[1], 0.0, -REACH, REACH) - h / 2.0).clamp(-REACH, most[1]),
    ];
    // Where the corner can't be, for each rect: strictly between left and right, top and bottom.
    let mut shut: Vec<[f32; 4]> =
        taken.iter().map(|&[x, y, tw, th]| [x - w - GAP, x + tw + GAP, y - h - GAP, y + th + GAP]).collect();
    if !shut.iter().any(|s| s[0] < at[0] && at[0] < s[1] && s[2] < at[1] && at[1] < s[3]) {
        return at;
    }
    let mut rising = shut.clone();
    rising.sort_by(|a, b| b[3].total_cmp(&a[3]));
    shut.sort_by(|a, b| a[2].total_cmp(&b[2]));
    // Passing the rects in order, each one in the way pushes the corner just past it.
    let nearest_y = |x: f32| {
        let (mut below, mut above) = (at[1], at[1]);
        for s in shut.iter().filter(|s| s[0] < x && x < s[1]) {
            if s[2] < below && below < s[3] {
                below = up(s[3]);
            }
        }
        for s in rising.iter().filter(|s| s[0] < x && x < s[1]) {
            if s[2] < above && above < s[3] {
                above = down(s[2]);
            }
        }
        [below, above]
            .into_iter()
            .filter(|y| (-REACH..=most[1]).contains(y))
            .min_by(|a, b| (a - at[1]).abs().total_cmp(&(b - at[1]).abs()))
    };
    // The nearest spot is straight above or below, or rests against something's side.
    let mut xs: Vec<f32> =
        shut.iter().flat_map(|s| [down(s[0]), up(s[1])]).filter(|x| (-REACH..=most[0]).contains(x)).collect();
    xs.push(at[0]);
    xs.sort_by(|a, b| (a - at[0]).abs().total_cmp(&(b - at[0]).abs()).then(b.total_cmp(a)));
    xs.dedup();
    let mut best = (at, f32::INFINITY);
    for x in xs {
        let dx = (x - at[0]).abs();
        if dx >= best.1 {
            break;
        }
        let Some(y) = nearest_y(x) else { continue };
        let far = dx.hypot(y - at[1]);
        if far < best.1 {
            best = ([x, y], far);
        }
    }
    best.0
}

impl Board {
    pub fn is_blank(&self) -> bool {
        *self == Board::default()
    }

    /// Makes the person's own what they have rewritten since `before`, so the agent that made it
    /// asks before changing their words. Ticking a box in it is no rewriting.
    pub fn claim(&mut self, before: &[Card]) {
        let words = |k: &Kind| k.text().map(|text| text.replace("[x]", "[ ]").replace("[X]", "[ ]"));
        let was: BTreeMap<CardId, &Kind> =
            before.iter().filter(|c| c.by == Author::Agent).map(|c| (c.id, &c.kind)).collect();
        for c in &mut self.cards {
            if was.get(&c.id).is_some_and(|was| **was != c.kind && words(was) != words(&c.kind)) {
                c.by = Author::You;
            }
        }
    }

    pub fn get(&self, id: CardId) -> Option<&Card> {
        self.cards.iter().find(|c| c.id == id)
    }
    pub fn get_mut(&mut self, id: CardId) -> Option<&mut Card> {
        self.cards.iter_mut().find(|c| c.id == id)
    }

    pub fn bounds(&self) -> Option<[f32; 4]> {
        bounds(self.cards.iter().map(Card::rect))
    }

    /// An id no card has. One is only used again once every number has been.
    fn new_id(&mut self) -> CardId {
        let last = self.cards.iter().map(|c| c.id).fold(self.last, CardId::max);
        self.last = last.checked_add(1).unwrap_or_else(|| (1..).find(|&id| self.get(id).is_none()).unwrap_or(1));
        self.last
    }

    /// Puts a card in front (a group, behind the rest). `None` when the board is full.
    pub fn add(&mut self, kind: Kind, [x, y, w, h]: [f32; 4], by: Author) -> Option<CardId> {
        if self.cards.len() >= MAX_CARDS {
            return None;
        }
        let id = self.new_id();
        self.cards.push(Card { id, x, y, w, h, by, tone: Tone::Plain, kind });
        self.stack();
        Some(id)
    }

    /// The cards `ids` as they can be put down somewhere else: an arrow holds on to a point where
    /// what it joins stays behind.
    pub fn taken(&self, ids: &BTreeSet<CardId>) -> Vec<Card> {
        let wires = self.wires();
        self.cards.iter().filter(|c| ids.contains(&c.id)).map(|c| wires.freed(c, |id| !ids.contains(&id))).collect()
    }

    /// Puts copies of `from` on the board, `by` away from where they lay. An arrow joins the
    /// copies of what it joined. The ids of those there was room for.
    pub fn add_copies(&mut self, from: &[Card], by: [f32; 2], author: Author) -> Vec<CardId> {
        let mut copies = BTreeMap::new();
        // Arrows last: what they join has its copy by then.
        let (solid, arrows): (Vec<&Card>, Vec<&Card>) =
            from.iter().partition(|c| !matches!(c.kind, Kind::Arrow { .. }));
        for c in solid.into_iter().chain(arrows) {
            let mut c = c.clone();
            c.shift(by[0], by[1]);
            if let Kind::Arrow { from, to, .. } = &mut c.kind {
                let ends = [from, to].into_iter().map(|end| match end {
                    End::Card(id) => copies.get(id).map(|&copy| *id = copy).is_some(),
                    End::At(_) => true,
                });
                if ends.filter(|there| !there).count() > 0 {
                    continue;
                }
            }
            let Some(id) = self.add(c.kind, [c.x, c.y, c.w, c.h], author) else { break };
            if let Some(copy) = self.get_mut(id) {
                copy.tone = c.tone;
            }
            copies.insert(c.id, id);
        }
        copies.into_values().collect()
    }

    /// Takes cards away. What a group held stays where it is.
    pub fn remove(&mut self, ids: &BTreeSet<CardId>) {
        self.cards.retain(|c| !ids.contains(&c.id));
    }

    /// Takes groups away and leaves what they held. An arrow to one of them stays where it was.
    pub fn ungroup(&mut self, ids: &BTreeSet<CardId>) {
        let wires = self.wires();
        self.cards = self.cards.iter().map(|c| wires.freed(c, |id| ids.contains(&id))).collect();
        self.remove(ids);
    }

    /// Groups lie under every card, and a group under those it holds, so each can be reached.
    fn stack(&mut self) {
        self.cards.sort_by(|a, b| match (a.kind.is_group(), b.kind.is_group()) {
            (true, true) => b.size_order(a),
            (a, b) => b.cmp(&a),
        });
    }

    /// The smallest group around a card's middle. A group is only held by a larger one.
    fn holder(&self, card: &Card) -> Option<CardId> {
        if let Kind::Arrow { from, to, .. } = card.kind {
            return self.around_both(from, to);
        }
        self.groups().around(card, card.middle())
    }

    fn groups(&self) -> Groups<'_> {
        let mut groups: Vec<&Card> = self.cards.iter().filter(|c| c.kind.is_group()).collect();
        groups.sort_by(|a, b| a.size_order(b));
        Groups(groups)
    }

    /// The smallest group that both ends of an arrow are in.
    fn around_both(&self, from: End, to: End) -> Option<CardId> {
        let inside = |end: End| -> BTreeSet<CardId> {
            match end {
                End::At(p) => {
                    self.cards.iter().filter(|g| g.kind.is_group() && contains(g.rect(), p)).map(|g| g.id).collect()
                }
                // An arrow to an arrow can't be: `tidy` takes it away.
                End::Card(id) => std::iter::successors(self.get(id), |c| {
                    if c.kind.takes_room() { self.get(self.holder(c)?) } else { None }
                })
                .skip(1)
                .map(|g| g.id)
                .collect(),
            }
        };
        let both = &inside(from) & &inside(to);
        self.cards.iter().filter(|g| both.contains(&g.id)).min_by(|a, b| a.size_order(b)).map(|g| g.id)
    }

    /// Where one arrow runs (`Wires::of`).
    pub fn wire(&self, card: &Card, of: impl Fn(&Card) -> [f32; 4]) -> Option<wire::Wire> {
        if matches!(card.kind, Kind::Arrow { .. }) { self.wires().of(card, of) } else { None }
    }

    /// For following more than one arrow.
    pub fn wires(&self) -> Wires<'_> {
        let mut arrows: HashMap<CardId, Vec<&Card>> = HashMap::new();
        for c in &self.cards {
            let Kind::Arrow { from, to, .. } = c.kind else { continue };
            for id in [from, to].into_iter().filter_map(End::card) {
                arrows.entry(id).or_default().push(c);
            }
        }
        Wires { cards: self.cards.iter().map(|c| (c.id, c)).collect(), arrows }
    }

    /// Whether none of `ids` is a group, so there's nothing to look for in them.
    fn no_groups(&self, ids: &BTreeSet<CardId>) -> bool {
        ids.is_empty() || !self.cards.iter().any(|c| c.kind.is_group() && ids.contains(&c.id))
    }

    fn holders(&self) -> Holders {
        let groups = self.groups();
        let (arrows, things): (Vec<&Card>, Vec<&Card>) =
            self.cards.iter().partition(|c| matches!(c.kind, Kind::Arrow { .. }));
        let held = things.iter().filter_map(|c| Some((c.id, groups.around(c, c.middle())?)));
        let mut holders = Holders(held.collect());
        // An arrow is in the smallest group that both its ends are in, which are known by now.
        let solid: BTreeSet<CardId> = things.iter().filter(|c| c.kind.takes_room()).map(|c| c.id).collect();
        let around = |end: End| -> Vec<CardId> {
            match end {
                End::At(p) => groups.0.iter().filter(|g| contains(g.rect(), p)).map(|g| g.id).collect(),
                End::Card(id) if solid.contains(&id) => holders.above(id).collect(),
                End::Card(_) => Vec::new(),
            }
        };
        let arrows: Vec<(CardId, CardId)> = arrows
            .into_iter()
            .filter_map(|c| {
                let Kind::Arrow { from, to, .. } = c.kind else { return None };
                let within = around(to);
                Some((c.id, around(from).into_iter().find(|group| within.contains(group))?))
            })
            .collect();
        holders.0.extend(arrows);
        holders
    }

    /// The cards whose middle lies in group `id`, and not in a smaller group inside it.
    pub fn held_by(&self, id: CardId) -> Vec<CardId> {
        let holders = self.holders();
        self.cards.iter().filter(|c| holders.0.get(&c.id) == Some(&id)).map(|c| c.id).collect()
    }

    /// The group each card is in, for those that are in one.
    pub fn held(&self) -> BTreeMap<CardId, CardId> {
        self.holders().0
    }

    /// The group a card is in.
    pub fn group_of(&self, id: CardId) -> Option<CardId> {
        self.holder(self.get(id)?)
    }

    /// Each thing in one of `groups`, however deep, and the outermost of them it's in.
    pub fn told_by(&self, groups: &BTreeSet<CardId>) -> BTreeMap<CardId, CardId> {
        if groups.is_empty() {
            return BTreeMap::new();
        }
        let holders = self.holders();
        self.cards
            .iter()
            .filter_map(|c| Some((c.id, holders.above(c.id).filter(|group| groups.contains(group)).last()?)))
            .collect()
    }

    /// `ids` with everything the groups among them hold, however deep.
    pub fn with_held(&self, ids: &BTreeSet<CardId>) -> BTreeSet<CardId> {
        if self.no_groups(ids) { ids.clone() } else { self.holders().with_held(ids) }
    }

    /// `ids` without what the groups among them hold.
    pub fn tops(&self, ids: &BTreeSet<CardId>) -> BTreeSet<CardId> {
        if self.no_groups(ids) {
            return ids.clone();
        }
        let holders = self.holders();
        ids.iter().copied().filter(|&id| !holders.above(id).any(|group| ids.contains(&group))).collect()
    }

    /// The groups that `ids`, moved `by` and put down, would be in. What a group among them holds
    /// goes with it.
    pub fn landing(&self, ids: &BTreeSet<CardId>, [dx, dy]: [f32; 2]) -> BTreeSet<CardId> {
        let moving = |id: CardId| ids.contains(&id);
        let groups = self.groups();
        // Something is put down in what stays.
        let stay = Groups(groups.0.iter().copied().filter(|g| !moving(g.id)).collect());
        self.cards
            .iter()
            .filter(|c| moving(c.id) && !matches!(c.kind, Kind::Arrow { .. }))
            .filter(|c| !groups.around(c, c.middle()).is_some_and(moving))
            .filter_map(|c| {
                let [x, y] = c.middle();
                stay.around(c, [x + dx, y + dy])
            })
            .collect()
    }

    /// Moves `ids`, and what the groups among them hold, by the same amount. The whole lot stops
    /// together at the board's reach, so nothing changes place against the rest.
    pub fn shift(&mut self, ids: &BTreeSet<CardId>, dx: f32, dy: f32) {
        let ids = self.with_held(ids);
        self.slide(&ids, dx, dy);
    }

    /// `shift` for exactly these cards. Gives back how far they went.
    fn slide(&mut self, ids: &BTreeSet<CardId>, dx: f32, dy: f32) -> [f32; 2] {
        let Some([x, y, w, h]) = bounds(self.cards.iter().filter(|c| ids.contains(&c.id)).map(Card::rect)) else {
            return [0.0; 2];
        };
        let stop = |d: f32, at: f32, len: f32| {
            if d.is_finite() { d.clamp((-REACH - at).min(0.0), (REACH - at - len).max(0.0)) } else { 0.0 }
        };
        let (dx, dy) = (stop(dx, x, w), stop(dy, y, h));
        for c in self.cards.iter_mut().filter(|c| ids.contains(&c.id)) {
            c.shift(dx, dy);
        }
        [dx, dy]
    }

    /// Brings cards in front of the rest, keeping their own order. Groups stay under the cards.
    pub fn raise(&mut self, ids: &BTreeSet<CardId>) {
        self.cards.sort_by_key(|c| ids.contains(&c.id));
        self.stack();
    }

    /// Puts cards behind the rest, keeping their own order. Groups stay under them.
    pub fn lower(&mut self, ids: &BTreeSet<CardId>) {
        self.cards.sort_by_key(|c| !ids.contains(&c.id));
        self.stack();
    }

    /// The smallest group around `at`.
    pub fn group_at(&self, at: [f32; 2]) -> Option<CardId> {
        self.cards
            .iter()
            .filter(|c| c.kind.is_group() && contains(c.rect(), at))
            .min_by(|a, b| (a.w * a.h).total_cmp(&(b.w * b.h)))
            .map(|g| g.id)
    }

    /// Where a `w` by `h` card fits nearest to having its middle at `near`, clear of every card.
    /// With `into`, the room inside that group counts as clear. Only a board with no room left
    /// within reach gives a spot on top of something.
    pub fn free_spot(&self, size: [f32; 2], near: [f32; 2], into: Option<CardId>) -> [f32; 2] {
        let open = self.open_with(into);
        nearest_clear(&self.rects_but(|c| open.contains(&c.id)), size, near)
    }

    /// The same for a `kind` of card, with room for the names of designs: its own and those there.
    pub fn free_spot_for(&self, kind: &Kind, [w, h]: [f32; 2], [x, y]: [f32; 2], into: Option<CardId>) -> [f32; 2] {
        let (open, over) = (self.open_with(into), name_room(kind));
        let [x, y] = nearest_clear(&self.rooms_but(|c| open.contains(&c.id)), [w, h + over], [x, y - over / 2.0]);
        [x, y + over]
    }

    /// The rects of what takes room, with the names over designs.
    fn rooms_but(&self, skip: impl Fn(&Card) -> bool) -> Vec<[f32; 4]> {
        self.cards
            .iter()
            .filter(|c| c.kind.takes_room() && !skip(c))
            .map(|c| {
                let ([x, y, w, h], over) = (c.rect(), name_room(&c.kind));
                [x, y - over, w, h + over]
            })
            .collect()
    }

    /// The groups whose room counts as clear for something that goes in `into`.
    fn open_with(&self, into: Option<CardId>) -> BTreeSet<CardId> {
        into.into_iter().chain(into.into_iter().flat_map(|id| self.holders().above(id).collect::<Vec<_>>())).collect()
    }

    fn rects_but(&self, skip: impl Fn(&Card) -> bool) -> Vec<[f32; 4]> {
        self.cards.iter().filter(|c| c.kind.takes_room() && !skip(c)).map(Card::rect).collect()
    }

    /// The arrows that join two of `ids`, or what's in a group among them, which moves along with it.
    fn links(&self, ids: &[CardId], holders: &Holders) -> Vec<Link> {
        let place: BTreeMap<CardId, usize> = ids.iter().enumerate().map(|(n, &id)| (id, n)).collect();
        let top = |end: End| {
            end.card().and_then(|id| {
                std::iter::once(id).chain(holders.above(id)).filter_map(|id| place.get(&id).copied()).last()
            })
        };
        self.cards
            .iter()
            .filter_map(|c| {
                let Kind::Arrow { from, to, text, .. } = &c.kind else { return None };
                let ends = [top(*from)?, top(*to)?];
                let words = if text.trim().is_empty() { [0.0; 2] } else { super::cards::page::label_size(text) };
                (ends[0] != ends[1]).then_some(Link { ends, words })
            })
            .collect()
    }

    /// Whether an arrow joins two of `ids`.
    pub fn joined(&self, ids: &[CardId]) -> bool {
        !self.links(ids, &self.holders()).is_empty()
    }

    /// The room to leave between `ids` when they're laid out: more when an arrow joins two of them,
    /// or a design's name has to fit in it.
    pub fn gap_between(&self, ids: &[CardId]) -> f32 {
        let named = |c: &Card| ids.contains(&c.id) && matches!(c.kind, Kind::Design { .. });
        if self.joined(ids) {
            ARROW_GAP
        } else if self.cards.iter().any(named) {
            NAME_ROOM
        } else {
            GAP
        }
    }

    /// Lays `ids` out in the order given with a gap between them, from `at`. Without a place they
    /// start where their top-left corner is now, or as near to it as they lie clear of the rest,
    /// and a group they were all in grows to keep them. A group among them moves whole. Cards
    /// held by a group that is itself listed go with it rather than on their own.
    pub fn arrange(&mut self, ids: &[CardId], how: impl Into<Lay>, at: Option<[f32; 2]>) {
        let holders = self.holders();
        let Some((tops, moved, block)) = self.lay(ids, how.into(), at, &holders) else { return };
        if at.is_some() {
            return;
        }
        let group = holders.shared(tops.iter().copied());
        let open: BTreeSet<CardId> =
            group.into_iter().chain(group.into_iter().flat_map(|id| holders.above(id))).collect();
        let rest = self.rects_but(|c| moved.contains(&c.id) || open.contains(&c.id));
        let crowded = self.cards.iter().any(|c| tops.contains(&c.id) && rest.iter().any(|&r| overlaps(r, c.rect())));
        match group {
            Some(group) if crowded => self.settle(&moved, block, group, &holders),
            Some(group) => self.grow(group, block, &holders),
            None if crowded => {
                let [x, y] =
                    nearest_clear(&rest, [block[2], block[3]], [block[0] + block[2] / 2.0, block[1] + block[3] / 2.0]);
                self.slide(&moved, x - block[0], y - block[1]);
            }
            None => {}
        }
    }

    /// Lays out what `group` holds, in reading order, and fits the group to it. `false`: it holds
    /// nothing.
    pub fn arrange_in(&mut self, group: CardId, how: impl Into<Lay>) -> bool {
        let holders = self.holders();
        let held = self.cards.iter().filter(|c| holders.0.get(&c.id) == Some(&group)).collect();
        let ids: Vec<CardId> = in_reading_order(held).into_iter().map(|c| c.id).collect();
        let Some([x, y, ..]) = self.get(group).map(Card::rect) else { return false };
        let Some((_, _, block)) = self.lay(&ids, how.into(), Some([x + GAP, y + GROUP_HEAD]), &holders) else {
            return false;
        };
        if let Some(card) = self.get_mut(group) {
            [card.x, card.y, card.w, card.h] = [block[0] - GAP, block[1] - GROUP_HEAD, 0.0, 0.0];
        }
        self.grow(group, block, &holders);
        true
    }

    /// Cards that lie over each other where at least one of them is among `ids`. A group and what
    /// it holds don't count.
    pub fn clashes(&self, ids: &BTreeSet<CardId>) -> Vec<[CardId; 2]> {
        let holders = self.holders();
        let nested = |a: CardId, b: CardId| holders.above(a).any(|g| g == b) || holders.above(b).any(|g| g == a);
        let solid: Vec<&Card> = self.cards.iter().filter(|c| c.kind.takes_room()).collect();
        solid
            .iter()
            .enumerate()
            .flat_map(|(i, a)| solid[i + 1..].iter().map(move |b| (*a, *b)))
            .filter(|(a, b)| {
                (ids.contains(&a.id) || ids.contains(&b.id)) && overlaps(a.rect(), b.rect()) && !nested(a.id, b.id)
            })
            .map(|(a, b)| [a.id, b.id])
            .collect()
    }

    /// Lays `ids` out as `arrange` does, as one block in line with what `by` says is there, or else
    /// in the clear spot nearest to `near`.
    pub fn gather(&mut self, ids: &[CardId], how: impl Into<Lay>, near: [f32; 2], by: &By) {
        let Some((_, moved, block)) = self.lay(ids, how.into(), None, &self.holders()) else { return };
        let over = self.cards.iter().filter(|c| moved.contains(&c.id)).map(|c| name_room(&c.kind)).fold(0.0, f32::max);
        let (taken, size) = (self.rooms_but(|c| moved.contains(&c.id)), [block[2], block[3] + over]);
        let there: BTreeSet<CardId> = self
            .cards
            .iter()
            .filter(|c| c.kind.takes_room() && !moved.contains(&c.id))
            .filter(|c| by.ids.contains(&c.id) || overlaps(by.seen, c.rect()))
            .map(|c| c.id)
            .collect();
        let tops = self.tops(&there);
        let there: Vec<[f32; 4]> = self.cards.iter().filter(|c| tops.contains(&c.id)).map(Card::rect).collect();
        let [x, y] = in_line(&there, &taken, size, over, near, by.page)
            .unwrap_or_else(|| nearest_clear(&taken, size, [near[0], near[1] - over / 2.0]));
        self.slide(&moved, x - block[0], y + over - block[1]);
    }

    /// Puts `ids` in rows. Gives back those that got a place of their own, everything that moved,
    /// and the rect they fill.
    fn lay(
        &mut self,
        ids: &[CardId],
        how: Lay,
        at: Option<[f32; 2]>,
        holders: &Holders,
    ) -> Option<(BTreeSet<CardId>, BTreeSet<CardId>, [f32; 4])> {
        let listed: BTreeSet<CardId> = ids.iter().copied().collect();
        let mut seen = BTreeSet::new();
        let tops: Vec<(CardId, [f32; 4])> = ids
            .iter()
            .filter(|&&id| seen.insert(id) && !holders.above(id).any(|group| listed.contains(&group)))
            .filter_map(|&id| Some((id, self.get(id).filter(|c| c.kind.takes_room())?.rect())))
            .collect();
        let (ids, rects): (Vec<CardId>, Vec<[f32; 4]>) = tops.into_iter().unzip();
        let [left, top, ..] = bounds(rects.iter().copied())?;
        let over: Vec<f32> = ids.iter().filter_map(|&id| self.get(id)).map(|c| name_room(&c.kind)).collect();
        let own = match how.how {
            Layout::Kept => Some(tidy::straighten(&rects, &over, &self.links(&ids, holders))),
            Layout::Flow => {
                let holds: Vec<wire::Hold> =
                    ids.iter().filter_map(|&id| self.get(id)).map(|c| c.held_at(c.rect())).collect();
                Some(tidy::flow(&holds, &over, &self.links(&ids, holders)))
            }
            _ => None,
        }
        .filter(|to| to.iter().zip(&rects).all(|(to, r)| to[0] + r[2] <= 2.0 * REACH && to[1] + r[3] <= 2.0 * REACH));
        let to = own.unwrap_or_else(|| in_lines(&rects, how));
        let [.., w, h] = bounds(to.iter().zip(&rects).map(|(to, r)| [to[0], to[1], r[2], r[3]]).chain([[0.0; 4]]))?;
        let [left, top] = at.unwrap_or([left, top]).map(|v| snap(sound(v, 0.0, -REACH, REACH)));
        // All of it stays within reach, where it has the room.
        let (left, top) = (left.min(REACH - w).max(-REACH), top.min(REACH - h).max(-REACH));
        let mut moved = BTreeSet::new();
        for ((&id, from), to) in ids.iter().zip(&rects).zip(to) {
            let whole = holders.with_held(&BTreeSet::from([id]));
            for c in self.cards.iter_mut().filter(|c| whole.contains(&c.id)) {
                c.shift(left + to[0] - from[0], top + to[1] - from[1]);
            }
            moved.extend(whole);
        }
        Some((ids.into_iter().collect(), moved, [left, top, w, h]))
    }

    /// Puts a group around `ids`, as they lie where it then holds them and nothing else. Where
    /// something lies between them, or a smaller group would keep one, they are put together
    /// first. `None` with nothing to hold, or when the board is full. A group they were all in
    /// grows to hold the new one.
    pub fn group(&mut self, title: String, ids: &BTreeSet<CardId>, by: Author) -> Option<CardId> {
        let solid = |b: &Board, ids: &BTreeSet<CardId>| -> BTreeSet<CardId> {
            ids.iter().copied().filter(|&id| b.get(id).is_some_and(|c| !matches!(c.kind, Kind::Arrow { .. }))).collect()
        };
        let chosen = solid(self, &self.tops(ids));
        let was = (self.cards.clone(), self.last);
        let id = self.box_in(title.clone(), ids, by)?;
        if chosen.is_empty() || solid(self, &self.held_by(id).into_iter().collect()) == chosen {
            return Some(id);
        }
        (self.cards, self.last) = was;
        self.group_apart(title, &chosen, by)
    }

    /// `group` for what can't be held where it lies: laid out as one block in the nearest clear
    /// place. With a pen line among them they keep their places to each other, since the line is
    /// about where they are.
    fn group_apart(&mut self, title: String, ids: &BTreeSet<CardId>, by: Author) -> Option<CardId> {
        let mut holders = self.holders();
        let mut whole = holders.with_held(ids);
        let outer = holders.shared(ids.iter().copied());
        let chosen: Vec<&Card> = self.cards.iter().filter(|c| ids.contains(&c.id)).collect();
        let all = bounds(chosen.iter().map(|c| c.rect()))?;
        let drawn_on = chosen.iter().any(|c| !c.kind.takes_room());
        let order: Vec<CardId> = in_reading_order(chosen).into_iter().map(|c| c.id).collect();
        let block = if drawn_on { all } else { self.lay(&order, Layout::Grid.into(), None, &holders)?.2 };
        let r = around(block);
        let id = self.add(Kind::Group { title }, r, by)?;
        whole.insert(id);
        holders.0.extend(ids.iter().map(|&held| (held, id)));
        match outer {
            Some(outer) => {
                holders.0.insert(id, outer);
                self.settle(&whole, r, outer, &holders);
            }
            None => {
                let near = [all[0] + all[2] / 2.0, all[1] + all[3] / 2.0];
                let [x, y] = nearest_clear(&self.rects_but(|c| whole.contains(&c.id)), [r[2], r[3]], near);
                self.slide(&whole, x - r[0], y - r[1]);
            }
        }
        Some(id)
    }

    fn box_in(&mut self, title: String, ids: &BTreeSet<CardId>, by: Author) -> Option<CardId> {
        let r = around(bounds(self.cards.iter().filter(|c| ids.contains(&c.id)).map(Card::rect))?);
        let mut holders = self.holders();
        let tops: Vec<CardId> = self
            .cards
            .iter()
            .map(|c| c.id)
            .filter(|id| ids.contains(id) && !holders.above(*id).any(|g| ids.contains(&g)))
            .collect();
        let outer = holders.shared(tops.iter().copied());
        let id = self.add(Kind::Group { title }, r, by)?;
        if let Some(outer) = outer {
            holders.0.extend(tops.into_iter().map(|top| (top, id)));
            holders.0.insert(id, outer);
            self.grow(outer, r, &holders);
        }
        Some(id)
    }

    /// Puts a card, with what it holds, in `group`: at `at`, or in the first clear place there.
    /// The group and those around it grow to hold it, and one that would grow over something
    /// moves clear of it. `false`: `group` isn't a group, or lies in the card itself.
    pub fn put_in(&mut self, id: CardId, group: CardId, at: Option<[f32; 2]>) -> bool {
        let mut holders = self.holders();
        let Some(card) = self.get(id).map(Card::rect) else { return false };
        if !self.get(group).is_some_and(|g| g.kind.is_group()) || id == group || holders.above(group).any(|g| g == id) {
            return false;
        }
        holders.0.insert(id, group);
        let whole = holders.with_held(&BTreeSet::from([id]));
        match at {
            Some([x, y]) => {
                self.slide(&whole, x - card[0], y - card[1]);
                if let Some(r) = self.get(id).map(Card::rect) {
                    self.grow(group, r, &holders);
                }
            }
            None => self.settle(&whole, card, group, &holders),
        }
        true
    }

    /// Takes a card, with what it holds, out of the group it's in and into the one around that, or
    /// onto the page beside it. `false`: it's in none.
    pub fn take_out(&mut self, id: CardId) -> bool {
        let holders = self.holders();
        let Some(card) = self.get(id).filter(|c| !matches!(c.kind, Kind::Arrow { .. })) else { return false };
        let ([w, h], near) = ([card.w, card.h], card.middle());
        let Some(group) = holders.0.get(&id) else { return false };
        if let Some(&outer) = holders.0.get(group) {
            return self.put_in(id, outer, None);
        }
        let whole = holders.with_held(&BTreeSet::from([id]));
        let from = card.rect();
        let [x, y] = nearest_clear(&self.rects_but(|c| whole.contains(&c.id)), [w, h], near);
        self.slide(&whole, x - from[0], y - from[1]);
        true
    }

    /// The largest group around `id`, or `id` itself.
    pub fn outermost(&self, id: CardId) -> CardId {
        self.holders().above(id).last().unwrap_or(id)
    }

    /// `put_in` for a `group` that has no place of its own yet: what's around it doesn't shape it,
    /// and all of it goes to the clear spot nearest to `near`.
    pub fn put_in_loose(&mut self, id: CardId, group: CardId, near: [f32; 2]) -> bool {
        let whole = self.with_held(&BTreeSet::from([self.outermost(group), id]));
        let (own, mut rest): (Vec<Card>, Vec<Card>) =
            std::mem::take(&mut self.cards).into_iter().partition(|c| whole.contains(&c.id));
        self.cards = own;
        let done = self.put_in(id, group, None);
        if let Some([x, y, w, h]) = self.bounds() {
            let to = nearest_clear(&rest.iter().map(Card::rect).collect::<Vec<_>>(), [w, h], near);
            self.slide(&whole, to[0] - x, to[1] - y);
        }
        rest.append(&mut self.cards);
        self.cards = rest;
        self.stack();
        done
    }

    /// Finds `moving`, which fills `block`, a place in `group`: the first clear one in reading
    /// order, else under what's there, or beside it once that would make the group too tall.
    fn settle(&mut self, moving: &BTreeSet<CardId>, block: [f32; 4], group: CardId, holders: &Holders) {
        let Some(area) = self.get(group).map(Card::rect) else { return };
        let open: BTreeSet<CardId> = std::iter::once(group).chain(holders.above(group)).collect();
        let (held, rest): (Vec<&Card>, Vec<&Card>) = self
            .cards
            .iter()
            .filter(|c| c.kind.takes_room() && !moving.contains(&c.id) && !open.contains(&c.id))
            .partition(|c| holders.above(c.id).any(|g| g == group));
        let (held, rest): (Vec<[f32; 4]>, Vec<[f32; 4]>) =
            (held.into_iter().map(Card::rect).collect(), rest.into_iter().map(Card::rect).collect());
        let [_, _, w, h] = block;
        let (left, top) = (area[0] + GAP, area[1] + GROUP_HEAD);
        let mut xs: Vec<f32> = held
            .iter()
            .map(|r| r[0] + r[2] + GAP)
            .chain([left])
            .filter(|x| *x >= left && x + w + GAP <= area[0] + area[2])
            .collect();
        let mut ys: Vec<f32> = held
            .iter()
            .map(|r| r[1] + r[3] + GAP)
            .chain([top])
            .filter(|y| *y >= top && y + h + GAP <= area[1] + area[3])
            .collect();
        for list in [&mut xs, &mut ys] {
            list.sort_by(f32::total_cmp);
            list.dedup();
        }
        let clear = |x: f32, y: f32| !held.iter().chain(&rest).any(|&r| overlaps(spaced(r), [x, y, w, h]));
        let inside = ys.iter().flat_map(|&y| xs.iter().map(move |&x| [x, y])).find(|&[x, y]| clear(x, y));
        let to = inside.unwrap_or_else(|| {
            let under = [left, held.iter().map(|r| r[1] + r[3] + GAP).fold(top, f32::max)];
            let beside = [held.iter().map(|r| r[0] + r[2] + GAP).fold(left, f32::max), top];
            let cost = |[x, y]: [f32; 2]| {
                let grown = bounds([area, around([x, y, w, h])]).unwrap_or(area);
                (rest.iter().any(|&r| overlaps(r, grown) && !overlaps(r, area)), grown[3] > COLUMN_H)
            };
            if cost(under) <= cost(beside) { under } else { beside }
        });
        let [dx, dy] = self.slide(moving, to[0] - block[0], to[1] - block[1]);
        self.grow(group, [block[0] + dx, block[1] + dy, w, h], holders);
    }

    /// Makes `group` large enough to hold `r`, and those around it large enough for that. One
    /// that would grow over a card it doesn't hold finds a place where it's clear.
    fn grow(&mut self, group: CardId, r: [f32; 4], holders: &Holders) {
        let Some(card) = self.get_mut(group) else { return };
        let was = card.rect();
        let Some(now) = bounds([was, around(r)]).filter(|now| *now != was) else { return };
        [card.x, card.y, card.w, card.h] = now;
        let whole = holders.with_held(&BTreeSet::from([group]));
        let outer: BTreeSet<CardId> = holders.above(group).collect();
        let rest = self.rects_but(|c| whole.contains(&c.id) || outer.contains(&c.id));
        let crowded = rest.iter().any(|&r| overlaps(r, now) && !overlaps(r, was));
        match holders.0.get(&group) {
            Some(&outer) if crowded => self.settle(&whole, now, outer, holders),
            Some(&outer) => self.grow(outer, now, holders),
            None if crowded => {
                let [x, y] = nearest_clear(&rest, [now[2], now[3]], [now[0] + now[2] / 2.0, now[1] + now[3] / 2.0]);
                self.slide(&whole, x - now[0], y - now[1]);
            }
            None => {}
        }
    }

    /// Where words made something longer than it was in `before`, moves what was clear under it down
    /// by as much as it takes, what is under that too, and stretches the groups they are in. Gives
    /// back whether anything had to go.
    pub fn make_room(&mut self, before: &[Card]) -> bool {
        let was: BTreeMap<CardId, [f32; 2]> = before.iter().map(|c| (c.id, [c.y, c.h])).collect();
        // As it lay before anything grew.
        let mut short = Board { cards: self.cards.clone(), ..Board::default() };
        for c in &mut short.cards {
            let less = was
                .get(&c.id)
                .filter(|[y, h]| *y == c.y && *h < c.h && super::cards::natural_height(&c.kind, c.w).is_some());
            if let Some(&[_, h]) = less {
                c.h = h;
            }
        }
        if short.cards == self.cards {
            return false;
        }
        let holders = short.holders();
        let mut within: BTreeMap<Option<CardId>, Vec<(CardId, [f32; 4])>> = BTreeMap::new();
        short.cards.retain(|c| c.kind.takes_room());
        short.cards.sort_by(|a, b| a.y.total_cmp(&b.y));
        for c in &short.cards {
            within.entry(holders.0.get(&c.id).copied()).or_default().push((c.id, c.rect()));
        }
        let mut tall: BTreeMap<CardId, f32> = self.cards.iter().map(|c| (c.id, c.h)).collect();
        let mut down: BTreeMap<CardId, f32> = BTreeMap::new();
        // What a group holds says how tall it is, so the innermost come first.
        let mut within: Vec<_> = within.into_iter().collect();
        within.sort_by_key(|(group, _)| std::cmp::Reverse(group.map_or(0, |id| 1 + holders.above(id).count())));
        for (group, held) in within {
            let mut feet: Vec<f32> = Vec::with_capacity(held.len());
            let mut needs = f32::NEG_INFINITY;
            for (n, &(id, r)) in held.iter().enumerate() {
                let y = held
                    .iter()
                    .zip(&feet)
                    .filter(|((_, over), _)| over[0] < r[0] + r[2] && r[0] < over[0] + over[2])
                    .map(|((_, over), foot)| (r[1] - over[1] - over[3], foot))
                    .filter(|(gap, _)| *gap >= 0.0)
                    .map(|(gap, foot)| foot + gap.min(GAP))
                    .fold(r[1], f32::max);
                if y > r[1] {
                    down.insert(id, y - r[1]);
                }
                feet.push(y + tall[&id]);
                if y > r[1] || tall[&id] > r[3] {
                    needs = needs.max(feet[n] + GAP);
                }
            }
            if let Some(card) = group.and_then(|id| short.get(id)) {
                tall.insert(card.id, card.h.max(needs - card.y));
            }
        }
        let was = self.cards.clone();
        for c in &mut self.cards {
            if c.kind.is_group() {
                c.h = tall[&c.id];
            }
            c.shift(0.0, std::iter::once(c.id).chain(holders.above(c.id)).filter_map(|id| down.get(&id)).sum());
        }
        self.cards != was
    }

    /// Where something in a group went or got shorter since `before`, brings what's under it in the
    /// same column up, and fits the group to what's left if it fitted what it held. A group that was
    /// moved, sized or given something since stays as it is. Gives back whether anything had to go.
    pub fn close_up(&mut self, before: &Board) -> bool {
        let (was, holders) = (before.holders(), self.holders());
        let mut groups: Vec<CardId> = self
            .cards
            .iter()
            .filter(|c| c.kind.is_group() && before.get(c.id).is_some_and(|b| b.rect() == c.rect()))
            .map(|c| c.id)
            .collect();
        // What a group holds says how tall it is, so the innermost come first.
        groups.sort_by_key(|&id| std::cmp::Reverse(holders.above(id).count()));
        let mut closed = false;
        for group in groups {
            let in_order = |b: &Board, holders: &Holders| {
                let mut held: Vec<(CardId, [f32; 4])> = b
                    .cards
                    .iter()
                    .filter(|c| c.kind.takes_room() && holders.0.get(&c.id) == Some(&group))
                    .map(|c| (c.id, c.rect()))
                    .collect();
                held.sort_by(|(_, a), (_, b)| a[1].total_cmp(&b[1]));
                held
            };
            let (old, new) = (in_order(before, &was), in_order(self, &holders));
            let there = |id: CardId| old.iter().position(|(o, _)| *o == id);
            if new.is_empty() || old.iter().map(|(_, r)| r[3]).eq(new.iter().map(|(_, r)| r[3])) {
                continue;
            }
            if !new.iter().all(|&(id, r)| there(id).is_some_and(|n| old[n].1[..2] == r[..2])) {
                continue;
            }
            let foot =
                |held: &[(CardId, [f32; 4])]| held.iter().map(|(_, r)| r[1] + r[3]).fold(f32::NEG_INFINITY, f32::max);
            let column = old.windows(2).all(|two| {
                two[0].1[1] + two[0].1[3] <= two[1].1[1]
                    && two[0].1[0] < two[1].1[0] + two[1].1[2]
                    && two[1].1[0] < two[0].1[0] + two[0].1[2]
            });
            let mut placed = new.clone();
            if column {
                let mut y = old[0].1[1];
                for (n, (id, r)) in placed.iter_mut().enumerate() {
                    // As far from what's over it as it was from what was.
                    let at = there(*id).unwrap_or(0);
                    if n > 0 {
                        y += old[at].1[1] - old[at - 1].1[1] - old[at - 1].1[3];
                    }
                    r[1] = y;
                    y += r[3];
                }
            }
            if foot(&placed) >= foot(&old) {
                continue;
            }
            for (&(id, from), &(_, to)) in new.iter().zip(&placed).filter(|(from, to)| from.1 != to.1) {
                let whole = holders.with_held(&BTreeSet::from([id]));
                self.slide(&whole, 0.0, to[1] - from[1]);
            }
            let Some(card) = self.get_mut(group) else { continue };
            let room = card.y + card.h - foot(&old);
            if (0.0..=2.0 * GAP).contains(&room) {
                card.h = foot(&placed) + room - card.y;
            }
            closed = true;
        }
        closed
    }

    /// Lays every arrow between what it joins. One whose end is gone goes too.
    fn settle_arrows(&mut self) {
        let wires = self.wires();
        let places: BTreeMap<CardId, [f32; 4]> =
            self.cards.iter().filter_map(|c| Some((c.id, wires.of(c, Card::rect)?.bounds()))).collect();
        self.cards.retain_mut(|c| {
            let Kind::Arrow { from, to, .. } = c.kind else { return true };
            let Some(&[x, y, w, h]) = places.get(&c.id).filter(|_| from != to) else { return false };
            (c.x, c.y, c.w, c.h) = (x, y, w, h);
            true
        });
    }

    /// Whether `id` is an arrow that what it joined has gone from, which `tidy` takes away.
    pub fn adrift(&self, id: CardId) -> bool {
        self.get(id).is_some_and(|c| matches!(c.kind, Kind::Arrow { .. }) && self.wire(c, Card::rect).is_none())
    }

    /// Leaves every card with an id of its own, a place and a size that can be saved, and no more
    /// text than a card can hold. A board that is already so stays exactly as it is.
    pub fn tidy(&mut self) {
        self.cards.truncate(MAX_CARDS);
        let mut seen = BTreeSet::from([0]);
        for i in 0..self.cards.len() {
            if !seen.insert(self.cards[i].id) {
                self.cards[i].id = 0;
                self.cards[i].id = self.new_id();
                seen.insert(self.cards[i].id);
            }
        }
        self.last = self.cards.iter().map(|c| c.id).fold(self.last, CardId::max);
        for c in &mut self.cards {
            match &mut c.kind {
                Kind::Note { text, .. } | Kind::Text { text, .. } => cut(text, MAX_TEXT),
                Kind::Group { title: text }
                | Kind::Shape { text, .. }
                | Kind::Arrow { text, .. }
                | Kind::Drawing { title: text, .. } => cut(text, MAX_TITLE),
                Kind::Design { page, title, was } => {
                    cut(title, MAX_TITLE);
                    *page = page.take().filter(PageId::is_sound);
                    was.retain(PageId::is_sound);
                    let over = was.len().saturating_sub(MAX_WAS);
                    was.drain(..over);
                }
                Kind::Widget(w) => w.tidy(),
                Kind::File { .. } | Kind::Chat { .. } | Kind::Ink { .. } | Kind::Later(_) => {}
            }
            if !c.kind.takes_tone() && !matches!(c.kind, Kind::Later(_)) {
                c.tone = Tone::Plain;
            }
            if let Kind::Arrow { from, to, .. } = &mut c.kind {
                for end in [from, to] {
                    if let End::At(p) = end {
                        *p = p.map(|v| sound(v, 0.0, -REACH, REACH));
                    }
                }
                continue;
            }
            let [max_w, max_h] = c.kind.most();
            c.w = sound(c.w, NOTE_W, c.kind.least()[0], max_w);
            let min_h = super::cards::least_height(&c.kind, c.w);
            if let Some(h) = super::cards::natural_height(&c.kind, c.w) {
                c.h = h;
            }
            c.h = sound(c.h, min_h, min_h, max_h);
            c.x = sound(c.x, 0.0, -REACH, REACH - c.w);
            c.y = sound(c.y, 0.0, -REACH, REACH - c.h);
        }
        self.settle_arrows();
        self.stack();
        self.view = self
            .view
            .filter(|v| [v.scale, v.x, v.y].iter().all(|n| n.is_finite()) && v.scale > 0.0)
            .map(|v| View { x: v.x.clamp(-REACH, REACH), y: v.y.clamp(-REACH, REACH), ..v });
    }
}

/// Where the corner of each thing goes, from 0, in lines of as many as `how` has beside each other.
fn in_lines(rects: &[[f32; 4]], how: Lay) -> Vec<[f32; 2]> {
    let columns = match how.across.filter(|_| how.how == Layout::Grid) {
        Some(n) => n.clamp(1, rects.len()),
        None => columns(how.how, rects.iter().map(|&[_, _, w, h]| [w, h])),
    };
    let mut widths = vec![0.0f32; columns];
    for (i, r) in rects.iter().enumerate() {
        widths[i % columns] = widths[i % columns].max(r[2]);
    }
    let aside = |room: f32| match how.side {
        Side::Start => 0.0,
        Side::Middle => (room / 2.0).round(),
        Side::End => room,
    };
    let mut to = Vec::with_capacity(rects.len());
    let mut y = 0.0;
    for line in rects.chunks(columns) {
        let height = line.iter().map(|r| r[3]).fold(0.0, f32::max);
        let mut x = 0.0;
        for (r, width) in line.iter().zip(&widths) {
            to.push([x + aside(width - r[2]), y + aside(height - r[3])]);
            x += width + how.gap;
        }
        y += height + how.gap;
    }
    to
}

/// How many go in a line. A grid comes out about as wide against its height as a page is.
fn columns(how: Layout, sizes: impl ExactSizeIterator<Item = [f32; 2]> + Clone) -> usize {
    let count = sizes.len();
    let room = |side: usize| {
        let largest = sizes.clone().map(|size| size[side]).fold(0.0, f32::max) + GAP;
        (((2.0 * REACH + GAP) / largest) as usize).max(1)
    };
    let wanted = match how {
        Layout::Row => count,
        Layout::Column => 1,
        Layout::Grid | Layout::Kept | Layout::Flow => {
            let [w, h] = sizes.clone().fold([0.0, 0.0], |sum, size| [sum[0] + size[0] + GAP, sum[1] + size[1] + GAP]);
            (count as f32 * 1.6 * h / w).sqrt().round() as usize
        }
    };
    // No line, and no pile of lines, longer than the board reaches.
    wanted.max(count.div_ceil(room(1))).clamp(1, room(0).min(count).max(1))
}

/// What the arrows of a board join, looked up once for all of them: a full board has hundreds, and
/// they're followed on every frame.
pub struct Wires<'a> {
    cards: HashMap<CardId, &'a Card>,
    /// The arrows at each card.
    arrows: HashMap<CardId, Vec<&'a Card>>,
}

impl Wires<'_> {
    pub fn card(&self, id: CardId) -> Option<&Card> {
        self.cards.get(&id).copied()
    }

    /// Where an arrow runs, with every card where `of` says it is. One that leaves from where another
    /// arrives starts a little beside it, so neither looks as if it goes both ways.
    pub fn of(&self, card: &Card, of: impl Fn(&Card) -> [f32; 4]) -> Option<wire::Wire> {
        let own = self.alone(card, &of)?;
        let Kind::Arrow { from: End::Card(from), to: End::Card(to), heads, .. } = card.kind else { return Some(own) };
        let i = own.along();
        for (n, id) in [from, to].into_iter().enumerate().filter(|(n, _)| !heads.ends()[*n]) {
            let (here, there) = (own.0[3 * n], own.0[3 - 3 * n]);
            let (mut arrives, mut from_side) = (None, 0.0);
            for c in self.arrows.get(&id).into_iter().flatten() {
                let Kind::Arrow { from, to, heads, .. } = c.kind else { continue };
                for (m, _) in [from, to]
                    .into_iter()
                    .enumerate()
                    .filter(|(m, end)| c.id != card.id && end.card() == Some(id) && heads.ends()[*m])
                {
                    let Some(other) = self.alone(c, &of).map(|w| w.0) else { continue };
                    if (other[3 * m][0] - here[0]).hypot(other[3 * m][1] - here[1]) > 1.0 {
                        continue;
                    }
                    from_side += other[3 - 3 * m][i] - here[i];
                    arrives = arrives.max(Some(c.id));
                }
            }
            let Some(arrives) = arrives else { continue };
            // Away from what arrives, else towards where it goes, else each of two its own way.
            let away = [-from_side, there[i] - here[i]]
                .into_iter()
                .find(|by| by.abs() > 1.0)
                .unwrap_or(if card.id > arrives { 1.0 } else { -1.0 });
            let r = of(self.cards.get(&id)?);
            return Some(own.beside(n, away.signum() * BESIDE.min(r[i + 2] / 4.0)));
        }
        Some(own)
    }

    /// `c`, holding on to the points where its ends are now instead of to what `from` says.
    fn freed(&self, c: &Card, from: impl Fn(CardId) -> bool) -> Card {
        let mut c = c.clone();
        let ends = self.of(&c, Card::rect).map(|w| [w.0[0], w.0[3]]);
        if let (Kind::Arrow { from: first, to: last, .. }, Some(at)) = (&mut c.kind, ends) {
            for (end, at) in [first, last].into_iter().zip(at) {
                if end.card().is_some_and(&from) {
                    *end = End::At(at);
                }
            }
        }
        c
    }

    /// An arrow as if no other was near.
    fn alone(&self, card: &Card, of: &impl Fn(&Card) -> [f32; 4]) -> Option<wire::Wire> {
        let Kind::Arrow { from, to, .. } = card.kind else { return None };
        let find = |end: End| match end {
            End::At(p) => Some(wire::Hold::Point(p)),
            End::Card(id) => self.cards.get(&id).filter(|c| c.kind.takes_room()).map(|c| c.held_at(of(c))),
        };
        let (first, last) = (find(from)?, find(to)?);
        let own = wire::Wire::between(first, last);
        // Round two close cards it goes the way with the fewest others on it.
        let Some(other) = wire::Wire::other_way(first, last) else { return Some(own) };
        let over = |wire: &wire::Wire| {
            let points: Vec<_> = wire.points().collect();
            self.cards
                .values()
                .filter(|c| c.kind.takes_room() && !c.kind.is_group() && ![from, to].contains(&End::Card(c.id)))
                .filter(|c| wire::crosses(&points, of(c)))
                .count()
        };
        let here = over(&own);
        Some(if here > 0 && over(&other) < here { other } else { own })
    }
}

/// One change to a board's cards: the ones it touched, before and after.
#[derive(Clone, Debug, PartialEq)]
pub struct Step {
    pub by: Author,
    pub what: &'static str,
    order: [Vec<CardId>; 2],
    cards: [Vec<Card>; 2],
}

impl Step {
    /// What changed between two states of a board, or `None` when nothing did.
    pub fn between(before: Vec<Card>, after: &[Card], by: Author, what: &'static str) -> Option<Step> {
        if before == after {
            return None;
        }
        let order = [before.iter().map(|c| c.id).collect(), after.iter().map(|c| c.id).collect()];
        let new: BTreeMap<CardId, &Card> = after.iter().map(|c| (c.id, c)).collect();
        let old: BTreeMap<CardId, &Card> = before.iter().map(|c| (c.id, c)).collect();
        let now = after.iter().filter(|c| old.get(&c.id) != Some(c)).cloned().collect();
        let was = before.iter().filter(|c| new.get(&c.id) != Some(c)).cloned().collect();
        Some(Step { by, what, order, cards: [was, now] })
    }

    /// The ids of the cards this step added, changed or moved (not those it took away).
    pub fn touched(&self) -> impl Iterator<Item = CardId> + '_ {
        self.cards[1].iter().map(|c| c.id)
    }

    /// Whether what this step did was put `id` on the board, with the arrows to it. A group may
    /// have grown to hold it.
    pub fn made(&self, id: CardId) -> bool {
        let [was, now] = &self.cards;
        let joins = |c: &Card| matches!(c.kind, Kind::Arrow { from, to, .. } if [from, to].contains(&End::Card(id)));
        now.iter().any(|c| c.id == id)
            && was.iter().all(|c| c.kind.is_group() && now.iter().any(|n| n.id == c.id))
            && now.iter().all(|c| c.id == id || joins(c) || was.iter().any(|w| w.id == c.id))
    }

    /// Every card this step still remembers, before and after.
    pub fn remembered(&self) -> impl Iterator<Item = &Card> {
        self.cards.iter().flatten()
    }

    /// Makes the board what it was before this step or, with `redo`, after it. What the person
    /// has set on a widget since then stays: setting it is no step of its own.
    pub fn apply(&mut self, board: &mut Board, redo: bool) {
        let mut cards: BTreeMap<CardId, Card> =
            std::mem::take(&mut board.cards).into_iter().map(|c| (c.id, c)).collect();
        let [was, now] = &mut self.cards;
        let (leaving, back) = if redo { (was, now) } else { (now, was) };
        for c in leaving {
            let (Kind::Widget(then), Some(Kind::Widget(live))) = (&mut c.kind, cards.get(&c.id).map(|c| &c.kind))
            else {
                continue;
            };
            let mut since = live.clone();
            since.values.retain(|id, v| then.values.get(id) != Some(v));
            if since.values.is_empty() {
                continue;
            }
            if let Some(Kind::Widget(w)) = back.iter_mut().find(|b| b.id == c.id).map(|b| &mut b.kind) {
                w.values.retain(|id, _| !since.values.contains_key(id));
                w.keep(&since);
            }
            then.values.clone_from(&live.values);
        }
        for c in back.iter() {
            cards.insert(c.id, c.clone());
        }
        board.cards = self.order[usize::from(redo)].iter().filter_map(|id| cards.remove(id)).collect();
    }
}

/// A board's Undo and Redo.
#[derive(Debug, Default)]
pub struct History {
    undo: Vec<Step>,
    redo: Vec<Step>,
}

impl History {
    /// Remembers a change. Gives back the steps it lets go of, for the pictures only they held.
    pub fn push(&mut self, step: Step) -> Vec<Step> {
        let mut gone = std::mem::take(&mut self.redo);
        self.undo.push(step);
        if self.undo.len() > UNDO_STEPS {
            gone.push(self.undo.remove(0));
        }
        gone
    }

    pub fn can(&self, redo: bool) -> bool {
        !if redo { &self.redo } else { &self.undo }.is_empty()
    }

    /// The change Undo would take back.
    pub fn last(&self) -> Option<&Step> {
        self.undo.last()
    }

    pub fn take(&mut self, redo: bool) -> Option<Step> {
        if redo { &mut self.redo } else { &mut self.undo }.pop()
    }

    pub fn taken(&mut self, step: Step, redo: bool) {
        if redo { &mut self.undo } else { &mut self.redo }.push(step);
    }

    pub fn steps(&self) -> impl Iterator<Item = &Step> {
        self.undo.iter().chain(&self.redo)
    }

    /// How many steps can be taken back. The next change drops those that already were.
    pub fn done(&self) -> usize {
        self.undo.len()
    }
}

#[cfg(test)]
mod tests {
    use super::super::widget::Part;
    use super::*;
    use proptest::collection::vec;
    use proptest::prelude::*;
    use serde_json::json;

    fn checklist(items: &[&str]) -> Kind {
        let items = items.iter().map(|i| (*i).to_owned()).collect();
        Kind::Widget(Widget {
            title: "Launch".into(),
            parts: vec![Part::Checklist { id: "done".into(), items }],
            ..Widget::default()
        })
    }

    fn set(ids: &[CardId]) -> BTreeSet<CardId> {
        ids.iter().copied().collect()
    }

    fn put(b: &mut Board, kind: Kind, r: [f32; 4]) -> CardId {
        b.add(kind, r, Author::You).expect("there's room")
    }

    fn group_at(b: &mut Board, r: [f32; 4]) -> CardId {
        put(b, Kind::Group { title: "Group".into() }, r)
    }

    fn rect(b: &Board, id: CardId) -> [f32; 4] {
        b.get(id).expect("still there").rect()
    }

    /// Any number at all, most of them ones a board has.
    fn wild() -> impl Strategy<Value = f32> {
        prop_oneof![6 => -2_000.0f32..2_000.0, 1 => any::<f32>(), 1 => Just(f32::NAN), 1 => Just(f32::INFINITY), 1 => Just(f32::NEG_INFINITY)]
    }

    fn kind() -> impl Strategy<Value = Kind> {
        let file = |path: String| Attachment { name: path.clone(), path, image: None };
        prop_oneof![
            4 => ("\\PC{0,30}", vec("[a-z]{1,8}".prop_map(file), 0..3)).prop_map(|(text, files)| Kind::Note { text, files, context: Vec::new() }),
            1 => "[a-z/]{1,12}".prop_map(|path| Kind::File { path }),
            1 => any::<usize>().prop_map(|chat| Kind::Chat { chat }),
            3 => "\\PC{0,12}".prop_map(|title| Kind::Group { title }),
            1 => Just(checklist(&["Name", "Site"])),
        ]
    }

    fn author() -> impl Strategy<Value = Author> {
        prop_oneof![Just(Author::You), Just(Author::Agent)]
    }

    /// A board as a person leaves one, groups lying anywhere over each other.
    fn board() -> impl Strategy<Value = Board> {
        vec((kind(), -900.0f32..900.0, -900.0f32..900.0, 40.0f32..900.0, 40.0f32..900.0, author()), 0..16).prop_map(
            |cards| {
                let mut b = Board::default();
                for (kind, x, y, w, h, by) in cards {
                    b.add(kind, [snap(x), snap(y), snap(w), snap(h)], by);
                }
                b.tidy();
                b
            },
        )
    }

    #[derive(Clone, Debug)]
    enum Edit {
        Add(Kind, [f32; 2]),
        Remove(Vec<usize>),
        Move(usize, f32, f32),
        Raise(Vec<usize>),
        Write(usize, Kind),
        Arrange(Vec<usize>, Layout),
        Group(Vec<usize>),
        PutIn(usize, usize),
        Nothing,
    }

    fn edit() -> impl Strategy<Value = Edit> {
        let some = || vec(0usize..20, 0..5);
        prop_oneof![
            (kind(), -900.0f32..900.0, -900.0f32..900.0).prop_map(|(k, x, y)| Edit::Add(k, [x, y])),
            some().prop_map(Edit::Remove),
            (0usize..20, wild(), wild()).prop_map(|(i, x, y)| Edit::Move(i, x, y)),
            some().prop_map(Edit::Raise),
            (0usize..20, kind()).prop_map(|(i, k)| Edit::Write(i, k)),
            (some(), prop_oneof![Just(Layout::Row), Just(Layout::Column), Just(Layout::Grid)])
                .prop_map(|(i, how)| Edit::Arrange(i, how)),
            some().prop_map(Edit::Group),
            (0usize..20, 0usize..20).prop_map(|(a, b)| Edit::PutIn(a, b)),
            Just(Edit::Nothing),
        ]
    }

    fn change(b: &mut Board, edit: &Edit) {
        let id = |i: &usize| b.cards.get(*i).map_or(9_999, |c| c.id);
        let ids = |list: &[usize]| list.iter().map(id).collect::<Vec<_>>();
        match edit {
            Edit::Add(kind, near) => {
                let at = b.free_spot([240.0, 80.0], *near, None);
                b.add(kind.clone(), [at[0], at[1], 240.0, 80.0], Author::Agent);
            }
            Edit::Remove(list) => {
                let ids = ids(list).into_iter().collect();
                b.remove(&ids);
            }
            Edit::Move(i, x, y) => {
                let ids = set(&[id(i)]);
                b.shift(&ids, *x, *y);
            }
            Edit::Raise(list) => {
                let ids = ids(list).into_iter().collect();
                b.raise(&ids);
            }
            Edit::Write(i, kind) => {
                let id = id(i);
                if let Some(c) = b.get_mut(id) {
                    c.kind = kind.clone();
                }
            }
            Edit::Arrange(list, how) => {
                let ids = ids(list);
                b.arrange(&ids, *how, None);
            }
            Edit::Group(list) => {
                let ids = ids(list).into_iter().collect();
                b.group("New".into(), &ids, Author::You);
            }
            Edit::PutIn(card, group) => {
                let (card, group) = (id(card), id(group));
                b.put_in(card, group, None);
            }
            Edit::Nothing => {}
        }
        b.tidy();
    }

    proptest! {
        #![proptest_config(ProptestConfig::with_cases(128))]

        #[test]
        fn tidy_makes_any_board_sound_once_and_it_saves_as_it_is(
            cards in vec((prop_oneof![0u32..6, Just(CardId::MAX), any::<u32>()], wild(), wild(), wild(), wild(), author(), kind()), 0..12),
            last in any::<u32>(), view in proptest::option::of((wild(), wild(), wild())), open in any::<bool>(),
        ) {
            let cards: Vec<Card> = cards.into_iter().map(|(id, x, y, w, h, by, kind)| Card { id, x, y, w, h, by, tone: Tone::Plain, kind }).collect();
            let kinds = cards.len();
            let mut b = Board { open, last, cards, view: view.map(|(scale, x, y)| View { scale, x, y }) };
            b.tidy();
            prop_assert_eq!(b.cards.len(), kinds, "no card is lost");
            let ids: BTreeSet<CardId> = b.cards.iter().map(|c| c.id).collect();
            prop_assert!(ids.len() == kinds && !ids.contains(&0));
            for c in &b.cards {
                prop_assert!(c.rect().iter().all(|v| v.is_finite()) && c.w >= MIN_W && c.h >= MIN_H, "{:?}", c);
                prop_assert!(c.x >= -REACH && c.y >= -REACH && c.x + c.w <= REACH + 0.01 && c.y + c.h <= REACH + 0.01, "{:?}", c);
                prop_assert!(c.kind.is_group() || (c.w <= MAX_W && c.h <= MAX_H));
            }
            let first_card = b.cards.iter().take_while(|c| c.kind.is_group()).count();
            prop_assert!(b.cards[first_card..].iter().all(|c| !c.kind.is_group()), "groups lie under the cards");
            let mut again = b.clone();
            again.tidy();
            prop_assert_eq!(&again, &b);
            let saved: Board = serde_json::from_str(&serde_json::to_string(&b).unwrap()).unwrap();
            prop_assert_eq!(saved, b);
        }

        #[test]
        fn a_free_spot_is_clear_and_none_is_nearer(b in board(), w in 40.0f32..500.0, h in 40.0f32..400.0, near in [-600.0f32..600.0, -600.0f32..600.0]) {
            let clear = |x: f32, y: f32| !b.cards.iter().any(|c| overlaps(spaced(c.rect()), [x, y, w, h]));
            let [x, y] = b.free_spot([w, h], near, None);
            prop_assert!(clear(x, y), "{} {}", x, y);
            prop_assert_eq!([snap(x), snap(y)], [x, y]);
            let from = [snap(near[0] - w / 2.0), snap(near[1] - h / 2.0)];
            let far = (x - from[0]).hypot(y - from[1]);
            let steps = (far / GRID) as i32;
            for i in -steps..=steps {
                for j in -steps..=steps {
                    let (dx, dy) = (i as f32 * GRID, j as f32 * GRID);
                    prop_assert!(dx.hypot(dy) >= far - 0.01 || !clear(from[0] + dx, from[1] + dy), "{} {} is nearer than {} {}", from[0] + dx, from[1] + dy, x, y);
                }
            }
        }

        #[test]
        fn groups_never_hold_each_other_in_a_ring(b in board()) {
            let holders = b.holders();
            for c in &b.cards {
                prop_assert!(!holders.above(c.id).take(b.cards.len() + 1).any(|g| g == c.id));
                prop_assert_eq!(b.group_of(c.id), holders.0.get(&c.id).copied());
            }
            let held: usize = b.cards.iter().map(|c| b.held_by(c.id).len()).sum();
            prop_assert_eq!(held, holders.0.len(), "every card is held once at most");
        }

        #[test]
        fn every_arrow_is_in_the_smallest_group_around_both_its_ends(
            b in board(),
            ends in vec((0usize..20, 0usize..20, -900.0f32..900.0, -900.0f32..900.0), 0..8),
        ) {
            let mut b = b;
            put(&mut b, Kind::Ink { path: "M0 0L40 40".into() }, [0.0, 0.0, 40.0, 40.0]);
            let ids: Vec<CardId> = b.cards.iter().map(|c| c.id).collect();
            for (from, to, x, y) in ends {
                let end = |n: usize| ids.get(n).map_or(End::At([x, y]), |&id| End::Card(id));
                let kind = Kind::Arrow { from: end(from), to: end(to), text: String::new(), heads: Heads::End };
                put(&mut b, kind, [0.0; 4]);
            }
            let held = b.held();
            for c in &b.cards {
                prop_assert_eq!(b.group_of(c.id), held.get(&c.id).copied(), "{:?}", c);
            }
        }

        #[test]
        fn moving_keeps_everything_in_step_even_at_the_edge(b in board(), pick in 0usize..16, dx in wild(), dy in wild()) {
            let Some(id) = b.cards.get(pick).map(|c| c.id) else { return Ok(()) };
            let moving = b.with_held(&set(&[id]));
            let mut after = b.clone();
            after.shift(&set(&[id]), dx, dy);
            let by = [rect(&after, id)[0] - rect(&b, id)[0], rect(&after, id)[1] - rect(&b, id)[1]];
            for c in &b.cards {
                let now = rect(&after, c.id);
                let gone = if moving.contains(&c.id) { by } else { [0.0; 2] };
                prop_assert!((now[0] - c.x - gone[0]).abs() < 0.02 && (now[1] - c.y - gone[1]).abs() < 0.02);
                prop_assert!(now[0] >= -REACH - 0.02 && now[0] + now[2] <= REACH + 0.02);
            }
        }

        #[test]
        fn arranged_cards_keep_their_order_and_never_touch(b in board(), picks in vec(0usize..18, 0..12), how in prop_oneof![Just(Layout::Row), Just(Layout::Column), Just(Layout::Grid)]) {
            let ids: Vec<CardId> = picks.iter().map(|&i| b.cards.get(i).map_or(9_999, |c| c.id)).collect();
            let holders = b.holders();
            let listed: BTreeSet<CardId> = ids.iter().copied().collect();
            let mut seen = BTreeSet::new();
            let tops: Vec<CardId> = ids.iter().copied().filter(|&id| b.get(id).is_some() && seen.insert(id) && !holders.above(id).any(|g| listed.contains(&g))).collect();
            let mut after = b.clone();
            after.arrange(&ids, how, Some([40.0, 24.0]));
            if let Some(first) = tops.first() { prop_assert_eq!(rect(&after, *first)[..2].to_vec(), vec![40.0, 24.0]); }
            for (i, &a) in tops.iter().enumerate() {
                for &c in &tops[i + 1..] {
                    let (a, c) = (rect(&after, a), rect(&after, c));
                    prop_assert!(!overlaps(a, c), "{:?} {:?}", a, c);
                    prop_assert!(c[1] >= a[1] + a[3] || c[0] >= a[0] + a[2], "later ones come after or below");
                }
            }
            let moved = b.with_held(&tops.iter().copied().collect());
            for c in b.cards.iter().filter(|c| !moved.contains(&c.id)) { prop_assert_eq!(after.get(c.id), Some(c), "the rest stays"); }
        }

        #[test]
        fn what_was_clear_of_a_note_stays_clear_when_it_grows(b in board(), pick in 0usize..18, lines in 2usize..40) {
            let mut b = b;
            b.tidy();
            let was = b.clone();
            let holders = was.holders();
            let Some(id) = b.cards.get(pick).map(|c| c.id) else { return Ok(()) };
            let Some(Kind::Note { text, .. }) = b.get_mut(id).map(|c| &mut c.kind) else { return Ok(()) };
            text.push_str(&"\nmore".repeat(lines));
            b.tidy();
            b.make_room(&was.cards);
            let solid: Vec<CardId> = was.cards.iter().filter(|c| c.kind.takes_room()).map(|c| c.id).collect();
            for (n, &a) in solid.iter().enumerate() {
                for &c in solid[n + 1..].iter().filter(|c| holders.0.get(c) == holders.0.get(&a)) {
                    prop_assert!(overlaps(rect(&was, a), rect(&was, c)) || !overlaps(rect(&b, a), rect(&b, c)), "{a} and {c}");
                }
            }
        }

        #[test]
        fn a_group_grows_for_what_its_given_and_over_nothing_else(sizes in vec((0usize..4, 40.0f32..300.0), 1..14), near in [-300.0f32..300.0, -300.0f32..300.0]) {
            let mut b = Board::default();
            let mut groups = Vec::new();
            for (n, (into, h)) in sizes.into_iter().enumerate() {
                let kind = if n % 4 == 0 { Kind::Group { title: "G".into() } } else { Kind::File { path: "a".into() } };
                let size = [272.0, snap(h).max(64.0)];
                let at = b.free_spot(size, near, None);
                let id = put(&mut b, kind.clone(), [at[0], at[1], size[0], size[1]]);
                b.tidy();
                let before = b.holders().0;
                if let Some(&group) = groups.get(into) {
                    prop_assert!(b.put_in(id, group, None));
                    b.tidy();
                    let mut expected = before;
                    expected.insert(id, group);
                    prop_assert_eq!(b.holders().0, expected, "only the one card changed hands");
                }
                if kind.is_group() { groups.push(id); }
                let holders = b.holders();
                for a in &b.cards {
                    for c in b.cards.iter().filter(|c| c.id > a.id) {
                        let nested = holders.above(a.id).any(|g| g == c.id) || holders.above(c.id).any(|g| g == a.id);
                        prop_assert!(nested || !overlaps(a.rect(), c.rect()), "{:?} is over {:?}", a, c);
                    }
                }
            }
        }

        #[test]
        fn undo_and_redo_go_back_and_forth_exactly(start in board(), edits in vec(edit(), 1..14), walk in vec(any::<bool>(), 0..40)) {
            let mut b = start.clone();
            let mut history = History::default();
            let mut states = vec![b.cards.clone()];
            for e in &edits {
                let before = b.cards.clone();
                change(&mut b, e);
                if let Some(step) = Step::between(before, &b.cards, Author::You, "Change") {
                    prop_assert!(history.push(step).is_empty());
                    states.push(b.cards.clone());
                }
            }
            let mut at = states.len() - 1;
            let steps = walk.into_iter().chain(std::iter::repeat_n(false, 20)).chain(std::iter::repeat_n(true, 20));
            for redo in steps {
                let Some(mut step) = history.take(redo) else {
                    prop_assert_eq!(at, if redo { states.len() - 1 } else { 0 });
                    continue;
                };
                step.apply(&mut b, redo);
                b.tidy();
                history.taken(step, redo);
                at = if redo { at + 1 } else { at - 1 };
                prop_assert_eq!(&b.cards, &states[at]);
            }
            prop_assert_eq!(at, states.len() - 1);
        }
    }

    #[test]
    fn a_full_board_still_finds_room_at_once() {
        let mut b = Board::default();
        for n in 0..MAX_CARDS {
            let size = [120.0 + (n % 7) as f32 * 40.0, 40.0 + (n % 5) as f32 * 36.0];
            let [x, y] = b.free_spot(size, [0.0, 0.0], None);
            put(&mut b, Kind::File { path: "a".into() }, [x, y, size[0], size[1]]);
        }
        for (i, a) in b.cards.iter().enumerate() {
            assert!(!b.cards[i + 1..].iter().any(|c| overlaps(a.rect(), c.rect())));
        }
        assert_eq!(b.add(Kind::note("one more"), [0.0; 4], Author::You), None, "full");
        assert_eq!(b.group("All".into(), &b.cards.iter().map(|c| c.id).collect(), Author::You), None);
        assert_eq!(b.cards.len(), MAX_CARDS);
    }

    #[test]
    fn a_spot_at_the_edge_stays_within_reach_and_a_covered_board_says_where_it_was_asked() {
        let b = Board::default();
        assert_eq!(b.free_spot([240.0, 80.0], [f32::NAN, f32::INFINITY], None), [-120.0, -40.0]);
        assert_eq!(b.free_spot([240.0, 80.0], [1e9, -1e9], None), [REACH - 240.0, -REACH]);
        let mut b = Board::default();
        group_at(&mut b, [-REACH, -REACH, 2.0 * REACH, 2.0 * REACH]);
        b.tidy();
        assert_eq!(b.free_spot([240.0, 80.0], [120.0, 40.0], None), [0.0, 0.0]);
    }

    #[test]
    fn room_in_a_nested_group_is_not_hidden_by_the_groups_around_it() {
        let mut b = Board::default();
        let outer = group_at(&mut b, [0.0, 0.0, 1_000.0, 800.0]);
        let inner = group_at(&mut b, [104.0, 104.0, 400.0, 400.0]);
        assert_eq!(b.free_spot([240.0, 80.0], [304.0, 304.0], Some(inner)), [184.0, 264.0]);
        let [x, y] = b.free_spot([240.0, 80.0], [304.0, 304.0], None);
        assert!(!overlaps(rect(&b, outer), [x, y, 240.0, 80.0]));
    }

    #[test]
    fn identical_groups_nest_by_age_and_move_together_once() {
        let mut b = Board::default();
        let ids: Vec<CardId> = (0..3).map(|_| group_at(&mut b, [0.0, 0.0, 400.0, 400.0])).collect();
        let note = put(&mut b, Kind::note("in"), [100.0, 100.0, 240.0, 40.0]);
        assert_eq!(b.group_of(note), Some(ids[0]));
        assert_eq!(b.held_by(ids[0]), [note]);
        assert_eq!((b.group_of(ids[0]), b.group_of(ids[1]), b.group_of(ids[2])), (Some(ids[1]), Some(ids[2]), None));
        b.shift(&set(&ids), 80.0, 0.0);
        assert!(
            b.cards.iter().all(|c| c.x == if c.id == note { 180.0 } else { 80.0 }),
            "moved once, not once for each group"
        );
        // The smallest lies on top, where it can be reached.
        assert_eq!(b.cards.iter().map(|c| c.id).collect::<Vec<_>>(), [ids[2], ids[1], ids[0], note]);
    }

    #[test]
    fn a_groups_cards_follow_it_through_an_arrangement_with_the_rest() {
        let mut b = Board::default();
        let group = group_at(&mut b, [0.0, 0.0, 300.0, 300.0]);
        let note = put(&mut b, Kind::note("in"), [16.0, 40.0, 240.0, 40.0]);
        let loose = put(&mut b, Kind::note("loose"), [40.0, 900.0, 240.0, 40.0]);
        b.arrange(&[loose, group, note, note, 77], Layout::Row, Some([0.0, 0.0]));
        assert_eq!(rect(&b, loose)[..2], [0.0, 0.0]);
        assert_eq!(rect(&b, group)[..2], [256.0, 0.0]);
        assert_eq!(rect(&b, note)[..2], [272.0, 40.0], "it goes with its group");
        let before = b.clone();
        b.arrange(&[], Layout::Grid, None);
        b.arrange(&[77], Layout::Grid, Some([0.0, 0.0]));
        b.arrange(&[loose], Layout::Grid, Some([f32::NAN, f32::NAN]));
        assert_eq!(b, before);
    }

    #[test]
    fn arranging_where_they_are_keeps_a_group_and_clears_the_rest() {
        let mut b = Board::default();
        let group = group_at(&mut b, [0.0, 0.0, 272.0, 400.0]);
        let ids: Vec<CardId> = (0..4)
            .map(|n| put(&mut b, Kind::File { path: "a".into() }, [16.0, 40.0 + 56.0 * n as f32, 240.0, 40.0]))
            .collect();
        let beside = put(&mut b, Kind::note("beside"), [288.0, 0.0, 240.0, 40.0]);
        b.tidy();
        b.arrange(&ids, Layout::Row, None);
        b.tidy();
        assert_eq!(b.held_by(group), ids, "the group grew with its row");
        assert!(!overlaps(rect(&b, group), rect(&b, beside)), "and got out of the way of its neighbour");
        // Loose cards that would land on another find the nearest room instead.
        let mut b = Board::default();
        let a = put(&mut b, Kind::note("a"), [0.0, 0.0, 240.0, 40.0]);
        let between = put(&mut b, Kind::note("between"), [256.0, 0.0, 240.0, 40.0]);
        let c = put(&mut b, Kind::note("c"), [512.0, 0.0, 240.0, 40.0]);
        b.arrange(&[a, c], Layout::Row, None);
        assert_eq!(rect(&b, between), [256.0, 0.0, 240.0, 40.0]);
        assert!([a, c].iter().all(|&id| !overlaps(rect(&b, id), rect(&b, between))));
        assert_eq!(rect(&b, c)[0] - rect(&b, a)[0], 256.0);
    }

    #[test]
    fn a_note_that_grows_moves_what_is_under_it_and_stretches_its_group() {
        let mut b = Board::default();
        let note = |n: usize| Kind::note(vec!["A line."; n].join("\n"));
        let group = group_at(&mut b, [0.0, 0.0, 272.0, 220.0]);
        let first = put(&mut b, note(1), [16.0, 40.0, 240.0, 0.0]);
        b.tidy();
        let short = rect(&b, first)[3];
        let second = put(&mut b, note(1), [16.0, 40.0 + short + GAP, 240.0, 0.0]);
        let third = put(&mut b, note(1), [16.0, 40.0 + 2.0 * (short + GAP), 240.0, 0.0]);
        let below = put(&mut b, note(1), [0.0, 236.0, 240.0, 0.0]);
        let beside = put(&mut b, note(1), [300.0, 60.0, 240.0, 0.0]);
        let far = put(&mut b, note(1), [0.0, 2_000.0, 240.0, 0.0]);
        b.tidy();
        let was = b.clone();
        b.get_mut(first).unwrap().kind = note(20);
        b.tidy();
        assert!(b.make_room(&was.cards));
        b.tidy();
        let more = rect(&b, first)[3] - short;
        for id in [second, third] {
            assert_eq!(rect(&b, id)[1], rect(&was, id)[1] + more, "down by as much as it grew");
        }
        assert_eq!(b.held_by(group), [first, second, third], "still in their group");
        let [_, _, w, h] = rect(&b, group);
        assert_eq!((w, 0.0 + h), (272.0, rect(&b, third)[1] + short + GAP), "which goes round them");
        assert_eq!(rect(&b, below)[1], h + GAP, "and what's under the group makes way too");
        for id in [beside, far] {
            assert_eq!(rect(&b, id), rect(&was, id), "nothing else moves");
        }
        let done = b.clone();
        assert!(!b.make_room(&done.cards) && b == done);
        // Put over another on purpose, it stays where it was put.
        let over = [40.0, rect(&b, first)[1] + 8.0, 200.0, 0.0];
        let on_it = put(&mut b, note(1), over);
        b.tidy();
        let was = b.clone();
        b.get_mut(first).unwrap().kind = note(24);
        b.tidy();
        b.make_room(&was.cards);
        assert_eq!(rect(&b, on_it), rect(&was, on_it));
    }

    #[test]
    fn what_goes_from_a_group_leaves_no_hole_in_it() {
        let mut b = Board::default();
        let group = group_at(&mut b, [0.0, 0.0, 272.0, 40.0 + 3.0 * 56.0]);
        let [one, two, three] =
            [0.0, 1.0, 2.0].map(|n| put(&mut b, Kind::note("One"), [16.0, 40.0 + 56.0 * n, 240.0, 40.0]));
        let outside = put(&mut b, Kind::note("Under it"), [16.0, 400.0, 240.0, 40.0]);
        let before = b.clone();
        b.remove(&set(&[two]));
        b.close_up(&before);
        assert_eq!((rect(&b, one)[1], rect(&b, three)[1], rect(&b, group)[3]), (40.0, 96.0, 40.0 + 2.0 * 56.0));
        assert_eq!(rect(&b, outside), rect(&before, outside));
        // The first one's place is taken by the next.
        let before = b.clone();
        b.remove(&set(&[one]));
        b.close_up(&before);
        assert_eq!((rect(&b, three)[1], rect(&b, group)[3]), (40.0, 40.0 + 56.0));
        // Empty it keeps its size, and so does one with room to spare.
        let before = b.clone();
        b.remove(&set(&[three]));
        b.close_up(&before);
        assert_eq!(rect(&b, group), rect(&before, group));
        let mut b = Board::default();
        let wide = group_at(&mut b, [0.0, 0.0, 600.0, 600.0]);
        let ids = [0.0, 1.0].map(|n| put(&mut b, Kind::note("One"), [16.0 + 256.0 * n, 40.0, 240.0, 40.0]));
        let before = b.clone();
        b.remove(&set(&ids[..1]));
        b.close_up(&before);
        assert_eq!(
            (rect(&b, wide), rect(&b, ids[1])),
            (rect(&before, wide), rect(&before, ids[1])),
            "what stood beside it stays"
        );
    }

    #[test]
    fn arranging_a_group_fits_it_to_what_it_holds_in_reading_order() {
        let mut b = Board::default();
        let group = group_at(&mut b, [0.0, 0.0, 900.0, 700.0]);
        let file = || Kind::File { path: "a".into() };
        let second = put(&mut b, file(), [400.0, 60.0, 240.0, 40.0]);
        let first = put(&mut b, file(), [30.0, 56.0, 240.0, 40.0]);
        let third = put(&mut b, file(), [30.0, 500.0, 240.0, 40.0]);
        assert!(b.arrange_in(group, Layout::Column));
        assert_eq!(rect(&b, group), [0.0, 0.0, 272.0, 40.0 + 3.0 * 40.0 + 2.0 * GAP + GAP]);
        assert_eq!([first, second, third].map(|id| rect(&b, id)[1]), [40.0, 96.0, 152.0]);
        assert!(b.clashes(&set(&[group, first])).is_empty());
        let over = put(&mut b, file(), [40.0, 40.0, 240.0, 40.0]);
        assert_eq!(b.clashes(&set(&[over])), [[first, over]]);
        assert!(b.clashes(&set(&[third])).is_empty());
        let empty = group_at(&mut b, [2_000.0, 0.0, 300.0, 300.0]);
        assert!(
            !b.arrange_in(empty, Layout::Row) && !b.arrange_in(99, Layout::Row) && !b.arrange_in(first, Layout::Row)
        );
        assert_eq!(rect(&b, empty), [2_000.0, 0.0, 300.0, 300.0]);
    }

    #[test]
    fn more_than_the_board_can_reach_wraps() {
        let mut b = Board::default();
        let ids: Vec<CardId> =
            (0..MAX_CARDS).map(|_| put(&mut b, Kind::File { path: "a".into() }, [0.0, 0.0, MAX_W, MAX_H])).collect();
        for how in [Layout::Row, Layout::Column, Layout::Grid] {
            b.arrange(&ids, how, Some([REACH, REACH]));
            let laid = b.clone();
            b.tidy();
            assert_eq!(b, laid, "{how:?} stays within reach");
            assert!(!overlaps(rect(&b, ids[0]), rect(&b, ids[1])));
        }
    }

    #[test]
    fn a_group_can_hold_cards_however_far_apart_and_one_in_a_group_stays_in_it() {
        let mut b = Board::default();
        assert_eq!(b.group("None".into(), &set(&[5]), Author::You), None, "nothing to hold");
        let near = put(&mut b, Kind::note("near"), [0.0, 0.0, 240.0, 40.0]);
        let far = put(&mut b, Kind::note("far"), [20_000.0, 9_000.0, 240.0, 40.0]);
        b.tidy();
        let all = b.group("All".into(), &set(&[near, far]), Author::You).unwrap();
        b.tidy();
        assert_eq!(b.held_by(all), [near, far]);
        // A group just as large as what it holds makes room for one around the same cards.
        let inner = b.group("Same".into(), &set(&[near, far]), Author::Agent).unwrap();
        b.tidy();
        assert_eq!((b.held_by(inner), b.held_by(all)), (vec![near, far], vec![inner]));
        assert!(
            !b.put_in(all, inner, None)
                && !b.put_in(all, all, None)
                && !b.put_in(near, far, None)
                && !b.put_in(99, all, None)
        );
    }

    #[test]
    fn a_group_around_some_things_leaves_what_lies_between_them_out() {
        let mut b = Board::default();
        let row: Vec<CardId> =
            (0..3).map(|n| put(&mut b, Kind::note("n"), [n as f32 * 300.0, 0.0, 240.0, 40.0])).collect();
        let ink = put(&mut b, Kind::Ink { path: "M0 0L40 40".into() }, [20.0, 60.0, 40.0, 40.0]);
        b.tidy();
        let between = rect(&b, row[1]);
        let g = b.group("Ends".into(), &set(&[row[0], row[2]]), Author::You).unwrap();
        b.tidy();
        assert_eq!((b.held_by(g), rect(&b, row[1])), (vec![row[0], row[2]], between));
        assert!(b.clashes(&set(&[g])).is_empty());
        b.remove(&set(&[g]));
        for (id, x) in [(row[0], 0.0), (row[2], 600.0)] {
            let c = b.get_mut(id).unwrap();
            (c.x, c.y) = (x, 0.0);
        }
        // What was drawn on them keeps its place to them.
        let g = b.group("Ends".into(), &set(&[row[0], row[2], ink]), Author::You).unwrap();
        b.tidy();
        let [a, c, line] = [row[0], row[2], ink].map(|id| rect(&b, id));
        assert_eq!(
            (set(&b.held_by(g)), [c[0] - a[0], c[1] - a[1], line[0] - a[0], line[1] - a[1]]),
            (set(&[row[0], row[2], ink]), [600.0, 0.0, 20.0, 60.0])
        );
        // With nothing between them they stay where they are.
        let (x, y) = (
            put(&mut b, Kind::note("x"), [5_000.0, 0.0, 240.0, 40.0]),
            put(&mut b, Kind::note("y"), [5_300.0, 0.0, 240.0, 40.0]),
        );
        b.group(String::new(), &set(&[x, y]), Author::You).unwrap();
        assert_eq!([rect(&b, x), rect(&b, y)], [[5_000.0, 0.0, 240.0, 40.0], [5_300.0, 0.0, 240.0, 40.0]]);
    }

    #[test]
    fn an_arrow_leaves_beside_one_that_arrives() {
        let mut b = Board::default();
        let [one, two, three, below] = [[0.0, 0.0], [400.0, 0.0], [800.0, 0.0], [400.0, 400.0]]
            .map(|[x, y]| put(&mut b, Kind::note("n"), [x, y, 240.0, 44.0]));
        let mut join = |from, to| {
            put(
                &mut b,
                Kind::Arrow { from: End::Card(from), to: End::Card(to), text: String::new(), heads: Heads::End },
                [0.0; 4],
            )
        };
        let [there, back, on, out, up, down] =
            [join(one, two), join(two, one), join(two, three), join(one, below), join(below, two), join(three, below)];
        let runs = |b: &Board, id| b.wire(b.get(id).unwrap(), Card::rect).unwrap().0;
        // There and back are two level lines.
        let [there, back] = [there, back].map(|id| {
            let [a, .., d] = runs(&b, id);
            assert_eq!(a[1], d[1]);
            a[1]
        });
        assert_eq!((there - back).abs(), 2.0 * BESIDE);
        // What nothing meets stays in the middle, and so do those that arrive at one place.
        assert_eq!((runs(&b, on)[0][1], runs(&b, out)[0][0]), (22.0, 120.0));
        assert_eq!([out, down].map(|id| runs(&b, id)[3][0]), [520.0; 2]);
        assert_eq!([0, 3].map(|n| (runs(&b, up)[n][0] - 520.0).abs()), [BESIDE; 2]);
    }

    #[test]
    fn an_arrow_round_two_close_cards_keeps_off_the_ones_beside_them() {
        for (beside, x) in [("right", 260.0), ("left", -260.0)] {
            let mut b = Board::default();
            let [one, two, _] =
                [[0.0, 0.0], [0.0, 60.0], [x, 0.0]].map(|[x, y]| put(&mut b, Kind::note("n"), [x, y, 240.0, 50.0]));
            put(&mut b, Kind::note("n"), [x, 60.0, 240.0, 50.0]);
            let arrow = put(
                &mut b,
                Kind::Arrow { from: End::Card(one), to: End::Card(two), text: String::new(), heads: Heads::End },
                [0.0; 4],
            );
            let points: Vec<_> = b.wire(b.get(arrow).unwrap(), Card::rect).unwrap().points().collect();
            for c in b.cards.iter().filter(|c| c.kind.takes_room()) {
                assert!(!wire::crosses(&points, c.rect()), "with cards on the {beside}: over {:?}", c.rect());
            }
        }
    }

    #[test]
    fn a_group_taken_apart_leaves_its_arrows_where_they_were() {
        let mut b = Board::default();
        let g = group_at(&mut b, [0.0, 0.0, 400.0, 200.0]);
        let note = put(&mut b, Kind::note("n"), [800.0, 80.0, 240.0, 40.0]);
        let arrow = put(
            &mut b,
            Kind::Arrow { from: End::Card(g), to: End::Card(note), text: String::new(), heads: Heads::End },
            [0.0; 4],
        );
        b.tidy();
        let ran = b.wire(b.get(arrow).unwrap(), Card::rect).unwrap().0;
        b.ungroup(&set(&[g]));
        b.tidy();
        let Kind::Arrow { from: End::At(at), to: End::Card(to), .. } = b.get(arrow).expect("still there").kind else {
            panic!("a point and a card")
        };
        assert_eq!((at, to), (ran[0], note));
    }

    #[test]
    fn what_a_drag_lands_in_is_the_smallest_group_there_that_stays() {
        let mut b = Board::default();
        let outer = group_at(&mut b, [0.0, 0.0, 1_000.0, 1_000.0]);
        let inner = group_at(&mut b, [100.0, 100.0, 400.0, 400.0]);
        let note = put(&mut b, Kind::note("n"), [2_000.0, 0.0, 240.0, 40.0]);
        assert_eq!(b.landing(&set(&[note]), [0.0, 0.0]), set(&[]));
        assert_eq!(b.landing(&set(&[note]), [-1_800.0, 200.0]), set(&[inner]));
        assert_eq!(b.landing(&set(&[note]), [-1_300.0, 800.0]), set(&[outer]));
        assert_eq!(b.landing(&set(&[inner]), [100.0, 100.0]), set(&[outer]), "never in itself");
        assert_eq!(b.landing(&set(&[outer, inner]), [50.0, 0.0]), set(&[]), "what goes along isn't landed in");
        assert_eq!(b.tops(&set(&[outer, inner, note])), set(&[outer, note]));
    }

    #[test]
    fn ids_go_on_after_the_last_number_there_is() {
        let mut b = Board { last: CardId::MAX, ..Board::default() };
        assert_eq!(b.add(Kind::note("a"), [0.0; 4], Author::You), Some(1));
        b.tidy();
        assert_eq!(b.add(Kind::note("b"), [0.0; 4], Author::You), Some(2));
        let mut b = Board::default();
        let first = put(&mut b, Kind::note("a"), [0.0; 4]);
        b.remove(&set(&[first]));
        assert_eq!(b.add(Kind::note("b"), [0.0; 4], Author::You), Some(2), "a removed card's id isn't given out again");
    }

    #[test]
    fn long_words_are_cut_between_characters() {
        for (word, max) in [("é", 3), ("🎈", 3), ("e\u{301}", 3), ("ab", 9), ("", 0)] {
            let mut text = word.repeat(4);
            cut(&mut text, max);
            assert_eq!(text, word.repeat(4).chars().take(max).collect::<String>());
        }
        let mut b = Board::default();
        put(&mut b, Kind::note("雪".repeat(MAX_TEXT + 5)), [0.0, 0.0, 240.0, 40.0]);
        put(&mut b, Kind::Group { title: "雪".repeat(MAX_TITLE + 5) }, [0.0, 0.0, 240.0, 40.0]);
        b.tidy();
        let lengths: Vec<usize> = b
            .cards
            .iter()
            .map(|c| match &c.kind {
                Kind::Note { text, .. } => text.chars().count(),
                Kind::Group { title } => title.chars().count(),
                _ => 0,
            })
            .collect();
        assert_eq!(lengths, [MAX_TITLE, MAX_TEXT]);
    }

    #[test]
    fn undo_keeps_what_was_set_on_a_widget_since() {
        let ticked = |b: &Board, item: usize| match &b.cards[0].kind {
            Kind::Widget(w) => w.ticked("done", item),
            _ => false,
        };
        let tick = |b: &mut Board, item: usize| {
            if let Kind::Widget(w) = &mut b.cards[0].kind {
                w.tick("done", item, true);
            }
        };
        let mut b = Board::default();
        let mut steps = Vec::new();
        let mut step = |b: &mut Board, edit: &dyn Fn(&mut Board)| {
            let before = b.cards.clone();
            edit(b);
            b.tidy();
            steps.push(Step::between(before, &b.cards, Author::Agent, "Change").unwrap());
        };
        step(&mut b, &|b| {
            put(b, checklist(&["Name", "Site", "Post"]), [0.0, 0.0, 240.0, 40.0]);
        });
        tick(&mut b, 0);
        step(&mut b, &|b| b.cards[0].x = 80.0);
        tick(&mut b, 2);
        // Another list in its place, which the person goes on to tick.
        step(&mut b, &|b| {
            let Kind::Widget(old) = b.cards[0].kind.clone() else { unreachable!() };
            b.cards[0].kind = checklist(&["Post", "Site"]);
            if let Kind::Widget(w) = &mut b.cards[0].kind {
                w.keep(&old);
            }
        });
        assert!(ticked(&b, 0) && !ticked(&b, 1));
        tick(&mut b, 1);
        for s in steps.iter_mut().rev() {
            s.apply(&mut b, false);
            b.tidy();
            if !b.cards.is_empty() {
                assert!(ticked(&b, 1) && ticked(&b, 2), "ticks follow their words");
            }
        }
        assert!(b.cards.is_empty());
        for s in &mut steps {
            s.apply(&mut b, true);
            b.tidy();
            assert!(ticked(&b, 1), "and come back with it");
        }
        assert_eq!(b.cards[0].x, 80.0);
    }

    #[test]
    fn history_keeps_the_last_changes_and_hands_back_the_rest() {
        let mut b = Board::default();
        let mut history = History::default();
        assert!(history.take(false).is_none() && history.last().is_none() && !history.can(true));
        let mut change = |history: &mut History| {
            let before = b.cards.clone();
            put(&mut b, Kind::note("n"), [0.0; 4]);
            history.push(Step::between(before, &b.cards, Author::You, "Add").unwrap())
        };
        for _ in 0..UNDO_STEPS {
            assert!(change(&mut history).is_empty());
        }
        let gone = change(&mut history);
        assert_eq!(gone.iter().flat_map(Step::touched).collect::<Vec<_>>(), [1], "the oldest one");
        assert_eq!(history.steps().count(), UNDO_STEPS);
        for _ in 0..3 {
            let step = history.take(false).unwrap();
            history.taken(step, false);
        }
        assert!(history.can(true));
        assert_eq!(change(&mut history).len(), 3, "a new change ends Redo");
        assert!(!history.can(true));
        assert!(Step::between(b.cards.clone(), &b.cards, Author::You, "Nothing").is_none());
    }

    #[test]
    fn a_damaged_board_keeps_what_can_be_read() {
        let read = |v: Value| {
            let mut b: Board = serde_json::from_value(v).expect("a board always reads");
            b.tidy();
            b
        };
        for v in [
            json!(null),
            json!(3),
            json!("board"),
            json!([]),
            json!({}),
            json!({"cards": null, "last": -1, "open": "yes", "view": {"scale": null, "x": 0, "y": 0}}),
            json!({"cards": {"0": {}}, "view": 7}),
        ] {
            assert_eq!(read(v), Board::default());
        }
        let b = read(
            json!({ "open": true, "last": 2, "colour": "red", "view": { "scale": 1.5, "x": 1e30, "y": -8 }, "cards": [
            { "id": 1, "x": 8, "y": 16, "w": 240, "h": 40, "by": "agent", "kind": "note", "text": "whole", "colour": "red" },
            { "id": 2, "x": null, "y": "far", "w": 1e300, "by": "someone", "kind": "note", "text": "no place" },
            { "id": 2, "x": 0, "y": 0, "w": 240, "h": 40, "kind": "file", "path": "/a.png" },
            { "id": -7, "x": 0, "y": 0, "w": 240, "h": 40, "kind": "chat", "chat": 4 },
            { "x": 0, "y": 0, "w": 240, "h": 40, "kind": "note", "text": "files", "files": [{ "path": "/b", "name": "b", "image": null }, 5, {}], "context": "none" },
            { "id": 6, "x": 0, "y": 0, "w": 240, "h": 40, "kind": "sticker", "of": "a newer Molly" },
            { "id": 7, "x": 0, "y": 0, "w": 240, "h": 40, "kind": "file" },
            { "id": 8, "x": 0, "y": 0, "w": 240, "h": 40 },
            { "id": 9, "kind": "widget", "title": "Odd", "parts": 4 },
            { "id": 10, "kind": "group" },
            "card", null, 4, [],
        ] }),
        );
        assert_eq!(b.view, Some(View { scale: 1.5, x: REACH, y: -8.0 }));
        assert!(b.open && b.cards[0].kind.is_group());
        let ids: BTreeSet<CardId> = b.cards.iter().map(|c| c.id).collect();
        assert_eq!((ids.len(), b.cards.len()), (7, 7));
        // What a newer Molly made is kept as it was written; what is only broken goes.
        assert!(
            matches!(&b.get(6).unwrap().kind, Kind::Later(all) if all["kind"] == "sticker" && all["of"] == "a newer Molly")
        );
        assert_eq!(b.cards.iter().filter(|c| matches!(c.kind, Kind::Later(_))).count(), 1);
        assert_eq!(b.get(1).map(|c| (c.rect()[..3].to_vec(), c.by)), Some((vec![8.0, 16.0, 240.0], Author::Agent)));
        let odd = b.get(2).unwrap();
        assert_eq!((odd.x, odd.y, odd.w, odd.by), (0.0, 0.0, NOTE_W, Author::You));
        assert!(b.cards.iter().any(|c| matches!(&c.kind, Kind::Note { text, files, context } if text == "files" && files.len() == 1 && context.is_empty())));
        assert!(
            b.cards.iter().any(|c| c.kind == Kind::File { path: "/a.png".into() })
                && b.cards.iter().any(|c| c.kind == Kind::Chat { chat: 4 })
        );
    }
}
