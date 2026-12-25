//! How full a chat's context is: a ring in its header, and the card the ring grows into when the
//! pointer rests on it.
//!
//! The card is laid out whole from its first frame, pinned to the ring's own corner, and only the
//! box around it grows. The ring and its number are the same drawing at both sizes, so they leave
//! the header and land back in it without a seam. Rune's springs carry all of it: nothing here
//! builds a view while something moves, and turning back halfway carries on from where it is.
//!
//! What it says comes from the agent (`data.rs`). Molly asks for the parts when the card opens and
//! when a turn ends under it, never on a timer and never while a turn runs.
use std::cell::RefCell;
use std::collections::HashMap;
use std::time::Duration;

use crate::streamer::{one_line, text};
use rune::{
    Align, Anim, Color, El, Key, KeyEvent, LineCap, Live, ScrollSpec, Shape, Side, Spring, TextStyle, Transition, Tx,
    canvas, canvas_with, col, el, row,
};
use rune_kit::{Kit, RollingText};

mod data;
#[cfg(test)]
mod tests;

pub use data::{Breakdown, Context, Part, Reading, claude, codex, muse, pi};
use data::{Piece, amount, money, pieces};

use crate::state::{Molly, Route};
use crate::theme::{self, ContextInk, MollyColors};
use crate::thread::Thread;

/// The pointer rests this long before the card opens, so crossing the ring on the way to the
/// button beside it opens nothing.
const REST: Duration = Duration::from_millis(110);
/// It may stray outside this long before the card closes.
const GRACE: Duration = Duration::from_millis(200);
const GROW: Spring = Spring::new(0.34, 0.12);
const SHRINK: Spring = Spring::new(0.24, 0.0);
/// The parts settling into new numbers, and stepping back behind the one pointed at.
const SETTLE: Spring = Spring::new(0.42, 0.0);
const DIM: Spring = Spring::new(0.18, 0.0);
const DIMMED: f32 = 0.28;
/// Long enough for the box to be back on the ring.
const CLOSED_AFTER: f64 = 0.34;
/// After a dismissal the pointer is often still on the ring; that rest doesn't open it again.
const QUIET: f64 = 0.7;
const CLOCK: rune::WakeKey = rune::WakeKey::new(0x6d6f_6c6c_7963_7478);
/// From here on the ring is in the header, and freeing room is worth offering.
const COMPACT_FROM: f32 = 0.5;

const CARD: &str = "context-card";
const WIDTH: f32 = 320.0;
/// Rows sit 6 in from the card's edge, and their contents 8 in from theirs.
const INSET: f32 = theme::RADIUS_OVERLAY - theme::RADIUS_ROW;
const PAD: f32 = INSET + theme::GUTTER;
const TOP: f32 = 12.0;
const FACE: f32 = 40.0;
const STROKE: f32 = 5.0;
const ROW: f32 = 26.0;
const BAR: f32 = 8.0;
const GAP: f32 = 2.0;
const FOOT: f32 = 52.0;
/// The number beside the ring in the card, and how far apart they stand.
const NUMBER: f32 = 20.0;
const NUMBER_LINE: f32 = 24.0;
const NUMBER_GAP: f32 = 12.0;

/// The ring in the header: a 28pt control holding a 13pt number and a 14pt ring.
const PILL: f32 = 28.0;
const PILL_PAD: f32 = 6.0;
const PILL_GAP: f32 = 6.0;
const PILL_RING: f32 = 14.0;
const PILL_NUMBER: f32 = 13.0;
/// Holds the widest thing the header shows ("100%" and the ring).
const PILL_W: f32 = 68.0;

/// The card on screen, over the ring it came out of.
struct Card {
    chat: usize,
    /// The chat window it's in (`Molly::detached`); `None` is the main one.
    window: Option<String>,
    /// Grown. While it isn't, the card lies on the ring at the ring's size.
    shown: bool,
    /// Not drawn yet. It has to be on the ring for a frame to grow out of it.
    fresh: bool,
    /// Opened with a click or the keyboard, so leaving it doesn't close it.
    pinned: bool,
    on_ring: bool,
    on_card: bool,
    /// The part pointed at.
    hot: Option<usize>,
    /// The pointer is on Compact.
    compacting: bool,
    /// A turn was running at the last look.
    running: bool,
    leaving: bool,
    gone_at: Option<f64>,
    /// The ring's right edge in window points.
    right: Option<f32>,
    seen: Option<Reading>,
}

#[derive(Default)]
pub struct ContextCard {
    card: Option<Card>,
    quiet: bool,
    quiet_until: Option<f64>,
    /// Where each chat's arcs lie. The rings move to a new place on their own spring.
    arcs: RefCell<HashMap<usize, Vec<Live<[f32; 2]>>>>,
}

impl ContextCard {
    fn arc(&self, chat: usize, i: usize, span: [f32; 2]) -> Live<[f32; 2]> {
        let mut arcs = self.arcs.borrow_mut();
        let arcs = arcs.entry(chat).or_default();
        while arcs.len() <= i {
            arcs.push(Live::new(span));
        }
        if arcs[i].get() != span {
            arcs[i].set(span);
        }
        arcs[i].clone()
    }
}

fn ring_key(chat: usize) -> String {
    format!("context-ring-{chat}")
}

fn reading(t: &Thread) -> Option<Reading> {
    t.usage.as_ref().filter(|u| u.used > 0).map(|u| Reading::new(u, &t.context))
}

impl Molly {
    /// The chat window `key` names, if it is one.
    fn chat_window<'a>(&self, key: Option<&'a str>) -> Option<&'a str> {
        key.filter(|key| self.detached.contains_key(*key))
    }

    /// Whether the ring a card came out of is still there to go back to.
    fn context_ring_shown(&self, card: &Card) -> bool {
        let there = match &card.window {
            Some(key) => self.detached.get(key) == Some(&card.chat),
            None => {
                self.route == Route::Chat
                    && self.overlay.is_none()
                    && (self.active_thread == Some(card.chat)
                        || self.live_tree().is_some_and(|tree| tree.ids().contains(&card.chat)))
            }
        };
        there && self.threads.iter().any(|t| t.id == card.chat && reading(t).is_some())
    }

    fn context_ring_hover(&mut self, chat: usize, inside: bool, tx: &mut Tx) {
        let window = self.chat_window(tx.window_key()).map(str::to_owned);
        match &mut self.context_card.card {
            Some(card) if card.chat == chat && card.window == window => card.on_ring = inside,
            // One that was clicked open stays until it's dismissed.
            Some(card) if card.pinned && !card.leaving => return,
            _ if inside && !self.context_card.quiet => return self.open_context_card(chat, false, tx),
            _ => return,
        }
        self.close_context_card_if_left(tx);
    }

    fn context_card_hover(&mut self, inside: bool, tx: &mut Tx) {
        let Some(card) = &mut self.context_card.card else { return };
        card.on_card = inside;
        if inside && card.leaving {
            // Back onto it while it closes: it grows again from where it is.
            (card.leaving, card.shown, card.gone_at) = (false, true, None);
            tx.animated();
        }
        self.close_context_card_if_left(tx);
    }

    fn close_context_card_if_left(&mut self, tx: &mut Tx) {
        if self.context_card.card.as_ref().is_some_and(|c| !c.pinned && !c.on_ring && !c.on_card && !c.leaving) {
            self.close_context_card(tx);
        }
    }

    /// A click on the ring, or Enter: open it to stay, keep one the pointer opened, or put it away.
    fn press_context_ring(&mut self, chat: usize, tx: &mut Tx) {
        match &mut self.context_card.card {
            Some(card) if card.chat == chat && !card.leaving => {
                if card.pinned {
                    return self.dismiss_context_card(tx);
                }
                card.pinned = true;
            }
            _ => self.open_context_card(chat, true, tx),
        }
        // The keys work in the card, and go back to the ring when it closes.
        tx.focus_when_shown(CARD, false);
    }

    /// Whether the open chat can say what is in its context.
    pub(crate) fn has_context_card(&self) -> bool {
        self.route == Route::Chat && !self.board_showing() && self.current_thread().and_then(reading).is_some()
    }

    /// The card, from ⌘K.
    pub(crate) fn show_context_card(&mut self, tx: &mut Tx) {
        let Some(chat) = self.active_thread else { return };
        self.open_context_card(chat, true, tx);
        tx.focus_when_shown(CARD, false);
    }

    fn open_context_card(&mut self, chat: usize, pinned: bool, tx: &mut Tx) {
        let window = self.chat_window(tx.window_key()).map(str::to_owned);
        self.context_card.card = Some(Card {
            chat,
            window,
            pinned,
            // With Reduce Motion there is nothing to grow from.
            shown: self.reduced_motion_seen.get(),
            fresh: true,
            on_ring: !pinned,
            on_card: false,
            hot: None,
            compacting: false,
            running: self.turn_running(chat),
            leaving: false,
            gone_at: None,
            right: None,
            seen: None,
        });
        self.ask_context(chat);
        tx.read_layout(ring_key(chat), move |s: &mut Molly, rect, _| {
            if let Some(card) = s.context_card.card.as_mut().filter(|c| c.chat == chat) {
                card.right = rect.map(|[x, _, w, _]| x + w);
            }
        });
        tx.wake_after_key(CLOCK, Duration::ZERO);
    }

    fn close_context_card(&mut self, tx: &mut Tx) {
        let Some(card) = self.context_card.card.as_mut().filter(|c| !c.leaving) else { return };
        if self.reduced_motion_seen.get() {
            self.context_card.card = None;
            return;
        }
        (card.leaving, card.shown, card.pinned, card.hot, card.compacting) = (true, false, false, None, false);
        tx.animated();
        tx.wake_after_key(CLOCK, Duration::ZERO);
    }

    /// Closed on purpose, maybe with the pointer still on the ring.
    fn dismiss_context_card(&mut self, tx: &mut Tx) {
        (self.context_card.quiet, self.context_card.quiet_until) = (true, None);
        self.close_context_card(tx);
        tx.wake_after_key(CLOCK, Duration::ZERO);
    }

    /// Runs with the app's poll: takes the card away once it's back on the ring, asks again when a
    /// turn ends under it, and lets new numbers move into place.
    pub fn poll_context_card(&mut self, t: f64, tx: &mut Tx) -> bool {
        let mut wake: Option<f64> = None;
        if self.context_card.quiet {
            let until = *self.context_card.quiet_until.get_or_insert(t + QUIET);
            if t >= until { self.context_card.quiet = false } else { wake = Some(until - t) }
        }
        let mut changed = false;
        if let Some(card) = &self.context_card.card {
            let chat = card.chat;
            let running = self.turn_running(chat);
            let now = self.threads.iter().find(|t| t.id == chat).and_then(reading);
            if !self.context_ring_shown(card) {
                self.context_card.card = None;
                changed = true;
            } else if let Some(card) = &mut self.context_card.card {
                let ended = std::mem::replace(&mut card.running, running) && !running;
                if card.leaving {
                    let gone = *card.gone_at.get_or_insert(t + CLOSED_AFTER);
                    if t >= gone {
                        self.context_card.card = None;
                        changed = true;
                    } else {
                        wake = Some(wake.map_or(gone - t, |w| w.min(gone - t)));
                    }
                } else {
                    if std::mem::take(&mut card.fresh) {
                        wake = Some(0.0);
                    } else if !card.shown {
                        card.shown = true;
                        changed = true;
                        tx.animated();
                    }
                    if card.seen.is_some() && card.seen != now {
                        tx.animated();
                    }
                    card.seen = now;
                    if ended {
                        self.ask_context(chat);
                    }
                }
            }
        }
        if let Some(secs) = wake {
            tx.wake_after_key(CLOCK, Duration::from_secs_f64(secs.max(0.0)));
        }
        changed
    }

    fn context_card_key(&mut self, ev: &KeyEvent) -> bool {
        let Some(card) = &mut self.context_card.card else { return false };
        let parts = self.threads.iter().find(|t| t.id == card.chat).and_then(reading).map_or(0, |r| r.parts.len());
        if parts == 0 || ev.mods.cmd || ev.mods.ctrl || ev.mods.alt {
            return false;
        }
        card.hot = Some(match (&ev.key, card.hot) {
            (Key::Down, None) => 0,
            (Key::Down, Some(i)) => (i + 1).min(parts - 1),
            (Key::Up, None) => parts - 1,
            (Key::Up, Some(i)) => i.saturating_sub(1),
            _ => return false,
        });
        true
    }

    /// Compacting can start now, and there's enough in the context for it to be worth it.
    fn offers_compact(&self, t: &Thread, r: &Reading) -> bool {
        r.share() >= COMPACT_FROM && self.can_compact(t) && !self.turn_running(t.id)
    }
}

/// Whether the ring has its number beside it. The ring alone shows how full it is until that is worth
/// a thought, and the card always says it. The smallest header keeps the room for the title.
fn numbered(s: &Molly, r: &Reading, window: Option<&str>) -> bool {
    r.near() && (window.is_some() || s.viewport.get().0 >= 340.0)
}

/// The ring in a chat's header, once there is something to think about: a chat with room to spare
/// has its card in ⌘K. `window` is the chat window it's in, if not the main one.
pub fn ring_button(s: &Molly, t: &Thread, window: Option<&str>, k: &Kit, mc: &MollyColors) -> Option<El> {
    let r = reading(t)
        .filter(|r| r.share() >= COMPACT_FROM || s.context_card.card.as_ref().is_some_and(|c| c.chat == t.id))?;
    let ink = theme::context_ink(mc);
    let still = k.motion.control == Spring::NONE;
    let (id, near) = (t.id, r.near());
    let card = s
        .context_card
        .card
        .as_ref()
        .filter(|c| c.chat == id && c.window.as_deref() == s.chat_window(window) && s.context_ring_shown(c));
    let said = if r.size > 0 {
        format!("Context: {} used, {} of {} tokens", r.label(), amount(r.used), amount(r.size))
    } else {
        format!("Context: {} tokens used", amount(r.used))
    };
    let number = RollingText::new(format!("context-share-{id}"), r.label())
        .font(number_type(PILL_NUMBER, 20.0))
        .color(if near { ink.warn } else { mc.text_muted })
        .trailing()
        .duration(0.36)
        .reduced_motion(still)
        .build(k);
    let face = row()
        .gap(PILL_GAP)
        .center_y()
        .a11y_hidden()
        // The card draws both while it's here, from this exact spot.
        .opacity(if card.is_some() { 0.0 } else { 1.0 })
        .opacity_motion(Anim::INSTANT)
        .children(numbered(s, &r, window).then_some(number))
        .children((r.size > 0).then(|| {
            el().size(PILL_RING, PILL_RING).child(
                ring(s, id, &r, &ink, still, |_| 1.0).absolute(0.0, 0.0).origin(0.0, 0.0).scale(PILL_RING / FACE),
            )
        }));
    Some(
        row()
            .key(ring_key(id))
            .role("button")
            .label(said)
            .expanded(card.is_some_and(|c| !c.leaving))
            .focusable(true)
            .press_on_return()
            .h(PILL)
            .px(PILL_PAD)
            .center_y()
            .shrink_by(0.0)
            .radius(theme::RADIUS_ROW)
            .hover(mc.hover)
            .press(mc.press)
            .hover_delays(REST, GRACE)
            .on_hover_change(move |s: &mut Molly, inside, tx| s.context_ring_hover(id, inside, tx))
            .on_press_tx(move |s: &mut Molly, tx| s.press_context_ring(id, tx))
            .child(face),
    )
}

/// The open card, for the root of the window it's in: the header clips what it holds.
pub fn layer(s: &Molly, window: Option<&str>, (w, h): (f32, f32), zoom: f32, k: &Kit, mc: &MollyColors) -> Option<El> {
    let card = s.context_card.card.as_ref()?;
    if card.window.as_deref() != s.chat_window(window) || !s.context_ring_shown(card) {
        return None;
    }
    let t = s.threads.iter().find(|t| t.id == card.chat)?;
    let r = reading(t)?;
    let still = k.motion.control == Spring::NONE;
    let look = Look { s, t, r: &r, card, k, mc, ink: theme::context_ink(mc), still };
    let spring = if still {
        Spring::NONE
    } else if card.shown {
        GROW
    } else {
        SHRINK
    };
    let width = WIDTH.min(w - 2.0 * theme::GUTTER);
    // Where the ring is nearer the window's left edge than the card is wide, the card sits right
    // of it, and shrinks back to where the ring really is.
    let shift = card.right.map_or(0.0, |right| (theme::GUTTER + width - right / zoom).max(0.0));
    let sized = |e: El| if card.shown { e.w(width) } else { e.w(PILL_W).h(PILL) };
    let surface = el()
        .key("context-card-surface")
        .pin(Some(0.0), Some(0.0), Some(0.0), Some(0.0))
        .radius(theme::RADIUS_OVERLAY)
        .fill(mc.popover_bg)
        .border(1.0, mc.card_edge)
        .box_shadow(mc.elevation.modal_contact)
        .box_shadow(mc.elevation.modal_ambient)
        .opacity(if card.shown { 1.0 } else { 0.0 })
        // Solid as soon as it moves; on the way back it goes last.
        .opacity_motion(look.anim(Spring::new(0.09, 0.0), if card.shown { 0.0 } else { 0.09 }));
    let chat = card.chat;
    let mut box_ = sized(col().key(CARD))
        .items_end()
        .mr(if card.shown { 0.0 } else { shift })
        // The part the keys are on is lit; the whole card needs no outline.
        .role("dialog")
        .label("Context")
        .focusable(true)
        .no_focus_ring()
        .focus_return(ring_key(chat))
        .hit()
        .hover_delays(Duration::ZERO, GRACE)
        .on_hover_change(|s: &mut Molly, inside, tx| s.context_card_hover(inside, tx))
        .on_press(|s: &mut Molly| {
            if let Some(card) = &mut s.context_card.card {
                card.pinned = !card.leaving
            }
        })
        .on_key(|s: &mut Molly, ev, _| s.context_card_key(ev))
        .child(surface)
        .child(
            sized(col().key("context-card-clip"))
                .items_end()
                .clip_rounded(theme::RADIUS_OVERLAY)
                .child(look.body(width, h)),
        );
    if card.shown {
        box_ =
            box_.on_escape(|s: &mut Molly, tx| s.dismiss_context_card(tx)).on_any_press(|s: &mut Molly, _, p, tx| {
                if crate::shell::outside(&p) {
                    s.close_context_card(tx)
                }
            });
    }
    // It takes the ring's place in one frame and gives it back in one.
    let frame = col()
        .key("context-card-frame")
        .w(width)
        .items_end()
        .motion(spring)
        .transition(Transition::none())
        .anchored(ring_key(chat), Side::Bottom, Align::End, -PILL)
        .child(box_);
    // Once it's open, parts that arrive come in on their own.
    Some(if card.shown && !still { frame } else { frame.instant_entrances() })
}

fn number_type(size: f32, line: f32) -> TextStyle {
    // One weight at both sizes, light enough for a header and firm enough to lead the card.
    TextStyle { features: "'tnum' 1", ..TextStyle::new(size, 450.0).lh(line) }
}

/// The ring, 40pt across: its parts clockwise from the top, then the room that's left.
fn ring(s: &Molly, chat: usize, r: &Reading, ink: &ContextInk, still: bool, lit: impl Fn(&Piece) -> f32) -> El {
    let around = std::f32::consts::PI * (FACE - STROKE);
    // The last gap is the one before the top.
    let line = around - GAP;
    let lengths = r.lengths();
    let arc = |i: usize, key: String, from: f32, to: f32, color: Color, lit: f32| {
        let at = s.context_card.arc(chat, i, [from / around, to / around]);
        let cut = |shifted: bool| {
            let arc =
                canvas(circle(Color { a: 1.0, ..color }, shifted)).pin(Some(0.0), Some(0.0), Some(0.0), Some(0.0));
            if still { arc.live_trim(&at) } else { arc.live_trim(at.smooth(SETTLE)) }
        };
        el().key(key)
            .pin(Some(0.0), Some(0.0), Some(0.0), Some(0.0))
            .child(cut(false))
            .child(cut(true))
            .opacity(color.a * lit)
            .opacity_motion(if still { Spring::NONE } else { DIM })
    };
    let pieces = pieces(&lengths, r.size as f64, line, GAP);
    let end = pieces.last().map_or(0.0, |p| p.to);
    let mut ring = el().size(FACE, FACE).shrink_by(0.0);
    if end + GAP < line {
        ring = ring.child(arc(
            0,
            "context-arc-free".into(),
            end + GAP,
            line,
            if r.near() { ink.warn_track } else { ink.track },
            1.0,
        ));
    }
    for (i, p) in pieces.iter().enumerate() {
        ring =
            ring.child(arc(i + 2, format!("context-arc-{i}"), p.from, p.to, piece_color(p, &lengths, r, ink), lit(p)));
    }
    if let Some((p, long)) = newest(&pieces, r, line) {
        ring = ring.child(arc(1, "context-arc-new".into(), p.to - long, p.to, ink.newest, lit(p)));
    }
    ring
}

/// A whole turn from the top, for `live_trim` to cut. Each straight step has soft ends, which show
/// as hairlines across the stroke; a second circle with its joints `shifted` half a step covers them.
fn circle(color: Color, shifted: bool) -> Shape {
    turn(FACE, STROKE, color, shifted)
}

pub(crate) fn turn(across: f32, stroke: f32, color: Color, shifted: bool) -> Shape {
    const STEPS: usize = 48;
    let (c, radius) = (across / 2.0, (across - stroke) / 2.0);
    let at = |step: f32| {
        let (sin, cos) = (step / STEPS as f32 * std::f32::consts::TAU).sin_cos();
        [c + radius * sin, c - radius * cos]
    };
    let mut points: Vec<[f32; 2]> = (0..=STEPS).map(|i| at(i as f32)).collect();
    if shifted {
        points = std::iter::once(at(0.0)).chain((0..STEPS).map(|i| at(i as f32 + 0.5))).chain([at(0.0)]).collect();
    }
    Shape::new().stroke_with(points, false, stroke, LineCap::Butt, color)
}

/// A piece has the colour of the largest part in it.
fn piece_color(p: &Piece, lengths: &[f64], r: &Reading, ink: &ContextInk) -> Color {
    let largest = p.parts.clone().max_by(|a, b| lengths[*a].total_cmp(&lengths[*b])).unwrap_or(0);
    if !r.parts.is_empty() && largest == r.parts.len() { ink.newest } else { ink.part(largest, r.parts.len()) }
}

/// What a piece keeps of its strength while a part is pointed at. What came since the parts were
/// read is messages, so it goes with them.
fn lit(p: &Piece, hot: Option<usize>, r: &Reading) -> f32 {
    let Some(hot) = hot else { return 1.0 };
    let since = p.parts.contains(&r.parts.len()) && r.parts.get(hot).is_some_and(|part| part.goes);
    if p.parts.contains(&hot) || since { 1.0 } else { DIMMED }
}

/// The piece the newest tokens are at the end of, and how much of it they are. Parts that say how
/// a request was read already set the new ones apart.
fn newest<'a>(pieces: &'a [Piece], r: &Reading, line: f32) -> Option<(&'a Piece, f32)> {
    if r.added == 0 || r.since > 0 || r.parts.last().is_some_and(|part| !part.goes) {
        return None;
    }
    let p = pieces.last()?;
    let long = (r.added as f64 / r.size.max(r.used) as f64) as f32 * line;
    (long >= 1.0).then_some((p, long.min(p.to - p.from)))
}

/// Everything the card's drawing reads.
struct Look<'a> {
    s: &'a Molly,
    t: &'a Thread,
    r: &'a Reading,
    card: &'a Card,
    k: &'a Kit,
    mc: &'a MollyColors,
    ink: ContextInk,
    still: bool,
}

impl Look<'_> {
    fn anim(&self, spring: Spring, delay: f32) -> Anim {
        if self.still { Anim::INSTANT } else { Anim { delay, ..spring.into() } }
    }

    /// Comes into focus as the box reaches it, further down later, and goes at once.
    fn veil(&self, step: usize, e: El) -> El {
        let anim = if self.card.shown {
            self.anim(Spring::new(0.30, 0.0), 0.04 + 0.016 * step as f32)
        } else {
            self.anim(Spring::new(0.13, 0.0), 0.0)
        };
        let gone = if self.card.shown { 0.0 } else { 1.0 };
        let e = e.opacity(1.0 - gone).opacity_motion(anim).enter_delay(0.016 * step as f32);
        if crate::shell::drawn_by_processor() {
            return e.transition(Transition::opacity());
        }
        e.blur(5.0 * gone).blur_motion(anim).transition(Transition::blur(5.0).combined(Transition::opacity()))
    }

    fn body(&self, width: f32, window_h: f32) -> El {
        let r = self.r;
        let mut body = col().key("context-card-body").w(width).shrink_by(0.0).child(self.head());
        if r.size > 0 {
            body = body.child(self.veil(1, self.bar(width - 2.0 * PAD)));
        }
        let cost = r.cost.as_ref().map(|cost| self.veil(r.parts.len() + 2, self.cost(cost)));
        let lines = r.parts.len() + usize::from(cost.is_some());
        if lines > 0 {
            let most = r.parts.iter().map(|p| p.tokens).max().unwrap_or(1).max(1);
            let mut list = col()
                .key("context-card-parts")
                .w_full()
                .px(INSET)
                .children(r.parts.iter().enumerate().map(|(i, p)| self.veil(i + 2, self.part(i, p, most))))
                .children(cost);
            // The smallest window, zoomed in, can't hold every row.
            let room = window_h - 4.0 * theme::GUTTER - TOP - FACE - 14.0 - BAR - theme::GUTTER - FOOT;
            if room < lines as f32 * ROW {
                // Half a row at the edge says there's more.
                let whole = (room / ROW - 0.5).floor().max(1.0);
                list = list.h((whole + 0.5) * ROW).scroll(ScrollSpec { stick_bottom: false });
            }
            body = body.child(col().w_full().mt(theme::GUTTER).child(list));
        }
        body.child(self.veil(r.parts.len() + 3, self.foot()))
    }

    /// The ring and its number, where the header's ring is and grown from it, with what they're
    /// about beside them.
    fn head(&self) -> El {
        let (k, r, shown) = (self.k, self.r, self.card.shown);
        let spring = if self.still {
            Spring::NONE
        } else if shown {
            GROW
        } else {
            SHRINK
        };
        // The model is what sets the size, and its name says whose it is.
        let running = self.s.thread_running(self.t);
        let model = running.split_once(" · ").map_or(running.as_str(), |(_, model)| model).to_owned();
        let about = self.veil(
            0,
            col()
                .grow(1.0)
                .min_w(0.0)
                .child(text("Context").font(k.ty.ui_medium).color(self.mc.text).h(NUMBER_LINE))
                .child(one_line(model).font(k.ty.small).color(self.mc.text_muted)),
        );
        // How far the middle of each lies from the card's corner, at both sizes.
        let sized = r.size > 0;
        let past = |ring: f32, gap: f32, pad: f32| if sized { pad + ring + gap } else { pad };
        let number = RollingText::new("context-card-share", r.label())
            .font(number_type(NUMBER, NUMBER_LINE))
            .color(if r.near() {
                self.ink.warn
            } else if shown {
                self.mc.text
            } else {
                self.mc.text_muted
            })
            .trailing()
            .duration(0.36)
            .reduced_motion(self.still)
            .build(k);
        let number = el()
            .key("context-card-number")
            .child(number)
            .origin(1.0, 0.5)
            .scale(if shown { 1.0 } else { PILL_NUMBER / NUMBER })
            .scale_motion(spring)
            .opacity(if shown || numbered(self.s, r, self.card.window.as_deref()) { 1.0 } else { 0.0 })
            .opacity_motion(spring)
            .offset(
                if shown { 0.0 } else { past(FACE, NUMBER_GAP, PAD) - past(PILL_RING, PILL_GAP, PILL_PAD) },
                if shown { 0.0 } else { PILL / 2.0 - TOP - NUMBER_LINE / 2.0 },
            )
            .offset_motion(spring);
        let of = if sized { format!("{} of {}", amount(r.used), amount(r.size)) } else { "tokens used".to_owned() };
        let figures = col()
            .items_end()
            .shrink_by(0.0)
            .child(number)
            .child(self.veil(0, text(of).font(k.ty.small).color(self.mc.text_muted)));
        let ring = sized.then(|| {
            ring(self.s, self.t.id, r, &self.ink, self.still, |p| {
                if self.goes(p) { DIMMED } else { lit(p, self.pointed(), r) }
            })
            .key("context-card-ring")
            .scale(if shown { 1.0 } else { PILL_RING / FACE })
            .scale_motion(spring)
            .offset(
                if shown { 0.0 } else { PAD + FACE / 2.0 - PILL_PAD - PILL_RING / 2.0 },
                if shown { 0.0 } else { PILL / 2.0 - TOP - FACE / 2.0 },
            )
            .offset_motion(spring)
        });
        let chat = self.t.id;
        // Where the header's ring is under it, so clicking again puts the card away.
        let face = row()
            .key("context-card-face")
            .pt(TOP)
            .pr(PAD)
            .gap(NUMBER_GAP)
            .shrink_by(0.0)
            .on_press_tx(move |s: &mut Molly, tx| s.press_context_ring(chat, tx))
            .child(figures)
            .children(ring);
        row()
            .w_full()
            .h(TOP + FACE)
            .pl(PAD)
            .child(row().grow(1.0).min_w(0.0).pt(TOP).pr(NUMBER_GAP).child(about))
            .child(face)
    }

    /// The part that stands out: the one pointed at.
    fn pointed(&self) -> Option<usize> {
        self.card.hot.filter(|i| *i < self.r.parts.len())
    }

    /// The pointer is on Compact, and this is what it would replace.
    fn goes(&self, p: &Piece) -> bool {
        let parts = &self.r.parts;
        self.card.compacting && !parts.is_empty() && p.parts.clone().any(|i| parts.get(i).is_none_or(|part| part.goes))
    }

    fn bar(&self, line: f32) -> El {
        let (r, ink) = (self.r, &self.ink);
        let (hot, lengths) = (self.pointed(), r.lengths());
        let block = |key: String| el().key(key).h_full().radius(1.5).shrink_by(0.0);
        let pieces = pieces(&lengths, r.size as f64, line, GAP);
        let tip = newest(&pieces, r, line);
        let settle = if self.still { Spring::NONE } else { SETTLE };
        let mut bar = row().key("context-card-bar").w(line).h(BAR).clip_rounded(BAR / 2.0).a11y_hidden();
        // The box's spring is for the box; what's in the bar moves when the numbers do.
        if self.card.seen.is_some() && self.card.shown {
            bar = bar.motion(settle);
        }
        for (i, p) in pieces.iter().enumerate() {
            let goes = self.goes(p);
            let color = piece_color(p, &lengths, r, ink);
            let mut piece = block(format!("context-bar-{i}"))
                .w(p.to - p.from)
                .ml(if i == 0 { 0.0 } else { GAP })
                .clip_soft(0.0)
                .opacity(lit(p, hot, r))
                .opacity_motion(if self.still { Spring::NONE } else { DIM });
            piece = piece.child(
                el().key("fill")
                    .pin(Some(0.0), Some(0.0), Some(0.0), Some(0.0))
                    .radius(1.5)
                    .fill(color)
                    .opacity(if goes { 0.3 } else { 1.0 })
                    .opacity_motion(self.anim(DIM, 0.0))
                    .children(tip.filter(|(last, _)| *last == p).map(|(_, long)| {
                        el().key("new").pin(None, Some(0.0), Some(0.0), Some(0.0)).w(long).radius(1.5).fill(ink.newest)
                    })),
            );
            if r.parts.last().is_some_and(|part| part.goes) {
                piece = piece.child(
                    hatch(color)
                        .key("hatch")
                        .pin(Some(0.0), Some(0.0), Some(0.0), Some(0.0))
                        .opacity(if goes { 1.0 } else { 0.0 })
                        .opacity_motion(self.anim(DIM, 0.0)),
                );
            }
            bar = bar.child(piece);
        }
        let kept = r.compacts_at.map_or(0.0, |at| (r.size - at) as f32 / r.size as f32 * line);
        let free = line - pieces.last().map_or(0.0, |p| p.to) - GAP - kept - if kept > 0.0 { GAP } else { 0.0 };
        let track = if r.near() { ink.warn_track } else { ink.track };
        if free > 0.0 {
            bar = bar.child(block("context-bar-free".into()).w(free).ml(GAP).fill(track));
        }
        // Past here it compacts by itself, so it's set apart from the room that's left.
        if kept > 0.0 && free > -kept {
            bar = bar.child(block("context-bar-kept".into()).w(kept + free.min(0.0)).ml(GAP).fill(track).opacity(0.5));
        }
        row().w_full().px(PAD).pt(14.0).child(bar)
    }

    fn part(&self, i: usize, p: &Part, most: u64) -> El {
        let (k, mc, hot) = (self.k, self.mc, self.pointed());
        let color = self.ink.part(i, self.r.parts.len());
        let on = hot == Some(i);
        let goes = self.card.compacting && p.goes;
        let mut line = row()
            .key(format!("context-part-{i}"))
            .w_full()
            .h(ROW)
            .px(theme::GUTTER)
            .gap(theme::GUTTER)
            .center_y()
            .radius(theme::RADIUS_ROW)
            .shrink_by(0.0)
            .fill(if on { mc.hover } else { mc.transparent })
            .role("listitem")
            .label(crate::streamer::plain(&format!("{}, about {} tokens", p.name, amount(p.tokens))))
            .on_hover_change(move |s: &mut Molly, inside, _| {
                if let Some(card) = &mut s.context_card.card {
                    if inside {
                        card.hot = Some(i)
                    } else if card.hot == Some(i) {
                        card.hot = None
                    }
                }
            });
        if let Some(note) = &p.note {
            line = line.help(crate::streamer::plain(note)).help_side(Side::Left);
        }
        let share = row()
            .w(52.0)
            .h(3.0)
            .radius(theme::RADIUS_FULL)
            .fill(self.ink.track)
            .shrink_by(0.0)
            .clip_rounded(1.5)
            .child(el().h_full().radius(1.5).fill(color).w((p.tokens as f64 / most as f64 * 52.0).max(1.5) as f32));
        line.child(
            row()
                .w_full()
                .gap(theme::GUTTER)
                .center_y()
                .a11y_hidden()
                .opacity(if goes || hot.is_some() && !on { 0.42 } else { 1.0 })
                .opacity_motion(self.anim(DIM, 0.0))
                .child(el().size(8.0, 8.0).radius(2.5).fill(color).shrink_by(0.0))
                .child(one_line(p.name.clone()).font(k.ty.ui).color(mc.text).grow(1.0).min_w(0.0))
                .child(share)
                .child(text(amount(p.tokens)).font(k.ty.small).color(mc.text_muted).align(Align::End).w(36.0)),
        )
    }

    fn cost(&self, cost: &(f64, String)) -> El {
        row()
            .key("context-card-cost")
            .w_full()
            .h(ROW)
            .px(theme::GUTTER)
            .gap(theme::GUTTER)
            .center_y()
            .shrink_by(0.0)
            .child(text("Cost so far").font(self.k.ty.ui).color(self.mc.text).grow(1.0))
            .child(text(money(cost)).font(self.k.ty.small).color(self.mc.text_muted))
    }

    fn foot(&self) -> El {
        let (k, mc, r) = (self.k, self.mc, self.r);
        let (first, second) = self.outlook();
        let offered = self.s.offers_compact(self.t, r);
        let mut words = col().grow(1.0).min_w(0.0).child(one_line(first).font(k.ty.ui).color(if r.near() {
            self.ink.warn
        } else {
            mc.text
        }));
        if let Some(second) = second {
            let asked = offered && self.card.compacting;
            let line = |key: &'static str, words: String, on: bool| {
                one_line(words)
                    .key(key)
                    .font(k.ty.small)
                    .color(mc.text_muted)
                    .pin(Some(0.0), Some(0.0), Some(0.0), None)
                    .opacity(if on { 1.0 } else { 0.0 })
                    .opacity_motion(self.anim(DIM, 0.0))
            };
            let mut lines = el().key("context-card-pace").w_full().h(16.0).child(line("outlook", second, !asked));
            if offered {
                lines = lines.child(line("compact", "Summarizes the messages".into(), asked).a11y_hidden());
            }
            words = words.child(match r.pace {
                Some(pace) => {
                    lines.help(format!("Your last turns here added about {} each", amount(pace))).help_side(Side::Left)
                }
                None => lines,
            });
        }
        let chat = self.t.id;
        let compact = offered.then(|| {
            crate::overlays::dialogs::quiet_labeled("context-card-compact", "Compact", k, mc, move |s| {
                if let Some(card) = &mut s.context_card.card {
                    card.compacting = false;
                }
                s.compact_thread(chat);
            })
            .label("Compact conversation")
            .shrink_by(0.0)
            .on_hover_change(|s: &mut Molly, inside, _| {
                if let Some(card) = &mut s.context_card.card {
                    card.compacting = inside
                }
            })
        });
        row()
            .key("context-card-foot")
            .w_full()
            .min_h(FOOT)
            .px(PAD)
            .gap(theme::GUTTER)
            .center_y()
            .mt(if r.parts.is_empty() && r.cost.is_none() { 14.0 } else { theme::GUTTER })
            .border_sides([1.0, 0.0, 0.0, 0.0], mc.card_edge)
            .child(words)
            .children(compact)
    }

    /// What's left, and what that's worth in this chat.
    fn outlook(&self) -> (String, Option<String>) {
        let r = self.r;
        if self.t.agent_status.as_deref() == Some(crate::agent::COMPACTING) {
            return (crate::agent::COMPACTING.into(), None);
        }
        if r.size == 0 {
            return (format!("{} doesn’t say how much fits", crate::agent::provider_name(&self.t.provider)), None);
        }
        let left = r.left();
        let more =
            r.messages().filter(|n| *n > 0).map(|n| format!("about {n} message{}", if n == 1 { "" } else { "s" }));
        if left == 0 {
            return (
                if r.compacts_at.is_some() { "Compacts with the next message" } else { "The context is full" }.into(),
                None,
            );
        }
        let room = match r.compacts_at {
            Some(_) => format!("{} until it compacts", amount(left)),
            None => format!("{} left", amount(left)),
        };
        if r.near() {
            return (
                "Nearing the limit".into(),
                Some(match (more, r.compacts_at) {
                    (Some(more), Some(_)) => format!("Compacts in {more}"),
                    (Some(more), None) => format!("{room}, {more}"),
                    (None, _) => room,
                }),
            );
        }
        (room, more.map(|more| format!("A{} at this pace", &more[1..])))
    }
}

/// The part that would go: the same shape, struck through.
fn hatch(color: Color) -> El {
    canvas_with(move |[w, h], _| {
        let mut lines = Shape::new();
        let mut x = -h;
        while x < w {
            lines = lines.line([x, h], [x + h, 0.0], 1.5, LineCap::Butt, color);
            x += 5.0;
        }
        lines
    })
}

/// Chats for the render matrix (`--scene context-*`); never default state.
pub mod scenes {
    use super::*;
    use crate::thread::Usage;

    fn fill(t: &mut Thread, provider: &str, usage: Usage, breakdown: Option<Breakdown>, turns: &[u64]) {
        t.provider = provider.into();
        t.model = match provider {
            "claude" => Some("claude-opus-5-5".into()),
            "codex" => Some("gpt-6.2-sol".into()),
            _ => None,
        };
        t.session_id = Some("scene".into());
        let mut used = usage.used - turns.iter().sum::<u64>();
        t.context.turn_ended(used);
        for added in turns {
            used += added;
            t.context.turn_ended(used);
        }
        if let Some(breakdown) = breakdown {
            t.context.landed(breakdown, usage.used);
        }
        t.usage = Some(usage);
    }

    fn claude_parts(messages: u64, size: u64) -> Option<Breakdown> {
        let used = 2_700 + 13_500 + 5_200 + 1_300 + 6_400 + 8_100 + messages;
        claude(&serde_json::json!({
            "categories": [
                { "id": "system_prompt", "name": "System prompt", "tokens": 2_700, "kind": "used" },
                { "id": "system_tools", "name": "System tools", "tokens": 13_500, "kind": "used" },
                { "id": "mcp_tools", "name": "MCP tools", "tokens": 5_200, "kind": "used" },
                { "id": "custom_agents", "name": "Custom agents", "tokens": 1_300, "kind": "used" },
                { "id": "memory_files", "name": "Memory files", "tokens": 6_400, "kind": "used" },
                { "id": "skills", "name": "Skills", "tokens": 8_100, "kind": "used" },
                { "id": "messages", "name": "Messages", "tokens": messages, "kind": "used" },
                { "id": "autocompact_buffer", "name": "Autocompact buffer", "tokens": 33_000, "kind": "buffer" },
                { "id": "free_space", "name": "Free space", "tokens": size.saturating_sub(used + 33_000), "kind": "free" },
            ],
            "totalTokens": used, "maxTokens": size, "rawMaxTokens": size,
            "autoCompactThreshold": size - 33_000, "isAutoCompactEnabled": true,
            "memoryFiles": [{ "path": "/w/molly/CLAUDE.md", "tokens": 4_300 }, { "path": "/w/.claude/CLAUDE.md", "tokens": 2_100 }],
            "mcpTools": [{ "name": "a", "serverName": "github", "tokens": 3_900 }, { "name": "b", "serverName": "docs", "tokens": 1_300 }],
            "messageBreakdown": { "toolResultTokens": messages / 2, "toolCallTokens": messages / 8, "assistantMessageTokens": messages / 5, "userMessageTokens": messages / 12 },
        }))
    }

    pub fn with_parts(t: &mut Thread) {
        let parts = claude_parts(68_300, 200_000);
        fill(t, "claude", Usage { used: 105_500, size: 200_000, cost: None }, parts, &[4_200, 2_900, 6_800, 5_100]);
    }

    pub fn total_only(t: &mut Thread) {
        fill(
            t,
            "opencode",
            Usage { used: 148_200, size: 256_000, cost: Some((0.42, "USD".into())) },
            None,
            &[6_100, 9_300, 7_700],
        );
    }

    pub fn near_limit(t: &mut Thread) {
        let parts = claude_parts(123_800, 200_000);
        fill(
            t,
            "claude",
            Usage { used: 161_000, size: 200_000, cost: None },
            parts,
            &[2_100, 900, 1_600, 1_200, 2_000],
        );
    }

    pub fn just_started(t: &mut Thread) {
        fill(t, "claude", Usage { used: 44_100, size: 1_000_000, cost: None }, claude_parts(6_900, 1_000_000), &[]);
    }

    pub fn codex_split(t: &mut Thread) {
        let split = codex(&serde_json::json!({
            "last": { "inputTokens": 148_300, "cachedInputTokens": 134_900, "outputTokens": 6_100, "reasoningOutputTokens": 4_400, "totalTokens": 154_400 },
            "modelContextWindow": 272_000,
        }));
        fill(t, "codex", Usage { used: 154_400, size: 272_000, cost: None }, split, &[7_600, 9_000, 8_200, 12_100]);
    }
}
