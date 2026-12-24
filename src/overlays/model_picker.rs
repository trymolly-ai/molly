//! The model picker: every ready agent's models in one list, and nothing else until it's asked
//! for. Scrolling brings out a rail of providers on one side. Resting on a model, or moving to
//! it with the arrow keys, brings out a card on the other, with what that model is and how it
//! will run. Setting something there picks the model too, so the card always says what the next
//! message gets.

use std::cell::{Cell, RefCell};
use std::collections::BTreeMap;
use std::rc::Rc;
use std::time::Duration;

use rune::{
    Drag, El, Key, Live, Phase, ScrollSpec, Side, Spring, SpringPair, Transition, Tx, WakeKey, col, el, icon, row, text,
};
use rune_kit::{Kit, Placement, ScrollBar, ScrollBarStyle, TextInput, popover};

use super::composer_menus::{agent_options, manage_providers, one_speed, surface};
use super::dialogs::quiet_labeled;
use crate::agent::models::{ModelOption, context_limits, display_parts, short_name};
use crate::agent::provider_name;
use crate::reasoning::Reasoning;
use crate::segmented::{self, SegOption};
use crate::shell::{RESIZE_STEP, RESIZE_TARGET, resize_handle};
use crate::state::{ComposerMenuKind, Molly, Overlay, SettingsSection};
use crate::{icons, streamer, theme};

/// Between the cards, and from the window's edges.
const GAP: f32 = theme::GUTTER;
/// From the model button to the list: past the box the button sits in.
const DROP: f32 = 14.0;
const LIST_W: f32 = 320.0;
const LIST_MIN_W: f32 = 288.0;
const CARD_W: f32 = 264.0;
const RAIL_ITEM: f32 = 36.0;
const RAIL_PAD: f32 = 4.0;
const RAIL_W: f32 = RAIL_ITEM + 2.0 * RAIL_PAD;
/// From one mark to the next.
const RAIL_STEP: f32 = RAIL_ITEM + theme::ITEM_GAP;
/// The search row, above the list.
const HEAD: f32 = theme::GUTTER + theme::PICKER_ROW_H + 4.0;
const PAD: f32 = 4.0;
const HEADING: f32 = 28.0;
const ROW: f32 = theme::PICKER_ROW_H;
/// The model list's scroll bar strip: a 4 point bar with 4 points clear on both sides.
const LIST_BAR: f32 = 12.0;
/// Half a row shows at the end, so a long list reads as one.
const LIST_H: f32 = HEADING + 9.5 * ROW;
const LIST_MIN_H: f32 = HEADING + 2.5 * ROW;
const RECENT: usize = 4;
/// How much of the trigger the list stays over.
const OVERLAP: f32 = 24.0;

/// How long the pointer rests on a model before its card shows.
const REST: Duration = Duration::from_millis(45);
/// How long a model waits while the pointer is on its way across it to the card.
const CROSSING: Duration = Duration::from_millis(120);
const CLOCK: WakeKey = WakeKey::new(0x6d6f_6c6c_7970_6963);
/// A card coming out from behind the list, and going back.
const OUT: Spring = Spring::new(0.34, 0.16);
const BACK: Spring = Spring::new(0.2, 0.0);

/// A model by its agent and id.
type Pick = (&'static str, String);

/// A row by the model on it. Agents' models come and go while the menu is open, and the highlight
/// has to stay on the same one: Return picks it.
#[derive(Clone, Debug, PartialEq)]
pub struct Spot {
    /// It's the model's row in a group on top.
    top: bool,
    pick: Pick,
}

/// The open picker.
pub struct Picker {
    /// The highlighted model's card is out.
    card: bool,
    /// The list has been scrolled, so the rail is out.
    rail: bool,
    /// The reasoning level the pointer is on.
    peek: Option<usize>,
    /// Kept for as long as it's open, so nothing moves under the pointer.
    pinned: Vec<Pick>,
    recent: Vec<Pick>,
    aim: Aim,
    /// A model the pointer is crossing, and when to look at it again.
    waiting: Option<(Spot, f64)>,
    /// How far down the list is, and was when a model was last looked at.
    down: Rc<Cell<f32>>,
    looked: f32,
    /// The list's height before a search shortened it.
    tall: Cell<f32>,
    /// The model under the pointer, and whether the list moved under it: the keys did that, or
    /// models that arrived.
    under: Option<Spot>,
    keys: bool,
    /// The first model found, for these words. It's lit without having been moved to.
    first: RefCell<Option<(String, Spot)>>,
    /// Stands for the models listed, and the key of the lit row.
    listed: Option<u64>,
    lit_row: RefCell<Option<String>>,
    /// Where the button is, in a window this big. Something picked in the card changes its
    /// width and its neighbour's, so from then on the menu stays where it was.
    anchor: Cell<Option<([f32; 4], (f32, f32))>>,
    held: Cell<bool>,
    /// The account whose models are listed, by number, for an agent with several. Until one is
    /// asked for it's the one in use.
    viewing: BTreeMap<&'static str, usize>,
    /// Where the list is on its way to after a press on the rail.
    going: Rc<Cell<Option<f32>>>,
    /// Where the rail's highlight is, and how lit each of its marks is.
    at: Live<[f32; 2]>,
    lit: RefCell<Vec<Live<f32>>>,
    /// The marks those two are about.
    marks: RefCell<Vec<(Stop, Option<usize>)>>,
}

impl Default for Picker {
    fn default() -> Self {
        Picker {
            card: false,
            rail: false,
            peek: None,
            pinned: Vec::new(),
            recent: Vec::new(),
            aim: Aim::default(),
            waiting: None,
            down: Rc::default(),
            looked: 0.0,
            tall: Cell::new(0.0),
            under: None,
            keys: false,
            first: RefCell::default(),
            listed: None,
            lit_row: RefCell::default(),
            anchor: Cell::new(None),
            held: Cell::new(false),
            viewing: BTreeMap::new(),
            going: Rc::default(),
            at: Live::new([0.0; 2]),
            lit: RefCell::default(),
            marks: RefCell::default(),
        }
    }
}

impl Picker {
    /// The list has moved since the last look.
    fn scrolled(&mut self) -> bool {
        std::mem::replace(&mut self.looked, self.down.get()) != self.down.get()
    }

    fn wait(&mut self, spot: Spot, tx: &mut Tx) {
        self.waiting = Some((spot, tx.clock() + CROSSING.as_secs_f64()));
        tx.wake_after_key(CLOCK, CROSSING);
    }

    /// Marks that come or go leave the rail's highlight on the one it's on. The list tells where
    /// that is only once they have been drawn.
    fn keep_marks(&self, all: &[Mark]) {
        let mut lit = self.lit.borrow_mut();
        while lit.len() < all.len() {
            lit.push(Live::new(0.0));
        }
        let now: Vec<_> = all.iter().map(|m| (m.stop, m.account)).collect();
        let was = self.marks.replace(now.clone());
        if was.is_empty() || was == now {
            return;
        }
        let shown: Vec<f32> = lit.iter().map(Live::get).collect();
        for (mark, live) in now.iter().zip(lit.iter()) {
            live.snap(was.iter().position(|w| w == mark).map_or(0.0, |i| shown[i]));
        }
        let on = was.get((self.at.get()[1] / RAIL_STEP).round() as usize);
        if let Some(i) = on.and_then(|on| now.iter().position(|mark| mark == on)) {
            self.at.snap([0.0, i as f32 * RAIL_STEP]);
        }
    }
}

/// Which way the pointer has been going.
#[derive(Clone, Copy, Default)]
struct Aim {
    from: [f32; 2],
    by: [f32; 2],
    time: f64,
}

impl Aim {
    fn moved(&mut self, to: [f32; 2], time: f64) {
        // Older steps count for less, and a pause forgets them.
        let keep = if time - self.time > 0.1 { 0.0 } else { 0.7 };
        self.by = [0, 1].map(|i| self.by[i] * keep + to[i] - self.from[i]);
        (self.from, self.time) = (to, time);
    }

    /// It's moving towards `side`, more across than up or down.
    fn towards(&self, side: Side, now: f64) -> bool {
        let across = if side == Side::Left { -self.by[0] } else { self.by[0] };
        now - self.time < 0.09 && across > 2.0 && across > self.by[1].abs() * 0.6
    }
}

impl Molly {
    /// Opens or closes the model menu. `card` starts with the current model's card out.
    pub fn toggle_model_menu(&mut self, card: bool) {
        self.toggle_overlay(Overlay::ComposerMenu(ComposerMenuKind::Model));
        if self.overlay.is_none() {
            return;
        }
        self.model_search.clear();
        self.model_cursor = None;
        let mut picker = Picker { card, ..Picker::default() };
        let models = self.picker_models();
        let listed = |provider: &str, id: &str| {
            models.iter().find(|m| m.provider == provider && m.id == id && !m.auto).map(|m| (m.provider, m.id.clone()))
        };
        picker.pinned = self
            .settings
            .pinned_models
            .iter()
            .filter_map(|key| key.split_once(':'))
            .filter_map(|(p, id)| listed(p, id))
            .collect();
        // The current model, then what the latest chats ran.
        let mut chats: Vec<_> = self.threads.iter().filter(|t| !t.provider.is_empty()).collect();
        chats.sort_by_key(|t| std::cmp::Reverse(t.updated_at));
        let now = models.iter().find(|m| !m.auto && self.is_composer_model(m)).map(|m| (m.provider, m.id.clone()));
        let ran = chats.iter().filter_map(|t| listed(&t.provider, t.ran_model.as_ref().or(t.model.as_ref())?));
        // A model reads the same whichever source it came from, so it's listed once.
        let name = |(provider, id): &Pick| {
            models
                .iter()
                .find(|m| m.provider == *provider && m.id == *id)
                .map(|m| (m.provider, display_parts(short_name(m.provider, &m.name)).0.to_lowercase()))
        };
        for pick in now.into_iter().chain(ran) {
            if picker.recent.len() == RECENT {
                break;
            }
            if !picker.recent.iter().chain(&picker.pinned).any(|known| name(known) == name(&pick)) {
                picker.recent.push(pick);
            }
        }
        let any = !models.is_empty();
        self.picker = picker;
        if any {
            self.pending_focus = Some("model-search");
        }
    }

    /// Shows a model the pointer was crossing, or that scrolled under it, once it has stopped there.
    pub fn tick_model_picker(&mut self, tx: &mut Tx) -> bool {
        self.hold_lit_row(tx);
        let Some((_, due)) = self.picker.waiting else { return false };
        if tx.clock() + 0.001 < due {
            return false;
        }
        let Some((spot, _)) = self.picker.waiting.take() else { return false };
        if self.picker.scrolled() {
            self.picker.wait(spot, tx);
            return false;
        }
        self.model_cursor = Some(spot);
        self.picker.peek = None;
        tx.animated();
        true
    }

    /// Models that arrive above the lit one leave it where it is on screen.
    fn hold_lit_row(&mut self, tx: &mut Tx) {
        use std::hash::{Hash, Hasher};
        if self.overlay != Some(Overlay::ComposerMenu(ComposerMenuKind::Model)) {
            return;
        }
        let mut h = std::collections::hash_map::DefaultHasher::new();
        for m in self.picker_models() {
            (m.provider, &m.id, self.agent_signed_out(m.provider)).hash(&mut h);
        }
        let listed = h.finish();
        if self.picker.listed.replace(listed).is_none_or(|was| was == listed) {
            return;
        }
        // The rows moved, not the pointer: it lights nothing until it does.
        self.picker.keys = true;
        if let Some(row) = self.picker.lit_row.get_mut() {
            tx.keep_on_screen(row.clone());
        }
    }

    /// The account whose models are listed under an agent.
    fn viewed_account(&self, provider: &str) -> Option<usize> {
        let asked = self.picker.viewing.get(provider).filter(|n| **n <= self.accounts_of(provider).len() + 1);
        self.composer_number(provider).map(|now| asked.copied().unwrap_or(now))
    }

    /// Whether the next message runs `m` as that account.
    fn runs(&self, m: &ModelOption, account: Option<usize>) -> bool {
        self.is_composer_model(m) && account == self.composer_number(m.provider)
    }

    fn pick_model(&mut self, (provider, id): &Pick, account: Option<usize>) {
        let account = account.and_then(|n| self.numbered_account(provider, n)).map(|a| a.id.clone());
        self.choose_account_model(provider, account, id);
    }

    fn use_model(&mut self, m: &ModelOption, account: Option<usize>) {
        self.picker.held.set(true);
        if !self.runs(m, account) {
            self.pick_model(&(m.provider, m.id.clone()), account);
        }
    }

    fn use_model_at(&mut self, m: &ModelOption, account: Option<usize>, level: &str) {
        self.use_model(m, account);
        let agent = self.reasoning().filter(|r| r.levels.iter().any(|l| l.value == level)).and_then(|r| r.agent);
        self.pick_reasoning(agent.as_ref(), level);
    }
}

/// A model, however many sources of one agent offer it.
struct Entry<'a> {
    name: &'a str,
    from: Vec<(Option<&'a str>, &'a ModelOption)>,
}

impl<'a> Entry<'a> {
    fn has(&self, (provider, id): &Pick) -> bool {
        self.from.iter().any(|(_, m)| m.provider == *provider && m.id == *id)
    }

    /// The one a press picks: the one in use, else the one the highlight came to, else the one
    /// from the source in use, else the first.
    fn chosen(&self, s: &Molly, lit: Option<&Spot>) -> &'a ModelOption {
        let now = s.composer_model().filter(|m| m.provider == self.from[0].1.provider);
        let source = now.and_then(|m| display_parts(short_name(m.provider, &m.name)).1);
        self.from
            .iter()
            .find(|(_, m)| s.is_composer_model(m))
            .or_else(|| {
                self.from.iter().find(|(_, m)| lit.is_some_and(|lit| (m.provider, &m.id) == (lit.pick.0, &lit.pick.1)))
            })
            .or_else(|| self.from.iter().find(|(from, _)| source.is_some() && *from == source))
            .unwrap_or(&self.from[0])
            .1
    }

    /// Its sources, each once, with the model each gives.
    fn sources(&self, chosen: &ModelOption) -> Vec<(&'a str, &'a ModelOption)> {
        let mut out: Vec<(&str, &ModelOption)> = Vec::new();
        for (source, m) in &self.from {
            let Some(source) = *source else { continue };
            match out.iter_mut().find(|(name, _)| *name == source) {
                Some(known) => {
                    if m.id == chosen.id {
                        known.1 = m
                    }
                }
                None => out.push((source, m)),
            }
        }
        out
    }
}

/// An agent's models from one source, or the ones it has whatever the source.
struct Section<'a> {
    provider: &'static str,
    source: Option<&'a str>,
    entries: Vec<Entry<'a>>,
}

/// The list, in the order agents have in Settings and models have in each agent.
fn sections<'a>(models: &[&'a ModelOption]) -> Vec<Section<'a>> {
    let mut providers: Vec<&'static str> = Vec::new();
    for m in models {
        if !providers.contains(&m.provider) {
            providers.push(m.provider);
        }
    }
    providers.sort_by_key(|p| crate::agent::PROVIDERS.iter().position(|spec| spec.id == *p).unwrap_or(usize::MAX));
    let mut out = Vec::new();
    for provider in providers {
        let mut entries: Vec<Entry<'a>> = Vec::new();
        for m in models.iter().filter(|m| m.provider == provider && !m.auto) {
            // Under its agent's heading, "OpenCode / Muse Ember" is just "Muse Ember".
            let (name, source) = display_parts(short_name(provider, &m.name));
            match entries.iter_mut().find(|e| e.name.eq_ignore_ascii_case(name)) {
                Some(e) => e.from.push((source, m)),
                None => entries.push(Entry { name, from: vec![(source, m)] }),
            }
        }
        let first = out.len();
        out.push(Section { provider, source: None, entries: Vec::new() });
        for entry in entries {
            let source = entry.from[0].0.filter(|s| entry.from.iter().all(|(from, _)| *from == Some(*s)));
            match out[first..].iter_mut().find(|section| section.source == source) {
                Some(section) => section.entries.push(entry),
                None => out.push(Section { provider, source, entries: vec![entry] }),
            }
        }
        // An agent whose models all name a source has none of its own.
        if out[first].entries.is_empty() && out.len() > first + 1 {
            out.remove(first);
        }
    }
    out
}

/// Every word typed is somewhere in the agent, the source or the name.
fn found(words: &str, provider: &str, m: &ModelOption) -> bool {
    let whole = format!("{} {} {}", provider_name(provider), m.name, m.id).to_lowercase();
    words.split_whitespace().all(|word| whole.contains(word))
}

/// Where the cards go around the model button.
#[derive(Clone, Copy, Debug, PartialEq)]
struct Place {
    left: f32,
    width: f32,
    /// The side the card comes out on; `None` puts what it says under the list.
    card: Option<Side>,
    rail: Option<Side>,
}

/// The list hangs from the button's right end, which holds still while the model's name changes.
/// The card goes right of it and the rail left, or the other way round where the window ends too
/// soon. The rail is the first to go, unless `accounts` can only be told apart there: then what
/// the card says goes under the list instead.
fn place(window: f32, x: f32, button: f32, rail: bool, accounts: bool) -> Place {
    use Side::{Left, Right};
    let over = OVERLAP.min(button);
    let fit = |width: f32, card: Option<Side>, rail: Option<Side>, attached: bool| {
        let taken = |side| {
            if card == Some(side) {
                CARD_W + GAP
            } else if rail == Some(side) {
                RAIL_W + GAP
            } else {
                0.0
            }
        };
        let (mut lo, mut hi) = (GAP + taken(Left), window - GAP - taken(Right) - width);
        if attached {
            (lo, hi) = (lo.max(x + over - width), hi.min(x + button - over));
        }
        (lo <= hi).then(|| Place { left: (x + button - width).clamp(lo, hi), width, card, rail })
    };
    let both = [(Some(Right), Some(Left)), (Some(Left), Some(Right))];
    let around: Vec<(Option<Side>, Option<Side>)> = match (rail, accounts) {
        (true, true) => both.into_iter().chain([(None, Some(Left)), (None, Some(Right))]).collect(),
        (true, false) => both.into_iter().chain([(Some(Right), None), (Some(Left), None)]).collect(),
        (false, _) => vec![(Some(Right), None), (Some(Left), None)],
    };
    for width in [LIST_W, LIST_MIN_W] {
        if let Some(place) = around.iter().find_map(|(card, rail)| fit(width, *card, *rail, true)) {
            return place;
        }
    }
    let last = if rail && accounts { (None, Some(Left)) } else { (Some(Right), None) };
    if let Some(place) = fit(LIST_MIN_W, last.0, last.1, false) {
        return place;
    }
    let width = LIST_W.min((window - 2.0 * GAP).max(0.0));
    Place { left: (x + button - width).clamp(GAP, (window - GAP - width).max(GAP)), width, card: None, rail: None }
}

/// Where the rail's highlight is with the list `y` down: 1.5 is halfway from its second stop to
/// its third. It moves on while a heading pushes the one before it out.
fn stop_at(starts: &[f32], y: f32, max: f32) -> f32 {
    let last = starts.len().saturating_sub(1);
    // The list ends before its last stops reach the top, so those share its last stretch.
    let step = HEADING.min(max.max(0.0) / starts.len().max(1) as f32).max(1.0);
    starts
        .iter()
        .enumerate()
        .skip(1)
        .map(|(i, start)| {
            let start = start.min(max - (last - i) as f32 * step);
            let t = ((y - start + step) / step).clamp(0.0, 1.0);
            t * t * (3.0 - 2.0 * t)
        })
        .sum()
}

/// A stop on the rail: the agent, or one of the groups on top.
#[derive(Clone, Copy, PartialEq)]
enum Stop {
    Pinned,
    Recent,
    Agent(&'static str),
}

impl Stop {
    fn name(self) -> &'static str {
        match self {
            Stop::Pinned => "Pinned",
            Stop::Recent => "Recent",
            Stop::Agent(id) => provider_name(id),
        }
    }

    fn key(self) -> String {
        match self {
            Stop::Pinned => "model-jump-pinned".into(),
            Stop::Recent => "model-jump-recent".into(),
            Stop::Agent(id) => format!("model-provider-{id}"),
        }
    }

    fn mark(self, account: Option<usize>, size: f32, ink: rune::Color, k: &Kit, mc: &theme::MollyColors) -> El {
        match self {
            Stop::Pinned => icon(&icons::PIN, size).color(ink).a11y_hidden(),
            Stop::Recent => icon(&icons::CLOCK, size).color(ink).a11y_hidden(),
            Stop::Agent(id) => crate::shell::account_mark(id, account, size, ink, k, mc),
        }
    }

    /// Its marks on the rail: one, or one for each account of an agent with several.
    fn accounts(self, s: &Molly) -> Vec<Option<usize>> {
        match self {
            Stop::Agent(id) if !s.accounts_of(id).is_empty() => (1..=s.accounts_of(id).len() + 1).map(Some).collect(),
            _ => vec![None],
        }
    }
}

/// A mark on the rail, and where in the list a press on it goes.
struct Mark {
    stop: Stop,
    account: Option<usize>,
    y: f32,
    first: Option<Spot>,
}

/// The rail's marks, and which of them each stop lights: under an agent with several accounts,
/// the one whose models are listed.
fn marks(s: &Molly, built: &List, sections: &[Section]) -> (Vec<Mark>, Vec<usize>) {
    let (mut all, mut lights) = (Vec::new(), Vec::new());
    for &(stop, y, row) in &built.stops {
        // An agent signed out of one account has models once another of its marks is pressed.
        let first = match stop {
            Stop::Agent(id) => sections
                .iter()
                .filter(|section| section.provider == id)
                .find_map(|section| section.entries.first())
                .map(|e| Spot { top: false, pick: (id, e.chosen(s, None).id.clone()) }),
            _ => built.choices.get(row).map(|c| c.spot.clone()),
        };
        let viewed = match stop {
            Stop::Agent(id) => s.viewed_account(id),
            _ => None,
        };
        for account in stop.accounts(s) {
            if account == viewed {
                lights.push(all.len());
            }
            all.push(Mark { stop, account, y, first: first.clone() });
        }
    }
    (all, lights)
}

/// A row that can be picked.
struct Choice<'a> {
    key: String,
    spot: Spot,
    entry: &'a Entry<'a>,
    model: &'a ModelOption,
    account: Option<usize>,
}

struct Look<'a> {
    s: &'a Molly,
    k: &'a Kit,
    mc: &'a theme::MollyColors,
    side: Option<Side>,
    /// The row that was moved to. Without one it's the first there is while searching, and
    /// otherwise the model in use.
    cursor: Option<Spot>,
    searching: bool,
}

/// The list as it's put together: its rows, and where each stop on the rail starts.
struct List<'a> {
    body: El,
    choices: Vec<Choice<'a>>,
    stops: Vec<(Stop, f32, usize)>,
    height: f32,
    lit: Option<usize>,
}

impl<'a> List<'a> {
    fn stop(&mut self, stop: Stop) {
        if self.stops.last().is_none_or(|(last, ..)| *last != stop) {
            self.stops.push((stop, self.height, self.choices.len()));
        }
    }

    /// A heading and what's under it. The heading stays in view until the next one pushes it out.
    fn group(&mut self, key: String, heading: El, under: El, under_h: f32, mc: &theme::MollyColors) {
        let gap = if self.height == 0.0 { 0.0 } else { theme::GUTTER };
        self.height += gap + HEADING + under_h;
        let body = std::mem::replace(&mut self.body, el());
        self.body =
            body.child(col().key(key).w_full().mt(gap).child(heading.sticky_top(0.0).fill(mc.popover_bg)).child(under));
    }

    fn row(&mut self, choice: Choice<'a>, look: &Look) -> El {
        let (s, m) = (look.s, choice.model);
        let lit = match &look.cursor {
            // One name can be pinned from two sources, and each has a row there.
            Some(at) if at.top => *at == choice.spot,
            Some(at) => !choice.spot.top && choice.entry.has(&at.pick),
            None if look.searching => self.choices.is_empty(),
            None => s.runs(m, choice.account),
        };
        if lit && self.lit.is_none() {
            self.lit = Some(self.choices.len());
        }
        let row = model_row(
            &choice,
            lit && (look.cursor.is_some() || look.searching || !marked_above(s, m, choice.spot.top)),
            look,
        );
        self.choices.push(choice);
        row
    }
}

fn heading(stop: Stop, account: Option<(usize, &str)>, source: Option<&str>, k: &Kit, mc: &theme::MollyColors) -> El {
    row()
        .w_full()
        .h(HEADING)
        .px(8.0)
        .gap(8.0)
        .center_y()
        .child(stop.mark(account.map(|(n, _)| n), theme::ICON_ROW, mc.text_muted, k, mc).shrink_by(0.0))
        .child(text(stop.name()).font(k.ty.small_medium).color(mc.text_muted).shrink_by(0.0))
        .children(account.map(|(n, name)| {
            if streamer::hides(name) {
                streamer::words(&format!("{}/{}/{n}", streamer::MENU, stop.key()), name, k.ty.small, mc.text_muted)
            } else {
                text(name.to_owned()).font(k.ty.small).color(mc.text_muted).truncate_middle().min_w(0.0).shrink()
            }
        }))
        .children(source.map(|source| {
            text(source.to_owned()).font(k.ty.small).color(mc.text_muted).truncate_fade().min_w(0.0).shrink()
        }))
}

/// One model: a single press picks it and closes the menu. The search field keeps the keyboard
/// and says which row is lit, so rows aren't Tab stops.
fn model_row(choice: &Choice, lit: bool, look: &Look) -> El {
    let Look { s, k, mc, side, .. } = *look;
    let Choice { ref key, ref spot, entry, model: m, account } = *choice;
    let (marked, active) = (spot.top, s.runs(m, account));
    let pick: Pick = (m.provider, m.id.clone());
    // One name can stand for several sources: the row in use says which one it is.
    let source =
        (active && entry.sources(m).len() > 1).then(|| display_parts(short_name(m.provider, &m.name)).1).flatten();
    let said =
        account.map(|n| format!(" ({})", streamer::account(s.account_name(m.provider, n), n))).unwrap_or_default();
    let mut item = row()
        .key(key.clone())
        .role("menuitemradio")
        .checked(active)
        .label(format!("{}{said} {}", provider_name(m.provider), short_name(m.provider, &m.name)))
        .w_full()
        .h(ROW - theme::ITEM_GAP)
        .my(theme::ITEM_GAP / 2.0)
        .px(8.0)
        .gap(8.0)
        .center_y()
        .radius(theme::RADIUS_ROW)
        .press(mc.press)
        .on_press(move |s: &mut Molly| {
            s.pick_model(&pick, account);
            s.close_composer_menu();
        })
        .child(if marked {
            crate::shell::account_mark(m.provider, account, theme::ICON_ROW, mc.text_muted, k, mc).shrink_by(0.0)
        } else {
            el().size(theme::ICON_ROW, 0.0).shrink_by(0.0)
        })
        .child(text(entry.name.to_owned()).font(k.ty.ui).color(mc.text).truncate_fade().grow(1.0).shrink().min_w(0.0))
        // Always there, so the check keeps its place when another account's models take these ones'.
        .child(
            text(source.unwrap_or_default().to_owned())
                .font(k.ty.small)
                .color(mc.text_muted)
                .truncate_middle()
                .max_w(96.0)
                .shrink_by(0.0),
        )
        .child(
            icon(&icons::CHECK, theme::ICON_ROW).color(if active { mc.text } else { mc.transparent }).shrink_by(0.0),
        );
    // One row is lit at a time: the pointer's own waits while the keys lead.
    item = if lit {
        item.fill(mc.selected)
    } else if s.picker.keys {
        item
    } else {
        item.hover(mc.hover)
    };
    let Some(side) = side else { return item };
    let spot = spot.clone();
    item.hover_delays(REST, Duration::ZERO).on_hover_change(move |s: &mut Molly, inside, tx| {
        let here = |at: Option<&Spot>| at == Some(&spot);
        let shown = s.picker.card && here(s.model_cursor.as_ref());
        if inside {
            s.picker.under = Some(spot.clone());
        } else if here(s.picker.under.as_ref()) {
            s.picker.under = None;
        }
        // The keys brought it here: the pointer didn't ask for it.
        if inside && s.picker.keys {
            return tx.live_only();
        }
        if !inside || shown {
            if here(s.picker.waiting.as_ref().map(|(at, _)| at)) || shown {
                s.picker.waiting = None;
            }
            return tx.live_only();
        }
        // On its way to the card the pointer crosses models it doesn't mean, and so does a list
        // that scrolls under it.
        if s.picker.scrolled() || s.picker.card && s.picker.aim.towards(side, tx.clock()) {
            s.picker.wait(spot.clone(), tx);
            return tx.live_only();
        }
        (s.model_cursor, s.picker.card, s.picker.peek, s.picker.waiting) = (Some(spot.clone()), true, None, None);
    })
}

/// The model already has a row in a group on top, which is the one that's lit to begin with.
fn marked_above(s: &Molly, m: &ModelOption, marked: bool) -> bool {
    !marked && s.picker.pinned.iter().chain(&s.picker.recent).any(|(p, id)| *p == m.provider && *id == m.id)
}

/// What an agent without models to list needs. ACP can ask to sign in inside a turn even without
/// a login command of its own.
fn provider_action(
    provider: &'static str,
    account: Option<usize>,
    signed_out: bool,
    k: &Kit,
    mc: &theme::MollyColors,
) -> El {
    let name = provider_name(provider);
    let terminal = signed_out && crate::pages::welcome::auth_commands(provider).is_some();
    let (note, action) = if terminal {
        ("Opens in Terminal".to_owned(), format!("Sign in to {name}"))
    } else if signed_out {
        ("Send a message to start".to_owned(), format!("Use {name}"))
    } else {
        ("Picks its own model".to_owned(), format!("Use {name}"))
    };
    row()
        .key(format!("model-empty-{provider}"))
        .w_full()
        .h(ROW)
        .pl(30.0)
        .pr(8.0)
        .gap(8.0)
        .center_y()
        .child(text(note).font(k.ty.ui).color(mc.text_muted).truncate_fade().grow(1.0).shrink().min_w(0.0))
        .child(
            quiet_labeled(format!("model-action-{provider}"), action, k, mc, move |s: &mut Molly| {
                s.close_composer_menu();
                if terminal {
                    s.sign_in_agent(provider);
                } else {
                    s.pick_model(&(provider, format!("{provider}:default")), account);
                }
            })
            .shrink_by(0.0),
        )
}

fn chip(
    key: String,
    label: &str,
    on: bool,
    k: &Kit,
    mc: &theme::MollyColors,
    pick: impl Fn(&mut Molly) + 'static,
) -> El {
    row()
        .key(key)
        .role("radio")
        .checked(on)
        .label(label)
        .focusable(true)
        .h(28.0)
        .px(theme::GUTTER)
        .center_y()
        .radius(theme::RADIUS_ROW)
        .fill(if on { mc.selected } else { mc.transparent })
        .hover(mc.hover)
        .press(mc.press)
        .on_press(pick)
        .child(
            text(label.to_owned())
                .font(k.ty.ui)
                .color(if on { mc.text } else { mc.text_muted })
                .truncate_middle()
                .max_w(144.0),
        )
}

fn list<'a>(s: &'a Molly, sections: &'a [Section<'a>], q: &str, limit: f32, look: &Look) -> List<'a> {
    let (k, mc) = (look.k, look.mc);
    // Models that arrive take their place at once: sliding, their names would cross the others'.
    let mut out = List {
        body: col().key("model-list").instant_changes().w_full().px(PAD).pb(PAD).pr(LIST_BAR),
        choices: Vec::new(),
        stops: Vec::new(),
        height: 0.0,
        lit: None,
    };
    // A list that shows whole is quicker to read than to have repeated on top.
    let whole: f32 = sections.iter().map(|section| HEADING + theme::GUTTER + section.entries.len() as f32 * ROW).sum();
    let short = whole <= limit;
    let groups = [(Stop::Pinned, &s.picker.pinned, false), (Stop::Recent, &s.picker.recent, short)];
    // Its group on top may have gone since: the model is still in the list.
    let topped = |at: &Spot| q.is_empty() && groups.iter().any(|(_, picks, skip)| !skip && picks.contains(&at.pick));
    let cursor = look.cursor.clone().map(|at| Spot { top: at.top && topped(&at), ..at });
    let look = &Look { cursor, ..*look };
    for (stop, picks, skip) in groups {
        if skip || !q.is_empty() {
            continue;
        }
        let mut rows = Vec::new();
        out.stop(stop);
        for (provider, id) in picks {
            let known = sections
                .iter()
                .filter(|section| section.provider == *provider)
                .flat_map(|section| &section.entries)
                .find_map(|e| e.from.iter().find(|(_, m)| m.id == *id).map(|(_, m)| (e, *m)));
            let Some((entry, m)) = known else { continue };
            let spot = Spot { top: true, pick: (provider, id.clone()) };
            let choice = Choice {
                key: format!("model-top-{}", s.model_row_id(m)),
                spot,
                entry,
                model: m,
                account: s.composer_number(provider),
            };
            rows.push(out.row(choice, look));
        }
        if rows.is_empty() {
            out.stops.pop();
            continue;
        }
        let h = rows.len() as f32 * ROW;
        out.group(
            format!("model-group-{}", stop.key()),
            heading(stop, None, None, k, mc),
            col().w_full().children(rows),
            h,
            mc,
        );
    }
    for section in sections {
        let provider = section.provider;
        let account = s.viewed_account(provider);
        // Only the account new chats use has been asked whether it's signed in.
        let signed_out =
            s.agent_signed_out(provider) && account == s.account_number(provider, s.active_account(provider));
        if !q.is_empty() && signed_out {
            continue;
        }
        let stop = Stop::Agent(provider);
        let entries: Vec<&Entry> = section
            .entries
            .iter()
            .filter(|e| q.is_empty() || e.from.iter().any(|(_, m)| found(q, provider, m)))
            .collect();
        if !q.is_empty() && entries.is_empty() {
            continue;
        }
        out.stop(stop);
        let (mut under, mut h) = (col().w_full(), 0.0);
        if provider == "pi" && entries.is_empty() {
            let note = if s.model_probes.contains_key(provider) {
                "Checking API models with Pi"
            } else if s.model_probe_failures.contains(provider) {
                "Couldn’t read Pi’s models. Check its program in Settings › Agents."
            } else {
                "Use /login in Pi or configure models.json, then open Settings › Agents to refresh API models."
            };
            under = under.child(text(note).font(k.ty.ui).color(mc.text_muted).wrap().pl(30.0).pr(8.0).py(4.0));
            h += 48.0;
        } else if signed_out || entries.is_empty() {
            under = under.child(provider_action(provider, account, signed_out, k, mc));
            h += ROW;
        } else {
            h += entries.len() as f32 * ROW;
            under = under.children(
                entries
                    .into_iter()
                    .map(|e| {
                        let key = format!("model-pick-{}", s.model_row_id(e.from[0].1));
                        let model = e.chosen(s, look.cursor.as_ref());
                        out.row(
                            Choice {
                                key,
                                spot: Spot { top: false, pick: (provider, model.id.clone()) },
                                entry: e,
                                model,
                                account,
                            },
                            look,
                        )
                    })
                    .collect::<Vec<_>>(),
            );
        }
        let key = format!("model-group-{provider}-{}", section.source.unwrap_or(""));
        out.group(
            key,
            heading(stop, account.map(|n| (n, s.account_name(provider, n))), section.source, k, mc),
            under,
            h,
            mc,
        );
    }
    out.height += PAD;
    if out.choices.is_empty() && !q.is_empty() {
        out.body = out.body.child(
            col()
                .w_full()
                .py(12.0)
                .center()
                .gap(8.0)
                .child(text("No matching models").font(k.ty.ui).color(mc.text_muted))
                .child(quiet_labeled("model-reset-filter", "Show all models", k, mc, reset_search)),
        );
    }
    out
}

fn reset_search(s: &mut Molly) {
    s.model_search.clear();
    s.model_cursor = None;
    s.picker.first.take();
    s.picker.card = false;
    s.pending_focus = Some("model-search");
}

/// A card that comes out from behind the list on `side`.
fn slides(e: El, side: Side, still: bool) -> El {
    if still {
        return e.transition(Transition::none());
    }
    let from = if side == Side::Left { 28.0 } else { -28.0 };
    e.transition(Transition {
        springs: SpringPair::new(OUT, BACK),
        ..Transition::offset(from, 0.0).combined(Transition::opacity())
    })
}

fn sheet(e: El, mc: &theme::MollyColors) -> El {
    e.radius(theme::RADIUS_PANEL)
        .fill(mc.popover_bg)
        .border(1.0, mc.card_edge)
        .box_shadow(mc.elevation.modal_contact)
        .box_shadow(mc.elevation.modal_ambient)
}

/// The agents, each a jump to its models. An agent with several accounts has a numbered mark for
/// each, and a press lists the models as that one. The highlight follows the list as it scrolls.
fn rail(s: &Molly, all: &[Mark], side: Side, still: bool, k: &Kit, mc: &theme::MollyColors) -> El {
    let fill = |e: El| e.pin(Some(0.0), Some(0.0), Some(0.0), Some(0.0));
    let lit = s.picker.lit.borrow();
    let ease = if still { Spring::NONE } else { rune::tok::motion::SETTLE };
    let thumb = el()
        .key("model-rail-thumb")
        .absolute(RAIL_PAD, RAIL_PAD)
        .size(RAIL_ITEM, RAIL_ITEM)
        .radius(theme::RADIUS_ROW)
        .fill(mc.selected)
        .live_offset(s.picker.at.smooth(ease))
        .a11y_hidden();
    let items = all.iter().enumerate().map(|(i, &Mark { stop, account, y, ref first })| {
        let first = first.clone();
        let (key, name) = match (stop, account) {
            (Stop::Agent(id), Some(n)) => (
                if n == 1 { stop.key() } else { format!("model-account-{id}-{n}") },
                format!("{} · {}", stop.name(), streamer::account(s.account_name(id, n), n)),
            ),
            _ => (stop.key(), stop.name().to_owned()),
        };
        // Two marks, one over the other: the lit one shows as the highlight gets here.
        el().key(key)
            .role("button")
            .label(format!("Show {name}"))
            .help(name)
            .help_side(side)
            .focusable(true)
            .size(RAIL_ITEM, RAIL_ITEM)
            .shrink_by(0.0)
            .radius(theme::RADIUS_ROW)
            .hover(mc.hover)
            .press(mc.press)
            .on_press_tx(move |s: &mut Molly, tx| {
                (s.model_cursor, s.picker.card, s.picker.waiting) = (first.clone(), false, None);
                if let (Stop::Agent(id), Some(n)) = (stop, account) {
                    s.picker.viewing.insert(id, n);
                }
                s.picker.going.set(Some(y));
                tx.scroll_to_with("models", 0.0, y, ease);
                tx.focus("model-search", false);
            })
            .child(fill(row_center(stop.mark(account, theme::ICON_TOOL, mc.text_muted, k, mc))))
            .child(
                fill(row_center(stop.mark(account, theme::ICON_TOOL, mc.text, k, mc)))
                    .live_opacity(lit[i].smooth(ease)),
            )
    });
    sheet(col().key("model-providers").instant_changes(), mc)
        .role("toolbar")
        .label("Agents")
        .focus_group()
        .w(RAIL_W)
        .min_h(0.0)
        .shrink()
        .child(
            col()
                .w_full()
                .min_h(0.0)
                .shrink()
                .child(col().w_full().padding(RAIL_PAD).gap(theme::ITEM_GAP).child(thumb).children(items))
                .scroll(ScrollSpec::default())
                .clip_rounded(theme::RADIUS_PANEL - 1.0),
        )
}

fn row_center(child: El) -> El {
    row().center().child(child)
}

/// A line of the card that turns something on or off.
fn switch_row(
    key: &'static str,
    label: &'static str,
    about: &'static str,
    on: bool,
    k: &Kit,
    mc: &theme::MollyColors,
    flip: impl Fn(&mut Molly) + 'static,
) -> El {
    row()
        .key(key)
        .role("switch")
        .checked(on)
        .label(label)
        .help(about)
        .focusable(true)
        .w_full()
        .h(ROW)
        .px(8.0)
        .gap(8.0)
        .center_y()
        .radius(theme::RADIUS_ROW)
        .hover(mc.hover)
        .press(mc.press)
        .on_press(flip)
        .child(text(label).font(k.ty.ui).color(mc.text).grow(1.0))
        .child(crate::pages::settings::switch_track(key, on, k, mc))
}

/// A setting's name with what it's on now.
fn setting_line(name: &'static str, value: El, k: &Kit, mc: &theme::MollyColors) -> El {
    row()
        .instant_changes()
        .w_full()
        .h(20.0)
        .gap(12.0)
        .center_y()
        .child(text(name).font(k.ty.ui).color(mc.text_muted).grow(1.0))
        .child(value.shrink_by(0.0))
}

/// The model's levels, each as its blocks: the fuller, the harder it thinks. The line above
/// names the one in use, or the one the pointer is on.
fn reasoning(
    s: &Molly,
    m: &ModelOption,
    account: Option<usize>,
    r: &Reasoning,
    k: &Kit,
    mc: &theme::MollyColors,
) -> El {
    let at = r.levels.iter().position(|l| r.is_current(l));
    let peek = s.picker.peek.filter(|i| Some(*i) != at).and_then(|i| r.levels.get(i));
    let said = text(peek.map_or_else(|| r.current_name(), |l| l.name.clone())).font(k.ty.ui).color(if peek.is_some() {
        mc.text_muted
    } else {
        mc.text
    });
    let inset = theme::RADIUS_TRACK - theme::RADIUS_ROW;
    let h = 32.0 - 2.0 * inset;
    let mut track = row()
        .key("model-reasoning")
        .role("radiogroup")
        .label("Reasoning")
        .focus_group()
        .w_full()
        .h(32.0)
        .padding(inset)
        .equal_columns(r.levels.len())
        .center_y()
        .radius(theme::RADIUS_TRACK)
        .fill(mc.hover);
    if let Some(at) = at {
        track = track.child(
            el().key("model-reasoning-thumb")
                .grid_cell(at)
                .h(h)
                .radius(theme::RADIUS_ROW)
                .fill(mc.segment_thumb)
                .border(1.0, mc.card_edge)
                .motion(k.motion.control)
                .a11y_hidden(),
        );
    }
    for (i, level) in r.levels.iter().enumerate() {
        let on = Some(i) == at;
        let (model, value) = (m.clone(), level.value.clone());
        let mut cell = row()
            .key(format!("model-level-{}", level.value))
            .role("radio")
            .label(level.name.clone())
            .checked(on)
            .focusable(true)
            .focus_selected(on)
            .focus_ring(2.0, 0.0, k.c.border_focus)
            .grid_cell(i)
            .h(h)
            .center()
            .radius(theme::RADIUS_ROW)
            .motion(Spring::NONE)
            .on_hover_change(move |s: &mut Molly, inside, tx| {
                let peek = if inside { Some(i) } else { s.picker.peek.filter(|at| *at != i) };
                if s.picker.peek == peek {
                    return tx.live_only();
                }
                s.picker.peek = peek;
            })
            .on_press(move |s: &mut Molly| s.use_model_at(&model, account, &value))
            .child(crate::effort_glyph::effort_glyph(
                r.glyph(&level.value),
                theme::ICON_ROW,
                if on || s.picker.peek == Some(i) { mc.text } else { mc.text_muted },
            ));
        if !level.description.is_empty() {
            cell = cell.help(level.description.clone());
        }
        if !on {
            cell = cell.hover(mc.hover).press(mc.press);
        }
        track = track.child(cell);
    }
    col().w_full().gap(4.0).child(setting_line("Reasoning", said, k, mc)).child(track)
}

/// How full a chat gets before its agent summarizes it. Only sizes the model can hold are
/// offered; a model with no choice just says its size.
fn context(s: &Molly, m: &ModelOption, account: Option<usize>, k: &Kit, mc: &theme::MollyColors) -> Option<El> {
    let max = m.context_max?;
    let sizes = context_limits(Some(max));
    let size = |words: String| text(words).font(k.ty.ui).color(mc.text);
    if sizes.is_empty() {
        return Some(setting_line("Context", size(crate::shell::short_count(max)), k, mc));
    }
    let limit = s.context_limit(m);
    let names: Vec<(String, String)> = std::iter::once(("context-limit-auto".to_owned(), "Auto".to_owned()))
        .chain(sizes.iter().map(|n| (format!("context-limit-{n}"), crate::shell::short_count(*n))))
        .collect();
    let options: Vec<SegOption> = names.iter().map(|(key, label)| SegOption { key, label }).collect();
    let picked = limit.and_then(|n| sizes.iter().position(|size| *size == n)).map_or(0, |i| i + 1);
    let effect = match limit {
        Some(n) => format!("Summarizes near {}", crate::shell::short_count(n)),
        None => format!("{} decides", provider_name(m.provider)),
    };
    let model = m.clone();
    let choices = segmented::build(
        "context-limit",
        "Context limit",
        &options,
        picked,
        32.0,
        None,
        k,
        k.dark,
        move |s: &mut Molly, i| {
            s.use_model(&model, account);
            s.set_model_context_limit(&model, i.checked_sub(1).map(|i| sizes[i]));
        },
    );
    Some(
        col()
            .key("context-limit-section")
            .w_full()
            .gap(4.0)
            .child(setting_line("Context limit", text(effect).font(k.ty.small).color(mc.text_muted), k, mc))
            .child(choices),
    )
}

/// Everything about one model: what it is, and how it will run.
fn details(s: &Molly, choice: &Choice, k: &Kit, mc: &theme::MollyColors) -> El {
    let Choice { entry, model: m, account, .. } = *choice;
    let source = display_parts(short_name(m.provider, &m.name)).1;
    let sources = entry.sources(m);
    let about = if !m.about.is_empty() {
        m.about.clone()
    } else {
        source.filter(|_| sources.len() < 2).map_or_else(
            || provider_name(m.provider).to_owned(),
            |source| format!("{} · {source}", provider_name(m.provider)),
        )
    };
    let pinned = s.settings.pinned_models.contains(&Molly::context_key(m));
    let pin = m.clone();
    let pin_label = if pinned { "Unpin model" } else { "Pin model" };
    let head = row()
        .w_full()
        .pl(12.0)
        .pr(theme::GUTTER)
        .gap(8.0)
        .items_start()
        .child(crate::shell::account_mark(m.provider, account, theme::ICON_TOOL, mc.text, k, mc).shrink_by(0.0).mt(6.0))
        .child(
            text(entry.name.to_owned())
                .font(k.ty.ui_medium)
                .color(mc.text)
                .wrap()
                .max_lines(2)
                .grow(1.0)
                .shrink()
                .min_w(0.0)
                .mt(5.0),
        )
        .child(
            row()
                .key("model-pin")
                .role("button")
                .label(pin_label)
                .help(pin_label)
                .focusable(true)
                .size(28.0, 28.0)
                .shrink_by(0.0)
                .center()
                .radius(theme::RADIUS_ROW)
                .fill(if pinned { mc.selected } else { mc.transparent })
                .hover(mc.hover)
                .press(mc.press)
                .on_press(move |s: &mut Molly| s.toggle_pinned_model(&pin))
                .child(icon(&icons::PIN, theme::ICON_ROW).color(if pinned { mc.text } else { mc.text_muted })),
        );

    let mut lines = col().w_full().px(12.0).gap(12.0);
    let mut any = false;
    let mut line = |e: Option<El>| {
        if let Some(e) = e {
            any = true;
            let so_far = std::mem::replace(&mut lines, el());
            lines = so_far.child(e);
        }
    };
    line(s.reasoning_for(m).map(|r| reasoning(s, m, account, &r, k, mc)));
    line(context(s, m, account, k, mc));
    if sources.len() > 1 {
        let chips = sources.iter().enumerate().map(|(n, (name, from))| {
            let from = (*from).clone();
            chip(format!("model-source-{n}"), name, from.id == m.id, k, mc, move |s: &mut Molly| {
                s.use_model(&from, account)
            })
        });
        line(Some(chips_line("Source", chips.collect(), k, mc)));
    }
    if !one_speed(m) {
        let picked = s.settings.codex_tiers.get(&m.id).filter(|id| m.tiers.iter().any(|t| t.id == **id));
        let chips = std::iter::once(None).chain(m.tiers.iter().map(Some)).map(|tier| {
            let (model, value) = (m.clone(), tier.map(|t| t.id.clone()));
            let on = value.as_ref() == picked;
            let chip = chip(
                format!("model-tier-{}", value.as_deref().unwrap_or("auto")),
                tier.map_or("Default", |t| &t.name),
                on,
                k,
                mc,
                move |s: &mut Molly| {
                    s.use_model(&model, account);
                    match &value {
                        Some(tier) => {
                            s.settings.codex_tiers.insert(model.id.clone(), tier.clone());
                        }
                        None => {
                            s.settings.codex_tiers.remove(&model.id);
                        }
                    }
                },
            );
            match tier.map(|t| t.description.clone()).filter(|d| !d.is_empty()) {
                Some(about) => chip.help(about),
                None => chip,
            }
        });
        line(Some(chips_line("Speed", chips.collect(), k, mc)));
    }

    let mut switches = Vec::new();
    let flips = |flip: fn(&mut Molly, &ModelOption)| {
        let m = m.clone();
        move |s: &mut Molly| {
            s.use_model(&m, account);
            flip(s, &m);
        }
    };
    if one_speed(m) && m.fast_tier.is_some() {
        switches.push(switch_row(
            "model-fast",
            "Fast",
            "Quicker replies that use more of your plan",
            s.service_tier(m) == m.fast_tier,
            k,
            mc,
            flips(|s, m| s.toggle_model_fast(m)),
        ));
    }
    if m.thinking_off {
        switches.push(switch_row(
            "model-thinking",
            "Thinking",
            "Reason before answering",
            s.thinking,
            k,
            mc,
            flips(|s, _| s.thinking = !s.thinking),
        ));
    }
    if m.ultracode {
        switches.push(switch_row(
            "model-ultracode",
            "Ultracode",
            "Several agents work on each task, for much more of your plan",
            s.ultracode,
            k,
            mc,
            flips(|s, _| s.ultracode = !s.ultracode),
        ));
    }
    let switched = !switches.is_empty();
    // An agent that picks its own model, and doesn't say which, still has settings: each of its
    // models shows them, since the chat's own has no row.
    let unsaid = s.composer_agent() == Some(m.provider)
        && s.composer_model()
            .is_none_or(|now| now.auto && !s.models.iter().any(|o| o.provider == now.provider && o.provider_default));
    let own = (unsaid || s.runs(m, account)).then(|| agent_options(s, k, mc)).flatten();
    // Another model's lines take these ones' place at once: only the card's height moves.
    let mut body = col()
        .key(format!("model-about-{}", s.model_row_id(m)))
        .transition(Transition::none())
        .w_full()
        .pt(theme::GUTTER)
        .pb(if switched { PAD } else { 12.0 })
        .child(head)
        .child(text(about).font(k.ty.small).color(mc.text_muted).wrap().max_lines(3).mx(12.0));
    if any {
        body = body.child(lines.pt(12.0));
    }
    if switched {
        body = body.child(col().key("model-options").w_full().px(PAD).pt(theme::GUTTER).children(switches));
    }
    body.children(own)
}

/// A setting with a few named choices, on its name's line.
fn chips_line(name: &'static str, chips: Vec<El>, k: &Kit, mc: &theme::MollyColors) -> El {
    row()
        .w_full()
        .gap(12.0)
        .items_start()
        .child(row().h(28.0).center_y().shrink_by(0.0).child(text(name).font(k.ty.ui).color(mc.text_muted)))
        .child(
            row()
                .grow(1.0)
                .shrink()
                .min_w(0.0)
                .flex_wrap()
                .justify_end()
                .gap(4.0)
                .role("radiogroup")
                .label(name)
                .focus_group()
                .children(chips),
        )
}

fn search<'a>(
    s: &Molly,
    choices: &[Choice<'a>],
    index: Option<usize>,
    side: Option<Side>,
    k: &Kit,
    mc: &theme::MollyColors,
) -> El {
    // Where the arrow that points at the card lands in it.
    let first = index.map(|i| choices[i].model).map(|m| match s.reasoning_for(m) {
        Some(r) => format!("model-level-{}", r.levels.iter().find(|l| r.is_current(l)).unwrap_or(&r.levels[0]).value),
        None => "model-pin".to_owned(),
    });
    let searching = !s.model_search.text.is_empty();
    let rows: Rc<Vec<(Spot, String, Option<usize>)>> =
        Rc::new(choices.iter().map(|c| (c.spot.clone(), c.key.clone(), c.account)).collect());
    let navigation = rows.clone();
    let mut field = TextInput::new(&s.model_search)
        .plain()
        .leading_icon(&icons::SEARCH)
        .leading_icon_size(14.0)
        .height(theme::PICKER_ROW_H)
        .width(None)
        .label("Search models")
        .placeholder("Search models")
        .active_descendant(index.and_then(|i| rows.get(i)).map(|(_, key, _)| key.clone()))
        .on_edit(|s: &mut Molly| &mut s.model_search)
        .on_change(|s: &mut Molly, tx| {
            (s.model_cursor, s.picker.card, s.picker.waiting, s.picker.keys) = (None, false, None, true);
            tx.scroll_to_instant("models", 0.0, 0.0);
        })
        .on_key(move |s: &mut Molly, ev: &rune::KeyEvent, tx| {
            if ev.mods != rune::Mods::default() {
                return false;
            }
            let into = match side {
                Some(Side::Left) => ev.key == Key::Left,
                Some(_) => ev.key == Key::Right,
                None => false,
            };
            if let (true, false, Some(first)) = (into, searching, &first) {
                (s.model_cursor, s.picker.card) = (index.map(|i| navigation[i].0.clone()), true);
                tx.focus(first.clone(), true);
                return true;
            }
            if !matches!(ev.key, Key::Up | Key::Down) {
                return false;
            }
            let Some(i) = crate::navigation::adjacent(index, navigation.len(), ev.key == Key::Down) else {
                return false;
            };
            (s.model_cursor, s.picker.card, s.picker.peek, s.picker.waiting) =
                (Some(navigation[i].0.clone()), side.is_some(), None, None);
            s.picker.keys = true;
            // Its heading stays over the list's top, so a row there has to clear it.
            tx.scroll_into_view(navigation[i].1.clone());
            true
        })
        .on_submit(move |s: &mut Molly, _| {
            if let Some((spot, _, account)) = index.and_then(|i| rows.get(i)) {
                s.pick_model(&spot.pick, *account);
                s.close_composer_menu();
            }
        });
    if !s.model_search.text.is_empty() {
        field = field.trailing(crate::shell::clear_field("model-search", "Clear search", k, |s, _| reset_search(s)));
    }
    row()
        .w_full()
        .h(HEAD)
        .px(8.0)
        .pt(8.0)
        .pb(4.0)
        .gap(4.0)
        .center_y()
        .shrink_by(0.0)
        .child(
            field
                .build(k)
                .key("model-search")
                .grow(1.0)
                .min_w(0.0)
                .shrink()
                .radius(theme::RADIUS_ROW)
                .fill(mc.hover)
                .focus_visible_within_ring(1.0, -1.0, k.c.border_focus)
                .focus_within_ring_except("model-search-clear-button"),
        )
        .child(
            row()
                .key("model-manage-providers")
                .role("button")
                .label("Manage agents")
                .help("Manage agents")
                .focusable(true)
                .size(28.0, 28.0)
                .shrink_by(0.0)
                .center()
                .radius(theme::RADIUS_ROW)
                .hover(mc.hover)
                .press(mc.press)
                .on_press(|s: &mut Molly| s.open_settings(SettingsSection::Providers))
                .child(icon(&icons::PLUG, theme::ICON_TOOL).color(mc.text_muted)),
        )
}

/// Drags the list taller or shorter from its far edge.
fn height_handle(s: &Molly, down: bool, shown: f32, room: f32, k: &Kit, mc: &theme::MollyColors) -> El {
    let key = "model-height";
    let sign = if down { 1.0 } else { -1.0 };
    let set = move |s: &mut Molly, h: f32| s.model_list_height = Some(h.clamp(LIST_MIN_H, room.max(LIST_MIN_H)));
    let inset = -RESIZE_TARGET / 2.0;
    resize_handle(key, "Resize model list", false, theme::RADIUS_PANEL, s.resizing.as_deref() == Some(key), k, mc)
        .help("Drag to resize. Double-click to reset.")
        .pin(Some(0.0), (!down).then_some(inset), Some(0.0), down.then_some(inset))
        .h(RESIZE_TARGET)
        .on_drag(move |s: &mut Molly, d: &mut Drag, tx: &mut Tx| match d.phase {
            Phase::Down => {
                d.set_data_xy([s.model_list_height.unwrap_or(LIST_H), shown]);
                s.resizing = Some(key.into());
            }
            Phase::Move => {
                tx.instant();
                set(s, d.data_xy()[1] + sign * d.dy);
            }
            Phase::Up => {
                s.resizing = None;
                if d.cancelled() {
                    s.model_list_height = Some(d.data_xy()[0]);
                }
            }
        })
        .on_step(move |s: &mut Molly, steps: i32, _| set(s, shown + sign * steps as f32 * RESIZE_STEP))
        .on_step_limit(move |s: &mut Molly, end: bool, _| set(s, if end == down { room } else { LIST_MIN_H }))
        .on_double_press(|s: &mut Molly| s.model_list_height = None)
}

/// Whether `y` is on the line of the button the menu opens from. The menu and its cards keep `DROP`
/// away from it, above or below.
pub(super) fn level_with_button(s: &Molly, y: f32) -> bool {
    s.picker.anchor.get().is_some_and(|([_, top, _, tall], _)| (top..=top + tall).contains(&y))
}

pub(super) fn build(s: &Molly, k: &Kit, mc: &theme::MollyColors, cx: &rune::Cx<Molly>) -> Vec<El> {
    let still = k.motion.control == Spring::NONE;
    let (window, height) = cx.window_size();
    let size = (window, height);
    let held = s.picker.anchor.get().filter(|(_, was)| s.picker.held.get() && *was == size);
    let anchor = held.or_else(|| cx.window_layout("composer-model").map(|at| (at, size)));
    s.picker.held.set(held.is_some());
    s.picker.anchor.set(anchor);
    let [x, y, button, h] = anchor.map_or([0.0, height, 0.0, 0.0], |(at, _)| at);
    let below = height - y - h - DROP - GAP;
    // It opens on the side with room for a whole list, down if both have it. Going by the models
    // there are would move it from one side to the other as they arrive.
    let down = below >= HEAD + LIST_H || below >= y - DROP - GAP;

    // Every agent's models are listed: picking another agent's model continues the chat there.
    let models = s.picker_models();
    let sections = sections(&models);
    let mut agents: Vec<&str> = sections.iter().map(|section| section.provider).collect();
    agents.dedup();
    let several = agents.iter().any(|id| !s.accounts_of(id).is_empty());
    let at = place(window, x, button, agents.len() > 1 || several, several);
    // The window's own buttons are drawn over everything.
    let lights = crate::window_buttons::reach(s.window_buttons.zoom()) + theme::GUTTER;
    let ceiling = |left: f32| if s.shows_window_buttons() && left < lights { theme::PANE_HEADER_H } else { GAP };
    let room = if down { below } else { (y - DROP - ceiling(at.left)).max(0.0) };
    let q = s.model_search.text.trim().to_lowercase();
    let searching = !q.is_empty();
    let first = s.picker.first.borrow().as_ref().filter(|(words, _)| *words == q).map(|(_, spot)| spot.clone());
    let cursor = s.model_cursor.clone().or(first.filter(|_| searching));
    let mut look = Look { s, k, mc, side: at.card, cursor, searching };

    let edge = |e: El| {
        if down {
            e.absolute(at.left, y + h + DROP)
        } else {
            e.absolute(at.left, ceiling(at.left)).h(room).justify_end()
        }
    };
    // It arrives as every other menu does. What stands beside it comes out from behind it after.
    let arrives = |e: El| {
        if still {
            e.transition(Transition::none())
        } else {
            popover::arrives(e, if down { Placement::BottomStart } else { Placement::TopStart })
        }
    };
    let mut root = el()
        .key("model-picker")
        .pin(Some(0.0), Some(0.0), Some(0.0), Some(0.0))
        .modal(true, Molly::close_composer_menu)
        .transition(Transition { insertion: rune::Effect::IDENTITY, ..Transition::opacity() })
        .transition_motion(rune::Anim::INSTANT, rune::Curve::tween(0.06, rune::Easing::EASE_OUT))
        .child(
            el().key("model-picker-outside")
                .pin(Some(0.0), Some(0.0), Some(0.0), Some(0.0))
                .a11y_hidden()
                .on_press(|s: &mut Molly| s.close_composer_menu()),
        );
    if models.is_empty() {
        let words = col()
            .w_full()
            .px(12.0)
            .py(12.0)
            .gap(4.0)
            .child(text("No agent is ready").font(k.ty.ui_medium).color(mc.text))
            .child(
                text("Install one or turn one on in Settings › Agents to pick a model.")
                    .font(k.ty.small)
                    .color(mc.text_muted)
                    .wrap(),
            );
        let panel = surface("popover-model", at.width, mc, col().w_full().child(words).child(manage_providers(k, mc)));
        return vec![root.child(arrives(edge(col().w(at.width))).child(panel.instant_entrances()))];
    }

    let limit = s.model_list_height.unwrap_or(LIST_H).min((room - HEAD).max(0.0));
    let mut built = list(s, &sections, &q, limit, &look);
    // Its model isn't there any more. What was typed for lights no other in its place, since
    // Return may be on its way down.
    if look.cursor.is_some() && built.lit.is_none() && !searching {
        look.cursor = None;
        built = list(s, &sections, &q, limit, &look);
    }
    let index = built.lit;
    *s.picker.lit_row.borrow_mut() = index.map(|i| built.choices[i].key.clone());
    if searching && look.cursor.is_none() {
        *s.picker.first.borrow_mut() = index.map(|i| (q.clone(), built.choices[i].spot.clone()));
    }
    let shown = index.map(|i| &built.choices[i]);

    // Under the list, the card's lines take the room a few models would, while that leaves one.
    let half = (room - HEAD) * 0.5;
    let under = (at.card.is_none() && half >= HEADING + ROW).then_some(shown).flatten();
    let most = if under.is_some() { half } else { (room - HEAD).max(0.0) };
    let limit = limit.min(most);
    let list_h = built.height.min(limit);
    let starts: Vec<f32> = built.stops.iter().map(|(_, y, _)| *y).collect();
    let (all, lights) = marks(s, &built, &sections);
    s.picker.keep_marks(&all);
    let (follow, went, going, lit) =
        (s.picker.at.clone(), s.picker.down.clone(), s.picker.going.clone(), s.picker.lit.borrow().clone());
    // A list that shows whole can't be scrolled to a stop: its highlight is on the lit row's.
    let rests = built.stops.iter().rposition(|(_, _, row)| index.is_some_and(|i| i >= *row)).unwrap_or(0) as f32;
    let whole = built.height <= list_h + 0.5;
    if !searching {
        s.picker.tall.set(list_h);
    }
    // Opening upwards, a shorter list would drop the field away from what's being typed.
    let least = if searching && !down { s.picker.tall.get().min(limit) } else { 0.0 };
    let seen = el().absolute(0.0, 0.0).size(8.0, 24.0).a11y_hidden().on_visible(move |s: &mut Molly, on, tx| {
        if on || s.picker.rail || searching {
            return tx.live_only();
        }
        s.picker.rail = true;
        tx.animated();
    });
    let scroller = col()
        .key("models")
        .w_full()
        .min_h(least)
        .max_h(limit)
        .shrink_by(if under.is_some() { 0.0 } else { 1.0 })
        .child(built.body.child(seen))
        .scroll(ScrollSpec::default())
        .scroll_edge_fade(20.0)
        .scroll_margin(HEADING)
        .scroll_anchor()
        // Before the bar, which wraps the viewport.
        .on_scroll_offset(move |pos| {
            let y = pos.offset[1];
            let moved = went.replace(y) != y;
            let at = if pos.max[1] < 1.0 { rests } else { stop_at(&starts, y, pos.max[1]) };
            // The highlight is held to the list as it scrolls, and eases there after a press.
            let ease = going.get().is_some() || !moved;
            if going.get().is_some_and(|to| (to.min(pos.max[1]) - y).abs() < 0.5) {
                going.set(None);
            }
            let Some(last) = lights.len().checked_sub(1) else { return };
            let before = at.floor();
            let (from, to) = (lights[(before as usize).min(last)], lights[(at.ceil() as usize).min(last)]);
            // Partway to a mark further along would be on another account's: it goes there in one.
            let (at, ease) = if to > from + 1 { (at.round(), true) } else { (at, ease) };
            let place = [0.0, (from as f32 + (to - from) as f32 * (at - before)) * RAIL_STEP];
            if follow.get() != place {
                if ease {
                    follow.set(place);
                } else {
                    follow.snap(place);
                }
            }
            for (i, mark) in lit.iter().enumerate() {
                let on = lights
                    .iter()
                    .position(|light| *light == i)
                    .map_or(0.0, |stop| (1.0 - (at - stop as f32).abs()).max(0.0));
                if mark.get() != on {
                    if ease {
                        mark.set(on);
                    } else {
                        mark.snap(on);
                    }
                }
            }
        })
        .scroll_bar_styled(
            ScrollBarStyle::native(mc.resize_hover, mc.resize_active)
                .webkit_parts(LIST_BAR, 4.0, 4.0)
                .inside()
                .always_visible(),
        )
        .on_pointer_move_local(|s: &mut Molly, p, tx| {
            s.picker.aim.moved([p.window_x, p.window_y], tx.clock());
            if std::mem::take(&mut s.picker.keys)
                && let Some(under) = s.picker.under.clone()
            {
                s.picker.wait(under, tx);
            }
            tx.live_only();
        });
    let mut content =
        col().w_full().min_h(0.0).shrink().child(search(s, &built.choices, index, at.card, k, mc)).child(scroller);
    if let Some(choice) = under {
        content = content.child(
            col()
                .key("model-card")
                .instant_entrances()
                .w_full()
                .min_h(0.0)
                .shrink()
                .border_sides([1.0, 0.0, 0.0, 0.0], mc.card_edge)
                .child(details(s, choice, k, mc))
                .scroll(ScrollSpec::default())
                .scroll_edge_fade(20.0),
        );
    }
    let panel = surface("popover-model", at.width, mc, content).label("Models").max_h(room).child(height_handle(
        s,
        down,
        list_h,
        (room - HEAD).min(built.height),
        k,
        mc,
    ));

    // The cards beside the list share its top edge, and come out from behind it.
    let top = if down { y + h + DROP } else { cx.layout_with("popover-model", |r| r[1]).unwrap_or(GAP) };
    let beside =
        |side: Side, width: f32| if side == Side::Right { at.left + at.width + GAP } else { at.left - GAP - width };
    // A list too short to scroll would never bring out an agent's other accounts.
    if let Some(side) = at.rail.filter(|_| (s.picker.rail || several && whole) && !searching && all.len() > 1) {
        let left = beside(side, RAIL_W);
        let top = top.max(ceiling(left));
        let tall = if down { height - GAP - top } else { y - DROP - top };
        root = root.child(
            slides(col().key("model-rail").absolute(left, top).max_h(tall), side, still)
                .child(rail(s, &all, side, still, k, mc)),
        );
    }
    if let (Some(side), Some(choice)) = (at.card.filter(|_| s.picker.card), shown) {
        // A card taller than what's left under the list's top moves up instead of being cut.
        let (left, end) = (beside(side, CARD_W), if down { height - GAP } else { y - DROP });
        let start = ceiling(left);
        let card = sheet(col().key("model-card"), mc)
            .role("group")
            .label(choice.entry.name.to_owned())
            .instant_entrances()
            .w_full()
            .min_h(0.0)
            .shrink()
            .child(
                col()
                    .w_full()
                    .min_h(0.0)
                    .shrink()
                    .child(details(s, choice, k, mc))
                    .scroll(ScrollSpec::default())
                    .scroll_edge_fade(20.0)
                    .clip_rounded(theme::RADIUS_PANEL - 1.0),
            );
        root = root.child(
            slides(
                col().key("model-card-place").absolute(left, start).size(CARD_W, (end - start).max(0.0)),
                side,
                still,
            )
            .child(el().h((top - start).max(0.0)).min_h(0.0).shrink_by(1000.0))
            .child(card),
        );
    }
    vec![root.child(arrives(edge(col().key("model-list-place").w(at.width))).child(panel.instant_entrances()))]
}

#[cfg(test)]
mod tests {
    use super::*;

    fn model(provider: &'static str, id: &str, name: &str) -> ModelOption {
        ModelOption { id: id.into(), name: name.into(), provider, ..Default::default() }
    }

    #[test]
    fn one_model_from_several_sources_is_one_row() {
        let all = [
            model("codex", "main/a", "main / 6.2 Astra"),
            model("codex", "p7/a", "p7 / 6.2 Astra"),
            model("codex", "main/b", "main / 6 Luna"),
            model("codex", "p7/b", "p7 / 6 Luna"),
        ];
        let out = sections(&all.iter().collect::<Vec<_>>());
        assert_eq!(out.len(), 1);
        assert_eq!(
            (out[0].source, out[0].entries.iter().map(|e| e.name).collect::<Vec<_>>()),
            (None, vec!["6.2 Astra", "6 Luna"])
        );
        assert_eq!(out[0].entries[0].sources(&all[1]).iter().map(|(s, _)| *s).collect::<Vec<_>>(), ["main", "p7"]);
    }

    #[test]
    fn an_agents_sources_with_models_of_their_own_are_sections() {
        let all = [
            model("opencode", "n/k", "Nebius / Kimi K3"),
            model("opencode", "o/m", "OpenCode / Muse Ember"),
            model("opencode", "n/g", "Nebius / GLM 5"),
            model("claude", "opus", "Opus 5.5"),
        ];
        let out = sections(&all.iter().collect::<Vec<_>>());
        let shape: Vec<_> = out.iter().map(|s| (s.provider, s.source, s.entries.len())).collect();
        assert_eq!(shape, [("claude", None, 1), ("opencode", None, 1), ("opencode", Some("Nebius"), 2)]);
    }

    #[test]
    fn the_cards_stay_in_the_window_and_off_each_other() {
        for window in (320..2000).step_by(20).map(|w| w as f32) {
            for x in (0..=10).map(|n| n as f32 / 10.0 * (window - 120.0)) {
                for (rail, accounts) in [(true, true), (true, false), (false, false)] {
                    let p = place(window, x, 110.0, rail, accounts);
                    assert!(!accounts || window < 380.0 || p.rail.is_some(), "{window} {x}: {p:?}");
                    let (mut lo, mut hi) = (p.left, p.left + p.width);
                    for (side, width) in [(p.card, CARD_W), (p.rail, RAIL_W)] {
                        match side {
                            Some(Side::Left) => lo -= GAP + width,
                            Some(_) => hi += GAP + width,
                            None => {}
                        }
                    }
                    assert!(lo >= GAP - 0.01 && hi <= window - GAP + 0.01, "{window} {x}: {p:?}");
                    assert!(p.card.is_none() || p.card != p.rail, "{p:?}");
                }
            }
        }
    }

    #[test]
    fn the_rail_reaches_every_stop_by_the_end_of_the_list() {
        let starts = [0.0, 132.0, 640.0, 2300.0, 2360.0];
        assert_eq!(stop_at(&starts, 0.0, 2100.0), 0.0);
        assert_eq!(stop_at(&starts, 300.0, 2100.0), 1.0);
        assert_eq!(stop_at(&starts, 2100.0, 2100.0), 4.0);
        let path: Vec<f32> = (0..=2100).map(|y| stop_at(&starts, y as f32, 2100.0)).collect();
        assert!(path.windows(2).all(|w| w[0] <= w[1]));
    }

    /// Claude Code's models with Opus in use and the menu open, before any of Codex's are known.
    fn opened() -> rune::Runtime<Molly> {
        let mut s = crate::tests::hermetic();
        crate::pages::model_scenes::many(&mut s);
        s.models.retain(|m| m.provider == "claude" || m.provider == "antigravity");
        s.models.sort_by_key(|m| m.provider == "antigravity");
        let mut rt = rune::Runtime::new(s, crate::shell::view, (1240.0, 780.0), rune::Env::new(false, 1.0));
        settle(&mut rt);
        rt
    }

    /// Long enough for a pointer to rest. `poll` runs as it does in the app.
    fn settle(rt: &mut rune::Runtime<Molly>) {
        for _ in 0..20 {
            rt.update(|s, tx| {
                s.tick_model_picker(tx);
                if let Some(key) = s.pending_focus.take() {
                    tx.focus(key, false);
                }
            });
            rt.frame(1.0 / 60.0);
        }
    }

    /// Models of the agent listed first, on top of the ones it had.
    fn arrive(rt: &mut rune::Runtime<Molly>, names: &[&str]) {
        rt.update(|s, tx| {
            for name in names {
                s.models.insert(0, model("claude", &format!("new-{name}"), name));
            }
            s.tick_model_picker(tx);
        });
        settle(rt);
    }

    fn press(rt: &mut rune::Runtime<Molly>, key: Key) {
        crate::tests::press(rt, key, rune::Mods::default());
    }

    #[test]
    fn models_that_arrive_leave_the_highlight_on_its_model() {
        let mut rt = opened();
        for _ in 0..3 {
            press(&mut rt, Key::Down);
        }
        let lit = rt.state.model_cursor.clone().unwrap();
        arrive(&mut rt, &["One", "Two"]);
        assert_eq!(rt.state.model_cursor.as_ref(), Some(&lit));
        press(&mut rt, Key::Enter);
        assert_eq!(rt.state.selected_model.as_deref(), Some(lit.pick.1.as_str()), "Return picks the one that was lit");
    }

    #[test]
    fn the_first_model_found_stays_lit_when_a_better_one_arrives() {
        let mut rt = opened();
        press(&mut rt, Key::Text("sonnet".into()));
        arrive(&mut rt, &["Sonnet 6"]);
        press(&mut rt, Key::Enter);
        assert_eq!(rt.state.selected_model.as_deref(), Some("claude-sonnet-5-5"));
    }

    #[test]
    fn a_lit_model_that_goes_away_never_hands_return_to_another() {
        let mut rt = opened();
        press(&mut rt, Key::Text("sonnet".into()));
        rt.update(|s, _| s.models.retain(|m| m.id != "claude-sonnet-5-5"));
        rt.frame(1.0 / 60.0);
        press(&mut rt, Key::Enter);
        assert_eq!(
            rt.state.selected_model.as_deref(),
            Some("claude-opus-5-5"),
            "nothing was lit, so nothing was picked"
        );
        // Without a search the one in use is lit again, which Return keeps.
        rt.update(|s, _| reset_search(s));
        rt.frame(1.0 / 60.0);
        for _ in 0..2 {
            press(&mut rt, Key::Down);
        }
        let lit = rt.state.model_cursor.clone().unwrap().pick;
        rt.update(|s, _| s.models.retain(|m| m.id != lit.1));
        rt.frame(1.0 / 60.0);
        press(&mut rt, Key::Enter);
        assert_eq!(rt.state.selected_model.as_deref(), Some("claude-opus-5-5"));
    }

    #[test]
    fn a_name_pinned_from_two_sources_is_two_rows_to_move_between() {
        let mut s = crate::tests::hermetic();
        crate::pages::model_scenes::many(&mut s);
        s.settings.pinned_models = ["main", "work"].map(|source| format!("codex:{source}/gpt-6.2-astra")).into();
        for _ in 0..2 {
            s.toggle_model_menu(false);
        }
        let mut rt = rune::Runtime::new(s, crate::shell::view, (1240.0, 780.0), rune::Env::new(false, 1.0));
        settle(&mut rt);
        for key in [Key::Up, Key::Up, Key::Down, Key::Enter] {
            press(&mut rt, key);
        }
        assert_eq!(rt.state.selected_model.as_deref(), Some("work/gpt-6.2-astra"));
    }

    #[test]
    fn a_pointer_that_holds_still_does_not_light_what_moves_under_it() {
        let mut rt = opened();
        rt.update(|_, tx| tx.scroll_into_view("model-pick-claude-haiku-5-5"));
        settle(&mut rt);
        let (x, y) = rt.find("model-pick-claude-haiku-5-5").unwrap();
        rt.pointer_move(x, y);
        settle(&mut rt);
        let lit = rt.state.model_cursor.clone().unwrap();
        assert_eq!(lit.pick.1, "claude-haiku-5-5");
        arrive(&mut rt, &["One", "Two", "Three"]);
        assert_eq!(rt.state.model_cursor, Some(lit));
    }

    #[test]
    fn a_pointer_heading_for_the_card_is_told_from_one_moving_down_the_list() {
        let run = |step: [f32; 2]| {
            let mut aim = Aim::default();
            for n in 0..6 {
                aim.moved([100.0 + step[0] * n as f32, 100.0 + step[1] * n as f32], n as f64 * 0.008);
            }
            aim
        };
        assert!(run([8.0, 4.0]).towards(Side::Right, 0.05));
        assert!(!run([8.0, 4.0]).towards(Side::Left, 0.05));
        assert!(!run([1.0, 8.0]).towards(Side::Right, 0.05));
        assert!(!run([8.0, 4.0]).towards(Side::Right, 0.4), "it stopped");
    }
}
