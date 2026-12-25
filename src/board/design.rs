//! What a person does with a design: asks for one, goes inside it to change its words and looks
//! or to try it, tunes what its page offers, and takes it along. Every change by hand makes a new
//! page (`design/store.rs`) and is one step of Undo; none of them needs a model.

mod letters;

use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;

use rune::Tx;
use rune_kit::{ColorInputState, Hsv};

use super::cards::design::{ASK_ROOM, NAME_H, field_key, wish_key, wish_of};
use super::input::{self, CANVAS, Tool};
use super::model::{Author, Card, CardId, Kind};
use super::{BoardKey, cards, view};
use crate::design::live::{self, Event, Inside, Part, Picked};
use crate::design::{DESKTOP, PHONE, PageId, STARTERS, Saving, TABLET, Trouble, source, store};
use crate::icons;
use crate::state::{Molly, Overlay};
use crate::thread::{ContextKind, ContextRef};

/// Smaller than this on the page, a design comes closer when someone goes inside it.
const NEAR: f32 = 360.0;
/// As much of an element's HTML as goes along with a request about it.
const SNIPPET: usize = 1_500;
/// Most pages whose problems are remembered.
const TROUBLED: usize = 100;
/// Most problems remembered of one page once it has loaded.
const LATER: usize = 5;

/// The sizes a design comes in.
pub(crate) fn sizes() -> [(&'static str, [f32; 2], &'static rune::Icon); 3] {
    [("Phone", PHONE, &icons::PHONE), ("Tablet", TABLET, &icons::TABLET), ("Desktop", DESKTOP, &icons::DESKTOP)]
}

/// A colour being chosen, and what for.
pub(crate) struct Coloring {
    pub what: Colored,
    pub hsv: Hsv,
    pub fields: ColorInputState,
}

impl Coloring {
    /// What a field that outlives its colour writes in.
    pub fn plain() -> Coloring {
        let hsv = Hsv::from_srgb8([128; 3]);
        Coloring { what: Colored::Token(String::new()), hsv, fields: ColorInputState::new(hsv) }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub(crate) enum Colored {
    /// One of the page's own values.
    Token(String),
    /// The picked element's words, or what's behind them.
    Words,
    Back,
}

/// The design `id` with the page it shows.
pub(crate) fn shown(s: &Molly, key: BoardKey, id: CardId) -> Option<(&Card, &PageId)> {
    let card = s.board(key)?.get(id)?;
    match &card.kind {
        Kind::Design { page: Some(page), .. } => Some((card, page)),
        _ => None,
    }
}

/// The design someone is inside, and the element picked in it.
pub(crate) fn picked(s: &Molly, key: BoardKey) -> Option<(CardId, &Picked)> {
    let (id, how) = s.boards.get(&key)?.inside?;
    Some((id, s.designs.live.picked((key, id)).filter(|_| how == Inside::Edit)?))
}

// ── Asking for one ──

/// Whether the agent has been asked for this design and is still at it.
pub(crate) fn on_its_way(s: &Molly, key: BoardKey, id: CardId) -> bool {
    s.boards.get(&key).is_some_and(|ui| ui.asked.contains(&id)) && at_work(s, key)
}

fn at_work(s: &Molly, key: BoardKey) -> bool {
    let busy = |t: &crate::thread::Thread| t.status == crate::thread::ThreadStatus::Working || !t.followups.is_empty();
    key.is_some_and(|id| s.turn_running(id) || s.threads.iter().any(|t| t.id == id && busy(t)))
}

/// Asks this chat's agent for the design that's written on card `id`. The words stay on the card
/// until there's a page, in case none comes.
pub(crate) fn wish(s: &mut Molly, key: BoardKey, id: CardId) {
    let said = s.window_text.get(&wish_key(key, id)).map(|edit| edit.text.trim().to_owned()).unwrap_or_default();
    let Some([w, h]) = s.board(key).and_then(|b| b.get(id)).map(|c| [c.w, c.h]).filter(|_| !said.is_empty()) else {
        return;
    };
    s.use_design();
    let words =
        format!("/{} {said}\n\nPut it in design {id} on the board, {w:.0} × {h:.0}.", crate::skills::DESIGN.name);
    let Some(chat) = s.tell_chat(key, words, Vec::new()) else { return };
    if key != Some(chat)
        && let Some(edit) = s.window_text.remove(&wish_key(key, id))
    {
        s.window_text.insert(wish_key(Some(chat), id), edit);
    }
    s.boards.entry(Some(chat)).or_default().asked.insert(id);
    s.pending_focus = Some(CANVAS);
}

/// What's written in the designs still to be made, by where it's kept.
pub(crate) fn wishes(s: &Molly) -> BTreeMap<&str, &str> {
    s.window_text
        .iter()
        .filter(|(name, edit)| {
            !edit.text.trim().is_empty()
                && wish_of(name)
                    .and_then(|(key, id)| s.board(key)?.get(id))
                    .is_some_and(|c| matches!(c.kind, Kind::Design { page: None, .. }))
        })
        .map(|(name, edit)| (name.as_str(), edit.text.as_str()))
        .collect()
}

/// Puts one of Molly's own pages in the empty design `id` and goes inside it, to make it one's own.
pub(crate) fn start_from(s: &mut Molly, key: BoardKey, id: CardId, starter: usize, tx: &mut Tx) {
    let Some((name, html)) = STARTERS.get(starter) else { return };
    let page = match s.designs.store.keep(html) {
        Ok(page) => page,
        Err(why) => return s.notify(format!("Couldn’t start this page: {why}")),
    };
    s.edit_board(key, Author::You, "Start design", |b| {
        let Some(Kind::Design { page: now @ None, title, .. }) = b.get_mut(id).map(|c| &mut c.kind) else { return };
        (*now, *title) = (Some(page), (*name).to_owned());
    });
    s.window_text.remove(&wish_key(key, id));
    // Without the engine there's nothing to go into yet, and the design says so itself.
    if crate::browser_view::unready(&s.browser).is_none() {
        enter(s, key, id, Inside::Edit, tx)
    } else {
        tx.focus(CANVAS, false)
    }
}

/// Lets go of what's no longer waited for. Called while the board shows.
pub(crate) fn settle(s: &mut Molly, key: BoardKey) -> bool {
    let Some(ui) = s.boards.get(&key) else { return false };
    // Someone is inside only while the design is what's selected, with no tool in hand.
    let gone = ui.inside.is_some_and(|(id, _)| {
        ui.tool != Tool::Select || ui.selected != BTreeSet::from([id]) || shown(s, key, id).is_none()
    });
    let done: Vec<CardId> =
        ui.asked.iter().copied().filter(|&id| !at_work(s, key) || shown(s, key, id).is_some()).collect();
    if gone {
        step_out(s, key);
    }
    for id in &done {
        if shown(s, key, *id).is_some() {
            s.window_text.remove(&wish_key(key, *id));
        }
        if let Some(ui) = s.boards.get_mut(&key) {
            ui.asked.remove(id);
        }
    }
    gone || !done.is_empty()
}

/// Puts HTML on the board as a design. Its id, or what's wrong with it, for a person.
pub(crate) fn add_page(
    s: &mut Molly,
    key: BoardKey,
    html: &str,
    name: Option<String>,
    near: Option<[f32; 2]>,
    tx: &mut Tx,
) -> Result<CardId, String> {
    // `whole` gives a page without a title one from its first heading. A file's name goes before that.
    let own = html;
    let html = source::whole(own);
    let page = s.designs.store.keep(&html).map_err(|why| format!("This page can’t go on the board: {why}"))?;
    let title = source::title(own).or(name).or_else(|| source::title(&html)).unwrap_or_default();
    let kind = Kind::Design { page: Some(page), title, was: Vec::new() };
    let id = input::put(s, key, vec![kind], near, "Add design", tx).first().copied().ok_or("The board is full.")?;
    input::fit_selected(s, key, tx);
    if !source::outside(&html).is_empty() {
        s.notify("Parts of this page come from the web. Designs run without it, so those are missing.");
    } else if let Some(file) = source::beside(&html).first() {
        s.notify(format!("This page needs other files, like {file}. A design is one file, so those are missing."));
    }
    Ok(id)
}

/// Whether pasted words are a page rather than words about one.
pub(crate) fn is_page(words: &str) -> bool {
    let start: String = words.trim_start().chars().take(15).collect::<String>().to_ascii_lowercase();
    start.starts_with("<!doctype html") || start.starts_with("<html")
}

pub(crate) fn is_page_file(path: &Path) -> bool {
    path.extension().is_some_and(|e| e.eq_ignore_ascii_case("html") || e.eq_ignore_ascii_case("htm"))
}

/// An HTML file as a page, named after the file when it has no title.
pub(crate) fn add_page_file(
    s: &mut Molly,
    key: BoardKey,
    path: &Path,
    near: Option<[f32; 2]>,
    tx: &mut Tx,
) -> Result<CardId, String> {
    let name = path.file_stem().map(|n| n.to_string_lossy().into_owned());
    let long = path.metadata().map_err(|_| "That file isn’t there any more.")?.len();
    if long > store::MAX_PAGE as u64 {
        return Err(format!("This page is {} KB. A design holds {} KB.", long / 1000, store::MAX_PAGE / 1000));
    }
    let html = file_page(path, |_| true).map_err(|e| format!("Couldn’t read that file. {e}"))?;
    add_page(s, key, &html, name, near, tx)
}

/// A design whose page is gone, as when its file was deleted.
const NOT_HERE: &str = "This page isn’t on this computer.";

/// The page in an HTML file, with its own styles, scripts and pictures in it as long as it still
/// fits. `may`: whether one of those files, by its real path, may be read.
pub(super) fn file_page(path: &Path, may: impl Fn(&Path) -> bool) -> std::io::Result<String> {
    let html = letters::page(&std::fs::read(path)?);
    let whole = source::gathered(&html, &|url| own_file(path.parent()?, url, &may));
    Ok(if whole.len() <= store::MAX_PAGE { whole } else { html })
}

/// What a page's own address stands for: a file in its folder, or in one below it.
fn own_file(folder: &Path, url: &str, may: &impl Fn(&Path) -> bool) -> Option<Vec<u8>> {
    let url = url.split(['?', '#']).next()?.trim();
    if url.is_empty() || url.starts_with("//") || url.split('/').next()?.contains(':') {
        return None;
    }
    let name = url.trim_start_matches('/').replace("%20", " ");
    if crate::other_computers::outside(&folder.join(&name), Some(folder)) {
        return None;
    }
    let folder = folder.canonicalize().ok()?;
    let file = folder
        .join(name)
        .canonicalize()
        .ok()
        .filter(|file| file.starts_with(&folder) && file.is_file() && may(file))?;
    if file.metadata().ok()?.len() > store::MAX_PAGE as u64 {
        return None;
    }
    std::fs::read(file).ok()
}

// ── Inside ──

/// Goes inside a design, or from trying it to editing it and back.
pub(crate) fn enter(s: &mut Molly, key: BoardKey, id: CardId, how: Inside, tx: &mut Tx) {
    let Some(card) = shown(s, key, id).map(|(c, _)| c.clone()) else { return };
    let rect = card.rect();
    if let Some((why, _)) = crate::browser_view::unready(&s.browser) {
        // It can be tried in the person's own browser.
        return if how == Inside::Try { open_outside(s, key, id, tx) } else { s.notify(why) };
    }
    cards::finish_editing(s, key);
    if s.boards.get(&key).and_then(|ui| ui.inside).is_some_and(|now| now != (id, how)) {
        step_out(s, key);
    }
    let Some(ui) = s.boards.get_mut(&key) else { return };
    (ui.selected, ui.inside, ui.tool) = (BTreeSet::from([id]), Some((id, how)), Tool::Select);
    let seen = ui.seen();
    let all = [[rect[0], rect[1]], [rect[0] + rect[2], rect[1] + rect[3]]]
        .into_iter()
        .all(|p| super::model::contains(seen, p));
    if (!all && rect[2].min(rect[3]) * ui.zoom.scale() < NEAR || !super::model::overlaps(seen, rect))
        && let Some(v) = input::fitting_all(std::iter::once(&card), ui, 1.0)
    {
        ui.look(v, tx);
    }
    tx.focus(live::focus_key((key, id)), false);
    s.say(if how == Inside::Edit {
        "Editing. The arrow keys go through the page’s parts, Return changes words, Escape comes out."
    } else {
        "Trying it. Escape comes out."
    });
}

/// Leaves the design someone is inside; the board has the keys again.
pub(crate) fn step_out(s: &mut Molly, key: BoardKey) {
    let Some((id, _)) = s.boards.get_mut(&key).and_then(|ui| {
        ui.color = None;
        ui.inside.take()
    }) else {
        return;
    };
    s.designs.live.unpick(&mut s.browser.pages, (key, id));
    close_element(s);
}

/// The first of the keys beside what's picked, or of the design's own when nothing is.
pub(crate) fn first_key(s: &Molly, key: BoardKey) -> &'static str {
    let Some((_, p)) = picked(s, key) else { return view::DONE_KEY };
    match p.n {
        Some(_) if p.look.words => "board-words-smaller",
        Some(_) if !p.look.art => view::COLOR_KEY,
        Some(_) if !p.look.run => view::LOOK_KEY,
        Some(_) => view::PART_KEY,
        None if p.around => view::PART_KEY,
        None => "board-change",
    }
}

/// What a picked part is, for a screen reader.
fn spoken(p: &Picked) -> String {
    let what = match p.tag.as_str() {
        "h1" | "h2" | "h3" | "h4" | "h5" | "h6" => "Heading",
        "a" => "Link",
        "button" | "summary" => "Button",
        "img" | "svg" | "picture" | "canvas" | "video" => "Picture",
        "input" | "textarea" | "select" => "Field",
        "ul" | "ol" | "dl" => "List",
        _ if p.look.words => "Text",
        _ => "Part",
    };
    let said: String = p.text.chars().take(80).collect();
    if said.is_empty() { what.into() } else { format!("{what}: {said}") }
}

/// Closes the menus of a picked element, which is another one now or gone.
fn close_element(s: &mut Molly) {
    if matches!(s.overlay, Some(Overlay::BoardColor | Overlay::BoardLook | Overlay::BoardPart)) {
        s.overlay = None;
    }
}

/// Shows another page in design `id`. Pages made by hand follow each other as one: the last of
/// them, and what an agent made before them, are what's worth going back to.
fn turn_to(s: &mut Molly, key: BoardKey, id: CardId, page: PageId, what: &'static str) {
    let ours = shown(s, key, id).is_some_and(|(_, now)| s.boards.get(&key).is_some_and(|ui| ui.by_hand.contains(now)));
    let now = page.clone();
    s.edit_board(key, Author::You, what, |b| {
        let Some(Kind::Design { page, was, .. }) = b.get_mut(id).map(|c| &mut c.kind) else { return };
        was.retain(|p| *p != now);
        was.extend(page.replace(now).filter(|_| !ours));
    });
    if let Some(ui) = s.boards.get_mut(&key) {
        ui.by_hand.insert(page);
    }
}

/// The page design `id` shows, as it's written.
fn written(s: &mut Molly, key: BoardKey, id: CardId) -> Result<(PageId, std::sync::Arc<str>), String> {
    let page = shown(s, key, id).map(|(_, page)| page.clone()).ok_or("That design is gone.")?;
    let html = s.designs.store.html(&page).ok_or(NOT_HERE)?;
    Ok((page, html))
}

/// Keeps a page changed by hand that already runs as it is now.
fn change(
    s: &mut Molly,
    key: BoardKey,
    id: CardId,
    what: &'static str,
    with: impl FnOnce(&str) -> Result<String, String>,
) -> Result<(), String> {
    let (page, html) = written(s, key, id)?;
    let made = s.designs.store.keep(&with(&html)?)?;
    if made == page {
        return Ok(());
    }
    s.designs.live.became((key, id), made.clone());
    turn_to(s, key, id, made, what);
    Ok(())
}

/// Shows an earlier page again. The one it takes over from is kept in its place.
pub(crate) fn go_back(s: &mut Molly, key: BoardKey, id: CardId, page: PageId) {
    if let Some(ui) = s.boards.get_mut(&key) {
        ui.by_hand.clear();
    }
    turn_to(s, key, id, page, "Earlier version");
    if let Some(ui) = s.boards.get_mut(&key) {
        ui.by_hand.clear();
    }
}

pub(crate) fn resize(s: &mut Molly, key: BoardKey, id: CardId, [w, h]: [f32; 2], tx: &mut Tx) {
    s.edit_board(key, Author::You, "Resize", |b| {
        if let Some(c) = b.get_mut(id) {
            (c.w, c.h) = (w, h);
        }
    });
    tx.instant();
}

/// One of the page's own values, as it's dragged and, `done`, for good.
pub(crate) fn tune(s: &mut Molly, key: BoardKey, id: CardId, name: &str, value: String, done: bool) {
    s.designs.live.set_token(&mut s.browser.pages, (key, id), name, &value);
    let Some(ui) = s.boards.get_mut(&key) else { return };
    ui.tuning = (!done).then(|| (name.to_owned(), value.clone()));
    if !done {
        return;
    }
    if let Err(why) = change(s, key, id, "Adjust design", |html| source::set_token(html, name, &value)) {
        s.notify(why);
    }
}

/// How the picked element looks, as it's chosen and, `done`, for good.
pub(crate) fn restyle(s: &mut Molly, key: BoardKey, prop: &str, value: String, done: bool) {
    let Some((id, n)) = picked(s, key).and_then(|(id, p)| Some((id, p.n?))) else { return };
    s.designs.live.set_style(&mut s.browser.pages, (key, id), n, prop, Some(&value));
    if !done {
        return;
    }
    if let Err(why) = change(s, key, id, "Restyle", |html| source::set_style(html, n, prop, Some(&value))) {
        s.designs.live.set_style(&mut s.browser.pages, (key, id), n, prop, None);
        s.notify(why);
    }
}

/// The picked words a step larger or smaller.
pub(crate) fn scale_words(s: &mut Molly, key: BoardKey, larger: bool) {
    let Some(now) = picked(s, key).map(|(_, p)| p.look.font).filter(|now| *now > 0.0) else { return };
    let to = if larger { (now * 1.125).max(now + 1.0).round() } else { (now / 1.125).min(now - 1.0).round() };
    restyle(s, key, "font-size", format!("{}px", to.clamp(6.0, 400.0)), true);
}

/// The steps a length is chosen in.
const LENGTHS: [f32; 16] = [0.0, 2.0, 4.0, 6.0, 8.0, 12.0, 16.0, 20.0, 24.0, 32.0, 40.0, 48.0, 64.0, 80.0, 96.0, 128.0];

/// The next length up or down from `now`, if there is one.
pub(crate) fn step(now: f32, up: bool) -> Option<f32> {
    if up {
        LENGTHS.into_iter().find(|to| *to > now + 0.5)
    } else {
        LENGTHS.into_iter().rev().find(|to| *to < now - 0.5)
    }
}

/// How round the next corners are: past half of `least`, the element's shorter side, they can't
/// be rounder.
pub(crate) fn rounder(now: Option<f32>, least: f32, up: bool) -> Option<f32> {
    let full = least / 2.0;
    let now = now.unwrap_or(0.0);
    if !up {
        return step(now.min(full), false);
    }
    if now >= full {
        return None;
    }
    Some(step(now, true).filter(|to| *to < full).unwrap_or(ROUND))
}

/// Corners as round as they get at any size.
const ROUND: f32 = 999.0;

/// The space inside an element's edges a step wider or narrower, all of them by as much. None:
/// there's none left to take.
pub(crate) fn inset(now: [f32; 4], wider: bool) -> Option<[f32; 4]> {
    let least = now.into_iter().fold(f32::MAX, f32::min);
    // Where one side has none, the others can still give theirs up.
    let from = if wider || least > 0.0 { least } else { now.into_iter().fold(0.0, f32::max) };
    let by = step(from, wider)? - from;
    Some(now.map(|side| (side + by).max(0.0)))
}

/// Four sides as CSS writes them.
pub(crate) fn sides([top, right, foot, left]: [f32; 4]) -> String {
    let px = |v: f32| format!("{}px", (v * 10.0).round() / 10.0);
    match () {
        _ if top == foot && left == right && top == left => px(top),
        _ if top == foot && left == right => format!("{} {}", px(top), px(left)),
        _ => [top, right, foot, left].map(px).join(" "),
    }
}

/// Does something with the picked element whole: takes it out, puts a second one after it, or has
/// it trade places with the one before or after it. The page then loads as it's written now.
pub(crate) fn rearrange(s: &mut Molly, key: BoardKey, part: Part) {
    let Some((id, p)) = picked(s, key) else { return };
    let (Some(n), tag, beside) = (p.n, p.tag.clone(), if part == Part::Before { p.before } else { p.after }) else {
        return;
    };
    let made = written(s, key, id).and_then(|(_, html)| match part {
        Part::Remove => source::remove(&html, n).map(|html| (html, None)),
        Part::Copy => source::copy(&html, n).map(|(html, at)| (html, Some(at))),
        Part::Before | Part::After => {
            source::swap(&html, n, beside.ok_or("There’s nothing there to trade places with.")?)
                .map(|(html, at)| (html, Some(at)))
        }
    });
    let page = made.and_then(|(html, at)| Ok((s.designs.store.keep(&html)?, at)));
    let (page, at) = match page {
        Ok(made) => made,
        Err(why) => return s.notify(why),
    };
    // It goes at once, not when the page has loaded.
    if part == Part::Remove {
        s.designs.live.set_style(&mut s.browser.pages, (key, id), n, "display", Some("none"));
    }
    s.designs.live.unpick(&mut s.browser.pages, (key, id));
    if let Some(at) = at {
        s.designs.live.pick_next((key, id), at, &tag);
    }
    close_element(s);
    turn_to(
        s,
        key,
        id,
        page,
        match part {
            Part::Remove => "Remove element",
            Part::Copy => "Duplicate element",
            _ => "Move element",
        },
    );
}

/// Picks what the picked element is in.
pub(crate) fn pick_around(s: &mut Molly, key: BoardKey) {
    if let Some((id, _)) = picked(s, key) {
        s.designs.live.pick_around(&mut s.browser.pages, (key, id));
    }
}

// ── Colours ──

pub(crate) fn start_color(s: &mut Molly, key: BoardKey, what: Colored, value: &str) {
    let hsv = Hsv::from_srgb8(source::color(value).unwrap_or([128; 3]));
    let Some(ui) = s.boards.get_mut(&key) else { return };
    let open = ui.color.take().is_some_and(|c| c.what == what);
    if !open {
        ui.color = Some(Coloring { what, hsv, fields: ColorInputState::new(hsv) });
    }
}

pub(crate) fn set_color(s: &mut Molly, key: BoardKey, id: CardId, hsv: Hsv, done: bool) {
    let Some(color) = s.boards.get_mut(&key).and_then(|ui| ui.color.as_mut()) else { return };
    color.hsv = hsv;
    let prop = match color.what.clone() {
        Colored::Token(name) => return tune(s, key, id, &name, hsv.hex(), done),
        Colored::Words => "color",
        Colored::Back => "background-color",
    };
    // A colour the page names stays that name, so it's tuned with the rest.
    let named = done.then(|| palette(s, key, id).into_iter().find(|(_, own)| own.hex() == hsv.hex())).flatten();
    restyle(s, key, prop, named.map_or_else(|| hsv.hex(), |(name, _)| format!("var({name})")), done);
}

/// The colours the page itself names.
pub(crate) fn palette(s: &Molly, key: BoardKey, id: CardId) -> Vec<(String, Hsv)> {
    let html = shown(s, key, id).and_then(|(_, page)| s.designs.store.html(page));
    html.map(|html| source::tokens(&html))
        .unwrap_or_default()
        .into_iter()
        .filter(|t| t.kind == source::TokenKind::Color)
        .filter_map(|t| Some((t.name, Hsv::from_srgb8(source::color(&t.value)?))))
        .collect()
}

// ── Telling an agent ──

/// Where the request about a picked element is kept while it's written.
pub(crate) fn change_key(key: BoardKey) -> String {
    format!("board-change-{}", key.unwrap_or(0))
}

/// A design, or one element of it, as something to tell the agent whose board it's on.
pub(crate) fn about(s: &Molly, key: BoardKey, id: CardId, element: Option<&Picked>) -> Option<ContextRef> {
    let (card, page) = shown(s, key, id)?;
    let (name, file) = (cards::title(s, card), s.designs.store.file(page)?);
    let mut body = format!("Design {id} on this chat's board: “{name}”");
    body.push_str(&format!(", {:.0} × {:.0}.\nIts page: {}", card.w, card.h, file.display()));
    body.push_str("\nChange it with board_edit: set, with find and replace. Never write to the file.");
    let Some(p) = element else { return Some(ContextRef::new(ContextKind::Page, name, "Design", body)) };
    let text = p.text.split_whitespace().collect::<Vec<_>>().join(" ");
    let short: String = text.chars().take(40).collect();
    let title = if text.is_empty() { p.tag.clone() } else { format!("{} “{}”", p.tag, short.trim_end()) };
    body.push_str(&format!("\nElement: {} (`{}`)", p.tag, p.selector));
    if !text.is_empty() {
        body.push_str(&format!("\nText: “{text}”"));
    }
    let html = s.designs.store.html(page).and_then(|html| source::snippet(&html, p.n?, SNIPPET));
    if let Some(html) = html {
        body.push_str(&format!("\nIts HTML:\n{html}"));
    }
    Some(ContextRef::new(ContextKind::Element, title, name, body))
}

/// Sends what's written about the picked element, or puts it in the chat box with the rest.
pub(crate) fn ask(s: &mut Molly, key: BoardKey, to_box: bool) {
    let Some(about) = picked(s, key).and_then(|(id, p)| about(s, key, id, Some(p))) else { return };
    let said = s.window_text.get(&change_key(key)).map(|edit| edit.text.trim().to_owned()).unwrap_or_default();
    if said.is_empty() && !to_box {
        return;
    }
    if to_box {
        s.keep_context(about, &said);
        s.say("Added to the chat box");
    } else if s.tell_chat(key, said, vec![about]).is_none() {
        return;
    }
    s.window_text.remove(&change_key(key));
    if let Some((id, _)) = s.boards.get(&key).and_then(|ui| ui.inside) {
        s.designs.live.unpick(&mut s.browser.pages, (key, id));
    }
}

/// Whether something went wrong when a design's page ran.
pub(crate) fn broken(s: &Molly, c: &Card) -> bool {
    matches!(&c.kind, Kind::Design { page: Some(page), .. } if s.designs.trouble.contains_key(page))
}

/// Puts the caret in a design's name, over it.
pub(crate) fn rename(s: &mut Molly, key: BoardKey, id: CardId, tx: &mut Tx) {
    step_out(s, key);
    input::write(s, key, id, tx);
    // A new name takes the place of the old one, which most often came from the page.
    if let Some((_, edit)) = s.boards.get_mut(&key).and_then(|ui| ui.editing.as_mut()) {
        edit.set_selection(0, edit.text.len());
    }
}

/// Asks the agent to put right what went wrong when the page ran.
pub(crate) fn ask_to_fix(s: &mut Molly, key: BoardKey, id: CardId) {
    let lines =
        shown(s, key, id).and_then(|(_, page)| s.designs.trouble.get(page)).map(|trouble| trouble.lines().join("\n"));
    let Some((lines, about)) = lines.zip(about(s, key, id, None)) else { return };
    s.tell_chat(key, format!("Fix what goes wrong when this page runs:\n{lines}"), vec![about]);
}

// ── Taking it along ──

fn file_name(s: &Molly, c: &Card, kind: &str) -> String {
    as_file(&cards::title(s, c), kind)
}

/// A name as a file's, on any system.
pub(super) fn as_file(name: &str, kind: &str) -> String {
    let name: String =
        name.chars().map(|c| if r#"/\:*?"<>|"#.contains(c) || c.is_control() { '-' } else { c }).take(80).collect();
    format!("{}.{kind}", name.trim_matches(['.', ' ']))
}

pub(crate) fn save(s: &mut Molly, key: BoardKey, id: CardId, tx: &mut Tx) {
    let Some((c, page)) = shown(s, key, id) else { return };
    let (name, html) = (file_name(s, c, "html"), s.designs.store.html(page));
    let Some(html) = html else { return s.notify(NOT_HERE) };
    Molly::ask_where_to_save("Save as HTML", name, tx, move |s, path| {
        let Some(path) = path else { return };
        if let Err(e) = crate::whole_file::write(&path, html.as_bytes()) {
            s.notify(format!("Couldn’t save the page. {e}"));
        }
    });
}

/// Whether there can be a browser to take a page's picture with.
pub(crate) fn can_picture(s: &Molly) -> bool {
    *s.browser.pages.state() != ::browser::State::Unsupported
}

/// Saves all of the page as a picture. It's taken while the person says where to.
pub(crate) fn save_picture(s: &mut Molly, key: BoardKey, id: CardId, tx: &mut Tx) {
    let Some((name, page, size)) =
        shown(s, key, id).map(|(c, page)| (file_name(s, c, "png"), page.clone(), [c.w, c.h]))
    else {
        return;
    };
    s.designs.live.whole_picture_of(page.clone(), size);
    s.designs.saving = Some(Saving { page: page.clone(), screens: None, to: None });
    Molly::ask_where_to_save("Save as picture", name, tx, move |s, path| {
        let Some(saving) = s.designs.saving.as_mut().filter(|saving| saving.page == page) else { return };
        saving.to = path;
        if saving.to.is_some() {
            s.keep_saved();
        } else {
            s.designs.saving = None;
        }
    });
}

/// The whole page out of its screenfuls. The last one lies partly over the one before.
fn joined(screens: &[live::Screen]) -> Result<Vec<u8>, String> {
    if let [one] = screens {
        return Ok(one.png.clone());
    }
    let read = |screen: &live::Screen| {
        image::load_from_memory(&screen.png).map(|picture| picture.into_rgb8()).map_err(|e| e.to_string())
    };
    let last = screens.last().ok_or("There was nothing to see.")?;
    let end = read(last)?;
    let mut page = image::RgbImage::new(end.width(), last.top + end.height());
    for screen in &screens[..screens.len() - 1] {
        image::imageops::replace(&mut page, &read(screen)?, 0, screen.top.into());
    }
    image::imageops::replace(&mut page, &end, 0, last.top.into());
    let mut png = Vec::new();
    page.write_to(&mut std::io::Cursor::new(&mut png), image::ImageFormat::Png).map_err(|e| e.to_string())?;
    Ok(png)
}

/// Opens the page in the person's own browser.
pub(crate) fn open_outside(s: &mut Molly, key: BoardKey, id: CardId, tx: &mut Tx) {
    let Some((_, page)) = shown(s, key, id) else { return };
    let path = s.designs.store.html(page).and_then(|_| s.designs.store.file(page)).filter(|path| path.is_file());
    let Some(path) = path else { return s.notify(NOT_HERE) };
    if tx.open_path(path).is_err() {
        s.notify("Couldn’t open your browser.");
    }
}

/// Takes pictures of the earlier pages that have none, for the list of them.
pub(crate) fn picture_versions(s: &mut Molly, key: BoardKey, id: CardId) {
    let Some(card) = s.board(key).and_then(|b| b.get(id)) else { return };
    let Kind::Design { was, .. } = &card.kind else { return };
    let (size, was) = ([card.w, card.h], was.clone());
    for page in was.into_iter().rev().take(view::VERSIONS) {
        if s.designs.store.pictured(&page, size).is_none() {
            s.designs.live.picture_of(page, size);
        }
    }
}

impl Molly {
    /// Writes the picture of a page once it's taken and has somewhere to go.
    fn keep_saved(&mut self) {
        let Some(Saving { screens: Some(screens), to: Some(path), .. }) =
            self.designs.saving.take_if(|saving| saving.screens.is_some() && saving.to.is_some())
        else {
            return;
        };
        self.spawn_job(move || {
            let kept =
                joined(&screens).and_then(|png| crate::whole_file::write(&path, &png).map_err(|e| e.to_string()));
            Box::new(move |s: &mut Molly| {
                if let Err(e) = kept {
                    s.notify(format!("Couldn’t save the picture. {e}"))
                }
            })
        });
    }

    /// What the running pages had to say. Called from `poll_browser`.
    pub(crate) fn design_events(&mut self, events: Vec<Event>, _: &mut Tx) {
        for event in events {
            match event {
                Event::Pictured { page, size, png } => {
                    let Some(path) = self.designs.store.picture(&page, size) else { continue };
                    self.spawn_job(move || {
                        let kept = path.parent().is_some_and(|dir| std::fs::create_dir_all(dir).is_ok())
                            && store::write(&path, &png).is_ok();
                        Box::new(move |s: &mut Molly| {
                            if kept {
                                s.designs.store.have_picture(&page, size)
                            }
                        })
                    });
                }
                Event::NoPicture { .. } => {}
                Event::Whole { page, screens } => {
                    let Some(saving) = self.designs.saving.as_mut().filter(|saving| saving.page == page) else {
                        continue;
                    };
                    match screens {
                        Ok(screens) => {
                            saving.screens = Some(screens);
                            self.keep_saved();
                        }
                        Err(why) => {
                            self.designs.saving = None;
                            self.notify(format!("Couldn’t save the picture. {why}"));
                        }
                    }
                }
                Event::Picked { at: (key, _), picked } => {
                    if let Some(picked) = picked {
                        self.say(spoken(&picked));
                    }
                    if let Some(ui) = self.boards.get_mut(&key) {
                        ui.color = None;
                    }
                    close_element(self);
                }
                Event::Typed { at: (key, id), n, was, text } => {
                    if let Err(why) = change(self, key, id, "Edit text", |html| source::set_words(html, n, &was, &text))
                    {
                        self.designs.live.reload((key, id));
                        self.notify(why);
                    }
                }
                Event::Trouble { page, lines, .. } => {
                    self.trouble_in(page, |trouble| trouble.loading = lines);
                }
                Event::Wrong { page, line } => self.trouble_in(page, |trouble| {
                    if trouble.later.len() < LATER && !trouble.lines().contains(&line.as_str()) {
                        trouble.later.push(line);
                    }
                }),
            }
        }
    }

    fn trouble_in(&mut self, page: PageId, change: impl FnOnce(&mut Trouble)) {
        let all = &mut self.designs.trouble;
        if all.len() >= TROUBLED && !all.contains_key(&page) {
            all.clear();
        }
        let mut trouble = all.remove(&page).unwrap_or_default();
        change(&mut trouble);
        if trouble != Trouble::default() {
            all.insert(page, trouble);
        }
    }

    /// Puts an HTML file of chat `thread` on its board, and turns to it.
    pub(crate) fn add_design_file(&mut self, thread: usize, path: &str, tx: &mut Tx) -> Result<(), String> {
        let key = Some(thread);
        if self.board(key).is_none() {
            return Err("That chat isn’t here any more.".into());
        }
        add_page_file(self, key, Path::new(path), None, tx)?;
        if self.board_key() == key {
            self.show_board(true);
        }
        Ok(())
    }
}

/// Puts an empty design near a spot, or in the middle of what's in sight, to say what it should be.
pub(crate) fn add(s: &mut Molly, key: BoardKey, near: Option<[f32; 2]>, tx: &mut Tx) {
    let kind = Kind::Design { page: None, title: String::new(), was: Vec::new() };
    if let Some(&id) = input::put(s, key, vec![kind], near, "Add design", tx).first() {
        begin(s, key, id, tx);
    }
}

/// Readies a design just put down: all of it in sight, or as much as leaves room to write in it,
/// and the caret in the line that asks for it.
pub(crate) fn begin(s: &mut Molly, key: BoardKey, id: CardId, tx: &mut Tx) {
    let Some([x, y, w, h]) = s.board(key).and_then(|b| b.get(id)).map(Card::rect) else { return };
    input::place(s, key, tx);
    if let Some(ui) = s.boards.get_mut(&key) {
        ui.selected = BTreeSet::from([id]);
        // Its name stands over it.
        let named = [x, y - 2.0 * NAME_H, w, h + 2.0 * NAME_H];
        let mut view = input::fitting(named, ui);
        let (scale, middle) = (view.scale.max(ASK_ROOM[0] / w).min(1.0), named[1] + named[3] / 2.0);
        (view.scale, view.y) = (scale, middle + (view.y - middle) * view.scale / scale);
        ui.look(view, tx);
    }
    tx.focus(field_key(id), true);
}

/// Another size for a design that's still to be made, ready to be written in as before.
pub(crate) fn begin_as(s: &mut Molly, key: BoardKey, id: CardId, size: [f32; 2], tx: &mut Tx) {
    resize(s, key, id, size, tx);
    begin(s, key, id, tx);
}

#[cfg(test)]
#[path = "design_tests.rs"]
mod tests;
