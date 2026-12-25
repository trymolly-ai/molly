//! How each card looks, and how tall that makes it. A note is read and written in one place
//! (`cards/note.rs`), and what's on disk is looked at now and then, never while drawing
//! (`cards/files.rs`).

use std::collections::BTreeSet;

use rune::{El, PointerEvent, TextEdit, TextStyle, col, el, row};
use rune_kit::{Kit, TextInput};

use super::input::CANVAS;
use super::model::{
    Author, Board, Card, CardId, Form, GAP, GROUP_HEAD, Kind, MAX_H, MAX_TEXT, MAX_W, MIN_H, NOTE_W, Wires,
};
use super::wire::Wire;
use super::{BoardKey, widget_view};
use crate::activity::Attention;
use crate::pages::attachments::{self, SIDE};
use crate::state::{Contrast, Molly};
use crate::streamer::{self, one_line, text};
use crate::theme::{self, MollyColors};

pub(crate) mod art;
pub(crate) mod chat;
pub(crate) mod design;
pub(crate) mod files;
mod note;
pub(crate) mod page;

/// The field a note or a group's title is written in. There is only ever one.
pub(crate) const EDITOR: &str = "board-editor";
/// From a card's edge to what's on it.
const PAD: f32 = 1.5 * theme::GUTTER;
/// Drawn smaller than this, words are too small to read: a card shows its first line, larger.
pub(crate) const FAR: f32 = 0.45;
/// How much is left to see of what an agent asks to take away: still enough to read.
pub(super) const FAINT: f32 = 0.6;
/// The least room for words that are cut off, in points on the page.
const PIECE: f32 = 64.0;
/// How much is left to see of a picture from far away, under the name of the group it's in.
pub(super) const TOLD: f32 = 0.4;
/// How wide words on the page get before they go on in the next line.
pub(crate) const TEXT_W: f32 = 640.0;
const LATER: &str = "Made in a newer Molly";

/// How a card stands on the board just now.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub(crate) struct Look {
    pub selected: bool,
    /// The pointer has it, over the rest.
    pub held: bool,
    /// The board's keys act on it.
    pub keys: bool,
    pub editing: bool,
    /// It's on the page itself, and in sight: a design may run.
    pub seen: bool,
    /// An agent asks to put other words in it: the ones it has are faint.
    pub rewritten: bool,
    /// It's far away, and the name of a group tells it (`far.rs`): its own, or that of one it's in.
    pub told: bool,
    /// It's in a picture, where there's no pointer to ask it for the rest of its words.
    pub picture: bool,
    pub scale: f32,
}

/// `build`'s card in its place, kept from the last build while nothing it shows has changed: typing
/// in the chat box or a word of an answer draws the page again, and most of what's on a full board
/// only stands there. `name` is its place's, and `sides` whether it can be pulled by them just now.
/// Zooming changes no more than how thick its lines are, so it's built again only every few steps.
pub(crate) fn kept(
    key: BoardKey,
    name: &str,
    c: &Card,
    look: Look,
    sides: bool,
    dark: bool,
    build: impl FnOnce(Look) -> El,
) -> El {
    let Some(shows) = alone(&c.kind).filter(|_| !look.editing) else { return build(look) };
    // What stands round one that's selected goes with the pointer that pulls at it.
    let look = if look.selected || look.scale <= 0.0 { look } else { Look { scale: stepped(look.scale), ..look } };
    let how = (look.selected, look.held, look.keys, look.rewritten, look.told, look.picture, look.scale.to_bits());
    rune::memo(
        format!("{name}-{}", c.id),
        (key, shows, c.tone.name(), c.rect().map(f32::to_bits), how, sides, dark, theme::stamp()),
        || build(look),
    )
}

/// The nearest of the scales a card is drawn for, eight each time it doubles: never 5% off.
fn stepped(scale: f32) -> f32 {
    ((scale.log2() * 8.0).round() / 8.0).exp2()
}

/// `kept` for an arrow along `wire`, which is named after what it joins.
pub(crate) fn kept_arrow(
    key: BoardKey,
    name: &str,
    wires: &Wires,
    c: &Card,
    wire: &Wire,
    look: Look,
    dark: bool,
    build: impl FnOnce() -> El,
) -> El {
    let Kind::Arrow { from, to, text, heads } = &c.kind else { return build() };
    let joins = [from, to].map(|end| match end.card().map(|id| wires.card(id)) {
        None => Some(None),
        Some(card) => card.and_then(|card| alone(&card.kind)).map(Some),
    });
    let ([Some(from), Some(to)], false) = (joins, look.editing) else { return build() };
    let look = (look.selected, look.scale.to_bits());
    rune::memo(
        format!("{name}-{}", c.id),
        (
            key,
            from,
            to,
            text,
            heads.name(),
            c.tone.name(),
            wire.0.map(|p| p.map(f32::to_bits)),
            look,
            dark,
            theme::stamp(),
        ),
        build,
    )
}

/// What a card shows, when that's all in the card: not in a file, a chat or a page that can change
/// by itself.
fn alone(kind: &Kind) -> Option<(u8, &str, &'static str)> {
    match kind {
        Kind::Note { text, files, context } if files.is_empty() && context.is_empty() => Some((0, text, "")),
        Kind::Group { title } => Some((1, title, "")),
        Kind::Text { text, size } => Some((2, text, size.name())),
        Kind::Shape { form, text } => Some((3, text, form.name())),
        Kind::Ink { path } => Some((4, path, "")),
        _ => None,
    }
}

/// Whether a kind is written on paper of its own, which is all there is to see of it once its words
/// are too small to read.
pub(super) fn paper(kind: &Kind) -> bool {
    match kind {
        Kind::File { path } => !super::input::is_picture(path),
        kind => matches!(
            kind,
            Kind::Note { .. } | Kind::Group { .. } | Kind::Chat { .. } | Kind::Widget(_) | Kind::Later(_)
        ),
    }
}

/// `on`, the size of a card, with a line round what the card is: an oval's is an oval.
pub(super) fn ringed(on: El, kind: &Kind, off: f32, width: f32, ink: rune::Color, mc: &MollyColors) -> El {
    match kind {
        // A line drawn in pieces has to be solid, or it's darker where they meet.
        Kind::Shape { form: form @ (Form::Oval | Form::Diamond), .. } => {
            on.child(page::ring(*form, off, width, theme::over(ink, theme::board_ground(mc))))
        }
        _ => on.outline(width, off, ink),
    }
}

/// A card, laid out at its own `w` by `h` points. The canvas places and scales it.
pub(crate) fn card(s: &Molly, key: BoardKey, c: &Card, look: Look, k: &Kit, dark: bool) -> El {
    let plain = theme::colors(dark);
    let toned = theme::toned(c.tone, &plain, dark);
    let mc = &toned.on;
    let scale = if look.scale > 0.0 { look.scale } else { 1.0 };
    let h = shown_height(s, key, c);
    let writing =
        s.boards.get(&key).and_then(|ui| ui.editing.as_ref()).filter(|(id, _)| *id == c.id).map(|(_, edit)| edit);
    let far = scale < FAR && writing.is_none();
    let base = col()
        .key(format!("board-card-{}", c.id))
        .role("group")
        .label(streamer::plain(&label(s, c)))
        .size(c.w, h)
        .radius(theme::RADIUS_OVERLAY);
    // Edges keep their weight on the screen at any zoom.
    // What has a line of its own, or none, is ringed a little way off.
    let off = if matches!(c.kind, Kind::Shape { .. } | Kind::Drawing { .. }) { 3.0 / scale } else { 0.0 };
    let base = if look.selected { ringed(base, &c.kind, off, 1.5 / scale, mc.pick_edge, mc) } else { base };
    // The board holds the focus for its cards, so the one its keys act on wears the ring. A
    // hairline is enough around something this large.
    let base = if look.keys { base.focus_ring_for(CANVAS, 1.0 / scale, off, mc.focus_edge) } else { base };
    let edge = (1.0 / scale).max(1.0);
    let base = if look.rewritten && !matches!(c.kind, Kind::File { .. }) && !paper(&c.kind) {
        base.opacity(FAINT)
    } else {
        base
    };
    let words = if look.rewritten { FAINT } else { 1.0 };
    match &c.kind {
        Kind::Text { text, size } => {
            return base.radius(theme::RADIUS_MARK).child(page::words(key, c, text, *size, writing, &toned, k, &plain));
        }
        Kind::Shape { form, text } => return base.child(page::shape(key, c, *form, text, writing, &toned, k)),
        Kind::Ink { path } => {
            let line = page::ink(path, c.tone, &toned, look.selected, &plain).size(c.w, h);
            return col().key(format!("board-card-{}", c.id)).role("group").label(label(s, c)).size(c.w, h).child(line);
        }
        // Drawn by the page, which knows where its ends are.
        Kind::Arrow { .. } => return base,
        Kind::Design { .. } => return design::card(s, key, c, base, writing, look, scale, k, mc),
        Kind::Drawing { svg, .. } => {
            return base.radius(theme::RADIUS_MARK).child(art::drawing(s, svg, [c.w, h], scale, k, &plain, dark));
        }
        _ => {}
    }
    let raised = |base: El| lifted(base, look, mc).fill(mc.composer_surface);
    // Most of what a full board shows from far away. One line never reaches the card's edges, so it
    // needs nothing to cut it off and no edge over it, and there's half as much to draw.
    // Without words, a note is told by its pictures and files, or by nothing.
    if far
        && (matches!(c.kind, Kind::Widget(_)) || matches!(&c.kind, Kind::Note { text, .. } if !text.trim().is_empty()))
    {
        let card = raised(base);
        let card = if lined(s, mc) { card.border(edge, mc.card_edge) } else { card };
        return line_on(card, &title(s, c), [c.w, h], look, k, mc);
    }
    let body = match &c.kind {
        Kind::Group { title } => {
            return base.fill(mc.card_panel).child(line(edge, theme::RADIUS_OVERLAY, mc)).child(match writing {
                Some(edit) => title_field(key, c.id, edit, k),
                // Its title starts where the cards in it do.
                None if look.told => el(),
                None => row().h(GROUP_HEAD).px(GAP).center_y().opacity(words).child(
                    one_line(title.clone())
                        .font(if far { larger(k.ty.ui_medium, scale, GROUP_HEAD) } else { k.ty.ui_medium })
                        .color(mc.text)
                        .min_w(0.0),
                ),
            });
        }
        Kind::File { path } => files::card(s, path, [c.w, h], look, far, k, mc),
        Kind::Chat { chat } if far => {
            let asks = s.threads.iter().any(|t| t.id == *chat && t.attention() == Some(Attention::Input));
            let size = (8.0 / scale).min(h / 3.0);
            let room = if asks { size + PAD } else { 0.0 };
            row()
                .size(c.w, h)
                .child(first_line(&title(s, c), [c.w - room, h], look, k, mc))
                .children(asks.then(|| chat::dot(size, mc).self_center()))
        }
        Kind::Note { .. } => note(s, key, c, writing, MAX_H, k, mc),
        Kind::Chat { chat } => chat::card(s, key, c, *chat, h, look.selected, k, mc),
        Kind::Widget(w) => widget_view::build(s, key, c.id, w, c.w, k, dark),
        _ => col()
            .size(c.w, h)
            .center()
            .px(PAD)
            .child(text(LATER).font(k.ty.ui).color(mc.text_muted).align(rune::Align::Center)),
    };
    raised(base)
        .child(
            col()
                .size(c.w, h)
                .radius(theme::RADIUS_OVERLAY)
                .clip_rounded(theme::RADIUS_OVERLAY)
                .opacity(words)
                .child(body),
        )
        .children(edged(s, edge, theme::RADIUS_OVERLAY, mc))
}

/// A card in hand is above the page, and the only one with a shadow.
fn lifted(card: El, look: Look, mc: &MollyColors) -> El {
    if look.held { card.box_shadow(mc.elevation.modal_contact).box_shadow(mc.elevation.modal_ambient) } else { card }
}

/// A light card stands out from the page by itself. A dark one is nearer to its page, and more
/// Contrast asks for a line round either.
fn lined(s: &Molly, mc: &MollyColors) -> bool {
    theme::is_dark(mc) || s.contrast() != Contrast::Standard
}

fn edged(s: &Molly, width: f32, round: f32, mc: &MollyColors) -> Option<El> {
    lined(s, mc).then(|| line(width, round, mc))
}

/// A line just inside a card's edge, over what's on it.
fn line(width: f32, round: f32, mc: &MollyColors) -> El {
    el().pin(Some(0.0), Some(0.0), Some(0.0), Some(0.0)).radius(round).border(width, mc.card_edge).inert()
}

// ── Measures ──

/// How tall a card `w` wide has to be for what's on it; `None` where its height is its own.
pub(crate) fn natural_height(kind: &Kind, w: f32) -> Option<f32> {
    let w = width(kind, w);
    let h = match kind {
        Kind::Note { text, files, context } => {
            note_height(note::height(text, w - 2.0 * PAD), files.len() + context.len(), w)
        }
        Kind::Widget(widget) => widget_view::height(widget, w),
        Kind::Text { text, size } => page::text_height(text, *size, w),
        _ => return None,
    };
    Some(h.clamp(kind.least()[1], MAX_H))
}

/// The least height that holds what's on a card whose height is its own.
pub(crate) fn least_height(kind: &Kind, w: f32) -> f32 {
    let held = match kind {
        Kind::Shape { form, text } => page::shape_height(text, *form, width(kind, w)),
        Kind::Chat { .. } => chat::LINES,
        _ => 0.0,
    };
    kind.least()[1].max(held)
}

/// How wide words on the page are once they say `now`: as wide as they need, unless someone has
/// made them narrower than what they said before.
pub(crate) fn fitted(c: &Card, now: &str) -> f32 {
    let Kind::Text { size, .. } = &c.kind else { return c.w };
    if narrowed(c) { c.w } else { page::text_width(now, *size, TEXT_W) }
}

/// Whether words on the page go on in the next line because someone made them that narrow.
pub(crate) fn narrowed(c: &Card) -> bool {
    let Kind::Text { text, size } = &c.kind else { return false };
    !text.trim().is_empty() && page::text_width(text, *size, f32::INFINITY) > c.w + 1.0
}

/// `c` as it is while it's written in: words on the page grow as they're typed.
pub(crate) fn as_written(s: &Molly, key: BoardKey, c: &Card) -> Card {
    let writing =
        s.boards.get(&key).and_then(|ui| ui.editing.as_ref()).filter(|(id, _)| *id == c.id).map(|(_, edit)| edit);
    let (Kind::Text { size, .. }, Some(edit)) = (&c.kind, writing) else { return c.clone() };
    let kind = Kind::Text { text: edit.text.clone(), size: *size };
    let w = fitted(c, &edit.text);
    Card { w, h: natural_height(&kind, w).unwrap_or(c.h), ..c.clone() }
}

/// How tall `c` is drawn: as its words so far make it, while it's written in.
pub(crate) fn shown_height(s: &Molly, key: BoardKey, c: &Card) -> f32 {
    let writing = s.boards.get(&key).and_then(|ui| ui.editing.as_ref()).filter(|(id, _)| *id == c.id);
    if let (Kind::Note { files, context, .. }, Some((_, edit))) = (&c.kind, writing) {
        let w = width(&c.kind, c.w);
        return note_height(note::written(edit, w - 2.0 * PAD), files.len() + context.len(), w).clamp(MIN_H, MAX_H);
    }
    // Words on the page have been measured as they stand (`as_written`).
    if matches!(c.kind, Kind::Text { .. }) && writing.is_some() {
        return c.h;
    }
    natural_height(&c.kind, c.w).unwrap_or(c.h)
}

/// The board as it's drawn while words on it outgrow the place they had: what was clear under them
/// is where it will be once they're kept. `None` while everything is where it is.
pub(crate) fn with_room(s: &Molly, key: BoardKey, board: &Board) -> Option<Board> {
    let (id, _) = s.boards.get(&key)?.editing.as_ref()?;
    let c = as_written(s, key, board.get(*id)?);
    let h = shown_height(s, key, &c);
    if h <= board.get(*id)?.h {
        return None;
    }
    let mut roomy = board.clone();
    let written = roomy.get_mut(*id)?;
    (written.w, written.h) = (c.w, h);
    roomy.make_room(&board.cards).then_some(roomy)
}

fn width(kind: &Kind, w: f32) -> f32 {
    if w.is_finite() { w.clamp(kind.least()[0], MAX_W) } else { NOTE_W }
}

/// How many tiles go in a line of a card `w` wide.
fn tiles_across(w: f32) -> usize {
    (((w - 2.0 * PAD + theme::GUTTER) / (SIDE + theme::GUTTER)) as usize).max(1)
}

fn note_height(words: f32, tiles: usize, w: f32) -> f32 {
    let lines = tiles.div_ceil(tiles_across(w)) as f32;
    2.0 * PAD
        + match (words > 0.0, tiles > 0) {
            (true, true) => words + PAD + lines * (SIDE + theme::GUTTER) - theme::GUTTER,
            (false, true) => lines * (SIDE + theme::GUTTER) - theme::GUTTER,
            // An empty note is one line, waiting.
            _ => words.max(20.0),
        }
}

// ── Words ──

/// What a card says, in plain words: what Copy takes, and what an agent reads.
pub(crate) fn words(s: &Molly, c: &Card) -> String {
    match &c.kind {
        Kind::Note { text, files, context } => {
            let text = note::lines(text);
            let said = Some(text.trim_end().to_owned()).filter(|t| !t.is_empty());
            let about = context.iter().map(|ctx| {
                [&ctx.title, &ctx.source, &ctx.note, &ctx.body]
                    .into_iter()
                    .filter(|part| !part.trim().is_empty())
                    .map(String::as_str)
                    .collect::<Vec<_>>()
                    .join("\n")
            });
            said.into_iter().chain(files.iter().map(|f| f.path.clone())).chain(about).collect::<Vec<_>>().join("\n")
        }
        Kind::File { path } => path.clone(),
        Kind::Chat { chat } => match s.threads.iter().find(|t| t.id == *chat) {
            Some(t) => format!("{}\n{}", title(s, c), chat::state(s, t).0),
            None => title(s, c),
        },
        Kind::Group { title } => title.clone(),
        Kind::Widget(w) => w.plain(),
        Kind::Text { text, .. }
        | Kind::Shape { text, .. }
        | Kind::Arrow { text, .. }
        | Kind::Drawing { title: text, .. }
        | Kind::Design { title: text, .. } => text.trim().to_owned(),
        Kind::Ink { .. } | Kind::Later(_) => String::new(),
    }
}

/// A card's name, in one short line.
pub(crate) fn title(s: &Molly, c: &Card) -> String {
    let said = match &c.kind {
        Kind::Note { text, files, context } => note::read(text)
            .first_line()
            .map(str::to_owned)
            .or_else(|| {
                context
                    .iter()
                    .map(|ctx| ctx.title.trim())
                    .chain(files.iter().map(|f| f.name.trim()))
                    .find(|name| !name.is_empty())
                    .map(str::to_owned)
            })
            .unwrap_or_else(|| "Empty note".into()),
        Kind::File { path } => files::name(path).to_owned(),
        Kind::Chat { chat } => match s.threads.iter().find(|t| t.id == *chat) {
            Some(t) if t.title.trim().is_empty() => "New chat".into(),
            Some(t) => t.title.clone(),
            None if *chat == chat::NEW => "New chat".into(),
            None => "Deleted chat".into(),
        },
        Kind::Group { title } if title.trim().is_empty() => "Untitled group".into(),
        Kind::Group { title } => title.clone(),
        Kind::Widget(w) => w.plain().lines().next().unwrap_or("Untitled").to_owned(),
        Kind::Text { text, .. }
        | Kind::Shape { text, .. }
        | Kind::Arrow { text, .. }
        | Kind::Drawing { title: text, .. }
        | Kind::Design { title: text, .. }
            if !text.trim().is_empty() =>
        {
            text.trim().to_owned()
        }
        Kind::Text { .. } => "Empty text".into(),
        Kind::Shape { form, .. } => ["Box", "Oval", "Diamond"][*form as usize].into(),
        Kind::Arrow { heads: super::model::Heads::None, .. } => "Line".into(),
        Kind::Arrow { .. } => "Arrow".into(),
        Kind::Ink { .. } => "Pen line".into(),
        Kind::Drawing { .. } => "Drawing".into(),
        Kind::Design { page: None, .. } => "New design".into(),
        Kind::Design { .. } => "Design".into(),
        Kind::Later(_) => LATER.into(),
    };
    title_of(&said)
}

/// `said` as one short line.
fn title_of(said: &str) -> String {
    let said = said.split_whitespace().collect::<Vec<_>>().join(" ");
    match said.char_indices().nth(80) {
        Some((at, _)) => said[..at].trim_end().to_owned(),
        None => said,
    }
}

/// What a screen reader calls a card.
fn label(s: &Molly, c: &Card) -> String {
    let title = title(s, c);
    match &c.kind {
        Kind::Note { text, files, context } if text.trim().is_empty() && files.is_empty() && context.is_empty() => {
            title
        }
        Kind::Note { .. } => format!("Note: {title}"),
        Kind::File { path } => files::said(s, path),
        Kind::Chat { chat } => match s.threads.iter().find(|t| t.id == *chat) {
            Some(t) => format!("Chat: {title}. {}", chat::state(s, t).0),
            None => title,
        },
        Kind::Group { title: own } if own.trim().is_empty() => title,
        Kind::Group { .. } => format!("Group: {title}"),
        Kind::Text { text, .. } if !text.trim().is_empty() => format!("Text: {title}"),
        Kind::Shape { form, text } if !text.trim().is_empty() => {
            format!("{}: {title}", ["Box", "Oval", "Diamond"][*form as usize])
        }
        Kind::Arrow { from, to, .. } => {
            let board = s.threads.iter().map(|t| &t.board).chain([&s.new_board]).find(|b| b.get(c.id) == Some(c));
            let end = |end: super::model::End| end.card().and_then(|id| board?.get(id)).map(|c| self::title(s, c));
            let joins = [end(*from).map(|from| format!("from {from}")), end(*to).map(|to| format!("to {to}"))];
            std::iter::once(title).chain(joins.into_iter().flatten()).collect::<Vec<_>>().join(" ")
        }
        _ => title,
    }
}

// ── Notes ──

/// A note `w` points across, as tall as it is however much it says and ready to be written in at
/// any time: what its own page shows.
pub(super) fn open_note(s: &Molly, key: BoardKey, c: &Card, w: f32, k: &Kit, mc: &MollyColors) -> El {
    let Kind::Note { text, .. } = &c.kind else { return col() };
    let still;
    let edit = match s.boards.get(&key).and_then(|ui| ui.editing.as_ref()).filter(|(id, _)| *id == c.id) {
        Some((_, edit)) => edit,
        None => {
            still = TextEdit::new(note::lines(text));
            &still
        }
    };
    note(s, key, &Card { w, ..c.clone() }, Some(edit), f32::MAX, k, mc)
}

/// How much of the end of a note fades out that's longer than its card can be: two lines.
const FADE: f32 = 40.0;

/// What's on a note, its words at most as tall as leaves the rest room in `most` points.
fn note(s: &Molly, key: BoardKey, c: &Card, writing: Option<&TextEdit>, most: f32, k: &Kit, mc: &MollyColors) -> El {
    let Kind::Note { text: said, files, context } = &c.kind else { return col() };
    let count = files.len() + context.len();
    let tiles = (count > 0).then(|| {
        let of = |n: usize| match n.checked_sub(context.len()) {
            None => attachments::context_on_board(s, format!("board-tile-{}-{n}", c.id), &context[n], k, mc),
            Some(f) => files::tile(s, format!("board-tile-{}-{n}", c.id), &files[f], k, mc),
        };
        let across = tiles_across(c.w);
        col().px(PAD).pb(PAD).gap(theme::GUTTER).children(
            (0..count)
                .step_by(across)
                .map(|from| row().gap(theme::GUTTER).children((from..(from + across).min(count)).map(of))),
        )
    });
    let most = most - tiles.as_ref().map_or(0.0, |_| note_height(0.0, count, c.w) - PAD);
    let words = match writing {
        Some(edit) => Some(note::field(s, key, c.id, edit, c.w, most, k, mc)),
        None if said.trim().is_empty() => None,
        None => {
            let (w, room) = (c.w - 2.0 * PAD, most.max(MAX_H / 2.0) - 2.0 * PAD);
            let words = note::build(key, c.id, said, w, k, mc);
            // More than the tallest card holds fades out at its end: all of it is on the note's page.
            let cut = note::height(said, w) > room;
            Some(col().padding(PAD).child(if cut { words.h(room).clip_fade(0.0, 0.0, 0.0, FADE) } else { words }))
        }
    };
    let bare = words.is_none();
    col().w(c.w).children(words).children(tiles.map(|tiles| if bare { tiles.pt(PAD) } else { tiles }))
}

// ── From far away ──

/// `font` in the size that reads at `scale`, as far as `room` points hold a line of it. In steps,
/// so zooming doesn't set every card's words again on each frame.
fn larger(font: TextStyle, scale: f32, room: f32) -> TextStyle {
    let line = |size: f32| (size * 1.3).round();
    let size = [88.0, 64.0, 52.0, 40.0, 30.0, 24.0, 18.0]
        .into_iter()
        .filter(|&size| line(size) <= room)
        .reduce(|best, size| if size * scale >= 10.0 { size } else { best })
        .unwrap_or(font.size);
    TextStyle { size, line_height: line(size), ..font }
}

/// A card as its first line, as large as it has room for. Where that's room for only a piece of a
/// word it's plain paper, and so is one that's told by the group it's in. The pointer has the rest.
fn first_line(said: &str, [w, h]: [f32; 2], look: Look, k: &Kit, mc: &MollyColors) -> El {
    line_on(col().size(w, h), said, [w, h], look, k, mc)
}

/// `first_line` on `card`, a column of that size.
fn line_on(card: El, said: &str, [w, h]: [f32; 2], look: Look, k: &Kit, mc: &MollyColors) -> El {
    let font = larger(k.ty.ui, look.scale, h - PAD);
    let lines = ((h - 2.0 * PAD) / font.line_height).floor().max(1.0);
    // One that fills its card is in the middle of it.
    let top = PAD.min((h - font.line_height) / 2.0);
    let (wide, tall) = (w - 2.0 * PAD, lines * font.line_height);
    let longest = said.split_whitespace().map(|word| page::size(word, font, None)[0]).fold(0.0, f32::max);
    let cut = longest > wide || page::size(said, font, Some(wide))[1] > tall + 1.0;
    let at = card.px(PAD).pt(top);
    let at = if cut || look.told { at.help(streamer::plain(said)) } else { at };
    if look.told || font.size <= k.ty.ui.size || cut && !look.picture && wide * look.scale < PIECE {
        return at;
    }
    let faint = |words: El| if look.rewritten { words.opacity(FAINT) } else { words };
    if lines == 1.0 {
        return at.child(faint(one_line(said.to_owned()).font(font).color(mc.text).w(wide)));
    }
    let words = text(said.to_owned()).wrap_anywhere().font(font).color(mc.text).w(wide);
    // More than fits fades out in the last line.
    at.child(faint(if cut { words.h(tall).clip_fade(0.0, 0.0, 0.0, font.line_height) } else { words }))
}

// ── Writing ──

pub(crate) use note::tools::{Listed, PAGE, layer as writing};

pub(crate) use note::paste::tidied;

/// What's copied from another app, as a note says it.
pub(crate) fn pasted(content: &rune::ClipboardContent) -> String {
    let words = content.text();
    content.html().and_then(|html| note::paste::noted(html, words)).unwrap_or_else(|| tidied(words))
}

/// Why nothing was pasted into what a card has room for: `what` holds `most` characters.
pub(crate) fn too_long(what: &str, most: usize) -> String {
    // Where words are few by nature, a note is the place for more.
    let instead = if most < MAX_TEXT { "Paste it in a note instead." } else { "Paste it in parts." };
    format!("Nothing was pasted: {what} holds up to {} characters. {instead}", crate::file_kinds::grouped(most))
}

/// Turns down what's pasted where the card's words would be more than the `most` that `what` holds,
/// and says so: the field by itself would keep the beginning and drop the rest without a word.
fn turn_down(s: &mut Molly, key: BoardKey, id: CardId, pasted: &str, what: &str, most: usize) -> bool {
    let Some(edit) = taken_up(s, key, id) else { return false };
    let mut then = edit.clone();
    then.set_input_budget(None);
    // An end of nothing but space is no loss.
    then.insert(pasted.replace("\r\n", "\n").trim_end());
    let over = then.text.chars().count() > most;
    if over {
        s.notify(too_long(what, most));
    }
    over
}

/// A name's field keeps this much room before its words whatever it's told.
const NAME_INSET: f32 = 6.0;

fn title_field(key: BoardKey, id: CardId, edit: &TextEdit, k: &Kit) -> El {
    row().h(GROUP_HEAD).px(GAP - NAME_INSET).center_y().child(name_field(
        key,
        id,
        edit,
        "Group title",
        24.0,
        k.ty.ui_medium,
        k,
    ))
}

/// Where a group's or a design's name is written.
fn name_field(
    key: BoardKey,
    id: CardId,
    edit: &TextEdit,
    label: &'static str,
    h: f32,
    font: rune::TextStyle,
    k: &Kit,
) -> El {
    let mut k = k.clone();
    k.metrics.field = Some(rune_kit::FieldMetrics { padding_x: NAME_INSET, ..rune_kit::FieldMetrics::kit(&k) });
    TextInput::new(edit)
        .plain()
        .height(h)
        .width(None)
        .text_style(font)
        .label(label)
        .max_len(200)
        .on_edit_opt(move |s: &mut Molly| written_in(s, key, id))
        .on_submit(move |s: &mut Molly, tx| leave_card(s, key, id, tx))
        .build(&k)
        .key(EDITOR)
        .on_escape(move |s: &mut Molly, tx| leave_card(s, key, id, tx))
        .chain_on_focus_change(move |s: &mut Molly, focused, _| {
            if !focused {
                finish_card(s, key, id)
            }
        })
        .on_any_press(move |s: &mut Molly, _, p: PointerEvent, _| pressed(s, key, id, p))
}

fn written_in(s: &mut Molly, key: BoardKey, id: CardId) -> Option<&mut TextEdit> {
    s.boards.get_mut(&key)?.editing.as_mut().filter(|(open, _)| *open == id).map(|(_, edit)| edit)
}

/// Whether the person has typed nothing since writing started.
pub(super) fn untouched(edit: &TextEdit) -> bool {
    !edit.is_composing() && !edit.has_history()
}

/// Starts writing in a note, or in a group's or a design's name, the caret after its last word.
pub(crate) fn start_editing(s: &mut Molly, key: BoardKey, id: CardId) {
    take_up(s, key, id);
    if written_in(s, key, id).is_some() {
        s.pending_focus = Some(EDITOR);
    }
}

/// Puts the caret at the words pressed twice, in a card just opened to write in. `at` is where that
/// was on the board, and `pointer` where it was in the window.
pub(crate) fn caret_at(s: &Molly, key: BoardKey, id: CardId, at: [f32; 2], pointer: [f32; 2], tx: &mut rune::Tx) {
    let Some(card) = s.board(key).and_then(|b| b.get(id)) else { return };
    let Kind::Note { text, .. } = &card.kind else { return };
    let (text, n) = (text.clone(), note::part_at(text, card.w - 2.0 * PAD, at[1] - card.y - PAD));
    // The words are still drawn as they were pressed.
    tx.text_offset_at(note::words_key(id, n), pointer[0], pointer[1], move |s: &mut Molly, at, _| {
        let at = at.and_then(|at| note::written_at(&text, n, at));
        if let Some((at, edit)) = at.zip(written_in(s, key, id)).filter(|(_, edit)| untouched(edit)) {
            edit.set_selection(at, at);
        }
    });
}

/// `start_editing`, without asking for the keyboard.
pub(crate) fn take_up(s: &mut Molly, key: BoardKey, id: CardId) {
    if written_in(s, key, id).is_some() {
        return;
    }
    finish_editing(s, key);
    let text = match s.board(key).and_then(|b| b.get(id)).map(|c| &c.kind) {
        Some(Kind::Note { text, .. }) => note::lines(text),
        Some(Kind::Design { title, .. }) => title.trim().to_owned(),
        Some(kind) if kind.text().is_some() => kind.text().cloned().unwrap_or_default(),
        _ => return,
    };
    let ui = s.boards.entry(key).or_default();
    ui.editing = Some((id, TextEdit::new(text)));
    ui.listed = Listed::default();
}

/// `written_in`, for a field that stands ready before anyone writes: a note's, on its own page.
fn taken_up(s: &mut Molly, key: BoardKey, id: CardId) -> Option<&mut TextEdit> {
    if s.boards.get(&key).is_some_and(|ui| ui.paper == Some(id)) {
        take_up(s, key, id);
    }
    written_in(s, key, id)
}

/// Lets go of a field that has the keyboard no more and nothing new in it, so what an agent does
/// to the note shows.
pub(crate) fn settle_paper(s: &mut Molly, key: BoardKey) {
    let Some(ui) = s.boards.get_mut(&key).filter(|ui| ui.paper.is_some()) else { return };
    if ui.editing.as_ref().is_some_and(|(_, edit)| !edit.focused && untouched(edit)) {
        ui.editing = None;
    }
}

/// Goes on writing in the note on its own page, from the words nearest to where it was pressed.
pub(crate) fn write_near(s: &mut Molly, key: BoardKey, id: CardId, tx: &mut rune::Tx) {
    take_up(s, key, id);
    tx.focus(EDITOR, false);
    let Some(at) = tx.press_point().map(|p| p.window()) else { return };
    tx.text_offset_at(EDITOR, at.x, at.y, move |s: &mut Molly, at, _| {
        if let Some((at, edit)) = at.zip(taken_up(s, key, id)) {
            edit.set_selection(at, at);
        }
    });
}

/// `finish_editing`, unless another card has taken the field over since.
fn finish_card(s: &mut Molly, key: BoardKey, id: CardId) {
    if written_in(s, key, id).is_some() {
        finish_editing(s, key);
    }
}

/// A press anywhere, while `id` is written in: outside it, it ends that. A second one on the plus
/// that put it there is still the press that did, and what's offered for its words is about them.
fn pressed(s: &mut Molly, key: BoardKey, id: CardId, p: PointerEvent) {
    // On its own page the field is there for as long as the page is.
    if s.boards.get(&key).is_some_and(|ui| ui.paper == Some(id)) {
        return;
    }
    let at = p.window();
    let again =
        s.boards.get(&key).and_then(|ui| ui.plus_at).is_some_and(|plus| super::next::same_spot(plus, [at.x, at.y]));
    if crate::shell::outside(&p) && !again && !note::tools::under(s, [at.x, at.y]) {
        finish_card(s, key, id);
    }
}

/// Ends writing from the keyboard, and the board has the keys again in the same step: asking for
/// that a frame later, once nothing is focused, can come while the words still are.
fn leave_card(s: &mut Molly, key: BoardKey, id: CardId, tx: &mut rune::Tx) {
    if s.boards.get(&key).is_some_and(|ui| ui.paper == Some(id)) {
        return super::paper::close(s, key, tx);
    }
    finish_card(s, key, id);
    tx.focus(CANVAS, false);
}

/// Ends writing in a card: keeps the words as one step of Undo, or takes away a note left empty.
/// What the person typed wins over what an agent did to the card meanwhile, which Undo has.
pub(crate) fn finish_editing(s: &mut Molly, key: BoardKey) {
    let Some((id, mut edit)) = s.boards.get_mut(&key).and_then(|ui| ui.editing.take()) else { return };
    edit.finish_composition();
    let typed = !untouched(&edit);
    if typed
        && matches!(s.board(key).and_then(|b| b.get(id)).map(|c| &c.kind), Some(Kind::Note { .. }))
        && let Some(said) = note::keys::without_empty_marks(&edit.text, edit.focus)
    {
        edit.text = said;
    }
    end_editing(s, key, id, &edit, typed);
    // Left blank, it's as it was made: what's done next is a step of its own.
    if let Some(ui) = s.boards.get_mut(&key) {
        ui.fresh = None;
    }
}

pub(super) fn end_editing(s: &mut Molly, key: BoardKey, id: CardId, edit: &TextEdit, typed: bool) {
    match s.board(key).and_then(|b| b.get(id)).map(|c| &c.kind) {
        Some(Kind::Design { title, .. }) => {
            let said = edit.text.split_whitespace().collect::<Vec<_>>().join(" ");
            // Left empty, it keeps the name it had: a design is told by it.
            if !typed || said.is_empty() || said == *title {
                return;
            }
            s.edit_board(key, Author::You, "Rename design", |b| {
                if let Some(Kind::Design { title, .. }) = b.get_mut(id).map(|c| &mut c.kind) {
                    *title = said;
                }
            });
        }
        Some(Kind::Group { title }) => {
            let said = edit.text.split_whitespace().collect::<Vec<_>>().join(" ");
            if !typed || said == *title {
                return;
            }
            s.edit_board(key, Author::You, "Rename group", |b| {
                if let Some(Kind::Group { title }) = b.get_mut(id).map(|c| &mut c.kind) {
                    *title = said;
                }
            });
        }
        Some(Kind::Note { text, files, context }) => {
            let said = if typed { edit.text.trim_end() } else { text.as_str() };
            let open = s.boards.get(&key).is_some_and(|ui| ui.paper == Some(id));
            if said.trim().is_empty() && files.is_empty() && context.is_empty() && !open {
                if text.trim().is_empty() && forget_note(s, key, id) {
                    return;
                }
                s.edit_board(key, Author::You, "Delete note", |b| b.remove(&BTreeSet::from([id])));
            } else if said != text {
                let said = said.to_owned();
                s.edit_board(key, Author::You, "Edit note", |b| {
                    if let Some(Kind::Note { text, .. }) = b.get_mut(id).map(|c| &mut c.kind) {
                        *text = said;
                    }
                    // It lies on what it's over, not under: what was clear of it makes room.
                    b.raise(&BTreeSet::from([id]));
                });
            }
        }
        Some(kind @ (Kind::Text { .. } | Kind::Shape { .. } | Kind::Arrow { .. })) => {
            let words = kind.text().map(String::as_str).unwrap_or_default();
            let said = if typed { edit.text.trim_end().to_owned() } else { words.to_owned() };
            if matches!(kind, Kind::Text { .. }) && said.trim().is_empty() {
                if words.trim().is_empty() && forget_note(s, key, id) {
                    return;
                }
                s.edit_board(key, Author::You, "Delete text", |b| b.remove(&BTreeSet::from([id])));
            } else if said != words {
                s.edit_board(key, Author::You, "Edit text", |b| {
                    let Some(c) = b.get_mut(id) else { return };
                    c.w = fitted(c, &said);
                    if let Some(text) = c.kind.text_mut() {
                        *text = said;
                    }
                });
            }
        }
        _ => {}
    }
}

/// Takes away a note that never had words, and the step that made it: nothing happened. `false`
/// when no step the person took made it.
fn forget_note(s: &mut Molly, key: BoardKey, id: CardId) -> bool {
    let Some(ui) = s.boards.get_mut(&key) else { return false };
    let mut since = Vec::new();
    let made = loop {
        let Some(step) = ui.history.take(false) else { break None };
        // Something else has happened since, and what the step did besides stays with it.
        let alone = since.is_empty() || step.remembered().all(|c| !c.kind.is_group());
        if step.by == Author::You && step.made(id) && alone {
            break Some(step);
        }
        since.push(step);
    };
    let last = since.is_empty();
    for step in since.into_iter().rev() {
        ui.history.taken(step, true);
    }
    let Some(mut made) = made else { return false };
    let Some(board) = s.board_mut(key) else { return true };
    if last {
        made.apply(board, false)
    } else {
        board.remove(&made.touched().collect())
    }
    // An arrow someone led to it since goes too.
    board.tidy();
    let ids = board.cards.iter().map(|c| c.id).collect();
    if let Some(ui) = s.boards.get_mut(&key) {
        ui.keep(&ids);
    }
    true
}

/// Ends writing on every board, as Molly quits.
pub(crate) fn finish_all(s: &mut Molly) {
    let keys: Vec<BoardKey> = s.boards.keys().copied().collect();
    for key in keys {
        finish_editing(s, key);
    }
}

#[cfg(test)]
mod tests;
