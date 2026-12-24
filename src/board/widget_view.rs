//! Draws a board's widgets (`widget.rs`), and says how tall that makes them. Every part is made
//! of 28 point rows with its words 4 points in, so what's drawn and what `height` adds up come
//! from the same few measures.

use std::collections::BTreeMap;
use std::sync::LazyLock;

use rune::text::RichLayoutOptions;
use rune::{Align, El, TextStyle, col, el, icon, row};
use rune_kit::{Kit, Slider};

use super::model::{CardId, Kind};
use super::widget::{self, Bar, Part, Widget};
use super::{BoardKey, cards};
use crate::drafts::Draft;
use crate::overlays::dialogs::quiet_button;
use crate::pages::settings::switch_track;
use crate::segmented::{self, SegOption};
use crate::state::Molly;
use crate::theme::{self, GUTTER};
use crate::{icons, streamer};

/// From the card's edge to its words.
const INSET: f32 = 1.5 * GUTTER;
/// Above and below the words of a row, and between parts.
const PAD: f32 = GUTTER / 2.0;
/// The same in a list to tick, whose lines stand nearly as close as a note's do beside it.
const TICK_PAD: f32 = PAD / 2.0;
const LINE: f32 = 20.0;
const ROW: f32 = LINE + 2.0 * PAD;
/// A slider's track, under its name.
const TRACK: f32 = 24.0;
/// A switch's track.
const SWITCH: f32 = 32.0;
const BAR: f32 = 6.0;
/// Above and below each of a chart's rows.
const BAR_PAD: f32 = PAD / 2.0;
/// Between a button's edge and its words.
const BUTTON_PAD: f32 = 12.0;
/// With less room than this beside a number, a name that doesn't fit goes over it.
const LEAST: f32 = 9.0 * GUTTER;

struct Type {
    kit: Kit,
    words: TextStyle,
    strong: TextStyle,
    number: TextStyle,
    result: TextStyle,
}

/// What everything here is measured and set in. Only colours follow the theme.
static TYPE: LazyLock<Type> = LazyLock::new(|| {
    let kit = theme::kit(false, true);
    let ty = &kit.ty;
    let tabular = |style: TextStyle| TextStyle { features: "'tnum' 1", ..style };
    Type { words: ty.ui, strong: ty.ui_medium, number: tabular(ty.ui), result: tabular(ty.ui_medium), kit }
});

// ── Measures ──

fn inner(width: f32) -> f32 {
    (width - 2.0 * INSET).max(LINE)
}

/// How tall `said` is, set `w` points wide; a line even when it's blank.
fn tall(said: &str, font: TextStyle, w: f32) -> f32 {
    rune::text::measure_with(said, &[], font, Some(w), RichLayoutOptions::new().wrap_anywhere()).1.max(LINE)
}

/// How wide `said` is on one line, with a point to spare so it stays on one.
fn wide(said: &str, font: TextStyle) -> f32 {
    if said.is_empty() { 0.0 } else { rune::text::advance(said, font).ceil() + 1.0 }
}

/// The widest of `all`, or a good part of `inner` if that's less: a number cut in two misleads, so
/// it's the unit that wraps.
fn whole<'a>(all: impl Iterator<Item = &'a str> + Clone, font: TextStyle, inner: f32) -> f32 {
    let widest = |all: &mut dyn Iterator<Item = &'a str>| all.map(|said| wide(said, font)).fold(0.0, f32::max);
    widest(&mut all.clone()).min(widest(&mut all.flat_map(|said| said.split(' '))).max(inner * 0.6)).min(inner)
}

/// What a row's words and the value at its end each get; all of `inner` for both when the words
/// go over the value.
fn split(name: &str, value: &str, font: TextStyle, inner: f32) -> [f32; 2] {
    let end = whole(std::iter::once(value), font, inner);
    let left = (inner - GUTTER - end).max(0.0);
    if left < LEAST && wide(name, TYPE.words) > left {
        return [inner; 2];
    }
    // A third is the value's whatever it says, so the words rarely wrap as it grows a digit.
    [left.min(inner - GUTTER - inner / 3.0), end]
}

fn pair_height(name: &str, value: &str, font: TextStyle, inner: f32) -> f32 {
    let [a, b] = split(name, value, font, inner);
    let (name, value) = (tall(name, TYPE.words, a), tall(value, font, b));
    2.0 * PAD + if a == inner { name + value } else { name.max(value) }
}

/// How a choice is offered: beside its name, under it, or as a list of rows.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Offer {
    Beside(f32),
    Under,
    List,
}

fn offer(label: &str, options: &[String], inner: f32) -> Offer {
    // A segment can't cover an address (`streamer.rs`), so one goes in a list whatever the mode is.
    if options.len() > 4 || options.iter().any(|o| streamer::holds(o)) {
        return Offer::List;
    }
    let all: Vec<SegOption> = options.iter().map(|o| SegOption { key: "", label: o }).collect();
    let track = segmented::least_width(&all, &TYPE.kit).ceil();
    if track > inner {
        return Offer::List;
    }
    if !label.is_empty() && wide(label, TYPE.words) + 2.0 * GUTTER + track <= inner {
        Offer::Beside(track)
    } else {
        Offer::Under
    }
}

/// A row that's pressed as a whole, with `beside` points of it not its words'.
fn row_height(said: &str, beside: f32, inner: f32) -> f32 {
    tall(said, TYPE.words, inner - beside) + 2.0 * PAD
}

fn rows_height(all: &[String], beside: f32, inner: f32) -> f32 {
    all.iter().map(|said| row_height(said, beside, inner)).sum::<f32>()
        + theme::ITEM_GAP * all.len().saturating_sub(1) as f32
}

/// A chart's columns: the names, the bars, the numbers. Names as wide as `inner` go over their
/// bars.
fn columns(bars: &[Bar], said: &[String], inner: f32) -> [f32; 3] {
    // In steps, so the bars don't shift each time a number gains a digit.
    let step = 2.0 * GUTTER;
    let value =
        ((whole(said.iter().map(String::as_str), TYPE.number, inner) / step).ceil() * step).min(inner - 2.0 * step);
    let name = bars.iter().map(|b| wide(&b.label, TYPE.words)).fold(0.0, f32::max);
    if name == 0.0 {
        return [0.0, inner - value - GUTTER, value];
    }
    let left = inner - value - 2.0 * GUTTER;
    let most = (left * 0.6).floor();
    if name > most && most < LEAST {
        return [inner, inner - value - GUTTER, value];
    }
    let name = name.min(most);
    [name, left - name, value]
}

fn bar_height(b: &Bar, said: &str, [name, _, value]: [f32; 3], inner: f32) -> f32 {
    let said = tall(said, TYPE.number, value);
    2.0 * BAR_PAD
        + match name {
            _ if b.label.is_empty() => said,
            _ if name == inner => tall(&b.label, TYPE.words, name) + said,
            _ => tall(&b.label, TYPE.words, name).max(said),
        }
}

/// Buttons that follow each other share a line while they fit: which, how wide and how tall.
fn shelves(run: &[Part], inner: f32) -> Vec<Vec<(usize, [f32; 2])>> {
    let mut lines: Vec<Vec<(usize, [f32; 2])>> = Vec::new();
    let mut left = 0.0;
    for (i, part) in run.iter().enumerate() {
        let Part::Button { label, .. } = part else { continue };
        let w = (wide(label, TYPE.words) + 2.0 * BUTTON_PAD).min(inner);
        let size = [w, tall(label, TYPE.words, w - 2.0 * BUTTON_PAD) + 2.0 * PAD];
        match lines.last_mut().filter(|_| w <= left) {
            Some(line) => line.push((i, size)),
            None => {
                lines.push(vec![(i, size)]);
                left = inner;
            }
        }
        left -= w + GUTTER;
    }
    lines
}

/// A widget's parts as they're laid out: buttons in a row are one.
fn runs(w: &Widget) -> impl Iterator<Item = &[Part]> {
    let button = |p: &Part| matches!(p, Part::Button { .. });
    w.parts.chunk_by(move |a, b| button(a) && button(b))
}

fn run_height(w: &Widget, run: &[Part], inner: f32, numbers: &BTreeMap<String, f64>) -> f32 {
    let named = |label: &str| if label.is_empty() { 0.0 } else { row_height(label, 0.0, inner) };
    match &run[0] {
        Part::Text { text } => row_height(&widget::fill(text, w), 0.0, inner),
        part @ Part::Slider { label, .. } => pair_height(label, &w.said(part), TYPE.number, inner) + TRACK,
        Part::Switch { label, .. } => row_height(label, SWITCH + GUTTER, inner),
        Part::Choice { label, options, .. } => match offer(label, options, inner) {
            Offer::Beside(_) => ROW + 2.0 * PAD,
            // The name has its own room over the track; without one the track needs some.
            Offer::Under => named(label).max(PAD) + ROW + PAD,
            Offer::List => named(label) + rows_height(options, theme::ICON_ROW + GUTTER, inner),
        },
        Part::Checklist { items, .. } => {
            items.iter().map(|said| tall(said, TYPE.words, inner - theme::ICON_ROW - GUTTER) + 2.0 * TICK_PAD).sum()
        }
        Part::Number { label, value, unit } => {
            pair_height(label, &widget::shown(value, unit, numbers), TYPE.result, inner)
        }
        Part::Bars { label, bars, unit } => {
            let said: Vec<String> = bars.iter().map(|b| widget::shown(&b.value, unit, numbers)).collect();
            let columns = columns(bars, &said, inner);
            named(label)
                + 2.0 * BAR_PAD
                + bars.iter().zip(&said).map(|(b, v)| bar_height(b, v, columns, inner)).sum::<f32>()
        }
        Part::Button { .. } => {
            let lines = shelves(run, inner);
            let tallest = |line: &Vec<(usize, [f32; 2])>| line.iter().map(|(_, [_, h])| *h).fold(0.0, f32::max);
            lines.iter().map(tallest).sum::<f32>() + GUTTER * lines.len().saturating_sub(1) as f32 + 2.0 * PAD
        }
    }
}

/// How tall `w` is, `width` points across, exactly as `build` lays it out.
pub(crate) fn height(w: &Widget, width: f32) -> f32 {
    let inner = inner(width);
    let numbers = w.numbers();
    let title = (!w.title.is_empty()).then(|| tall(&w.title, TYPE.strong, inner) + 2.0 * PAD);
    let all: Vec<f32> = title.into_iter().chain(runs(w).map(|run| run_height(w, run, inner, &numbers))).collect();
    all.iter().sum::<f32>() + PAD * all.len().saturating_sub(1) as f32 + 2.0 * (INSET - PAD)
}

// ── Drawing ──

/// Changes a widget's values where they are: a slider would leave an Undo step for every stop it
/// passed.
fn change(s: &mut Molly, key: BoardKey, id: CardId, with: impl FnOnce(&mut Widget)) {
    let Some(card) = s.board_mut(key).and_then(|b| b.get_mut(id)) else { return };
    let Kind::Widget(w) = &mut card.kind else { return };
    with(w);
    // Words with a number in them can wrap differently now.
    if let Some(h) = cards::natural_height(&card.kind, card.w) {
        card.h = h;
    }
}

struct Pen<'a> {
    key: BoardKey,
    id: CardId,
    w: &'a Widget,
    inner: f32,
    numbers: BTreeMap<String, f64>,
    k: &'a Kit,
    mc: theme::MollyColors,
    dark: bool,
}

/// A widget's title and parts with the room around them, `width` points wide and `height` tall.
/// The card under them is the caller's.
pub(crate) fn build(_s: &Molly, key: BoardKey, id: CardId, w: &Widget, width: f32, k: &Kit, dark: bool) -> El {
    let pen = Pen { key, id, w, inner: inner(width), numbers: w.numbers(), k, mc: theme::colors(dark), dark };
    let title = (!w.title.is_empty()).then(|| pen.words(&w.title, TYPE.strong, pen.inner).role("heading").my(PAD));
    let mut at = 0;
    let parts = runs(w).map(|run| {
        let part = pen.run(at, run);
        at += run.len();
        part
    });
    col().key(format!("widget-{id}")).w(width).px(INSET).py(INSET - PAD).gap(PAD).children(title).children(parts)
}

impl Pen<'_> {
    /// Unique on the whole board: the card, then the part.
    fn name(&self, part: usize) -> String {
        format!("widget-{}-{part}", self.id)
    }

    fn words(&self, said: &str, font: TextStyle, w: f32) -> El {
        streamer::text(said).font(font).color(self.mc.text).wrap_anywhere().w(w).min_h(LINE)
    }

    /// The name of a list or a chart, over it.
    fn label(&self, said: &str) -> Option<El> {
        (!said.is_empty()).then(|| self.words(said, TYPE.words, self.inner).my(PAD).a11y_hidden())
    }

    /// Something said at the start of a row, and its value at the end or, without room, under it.
    fn pair(&self, name: &str, value: &str, font: TextStyle) -> El {
        let [a, b] = split(name, value, font, self.inner);
        let (pair, side) =
            if a == self.inner { (col(), Align::Start) } else { (row().items_start().justify_between(), Align::End) };
        pair.w(self.inner).py(PAD).child(self.words(name, TYPE.words, a)).child(self.words(value, font, b).align(side))
    }

    /// A row that's one control. Its highlight reaches past the words, which stay on the card's
    /// own line.
    fn pressed(&self, key: String, role: &'static str, label: &str, press: impl Fn(&mut Widget) + 'static) -> El {
        let (board, id) = (self.key, self.id);
        row()
            .key(key)
            .role(role)
            .label(streamer::plain(label))
            .focusable(true)
            .w(self.inner + 2.0 * GUTTER)
            .ml(-GUTTER)
            .px(GUTTER)
            .py(PAD)
            .gap(GUTTER)
            .items_start()
            .radius(theme::RADIUS_ROW)
            .hover(self.mc.hover)
            .press(self.mc.press)
            .focus_ring(2.0, 0.0, self.k.c.border_focus)
            .on_press(move |s: &mut Molly| change(s, board, id, &press))
    }

    /// Beside the first line of a row's words.
    fn beside(&self, mark: El) -> El {
        row().h(LINE).shrink_by(0.0).center_y().a11y_hidden().child(mark)
    }

    fn run(&self, at: usize, run: &[Part]) -> El {
        let key = self.name(at);
        match &run[0] {
            Part::Text { text } => self.words(&widget::fill(text, self.w), TYPE.words, self.inner).my(PAD),
            part @ Part::Slider { id, label, .. } => self.slider(key, part, id, label),
            Part::Switch { id, label, .. } => {
                let on = self.w.value(id) == Some(1.0);
                let part = id.clone();
                self.pressed(key.clone(), "switch", label, move |w| {
                    w.set(&part, f64::from(u8::from(w.value(&part) != Some(1.0))))
                })
                .checked(on)
                .child(self.words(label, TYPE.words, self.inner - SWITCH - GUTTER))
                .child(self.beside(switch_track(&key, on, self.k, &self.mc)))
            }
            Part::Choice { id, label, options } => self.choice(key, id, label, options),
            Part::Checklist { id, items } => col().key(key.clone()).role("group").label("Checklist").children(
                items.iter().enumerate().map(|(i, item)| {
                    let (on, part) = (self.w.ticked(id, i), id.clone());
                    self.pressed(format!("{key}-{i}"), "checkbox", item, move |w| w.tick(&part, i, !w.ticked(&part, i)))
                        .checked(on)
                        .py(TICK_PAD)
                        .child(self.beside(self.tick(on)))
                        .child(self.words(item, TYPE.words, self.inner - theme::ICON_ROW - GUTTER).color(if on {
                            self.mc.text_muted
                        } else {
                            self.mc.text
                        }))
                }),
            ),
            Part::Number { label, value, unit } => {
                let said = widget::shown(value, unit, &self.numbers);
                self.pair(label, &said, TYPE.result)
                    .key(key)
                    .role("group")
                    .label(streamer::plain(label))
                    .a11y_value(said)
            }
            Part::Bars { label, bars, unit } => self.bars(key, label, bars, unit),
            Part::Button { .. } => col().key(format!("{key}-row")).py(PAD).gap(GUTTER).children(
                shelves(run, self.inner).into_iter().map(|line| {
                    row().gap(GUTTER).items_start().children(line.into_iter().filter_map(|(i, size)| match &run[i] {
                        Part::Button { label, prompt } => Some(self.button(self.name(at + i), label, prompt, size)),
                        _ => None,
                    }))
                }),
            ),
        }
    }

    fn slider(&self, key: String, part: &Part, part_id: &str, label: &str) -> El {
        let (said, Some(stops)) = (self.w.said(part), part.stops()) else { return el() };
        let value = self.w.value(part_id).unwrap_or(stops.min);
        // Tracks fill in ink: orange is kept for the one thing to act on.
        let mut quiet = self.k.clone();
        quiet.c.bg_accent = self.mc.text_quiet;
        let (board, id) = (self.key, self.id);
        let set = |part: String| move |s: &mut Molly, v: f64| change(s, board, id, |w| w.set(&part, v));
        let (moved, asked) = (set(part_id.to_owned()), set(part_id.to_owned()));
        // The track counts stops: a value can be too large, or too fine, for its `f32`.
        let track = Slider::new(key.clone(), stops.nearest(value) as f32)
            .range(0.0..=stops.count() as f32)
            .step(1.0)
            .label(streamer::plain(if label.is_empty() { part_id } else { label }))
            .hide_label()
            .value_text(said.clone())
            .width(self.inner)
            .on_change(move |s: &mut Molly, n: f32, _| moved(s, stops.at(n.into())))
            .build(&quiet)
            .range_value(value, stops.min, stops.max)
            .range_step(stops.step)
            .on_set_value(move |s: &mut Molly, v: f64, _| asked(s, v));
        col().key(format!("{key}-row")).child(self.pair(label, &said, TYPE.number).a11y_hidden()).child(track)
    }

    fn choice(&self, key: String, id: &str, label: &str, options: &[String]) -> El {
        let picked = self.w.value(id).unwrap_or(0.0) as usize;
        let how = offer(label, options, self.inner);
        if how == Offer::List {
            let rows = options.iter().enumerate().map(|(i, option)| {
                let (on, part) = (i == picked, id.to_owned());
                let check =
                    icon(&icons::CHECK, theme::ICON_ROW).color(if on { self.mc.text } else { self.mc.transparent });
                self.pressed(format!("{key}-{i}"), "radio", option, move |w| w.set(&part, i as f64))
                    .checked(on)
                    .focus_selected(on)
                    .fill(if on { self.mc.selected } else { self.mc.transparent })
                    .border(1.0, if on { self.mc.chosen_edge } else { self.mc.transparent })
                    .child(self.words(option, TYPE.words, self.inner - theme::ICON_ROW - GUTTER))
                    .child(self.beside(check))
            });
            return col().children(self.label(label)).child(
                col()
                    .key(key.clone())
                    .role("radiogroup")
                    .label(streamer::plain(label))
                    .focus_group()
                    .gap(theme::ITEM_GAP)
                    .children(rows),
            );
        }
        let keys: Vec<String> = (0..options.len()).map(|i| format!("{key}-{i}")).collect();
        let all: Vec<SegOption> = keys.iter().zip(options).map(|(key, label)| SegOption { key, label }).collect();
        let (board, card, part) = (self.key, self.id, id.to_owned());
        let track = |w: f32| {
            segmented::build(
                "widget-choice",
                &streamer::plain(label),
                &all,
                picked,
                ROW,
                Some(w),
                self.k,
                self.dark,
                move |s: &mut Molly, i| change(s, board, card, |w| w.set(&part, i as f64)),
            )
            .key(key)
        };
        match how {
            Offer::Beside(w) => row()
                .w(self.inner)
                .py(PAD)
                .items_start()
                .justify_between()
                .child(self.words(label, TYPE.words, self.inner - w - GUTTER).mt(PAD).a11y_hidden())
                .child(track(w)),
            _ => col()
                .pb(PAD)
                .pt(if label.is_empty() { PAD } else { 0.0 })
                .children(self.label(label))
                .child(track(self.inner)),
        }
    }

    /// As a note draws its own.
    fn tick(&self, on: bool) -> El {
        let mc = &self.mc;
        row()
            .size(theme::ICON_ROW, theme::ICON_ROW)
            .center()
            .radius(theme::RADIUS_MARK)
            .fill(if on { mc.primary_key } else { mc.transparent })
            .border(1.0, if on { mc.primary_key } else { mc.text_quiet })
            .children(on.then(|| icon(&icons::CHECK, 10.0).color(mc.primary_key_fg)))
    }

    fn bars(&self, key: String, label: &str, bars: &[Bar], unit: &str) -> El {
        let said: Vec<String> = bars.iter().map(|b| widget::shown(&b.value, unit, &self.numbers)).collect();
        let [name, track, value] = columns(bars, &said, self.inner);
        let all: Vec<Option<f64>> = bars.iter().map(|b| widget::eval(&b.value, &self.numbers).ok()).collect();
        // Every bar starts at zero, which moves in from the start when something is below it.
        let (low, high) = all.iter().flatten().fold((0.0f64, 0.0f64), |(low, high), v| (low.min(*v), high.max(*v)));
        let share = |v: f64| if high > low { (v / (high - low)) as f32 * track } else { 0.0 };
        let rows = bars.iter().zip(&said).zip(&all).map(|((b, said), v)| {
            let long = v.filter(|v| *v != 0.0).map_or(0.0, |v| share(v.abs()).max(2.0));
            let from = share(v.unwrap_or(0.0).min(0.0) - low).min(track - long);
            let bar = el()
                .w(long)
                .h(BAR)
                .ml(from)
                .radius(theme::RADIUS_BADGE)
                .fill(self.mc.text_quiet)
                .motion(self.k.motion.control);
            let line = if name == self.inner { col() } else { row().gap(GUTTER).items_start() };
            line.w(self.inner)
                .py(BAR_PAD)
                .role("group")
                .label(streamer::plain(if b.label.is_empty() { label } else { &b.label }))
                .a11y_value(said.clone())
                .children(
                    (name > 0.0 && !(name == self.inner && b.label.is_empty()))
                        .then(|| self.words(&b.label, TYPE.words, name).color(self.mc.text_muted).a11y_hidden()),
                )
                .child(
                    row()
                        .gap(GUTTER)
                        .items_start()
                        .a11y_hidden()
                        .child(row().w(track).h(LINE).center_y().child(bar))
                        .child(self.words(said, TYPE.number, value).align(Align::End)),
                )
        });
        col()
            .key(key)
            .role("group")
            .label(streamer::plain(label))
            .children(self.label(label))
            .child(col().py(BAR_PAD).children(rows))
    }

    /// Puts its prompt in the chat box, for the person to send.
    fn button(&self, key: String, label: &str, prompt: &str, [w, h]: [f32; 2]) -> El {
        let (board, id, prompt) = (self.key, self.id, prompt.to_owned());
        quiet_button(key, label, &self.mc, move |s: &mut Molly| {
            // Filled in as it's pressed, with what the widget holds by then.
            let Some(Kind::Widget(w)) = s.board(board).and_then(|b| b.get(id)).map(|c| &c.kind) else { return };
            let text = widget::fill(&prompt, w);
            s.add_draft(Draft { text, ..Draft::default() });
        })
        .size(w, h)
        .child(self.words(label, TYPE.words, w - 2.0 * BUTTON_PAD).align(Align::Center))
    }
}

#[cfg(test)]
mod tests {
    use std::cell::Cell;
    use std::collections::BTreeSet;

    use rune::{Cx, Env, Key, KeyEvent, Mods, Runtime};
    use serde_json::json;

    use super::*;
    use crate::board::model::{Author, View};

    thread_local! {
        /// How large the page draws, and how far a drag on it or on a card has gone.
        static SCALE: Cell<f32> = const { Cell::new(1.0) };
        static DRAGGED: Cell<u32> = const { Cell::new(0) };
    }

    /// The new chat's board on a bare page that pans, its cards ones that move, as the real one's.
    fn page(s: &Molly, cx: &mut Cx<Molly>) -> El {
        theme::with_appearance(s, || {
            crate::streamer::begin(s, cx);
            let dark = cx.system_dark();
            let (k, mc) = (theme::kit(dark, true), theme::colors(dark));
            cx.focus_ring(2.0, 0.0, k.c.border_focus);
            let cards = s.new_board.cards.iter().filter_map(|c| {
                let Kind::Widget(w) = &c.kind else { return None };
                Some(
                    el().key(format!("card-{}", c.id))
                        .absolute(c.x, c.y)
                        .w(c.w)
                        .radius(theme::RADIUS_OVERLAY)
                        .fill(mc.composer_surface)
                        .border(1.0, mc.card_edge)
                        .on_drag(|_: &mut Molly, _, _| DRAGGED.set(DRAGGED.get() + 1))
                        .child(build(s, None, c.id, w, c.w, &k, dark)),
                )
            });
            el().key("page")
                .w_full()
                .h_full()
                .fill(mc.page_card)
                .on_drag(|_: &mut Molly, _, _| DRAGGED.set(DRAGGED.get() + 1))
                .child(el().absolute(0.0, 0.0).size(10.0, 10.0).origin(0.0, 0.0).scale(SCALE.get()).children(cards))
        })
    }

    fn showing(all: Vec<(Widget, f32)>, dark: bool, scale: f32) -> Runtime<Molly> {
        SCALE.set(scale);
        DRAGGED.set(0);
        let mut s = crate::tests::hermetic();
        let mut x = 24.0;
        for (w, width) in all {
            s.new_board.add(Kind::Widget(w), [x, 24.0, width, 100.0], Author::Agent).unwrap();
            x += width + 24.0;
        }
        let mut rt = Runtime::new(s, page, (x.max(400.0), 900.0), Env::new(dark, 2.0));
        rt.frame(0.0);
        rt
    }

    fn widget(rt: &Runtime<Molly>) -> &Widget {
        let Kind::Widget(w) = &rt.state.new_board.cards[0].kind else { panic!("the first card is a widget") };
        w
    }

    /// Where something is on the page, and its size.
    fn place(rt: &Runtime<Molly>, key: &str) -> [f32; 4] {
        rt.elements()
            .iter()
            .find(|e| e.key.as_deref() == Some(key))
            .unwrap_or_else(|| panic!("{key} is on the page"))
            .rect
    }

    fn click(rt: &mut Runtime<Molly>, key: &str) {
        let (x, y) = rt.find(key).unwrap_or_else(|| panic!("{key} is on the page"));
        rt.pointer_move(x, y);
        rt.pointer_down(x, y);
        rt.pointer_up(x, y);
        rt.frame(0.0);
    }

    fn press(rt: &mut Runtime<Molly>, key: Key) {
        rt.key(KeyEvent { key, mods: Mods::default() });
        rt.frame(0.0);
    }

    fn read(v: serde_json::Value) -> Widget {
        Widget::from_json(&v).unwrap()
    }

    /// Long names, words that don't fit a line, blanks, and numbers that are missing or huge.
    fn worst() -> Widget {
        let long = "Donaudampfschifffahrtsgesellschaftskapitänsmütze";
        read(json!({"title": format!("{long} and what it costs to keep one on every ship"), "parts": [
            {"part": "text", "text": format!("First line.\n\n{long}{long}, then {{n * 2}} more words that go on for longer than any of these cards is wide.")},
            {"part": "slider", "id": "n", "label": format!("How many {long}"), "min": -5000, "max": 1e9, "value": 123_456_789, "unit": "$ per seat per month"},
            {"part": "slider", "id": "tiny", "label": "", "max": 0.001},
            {"part": "switch", "id": "s", "label": format!("{long} on every ship that sails before the end of the year")},
            {"part": "choice", "id": "short", "label": "Which", "options": ["A", "B"]},
            {"part": "choice", "id": "wide", "label": "A name that leaves its choice no room", "options": ["Every month", "Every quarter", "Every year"]},
            {"part": "choice", "id": "many", "label": "", "options": ["One", "Two", "Three", "Four", "Five", long]},
            {"part": "choice", "id": "mail", "label": "Send to", "options": ["mara@example.com", "Nobody"]},
            {"part": "checklist", "id": "list", "items": [long, "Short", "One that's long enough to take more than a single line, for mara.lindqvist.the.younger@example.com, in a narrow card", "안녕하세요 여러분 반갑습니다", "مرحبا بالعالم"]},
            {"part": "number", "label": "Nothing yet", "value": "1 / 0"},
            {"part": "number", "label": "", "value": "n ^ 9"},
            {"part": "number", "label": format!("{long} over ten years"), "value": "n * 1234", "unit": "whole euros before tax"},
            {"part": "bars", "label": "", "bars": [{"value": "3"}, {"value": "4"}]},
            {"part": "bars", "label": "Below zero", "unit": "$", "bars": [{"label": "Loss", "value": "-n"}, {"label": long, "value": "n"}, {"label": "None", "value": "0"}, {"label": "Missing", "value": "1/0"}]},
            {"part": "button", "label": "Go", "prompt": "x"},
            {"part": "button", "label": "Write the page", "prompt": "x"},
            {"part": "button", "label": format!("{long} and everything after it, in detail"), "prompt": "x"},
            {"part": "text", "text": "."},
            {"part": "button", "label": "Alone", "prompt": "x"},
        ]}))
    }

    fn every_kind() -> Vec<Widget> {
        let untitled = |mut w: Widget| {
            w.title.clear();
            w
        };
        let only = |v: serde_json::Value| Widget { title: String::new(), ..read(json!({"parts": [v]})) };
        vec![
            widget::sample_pricing(),
            widget::sample_launch(),
            widget::sample_every_part(),
            worst(),
            untitled(widget::sample_every_part()),
            Widget { title: "Only a title".into(), ..Widget::default() },
            Widget::default(),
            only(json!({"part": "text", "text": "Words"})),
            only(json!({"part": "slider", "id": "a", "max": 9})),
            only(json!({"part": "switch", "id": "a"})),
            only(json!({"part": "choice", "id": "a", "options": ["One"]})),
            only(json!({"part": "checklist", "items": ["One"]})),
            only(json!({"part": "number", "value": "1"})),
            only(json!({"part": "bars", "bars": [{"value": "1"}]})),
            only(json!({"part": "button", "label": "Go", "prompt": "x"})),
        ]
    }

    /// Selection, dragging and the space around a card all go by the height that's worked out.
    #[test]
    fn a_widget_is_as_tall_as_it_says_and_nothing_leaves_it() {
        for width in [120.0, 200.0, 213.0, 240.0, 296.0, 333.5, 480.0, 640.0, 800.0] {
            for w in every_kind() {
                let title = w.title.clone();
                let said = height(&w, width);
                let rt = showing(vec![(w, width)], false, 1.0);
                let [x, y, drawn_w, drawn] = place(&rt, "widget-1");
                assert!((drawn - said).abs() <= 0.5, "“{title}” at {width}: {drawn} drawn, {said} said");
                assert!((drawn_w - width).abs() <= 0.5);
                for e in rt.elements().iter().filter(|e| e.path.contains("widget-1/")) {
                    let [a, b, c, d] = e.rect;
                    assert!(
                        a >= x - 0.5 && b >= y - 0.5 && a + c <= x + drawn_w + 0.5 && b + d <= y + drawn + 0.5,
                        "“{title}” at {width}: {} at {:?} leaves it",
                        e.path,
                        e.rect
                    );
                }
            }
        }
    }

    #[test]
    fn a_number_stays_in_one_piece() {
        for said in ["$1", "–", "1,234,567", "12.5%", "3 hours", "Wii", "$49/mo"] {
            for font in [TYPE.number, TYPE.result] {
                assert_eq!(tall(said, font, wide(said, font)), LINE, "{said}");
            }
        }
        for inner in [96.0, 176.0, 256.0, 776.0] {
            for number in ["-$1,000", "$146,160", "148,073,830"] {
                let said = format!("{number} euros a year before tax");
                let [_, end] = split("Everything it comes to", &said, TYPE.result, inner);
                assert_eq!(tall(number, TYPE.result, end), LINE, "{number} in {end} of {inner}");
                let bars = [Bar { label: "Everything it comes to".into(), value: "1".into() }];
                let [name, track, end] = columns(&bars, &[number.to_owned()], inner);
                assert!(name >= LEAST && track >= 3.0 * GUTTER, "{name} and {track} of {inner}");
                if inner > 96.0 {
                    assert_eq!(tall(number, TYPE.number, end), LINE, "{number} in {end} of {inner}");
                }
            }
        }
    }

    #[test]
    fn a_choice_takes_the_room_it_has() {
        let options = |all: &[&str]| all.iter().map(|o| (*o).to_owned()).collect::<Vec<_>>();
        let short = options(&["Solo", "Team"]);
        assert!(matches!(offer("Plan", &short, 260.0), Offer::Beside(_)));
        assert_eq!(offer("Plan", &short, 120.0), Offer::Under);
        assert_eq!(offer("", &short, 260.0), Offer::Under);
        assert_eq!(offer("Plan", &short, 40.0), Offer::List);
        assert_eq!(offer("Plan", &options(&["1", "2", "3", "4", "5"]), 700.0), Offer::List);
        assert_eq!(offer("To", &options(&["mara@example.com", "Nobody"]), 700.0), Offer::List);
    }

    #[test]
    fn a_slider_drags_at_any_size_and_moves_nothing_else() {
        for scale in [0.4, 1.0, 2.0] {
            let w = read(
                json!({"title": "T", "parts": [{"part": "slider", "id": "n", "label": "N", "min": 0, "max": 100, "value": 50}]}),
            );
            let mut rt = showing(vec![(w, 240.0)], false, scale);
            let (x, y) = rt.find("widget-1-0").unwrap();
            // The knob's middle travels the track less its own width.
            let travel = (inner(240.0) - 18.0) * scale;
            rt.pointer_down(x, y);
            rt.pointer_move(x + travel * 0.25, y + 3.0);
            rt.frame(0.0);
            assert_eq!(widget(&rt).value("n"), Some(75.0), "at {scale}: the knob stays under the pointer");
            rt.pointer_move(x + 4_000.0, y + 400.0);
            rt.frame(0.0);
            assert_eq!(widget(&rt).value("n"), Some(100.0));
            rt.pointer_move(x - travel * 0.5, y);
            rt.pointer_up(x - travel * 0.5, y);
            rt.frame(0.0);
            assert_eq!(widget(&rt).value("n"), Some(0.0));
            assert_eq!(DRAGGED.get(), 0, "at {scale}: neither the card nor the page moved");
            // A press on the track goes there.
            rt.pointer_down(x + travel * 0.4, y);
            rt.pointer_up(x + travel * 0.4, y);
            rt.frame(0.0);
            assert_eq!(widget(&rt).value("n"), Some(90.0));
            // Escape puts back what it was.
            rt.pointer_down(x + travel * 0.4, y);
            rt.pointer_move(x, y);
            rt.frame(0.0);
            assert_eq!(widget(&rt).value("n"), Some(50.0));
            press(&mut rt, Key::Escape);
            rt.pointer_up(x, y);
            rt.frame(0.0);
            assert_eq!(widget(&rt).value("n"), Some(90.0));
            assert!(rt.state.boards.is_empty(), "no Undo step for any of it");
        }
        // The page itself still does.
        let mut rt = showing(vec![(widget::sample_launch(), 240.0)], false, 1.0);
        rt.pointer_down(5.0, 5.0);
        rt.pointer_move(50.0, 50.0);
        rt.pointer_up(50.0, 50.0);
        rt.frame(0.0);
        assert!(DRAGGED.get() > 0);
    }

    /// The board itself, zoomed in with the card selected: its own drags and keys are all there.
    #[test]
    fn on_the_board_a_control_is_used_and_the_rest_of_the_card_drags_it() {
        fn board(s: &Molly, cx: &mut Cx<Molly>) -> El {
            theme::with_appearance(s, || {
                crate::streamer::begin(s, cx);
                super::super::view::build(s, &theme::kit(false, true), false, cx.window_size(), false)
            })
        }
        let mut s = crate::tests::hermetic();
        s.new_board.open = true;
        s.new_board.view = Some(View { scale: 1.5, x: 140.0, y: 240.0 });
        s.new_board.add(Kind::Widget(widget::sample_pricing()), [0.0, 0.0, 280.0, 100.0], Author::Agent).unwrap();
        s.new_board.tidy();
        let mut rt = Runtime::new(s, board, (1000.0, 900.0), Env::new(false, 2.0));
        rt.set_system_reduced_motion(true);
        for _ in 0..4 {
            rt.frame(0.1);
        }
        let stands = |rt: &Runtime<Molly>| {
            let ui = &rt.state.boards[&None];
            let v = ui.view();
            (rt.state.new_board.cards[0].rect(), [v.scale, v.x, v.y].map(|n| n.round()), ui.history.can(false))
        };
        let drag = |rt: &mut Runtime<Molly>, (x, y): (f32, f32), by: [f32; 2]| {
            rt.pointer_move(x, y);
            rt.pointer_down(x, y);
            for i in 1..=4 {
                rt.pointer_move(x + by[0] * i as f32 / 4.0, y + by[1] * i as f32 / 4.0);
                rt.frame(0.02);
            }
            rt.pointer_up(x + by[0], y + by[1]);
            rt.frame(0.02);
        };
        rt.update(|s, _| {
            s.boards.entry(None).or_default().selected.insert(1);
        });
        rt.frame(0.02);
        let before = stands(&rt);
        let at = rt.find("widget-1-0").unwrap();
        drag(&mut rt, at, [120.0, 40.0]);
        let price = widget(&rt).value("price").unwrap();
        assert!(price > 52.0, "{price}");
        for key in [Key::End, Key::Right, Key::Up] {
            press(&mut rt, key);
        }
        assert_eq!(widget(&rt).value("price"), Some(99.0));
        assert_eq!(stands(&rt), before, "the card and the page stay where they are, and there's nothing to undo");
        click(&mut rt, "widget-1-2");
        press(&mut rt, Key::Text(" ".into()));
        press(&mut rt, Key::Text(" ".into()));
        assert_eq!(
            (widget(&rt).value("yearly"), rt.state.boards[&None].space),
            (Some(1.0), false),
            "Space is the switch's, not the page's hand"
        );
        assert_eq!(stands(&rt), before);
        // The title is a handle, and Undo puts the card back without what was set on it.
        let [x, y, ..] = place(&rt, "widget-1");
        drag(&mut rt, (x + 60.0, y + 24.0), [90.0, 0.0]);
        assert!((stands(&rt).0[0] - before.0[0] - 60.0).abs() <= 8.0, "{:?}", stands(&rt));
        rt.update(|s, _| {
            s.step_board(None, false);
        });
        assert_eq!(
            (stands(&rt).0, widget(&rt).value("price"), widget(&rt).value("yearly")),
            (before.0, Some(99.0), Some(1.0))
        );
    }

    #[test]
    fn a_slider_answers_the_keyboard_and_a_screen_reader() {
        let w = read(
            json!({"parts": [{"part": "slider", "id": "n", "label": "Price", "min": 5, "max": 99, "step": 10, "value": 45, "unit": "$"}]}),
        );
        let mut rt = showing(vec![(w, 240.0)], false, 1.0);
        rt.update(|_, tx| tx.focus("widget-1-0", true));
        rt.frame(0.0);
        for (key, want) in [
            (Key::Right, 55.0),
            (Key::Up, 65.0),
            (Key::Left, 55.0),
            (Key::Down, 45.0),
            (Key::End, 99.0),
            (Key::Right, 99.0),
            (Key::Left, 95.0),
            (Key::Home, 5.0),
            (Key::Left, 5.0),
            (Key::PageUp, 99.0),
            (Key::PageDown, 5.0),
        ] {
            press(&mut rt, key.clone());
            assert_eq!(widget(&rt).value("n"), Some(want), "after {key:?}");
        }
        let tree = rt.accessibility_json().to_string();
        assert!(tree.contains("Price") && tree.contains("$5"), "{tree}");
    }

    #[test]
    fn every_control_answers_a_press_and_a_key() {
        let mut rt = showing(vec![(widget::sample_every_part(), 320.0)], false, 1.0);
        let value = |rt: &Runtime<Molly>, id: &str| widget(rt).value(id).unwrap();
        assert_eq!(
            ["nights", "stay", "travel", "dinners", "packed"].map(|id| value(&rt, id)),
            [4.0, 1.0, 0.0, 1.0, 1.0]
        );
        // The whole of a switch's row is the switch.
        click(&mut rt, "widget-1-4");
        assert_eq!(value(&rt, "dinners"), 0.0);
        press(&mut rt, Key::Text(" ".into()));
        assert_eq!(value(&rt, "dinners"), 1.0);
        click(&mut rt, "widget-1-2-2");
        assert_eq!(value(&rt, "stay"), 2.0);
        click(&mut rt, "widget-1-3-1");
        assert_eq!(value(&rt, "travel"), 1.0);
        press(&mut rt, Key::Down);
        press(&mut rt, Key::Text(" ".into()));
        assert_eq!(value(&rt, "travel"), 2.0, "the arrows go through a list of choices");
        click(&mut rt, "widget-1-5-2");
        assert_eq!((value(&rt, "packed"), widget(&rt).ticked("packed", 2)), (2.0, true));
        click(&mut rt, "widget-1-5-0");
        assert_eq!((value(&rt, "packed"), widget(&rt).ticked("packed", 0)), (1.0, false));
        assert_eq!(widget(&rt).plain().lines().last().unwrap(), "By part: Stay €760, Food €280, Travel €180");
        assert!(rt.state.boards.is_empty(), "no Undo step for any of it");

        rt.update(|s, _| s.composer = rune::TextEdit::new(String::new()));
        click(&mut rt, "widget-1-8");
        assert_eq!(
            rt.state.composer.text, "Plan 4 nights in Lisbon, staying in a Hotel.",
            "as things are when it's pressed"
        );
    }

    #[test]
    fn two_widgets_never_share_a_name_and_every_control_has_one() {
        let mut rt = showing(
            vec![(widget::sample_every_part(), 260.0), (widget::sample_every_part(), 260.0), (worst(), 300.0)],
            false,
            1.0,
        );
        let mut seen = BTreeSet::new();
        for e in rt.elements() {
            if let Some(key) = e.key.filter(|k| k.starts_with("widget-") && !k.starts_with("widget-choice")) {
                assert!(seen.insert(key.clone()), "{key} twice");
            }
            if e.focusable && e.path.contains("widget-") {
                assert!(e.label.as_deref().is_some_and(|l| !l.trim().is_empty()), "{} has no name", e.path);
                assert!(
                    ["slider", "switch", "radio", "checkbox", "button"].contains(&e.role),
                    "{} is a {}",
                    e.path,
                    e.role
                );
                assert!(e.rect[3] >= 24.0, "{} is {:?}", e.path, e.rect);
            }
        }
        click(&mut rt, "widget-2-4");
        let on = |rt: &Runtime<Molly>, i: usize| matches!(&rt.state.new_board.cards[i].kind, Kind::Widget(w) if w.value("dinners") == Some(1.0));
        assert_eq!((on(&rt, 0), on(&rt, 1)), (true, false), "only the one that was pressed");
    }

    #[test]
    fn a_press_on_a_card_thats_gone_does_nothing() {
        let mut s = crate::tests::hermetic();
        change(&mut s, None, 7, |w| w.set("a", 1.0));
        change(&mut s, Some(99), 1, |w| w.set("a", 1.0));
        s.new_board.add(Kind::note("Hi"), [0.0, 0.0, 240.0, 40.0], Author::You).unwrap();
        let before = s.new_board.clone();
        change(&mut s, None, 1, |w| w.set("a", 1.0));
        assert_eq!(s.new_board, before);
    }

    /// With `MOLLY_SNAP_DIR` set, saves what the samples look like there.
    #[test]
    fn pictures() {
        let Ok(dir) = std::env::var("MOLLY_SNAP_DIR") else { return };
        for (name, all) in [
            (
                "samples",
                vec![
                    (widget::sample_pricing(), 280.0),
                    (widget::sample_launch(), 280.0),
                    (widget::sample_every_part(), 320.0),
                ],
            ),
            (
                "narrow",
                vec![
                    (widget::sample_pricing(), 120.0),
                    (widget::sample_pricing(), 160.0),
                    (widget::sample_every_part(), 120.0),
                    (widget::sample_every_part(), 200.0),
                ],
            ),
            ("worst", vec![(worst(), 200.0), (worst(), 320.0), (worst(), 560.0)]),
        ] {
            for dark in [false, true] {
                let mut rt = showing(all.clone(), dark, 1.0);
                rt.update(|_, tx| tx.focus("widget-1-0", true));
                if let Some((x, y)) = rt.find("widget-2-0-3") {
                    rt.pointer_move(x, y);
                }
                for _ in 0..30 {
                    rt.frame(1.0 / 60.0);
                }
                let tallest = (1..=all.len()).map(|i| place(&rt, &format!("widget-{i}"))[3]).fold(0.0, f32::max);
                rt.set_viewport((rt.viewport().0, tallest + 48.0), 2.0);
                rt.frame(0.0);
                let px = rt.capture_subtree_pixels("page").expect("the page draws");
                let (width, height, rgba) = px.to_rgba().expect("it has pixels");
                let png =
                    rune::FramePixels { width, height, scale: 2.0, rgba: rgba.into() }.to_png().expect("it encodes");
                std::fs::write(
                    std::path::Path::new(&dir)
                        .join(format!("widgets-{name}-{}.png", if dark { "dark" } else { "light" })),
                    png,
                )
                .unwrap();
            }
        }
    }
}
