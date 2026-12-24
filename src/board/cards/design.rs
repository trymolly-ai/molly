//! A design on the board: its live page over a picture of it, its name, and, until there is a
//! page, the line that asks for one.

use rune::{El, SurfaceFit, Tx, col, el, row};
use rune_kit::Kit;

use super::{Look, NAME_INSET, PAD, chat, files, name_field, title};
use crate::activity::Attention;
use crate::board::BoardKey;
use crate::board::design;
use crate::board::model::{Board, Card, CardId, Kind, overlaps};
use crate::browser_view::button;
use crate::design::STARTERS;
use crate::design::live::{self, Inside, Shown};
use crate::icons;
use crate::state::Molly;
use crate::streamer::{one_line, text};
use crate::theme::{self, MollyColors};

/// The line over a design that names it, in points on the page.
pub(crate) const NAME_H: f32 = 22.0;
/// How far over it the words of that line reach.
const NAME_WORDS: f32 = 16.0;
/// The most the line that asks for a design takes across, and the least room it needs.
const ASK_W: f32 = 380.0;
pub(crate) const ASK_ROOM: [f32; 2] = [150.0, 72.0];
/// The least height for the pages to start from under it, and how wide they get in one line.
const START_ROOM: f32 = 240.0;
const START_W: f32 = 420.0;
/// The least height for what can be done while a page can't run, and the widths for it in one line
/// and in whole words.
const READY_ROOM: f32 = 180.0;
const ACTS_W: f32 = 330.0;
const SAID_W: f32 = 200.0;
/// The least width a design's name is written in.
const NAMING_W: f32 = 160.0;
/// The least width for a design's name and what to do in it side by side.
const HINT_W: f32 = 360.0;

/// Where what someone wants a design to be is kept while it's written.
pub(crate) fn wish_key(key: BoardKey, id: CardId) -> String {
    format!("board-wish-{}-{id}", key.unwrap_or(0))
}
/// Which design a `wish_key` is about.
pub(crate) fn wish_of(name: &str) -> Option<(BoardKey, CardId)> {
    let (chat, id) = name.strip_prefix("board-wish-")?.split_once('-')?;
    Some((Some(chat.parse().ok()?).filter(|chat| *chat != 0), id.parse().ok()?))
}
pub(crate) fn field_key(id: CardId) -> String {
    format!("board-wish-to-{id}")
}

/// Whether a design's name has room over it. It's as large at any zoom, so from far enough away
/// it would be written over whatever is above.
pub(crate) fn names(board: &Board, c: &Card, scale: f32) -> bool {
    let over = [c.x, c.y - NAME_WORDS / scale, c.w, NAME_WORDS / scale];
    !board.cards.iter().any(|other| {
        other.id != c.id
            && !matches!(other.kind, Kind::Group { .. } | Kind::Arrow { .. })
            && overlaps(other.rect(), over)
    })
}

/// Laid out in points on the page, however far the board is zoomed.
fn on_page(scale: f32, e: El) -> El {
    e.origin(0.0, 0.0).scale(1.0 / scale)
}

pub(super) fn card(
    s: &Molly,
    key: BoardKey,
    c: &Card,
    base: El,
    writing: Option<&rune::TextEdit>,
    look: Look,
    scale: f32,
    k: &Kit,
    mc: &MollyColors,
) -> El {
    let Kind::Design { page, .. } = &c.kind else { return base };
    let inside = s.boards.get(&key).and_then(|ui| ui.inside).filter(|(id, _)| *id == c.id).map(|(_, how)| how);
    let pulled = s
        .boards
        .get(&key)
        .is_some_and(|ui| matches!(ui.gesture, crate::board::input::Gesture::Size { id, .. } if id == c.id));
    let (at, size) = ((key, c.id), [c.w, c.h]);
    let on = match page {
        None => asking(s, key, c, scale, k, mc),
        Some(page) if s.designs.store.html(page).is_none() => row().size(c.w, c.h).child(on_page(
            scale,
            row()
                .size(c.w * scale, c.h * scale)
                .center()
                .px(PAD)
                .child(text("This page isn’t on this computer").font(k.ty.ui).color(mc.text_muted)),
        )),
        Some(page) => {
            if look.seen {
                s.designs.live.show(Shown { at, page: page.clone(), size, zoom: scale, inside });
            }
            // Its last picture of any size keeps its shape: a page grows from its top left corner.
            let picture = s.designs.store.pictured(page, size).map(|(path, [w, h])| {
                let image = files::picture(s, &path, w.max(h) * scale);
                let tall = c.w * h / w;
                row().absolute(0.0, 0.0).size(c.w, tall).pixels_fit(image.pixels(), SurfaceFit::Fill)
            });
            let running = s.designs.live.draw(&s.browser.pages, at, size).map(|page| page.absolute(0.0, 0.0));
            let bare = picture.is_none() && running.is_none();
            let without = bare.then(|| waiting(s, key, c, scale, k, mc)).flatten();
            let surface = el().size(c.w, c.h).children(picture).children(running).children(without);
            if inside.is_some() { live::hands(s, at, surface) } else { surface }
        }
    };
    let round = theme::RADIUS_ROW;
    let base = super::lifted(base, look, mc).radius(round).fill(mc.composer_surface);
    // Someone inside it sees where the page ends and the board begins.
    let base = if inside.is_some() { base.outline(2.0 / scale, 0.0, mc.pick_edge) } else { base };
    base.child(col().size(c.w, c.h).radius(round).clip_rounded(round).child(on))
        .children(super::edged(s, (1.0 / scale).max(1.0), round, mc))
        .child(match writing {
            // Room to write in, however small the design is on the page.
            Some(edit) => on_page(
                scale,
                row()
                    .absolute(-NAME_INSET / scale, -NAME_H / scale)
                    .size((c.w * scale).max(NAMING_W) + NAME_INSET, NAME_H)
                    .child(name_field(key, c.id, edit, "Design name", k.ty.small.line_height, k.ty.small, k)),
            ),
            None if look.selected || s.board(key).is_none_or(|b| names(b, c, scale)) => {
                name(s, c, look.selected, pulled, wrong(s, at, c), hint(s, at, inside), scale, k, mc)
            }
            None => el(),
        })
}

/// What to do first, for someone who has just started editing.
fn hint(s: &Molly, at: crate::design::At, inside: Option<Inside>) -> Option<&'static str> {
    (inside == Some(Inside::Edit) && s.designs.live.picked(at).is_none()).then_some("Click a part to change it")
}

/// Whether something is the matter with a design, in a word.
fn wrong(s: &Molly, at: crate::design::At, c: &Card) -> Option<&'static str> {
    // It hung or crashed: what's drawn is its last picture.
    if s.designs.live.stopped(at) {
        return Some("Stopped");
    }
    design::broken(s, c).then_some("Errors")
}

/// The design's name over its top left corner and, while someone pulls at it, its size at the other.
fn name(
    s: &Molly,
    c: &Card,
    selected: bool,
    pulled: bool,
    wrong: Option<&'static str>,
    hint: Option<&'static str>,
    scale: f32,
    k: &Kit,
    mc: &MollyColors,
) -> El {
    let wide = c.w * scale;
    let ink = if selected { mc.text } else { mc.text_muted };
    let line = |words: String, ink| text(words).font(k.ty.small).color(ink);
    // What to do in there matters more than its size, and on a phone's width more than its name.
    if let Some(hint) = hint.filter(|_| wide < HINT_W) {
        return on_page(
            scale,
            row()
                .absolute(0.0, -NAME_H / scale)
                .size(wide, NAME_H)
                .inert()
                .a11y_hidden()
                .child(line(hint.into(), mc.text).truncate_fade().min_w(0.0)),
        );
    }
    let measure = hint.map(|hint| line(hint.into(), mc.text).shrink_by(0.0)).or_else(|| {
        (pulled && wide >= 220.0).then(|| {
            line(format!("{} × {}", c.w.round(), c.h.round()), mc.text_muted)
                .font_features([(*b"tnum", 1)])
                .shrink_by(0.0)
        })
    });
    on_page(
        scale,
        row()
            .absolute(0.0, -NAME_H / scale)
            .size(wide, NAME_H)
            .gap(theme::GUTTER)
            .inert()
            .a11y_hidden()
            .child(one_line(title(s, c)).font(k.ty.small).color(ink).min_w(0.0))
            .children(wrong.map(|wrong| {
                row()
                    .gap(6.0)
                    .center_y()
                    .shrink_by(0.0)
                    .child(el().size(6.0, 6.0).radius(theme::RADIUS_FULL).fill(mc.attention))
                    .child(line(wrong.into(), mc.text))
            }))
            .child(el().grow(1.0))
            .children(measure),
    )
}

/// Over a page with nothing to show yet: why Molly's browser can't run it, and where it can be
/// seen all the same.
fn waiting(s: &Molly, key: BoardKey, c: &Card, scale: f32, k: &Kit, mc: &MollyColors) -> Option<El> {
    let room = [c.w * scale, c.h * scale];
    if room[0] < ASK_ROOM[0] || room[1] < ASK_ROOM[1] {
        return None;
    }
    let (why, fixable) = crate::browser_view::unready(&s.browser)
        .or_else(|| s.designs.live.failed().map(crate::browser_view::failure))?;
    let (id, w) = (c.id, room[0] - 2.0 * PAD);
    let line = |words: &str, font, ink| {
        text(words.to_owned()).font(font).color(ink).wrap().align(rune::Align::Center).max_w(ASK_W.min(w))
    };
    // A phone's width has room for only the verb.
    let said = |short: &'static str, whole: &'static str| if w < SAID_W { short } else { whole };
    let [setting, outside] = ["Set up the browser", "Open in your browser"];
    let set_up = fixable.then(|| {
        button(format!("board-set-up-{id}"), said("Set up", setting), false, true, k, mc, |s: &mut Molly, _| {
            s.browser.pages.restart()
        })
        .label(setting)
        .press_on_return()
    });
    let outside =
        button(format!("board-outside-{id}"), said("Open", outside), false, true, k, mc, move |s: &mut Molly, tx| {
            design::open_outside(s, key, id, tx)
        })
        .label(outside)
        .press_on_return();
    let acts =
        if w >= ACTS_W { row() } else { col().items_center() }.gap(theme::GUTTER).children(set_up).child(outside);
    let words = col().gap(4.0).items_center().child(line("Your design is ready", k.ty.ui_medium, mc.text)).child(line(
        &why,
        k.ty.ui,
        mc.text_muted,
    ));
    Some(on_page(
        scale,
        col()
            .absolute(0.0, 0.0)
            .size(room[0], room[1])
            .center()
            .gap(12.0)
            // One that's too low for all of it still says why.
            .children((room[1] >= READY_ROOM).then_some(words).or_else(|| Some(line(&why, k.ty.ui, mc.text_muted))))
            .children((room[1] >= READY_ROOM).then_some(acts)),
    ))
}

/// A design nobody has made yet: what it should be, or that it's on its way.
fn asking(s: &Molly, key: BoardKey, c: &Card, scale: f32, k: &Kit, mc: &MollyColors) -> El {
    let room = [c.w * scale, c.h * scale];
    let w = ASK_W.min(room[0] - 2.0 * PAD);
    let thread = key.and_then(|id| s.threads.iter().find(|t| t.id == id));
    let quiet =
        |words: String| text(words).font(k.ty.ui).color(mc.text_muted).wrap().align(rune::Align::Center).max_w(w);
    let made = room[0] >= ASK_ROOM[0] && room[1] >= START_ROOM && !design::on_its_way(s, key, c.id);
    // One under the other in a phone's width.
    let made = made.then(|| {
        if room[0] - 2.0 * PAD >= START_W { row().center_y() } else { col().items_center() }
            .child(text("Or start with:").font(k.ty.ui).color(mc.text_muted).mx(4.0))
            .children(STARTERS.iter().enumerate().map(|(n, (name, _))| {
                let id = c.id;
                row()
                    .key(format!("board-start-{id}-{n}"))
                    .role("button")
                    .label(format!("Start with: {name}"))
                    .focusable(true)
                    .press_on_return()
                    .h(28.0)
                    .px(theme::GUTTER)
                    .center()
                    .radius(theme::RADIUS_ROW)
                    .hover(mc.hover)
                    .press(mc.press)
                    .on_press_tx(move |s: &mut Molly, tx: &mut Tx| design::start_from(s, key, id, n, tx))
                    .child(text(*name).font(k.ty.ui).color(mc.text))
            }))
    });
    let body = if room[0] < ASK_ROOM[0] || room[1] < ASK_ROOM[1] {
        None
    } else if design::on_its_way(s, key, c.id)
        && thread.is_some_and(|t| t.attention() == Some(Attention::Input) || t.has_pending_approval())
    {
        Some(quiet("Waiting for your answer".into()))
    } else if design::on_its_way(s, key, c.id) {
        Some(
            row()
                .gap(theme::GUTTER)
                .center_y()
                .child(rune_kit::Spinner::new().size(theme::ICON_ROW).build(k))
                .child(quiet("Designing".into())),
        )
    } else if let Some(why) = s.no_designs(thread) {
        Some(quiet(why))
    } else {
        let (id, draft) = (c.id, wish_key(key, c.id));
        let written = s.window_text.get(&draft).is_some_and(|edit| !edit.text.trim().is_empty());
        let send = move |s: &mut Molly, _: &mut Tx| design::wish(s, key, id);
        let words = "What should it look like?";
        let short = if w < 190.0 { "Describe it" } else { words };
        let act = written.then(|| {
            chat::round(&format!("board-wish-send-{id}"), "Send", &icons::SEND_ARROW, true, mc).on_press_tx(send)
        });
        Some(chat::line(
            s,
            draft,
            field_key(id),
            chat::Line { w, label: words, placeholder: short, send: &send },
            act,
            k,
            mc,
        ))
    };
    el().size(c.w, c.h)
        .child(on_page(scale, col().size(room[0], room[1]).center().gap(theme::GUTTER).children(body).children(made)))
}
