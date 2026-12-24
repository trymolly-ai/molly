//! What a note offers while it's written, and only when it's asked for: a strip of keys over
//! picked words, and under a `/` a list of what the line can be. Whoever types marks never needs
//! either, and whoever doesn't know any never needs to.

use std::ops::Range;

use rune::{Align, El, Icon, Key, KeyEvent, Side, TextEdit, col, el, icon};
use rune_kit::Kit;

use super::keys::{self, Done, Line, Wrap};
use super::{Ink, Source};
use crate::board::model::{CardId, Kind};
use crate::board::view::{STRIP_H, strip, tool_key};
use crate::board::{BoardKey, paper};
use crate::icons;
use crate::state::Molly;
use crate::streamer::text;
use crate::theme::{self, MollyColors};

/// Where in the words it stands.
const AT: &str = "board-writing-at";
/// How far from them.
const AWAY: f32 = 6.0;
pub(super) const LIST: &str = "board-write-list";
const LIST_W: f32 = 216.0;
/// How tall a note is when it's offered a page of its own.
const LONG: f32 = 260.0;
pub(crate) const PAGE: &str = "Open as a page";
/// The longest name anyone looks for.
const LONGEST: usize = 20;

/// Something a line can be.
struct Item {
    name: &'static str,
    also: &'static [&'static str],
    mark: &'static str,
    glyph: &'static Icon,
    makes: Makes,
}

#[derive(Clone, Copy, PartialEq)]
enum Makes {
    Line(Line),
    Code,
    Rule,
}

static ITEMS: [Item; 8] = [
    Item {
        name: "Heading",
        also: &["title", "h1", "big"],
        mark: "#",
        glyph: &icons::HEADING,
        makes: Makes::Line(Line::Title(1)),
    },
    Item {
        name: "Small heading",
        also: &["heading", "subheading", "title", "h2"],
        mark: "##",
        glyph: &icons::SUBHEADING,
        makes: Makes::Line(Line::Title(2)),
    },
    Item {
        name: "To-do",
        also: &["todo", "task", "check", "tick", "box"],
        mark: "[]",
        glyph: &icons::TODO,
        makes: Makes::Line(Line::Tick),
    },
    Item {
        name: "Bullet list",
        also: &["list", "dot", "point"],
        mark: "-",
        glyph: &icons::BULLETS,
        makes: Makes::Line(Line::Dot),
    },
    Item {
        name: "Numbered list",
        also: &["list", "ordered"],
        mark: "1.",
        glyph: &icons::NUMBERS,
        makes: Makes::Line(Line::Number),
    },
    Item { name: "Quote", also: &["block"], mark: ">", glyph: &icons::QUOTE, makes: Makes::Line(Line::Quote) },
    Item { name: "Code", also: &["block"], mark: "```", glyph: &icons::CODE_FILE, makes: Makes::Code },
    Item {
        name: "Line across",
        also: &["divider", "rule", "separator"],
        mark: "---",
        glyph: &icons::RULE,
        makes: Makes::Rule,
    },
];

/// Where the list under a slash is at, for as long as the same is typed after it.
#[derive(Default)]
pub(crate) struct Listed {
    said: String,
    on: usize,
    away: Option<usize>,
}

enum Offer {
    /// Keys for the words picked.
    Keys(Range<usize>),
    /// What the line can be, after a slash and what's looked for.
    List(Range<usize>, Vec<&'static Item>),
    /// A link without its address yet.
    Address(usize),
    /// A page of its own, for a note that's getting long.
    Page,
}

impl Offer {
    /// The words it's about.
    fn at(&self) -> Range<usize> {
        match self {
            Offer::Keys(at) | Offer::List(at, _) => at.clone(),
            Offer::Address(at) => *at..*at,
            Offer::Page => 0..0,
        }
    }
}

/// The slash before the caret at `at`, with what's typed after it.
fn slash(text: &str, at: usize) -> Option<Range<usize>> {
    let line = keys::line_at(text, at);
    let words = line.start + keys::marked_to(&text[line.clone()]).unwrap_or_default();
    let typed = text.get(words..at)?;
    let from = words + typed.rfind('/')?;
    let said = &text[from + 1..at];
    // `and/or`, `1/2` and an address go on; a slash that opens something starts a word.
    (text[words..from].chars().next_back().is_none_or(char::is_whitespace)
        && !said.starts_with(' ')
        && said.chars().count() <= LONGEST)
        .then_some(from..at)
}

fn found(said: &str) -> Vec<&'static Item> {
    let said = said.to_lowercase();
    let starts = |name: &str| {
        name.to_lowercase().split([' ', '-']).any(|word| word.starts_with(&said))
            || name.to_lowercase().starts_with(&said)
    };
    ITEMS.iter().filter(|item| starts(item.name) || item.also.iter().any(|name| starts(name))).collect()
}

fn offer(edit: &TextEdit, listed: &Listed) -> Option<Offer> {
    if edit.is_composing() || edit.has_extra_carets() {
        return None;
    }
    let (from, to) = edit.range();
    let source = Source::read(&edit.text);
    if keys::code_at(&source, from).is_some() {
        return None;
    }
    if from < to {
        return (!edit.text[from..to].trim().is_empty()).then_some(Offer::Keys(from..to));
    }
    if let Some(address) = keys::address_at(&source, from).filter(Range::is_empty) {
        return Some(Offer::Address(address.start));
    }
    let slash = slash(&edit.text, from).filter(|slash| listed.away != Some(slash.start))?;
    if source
        .inks
        .iter()
        .any(|(r, ink)| matches!(ink, Ink::Chip | Ink::Link) && r.start < slash.end && slash.start < r.end)
    {
        return None;
    }
    let hits = found(&edit.text[slash.start + 1..slash.end]);
    (!hits.is_empty()).then_some(Offer::List(slash, hits))
}

/// The words that what's offered stands by, for the field to mark.
pub(super) fn beside(s: &Molly, key: BoardKey, edit: &TextEdit) -> Option<Range<usize>> {
    Some(offer(edit, &s.boards.get(&key)?.listed)?.at())
}

/// Puts out of sight, over the words in `[x, y, w, h]`, what the offer is anchored to.
pub(super) fn anchor([x, y, w, h]: [f32; 4]) -> El {
    el().key(AT).absolute(x, y).size(w.max(1.0), h).inert().a11y_hidden()
}

// ── Doing ──

/// `text` with the slash and what's after it gone, and its line made what was picked.
fn made(text: &str, slash: Range<usize>, what: Makes) -> Done {
    let (text, at) = keys::spliced(text, slash, "");
    let line = keys::line_at(&text, at.start);
    let blank = text[line.clone()].trim().is_empty();
    match what {
        Makes::Line(to) => keys::turned(&text, at, to),
        Makes::Code => {
            let before = if blank { "" } else { "\n" };
            let from = if blank { line.start } else { line.end };
            let (text, _) = keys::spliced(&text, from..line.end, &format!("{before}```\n\n```"));
            let caret = from + before.len() + 4;
            (text, caret..caret)
        }
        Makes::Rule => keys::spliced(
            &text,
            if blank { line.start } else { line.end }..line.end,
            if blank { "---\n" } else { "\n---\n" },
        ),
    }
}

fn change(s: &mut Molly, key: BoardKey, id: CardId, how: impl FnOnce(&str, Range<usize>) -> Option<Done>) {
    let Some(edit) = super::super::written_in(s, key, id) else { return };
    let (from, to) = edit.range();
    let done = how(&edit.text, from..to);
    if let Some(done) = done {
        keys::apply(edit, done);
    }
}

/// Does what the keys of the list under a slash do, while it's there.
pub(super) fn key(s: &mut Molly, key: BoardKey, id: CardId, ev: &KeyEvent) -> bool {
    let m = ev.mods;
    if m.cmd
        || m.ctrl
        || m.alt
        || m.shift
        || !matches!(ev.key, Key::Up | Key::Down | Key::Enter | Key::Tab | Key::Escape)
    {
        return false;
    }
    let Some(ui) = s.boards.get_mut(&key) else { return false };
    let Some((_, edit)) = ui.editing.as_ref().filter(|(open, _)| *open == id) else { return false };
    let Some(Offer::List(slash, hits)) = offer(edit, &ui.listed) else { return false };
    let said = edit.text[slash.clone()].to_owned();
    if ui.listed.said != said {
        ui.listed.on = 0;
    }
    let on = ui.listed.on.min(hits.len() - 1);
    match ev.key {
        Key::Up | Key::Down => {
            let on =
                if ev.key == Key::Up { on.checked_sub(1).unwrap_or(hits.len() - 1) } else { (on + 1) % hits.len() };
            (ui.listed.said, ui.listed.on) = (said, on);
        }
        Key::Escape => ui.listed.away = Some(slash.start),
        _ => {
            let what = hits[on].makes;
            change(s, key, id, |text, _| Some(made(text, slash, what)));
        }
    }
    true
}

/// A slash put away stays so while it's there; the next one opens the list again.
pub(super) fn typed(s: &mut Molly, key: BoardKey) {
    let Some(ui) = s.boards.get_mut(&key) else { return };
    let now = ui.editing.as_ref().and_then(|(_, edit)| slash(&edit.text, edit.focus)).map(|slash| slash.start);
    if ui.listed.away != now {
        ui.listed.away = None;
    }
}

// ── Drawing ──

/// The note being written, when something is offered beside it.
fn offered(s: &Molly) -> Option<(BoardKey, CardId, &TextEdit, &Listed, Offer)> {
    if s.overlay.is_some() || !s.board_showing() {
        return None;
    }
    let key = s.board_key();
    let ui = s.boards.get(&key)?;
    let (id, edit) = ui.editing.as_ref().filter(|(_, edit)| edit.focused)?;
    let c = s.board(key)?.get(*id).filter(|c| matches!(c.kind, Kind::Note { .. }))?;
    let long = || ui.paper.is_none() && super::super::shown_height(s, key, c) >= LONG;
    Some((key, *id, edit, &ui.listed, offer(edit, &ui.listed).or_else(|| long().then_some(Offer::Page))?))
}

/// Whether `[x, y]` in the window is on what's offered.
pub(in crate::board::cards) fn under(s: &Molly, [x, y]: [f32; 2]) -> bool {
    offered(s).is_some_and(|(key, ..)| {
        s.boards.get(&key).is_some_and(|ui| {
            let [left, top, w, h] = ui.tools_at.get();
            (left..left + w).contains(&x) && (top..top + h).contains(&y)
        })
    })
}

/// What's offered to whoever is writing a note, over everything.
pub(crate) fn layer(s: &Molly, k: &Kit, dark: bool) -> Option<El> {
    let mc = &theme::colors(dark);
    let (key, id, edit, listed, offer) = offered(s)?;
    let shown = match &offer {
        Offer::Keys(at) => strip_of(key, id, &edit.text, at.clone(), mc).anchored(AT, Side::Top, Align::Center, AWAY),
        Offer::List(slash, hits) => list_of(key, id, &edit.text[slash.clone()], hits, listed, k, mc).anchored(
            AT,
            Side::Bottom,
            Align::Start,
            AWAY,
        ),
        Offer::Address(_) => strip("board-write-address", "Link", mc)
            .px(10.0)
            .role("status")
            .child(text("Paste where it goes, then press Return").font(k.ty.ui_compact).color(mc.text_muted))
            .anchored(AT, Side::Bottom, Align::Start, AWAY),
        Offer::Page => strip("board-write-page", "Note", mc)
            .child(
                tool_key("board-write-open", &icons::EXPAND, PAGE, &[], false, mc)
                    .on_press(move |s: &mut Molly| paper::open(s, key, id)),
            )
            .anchored(format!("board-card-{id}"), Side::Top, Align::End, AWAY),
    };
    let ui = s.boards.get(&key)?;
    Some(shown.anchored_unscaled().instant_changes().hit().preserve_focus_on_press(true).drawn_rect_into(&ui.tools_at))
}

fn strip_of(key: BoardKey, id: CardId, said: &str, at: Range<usize>, mc: &MollyColors) -> El {
    let wrap = |name, glyph, label, caps: &[&str], how: Wrap| {
        tool_key(name, glyph, label, caps, keys::has(said, at.clone(), how), mc)
            .on_press(move |s: &mut Molly| change(s, key, id, |text, at| Some(keys::wrapped(text, at, how))))
    };
    let now = keys::line(said, at.clone());
    let line = |name, glyph, label, to: Line| {
        let on = now == Some(to);
        tool_key(name, glyph, label, &[], on, mc).on_press(move |s: &mut Molly| {
            change(s, key, id, |text, at| Some(keys::turned(text, at, if on { Line::Plain } else { to })))
        })
    };
    let linked = tool_key("board-write-link", &icons::LINK, "Link", &["⌘", "K"], false, mc)
        .on_press(move |s: &mut Molly| change(s, key, id, keys::link));
    strip("board-write-keys", "Format", mc)
        .child(wrap("board-write-bold", &icons::BOLD, "Bold", &["⌘", "B"], Wrap::Bold))
        .child(wrap("board-write-italic", &icons::ITALIC, "Italic", &["⌘", "I"], Wrap::Italic))
        .child(wrap("board-write-strike", &icons::STRIKE, "Strike through", &["⇧", "⌘", "X"], Wrap::Strike))
        .child(wrap("board-write-code", &icons::CODE_FILE, "Code", &["⌘", "E"], Wrap::Code))
        .child(linked)
        .child(el().size(1.0, STRIP_H / 2.0).mx(4.0).shrink_by(0.0).fill(mc.card_edge))
        .child(line("board-write-heading", &icons::HEADING, "Heading", Line::Title(1)))
        .child(line("board-write-todo", &icons::TODO, "To-do", Line::Tick))
        .child(line("board-write-list-key", &icons::BULLETS, "Bullet list", Line::Dot))
}

fn list_of(
    key: BoardKey,
    id: CardId,
    said: &str,
    hits: &[&'static Item],
    listed: &Listed,
    k: &Kit,
    mc: &MollyColors,
) -> El {
    let on = if listed.said == said { listed.on.min(hits.len() - 1) } else { 0 };
    let rows = hits.iter().enumerate().map(|(n, item)| {
        let what = item.makes;
        crate::pages::composer::suggestion(format!("{LIST}-{n}"), item.name.into(), n == on, mc)
            .child(icon(item.glyph, theme::ICON_ROW).color(mc.text_muted))
            .child(text(item.name).font(k.ty.ui).color(mc.text).grow(1.0))
            .child(text(item.mark).font(k.ty.ui_compact).color(mc.text_muted))
            .on_press(move |s: &mut Molly| {
                change(s, key, id, |text, at| Some(made(text, slash(text, at.start)?, what)))
            })
    });
    col()
        .key(LIST)
        .role("listbox")
        .label("What this line is")
        .w(LIST_W)
        .padding(4.0)
        .gap(1.0)
        .radius(theme::RADIUS_PANEL)
        .fill(mc.popover_bg)
        .border(1.0, mc.card_edge)
        .box_shadow(mc.elevation.modal_contact)
        .box_shadow(mc.elevation.modal_ambient)
        .children(rows)
}

/// The row of the list Return would take, for the field to say.
pub(super) fn row(s: &Molly, key: BoardKey, edit: &TextEdit) -> Option<String> {
    let listed = &s.boards.get(&key)?.listed;
    let Offer::List(slash, hits) = offer(edit, listed)? else { return None };
    Some(format!("{LIST}-{}", if listed.said == edit.text[slash] { listed.on.min(hits.len() - 1) } else { 0 }))
}

#[cfg(test)]
mod tests;
