//! A thread's timeline, one readable column: prompts, Markdown replies (streaming while they
//! arrive), the agent's work between them (`trail`), approval cards with the options the agent
//! offers, sign-in cards, and notices with a next step.

use crate::streamer::{one_line, text};
use rune::{Color, El, Icon, ScrollSpec, col, el, icon, memo, row};
use rune_kit::{Kit, Markdown, MarkdownStyle, TaskActiveMark};

use super::find::Marks;
use super::{choices, code, trail};

use crate::board::told;
use crate::draft_markdown::Part;
use crate::icon_morph::Morphs;
use crate::reply_links::{Links, Source};
use crate::state::Molly;
use crate::thread::{ApprovalState, Attachment, FileDiff, FormState, History, Item, Row, ShownKind, Tail, Thread};
use crate::{icons, streamer, theme};

/// An interactive row's hover fill hangs this far past the timeline's left edge, so its icon
/// stays on the same edge as the prose, cards and code blocks.
const HANG: f32 = 8.0;
/// Where a row's label starts after its 14pt icon: nested steps line up under it.
const LABEL_INSET: f32 = 22.0;

pub(crate) fn button(
    key: String,
    label: String,
    primary: bool,
    k: &Kit,
    mc: &theme::MollyColors,
    on_press: impl Fn(&mut Molly) + 'static,
) -> El {
    let ink = if primary { mc.primary_key_fg } else { k.c.text_base };
    button_frame(key, &label, primary, mc)
        .on_press(on_press)
        .child(text(label).font(k.ty.ui_medium).color(ink).wrap().min_w(0.0).shrink())
}

/// A button without its words.
pub(super) fn button_frame(key: String, label: &str, primary: bool, mc: &theme::MollyColors) -> El {
    let b = row()
        .key(key)
        .role("button")
        .label(streamer::plain(label))
        .focusable(true)
        .min_h(28.0)
        .min_w(0.0)
        .shrink()
        .py(4.0)
        .px(12.0)
        .center_y()
        .radius(theme::RADIUS_ROW);
    if primary {
        b.fill(mc.primary_key).hover(mc.primary_key_hover).press(mc.primary_key_press)
    } else {
        b.border(1.0, mc.card_edge).hover(mc.hover).press(mc.press)
    }
}

/// Code in Markdown looks like code everywhere else: on a well, in the colours Files uses.
fn code_look(style: MarkdownStyle, k: &Kit, mc: &theme::MollyColors) -> MarkdownStyle {
    style
        .code_block(mc.code_well, mc.transparent)
        .code_block_radius(theme::RADIUS_ROW)
        .syntax_theme(theme::code_colors(k))
        .diff(theme::changed(true, mc).line, theme::changed(false, mc).line)
}

/// A to-do list's boxes look as they do in a note: an outline that's easy to see, filled once
/// it's done. One being worked on has a dot.
fn tick_look(style: MarkdownStyle, mc: &theme::MollyColors) -> MarkdownStyle {
    style
        .task_checkbox(
            TICK,
            theme::RADIUS_MARK,
            TICK_LEFT,
            None,
            mc.primary_key,
            mc.primary_key_fg,
            mc.transparent,
            mc.text_quiet,
        )
        .task_active(TaskActiveMark::Dot, mc.text, mc.transparent, mc.text_quiet)
}

/// How an answer reads: open lines, headings that step down to the words' own size and never under
/// it, and more room over a heading than under it, so each belongs to what follows. A table starts
/// on the words' own edge, with lines between its rows and no box around them.
fn reading_look(style: MarkdownStyle, k: &Kit, mc: &theme::MollyColors) -> MarkdownStyle {
    let body = theme::prose(k);
    let mut style = style
        .body_font(body)
        .paragraph_margin(0.0, 12.0)
        .code_margin(4.0, 16.0)
        .rule_margin(20.0, 20.0)
        .table_outline(None)
        .table_flush_left(true)
        .table_cell_padding(12.0, 6.0)
        .table_margin(4.0, 20.0)
        .table_shrink(rune_kit::TableShrink::WidestFirst)
        .table_header_fill(mc.transparent)
        .table_header_text(mc.text_muted)
        .table_header_weight(500.0)
        .table_rules(mc.card_edge)
        .table_header_rule(k.c.border_base);
    for (level, top, bottom) in [(1, 32.0, 12.0), (2, 28.0, 8.0), (3, 24.0, 6.0), (4, 20.0, 4.0)] {
        style = style.heading_font(level, theme::prose_heading(level)).heading_margin(level, top, bottom);
    }
    style
}

/// Markdown in Molly's prose look: inline code on a quiet chip, links in the link ink. A table with
/// more columns than fit in `column` scrolls sideways; without it they shrink.
fn prose_markdown(
    src: &str,
    place: &str,
    streaming: bool,
    links: &Links,
    column: Option<f32>,
    marks: Option<Marks<'_>>,
    k: &Kit,
    mc: &theme::MollyColors,
) -> (Markdown, streamer::Veil) {
    let drawn = crate::md_prep::prepare(src);
    let style = reading_look(MarkdownStyle::from_kit(k), k, mc).inline_code_bg(mc.code_chip).link(mc.link);
    let style = tick_look(code_look(style, k, mc), mc);
    let style = match column {
        Some(width) => style.text_width(width).table_scroll_bar(mc.text_dim, mc.text_muted),
        None => style,
    };
    let make = |src| {
        Markdown::new(src)
            .style(style)
            .selectable(true)
            .streaming(streaming)
            .scroll_wide(column.is_some())
            .wrap_code(true)
            .wrap_anywhere(true)
    };
    let (words, veil) = streamer::markdown(make, place, &drawn, streaming, links);
    let words = match marks {
        Some(marks) => marks.on(words),
        None => words,
    };
    (email_keys(words, &veil, place, mc.code_well, k), veil)
}

/// Code, changes and diagrams in `words` that hold a hidden address carry the key that shows it,
/// as a reply's code carries its Copy key.
fn email_keys(words: Markdown, veil: &streamer::Veil, place: &str, fill: Color, k: &Kit) -> Markdown {
    if veil.is_empty() {
        return words;
    }
    let version = (place.to_owned(), k.dark, streamer::stamp());
    let keyed = |kind: &'static str| {
        let (veil, place) = (veil.clone(), place.to_owned());
        move |card: El, index: usize, source: &str| match veil
            .code_key(format!("{place}-{kind}-{index}-emails"), &veil.real(source))
        {
            Some(emails) => el().w_full().hover_group().child(card).child(code_corner().child(on_code(emails, fill))),
            None => card,
        }
    };
    let (code, change, diagram) = (keyed("code"), keyed("change"), keyed("diagram"));
    words
        .code_frame(move |card, f| code(card, f.index, f.source))
        .code_frame_key(version.clone())
        .diff_frame(move |card, f| change(card, f.index, f.source))
        .diagram_frame(move |card, f| diagram(card, f.index, f.source))
        .diagram_frame_key(version)
}

/// Where a code block's keys sit.
fn code_corner() -> El {
    row().pin(None, Some(CODE_KEY_INSET), Some(CODE_KEY_INSET), None).gap(theme::ITEM_GAP)
}

/// A key on code, seen while the pointer is over the block or the key has focus.
fn on_code(key: El, fill: Color) -> El {
    key.fill(fill).radius(theme::RADIUS_MARK).group_opacity(0.0, 1.0)
}

/// An agent's reasoning, opened: its own Markdown at the size of the steps around it.
pub(super) fn quiet_prose(src: &str, place: &str, k: &Kit, mc: &theme::MollyColors) -> El {
    let style = MarkdownStyle::from_kit(k)
        .body_font(k.ty.ui)
        .inline_code_bg(mc.code_chip)
        .link(mc.link)
        .paragraph_margin(0.0, 8.0);
    let style = tick_look(code_look(style, k, mc), mc);
    let drawn = crate::md_prep::prepare(src);
    let (words, veil) = streamer::markdown(
        |src| Markdown::new(src).style(style).selectable(true).wrap_anywhere(true),
        place,
        &drawn,
        false,
        &Links::default(),
    );
    let pressed = veil.clone();
    veil.copies(
        email_keys(words, &veil, place, mc.code_well, k)
            .on_link_key(veil.key())
            .on_link_tx(move |s: &mut Molly, url, tx| {
                if !pressed.press(s, url) {
                    s.open_link(url, tx)
                }
            })
            .build(k),
    )
}

/// Markdown outside a chat (a pull request's description): links open as links.
pub(crate) fn markdown(src: &str, place: &str, streaming: bool, k: &Kit, mc: &theme::MollyColors) -> El {
    let (words, veil) = prose_markdown(src, place, streaming, &Links::default(), None, None, k, mc);
    let pressed = veil.clone();
    veil.copies(
        words
            .on_link_key(veil.key())
            .on_link_tx(move |s: &mut Molly, url, tx| {
                if !pressed.press(s, url) {
                    s.open_link(url, tx)
                }
            })
            .build(k),
    )
}

/// A to-do's box, as big as a note's, and where it starts so its words line up with a bullet's.
const TICK: f32 = 14.0;
const TICK_LEFT: f32 = 10.0;

/// A copy key's side: 28pt, so its 14pt glyph sits 7pt in.
const COPY_KEY: f32 = 28.0;
/// How far a code block's copy key sits in from the block's corner (its radius stays concentric).
const CODE_KEY_INSET: f32 = theme::RADIUS_ROW - theme::RADIUS_MARK;

/// A quiet key that puts `body` on the clipboard; its icon turns into a check to say so.
/// Two chats side by side can hold the same `key`, so the check goes by the chat as well.
fn copy_key(
    chat: usize,
    key: String,
    label: &'static str,
    body: String,
    morphs: &Morphs,
    mc: &theme::MollyColors,
) -> El {
    let answers = format!("{chat}/{key}");
    let glyph = morphs.answering(answers.clone(), &icons::COPY, theme::ICON_ROW, [mc.text_muted, mc.text]);
    row()
        .key(key)
        .role("button")
        .label(label)
        .help(label)
        .focusable(true)
        .size(COPY_KEY, COPY_KEY)
        .radius(theme::RADIUS_ROW)
        .center()
        .hover(mc.hover)
        .press(mc.press)
        .on_press(move |s: &mut Molly| s.copy_text(body.clone(), answers.clone()))
        .child(glyph)
}

/// Where the pictures an answer shows are.
fn pictured(src: &str) -> Vec<String> {
    if src.contains("![") { crate::reply_links::images(&crate::md_prep::prepare(src)) } else { Vec::new() }
}

/// A reply in chat `thread_id`: links to files open them in the Files tab, and each code block
/// carries a Copy key at its top-right, shown while the block is hovered or the key has focus.
/// `key` prefixes the copy keys (`{key}-code-{n}-copy`).
pub(super) fn reply(
    thread_id: usize,
    cwd: Option<&str>,
    key: String,
    src: &str,
    streaming: bool,
    links: &Links,
    morphs: &Morphs,
    column: Option<f32>,
    marks: Option<Marks<'_>>,
    k: &Kit,
    mc: &theme::MollyColors,
    images: Option<&Molly>,
) -> El {
    let (morphs, colors, fill) = (morphs.clone(), *mc, mc.code_well);
    let frame_key = (key.clone(), k.dark, streamer::stamp());
    let code_prefix = key.clone();
    let at = key.strip_prefix("msg-").and_then(|i| i.parse::<usize>().ok());
    let scope = at.map_or_else(|| key.clone(), |i| format!("item-{thread_id}-{i}"));
    let own = at.is_none().then(|| src.to_owned());
    let (words, veil) = prose_markdown(src, &format!("{thread_id}/{key}"), streaming, links, column, marks, k, mc);
    let (pressed, held) = (veil.clone(), veil.clone());
    let mut words = words
        .on_link_key((thread_id, &key, veil.key(), &own))
        .on_link_tx(move |s: &mut Molly, url, tx| {
            if pressed.press(s, url) {
                return;
            }
            if url.starts_with('#') {
                // It scrolls to that heading in this reply, which may have gone on since it was drawn.
                let t = s.threads.iter().find(|t| t.id == thread_id);
                let said = own.as_deref().or_else(|| match t?.items.get(at?) {
                    Some(Item::Assistant { text }) => Some(text),
                    None => Some(&t?.streaming),
                    _ => None,
                });
                if let Some(b) = said.and_then(|src| crate::md_prep::heading_block(&crate::md_prep::prepare(src), url))
                {
                    tx.scroll_center(format!("{scope}/b{b}"));
                }
                return;
            }
            s.open_reply_link(thread_id, url, tx)
        })
        .code_frame(move |card, f| {
            let source = veil.real(f.source);
            let emails =
                veil.code_key(format!("{code_prefix}-code-{}-emails", f.index), &source).map(|key| on_code(key, fill));
            let copy = on_code(
                copy_key(
                    thread_id,
                    format!("{code_prefix}-code-{}-copy", f.index),
                    "Copy code",
                    source.into_owned(),
                    &morphs,
                    &colors,
                ),
                fill,
            );
            rune::el()
                .key(format!("{code_prefix}-code-{}", f.index))
                .w_full()
                .hover_group()
                .child(card)
                .child(code_corner().children(emails).child(copy))
        })
        .code_frame_key(frame_key);
    // One still arriving may show a picture before its link is whole.
    let found = pictured(src);
    if let Some(s) = images.filter(|_| !found.is_empty() || streaming && src.contains("![")) {
        let mut states = std::collections::HashMap::new();
        for dest_url in found {
            let state = if crate::pictures::external_reply_image(&dest_url) {
                match s.pictures.external.get(&(thread_id, dest_url.clone())) {
                    None => ReplyImage::External,
                    Some(image) => ReplyImage::Picture(image.clone(), None),
                }
            } else if let Some(path) = crate::pictures::local_reply_image(&dest_url, cwd) {
                ReplyImage::Picture(Some(s.picture(&path, SHOWN_MAX.0)), Some(path))
            } else {
                ReplyImage::Unavailable
            };
            states.insert(dest_url, state);
        }
        // Rune calls image_frame only for a ready image. A transparent pixel lets the
        // same Markdown block render the preview, placeholder or error in place.
        let marker = s.images.rgba(1, 1, vec![0; 4]);
        let kit = k.clone();
        let colors = theme::colors(k.dark);
        words = words.images(move |_| Some(marker.clone())).image_frame(move |_, frame| {
            col().w_full().child(reply_image(thread_id, states.get(frame.src), frame.src, frame.alt, &kit, &colors))
        });
    }
    let words = held.copies(words.build(k));
    // Video and sound a reply links to play as cards under its words.
    let media: Vec<El> = crate::media::links(src)
        .iter()
        .filter_map(|url| Some((crate::media::kind(url)?, crate::media::target(url, cwd)?, crate::media::name(url))))
        .enumerate()
        .map(|(n, (kind, target, name))| media_card(format!("{key}-media-{n}"), target, name, kind, k, mc))
        .collect();
    if media.is_empty() {
        words
    } else {
        col().key(format!("{key}-with-media")).w_full().gap(8.0).child(words).children(media)
    }
}

/// A video or sound as a card: what it is, and a key that plays it in the Browser tab.
/// The longest side a shown picture gets, in points.
const SHOWN_MAX: (f32, f32) = (360.0, 280.0);

enum ReplyImage {
    External,
    Unavailable,
    Picture(Option<rune::Image>, Option<String>),
}

fn reply_image(
    thread: usize,
    state: Option<&ReplyImage>,
    src: &str,
    alt: &str,
    k: &Kit,
    mc: &theme::MollyColors,
) -> El {
    let label = if alt.is_empty() { "Image preview" } else { alt };
    let said = streamer::plain(label);
    let mut frame = col()
        .w_full()
        .max_w(SHOWN_MAX.0)
        .h(SHOWN_MAX.1)
        .min_w(0.0)
        .padding(8.0)
        .gap(6.0)
        .center()
        .radius(theme::RADIUS_ROW)
        .fill(mc.composer_surface);
    if let Some(ReplyImage::Picture(Some(image), _)) = state {
        frame = frame.child(el().size(0.0, 0.0).pixels(image.pixels()).a11y_hidden());
    }
    let caption = || one_line(label.to_owned()).font(k.ty.small).color(k.c.text_faint);
    let status = |key, message| {
        frame
            .clone()
            .role("image")
            .label(said.as_ref())
            .key(key)
            .child(caption())
            .child(text(message).font(k.ty.ui).color(k.c.text_muted))
    };
    match state {
        Some(ReplyImage::External) => {
            let url = src.to_owned();
            frame.role("group").label(said.as_ref()).child(caption()).child(crate::browser_view::button(
                "reply-image-load",
                "Load image",
                false,
                true,
                k,
                mc,
                move |s, _| s.load_reply_image(thread, url.clone()),
            ))
        }
        Some(ReplyImage::Picture(Some(image), local)) if image.size().is_some() => {
            let shot = el()
                .w_full()
                .max_w(SHOWN_MAX.0)
                .h(SHOWN_MAX.1)
                .min_w(0.0)
                .radius(theme::RADIUS_ROW)
                .fill(mc.picture_mat)
                .pixels_fit(image.pixels(), rune::SurfaceFit::Fit)
                .label(said.as_ref());
            if let Some(path) = local {
                let path = path.clone();
                shot.key("reply-image-open")
                    .role("button")
                    .help("Open image")
                    .focusable(true)
                    .hover(mc.hover)
                    .press(mc.press)
                    .on_press(move |s: &mut Molly| s.open_attachment(&path))
            } else {
                shot.key("reply-image-ready").role("image")
            }
        }
        Some(ReplyImage::Picture(image, _)) if image.as_ref().is_none_or(|i| !i.is_ready()) => {
            status("reply-image-loading", "Loading image")
        }
        _ => status("reply-image-unavailable", "Image unavailable"),
    }
}

/// A picture card is never narrower than this, so its caption and name have room.
const SHOWN_MIN_W: f32 = 200.0;

/// Whether a shown picture has finished loading, so its card is rebuilt once it has.
fn shown_ready(s: &Molly, t: &Thread, i: usize) -> usize {
    match &t.items[i] {
        Item::Shown { what: ShownKind::Board, .. } => told::stamp(s, t, i, SHOWN_MAX),
        Item::Shown { what: ShownKind::Image, target, .. } => {
            usize::from(s.images.file_scaled(target, SHOWN_MAX.0, s.ui_scale).is_ready())
        }
        Item::User { attachments, context, .. } => super::attachments::landed(s, attachments, context),
        _ => 0,
    }
}

/// How big a picture's box is: its own shape within the limits, small ones grown a little so an
/// icon doesn't sit as a speck, and a stand-in while the size is unknown.
fn shown_box(size: Option<[u32; 2]>) -> (f32, f32) {
    let Some([w, h]) = size.filter(|[w, h]| *w > 0 && *h > 0) else { return (320.0, 240.0) };
    let (w, h) = (w as f32, h as f32);
    let long = w.max(h);
    let fit = if long < 64.0 { 64.0 / long } else { (SHOWN_MAX.0 / w).min(SHOWN_MAX.1 / h).min(1.0) };
    ((w * fit).round(), (h * fit).round())
}

/// Something the agent put in front of the person: a picture with its caption, or a card for a
/// file, a folder or a link. Pressing it opens the thing.
fn shown_card(s: &Molly, i: usize, item: &Item, k: &Kit, mc: &theme::MollyColors) -> El {
    let Item::Shown { what, target, name, caption, detail, size } = item else { unreachable!("a shown item") };
    let open = target.clone();
    let key = format!("shown-{i}");
    let caption =
        (!caption.is_empty()).then(|| text(caption.clone()).font(k.ty.ui).color(k.c.text_base).wrap().min_w(0.0));
    match what {
        ShownKind::Image => {
            let (w, h) = shown_box(*size);
            let image = s.picture(target, w.max(h));
            let shot = rune::el()
                .w(w)
                .h(h)
                .radius(theme::RADIUS_ROW)
                .fill(mc.picture_mat)
                .pixels_fit(image.pixels(), rune::SurfaceFit::Fit);
            col()
                .key(key)
                .role("button")
                .label(streamer::plain(&format!("Open {name}")))
                .focusable(true)
                .w(w.max(SHOWN_MIN_W) + 8.0)
                .gap(6.0)
                .px(4.0)
                .py(4.0)
                .radius(theme::RADIUS_ROW + 4.0)
                .hover(mc.hover)
                .press(mc.press)
                .on_press(move |s: &mut Molly| s.open_attachment(&open))
                .child(shot)
                .children(caption)
                .child(one_line(format!("{name} · {detail}")).font(k.ty.small).color(k.c.text_faint).min_w(0.0))
        }
        _ => col().w_full().gap(6.0).child(shown_list(i, std::slice::from_ref(item), k, mc)).children(caption),
    }
}

/// Files, folders and links the agent put in front of the person, listed as the files it changed are.
fn shown_list(first: usize, items: &[Item], k: &Kit, mc: &theme::MollyColors) -> El {
    let mut rows = col().w_full();
    for (n, item) in items.iter().enumerate() {
        let Item::Shown { what, target, name, detail, .. } = item else { continue };
        let (what, open) = (*what, target.clone());
        let verb = if what == ShownKind::Folder { crate::desktop::REVEAL } else { "Open" };
        let line = row()
            .key(format!("shown-{}", first + n))
            .role("button")
            .label(streamer::plain(&format!("{verb}: {name}")))
            .focusable(true)
            .w_full()
            .h(super::changed::ROW_H)
            .px(super::changed::PAD)
            .gap(theme::GUTTER)
            .center_y()
            .hover(mc.hover)
            .press(mc.press)
            .on_press_tx(move |s: &mut Molly, tx| match what {
                ShownKind::File => s.open_shown(&open, tx),
                ShownKind::Link => s.open_in_browser(&open),
                _ => s.reveal_in_finder(&open),
            })
            .child(one_line(name.clone()).font(k.ty.ui_medium).color(mc.text).grow(1.0).shrink().min_w(0.0))
            .child(text(detail.clone()).font(k.ty.small).color(mc.text_dim).shrink_by(0.0));
        rows =
            rows.child(if n + 1 == items.len() { line } else { line.border_sides([0.0, 0.0, 1.0, 0.0], mc.divider) });
    }
    rows.max_w(super::changed::LIST_W)
        .radius(theme::RADIUS_PANEL)
        .border(1.0, mc.card_edge)
        .clip_rounded(theme::RADIUS_PANEL)
}

fn media_card(
    key: String,
    url: String,
    name: String,
    kind: crate::media::Kind,
    k: &Kit,
    mc: &theme::MollyColors,
) -> El {
    let play = url.clone();
    let glyph = if kind == crate::media::Kind::Video { &icons::PLAY } else { &icons::SOUND };
    row()
        .key(key.clone())
        .label(streamer::plain(&format!("{}: {name}", kind.label())))
        .h(theme::CHAT_ROW_H)
        .max_w(super::changed::LIST_W)
        .min_w(0.0)
        .shrink()
        .pl(super::changed::PAD)
        .pr(2.0)
        .gap(8.0)
        .center_y()
        .radius(theme::RADIUS_PANEL)
        .border(1.0, mc.card_edge)
        .child(icon(glyph, 14.0).color(k.c.text_muted))
        .child(
            col()
                .grow(1.0)
                .shrink()
                .min_w(0.0)
                .gap(1.0)
                .child(one_line(name.clone()).font(k.ty.ui).color(k.c.text_base).min_w(0.0))
                .child(text(kind.label()).font(k.ty.small).color(k.c.text_faint)),
        )
        .child(
            row()
                .key(format!("{key}-play"))
                .role("button")
                .label(streamer::plain(&format!("Play {name}")))
                .focusable(true)
                .size(28.0, 28.0)
                .radius(theme::RADIUS_ROW)
                .center()
                .hover(mc.hover)
                .press(mc.press)
                .on_press_tx(move |s: &mut Molly, tx| s.play_media(&play, tx))
                .child(icon(&icons::PLAY, 12.0).color(k.c.text_base)),
        )
}

/// The links in an answer at `i`: what the turn's web pages are, and the files the chat knows.
fn reply_links(
    s: &Molly,
    t: &Thread,
    history: &History,
    i: usize,
    src: &str,
    cwd: Option<&str>,
    mc: &theme::MollyColors,
) -> Links {
    if !src.contains(['`', ':']) {
        return Links::default();
    }
    let pages = history.pages(&t.items, i);
    // A chat on another machine names that machine's files.
    if t.host.is_some() {
        return Links::of(&crate::md_prep::prepare(src), &pages, &Default::default(), None, mc);
    }
    let index = (cwd.is_some() && s.rail_tree_root.as_deref() == cwd).then_some(&s.files_index);
    Links::of(&crate::md_prep::prepare(src), &pages, history.files(&t.items, cwd), index, mc)
}

/// What an answer's links go by, so it's drawn again once one is known: the turn's web calls that
/// are done, and the list of the project's files.
fn links_version(s: &Molly, t: &Thread, i: usize, src: &str) -> (usize, usize) {
    let web = t.items[crate::thread::turn_start(&t.items, i)..i]
        .iter()
        .filter(|item| matches!(item, Item::Tool { state: crate::thread::ToolState::Done, .. }))
        .count();
    (web, if src.contains('`') && s.rail_tree_root.is_some() { s.files_index.len() } else { 0 })
}

/// How tall an answer's list of sources gets before it scrolls.
const SOURCES_H: f32 = 8.5 * 28.0;

fn sources_key(chat: usize, i: usize) -> String {
    format!("sources-{chat}-{i}")
}

/// Says how many pages an answer rests on, and opens the list of them.
fn sources_button(chat: usize, i: usize, count: usize, open: bool, k: &Kit, mc: &theme::MollyColors) -> El {
    let label = if count == 1 { "1 source".to_owned() } else { format!("{count} sources") };
    let key = format!("msg-{i}-sources");
    let held = key.clone();
    let mark = disclosure(open, k);
    row()
        .key(key)
        .role("button")
        .label(label.clone())
        .expanded(open)
        .focusable(true)
        .hover_group_focus()
        .h(COPY_KEY)
        .px(theme::GUTTER)
        .gap(6.0)
        .center_y()
        .radius(theme::RADIUS_ROW)
        .hover(mc.hover)
        .press(mc.press)
        .on_press_tx(move |s: &mut Molly, tx| {
            toggle_key(s, &sources_key(chat, i));
            tx.release_stick_bottom(super::chat::timeline_key(chat));
            tx.keep_on_screen(held.clone());
        })
        .child(text(label).font(k.ty.small).color(mc.text_muted))
        .child(if open { mark } else { mark.group_opacity(0.0, 1.0) })
}

/// The way from an answer to everything it changed, until that is committed.
pub(super) fn review_button(i: usize, k: &Kit, mc: &theme::MollyColors) -> El {
    row()
        .key(format!("msg-{i}-review"))
        .role("button")
        .label("Review changes")
        .focusable(true)
        .h(COPY_KEY)
        .px(theme::GUTTER)
        .center_y()
        .radius(theme::RADIUS_ROW)
        .hover(mc.hover)
        .press(mc.press)
        .on_press(|s: &mut Molly| s.review_turn_changes())
        .child(text("Review changes").font(k.ty.small).color(mc.text_muted))
}

/// The pages behind an answer, a row each: what it is, then where. One press opens it.
fn source_list(i: usize, sources: Vec<Source>, k: &Kit, mc: &theme::MollyColors) -> El {
    let rows = sources.into_iter().enumerate().map(|(n, page)| {
        let help = streamer::plain(&page.help()).into_owned();
        let titled = !page.title.is_empty();
        let url = page.url;
        row()
            .key(format!("msg-{i}-source-{n}"))
            .role("link")
            .label(help.clone())
            .help(help)
            .focusable(true)
            .w_full()
            .h(28.0)
            .px(HANG)
            .gap(theme::GUTTER)
            .center_y()
            .radius(theme::RADIUS_ROW)
            .hover(mc.hover)
            .press(mc.press)
            .on_press_tx(move |s: &mut Molly, tx| s.open_link(&url, tx))
            .child(
                one_line(if titled { page.title } else { page.host.clone() })
                    .font(k.ty.ui)
                    .color(mc.text)
                    .shrink()
                    .min_w(0.0),
            )
            .children(
                titled.then(|| one_line(page.host).font(k.ty.small).color(mc.text_dim).shrink_by(0.0).max_w(200.0)),
            )
    });
    col()
        .key(format!("msg-{i}-source-list"))
        .role("list")
        .label("Sources")
        .mx(-HANG)
        .mt(theme::GUTTER / 2.0)
        .max_h(SOURCES_H)
        .child(col().w_full().children(rows))
        .scroll(ScrollSpec::default())
}

/// Whether the answer at `i` was cut short and waits to be carried on, with its steps closed.
fn cut_short(s: &Molly, t: &Thread, i: usize) -> bool {
    crate::trouble::waits(t) && !super::trail::turn_open(s, t, i)
}

/// Fork and Copy show on the hovered or keyboard-focused message, and `at_rest` on the one
/// reply most likely to be wanted, so they can be found without a pointer over it.
fn message_actions(
    i: usize,
    thread_id: usize,
    body: String,
    archived: bool,
    stacked: bool,
    at_rest: bool,
    morphs: &Morphs,
    k: &Kit,
    mc: &theme::MollyColors,
) -> El {
    let fork = (!archived).then(|| {
        row()
            .key(format!("msg-{i}-fork"))
            .role("button")
            .label("Fork from here")
            .help("Fork from here")
            .focusable(true)
            .size(COPY_KEY, COPY_KEY)
            .radius(theme::RADIUS_ROW)
            .center()
            .hover(mc.hover)
            .press(mc.press)
            .on_press(move |s: &mut Molly| {
                s.fork_thread(thread_id, i);
            })
            .child(icon(&icons::FORK, 14.0).color(k.c.text_muted))
    });
    let copy = copy_key(thread_id, format!("msg-{i}-copy"), "Copy message", body, morphs, mc);
    // A single column beside the prompt keeps short messages on one line in a grid.
    let actions = if stacked { col() } else { row().gap(2.0) };
    // Copy alone waits on the latest reply. Fork shows with the pointer or the keyboard on it.
    let actions = actions
        .key(format!("msg-{i}-actions"))
        .child(copy)
        .children(fork.map(|fork| if at_rest { fork.group_opacity(0.0, 1.0) } else { fork }));
    if at_rest { actions } else { actions.group_opacity(0.0, 1.0) }
}

/// What code, a command or its output sits on: a fill of its own and no outline. On a card
/// (`inset`) it's cut back to the page.
pub(super) fn code_surface(el: El, inset: bool, mc: &theme::MollyColors) -> El {
    el.w_full().radius(theme::RADIUS_ROW).fill(if inset { mc.page_card } else { mc.code_well })
}

/// A command, a file's text or what a tool reported. `lang` colours it when it's code.
pub(super) fn output_block(
    body: &str,
    lang: Option<&str>,
    place: &str,
    inset: bool,
    k: &Kit,
    mc: &theme::MollyColors,
) -> El {
    code_surface(
        // The inset is inside the viewport, so the last line keeps it at the bottom too.
        col()
            .max_h(240.0)
            .child(
                col()
                    .w_full()
                    .px(12.0)
                    .py(theme::GUTTER)
                    .child(code::code(body, lang, mc.text_muted, place, k).wrap_anywhere()),
            )
            .scroll(ScrollSpec::default()),
        inset,
        mc,
    )
}

fn diff_stats(d: &FileDiff, k: &Kit, mc: &theme::MollyColors) -> Option<El> {
    let (added, removed) = d.stats();
    stats_label(added, removed, k, mc)
}

/// Lines added and removed, or nothing when no line changed.
pub(super) fn stats_label(added: usize, removed: usize, k: &Kit, mc: &theme::MollyColors) -> Option<El> {
    let count = |n: usize, sign: char, ink| (n > 0).then(|| text(format!("{sign}{n}")).font(k.ty.small).color(ink));
    (added + removed > 0).then(|| {
        row().gap(6.0).center_y().shrink_by(0.0).children(count(added, '+', mc.diff_add_text)).children(count(
            removed,
            '\u{2212}',
            mc.diff_remove_text,
        ))
    })
}

/// A file's diff: its name, then its lines as Changes shows them.
pub(crate) fn diff_block(d: &FileDiff, inset: bool, k: &Kit, mc: &theme::MollyColors) -> El {
    let (dir, name) = d.path.rsplit_once('/').map_or(("", d.path.as_str()), |(dir, name)| (dir, name));
    let head = row()
        .w_full()
        .h(32.0)
        .px(12.0)
        .gap(theme::GUTTER)
        .center_y()
        .child(text(name.to_owned()).font(k.ty.small_medium).color(mc.text).truncate_middle().shrink().min_w(24.0))
        .child(text(dir.to_owned()).font(k.ty.small).color(mc.text_dim).truncate_head().grow(1.0).min_w(0.0))
        .children(diff_stats(d, k, mc));
    code_surface(
        col().clip_rounded(theme::RADIUS_ROW).child(head).child(
            col()
                .w_full()
                .max_h(280.0)
                .child(col().w_full().pb(theme::GUTTER).child(code::changes(&d.path, &d.patch, k, mc)))
                .scroll(ScrollSpec::default()),
        ),
        inset,
        mc,
    )
}

/// Toggles `key` in `s.expanded_tools` and returns `true` when it was opened.
pub(super) fn toggle_key(s: &mut Molly, key: &str) -> bool {
    if s.expanded_tools.remove(key) {
        false
    } else {
        s.expanded_tools.insert(key.to_owned());
        true
    }
}

/// Keep folded details discoverable without moving the text when the pointer arrives.
pub(super) fn disclosure(expanded: bool, k: &Kit) -> El {
    crate::shell::disclosure(expanded, k, k.c.text_faint)
}

/// Whether item `i` is the message that just began the chat on show. One taller than the page
/// lands at once, as any does.
fn came_from_new_chat(s: &Molly, chat: usize, i: usize) -> bool {
    i == 0 && s.just_begun(chat) && s.current_thread().is_some_and(|t| t.id == chat && !tall(&t.items[0]))
}

/// Keep prompts sized to their text. Actions sit outside the message so their
/// reserved space never looks like an empty extension of a short prompt.
fn user_message(
    s: &Molly,
    i: usize,
    t: &Thread,
    body: &str,
    files: &[Attachment],
    context: &[crate::thread::ContextRef],
    action: Option<El>,
    compact: bool,
    k: &Kit,
    mc: &theme::MollyColors,
) -> El {
    let thread_id = t.id;
    let tiles = super::attachments::sent(s, thread_id, i, files, context, k, mc);
    let tools = (!body.is_empty()).then(|| {
        message_actions(i, thread_id, body.to_owned(), t.archived, compact && action.is_some(), false, &s.morphs, k, mc)
    });
    let words = (!body.is_empty()).then(|| {
        said_words(s, format!("msg-{i}-prompt"), &format!("{thread_id}/{i}"), body, k, mc).fill(mc.bubble_user)
    });
    // What was written on New chat turns into the chat's first message.
    let first = came_from_new_chat(s, thread_id, i);
    let words = if first { words.map(|words| crate::motion::becomes(words, "first-message")) } else { words };
    // What went along sits over the words, not inside them, so a picture never stretches a
    // short prompt's bubble.
    let line = row().w_full().center_y().gap(4.0).justify_end().children(tools).children(action);
    // The keyboard goes from one to the next (`place.rs`), and Tab from there into the answer.
    let message = col()
        .role("group")
        .label("Your message")
        .focusable(true)
        .keyboard_focus_only()
        .tab_index(-1)
        .no_focus_ring()
        .w_full()
        .gap(theme::GUTTER)
        .hover_group();
    match (tiles, words) {
        (Some(tiles), None) => message.child(line.child(tiles)),
        (tiles, words) => {
            message.children(tiles.map(|tiles| row().w_full().justify_end().child(tiles))).child(line.children(words))
        }
    }
}

/// The row of message `n` of yours, sent or still waiting.
fn said_row(chat: usize, n: usize) -> String {
    format!("row-{chat}-said-{n}")
}

/// The bubble around your words, sent or still waiting (`waiting.rs`): the same size either way.
pub(super) fn said_words(s: &Molly, key: String, place: &str, body: &str, k: &Kit, mc: &theme::MollyColors) -> El {
    col()
        .key(key)
        .min_w(0.0)
        .max_w(SAID_W)
        .shrink()
        .px(2.0 * theme::GUTTER)
        .py(10.0)
        .gap(theme::GUTTER)
        .radius(theme::RADIUS_COMPOSER)
        .selection_group(true)
        .children(crate::draft_markdown::parts(body).into_iter().enumerate().map(|(n, part)| {
            let place = format!("{place}/{n}");
            match part {
                Part::Words(words) => {
                    let shown = rune::text(words.to_owned())
                        .font(k.ty.body)
                        .color(k.c.text_base)
                        .wrap()
                        .min_w(0.0)
                        .selectable(true);
                    streamer::prose(
                        crate::draft_markdown::drawn(shown, words, s.settings.rich_text_composer, mc),
                        &place,
                        words,
                    )
                }
                Part::Code(code, lang) => output_block(code, Some(&lang), &place, true, k, mc),
            }
        }))
}

/// A plan to read before it's agreed to, which the chat box asks (`ask`). It leaves every other
/// request to the box.
fn plan_to_read(thread_id: usize, item: &Item, morphs: &Morphs, k: &Kit, mc: &theme::MollyColors) -> Option<El> {
    let Item::Approval { request_id, tool, state: ApprovalState::Pending, .. } = item else { return None };
    if tool != "ExitPlanMode" {
        return None;
    }
    Some(
        request_card(format!("plan-{request_id}"), "Plan", mc)
            .child(card_head(&icons::CHECKLIST, "Plan".into(), k))
            .children(choices::body(thread_id, item, &Default::default(), morphs, k, mc)),
    )
}

/// Requests share one contour around the question, context and next actions.
pub(super) fn request_card(key: String, label: &str, mc: &theme::MollyColors) -> El {
    col()
        .key(key)
        .role("group")
        .label(streamer::plain(label))
        .w_full()
        .padding(CARD_PAD)
        .gap(12.0)
        .radius(theme::RADIUS_ROW + CARD_PAD)
        .fill(mc.card_panel)
        .border(1.0, mc.card_edge)
}

/// A card's heading: a quiet icon and the one medium-weight line in the card.
pub(crate) fn card_head(glyph: &'static Icon, headline: String, k: &Kit) -> El {
    row()
        .w_full()
        .gap(8.0)
        .child(icon(glyph, 14.0).color(k.c.text_muted).self_start().mt(3.0).a11y_hidden())
        .child(text(headline).font(k.ty.ui_medium).color(k.c.text_base).wrap_anywhere().min_w(0.0).grow(1.0).shrink())
}

/// A divider naming where the chat went: hairlines either side, the destination centred.
/// Consecutive switches name the destination once; hovering lists the full route.
fn switch_run(items: &[Item], key: String, k: &Kit, mc: &theme::MollyColors) -> El {
    let Some(Item::Switch { to, .. }) = items.last() else { return col() };
    let handoff = items.iter().any(|it| matches!(it, Item::Switch { handoff: true, .. }));
    let summary = if handoff {
        format!("Handed off to {to}")
    } else {
        let model = to.split_once(" · ").map_or(to.as_str(), |(_, name)| name);
        format!("Switched to {model}")
    };
    let route = items
        .iter()
        .filter_map(|it| match it {
            Item::Switch { from, to, handoff } => {
                Some(format!("{}: {from} to {to}", if *handoff { "Context handoff" } else { "Model changed" }))
            }
            _ => None,
        })
        .collect::<Vec<_>>()
        .join("\n");
    let rule = || el().h(1.0).grow(1.0).min_w(theme::GUTTER).fill(mc.card_edge).a11y_hidden();
    // The memo keys the outer column, so the divider keeps its own key inside it.
    col().w_full().child(
        row()
            .key(key)
            .w_full()
            .h(28.0)
            .gap(12.0)
            .center_y()
            .label(streamer::plain(&summary))
            .help(streamer::plain(&route))
            .child(rule())
            .child(
                streamer::fade(text(summary.clone()).font(k.ty.small).color(mc.text_muted), &summary)
                    .min_w(0.0)
                    .shrink(),
            )
            .child(rule()),
    )
}

/// What isn't trouble (`trouble.rs`): something Molly did, or an answer that ended the turn.
fn notice(thread: &Thread, i: usize, said: &str, ask_again: Option<usize>, k: &Kit) -> El {
    let (id, mc) = (thread.id, theme::colors(k.dark));
    let glyph = if said == crate::agent::NOT_ALLOWED { &icons::CLOSE } else { &icons::CHECK };
    let message = row()
        .role("status")
        .w_full()
        .min_h(28.0)
        .gap(8.0)
        .center_y()
        .child(icon(glyph, 14.0).color(k.c.text_muted).self_start().mt(7.0).a11y_hidden())
        .child(streamer::prose(
            rune::text(said.to_owned())
                .font(k.ty.ui)
                .color(k.c.text_muted)
                .py(4.0)
                .wrap()
                .grow(1.0)
                .shrink()
                .min_w(0.0)
                .selectable(true),
            &format!("{id}/{i}"),
            said,
        ));
    // Someone who pressed the wrong answer gets the question again.
    let Some(at) = ask_again else { return message };
    col().w_full().gap(4.0).items_start().child(message).child(
        crate::overlays::dialogs::quiet_labeled(format!("notice-ask-again-{i}"), "Ask me again", k, &mc, move |s| {
            s.retry_step(id, at)
        })
        .ml(LABEL_INSET),
    )
}

/// A reply's words, `first..=last`: its Assistant items a blank line apart.
fn reply_text(t: &Thread, first: usize, last: usize) -> String {
    let parts: Vec<&str> = t.items[first..=last]
        .iter()
        .filter_map(|i| match i {
            Item::Assistant { text } if !text.trim().is_empty() => Some(text.trim()),
            _ => None,
        })
        .collect();
    parts.join("\n\n")
}

/// Whether an item takes so much room that gliding by it would only race its words past.
fn tall(item: &Item) -> bool {
    const LINES: usize = 14;
    let lines = |words: &str| words.lines().map(|line| 1 + line.len() / 80).take(LINES + 1).sum::<usize>();
    LINES
        < match item {
            Item::User { text, .. } => lines(text),
            Item::Approval { detail, diffs, .. } => {
                lines(detail) + diffs.iter().map(|d| lines(&d.patch)).sum::<usize>()
            }
            _ => 0,
        }
}

/// Inside the edge of a card that asks for something.
pub(super) const CARD_PAD: f32 = 12.0;
/// Between a chat and its pane's sides. The title over it stands in as far, so in a narrow pane the
/// title, your messages, the answers and the chat box all share one pair of edges.
pub(super) const SIDE_INSET: f32 = 2.0 * theme::GUTTER;
pub(super) const TAIL_INSET: f32 = 2.0 * theme::GUTTER;
/// Between the parts of an answer, under a message of yours, and over it: a new turn starts well
/// apart from the one before, so a chat reads as a few exchanges and not one long column.
const PART_GAP: f32 = 12.0;
const ASKED_GAP: f32 = 2.5 * theme::GUTTER;
const TURN_GAP: f32 = 4.0 * theme::GUTTER;
/// The widest your own message gets: narrower than the answers, so the two sides tell apart.
const SAID_W: f32 = 70.0 * theme::GUTTER;

pub fn build(s: &Molly, t: &Thread, k: &Kit, dark: bool, width: f32) -> El {
    let compact = width < theme::CHAT_COMFORT_W;
    let history = t.history();
    let tail = trail::tail(t, s.settings.assistant_streaming);
    let rows = history.rows(&t.items, tail);
    let starts = &rows.starts;
    let mut list = col()
        .key("timeline")
        .growth(rune::GrowthSpec { spring: crate::motion::settle(k), ..rune::GrowthSpec::default() })
        .w_full()
        .max_w(super::chat::COLUMN_W)
        // The first message stands clear of the header, where there's the height for it.
        .pt(if s.panes.tree.is_some() { theme::GUTTER } else { TURN_GAP } + s.find_room(t.id))
        // In a short split, leave the last reply room above its 28pt action row.
        .pb(if s.panes.tree.is_some() { theme::GUTTER } else { TAIL_INSET })
        .px(SIDE_INSET);
    // The newest sign-in shows one under way, built fresh so its spinner runs.
    let waiting_card = t.signing_in.as_ref().and(history.sign_in);
    let index = history.clone();
    let id = t.id;
    let kit = k.clone();
    let row_colors = theme::colors(dark);
    let appearance = theme::capture();
    let render = move |s: &Molly, t: &Thread, row: usize| {
        theme::in_frame(appearance.clone(), || {
            let (k, mc) = (&kit, &row_colors);
            let rows = index.rows(&t.items, tail);
            // Only a table needs to know how wide the words are, so nothing else is drawn again as a
            // window changes width.
            let column = |words: &str| words.contains('|').then(|| width.min(super::chat::COLUMN_W) - 2.0 * SIDE_INSET);
            let one = |i: usize| {
                let Some(item) = t.items.get(i) else { return col() };
                if matches!(item, Item::Switch { .. }) {
                    use std::hash::{Hash, Hasher};
                    let end = rows.end(row, t.items.len());
                    let switches = &t.items[i..end];
                    let key = format!("switches-{}-{i}", t.id);
                    let mut h = std::collections::hash_map::DefaultHasher::new();
                    (dark, switches, theme::stamp()).hash(&mut h);
                    return memo(format!("item-{}-{i}", t.id), h.finish(), || switch_run(switches, key, k, mc));
                }
                if item.is_listed() {
                    use std::hash::{Hash, Hasher};
                    let items = &t.items[i..rows.end(row, t.items.len())];
                    let mut h = std::collections::hash_map::DefaultHasher::new();
                    (dark, items, theme::stamp()).hash(&mut h);
                    return memo(format!("item-{}-{i}", t.id), h.finish(), || shown_list(i, items, k, mc));
                }
                if waiting_card == Some(i) {
                    return super::trouble::sign_in(s, t, i, true, k, mc);
                }
                if s.told_on_box(t, i) {
                    return col();
                }
                if matches!(item, Item::Form { state: FormState::Pending, .. }) {
                    return super::form_card::build(s, t.id, item, k, mc, dark).unwrap_or_else(col);
                }
                // Settled items rebuild only when they (or how they're shown) change, so a streamed
                // token rebuilds the live tail, not the whole transcript.
                let version = |extra: bool| {
                    use std::hash::{Hash, Hasher};
                    let mut h = std::collections::hash_map::DefaultHasher::new();
                    (item, dark, extra, compact, theme::stamp()).hash(&mut h);
                    h.finish()
                };
                let restore = if matches!(item, Item::User { checkpoint: Some(_), .. }) {
                    s.restore_action(t.id, i)
                } else {
                    None
                };
                // A reply's last Assistant item carries Copy message, at rest on the latest reply. In a
                // split every pane has a latest reply, so there they wait for the pointer.
                let split = s.panes.tree.is_some();
                let marks = s.marks(t.id, i);
                let reply_end = index.reply_end(i, t.status);
                let stopped = super::changed::under_notice(t, i);
                let review = (reply_end.is_some_and(|(_, latest)| latest) || stopped && i + 1 == t.items.len())
                    && super::changed::to_review(s, t, i);
                let ask_again = s.not_allowed_step(t, i);
                let project_hash = {
                    use std::hash::{Hash, Hasher};
                    let mut h = std::collections::hash_map::DefaultHasher::new();
                    if let Item::Assistant { text } = item {
                        (
                            links_version(s, t, i, text),
                            s.expanded_tools.contains(&sources_key(t.id, i)),
                            column(text).map(f32::to_bits),
                        )
                            .hash(&mut h);
                    }
                    if matches!(item, Item::SignIn { .. }) {
                        (index.sign_in == Some(i), s.expanded_tools.contains(&super::trouble::sign_in_key(t.id, i)))
                            .hash(&mut h);
                    }
                    (
                        reply_end,
                        reply_end.is_some_and(|(_, latest)| latest) && cut_short(s, t, i),
                        (stopped || reply_end.is_some()).then(|| super::changed::version(s, t, i)),
                        (split, review),
                        shown_ready(s, t, i),
                        restore,
                        ask_again,
                        marks,
                        t.archived,
                    )
                        .hash(&mut h);
                    h.finish()
                };
                let render_item = || match item {
                    Item::User { text: body, attachments, context, .. } => {
                        let action = restore.map(|busy| crate::checkpoints_view::restore_button(t.id, i, busy, k, mc));
                        let message = user_message(s, i, t, body, attachments, context, action, compact, k, mc);
                        match marks {
                            Some(marks) => marks.over(message, k),
                            None => message,
                        }
                    }
                    Item::Assistant { text: body } => {
                        let cwd = s.chat_folder_path(t.id);
                        let links = reply_links(s, t, &index, i, body, cwd.as_deref(), mc);
                        let msg = col().w_full().child(reply(
                            t.id,
                            cwd.as_deref(),
                            format!("msg-{i}"),
                            body,
                            false,
                            &links,
                            &s.morphs,
                            column(body),
                            marks,
                            k,
                            mc,
                            Some(s),
                        ));
                        match reply_end {
                            Some((first, latest)) => {
                                let whole = reply_text(t, first, i);
                                let sources = index.pages(&t.items, i).sources(&whole);
                                let open = !sources.is_empty() && s.expanded_tools.contains(&sources_key(t.id, i));
                                // Half an answer isn't one to copy, and the line under it stays where it was.
                                // With the turn open, all of this is there.
                                if latest && cut_short(s, t, i) {
                                    return msg;
                                }
                                let actions = message_actions(
                                    i,
                                    t.id,
                                    whole,
                                    t.archived,
                                    false,
                                    latest && !split,
                                    &s.morphs,
                                    k,
                                    mc,
                                );
                                // They stay in view: where an answer comes from is part of it.
                                let button =
                                    (!sources.is_empty()).then(|| sources_button(t.id, i, sources.len(), open, k, mc));
                                // They're their own line, apart from the answer's last one.
                                let files = super::changed::list(s, t, i, cwd.as_deref(), k, mc);
                                let apart = if button.is_some() || review || files.is_some() {
                                    theme::GUTTER
                                } else {
                                    theme::GUTTER / 2.0
                                };
                                msg.children(files)
                                    .hover_group()
                                    .child(
                                        rune::row()
                                            .ml(-(COPY_KEY - 14.0) / 2.0)
                                            .mt(apart)
                                            .gap(2.0)
                                            .center_y()
                                            .children(review.then(|| review_button(i, k, mc)))
                                            .children(button)
                                            .child(actions),
                                    )
                                    .children(open.then(|| source_list(i, sources, k, mc)))
                            }
                            None => msg,
                        }
                    }
                    Item::Notice { text: body, .. } => {
                        let said = notice(t, i, body, ask_again, k);
                        if !stopped {
                            return said;
                        }
                        let cwd = s.chat_folder_path(t.id);
                        col()
                            .w_full()
                            .child(said)
                            .children(super::changed::list(s, t, i, cwd.as_deref(), k, mc))
                            .children(review.then(|| {
                                rune::row()
                                    .ml(-(COPY_KEY - 14.0) / 2.0)
                                    .mt(theme::GUTTER)
                                    .child(review_button(i, k, mc))
                            }))
                    }
                    // The memo owns the history key. Keep the request's own key on its child.
                    Item::Approval { .. } => col().w_full().children(plan_to_read(t.id, item, &s.morphs, k, mc)),
                    Item::SignIn { .. } => super::trouble::sign_in(s, t, i, false, k, mc),
                    Item::Form { .. } => col().w_full().children(super::form_card::build(s, t.id, item, k, mc, dark)),
                    Item::Shown { what: ShownKind::Board, .. } => {
                        col().w_full().child(told::card(s, t, i, SHOWN_MAX, k, mc))
                    }
                    Item::Shown { .. } => shown_card(s, i, item, k, mc),
                    Item::Plan { .. } | Item::Tool { .. } | Item::Thought { .. } | Item::Switch { .. } => {
                        unreachable!("drawn as a trail or a switch")
                    }
                };
                let key = format!("item-{}-{i}", t.id);
                let math = match item {
                    Item::Assistant { text } => rune_kit::math::may_have_math(text),
                    Item::Approval { tool, detail, .. } if tool == "ExitPlanMode" => {
                        rune_kit::math::may_have_math(detail)
                    }
                    _ => false,
                };
                let el = if matches!(item, Item::Assistant { text } if !pictured(text).is_empty()) {
                    col().key(key).w_full().child(render_item())
                } else if math {
                    memo(
                        key.clone(),
                        (version(restore.is_some()) ^ project_hash, rune_kit::math::version(&key)),
                        || rune_kit::math::collect(&key, render_item),
                    )
                } else {
                    memo(key, (version(restore.is_some()) ^ project_hash, came_from_new_chat(s, t.id, i)), render_item)
                };
                if s.message_match().is_some_and(|h| h.chat == t.id && h.item == i) {
                    // Inside a trail the match is not a row of its own, so it carries the key to go to.
                    let mark =
                        col().key("matched-message").w_full().radius(theme::RADIUS_ROW).fill(mc.selected).child(el);
                    col().key(format!("history-{}-{i}", t.id)).w_full().child(mark)
                } else {
                    el
                }
            };
            match rows.kinds.get(row) {
                Some(Row::Item) => {
                    let words = one(rows.starts[row]);
                    match trail::over_answer(s, t, rows, rows.starts[row], tail, k, mc) {
                        Some(under_line) => under_line(words),
                        None => words,
                    }
                }
                Some(Row::Trail { .. }) => trail::build(
                    s,
                    t,
                    rows,
                    row,
                    tail,
                    index.stamp(),
                    s.chat_folder_path(t.id).as_deref(),
                    compact,
                    k,
                    mc,
                    &one,
                ),
                // The reply still arriving, under the keys it has once it is done, so it settles in place.
                None => {
                    let (cwd, at) = (s.chat_folder_path(t.id), t.items.len());
                    let links = reply_links(s, t, &index, at, &t.streaming, cwd.as_deref(), mc);
                    let words = reply(
                        t.id,
                        cwd.as_deref(),
                        format!("msg-{at}"),
                        &t.streaming,
                        true,
                        &links,
                        &s.morphs,
                        column(&t.streaming),
                        None,
                        k,
                        mc,
                        Some(s),
                    );
                    let words = col().key(format!("item-{}-{at}", t.id)).w_full().child(words);
                    match trail::over_answer(s, t, rows, at, tail, k, mc) {
                        Some(under_line) => under_line(words),
                        None => words,
                    }
                }
            }
        })
    };
    // A trail's fold carries the rows under it.
    let fold = trail::fold(k);
    let settle = crate::motion::settle(k);
    // The agent's words land at once, so nobody waits to read them. What the person did glides.
    // A message that waited is in its place already, so it's sent without anything moving.
    let waited = t.waited;
    let glides: Vec<bool> = starts
        .iter()
        .map(|&i| {
            t.items
                .get(i)
                .is_some_and(|item| !matches!(item, Item::Assistant { .. }) && !tall(item) && waited != Some(i))
        })
        .collect();
    let asked = |row: usize| starts.get(row).is_some_and(|&i| matches!(t.items.get(i), Some(Item::User { .. })));
    let over: Vec<f32> = (0..=starts.len())
        .map(|row| match row {
            0 => 0.0,
            _ if asked(row) => TURN_GAP,
            _ if asked(row - 1) => ASKED_GAP,
            _ => PART_GAP,
        })
        .collect();
    // A turn under way that has spoken makes room at once: unfolding, its row would hide the last
    // sentence as it goes from the row under it into this one.
    let spoke = rows.kinds.iter().rposition(|k| matches!(k, Row::Trail { .. })).filter(|&row| {
        tail != Tail::Settled
            && t.items[starts[row]..rows.end(row, t.items.len())].iter().any(|i| matches!(i, Item::Assistant { .. }))
    });
    let moves = move |el: El, row: usize, kind: Option<&Row>| {
        // The room over a row is its own, so it goes with the row as it leaves.
        let el = col().w_full().pt(over.get(row).copied().unwrap_or(PART_GAP)).child(el);
        match kind {
            Some(Row::Trail { .. }) if spoke != Some(row) => el.fold_glide(fold),
            Some(Row::Item) if glides.get(row).copied().unwrap_or(false) => el.fold_glide(settle),
            // Words that lead up to more work go on in the row over this one, in the same place. These
            // cover for them until that row has its room.
            None => el
                .fold_glide(rune::Spring::NONE)
                .transition(rune::Transition::asymmetric(rune::Transition::none(), rune::Transition::opacity()))
                .transition_motion(rune::Anim::INSTANT, rune::Curve::tween(0.12, rune::Easing::EASE_IN)),
            _ => el.fold_glide(rune::Spring::NONE),
        }
    };
    let count = starts.len() + usize::from(s.settings.assistant_streaming && !t.streaming.is_empty());
    if rows.is_long() {
        let keys = history.clone();
        let kinds = history.clone();
        let rows = col()
            .key(format!("history-{id}"))
            .w_full()
            .growth(rune::GrowthSpec { spring: settle, ..rune::GrowthSpec::default() })
            .virtual_rows(
                count,
                84.0,
                move |s: &Molly, row| {
                    let at = s
                        .threads
                        .iter()
                        .find(|t| t.id == id)
                        .map(|t| keys.rows(&t.items, tail).starts.get(row).copied().unwrap_or(t.items.len()));
                    format!("history-{id}-{}", at.unwrap_or(row)).into()
                },
                move |s: &Molly, row| {
                    let Some(t) = s.threads.iter().find(|t| t.id == id) else { return col() };
                    moves(render(s, t, row), row, kinds.rows(&t.items, tail).kinds.get(row))
                },
            )
            .on_visible_rows(move |s: &mut Molly, seen| s.see_rows(id, seen))
            .virtual_rows_version((id, rows.keys))
            .virtual_overscan(1.0, 0.5);
        // The view follows the end of the list, so the list shortens as smoothly as a trail in it.
        let history = col().key("history").w_full().child(rows);
        list = list.child(if waited.is_some_and(|at| at + 1 >= t.items.len()) {
            history.fold_glide(rune::Spring::NONE)
        } else if tail == Tail::Settled {
            history.arrives_whole()
        } else {
            history.fold_glide(fold)
        });
    } else {
        let last_trail = rows.kinds.iter().rposition(|kind| matches!(kind, Row::Trail { .. }));
        for row in 0..count {
            let at = starts.get(row).copied().unwrap_or(t.items.len());
            // Your messages are known by their place among them, so one that waits is the same row once sent.
            let key = if asked(row) {
                said_row(id, history.said.partition_point(|&said| said < at))
            } else {
                format!("row-{id}-{at}")
            };
            list = list.child(moves(render(s, t, row), row, rows.kinds.get(row)).key(key));
            // An answered request is a step of the trail over it. Its card's row stays, empty, so
            // the chat closes up over it in one glide whatever arrives meanwhile.
            if Some(row) == last_trail {
                let answered = |i: &usize| *i != at && matches!(t.items[*i], Item::Approval { .. } | Item::Form { .. });
                list = list.children((at..rows.end(row, t.items.len())).filter(answered).map(|i| {
                    col().key(format!("row-{id}-{i}")).w_full().fold_glide(if tall(&t.items[i]) {
                        rune::Spring::NONE
                    } else {
                        settle
                    })
                }));
            }
        }
    }
    // What you wrote meanwhile stands under the answer it waits for, where it will be once sent.
    let said = history.said.len();
    list.children(super::waiting::messages(s, t, k, &theme::colors(dark)).into_iter().enumerate().map(
        |(n, message)| {
            col()
                .key(said_row(id, said + n))
                .w_full()
                .pt(if count + n == 0 { 0.0 } else { TURN_GAP })
                .child(message)
                .fold_glide(settle)
                .transition(rune::Transition::none())
        },
    ))
}
