//! The board's page: the cards, their tools, and the chat box under them.
//!
//! The cards fill the page and run behind the chat box, which stands exactly where it does in
//! the chat. Panning moves what's drawn without building it again (`ZoomPan`), so a build draws
//! the cards a good way past the page's edges and the next one waits until the page gets there.

use rune::{
    Anim, Color, Cursor, El, LineCap, Live, Path, PayloadHoverPhase, PointerButton, Shape, canvas_with,
    canvas_with_live, col, el, icon, row,
};
use rune_kit::Kit;
use rune_kit::zoom_pan::ZoomPanGeom;
use std::cell::RefCell;
use std::collections::{BTreeSet, HashMap};

use super::cards::{chat, page};
use super::input::{self, CANVAS, EDGE, Gesture, SLIGHT, Tool};
use super::model::{self, Board, Card, CardId, Form, Heads, Kind, TextSize, Tone};
use super::{BoardKey, BoardUi, arrive, ask, cards, design, far, glide, next, paper, wire};
use crate::activity::Attention;
use crate::design::live::Inside;
use crate::pages::choices::{self, Choice};
use crate::panes::ChatDrag;
use crate::state::{Molly, Overlay};
use crate::streamer::{self, one_line, text};
use crate::thread::{ApprovalState, Item, OptionKind, Thread, ThreadStatus};
use crate::{icons, motion, theme};

/// The chat box's height until it has been laid out once.
pub(crate) const DOCK_GUESS: f32 = 124.0;
/// How small and how large the board draws.
pub(crate) const ZOOM: [f32; 2] = [0.1, 4.0];
/// How far past the page's edges cards are drawn, in points on the page.
const PAST: f32 = 480.0;
/// The header's Add. While a tool is in hand it says which, and puts it away.
pub(crate) const ADD_KEY: &str = "board-add";
/// A floating strip of keys: 28pt keys, 4pt in.
pub(super) const STRIP_H: f32 = 36.0;
/// How far the floating strips keep from the page's edges and from the cards they're about.
pub(super) const AWAY: f32 = theme::GUTTER;
/// With more than this many things in sight they're too small for sharp edges to tell, and a word
/// typed in the chat box shouldn't draw them all again.
const MANY: usize = 200;
/// Where the page is clear of the tools in its header, from the top.
pub(crate) const TOOLS_FOOT: f32 = AWAY;
const ZOOM_W: f32 = 48.0;
/// The keys the menus stand by.
pub(crate) const FIND_KEY: &str = "board-find-chat";
pub(crate) const ZOOM_KEY: &str = "board-zoom";
pub(crate) const STYLE_KEY: &str = "board-style";
pub(crate) const EDIT_KEY: &str = "board-design-edit";
pub(crate) const DONE_KEY: &str = "board-design-done";
pub(crate) const ADJUST_KEY: &str = "board-adjust";
pub(crate) const MORE_KEY: &str = "board-more";
pub(crate) const COLOR_KEY: &str = "board-element-color";
pub(crate) const LOOK_KEY: &str = "board-element-look";
pub(crate) const PART_KEY: &str = "board-element-part";
/// How many earlier pages a design's list shows.
pub(crate) const VERSIONS: usize = 12;
/// How wide the keys and the line for a picked element are.
const ELEMENT_W: f32 = 392.0;
/// How large the ends of the selected arrow are to take hold of.
const HANDLE: f32 = 10.0;
/// The space between dots at full size, and the least there is on the page.
const DOTS: f32 = 24.0;
const DOTS_LEAST: f32 = 12.0;
/// How far a dot reaches from its middle, as in `dots.wgsl`.
const DOT: f32 = 0.75;

const DOTS_SRC: &str = include_str!("dots.wgsl");

thread_local! {
    static DOTS_SPEC: rune::ShaderSpec = rune::ShaderSpec::new(DOTS_SRC);
}

/// The key `cards::card` gives a card.
pub(crate) fn card_key(id: CardId) -> String {
    format!("board-card-{id}")
}

/// Where the board's points fall on the page in this build, or in a picture nobody can come closer to.
#[derive(Clone, Copy)]
pub(crate) struct Place {
    pub scale: f32,
    pub zero: [f32; 2],
    pub picture: bool,
}

impl Place {
    pub(super) fn on_page(self, [x, y, w, h]: [f32; 4]) -> [f32; 4] {
        [self.zero[0] + x * self.scale, self.zero[1] + y * self.scale, w * self.scale, h * self.scale]
    }

    fn on_board(self, [x, y, w, h]: [f32; 4]) -> [f32; 4] {
        [(x - self.zero[0]) / self.scale, (y - self.zero[1]) / self.scale, w / self.scale, h / self.scale]
    }

    /// The part of the board a `size` page shows.
    fn shown(self, [w, h]: [f32; 2]) -> [f32; 4] {
        self.on_board([0.0, 0.0, w, h])
    }
}

fn place(ui: &BoardUi) -> Place {
    Place { scale: ui.zoom.scale(), zero: ui.zoom.world_to_screen([0.0, 0.0]), picture: false }
}

/// Whether the last build still serves after a pan. What stands over the cards moves with them.
pub(crate) fn follow(board: &Board, ui: &mut BoardUi) -> bool {
    let (page, seen) = (place(ui).shown(ui.size.get()), ui.seen());
    let drawn = ui.drawn.get();
    let inside =
        model::contains(drawn, [page[0], page[1]]) && model::contains(drawn, [page[0] + page[2], page[1] + page[3]]);
    let news = board.cards.iter().any(|c| ui.news.contains_key(&c.id) && model::overlaps(seen, c.rect()));
    let keys = match (ui.keys.get(), keys_at(board, ui, place(ui))) {
        (Some(_), Some(at)) => {
            ui.keys_at.set(at);
            true
        }
        (shown, at) => shown.is_none() == at.is_none(),
    };
    // A design starts and stops running as it comes into sight and leaves it.
    let running = in_sight(board, page) == *ui.running.borrow();
    inside && !news && keys && running && next::serves(board, ui)
}

/// Takes the keys of a design's picked element and a permission along; whether they're there as
/// before.
pub(crate) fn follow_element(s: &Molly, key: BoardKey) -> bool {
    let Some((board, ui)) = s.board(key).zip(s.boards.get(&key)) else { return false };
    let at = element_at(s, key, board, ui, place(ui));
    if let Some(at) = at {
        ui.element_at.set(at);
    }
    at.is_some() == ui.element.get() && ask::follow(s, key, board, ui, place(ui))
}

/// The designs a page shows any of.
fn in_sight(board: &Board, page: [f32; 4]) -> BTreeSet<CardId> {
    board
        .cards
        .iter()
        .filter(|c| matches!(c.kind, Kind::Design { page: Some(_), .. }) && model::overlaps(page, c.rect()))
        .map(|c| c.id)
        .collect()
}

const GROWS: rune::WakeKey = rune::WakeKey::new(0x5c4e_d0ba);

/// Called from `poll`: lets what the agent did glide into place, and keeps where the page looks.
pub(crate) fn tick(s: &mut Molly, tx: &mut rune::Tx) -> bool {
    let key = s.board_key();
    let showing = s.board_showing();
    let hidden: Vec<BoardKey> = s.boards.keys().copied().filter(|other| !showing || *other != key).collect();
    for other in hidden {
        cards::finish_editing(s, other);
        let Some(ui) = s.boards.get_mut(&other) else { continue };
        if ui.gesture != Gesture::Idle || ui.space {
            ui.let_go();
        }
        (ui.arrived, ui.shown, ui.glide) = (false, false, Default::default());
        design::step_out(s, other);
    }
    if !showing {
        s.board_clear = None;
        return false;
    }
    if s.board_clear.is_some() && s.boards.get(&key).is_some_and(|ui| ui.size.get() != [0.0; 2]) {
        input::place(s, key, tx);
    }
    let settled = design::settle(s, key) | close_idle(s, key, tx);
    let long = s.current_thread().map(|t| t.items.len());
    let chats = s.board(key).into_iter().flat_map(|b| &b.cards).filter(|c| matches!(c.kind, Kind::Chat { .. }));
    let answering = chats.map(|c| c.id).find(|id| tx.focus_within(&chat::field_key(*id)));
    let empty = s.box_is_empty();
    let ui = s.boards.entry(key).or_default();
    // What was said before the board was first looked at isn't news.
    if ui.read.is_none() {
        ui.read = long;
    }
    let settled = settled | (std::mem::replace(&mut ui.answering, answering) != answering);
    // Its keys work as soon as it's there, unless the person is in the middle of something else.
    let came = !std::mem::replace(&mut ui.shown, true) && !tx.by_keys();
    if came && s.overlay.is_none() && matches!(tx.focused(), None | Some("chat-or-board")) {
        tx.focus(if ui.paper.is_some() { cards::EDITOR } else { CANVAS }, false);
    }
    let ink = ui.ink.borrow().clone();
    // Words put away, or left with Escape, leave nothing focused: the board's keys go on from there.
    let away = tx.focus_within(crate::browser::COMPOSER_KEY);
    let writing = ui.editing.is_some() || away;
    if std::mem::replace(&mut ui.wrote, writing)
        && !writing
        && ui.paper.is_none()
        && s.overlay.is_none()
        && tx.focused().is_none()
    {
        tx.focus(CANVAS, false);
    }
    let arrived = std::mem::take(&mut ui.arrived);
    if arrived {
        tx.animated();
    }
    // The button that answered goes before the box has the keyboard back.
    let (inside, answers) = (tx.focus_within("composer"), tx.focus_within("board-ask"));
    ui.went &= empty && (inside || answers || tx.focused().is_none());
    // The keys in its one line open a list over it, and the box stays as it is under a list.
    let held = if matches!(s.overlay, Some(crate::state::Overlay::ComposerMenu(_))) {
        ui.held
    } else {
        inside && !ui.went && (ui.held || !matches!(tx.focused(), Some("permission" | "composer-mode")))
    };
    // The press that brings the keyboard there lands at once, so the box grows right after it.
    let turns = ui.held != held && ui.turns;
    ui.turns = ui.held != held && !turns;
    if ui.turns {
        tx.wake_after_key(GROWS, std::time::Duration::ZERO);
    }
    if turns {
        (ui.held, ui.grown) = (held, tx.clock() + 0.3);
        tx.animated();
    }
    ui.grows = tx.clock() < ui.grown;
    let arrived = arrived | settled | turns | (std::mem::replace(&mut ui.away, away) != away);
    let arrived = arrived | arrive::tick(s, key, tx) | glide::tick(s, key, tx);
    s.designs.live.set_outline(ink);
    cards::settle_paper(s, key);
    let Some(ui) = s.boards.get(&key) else { return arrived };
    if !ui.placed.get() || ui.gesture != Gesture::Idle || ui.paper.is_some() {
        return arrived;
    }
    let (seen, view, news) = (ui.seen(), ui.view(), ui.news.len());
    let Some(board) = s.board_mut(key) else { return arrived };
    let looks = (!board.cards.is_empty()).then_some(view);
    if board.view != looks {
        board.view = looks;
    }
    let met: Vec<CardId> = board.cards.iter().filter(|c| model::overlaps(seen, c.rect())).map(|c| c.id).collect();
    if let Some(ui) = s.boards.get_mut(&key).filter(|_| news > 0) {
        for id in met {
            ui.news.remove(&id);
        }
    }
    arrived || s.boards.get(&key).is_some_and(|ui| ui.news.len() != news)
}

/// Closes a menu about the selection when that's gone, as when an agent took it away. With
/// nothing in it the menu doesn't show, but it would still hold the keys.
fn close_idle(s: &mut Molly, key: BoardKey, tx: &mut rune::Tx) -> bool {
    let Some((board, ui)) = s.board(key).zip(s.boards.get(&key)) else { return false };
    let mut chosen = board.cards.iter().filter(|c| ui.selected.contains(&c.id));
    let idle = match s.overlay {
        Some(Overlay::BoardAdjust | Overlay::BoardVersions | Overlay::BoardMore) => {
            ui.selected.len() != 1 || !chosen.any(|c| matches!(c.kind, Kind::Design { page: Some(_), .. }))
        }
        Some(Overlay::BoardStyle) => !chosen.any(|c| c.kind.takes_tone()),
        Some(Overlay::BoardColor | Overlay::BoardLook | Overlay::BoardPart) => design::picked(s, key).is_none(),
        _ => false,
    };
    if idle {
        s.overlay = None;
        tx.focus(CANVAS, false);
    }
    idle
}

/// What the pane is filled with, up into its header: the board's own ground, unless a chat shows or
/// a note is open on its own, which is a page to read.
pub(crate) fn ground(s: &Molly, mc: &theme::MollyColors) -> rune::Color {
    let key = s.board_key();
    let reading = s.board(key).zip(s.boards.get(&key)).is_some_and(|(board, ui)| paper::shown(board, ui).is_some());
    if s.board_showing() && !reading { theme::board_ground(mc) } else { mc.page_card }
}

pub(crate) fn build(s: &Molly, k: &Kit, dark: bool, size: (f32, f32), show_toast: bool) -> El {
    let mc = theme::colors(dark);
    let key = s.board_key();
    let Some(board) = s.board(key) else { return col() };
    let roomy = cards::with_room(s, key, board);
    let board = roomy.as_ref().unwrap_or(board);
    let fresh;
    let ui = match s.boards.get(&key) {
        Some(ui) => ui,
        None => {
            fresh = BoardUi::default();
            &fresh
        }
    };
    let size = [size.0, size.1];
    ui.size.set(size);
    // The chat box can stand just as it did on another chat's board, and then says nothing.
    if let Some(clear) = s.board_clear {
        ui.dock.set(size[1] - clear);
    }
    ui.zoom.measure(ZoomPanGeom { min_scale: ZOOM[0], max_scale: ZOOM[1], ..ZoomPanGeom::unbounded(size) });
    let at = if ui.placed.get() {
        place(ui)
    } else {
        let v = input::first_view(board, ui);
        Place { scale: v.scale, zero: [size[0] / 2.0 - v.x * v.scale, size[1] / 2.0 - v.y * v.scale], picture: false }
    };
    let paper = paper::shown(board, ui);
    let news = (ui.gesture == Gesture::Idle && paper.is_none()).then(|| news(board, ui, k, &mc)).flatten();
    let busy = s
        .current_thread()
        .is_some_and(|t| t.has_pending_approval() || t.status == ThreadStatus::Working || s.turn_running(t.id));
    let empty = (board.cards.is_empty() && !ui.gesture.moving() && !busy).then(|| empty(s, ui, k, &mc));
    // What it says stands over the keys beside what's selected, whichever they reach into.
    let above = el().key("board-stack").w_full().grow(1.0).min_h(0.0).paint_order(1).children(empty).children(
        crate::overlays::toast::dock(s, k, dark, theme::GUTTER, news, show_toast && !crate::pages::chat::on_box(s)),
    );
    // What it asks beside something on the page, the chat box doesn't ask again.
    let asked = ask::beside(s, key, board, ui, at, k, &mc);
    // The page's own size says how much of its foot the box takes, before anything is fitted to it.
    let dock = crate::pages::chat::dock(s, k, dark, size[0], reply(s, ui, size[0], k, &mc)).on_layout_tx(
        move |s: &mut Molly, [_, y, _, _], tx| {
            let clear = y - theme::GUTTER - theme::PANE_HEADER_H;
            s.board_clear = Some(clear);
            let Some(ui) = s.boards.get(&key).filter(|ui| ui.size.get() != [0.0; 2]) else { return };
            ui.dock.set(ui.size.get()[1] - clear);
            if ui.placed.get() {
                tx.live_only();
            } else {
                input::place(s, key, tx);
            }
        },
    );
    // Over a dark page or a light one, in the colour what's selected is ringed in.
    *ui.ink.borrow_mut() = rune_kit::Hsv::from_color(mc.focus_edge).hex();
    let main = col().key("main").w_full().h_full().fill(ground(s, &mc));
    if let Some(note) = paper {
        // No design is in sight.
        s.designs.live.begin();
        ui.running.borrow_mut().clear();
        return main.child(paper::build(s, key, ui, note, k, dark)).child(above).child(dock);
    }
    main.child(canvas(s, key, board, ui, at, k, dark))
        .child(above)
        .child(dock)
        .children(selection_keys(s, board, ui, at, k, dark))
        .children(element_keys(s, key, board, ui, at, k, dark))
        .children(asked)
}

pub(crate) fn canvas(s: &Molly, key: BoardKey, board: &Board, ui: &BoardUi, at: Place, k: &Kit, dark: bool) -> El {
    let mc = theme::colors(dark);
    let size = ui.size.get();
    let [x, y, w, h] = at.shown(size);
    let past = PAST / at.scale;
    let drawn = [x - past, y - past, w + 2.0 * past, h + 2.0 * past];
    ui.drawn.set(drawn);
    s.designs.live.begin();
    let running = in_sight(board, [x, y, w, h]);
    let (moving, copying) = match &ui.gesture {
        Gesture::Move { ids, copy, .. } => (Some(ids), *copy),
        _ => (None, false),
    };
    let sizing = input::sizing(board, ui);
    let (aimed, making, led) = (input::aiming(board, ui), input::drawing(board, ui), next::led(board, ui));
    let writing = ui.editing.as_ref().map(|(id, _)| *id);
    // The pan is live once the page has looked anywhere: what's laid out is the page unpanned.
    let pan = if ui.placed.get() { ui.zoom.resolved().1 } else { [0.0; 2] };
    let zero = [at.zero[0] - pan[0], at.zero[1] - pan[1]];
    let still = Live::new([0.0; 2]);
    let live = if ui.placed.get() { ui.zoom.pan_live_binding() } else { &still };
    let in_hand = |c: &Card| moving.is_some_and(|ids| input::goes_along(c, ids));
    let arrow = |c: &Card| matches!(c.kind, Kind::Arrow { .. });
    let mut near: Vec<&Card> = board
        .cards
        .iter()
        .filter(|c| {
            in_hand(c) || writing == Some(c.id) || moving.is_some() && arrow(c) || model::overlaps(drawn, c.rect())
        })
        .filter(|c| !ui.glide.hides(c.id))
        .collect();
    // What's in hand goes over the rest, groups still under the cards.
    // What's being written may grow over what's below it.
    if moving.is_some() || writing.is_some() {
        near.sort_by_key(|c| (!c.kind.is_group(), in_hand(c) || writing == Some(c.id)));
    }
    // A card as it stands just now, for whoever holds on to it: pulled, written in or in hand. Every
    // arrow asks for both its ends, so each is worked out once.
    let gone = if copying { [0.0; 2] } else { ui.moved.get() };
    let stands: RefCell<HashMap<CardId, [f32; 4]>> = RefCell::default();
    let now = |c: &Card| {
        *stands.borrow_mut().entry(c.id).or_insert_with(|| {
            if let Some((_, r)) = sizing.iter().find(|(id, _)| *id == c.id) {
                return *r;
            }
            let mut c = if writing == Some(c.id) { cards::as_written(s, key, c) } else { c.clone() };
            c.h = cards::shown_height(s, key, &c);
            let [x, y] = if moving.is_some_and(|ids| ids.contains(&c.id)) { gone } else { ui.glide.off(c.id) };
            c.shift(x, y);
            c.rect()
        })
    };
    let asked = ask::asked(s, key);
    let far = if at.picture { Default::default() } else { far::Far::new(board, ui, at.scale, k) };
    let wires = board.wires();
    let place = |c: &Card, name: &str, hand: bool| {
        let selected = ui.selected.contains(&c.id);
        // What an agent asks to delete is already half gone.
        let (goes, rewritten) = asked
            .iter()
            .find(|loss| loss.id == c.id)
            .map_or((false, false), |loss| (loss.becomes.is_none(), loss.becomes.is_some()));
        // What someone has in hand or is asked about says itself what it is.
        let told = far.told_by(c.id).is_some_and(|by| by == c.id || !hand && !goes && !rewritten);
        let look = cards::Look {
            told,
            picture: at.picture,
            selected,
            held: hand,
            keys: ui.lead() == Some(c.id),
            editing: writing == Some(c.id),
            seen: name == "board-place" && running.contains(&c.id),
            rewritten,
            scale: at.scale,
        };
        let holder = if arrow(c) {
            let mut c = aimed.as_ref().filter(|aimed| aimed.id == c.id).unwrap_or(c).clone();
            if !hand && moving.is_some_and(|ids| ids.contains(&c.id)) {
                c.shift(gone[0], gone[1]);
            }
            let wire = if hand { wires.of(&c, Card::rect) } else { wires.of(&c, now) }?;
            cards::kept_arrow(key, name, &wires, &c, &wire, look, dark, || {
                let [x, y, w, h] = wire.bounds();
                motion::line(el())
                    .key(format!("{name}-{}", c.id))
                    .absolute(x, y)
                    .size(w, h)
                    .child(page::arrow(s, key, &c, &wire, look, k, dark).a11y_selected(selected))
            })
        } else {
            let [x, y, w, h] = if hand { c.rect() } else { now(c) };
            let c = &Card { x, y, w, h, ..c.clone() };
            let still = !ui.gesture.moving();
            // In hand it's where the pointer is, however its place on the board changes.
            let glides = if hand || ui.glide.moves() { Anim::INSTANT } else { k.motion.control.into() };
            cards::kept(key, name, c, look, still, dark, |look| {
                motion::placed(el())
                    .key(format!("{name}-{}", c.id))
                    .absolute(x, y)
                    .size(w, h)
                    .frame_motion(glides)
                    .child(cards::card(s, key, c, look, k, dark).a11y_selected(selected))
                    .children(if still { sides(c, look.scale) } else { Vec::new() })
            })
        };
        let holder = if goes {
            holder.opacity(cards::FAINT)
        } else if told && !cards::paper(&c.kind) {
            holder.opacity(cards::TOLD)
        } else {
            holder
        };
        Some(if hand { holder.live_offset(&ui.moved) } else { holder })
    };
    let mut shown: Vec<El> = near.iter().filter_map(|c| place(c, "board-place", in_hand(c) && !copying)).collect();
    let names: Vec<El> = near
        .iter()
        .filter_map(|c| {
            let hand = in_hand(c) && !copying;
            let name = far.name(c, if hand { c.rect() } else { now(c) }, &mc)?;
            Some(if hand { name.live_offset(&ui.moved) } else { name })
        })
        .collect();
    // A copy in hand leaves what it's a copy of where it was.
    if copying {
        shown.extend(near.iter().filter(|c| in_hand(c)).filter_map(|c| place(c, "board-copy", true)));
    }
    let ends = making
        .iter()
        .chain(&aimed)
        .chain(led.iter().map(|(_, arrow)| arrow))
        .flat_map(|c| if let Kind::Arrow { from, to, .. } = c.kind { vec![from, to] } else { Vec::new() });
    // What a drag would join: the things at an arrow's ends, or the group something goes in.
    shown.extend(
        ends.filter_map(|end| end.card()).chain(ui.landing.iter().copied()).filter_map(|id| board.get(id)).map(|c| {
            let on = el()
                .key(format!("board-joins-{}", c.id))
                .absolute(c.x, c.y)
                .size(c.w, c.h)
                .radius(theme::RADIUS_OVERLAY)
                .inert()
                .a11y_hidden();
            cards::ringed(on, &c.kind, 3.0 / at.scale, 1.5 / at.scale, mc.pick_edge, &mc)
        }),
    );
    shown.extend(making.as_ref().and_then(|c| {
        if arrow(c) {
            return place(c, "board-making", false);
        }
        let bare = matches!(c.kind, Kind::Text { .. });
        let made = el().key("board-making").absolute(c.x, c.y).size(c.w, c.h).inert().child(cards::card(
            s,
            key,
            c,
            cards::Look { scale: at.scale, ..Default::default() },
            k,
            dark,
        ));
        Some(if bare { made.radius(theme::RADIUS_MARK).outline(1.0 / at.scale, 0.0, mc.focus_edge) } else { made })
    }));
    if let Some((new, arrow)) = &led {
        let look = cards::Look { scale: at.scale, ..Default::default() };
        let wire = match (new, board.get(next::from(ui).unwrap_or_default())) {
            (Some(new), Some(from)) => Some(wire::Wire::between(from.held_at(from.rect()), new.held_at(new.rect()))),
            _ => board.wire(arrow, Card::rect),
        };
        shown.extend(new.as_ref().map(|c| {
            el().key("board-making")
                .absolute(c.x, c.y)
                .size(c.w, c.h)
                .inert()
                .child(cards::card(s, key, c, look, k, dark))
        }));
        shown.extend(wire.map(|wire| {
            let [x, y, w, h] = wire.bounds();
            el().key("board-leading")
                .absolute(x, y)
                .size(w, h)
                .inert()
                .child(page::arrow(s, key, arrow, &wire, look, k, dark))
        }));
    }
    // The ends of the one arrow that's selected can be led somewhere else.
    let still_ends = matches!(ui.gesture, Gesture::Idle | Gesture::Press { .. }) && ui.editing.is_none();
    let held = aimed
        .as_ref()
        .and_then(|c| board.wire(c, Card::rect))
        .or_else(|| input::lone_arrow(board, ui).filter(|_| still_ends).map(|(_, wire)| wire));
    shown.extend(held.into_iter().flat_map(|wire| [wire.0[0], wire.0[3]]).enumerate().map(|(n, [x, y])| {
        let size = HANDLE / at.scale;
        el().key(format!("board-end-{n}"))
            .absolute(x - size / 2.0, y - size / 2.0)
            .size(size, size)
            .radius(theme::RADIUS_FULL)
            .fill(mc.popover_bg)
            .border(1.5 / at.scale, mc.focus_edge)
            .cursor(Cursor::Grab)
            .a11y_hidden()
    }));
    if !in_menu(s, ui) {
        shown.extend(next::keys(board, ui, at.scale, &mc));
    }
    shown.extend(names);
    *ui.running.borrow_mut() = running.clone();
    *ui.far.borrow_mut() = far;
    let sheet = el()
        .key("board-sheet")
        .absolute(zero[0], zero[1])
        .size(1.0, 1.0)
        .origin(0.0, 0.0)
        .scale(at.scale)
        // Lines that fall between two pixels are sharp, but have to be drawn again each time.
        .pixel_snap(shown.len() <= MANY)
        .live_offset(live)
        .children(shown);
    // Before the first build has said so, there may be no GPU yet.
    let drawn_dots = s.theme_reveal.seen.get().is_none_or(|seen| seen.still);
    let cursor = match &ui.gesture {
        Gesture::Pan { .. } => Cursor::Grabbing,
        Gesture::Size { side, .. } => side_cursor(*side),
        Gesture::Lead { .. } => Cursor::Crosshair,
        _ => Cursor::Default,
    };
    let mut pane = el()
        .key(CANVAS)
        .role("group")
        .label("Board")
        .pin(Some(0.0), Some(0.0), Some(0.0), Some(0.0))
        .clip_soft(theme::GUTTER)
        .focusable(true)
        .preserve_focus_on_press(true)
        .cursor(cursor)
        .pointer_buttons([PointerButton::Middle])
        .on_drag(move |s: &mut Molly, d, tx| input::drag(s, key, d, tx))
        // A card moves by its ticks, switches and keys too: let go without travel they're pressed.
        .claims_drag_axis(true)
        .on_wheel(move |s: &mut Molly, e, tx| input::wheel(s, key, e, tx))
        .on_magnify(move |s: &mut Molly, e, tx| input::magnify(s, key, e, tx))
        .on_key(move |s: &mut Molly, ev, tx| input::key(s, key, ev, tx))
        .on_key_up(move |s: &mut Molly, ev, _| input::key_up(s, key, ev))
        .on_focus_change(move |s: &mut Molly, focused, tx| {
            // Space let go somewhere else would leave the page in hand.
            let held = !focused && s.boards.get_mut(&key).is_some_and(|ui| std::mem::take(&mut ui.space));
            if !held {
                tx.live_only();
            }
        })
        // What N writes and D makes goes there.
        .on_pointer_move_local(move |s: &mut Molly, p, tx| {
            if let Some(ui) = s.boards.get_mut(&key) {
                ui.pointer = Some([p.x, p.y]);
            }
            tx.live_only();
        })
        .on_hover_change(move |s: &mut Molly, inside, tx| {
            if let Some(ui) = s.boards.get_mut(&key).filter(|_| !inside) {
                ui.pointer = None;
            }
            tx.live_only();
        })
        .on_secondary_press_local(move |s: &mut Molly, p, tx| input::menu(s, key, p, tx))
        .on_drop_files(move |s: &mut Molly, paths, tx| {
            let near = tx.drop_point().and_then(|p| s.boards.get(&key).map(|ui| ui.zoom.screen_to_world([p.x, p.y])));
            input::add_files(s, key, paths, near, tx);
        })
        .on_payload_hover(move |s: &mut Molly, hover, _| {
            s.boards.entry(key).or_default().offered = hover.phase() != PayloadHoverPhase::Leave;
        })
        .on_payload_drop_as::<Molly, ChatDrag>(move |s, drag, p, tx| {
            let ui = s.boards.entry(key).or_default();
            ui.offered = false;
            let [w, h] = chat::SIZE;
            let near = ui.zoom.screen_to_world([p.x, p.y]);
            (s.panes.drag, s.panes.hover) = (None, None);
            input::add_chats(s, key, &drag.0, Some([near[0] + w / 2.0 - 40.0, near[1] + h / 2.0 - 24.0]), tx);
        })
        .children(ui.offered.then(|| {
            el().key("board-offered")
                .pin(Some(4.0), Some(4.0), Some(4.0), Some(4.0))
                .radius(theme::RADIUS_PANEL)
                .fill(mc.hover)
                .inert()
                .a11y_hidden()
        }))
        .child(dots(at.scale, zero, live, size, mc.board_dot, drawn_dots))
        .child(sheet)
        .child(guides(ui, mc.pick_edge))
        .children(input::picking(ui).map(|r| {
            let [x, y, w, h] = at.on_page(r);
            el().key("board-pick")
                .absolute(x, y)
                .size(w, h)
                .radius(theme::RADIUS_MARK)
                .fill(mc.text.alpha(0.03))
                .border(1.0, mc.pick_edge)
                .instant_changes()
                .a11y_hidden()
        }));
    // The selected card's ring says where the keys go once something is.
    pane = match ui.lead() {
        Some(id) => pane.no_focus_ring().active_descendant(card_key(id)),
        None => pane.focus_ring(2.0, -2.0, k.c.border_focus),
    };
    if ui.space {
        let hand = if matches!(ui.gesture, Gesture::Pan { .. }) { Cursor::Grabbing } else { Cursor::Grab };
        pane = pane.child(
            el().key("board-hand")
                .pin(Some(0.0), Some(0.0), Some(0.0), Some(0.0))
                .cursor(hand)
                .pointer_buttons([PointerButton::Middle])
                .on_drag(move |s: &mut Molly, d, tx| input::drag_page(s, key, d, tx)),
        );
    } else if ui.tool != Tool::Select {
        let hand = match (&ui.gesture, ui.tool) {
            (Gesture::Pan { .. }, _) => Cursor::Grabbing,
            (_, Tool::Text) => Cursor::Text,
            _ => Cursor::Crosshair,
        };
        pane = pane.child(
            el().key("board-draw")
                .pin(Some(0.0), Some(0.0), Some(0.0), Some(0.0))
                .cursor(hand)
                .pointer_buttons([PointerButton::Middle])
                .on_drag(move |s: &mut Molly, d, tx| input::draw(s, key, d, tx)),
        );
    }
    // Keyed by its chat, so a drag never goes on in another chat's board.
    motion::page(el())
        .key(format!("board-page-{}", key.map_or("new".to_owned(), |id| id.to_string())))
        .pin(Some(0.0), Some(0.0), Some(0.0), Some(0.0))
        // An element claims one axis: the pane has sideways, this has up and down.
        .pointer_buttons([PointerButton::Middle])
        .on_drag(move |s: &mut Molly, d, tx| input::drag(s, key, d, tx))
        .claims_drag_axis(false)
        .child(pane)
}

/// The dots under the cards, drawn by the GPU as the page moves. Where there is none, or Molly only
/// knows that nothing should move, Rune draws them itself (`dots_drawn`).
fn dots(scale: f32, zero: [f32; 2], pan: &Live<[f32; 2]>, page: [f32; 2], ink: Color, drawn: bool) -> El {
    let life = DOTS * scale;
    let halved = (DOTS_LEAST / life).log2().max(0.0);
    let space = life * halved.ceil().exp2();
    let between = (space / DOTS_LEAST).log2().clamp(0.0, 1.0);
    if drawn {
        return dots_drawn(space, between, zero, pan, page, ink);
    }
    let shader = rune::ElementShader::new(DOTS_SPEC.with(Clone::clone))
        .live_vec2(pan)
        .uniform_vec2(zero)
        .uniform_f32(space)
        .uniform_f32(between)
        .uniform_color(ink);
    el().key("board-dots")
        .pin(Some(0.0), Some(0.0), Some(0.0), Some(0.0))
        .a11y_hidden()
        .inert()
        .shader(shader)
        .child(el().size(1.0, 1.0))
}

/// The dots as shapes of their own. Rune can't draw a shader without a GPU: one frame with one moves
/// the window to a software GPU, many times slower, for as long as Molly runs. A picture that repeats
/// would do, but costs Rune twice as much to scroll as these.
fn dots_drawn(space: f32, between: f32, zero: [f32; 2], pan: &Live<[f32; 2]>, [w, h]: [f32; 2], ink: Color) -> El {
    // They go along with the page, as far past its edges as the cards are drawn.
    let [x, y] = pan.get().map(|by| -by - PAST);
    let first = [zero[0] - x, zero[1] - y];
    canvas_with(move |[w, h], scale| {
        // Whole pixels, as many as a dot reaches into. Two across are each a little over half covered.
        let across = (2.0 * DOT * scale).round().max(2.0);
        let ink = if across > 2.0 { ink } else { ink.alpha(ink.a * 0.56) };
        let size = across / scale;
        let sharp = |v: f32| (v * scale - across / 2.0).round() / scale;
        let from = first.map(|v| (-v / space).ceil() as i32);
        let to = [w - first[0], h - first[1]].map(|v| (v / space).floor() as i32);
        let mut shape = Shape::new();
        for row in from[1]..=to[1] {
            for column in from[0]..=to[0] {
                let odd = row % 2 != 0 || column % 2 != 0;
                if odd && between < 0.05 {
                    continue;
                }
                let at = [sharp(first[0] + column as f32 * space), sharp(first[1] + row as f32 * space), size, size];
                let ink = if odd { ink.alpha(ink.a * between) } else { ink };
                shape = if across > 2.0 { shape.rounded_rect(at, size / 2.0, ink) } else { shape.rect(at, ink) };
            }
        }
        shape
    })
    .key("board-dots")
    .absolute(x, y)
    .size(w + 2.0 * PAST, h + 2.0 * PAST)
    .a11y_hidden()
    .inert()
    .live_offset(pan)
}

/// The lines that say what's in hand is in line with something.
fn guides(ui: &BoardUi, ink: Color) -> El {
    let lines = ui.guides.clone();
    canvas_with_live(&ui.guided, move |_, scale, shape| {
        // On whole pixels, so a hairline is one.
        let sharp = |v: f32| ((v * scale).floor() + 0.5) / scale;
        lines.borrow().iter().fold(shape, |shape, [a, b]| {
            shape.stroke_path(&Path::new().move_to(a.map(sharp)).line_to(b.map(sharp)), 1.0, LineCap::Butt, ink)
        })
    })
    .key("board-guides")
    .pin(Some(0.0), Some(0.0), Some(0.0), Some(0.0))
    .inert()
    .a11y_hidden()
}

fn side_cursor(side: [i8; 2]) -> Cursor {
    match side {
        [_, 0] => Cursor::ResizeEw,
        [0, _] => Cursor::ResizeNs,
        [a, b] if a == b => Cursor::ResizeNwse,
        _ => Cursor::ResizeNesw,
    }
}

/// The strips along a card's sides that say a press there pulls them.
fn sides(c: &Card, scale: f32) -> Vec<El> {
    let [across, down] = input::pulls(&c.kind);
    let (across, down) = (across && c.w * scale >= SLIGHT, down && c.h * scale >= SLIGHT);
    let deep = 2.0 * EDGE / scale;
    let strip = |side: [i8; 2]| {
        let span = |side: i8, len: f32| match side {
            -1 => (-deep / 2.0, deep),
            1 => (len - deep / 2.0, deep),
            _ => (deep / 2.0, len - deep),
        };
        let ((x, w), (y, h)) = (span(side[0], c.w), span(side[1], c.h));
        el().absolute(x, y).size(w, h).cursor(side_cursor(side)).a11y_hidden()
    };
    let mut all = Vec::new();
    if across {
        all.extend([[-1, 0], [1, 0]]);
    }
    if down {
        all.extend([[0, -1], [0, 1]]);
    }
    if across && down {
        all.extend([[-1, -1], [1, -1], [-1, 1], [1, 1]]);
    }
    all.into_iter().map(strip).collect()
}

/// A floating strip of keys.
pub(super) fn strip(key: &'static str, label: &'static str, mc: &theme::MollyColors) -> El {
    row()
        .key(key)
        .role("toolbar")
        .label(label)
        .h(STRIP_H)
        .padding(3.0)
        .center_y()
        .radius(theme::RADIUS_PANEL)
        .fill(mc.popover_bg)
        .border(1.0, mc.card_edge)
        .box_shadow(mc.elevation.modal_contact)
}

pub(crate) fn strip_key(key: &'static str, label: &str, caps: &[&str], mc: &theme::MollyColors) -> El {
    let key = row()
        .key(key)
        .role("button")
        .label(label)
        .help(label)
        .focusable(true)
        .press_on_return()
        // The board keeps the keyboard: its keys go on working after one of these.
        .preserve_focus_on_press(true)
        .h(28.0)
        .min_w(28.0)
        .shrink_by(0.0)
        .center()
        .radius(theme::RADIUS_ROW)
        .hover(mc.hover)
        .press(mc.press);
    if caps.is_empty() { key } else { key.help_keys(crate::keys::caps(caps)) }
}

pub(super) fn tool_key(
    key: &'static str,
    glyph: &'static rune::Icon,
    label: &str,
    caps: &[&str],
    on: bool,
    mc: &theme::MollyColors,
) -> El {
    let button = strip_key(key, label, caps, mc).child(icon(glyph, theme::ICON_TOOL).color(if on {
        mc.text
    } else {
        mc.text_muted
    }));
    if on { theme::chosen(button, mc.selected, mc).a11y_selected(true) } else { button }
}

pub(crate) fn form_icon(form: Form) -> &'static rune::Icon {
    match form {
        Form::Box => &icons::BOX,
        Form::Oval => &icons::OVAL,
        Form::Diamond => &icons::DIAMOND,
    }
}

/// The board's own keys, after the chat's title: nothing stands over the board until something on it
/// is selected. A tool in hand has its choices there. The zoom comes while words aren't at a size to
/// read, then Undo once there's anything to take back, and Redo once something was. A note's own page
/// has Done in Add's place, and no zoom.
pub(crate) fn header(s: &Molly, room: f32, k: &Kit, dark: bool) -> Vec<El> {
    let (key, mc) = (s.board_key(), &theme::colors(dark));
    let Some((board, ui)) = s.board(key).zip(s.boards.get(&key)).filter(|_| s.board_showing()) else {
        return Vec::new();
    };
    let step = |name: &'static str,
                art: &'static rune::Icon,
                label: &'static str,
                caps: &'static [&'static str],
                redo: bool| {
        let button = motion::piece(tool_key(name, art, label, caps, false, mc));
        if ui.history.can(redo) {
            button.on_press_tx(move |s: &mut Molly, tx| {
                let at = s.board_key();
                input::step(s, at, redo, tx)
            })
        } else {
            button.disabled(true).opacity(0.4)
        }
    };
    // Undo stays while there's either, so that Redo never comes under a pointer that's on it.
    let (undo, redo) = (ui.history.can(false), ui.history.can(true));
    let steps = (undo || redo)
        .then(|| step("board-undo", &icons::UNDO, "Undo", &["⌘", "Z"], false))
        .into_iter()
        .chain(redo.then(|| step("board-redo", &icons::REDO, "Redo", &["⇧", "⌘", "Z"], true)));
    if paper::shown(board, ui).is_some() {
        return [motion::piece(paper::done(key, k, mc))].into_iter().chain(steps).collect();
    }
    let scale = ui.view().scale;
    let zoom = (ui.placed.get() && ui.tool == Tool::Select && !reads(scale) || s.overlay == Some(Overlay::BoardZoom))
        .then(|| {
            let percent = format!("{}%", (scale * 100.0).round());
            strip_key(ZOOM_KEY, "Zoom", &[], mc)
                .w(ZOOM_W)
                .label(format!("Zoom, now {percent}"))
                .on_press(|s: &mut Molly| s.toggle_overlay(Overlay::BoardZoom))
                .child(text(percent).font(k.ty.ui_compact).font_features([(*b"tnum", 1)]).color(mc.text_muted))
        });
    [motion::piece(add(
        ui,
        matches!(s.overlay, Some(Overlay::BoardAdd | Overlay::BoardChats)) && ui.spot.is_none(),
        room,
        k,
        mc,
    ))]
    .into_iter()
    .chain(options(ui, k, dark))
    .chain(zoom.map(motion::piece))
    .chain(steps)
    .collect()
}

/// Whether words are drawn about as large as they were made. How far it's zoomed isn't worth saying then.
fn reads(scale: f32) -> bool {
    (86.0..=100.0).contains(&(scale * 100.0).round())
}

/// Add, or the tool in hand. Words need room.
fn add(ui: &BoardUi, open: bool, room: f32, k: &Kit, mc: &theme::MollyColors) -> El {
    let named = |word: &'static str| (room >= theme::CHAT_COMFORT_W).then(|| text(word).font(k.ty.ui_medium));
    let Some((glyph, word)) = in_hand(ui.tool) else {
        let words = named("Add").map(|word| word.color(mc.text));
        return strip_key(ADD_KEY, "Add to the board", &[], mc)
            .gap(6.0)
            .px(if words.is_some() { theme::GUTTER } else { 0.0 })
            .expanded(open)
            .fill(if open { mc.selected } else { mc.transparent })
            .on_press(|s: &mut Molly| add_menu(s, Overlay::BoardAdd))
            .child(icon(&icons::PLUS, theme::ICON_TOOL).color(mc.text_muted))
            .children(words);
    };
    let button = strip_key(ADD_KEY, &format!("Put the {} away", word.to_lowercase()), &["Esc"], mc)
        .gap(6.0)
        .px(theme::GUTTER)
        .on_press_tx(|s: &mut Molly, tx| {
            let at = s.board_key();
            input::take_tool(s, at, Tool::Select, tx)
        })
        .child(icon(glyph, theme::ICON_TOOL).color(mc.text))
        .children(named(word).map(|word| word.color(mc.text)))
        .child(icon(&icons::CLOSE, theme::ICON_DETAIL).color(mc.text_muted));
    theme::chosen(button, mc.selected, mc).a11y_selected(true)
}

/// How a tool looks and is called. Selecting isn't one to put away.
fn in_hand(tool: Tool) -> Option<(&'static rune::Icon, &'static str)> {
    Some(match tool {
        Tool::Select => return None,
        Tool::Text => (&icons::TEXT, "Text"),
        Tool::Shape(form) => (form_icon(form), "Shape"),
        Tool::Arrow => (&icons::CONNECT, "Arrow"),
        Tool::Pen => (&icons::PEN, "Pen"),
    })
}

/// Opens a menu whose pick goes to the middle of what shows.
fn add_menu(s: &mut Molly, menu: Overlay) {
    let at = s.board_key();
    let ui = s.boards.entry(at).or_default();
    (ui.spot, ui.tool) = (None, Tool::Select);
    s.toggle_overlay(menu);
}

/// What there is to choose about the tool in hand, beside its name.
fn options(ui: &BoardUi, k: &Kit, dark: bool) -> Option<El> {
    let mc = &theme::colors(dark);
    let at = |act: fn(&mut Molly, BoardKey, usize)| {
        move |n: usize| {
            move |s: &mut Molly, _: &mut rune::Tx| {
                let key = s.board_key();
                act(s, key, n)
            }
        }
    };
    let (label, keys) = match ui.tool {
        Tool::Text => (
            "Size",
            sizes(Some(ui.words), k, mc, at(|s, key, n| s.boards.entry(key).or_default().words = TextSize::ALL[n])),
        ),
        Tool::Shape(form) => ("Shape", forms(Some(form), mc, at(|s, key, n| input::set_form(s, key, Form::ALL[n])))),
        Tool::Pen => ("Color", tones(Some(ui.pen), dark, at(|s, key, n| input::set_tone(s, key, Tone::ALL[n])))),
        Tool::Select | Tool::Arrow => return None,
    };
    Some(
        motion::piece(row()).key("board-options").role("toolbar").label(label).center_y().shrink_by(0.0).children(keys),
    )
}

/// A key for each colour. `on` says what the `n`th does.
pub(crate) fn tones<A: Fn(&mut Molly, &mut rune::Tx) + 'static>(
    now: Option<Tone>,
    dark: bool,
    on: impl Fn(usize) -> A,
) -> Vec<El> {
    let mc = &theme::colors(dark);
    Tone::ALL
        .into_iter()
        .enumerate()
        .map(|(n, tone)| {
            let toned = theme::toned(tone, mc, dark);
            let name = format!("{}{}", tone.name()[..1].to_uppercase(), &tone.name()[1..]);
            strip_key(
                ["board-plain", "board-yellow", "board-green", "board-blue", "board-purple", "board-pink"][n],
                &name,
                &[],
                mc,
            )
            .a11y_selected(now == Some(tone))
            .on_press_tx(on(n))
            .child(
                row()
                    .size(18.0, 18.0)
                    .center()
                    .radius(theme::RADIUS_FULL)
                    .fill(toned.on.composer_surface)
                    .border(1.5, if tone == Tone::Plain { toned.side } else { toned.hue })
                    .children((now == Some(tone)).then(|| icon(&icons::CHECK, 10.0).color(toned.on.text))),
            )
        })
        .collect()
}

pub(crate) fn sizes<A: Fn(&mut Molly, &mut rune::Tx) + 'static>(
    now: Option<TextSize>,
    k: &Kit,
    mc: &theme::MollyColors,
    on: impl Fn(usize) -> A,
) -> Vec<El> {
    TextSize::ALL
        .into_iter()
        .enumerate()
        .map(|(n, size)| {
            let key = strip_key(
                ["board-small", "board-medium", "board-large", "board-huge"][n],
                ["Small", "Medium", "Large", "Huge"][n],
                &[],
                mc,
            )
            .a11y_selected(now == Some(size))
            .on_press_tx(on(n))
            .child(text(["S", "M", "L", "XL"][n]).font(k.ty.ui_medium).color(if now == Some(size) {
                mc.text
            } else {
                mc.text_muted
            }));
            theme::choice(key, now == Some(size), mc)
        })
        .collect()
}

pub(crate) fn forms<A: Fn(&mut Molly, &mut rune::Tx) + 'static>(
    now: Option<Form>,
    mc: &theme::MollyColors,
    on: impl Fn(usize) -> A,
) -> Vec<El> {
    Form::ALL
        .into_iter()
        .enumerate()
        .map(|(n, form)| {
            tool_key(
                ["board-box", "board-oval", "board-diamond"][n],
                form_icon(form),
                ["Box", "Oval", "Diamond"][n],
                &[],
                now == Some(form),
                mc,
            )
            .on_press_tx(on(n))
        })
        .collect()
}

pub(crate) fn heads<A: Fn(&mut Molly, &mut rune::Tx) + 'static>(
    now: Option<Heads>,
    mc: &theme::MollyColors,
    on: impl Fn(usize) -> A,
) -> Vec<El> {
    Heads::ALL
        .into_iter()
        .enumerate()
        .map(|(n, heads)| {
            let (key, glyph, label) = [
                ("board-line", &icons::CONNECT_PLAIN, "Line"),
                ("board-arrow", &icons::CONNECT, "Arrow"),
                ("board-arrow-both", &icons::CONNECT_BOTH, "Both ways"),
            ][n];
            tool_key(key, glyph, label, &[], now == Some(heads), mc).on_press_tx(on(n))
        })
        .collect()
}

/// A key for each size a design comes in.
pub(crate) fn frames<A: Fn(&mut Molly, &mut rune::Tx) + 'static>(
    now: Option<usize>,
    mc: &theme::MollyColors,
    on: impl Fn(usize) -> A,
) -> Vec<El> {
    design::sizes()
        .into_iter()
        .enumerate()
        .map(|(n, (label, [w, h], glyph))| {
            tool_key(
                ["board-phone", "board-tablet", "board-desktop"][n],
                glyph,
                &format!("{label}, {w} × {h}"),
                &[],
                now == Some(n),
                mc,
            )
            .on_press_tx(on(n))
        })
        .collect()
}

/// Where the selection's keys stand: over it, to one side of an arrow that comes in there, or else
/// under or beside it, wherever they cover nothing else, and never off the page. `None` when there's nothing to stand by, or something is
/// going on.
fn keys_at(board: &Board, ui: &BoardUi, at: Place) -> Option<[f32; 2]> {
    let quiet = matches!(ui.gesture, Gesture::Idle | Gesture::Press { new: false, .. })
        && ui.editing.is_none()
        && !ui.away
        && !ui.ask.get();
    let all =
        model::bounds(board.cards.iter().filter(|c| ui.selected.contains(&c.id)).map(Card::rect)).filter(|_| quiet)?;
    let ([w, h], width) = (ui.size.get(), ui.keys.get().unwrap_or_default());
    let foot = h - ui.dock.get();
    let r = at.on_page(all);
    if !model::overlaps(r, [0.0, 0.0, w, foot]) {
        return None;
    }
    let on_page = |[x, y]: [f32; 2]| {
        [x.min(w - AWAY - width).max(AWAY).round(), y.min(foot - AWAY - STRIP_H).max(TOOLS_FOOT).round()]
    };
    let (middle, top) = (r[0] + r[2] / 2.0 - width / 2.0, r[1].max(TOOLS_FOOT));
    let (over, under) = (r[1] - AWAY - STRIP_H, r[1] + r[3] + AWAY);
    let (after, before) = (r[0] + r[2] + AWAY, r[0] - AWAY - width);
    let room = [
        (over >= TOOLS_FOOT, [middle, over]),
        (over >= TOOLS_FOOT, [r[0] + r[2] / 2.0 + AWAY, over]),
        (over >= TOOLS_FOOT, [r[0] + r[2] / 2.0 - AWAY - width, over]),
        (under <= foot - AWAY - STRIP_H, [middle, under]),
        (after <= w - AWAY - width, [after, top]),
        (before >= AWAY, [before, top]),
    ]
    .into_iter()
    .filter(|(fits, _)| *fits)
    .map(|(_, spot)| on_page(spot));
    let others =
        || board.cards.iter().filter(|c| !ui.selected.contains(&c.id) && c.kind.takes_room() && !c.kind.is_group());
    let off_cards =
        |[x, y]: &[f32; 2]| !others().any(|c| model::overlaps([*x, *y, width, STRIP_H], at.on_page(c.rect())));
    let wires = board.wires();
    let off_lines =
        |&[x, y]: &[f32; 2]| {
            let keys = at.on_board([x, y, width, STRIP_H]);
            !board.cards.iter().filter(|c| !ui.selected.contains(&c.id)).filter_map(|c| wires.of(c, Card::rect)).any(
                |wire| model::overlaps(wire.bounds(), keys) && wire::crosses(&wire.points().collect::<Vec<_>>(), keys),
            )
        };
    let covers = |[x, y]: [f32; 2]| {
        others()
            .map(|c| {
                let [left, top, w, h] = at.on_page(c.rect());
                ((left + w).min(x + width) - left.max(x)).max(0.0) * ((top + h).min(y + STRIP_H) - top.max(y)).max(0.0)
            })
            .sum::<f32>()
    };
    let clear = room.clone().find(|spot| off_cards(spot) && off_lines(spot)).or_else(|| room.clone().find(off_cards));
    Some(clear.or_else(|| room.min_by(|a, b| covers(*a).total_cmp(&covers(*b)))).unwrap_or(on_page([middle, under])))
}

/// What the selection's keys cover on the board.
pub(super) fn keys_rect(board: &Board, ui: &BoardUi) -> Option<[f32; 4]> {
    let at = place(ui);
    let [x, y] = keys_at(board, ui, at)?;
    let ([left, top], [w, h]) = (ui.zoom.screen_to_world([x, y]), [ui.keys.get().unwrap_or_default(), STRIP_H]);
    Some([left, top, w / at.scale, h / at.scale])
}

/// The part of the board clear of both the tools and the chat box, with the page looking at `from`.
pub(super) fn clear(ui: &BoardUi, from: model::View) -> [f32; 4] {
    let ([x, y, w, h], tools) = (ui.seen_from(from), TOOLS_FOOT / from.scale);
    [x, y + tools, w, (h - tools).max(0.0)]
}

const FIX: &str = "Fix errors";
/// How tall a note is that's worth a page of its own.
const LONG: f32 = 320.0;

/// Whether the menu is open where someone right-clicked. All that can be done is in it, so nothing
/// stands beside the selection meanwhile.
fn in_menu(s: &Molly, ui: &BoardUi) -> bool {
    matches!(s.overlay, Some(Overlay::BoardMenu | Overlay::BoardMore)) && ui.spot.is_some()
}

/// The few things most wanted of the selection, just over it. The rest is in its menu.
fn selection_keys(s: &Molly, board: &Board, ui: &BoardUi, at: Place, k: &Kit, dark: bool) -> Option<El> {
    if in_menu(s, ui) {
        ui.keys.set(None);
        return None;
    }
    let mc = &theme::colors(dark);
    let chosen: Vec<&Card> = board.cards.iter().filter(|c| ui.selected.contains(&c.id)).collect();
    let several = chosen.iter().filter(|c| c.kind.takes_room()).count() > 1;
    // One design has keys of its own, the same while someone is inside it.
    let page = chosen
        .first()
        .filter(|c| chosen.len() == 1 && matches!(c.kind, Kind::Design { page: Some(_), .. }))
        .map(|c| c.id);
    let inside = ui.inside.filter(|(id, _)| page == Some(*id)).map(|(_, how)| how);
    let broken = page.filter(|_| design::broken(s, chosen[0]));
    // One that's still to be made has only its size to choose.
    let blank = chosen
        .first()
        .filter(|c| chosen.len() == 1 && matches!(c.kind, Kind::Design { page: None, .. }))
        .map(|c| (c.id, design::sizes().iter().position(|(_, size, _)| *size == [c.w, c.h])));
    let toned = chosen.iter().find(|c| c.kind.takes_tone()).map(|c| theme::toned(c.tone, mc, dark));
    // A page of its own is for what's long to read in a card.
    let long = chosen.len() == 1 && matches!(chosen[0].kind, Kind::Note { .. }) && chosen[0].h >= LONG;
    let word = |words: &str| rune::text::advance(words, k.ty.ui_medium).ceil() + 16.0;
    let named: Vec<(&'static str, &'static str, &[&str])> = match (page, inside) {
        (Some(_), None) => vec![(EDIT_KEY, "Edit", &["↩"]), ("board-design-try", "Try it", &[])],
        (Some(_), Some(Inside::Edit)) => vec![(DONE_KEY, "Done", &["Esc"]), (ADJUST_KEY, "Adjust", &[])],
        (Some(_), Some(Inside::Try)) => vec![(DONE_KEY, "Done", &["Esc"])],
        _ if several => vec![("board-group", "Group", &["⌘", "G"])],
        _ => Vec::new(),
    };
    let width = named.iter().map(|(_, words, _)| word(words)).sum::<f32>()
        + if broken.is_some() { word(FIX) } else { 0.0 }
        + 28.0
            * (3.0 * f32::from(blank.is_some())
                + f32::from(toned.is_some())
                + f32::from(long)
                + f32::from(inside.is_none()))
        + 6.0;
    ui.keys.set(Some(width));
    let Some(place) = keys_at(board, ui, at) else {
        ui.keys.set(None);
        return None;
    };
    ui.keys_at.set(place);
    let on = |act: fn(&mut Molly, BoardKey, &mut rune::Tx)| {
        move |s: &mut Molly, tx: &mut rune::Tx| {
            let at = s.board_key();
            act(s, at, tx)
        }
    };
    Some(
        strip("board-keys", "Selection", mc)
            .on_key(|s: &mut Molly, ev, tx| {
                let at = s.board_key();
                input::back(s, at, ev, tx)
            })
            .absolute(0.0, 0.0)
            .w(width)
            .live_offset(&ui.keys_at)
            .instant_changes()
            .children(
                blank
                    .map(|(id, now)| {
                        frames(now, mc, |n| {
                            move |s: &mut Molly, tx: &mut rune::Tx| {
                                let at = s.board_key();
                                design::begin_as(s, at, id, design::sizes()[n].1, tx)
                            }
                        })
                    })
                    .into_iter()
                    .flatten(),
            )
            .children(long.then(|| {
                tool_key("board-open-page", &icons::EXPAND, cards::PAGE, &["⌘", "↩"], false, mc)
                    .on_press_tx(on(paper::open_selected))
            }))
            .children(broken.map(|id| {
                strip_key("board-design-fix", "Fix errors by asking the agent", &[], mc)
                    .w(word(FIX))
                    .child(text(FIX).font(k.ty.ui_medium).color(mc.text))
                    .on_press(move |s: &mut Molly| {
                        let at = s.board_key();
                        design::ask_to_fix(s, at, id)
                    })
            }))
            .children(toned.map(|toned| {
                strip_key(STYLE_KEY, style_label(&chosen), &[], mc)
                    .child(
                        el().size(14.0, 14.0)
                            .radius(theme::RADIUS_FULL)
                            .fill(toned.on.composer_surface)
                            .border(1.5, toned.hue),
                    )
                    .on_press(|s: &mut Molly| s.toggle_overlay(Overlay::BoardStyle))
            }))
            .children(named.into_iter().map(|(name, words, caps)| {
                let key = strip_key(name, words, caps, mc);
                // Without a shortcut a tooltip would only say the word again.
                let key = if caps.is_empty() { key.help("") } else { key };
                key.w(word(words)).child(text(words).font(k.ty.ui_medium).color(mc.text)).on_press_tx(
                    move |s: &mut Molly, tx| {
                        let at = s.board_key();
                        match (name, page) {
                            (EDIT_KEY, Some(id)) => design::enter(s, at, id, Inside::Edit, tx),
                            (DONE_KEY, _) => input::leave_design(s, at, tx),
                            (ADJUST_KEY, _) => open_adjust(s),
                            (_, Some(id)) => design::enter(s, at, id, Inside::Try, tx),
                            _ => input::group(s, at, tx),
                        }
                    },
                )
            }))
            .children(inside.is_none().then(|| {
                if page.is_some() {
                    tool_key(MORE_KEY, &icons::MORE_HORIZONTAL, "More", &[], false, mc)
                        .on_press(|s: &mut Molly| add_menu(s, Overlay::BoardMore))
                } else {
                    strip_key("board-delete", input::delete_label(board, ui), &["⌫"], mc)
                        .child(icon(&icons::TRASH, theme::ICON_TOOL).color(mc.text_muted))
                        .on_press_tx(on(input::delete))
                }
            })),
    )
}

/// Opens, or closes, the values of the design that's selected.
pub(crate) fn open_adjust(s: &mut Molly) {
    let key = s.board_key();
    if let Some(ui) = s.boards.get_mut(&key) {
        ui.color = None;
    }
    s.toggle_overlay(Overlay::BoardAdjust);
}

/// What the style menu has for what's selected.
fn style_label(chosen: &[&Card]) -> &'static str {
    let has = |what: fn(&Kind) -> bool| chosen.iter().any(|c| what(&c.kind));
    match (
        has(|k| matches!(k, Kind::Text { .. })),
        has(|k| matches!(k, Kind::Shape { .. })),
        has(|k| matches!(k, Kind::Arrow { .. })),
    ) {
        (false, false, false) => "Color",
        (true, false, false) => "Color and size",
        (false, true, false) => "Color and shape",
        (false, false, true) => "Color and arrowheads",
        _ => "Color and style",
    }
}

/// Where the keys of the element picked in a design stand: under it, over it where there's no
/// room below, and never off the page.
fn element_at(s: &Molly, key: BoardKey, board: &Board, ui: &BoardUi, at: Place) -> Option<[f32; 2]> {
    let (id, picked) = design::picked(s, key).filter(|_| !ui.gesture.moving())?;
    let c = board.get(id)?;
    let [x, y, w, h] = picked.rect;
    let [left, top, wide, tall] = at.on_page([c.x + x, c.y + y, w, h]);
    let [_, _, _, foot] = at.on_page(c.rect());
    let foot = (foot + at.on_page(c.rect())[1]).min(ui.size.get()[1] - ui.dock.get());
    let below = top + tall + AWAY;
    let y = if below + STRIP_H + 6.0 <= foot { below } else { top - AWAY - STRIP_H - 6.0 };
    let [page_w, page_h] = ui.size.get();
    let most = (page_h - ui.dock.get() - AWAY - STRIP_H).max(TOOLS_FOOT);
    Some([
        (left + wide / 2.0 - ELEMENT_W / 2.0).min(page_w - AWAY - ELEMENT_W).max(AWAY).round(),
        y.clamp(TOOLS_FOOT, most).round(),
    ])
}

/// The keys of the element picked in a design: how it looks, and a line to ask for a change.
fn element_keys(s: &Molly, key: BoardKey, board: &Board, ui: &BoardUi, at: Place, k: &Kit, dark: bool) -> Option<El> {
    let mc = &theme::colors(dark);
    let place = element_at(s, key, board, ui, at);
    ui.element.set(place.is_some());
    ui.element_at.set(place?);
    let (_, picked) = design::picked(s, key)?;
    let ours = picked.n.is_some();
    let (words, looks) = (ours && picked.look.words, ours && !picked.look.art);
    let letter = |name: &'static str, label: &'static str, size: f32, larger: bool| {
        strip_key(name, label, &[], mc)
            .child(text("A").font(rune::TextStyle { size, ..k.ty.ui_medium }).color(mc.text_muted))
            .on_press(move |s: &mut Molly| design::scale_words(s, key, larger))
    };
    let what = if words { design::Colored::Words } else { design::Colored::Back };
    let value = if words { picked.look.color.clone() } else { picked.look.back.clone() };
    let swatch = crate::design::source::color(&value).map(|rgb| rune_kit::Hsv::from_srgb8(rgb).to_color());
    // Nothing behind it is a colour too: none.
    let clear = value.contains("rgba(") && value.trim_end().ends_with(", 0)");
    let dot = el().size(14.0, 14.0).radius(theme::RADIUS_FULL).border(1.0, mc.pick_edge);
    let dot = match swatch.filter(|_| !clear) {
        Some(color) => dot.fill(color),
        None => dot,
    };
    let color = looks.then(|| {
        strip_key(COLOR_KEY, if words { "Text color" } else { "Background" }, &[], mc).child(dot).on_press(
            move |s: &mut Molly| {
                if s.overlay == Some(Overlay::BoardColor) {
                    return s.overlay = None;
                }
                if let Some(ui) = s.boards.get_mut(&key) {
                    ui.color = None;
                }
                design::start_color(s, key, what.clone(), &value);
                s.overlay = Some(Overlay::BoardColor);
            },
        )
    });
    let menu = |name: &'static str, glyph, label: &str, menu: Overlay| {
        tool_key(name, glyph, label, &[], false, mc).mt(3.0).on_press(move |s: &mut Molly| {
            if let Some(ui) = s.boards.get_mut(&key) {
                ui.color = None;
            }
            s.toggle_overlay(menu);
        })
    };
    let look =
        (ours && !picked.look.run || looks).then(|| menu(LOOK_KEY, &icons::SLIDERS, "Style", Overlay::BoardLook));
    let part = (ours || picked.around).then(|| menu(PART_KEY, &icons::MORE_HORIZONTAL, "More", Overlay::BoardPart));
    let draft = design::change_key(key);
    let written = s.window_text.get(&draft).is_some_and(|edit| !edit.text.trim().is_empty());
    let send = move |s: &mut Molly, _: &mut rune::Tx| design::ask(s, key, false);
    let acts = written.then(|| {
        [
            chat::round("board-change-keep", "Add to the chat box", &icons::PLUS, false, mc)
                .on_press(move |s: &mut Molly| design::ask(s, key, true)),
            chat::round("board-change-send", "Send", &icons::SEND_ARROW, true, mc).on_press_tx(send),
        ]
    });
    let keys =
        28.0 * (2.0 * f32::from(words) + f32::from(looks) + f32::from(look.is_some()) + f32::from(part.is_some()));
    let line = chat::line(
        s,
        draft,
        "board-change".into(),
        chat::Line {
            w: ELEMENT_W - keys - 8.0,
            label: "Ask for a change",
            placeholder: "Ask for a change",
            send: &send,
        },
        acts.into_iter().flatten(),
        k,
        mc,
    );
    let back = move |s: &mut Molly, ev: &rune::KeyEvent, tx: &mut rune::Tx| input::back(s, key, ev, tx);
    Some(
        row()
            .key("board-element")
            .role("toolbar")
            .label("Picked element")
            .on_key(back)
            .items_start()
            .padding(3.0)
            .w(ELEMENT_W)
            .radius(theme::RADIUS_PANEL)
            .fill(mc.popover_bg)
            .border(1.0, mc.card_edge)
            .box_shadow(mc.elevation.modal_contact)
            .absolute(0.0, 0.0)
            .live_offset(&ui.element_at)
            .instant_changes()
            .children(
                words
                    .then(|| {
                        [
                            letter("board-words-smaller", "Smaller", 11.0, false).mt(3.0),
                            letter("board-words-larger", "Larger", 15.0, true).mt(3.0),
                        ]
                    })
                    .into_iter()
                    .flatten(),
            )
            .children(color.map(|key| key.mt(3.0)))
            .children(look)
            .children(part)
            .child(line.fill(mc.transparent).border(0.0, mc.transparent)),
    )
}

/// What the agent put or changed where the page isn't looking.
fn news(board: &Board, ui: &BoardUi, k: &Kit, mc: &theme::MollyColors) -> Option<El> {
    if !ui.placed.get() || ui.arrive.going() {
        return None;
    }
    let seen = ui.seen();
    let cards: Vec<&Card> =
        board.cards.iter().filter(|c| ui.news.contains_key(&c.id) && !model::overlaps(seen, c.rect())).collect();
    if cards.is_empty() {
        return None;
    }
    let all_new = cards.iter().all(|c| ui.news.get(&c.id) == Some(&true));
    let (many, noun) = (cards.len(), input::noun(cards));
    let words = if all_new { format!("{many} new {noun}") } else { format!("{many} {noun} changed") };
    Some(
        row()
            .key("board-news")
            .role("button")
            .label(words.clone())
            .help("Show what’s new")
            .focusable(true)
            .h(28.0)
            .px(12.0)
            .center()
            .radius(theme::RADIUS_ROW)
            .fill(mc.popover_bg)
            .border(1.0, mc.card_edge)
            .box_shadow(mc.elevation.modal_contact)
            .hover(mc.hover)
            .press(mc.press)
            .on_press_tx(|s: &mut Molly, tx| {
                let at = s.board_key();
                input::show_news(s, at, tx)
            })
            .child(text(words).font(k.ty.ui_medium).color(mc.text)),
    )
}

/// How tall what a new board says is, and the room over the chat box its things to ask for take.
const EMPTY: [f32; 2] = [64.0, 3.0 * theme::PICKER_ROW_H + 2.0 * theme::GUTTER];

/// A board with nothing on it yet: how to begin, and what an agent can begin for you. What the
/// tools over it say already isn't said again.
fn empty(s: &Molly, ui: &BoardUi, k: &Kit, mc: &theme::MollyColors) -> El {
    let [_, h] = ui.size.get();
    let free = h - ui.dock.get() - 2.0 * TOOLS_FOOT;
    let page = col().key("board-empty").w_full().h_full().items_center().px(theme::GUTTER);
    if free < EMPTY[0] {
        return page;
    }
    let asks = free >= EMPTY[0] + EMPTY[1] && s.draft_protection(s.active_thread).is_none();
    let how = if s.current_project().is_some() {
        "Draw on the board how this project works."
    } else {
        "Draw on the board, step by step, how "
    };
    let ask = |(key, label, words): (&'static str, &'static str, &'static str)| {
        row()
            .key(key)
            .role("button")
            .label(label)
            .help("Write it in the chat box")
            .focusable(true)
            .h(theme::PICKER_ROW_H)
            .px(theme::GUTTER)
            .center_y()
            .radius(theme::RADIUS_ROW)
            .hover(mc.hover)
            .press(mc.press)
            .on_press(move |s: &mut Molly| {
                s.add_draft(crate::drafts::Draft { text: words.into(), ..Default::default() })
            })
            .child(text(label).font(k.ty.ui).color(mc.text))
    };
    // They stand over the chat box, in line with what's written in it.
    let wide = if s.current_thread().is_some() { crate::pages::chat::COMPOSER_W } else { theme::DRAFT_W };
    let line = col().key("board-asks");
    let line = if crate::pages::composer::grows(s) { line.motion(motion::settle(k)) } else { line.instant_changes() };
    let asks = asks.then(|| {
        line.w_full()
            .max_w(wide)
            .items_start()
            .px(crate::pages::composer::words_in(s) - theme::GUTTER)
            .pb(theme::GUTTER)
            .children(
                [
                    ("board-ask-map", "Map out an idea", "Map this idea out on the board: "),
                    (
                        "board-ask-week",
                        "Plan my week",
                        "Plan my week on the board, with a note for each day. This week I need to ",
                    ),
                    ("board-ask-how", "Draw how it works", how),
                ]
                .map(ask),
            )
    });
    page.child(
        col().w_full().grow(1.0).min_h(0.0).center().child(
            col()
                .key("board-empty-words")
                .items_center()
                .gap(4.0)
                .child(text("Think it through here").role("heading").font(theme::title_type(k)).color(mc.text))
                .child(
                    text("Double-click anywhere to write a note, or ask your agent to.")
                        .font(k.ty.ui)
                        .color(mc.text_muted)
                        .wrap()
                        .align(rune::Align::Center),
                ),
        ),
    )
    .children(asks)
}

/// One line over the chat box for what the transcript would show: what the chat asks, what it's
/// doing, or how an answer that came since the chat was last read begins. Nothing when there's
/// nothing to say.
fn reply(s: &Molly, ui: &BoardUi, width: f32, k: &Kit, mc: &theme::MollyColors) -> Option<El> {
    let t = s.current_thread()?;
    // A limit has its own line there.
    if crate::pages::chat::limit_line(s, t, width, k, mc).is_some() {
        return None;
    }
    // So has a question.
    if t.items.iter().any(|i| i.asked_on_box() && i.questions().is_some()) {
        return None;
    }
    // What Molly itself asks for the agent leaves the chat's state as it was.
    let asks = t.attention() == Some(Attention::Input) || t.has_pending_approval();
    // What stands beside its notes isn't said twice.
    if asks && ui.ask.get() {
        return None;
    }
    let works = !asks && (t.status == ThreadStatus::Working || s.turn_running(t.id));
    let doing = s.trail.doing(t.id).filter(|_| works && t.preparing.is_none() && t.agent_status.is_none());
    let words = t
        .open_question()
        .filter(|_| asks)
        .or(doing.map(str::to_owned))
        .unwrap_or_else(|| t.activity_detail(s.settings.use_24h_time));
    if words.is_empty() || (!asks && !works && ui.read.is_none_or(|read| read == t.items.len())) {
        return None;
    }
    let room = width.min(crate::pages::chat::COLUMN_W) - 2.0 * (2.0 * theme::GUTTER + theme::RADIUS_TRAY + 4.0);
    let line = |lead: Option<El>, said: String, more: Option<El>| {
        row().key("board-reply").hover_group_focus().w_full().h(28.0).gap(4.0).center_y().child(
            row()
                .key("board-reply-open")
                .role("button")
                .label(streamer::plain(&said))
                .help("Open the chat")
                .focusable(true)
                .h(28.0)
                .px(theme::GUTTER)
                .gap(theme::GUTTER)
                .grow(1.0)
                .min_w(0.0)
                .center_y()
                .radius(theme::RADIUS_ROW)
                .hover(mc.hover)
                .press(mc.press)
                .on_press(|s: &mut Molly| s.show_board(false))
                .children(lead)
                .child(
                    one_line(said).font(k.ty.ui).color(if asks { mc.text } else { mc.text_muted }).min_w(0.0).shrink(),
                )
                .children(more),
        )
    };
    if asks {
        let dot = el().size(6.0, 6.0).radius(theme::RADIUS_FULL).fill(mc.attention).shrink_by(0.0).a11y_hidden();
        let Some(ask) = quick_answer(t, room, k) else {
            if let Some(all) = ask::pending(t).and_then(|item| ask::docked(s, t, item, room, k, mc)) {
                return Some(all);
            }
            return Some(
                line(Some(dot), words, None).child(
                    strip_key("board-reply-answer", "Answer in the chat", &[], mc)
                        .px(12.0)
                        .fill(mc.primary_key)
                        .hover(mc.primary_key_hover)
                        .press(mc.primary_key_press)
                        .on_press(|s: &mut Molly| s.show_board(false))
                        .child(text("Open").font(k.ty.ui_medium).color(mc.primary_key_fg)),
                ),
            );
        };
        let asked = ask.shown.map(|shown| text(shown).font(k.ty.mono).color(mc.text_muted).shrink_by(0.0));
        let id = t.id;
        return Some(
            line(None, ask.headline, asked).child(
                choices::line(
                    s,
                    "board-answer",
                    id,
                    &ask.request,
                    &ask.choices,
                    Some(choices::At::Board(id)),
                    f32::INFINITY,
                    Molly::answer_on_board,
                    k,
                    mc,
                )
                .w_fit()
                .shrink_by(0.0),
            ),
        );
    }
    if works {
        return Some(line(Some(rune_kit::Spinner::new().size(theme::ICON_ROW).build(k)), words, None));
    }
    let (id, long) = (t.id, t.items.len());
    Some(
        line(None, words, None).child(
            strip_key("board-reply-dismiss", "Dismiss", &[], mc)
                .group_opacity(0.0, 1.0)
                .child(icon(&icons::CLOSE, theme::ICON_DETAIL).color(mc.text_muted))
                .on_press(move |s: &mut Molly| s.boards.entry(Some(id)).or_default().read = Some(long)),
        ),
    )
}

/// A permission that can be given from one line, because the line says all of what it's for.
pub(crate) struct Ask {
    pub request: String,
    pub headline: String,
    /// What it's for, when the headline doesn't say it.
    pub shown: Option<String>,
    /// Not this time, or this once, and those that last, which go behind an arrow.
    pub choices: Vec<Choice>,
}

/// The question a chat waits on, when it's a permission with nothing left to read. Plans,
/// changes and anything longer than the line are answered in the chat.
pub(crate) fn quick_answer(t: &Thread, room: f32, k: &Kit) -> Option<Ask> {
    let last = t.items.iter().rev().find(|i| {
        matches!(
            i,
            Item::Approval { state: ApprovalState::Pending, .. }
                | Item::Form { state: crate::thread::FormState::Pending, .. }
                | Item::SignIn { done: false, .. }
        )
    })?;
    let Item::Approval { request_id, tool, summary, detail, options, diffs, .. } = last else { return None };
    if !diffs.is_empty() || matches!(tool.as_str(), "ExitPlanMode" | "AskUserQuestion") {
        return None;
    }
    let (headline, _) = choices::asks(tool, summary, diffs);
    let said = |words: &str| headline.contains(words) || detail.contains(words);
    if !said(summary.trim_end_matches('…')) && !detail.trim().is_empty() {
        return None;
    }
    let shown = if detail.trim().is_empty() { summary.trim() } else { detail.trim() };
    let shown = Some(shown.to_owned()).filter(|shown| !headline.contains(shown.as_str()));
    let mut choices = choices::of(tool, summary, diffs, options);
    let once = |kind| choices.iter().find(|c| c.kind == kind).map(|c| c.id.clone());
    let (deny, allow) = (once(OptionKind::RejectOnce)?, once(OptionKind::AllowOnce)?);
    choices.retain(|c| c.id == deny || c.id == allow || c.more);
    let wide = |words: &str, font| rune::text::advance(words, font).ceil();
    let keys =
        choices.iter().filter(|c| !c.more).map(|c| wide(&c.label, k.ty.ui_medium) + 24.0 + theme::GUTTER).sum::<f32>()
            + if choices.iter().any(|c| c.more) { choices::ARROW + 1.0 } else { 0.0 };
    let words = wide(&headline, k.ty.ui) + shown.as_deref().map_or(0.0, |shown| wide(shown, k.ty.mono) + theme::GUTTER);
    let fits = !shown.as_deref().is_some_and(|shown| shown.contains(['\n', '…']))
        && words + keys + 6.0 + 3.0 * theme::GUTTER <= room;
    fits.then(|| Ask { request: request_id.clone(), headline, shown, choices })
}

#[cfg(test)]
#[path = "view_tests.rs"]
mod tests;
