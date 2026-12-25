//! What goes along with a message, as equal squares: a picture fills its own, and anything else
//! is a small coloured page with its name along the bottom. The chat box, the message it went
//! with, a docked chat's box and the queue all draw the same ones.

use std::cell::RefCell;
use std::collections::HashMap;

use crate::streamer::{self, one_line, text};
use rune::{El, Icon, SurfaceFit, col, icon, row};
use rune_kit::{Kit, Spinner};

use crate::file_kinds::{FileKind, size_label};
use crate::icons;
use crate::state::{ChipRef, Molly};
use crate::theme::{self, Mark, MollyColors};
use crate::thread::{Attachment, ContextKind, ContextRef};

/// A tile's side.
pub(crate) const SIDE: f32 = 10.0 * theme::GUTTER;
/// Room for a name between the tile's insets.
const NAME_W: f32 = SIDE - 2.0 * theme::GUTTER;
/// The longest side a tile's picture is decoded at: twice the tile, so a 2:1 crop stays sharp.
const DECODE: f32 = 2.0 * SIDE;
/// Past this shape a crop would show a meaningless middle, so the whole picture shows small.
const CROP_LIMIT: f32 = 3.0;
/// The mark on a queued message's row.
const SMALL: f32 = 20.0;

/// What the app keeps for the tiles between frames.
#[derive(Default)]
pub struct Tiles {
    /// Sizes already read, so drawing the box doesn't ask the disk about each file every time.
    sizes: RefCell<HashMap<String, Option<u64>>>,
    /// How each name breaks over its two lines, at a text size.
    names: RefCell<HashMap<(String, u32), (String, Option<String>)>>,
    /// The draft last drawn and how much context and how many files it held, to notice an arrival.
    seen: (Option<usize>, usize, usize),
}

impl Tiles {
    /// Another draft came into the box: what it already holds is no arrival.
    pub(crate) fn settle(&mut self, chat: Option<usize>, context: usize, files: usize) {
        self.seen = (chat, context, files);
    }
}

enum Face {
    Picture(rune::Image),
    Mark(&'static Icon, Mark),
    /// `quiet` where nothing waits for the file, as a message does.
    Missing {
        quiet: bool,
    },
}

/// One tile's contents: what it draws, and the words behind it.
struct Tile {
    face: Face,
    /// Its name, and a second line for the rest of it or for where it's from (quieter).
    name: String,
    second: Option<(String, bool)>,
    /// Name, kind and size, in full: the tooltip, and what a screen reader says.
    full: String,
}

/// The mark for a file by its name.
fn file_mark(name: &str) -> (&'static Icon, Mark) {
    let kind = FileKind::of(name);
    let ext = name.rsplit_once('.').map(|(_, e)| e.to_ascii_lowercase()).unwrap_or_default();
    let mark = match kind {
        FileKind::Raster | FileKind::Converted | FileKind::Svg => Mark::Teal,
        FileKind::Pdf => Mark::Red,
        FileKind::Document if matches!(ext.as_str(), "xls" | "xlsx" | "numbers" | "ods") => Mark::Green,
        FileKind::Document => Mark::Blue,
        FileKind::Text if matches!(ext.as_str(), "csv" | "tsv") => Mark::Green,
        FileKind::Text
            if rune_kit::syntax::lang_for_path(name).is_some() && !matches!(ext.as_str(), "md" | "markdown") =>
        {
            Mark::Blue
        }
        FileKind::Video | FileKind::Audio => Mark::Purple,
        FileKind::Archive | FileKind::Font | FileKind::Text | FileKind::Binary => Mark::Grey,
    };
    let glyph = match kind {
        FileKind::Video => &icons::PLAY,
        // The page is drawn already: words need lines on it, not a second page.
        FileKind::Pdf | FileKind::Document | FileKind::Text | FileKind::Font | FileKind::Binary
            if !std::ptr::eq(kind.icon(name), &raw const icons::CODE_FILE) =>
        {
            &icons::LINES
        }
        _ => kind.icon(name),
    };
    (glyph, mark)
}

fn context_mark(kind: ContextKind) -> (&'static Icon, Mark) {
    let mark = match kind {
        ContextKind::Page | ContextKind::Element | ContextKind::Selection => Mark::Teal,
        ContextKind::PullRequest => Mark::Purple,
        ContextKind::Diff => Mark::Green,
        ContextKind::File => Mark::Blue,
        ContextKind::Terminal | ContextKind::Log => Mark::Slate,
        ContextKind::Annotation | ContextKind::Board => Mark::Orange,
        ContextKind::Pasted => Mark::Grey,
    };
    let glyph = if kind == ContextKind::File { &icons::CODE_FILE } else { icons::context_icon(kind) };
    (glyph, mark)
}

/// A name on two lines, as the Finder writes one: the start on the first, the end on the second
/// with whatever is missing in between marked, so names that differ only at the end stay apart.
fn name_lines(name: &str, room: f32, style: rune::TextStyle) -> (String, Option<String>) {
    let fits = |words: &str| rune::text::advance(words, style) <= room;
    if fits(name) {
        return (name.to_owned(), None);
    }
    let at: Vec<usize> = name.char_indices().map(|(at, _)| at).chain([name.len()]).collect();
    let mut cut = (1..at.len()).take_while(|&n| fits(&name[..at[n]])).last().unwrap_or(1);
    // Break after a word when one ends near the edge.
    if let Some(end) = (1..cut).rev().take(4).find(|&n| name[..at[n]].ends_with(['-', '_', ' ', '.'])) {
        cut = end;
    }
    let (head, rest) = name.split_at(at[cut]);
    if fits(rest.trim()) {
        return (head.trim_end().to_owned(), Some(rest.trim().to_owned()));
    }
    let end = (cut..at.len()).rev().map(|n| format!("…{}", &name[at[n]..])).take_while(|end| fits(end)).last();
    (head.trim_end().to_owned(), end)
}

/// `name_lines` for this tile's label, worked out once for each name.
fn label_lines(s: &Molly, name: &str, k: &Kit) -> (String, Option<String>) {
    let style = k.ty.small;
    s.tiles
        .names
        .borrow_mut()
        .entry((name.to_owned(), style.size.to_bits()))
        .or_insert_with(|| name_lines(name, NAME_W, style))
        .clone()
}

fn bytes(s: &Molly, path: &str) -> Option<u64> {
    *s.tiles.sizes.borrow_mut().entry(path.to_owned()).or_insert_with(|| std::fs::metadata(path).ok().map(|m| m.len()))
}

/// A file's name as people read it. A line break in it would take a line of its own, and a mark that
/// turns the reading order around can make a program's name end like a picture's.
fn readable(name: &str) -> String {
    name.chars()
        .filter(|c| !matches!(c, '\u{202a}'..='\u{202e}' | '\u{2066}'..='\u{2069}'))
        .map(|c| if c.is_control() { ' ' } else { c })
        .collect()
}

fn file_tile(s: &Molly, f: &Attachment, k: &Kit) -> Tile {
    file_or_missing(s, f, s.missing_attachments.contains(&f.path), k)
}

fn file_or_missing(s: &Molly, f: &Attachment, missing: bool, k: &Kit) -> Tile {
    let whole = readable(&f.name);
    if f.is_folder() {
        let (name, rest) = label_lines(s, &streamer::plain(&whole), k);
        let full = format!("{whole} · {}", if missing { "Folder can’t be found" } else { "Folder" });
        let face = if missing { Face::Missing { quiet: false } } else { Face::Mark(&icons::FOLDER, Mark::Blue) };
        return Tile { face, name, second: rest.map(|rest| (rest, false)), full };
    }
    let kind = FileKind::of(&f.name);
    let drawn = f.image.is_some() || matches!(kind, FileKind::Raster | FileKind::Svg);
    let picture = (drawn && !missing).then(|| s.picture(&f.path, DECODE)).filter(|image| image.error().is_none());
    let (glyph, mark) = file_mark(&f.name);
    let what = kind.label(&f.name);
    let full = if missing {
        format!("{whole} · {what} · File can’t be found")
    } else {
        [Some(whole.clone()), Some(what), bytes(s, &f.path).map(size_label)]
            .into_iter()
            .flatten()
            .collect::<Vec<_>>()
            .join(" · ")
    };
    // An address cut over two lines can't be covered, so it's said.
    let (name, rest) = label_lines(s, &streamer::plain(&whole), k);
    Tile {
        face: if missing {
            Face::Missing { quiet: false }
        } else {
            picture.map_or(Face::Mark(glyph, mark), Face::Picture)
        },
        name,
        second: rest.map(|rest| (rest, false)),
        full,
    }
}

fn context_tile(s: &Molly, ctx: &ContextRef, k: &Kit) -> Tile {
    let (glyph, mark) = context_mark(ctx.kind);
    let title = ctx.title.trim();
    let last = |path: &str| path.rsplit(['/', '\\']).next().unwrap_or(path).to_owned();
    // What tells one of these from the next comes first; the note you wrote says most of all.
    let (name, detail) = match ctx.kind {
        ContextKind::PullRequest => match title.split_once(' ') {
            Some((number, rest)) if number.starts_with('#') => (number.to_owned(), rest.to_owned()),
            _ => (title.to_owned(), ctx.source.clone()),
        },
        ContextKind::Diff => (last(title), ctx.source.rsplit(" · ").next().unwrap_or(&ctx.source).to_owned()),
        ContextKind::File => (last(title), ctx.source.clone()),
        // A log's first words are a date like any other's. How much there is says more.
        ContextKind::Pasted => ("Pasted".to_owned(), ctx.source.clone()),
        _ => (title.to_owned(), ctx.source.clone()),
    };
    let detail = if ctx.note.is_empty() { detail } else { crate::activity::plain_line(&ctx.note) };
    // "Selected text · selected text" says it once.
    let what = Some(ctx.kind.noun()).filter(|what| !title.eq_ignore_ascii_case(what));
    let source = Some(ctx.source.as_str()).filter(|source| !source.eq_ignore_ascii_case(ctx.kind.noun()));
    let mut full =
        [Some(title), what, source].into_iter().flatten().filter(|w| !w.is_empty()).collect::<Vec<_>>().join(" · ");
    if !ctx.note.is_empty() {
        full = format!("{full}: {}", ctx.note);
    }
    // Words from this very chat take both lines: where they're from goes without saying.
    if ctx.source == crate::ask_words::HERE && ctx.note.is_empty() {
        let words = streamer::plain(title.trim_matches('"'));
        let (name, _) = label_lines(s, &words, k);
        let rest = words[name.len()..].trim().to_owned();
        return Tile { face: Face::Mark(glyph, mark), name, second: (!rest.is_empty()).then_some((rest, false)), full };
    }
    let picture = ctx.picture.as_ref().map(|path| s.picture(path, DECODE)).filter(|image| image.error().is_none());
    Tile {
        face: picture.map_or(Face::Mark(glyph, mark), Face::Picture),
        name,
        second: (!detail.is_empty()).then_some((detail, true)),
        full,
    }
}

/// The coloured page, `side` points tall, with what's on it.
fn page((glyph, mark): (&'static Icon, Mark), side: f32) -> El {
    let (fill, ink) = theme::mark_ink(mark);
    let size = if side > SMALL { 13.0 } else { 10.0 };
    // The page is narrower than its box, and its glyph sits under the folded corner.
    rune::el()
        .size(side, side)
        .ml(-side / 13.0)
        .child(icon(&icons::DOC_MARK, side).color(fill).absolute(0.0, 0.0))
        .child(icon(glyph, size).color(ink).absolute(side * 6.0 / 13.0 - size / 2.0, side * 0.62 - size / 2.0))
}

/// The square itself, before anything makes it pressable.
fn square(key: String, tile: &Tile, k: &Kit, mc: &MollyColors) -> El {
    let base = col()
        .key(key)
        .label(streamer::plain(&tile.full))
        .help(streamer::plain(&tile.full))
        .size(SIDE, SIDE)
        .shrink_by(0.0)
        .radius(theme::RADIUS_TILE)
        .fill(mc.hover);
    let mark = match &tile.face {
        Face::Picture(image) => {
            let shape = image.intrinsic_size().map_or(1.0, |[w, h]| (w / h.max(1.0)).max(h / w.max(1.0)));
            let fit = if shape > CROP_LIMIT { SurfaceFit::Fit } else { SurfaceFit::Fill };
            // Its edge is drawn over the picture, so a pale screenshot still has a corner.
            return base
                .children((!image.is_ready()).then(|| {
                    row()
                        .pin(Some(0.0), Some(0.0), Some(0.0), Some(0.0))
                        .center()
                        .child(icon(&icons::IMAGE, theme::ICON_TOOL).color(mc.text_muted))
                }))
                .child(
                    rune::el()
                        .pin(Some(0.0), Some(0.0), Some(0.0), Some(0.0))
                        .radius(theme::RADIUS_TILE)
                        .border(1.0, mc.card_edge)
                        .pixels_fit(image.pixels(), fit),
                )
                // The picture covers the tile's own ring.
                .child(
                    rune::el().pin(Some(0.0), Some(0.0), Some(0.0), Some(0.0)).radius(theme::RADIUS_TILE).focus_ring(
                        2.0,
                        -2.0,
                        k.c.border_focus,
                    ),
                );
        }
        Face::Mark(glyph, mark) => page((glyph, *mark), 26.0),
        Face::Missing { quiet } => row()
            .size(26.0, 26.0)
            .center_y()
            .child(icon(&icons::ALERT, 20.0).color(if *quiet { mc.text_muted } else { mc.danger_text })),
    };
    let second = match &tile.face {
        Face::Missing { quiet } => Some(
            one_line("Missing").font(k.ty.small).color(if *quiet { mc.text_muted } else { mc.danger_text }).min_w(0.0),
        ),
        _ => tile.second.as_ref().map(|(words, quiet)| {
            one_line(words.clone()).font(k.ty.small).color(if *quiet { mc.text_muted } else { mc.text }).min_w(0.0)
        }),
    };
    base.padding(theme::GUTTER).justify_between().child(mark).child(
        col()
            .w_full()
            .min_w(0.0)
            .child(one_line(tile.name.clone()).font(k.ty.small).color(mc.text).min_w(0.0))
            .children(second),
    )
}

/// The key that takes a tile back out, in its corner: a 20pt disc in a 24pt target. Over a
/// picture it's dark glass. It's always in view: taking a file back out is never something to find.
/// The tile itself takes Delete, so Tab doesn't stop here too.
fn remove_key(
    key: String,
    name: &str,
    over_picture: bool,
    mc: &MollyColors,
    remove: impl Fn(&mut Molly) + 'static,
) -> El {
    let (fill, ink) = if over_picture { theme::on_picture() } else { (mc.hover, mc.text) };
    row()
        .key(key)
        .role("button")
        .label(streamer::plain(&format!("Remove {name}")))
        .help("Remove")
        .focusable(true)
        .tab_index(-1)
        .pin(None, Some(4.0), Some(4.0), None)
        .size(24.0, 24.0)
        .center()
        .radius(theme::RADIUS_FULL)
        .hover_group()
        .on_press(remove)
        .child(
            row()
                .size(20.0, 20.0)
                .center()
                .radius(theme::RADIUS_FULL)
                .fill(fill)
                .group_fill(if over_picture { fill.alpha(0.8) } else { mc.press })
                .child(icon(&icons::CLOSE, 10.0).color(ink)),
        )
}

/// A tile in the box: it opens on a press and takes Delete.
fn editable(tile: El, open: Option<ChipRef>, k: &Kit, mc: &MollyColors) -> El {
    // Its ring is drawn inside: the strip clips what's outside.
    let tile = tile.focusable(true).focus_ring(2.0, -2.0, k.c.border_focus);
    match open {
        Some(which) => {
            tile.role("button").hover(mc.hover).press(mc.press).on_press(move |s: &mut Molly| s.open_chip(which))
        }
        None => tile,
    }
}

/// The keys of the tiles in the box, as they stand: context first, then files.
fn keys(s: &Molly) -> Vec<String> {
    (0..s.composer_context.len())
        .map(|n| format!("composer-context-{n}"))
        .chain(s.composer_files.iter().map(|f| format!("file-{}", f.path)))
        .collect()
}

/// Backspace with nothing before the caret steps back onto the last tile, as in a row of
/// addressees. A held one stops at the start of the text.
pub(super) fn step_back(s: &Molly, ev: &rune::KeyEvent, tx: &mut rune::Tx) -> bool {
    if ev.key != rune::Key::Backspace || tx.key_repeat() || s.composer.range() != (0, 0) {
        return false;
    }
    let Some(last) = keys(s).pop() else { return false };
    tx.focus(last.clone(), true);
    tx.scroll_into_view(last);
    true
}

/// Delete or Backspace takes out the tile with the keyboard, and the next one gets it.
fn tile_key(s: &mut Molly, ev: &rune::KeyEvent, tx: &mut rune::Tx) -> bool {
    if !matches!(ev.key, rune::Key::Delete | rune::Key::Backspace) || ev.mods.cmd || ev.mods.ctrl || ev.mods.alt {
        return false;
    }
    if tx.key_repeat() {
        return true;
    }
    let Some(at) = tx.focused().and_then(|key| keys(s).iter().position(|k| k == key)) else { return false };
    match at.checked_sub(s.composer_context.len()) {
        Some(n) => {
            let path = s.composer_files[n].path.clone();
            s.remove_attachment(&path);
        }
        None => s.remove_context(at),
    }
    let left = keys(s);
    match left.get(at).or(left.last()) {
        Some(next) => {
            tx.focus(next.clone(), true);
            tx.scroll_into_view(next.clone());
        }
        None => s.focus_composer_soon(),
    }
    true
}

const CLEAR: &str = "composer-clear-attachments";

/// Everything going out with the next message, in one row above the text that scrolls sideways,
/// with a key at its end to clear it once there are several.
pub(crate) fn composer_row(s: &Molly, k: &Kit, mc: &MollyColors) -> Option<El> {
    let waiting = s.preparing_attachments.len();
    let count = s.composer_context.len() + s.composer_files.len();
    if count + waiting == 0 {
        return None;
    }
    let mut tiles = row()
        .key("composer-files")
        .role("group")
        .label("Attachments")
        .gap(theme::GUTTER)
        .focus_group()
        .on_key(tile_key);
    for (n, ctx) in s.composer_context.iter().enumerate() {
        let look = context_tile(s, ctx, k);
        let tile = square(format!("composer-context-{n}"), &look, k, mc);
        tiles = tiles.child(editable(tile, Some(ChipRef::Context(n)), k, mc).child(remove_key(
            format!("composer-context-remove-{n}"),
            &ctx.title,
            matches!(look.face, Face::Picture(_)),
            mc,
            move |s| s.remove_context(n),
        )));
    }
    for (n, f) in s.composer_files.iter().enumerate() {
        let look = file_tile(s, f, k);
        let path = f.path.clone();
        let missing = matches!(look.face, Face::Missing { .. });
        let tile = square(format!("file-{}", f.path), &look, k, mc);
        tiles = tiles.child(editable(tile, (!missing).then_some(ChipRef::File(n)), k, mc).child(remove_key(
            format!("file-remove-{}", f.path),
            &f.name,
            matches!(look.face, Face::Picture(_)),
            mc,
            move |s| s.remove_attachment(&path),
        )));
    }
    // A picture being made smaller holds the place it will land in.
    for n in 0..waiting {
        tiles = tiles.child(
            row()
                .key(format!("composer-preparing-{n}"))
                .role("status")
                .label("Preparing image")
                .help("Preparing image")
                .size(SIDE, SIDE)
                .shrink_by(0.0)
                .center()
                .radius(theme::RADIUS_TILE)
                .fill(mc.hover)
                .child(Spinner::new().size(theme::ICON_TOOL).color(mc.text_muted).build(k)),
        );
    }
    // It stands after the last tile, where nothing is moved or covered when it shows. Cut by the
    // row's edge it would be a stray letter, so it shows once all of it is there.
    let end = rune::memo::window_layout_with("attachment-strip", |r| r[0] + r[2]).unwrap_or(f32::MAX);
    let whole = rune::memo::window_layout_with(CLEAR, move |r| r[0] + r[2] <= end + 1.0).unwrap_or(true);
    let clear = (count > 1).then(|| {
        row()
            .key(CLEAR)
            .role("button")
            .focusable(true)
            .label(format!("Clear all {count} attachments"))
            .help("Clear all attachments")
            .h(28.0)
            .px(theme::GUTTER)
            .shrink_by(0.0)
            .center_y()
            .radius(theme::RADIUS_ROW)
            .group_opacity(0.0, if whole { 1.0 } else { 0.0 })
            .hover(mc.hover)
            .press(mc.press)
            .on_press(|s: &mut Molly| s.clear_composer_attachments())
            .child(text("Clear all").font(k.ty.small).color(mc.text_muted))
    });
    Some(
        col()
            .key("attachment-strip")
            .w_full()
            .min_w(0.0)
            .hover_group()
            // On the line of the words under them, and past it as they scroll.
            .child(row().pl(theme::GUTTER).gap(theme::GUTTER).center_y().child(tiles.shrink_by(0.0)).children(clear))
            .scroll_x()
            .scroll_margin(3.0 * theme::GUTTER)
            .scroll_edge_fade(2.0 * theme::GUTTER),
    )
}

/// What a docked chat's draft holds, to look at: the chat itself is where they're changed.
pub(crate) fn pane_row(
    s: &Molly,
    id: usize,
    files: &[Attachment],
    context: &[ContextRef],
    k: &Kit,
    mc: &MollyColors,
) -> Option<El> {
    if files.is_empty() && context.is_empty() {
        return None;
    }
    let key = |n: usize| format!("pane-{id}-tile-{n}");
    let tiles = row()
        .gap(theme::GUTTER)
        .children(context.iter().enumerate().map(|(n, ctx)| square(key(n), &context_tile(s, ctx, k), k, mc)))
        .children(files.iter().enumerate().map(|(n, f)| square(key(context.len() + n), &file_tile(s, f, k), k, mc)));
    Some(
        col()
            .key(format!("pane-{id}-tiles"))
            .w_full()
            .min_w(0.0)
            .child(tiles)
            .scroll_x()
            .scroll_edge_fade(2.0 * theme::GUTTER),
    )
}

/// A tile that shows its file when it's pressed: beside the chat, or playing if it plays.
fn opens(key: impl FnOnce(bool) -> String, look: &Tile, f: &Attachment, k: &Kit, mc: &MollyColors) -> El {
    let play = crate::media::kind(&f.path).zip(crate::media::target(&f.path, None));
    let (path, folder) = (f.path.clone(), f.is_folder());
    let verb = if play.is_some() { "Play" } else { "Open" };
    square(key(play.is_some()), look, k, mc)
        .role("button")
        .label(streamer::plain(&format!("{verb} {}", look.full)))
        .focusable(true)
        .hover(mc.hover)
        .press(mc.press)
        .on_press_tx(move |s: &mut Molly, tx| match &play {
            Some((_, url)) => s.play_media(url, tx),
            None if folder => s.reveal_in_finder(&path),
            None => s.open_attachment(&path),
        })
}

/// A file's tile under a note on a board, which looks for itself whether the file is there.
pub(crate) fn file_on_board(s: &Molly, key: String, f: &Attachment, missing: bool, k: &Kit, mc: &MollyColors) -> El {
    let look = file_or_missing(s, f, missing, k);
    let look = if missing { Tile { face: Face::Missing { quiet: true }, ..look } } else { look };
    opens(|_| key, &look, f, k, mc)
}

pub(crate) fn context_on_board(s: &Molly, key: String, ctx: &ContextRef, k: &Kit, mc: &MollyColors) -> El {
    context_sent(s, key, ctx, k, mc)
}

/// A piece of context where it's only looked at. One with a picture shows it when it's pressed.
fn context_sent(s: &Molly, key: String, ctx: &ContextRef, k: &Kit, mc: &MollyColors) -> El {
    let look = context_tile(s, ctx, k);
    match ctx.picture_file() {
        Some(picture) => opens(|_| key, &look, &picture, k, mc),
        None => square(key, &look, k, mc),
    }
}

/// The tile of context `n` on the message at `item`. A split can show that message's place in
/// several chats.
pub(crate) fn sent_key(chat: usize, item: usize, n: usize) -> String {
    format!("msg-{chat}-{item}-context-{n}")
}

/// The page that stands for a file that isn't drawn, by its name.
pub(crate) fn file_page(name: &str) -> El {
    page(file_mark(name), 26.0)
}

/// The tiles over a message already sent. A file opens beside the chat; sound and video play.
pub(crate) fn sent(
    s: &Molly,
    chat: usize,
    i: usize,
    files: &[Attachment],
    context: &[ContextRef],
    k: &Kit,
    mc: &MollyColors,
) -> Option<El> {
    if files.is_empty() && context.is_empty() {
        return None;
    }
    let mut tiles = row()
        .key(format!("msg-{i}-files"))
        .role("group")
        .label("Attachments")
        .min_w(0.0)
        .shrink()
        .flex_wrap()
        .justify_end()
        .gap(theme::GUTTER);
    for (n, ctx) in context.iter().enumerate() {
        let tile = context_sent(s, sent_key(chat, i, n), ctx, k, mc);
        // One with no picture to open says what it was in a card.
        tiles = tiles.child(if ctx.picture.is_some() {
            tile
        } else {
            let which = ChipRef::Sent { item: i, n };
            tile.role("button")
                .label(streamer::plain(&format!("Show {}", context_tile(s, ctx, k).full)))
                .focusable(true)
                .hover(mc.hover)
                .press(mc.press)
                .on_press(move |s: &mut Molly| s.open_chip(which))
        });
    }
    for (n, f) in files.iter().enumerate() {
        let key = |plays| if plays { format!("msg-{i}-media-{n}") } else { format!("msg-{i}-file-{n}") };
        tiles = tiles.child(opens(key, &file_tile(s, f, k), f, k, mc));
    }
    Some(tiles)
}

/// Whether the pictures a sent message shows have landed: its row is drawn once and kept, so it
/// has to know when to draw again.
pub(crate) fn landed(s: &Molly, files: &[Attachment], context: &[ContextRef]) -> usize {
    crate::thread::with_pictures(files, context)
        .iter()
        .filter(|f| f.image.is_some() || matches!(FileKind::of(&f.name), FileKind::Raster | FileKind::Svg))
        .filter(|f| {
            let image = s.picture(&f.path, DECODE);
            image.is_ready() || image.error().is_some()
        })
        .count()
}

/// The same tiles over a message that still waits, which starts at `place`.
pub(crate) fn waiting(
    s: &Molly,
    place: &str,
    files: &[Attachment],
    context: &[ContextRef],
    k: &Kit,
    mc: &MollyColors,
) -> Option<El> {
    if files.is_empty() && context.is_empty() {
        return None;
    }
    Some(
        row()
            .key(format!("{place}-files"))
            .role("group")
            .label("Attachments")
            .min_w(0.0)
            .shrink()
            .flex_wrap()
            .justify_end()
            .gap(theme::GUTTER)
            .children(
                context.iter().enumerate().map(|(n, ctx)| context_sent(s, format!("{place}-context-{n}"), ctx, k, mc)),
            )
            .children(
                files
                    .iter()
                    .enumerate()
                    .map(|(n, f)| opens(|_| format!("{place}-file-{n}"), &file_tile(s, f, k), f, k, mc)),
            ),
    )
}

/// A queued message's attachments on its one line: the same marks and pictures, small.
pub(crate) fn small_row(
    s: &Molly,
    files: &[Attachment],
    context: &[ContextRef],
    k: &Kit,
    mc: &MollyColors,
) -> Option<El> {
    const SHOWN: usize = 3;
    let count = files.len() + context.len();
    if count == 0 {
        return None;
    }
    // Files first: a picture tells one message from another sooner than a mark does.
    let faces = files.iter().map(|f| file_tile(s, f, k)).chain(context.iter().map(|ctx| context_tile(s, ctx, k)));
    Some(
        row()
            .gap(4.0)
            .center_y()
            .shrink_by(0.0)
            .a11y_hidden()
            .children(faces.take(SHOWN).map(|tile| {
                match tile.face {
                    Face::Picture(image) => rune::el()
                        .size(SMALL, SMALL)
                        .radius(theme::RADIUS_MARK)
                        .fill(mc.hover)
                        .border(1.0, mc.card_edge)
                        .pixels_fit(image.pixels(), SurfaceFit::Fill),
                    Face::Mark(glyph, mark) => page((glyph, mark), SMALL),
                    Face::Missing { .. } => icon(&icons::ALERT, theme::ICON_ROW).color(mc.danger_text),
                }
            }))
            .children(
                (count > SHOWN).then(|| text(format!("+{}", count - SHOWN)).font(k.ty.small).color(mc.text_muted)),
            ),
    )
}

/// Brings something just attached into view, at the end of a row that may already be full.
pub(crate) fn sync(s: &mut Molly, tx: &mut rune::Tx) {
    let now = (s.draft_thread, s.composer_context.len(), s.composer_files.len());
    let before = std::mem::replace(&mut s.tiles.seen, now);
    if before == now {
        return;
    }
    if now.1 + now.2 == 0 {
        s.tiles.sizes.borrow_mut().clear();
    }
    if before.0 != now.0 {
        return;
    }
    let last = if now.2 > before.2 {
        format!("file-{}", s.composer_files[now.2 - 1].path)
    } else if now.1 > before.1 {
        format!("composer-context-{}", now.1 - 1)
    } else {
        return;
    };
    // Files stand after the rest, so only the very last tile has the key next to it.
    let ends = now.1 + now.2 > 1 && (now.2 > before.2 || now.2 == 0);
    tx.scroll_into_view(if ends { CLEAR.into() } else { last });
}

/// Said of a file that isn't where it was.
pub const FILE_GONE: &str = "That file can’t be found. It may have been moved or deleted.";

impl Molly {
    /// Opens a file an agent showed: a page or a recording runs, and the rest is read in Files.
    pub fn open_shown(&mut self, path: &str, tx: &mut rune::Tx) {
        if crate::board::design::is_page_file(path.as_ref()) || crate::media::kind(path).is_some() {
            self.open_file(path, tx);
        } else {
            self.open_attachment(path);
        }
    }

    /// Opens a file that went with a message beside the chat.
    pub fn open_attachment(&mut self, path: &str) {
        if !std::path::Path::new(path).is_file() {
            return self.notify(FILE_GONE);
        }
        if !self.rail.is_open() {
            self.rail.toggle();
        }
        self.rail_tab = crate::state::RailTab::Files;
        self.open_rail_file(path);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn long_names_keep_both_ends() {
        let style = Kit::neutral(true).ty.small;
        assert_eq!(name_lines("notes.md", NAME_W, style), ("notes.md".into(), None));
        let lines = |name: &str| {
            let (a, b) = name_lines(name, NAME_W, style);
            (a, b.unwrap_or_default())
        };
        let (before, after) =
            (lines("settings-page-in-the-new-window-before.png"), lines("settings-page-in-the-new-window-after.png"));
        assert_eq!(before.0, after.0);
        assert_ne!(before.1, after.1, "names that differ at the end stay apart");
        assert!(before.1.starts_with('…') && before.1.ends_with("re.png"), "{before:?}");
        assert_eq!(lines("run_panel_tests.rs"), ("run_panel_".into(), "tests.rs".into()), "it breaks between words");
        for name in
            ["Screenshot 2026-12-21 at 22.14.05.png", "отчёт-за-декабрь-2026.pdf", "a", "x".repeat(300).as_str()]
        {
            let (first, second) = lines(name);
            assert!(
                rune::text::advance(&first, style).max(rune::text::advance(&second, style)) <= NAME_W,
                "{first:?} {second:?}"
            );
        }
    }

    #[test]
    fn a_folder_is_a_folder_whatever_it_is_called() {
        let s = crate::tests::hermetic();
        let k = theme::kit(true, true);
        let folder = |missing| {
            file_or_missing(
                &s,
                &Attachment { path: "/w/shots.png/".into(), name: "shots.png".into(), image: None },
                missing,
                &k,
            )
        };
        assert!(matches!(folder(false).face, Face::Mark(glyph, _) if std::ptr::eq(glyph, &raw const icons::FOLDER)));
        assert_eq!(folder(false).full, "shots.png · Folder");
        assert!(matches!(folder(true).face, Face::Missing { .. }) && folder(true).full.contains("can’t be found"));
    }

    #[test]
    fn context_says_what_tells_it_from_the_next() {
        let s = crate::tests::hermetic();
        let k = theme::kit(true, true);
        let of = |kind, title: &str, source: &str| {
            let t = context_tile(&s, &ContextRef::new(kind, title, source, ""), &k);
            (t.name, t.second.unwrap().0)
        };
        assert_eq!(
            of(ContextKind::PullRequest, "#412 Retry failed uploads", "acme/web"),
            ("#412".into(), "Retry failed uploads".into())
        );
        assert_eq!(of(ContextKind::File, "src/net/retry.rs", "L6"), ("retry.rs".into(), "L6".into()));
        assert_eq!(of(ContextKind::Diff, "src/net/retry.rs", "Working copy · L12"), ("retry.rs".into(), "L12".into()));
        let (first, rest) = of(ContextKind::Selection, "\"wait twice as long after each try\"", crate::ask_words::HERE);
        assert_eq!(
            format!("{first} {rest}"),
            "wait twice as long after each try",
            "words from the chat take both lines"
        );
        let mut page = ContextRef::new(ContextKind::Element, "button \"Save\"", "acme.com", "");
        page.note = "Make this wider".into();
        let tile = context_tile(&s, &page, &k);
        assert_eq!(tile.second.unwrap().0, "Make this wider");
        assert!(tile.full.contains("acme.com") && tile.full.ends_with("Make this wider"));
    }

    #[test]
    fn an_odd_name_keeps_to_its_two_lines_and_reads_in_its_own_order() {
        let s = crate::tests::hermetic();
        let k = theme::kit(true, true);
        let shown = |name: &str, end: &str| {
            let file = Attachment { path: format!("/w/file{end}"), name: name.into(), image: None };
            let tile = file_or_missing(&s, &file, false, &k);
            (tile.name, tile.second.map(|(rest, _)| rest), tile.full)
        };
        for (end, what) in [("", "Text"), ("/", "Folder")] {
            let (first, second, full) = shown("line\nbreak", end);
            assert_eq!((&*first, second), ("line break", None));
            assert!(full.starts_with(&format!("line break · {what}")), "{full}");
            let (first, second, full) = shown("\u{202e}gnp.exe.txt", end);
            assert_eq!((&*first, second), ("gnp.exe.txt", None), "it ends as the file does");
            assert!(full.starts_with("gnp.exe.txt · "), "{full}");
        }
        for name in ["דוח שנתי 2026.pdf", "تقرير.txt", "\u{200f}דוח (סופי).pdf", "cafe\u{301} \u{1f600}.txt"]
        {
            let (first, second, full) = shown(name, "");
            assert_eq!((first, second), name_lines(name, NAME_W, k.ty.small), "as it's written");
            assert!(full.starts_with(name));
        }
    }
}
