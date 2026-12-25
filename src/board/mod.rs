//! The board: a chat's open page of cards, beside its transcript. People put notes, files, chats
//! and groups on it; the chat's agent reads and arranges the same cards (`agent.rs`).
//!
//! A board lives on its chat (`Thread::board`), so saving, archiving, deleting and restoring a
//! chat carry it. A new chat's board waits in `Molly::new_board` and moves into the chat its
//! first message makes. What only this run needs (the view, the selection, Undo) is `BoardUi`.

pub(crate) mod agent;
pub(crate) mod arrive;
pub(crate) mod ask;
pub(crate) mod cards;
pub(crate) mod design;
pub(crate) mod far;
pub(crate) mod find;
pub(crate) mod glide;
pub(crate) mod input;
pub(crate) mod look;
pub(crate) mod model;
pub(crate) mod next;
pub(crate) mod paper;
pub(crate) mod scenes;
#[cfg(test)]
mod speed_tests;
#[cfg(test)]
mod sturdy_tests;
#[cfg(test)]
mod tests;
mod tidy;
pub(crate) mod told;
pub(crate) mod unfinished;
pub(crate) mod view;
pub(crate) mod widget;
pub(crate) mod widget_view;
pub(crate) mod wire;

use std::cell::Cell;
use std::collections::{BTreeMap, BTreeSet};

use std::cell::RefCell;
use std::rc::Rc;

use rune::{Live, LiveRev, Mods, TextEdit, Tx};
use rune_kit::zoom_pan::{ZoomPan, ZoomPanView};

use crate::design::PageId;
use crate::design::live::Inside;
use crate::state::{Molly, Route};
use model::{Author, Board, CardId, Form, History, TextSize, Tone, View};

/// The chat a board belongs to; `None` is the new chat's.
pub(crate) type BoardKey = Option<usize>;

/// What a board needs only while Molly runs.
pub(crate) struct BoardUi {
    pub zoom: ZoomPan,
    /// The page's size at the last build, in points.
    pub size: Cell<[f32; 2]>,
    /// Whether `Board::view` has been brought into `zoom` yet.
    pub placed: Cell<bool>,
    /// The card to open on, when it was looked for from somewhere else.
    pub sought: Option<CardId>,
    pub selected: BTreeSet<CardId>,
    /// Where Tab is among the selection, and what stays selected as it goes on.
    pub cursor: Option<CardId>,
    pub kept: BTreeSet<CardId>,
    /// The card being written in, and its text so far.
    pub editing: Option<(CardId, TextEdit)>,
    /// The note that's open on a page of its own.
    pub paper: Option<CardId>,
    /// The list under a slash in it, and where in the window what's offered there is.
    pub listed: cards::Listed,
    pub tools_at: Live<[f32; 4]>,
    pub gesture: input::Gesture,
    /// What the pointer makes on the page.
    pub tool: input::Tool,
    /// The keys held at the pointer's last move, which change what a drag does.
    pub mods: Mods,
    /// Lines that say what the cards in hand line up with, in points on the page.
    pub guides: Rc<RefCell<Vec<[[f32; 2]; 2]>>>,
    pub guided: LiveRev,
    /// The shape and the size of words last chosen and the colour of the pen, which the next
    /// ones have too.
    pub form: Form,
    pub words: TextSize,
    pub pen: Tone,
    pub history: History,
    /// The part of the board the last build drew cards for.
    pub drawn: Cell<[f32; 4]>,
    /// How much of the page's foot the chat box and what stands on it take (`Molly::board_clear`).
    pub dock: Cell<f32>,
    /// How far the cards being dragged are from where they lie, in the board's points.
    pub moved: Live<[f32; 2]>,
    /// The groups that what's being dragged would be in, as the last build showed them.
    pub landing: BTreeSet<CardId>,
    /// Where the selection's keys stand on the page.
    pub keys_at: Live<[f32; 2]>,
    /// Space is held: a press anywhere drags the page.
    pub space: bool,
    /// What the agent put (`true`) or changed out of sight, until it has been in sight.
    pub news: BTreeMap<CardId, bool>,
    /// The agent changed something since the last frame, which glides there.
    pub arrived: bool,
    pub glide: glide::Glide,
    /// What the agent did since the person asked, and the page's way there.
    pub arrive: arrive::Arrive,
    /// Where a permission stands on the page, how tall it is, and whether the last build drew it
    /// there and left what it's about to the board to say (`ask.rs`).
    pub ask_at: Live<[f32; 2]>,
    pub ask_tall: Cell<Option<f32>>,
    pub ask: Cell<bool>,
    pub ask_short: Cell<bool>,
    /// The person is writing in the chat box: the selection's keys and pluses step aside.
    pub away: bool,
    /// The keyboard is on the chat box or one of its keys, which has it whole.
    pub held: bool,
    /// A message or an answer went and nothing is written since: the box is one line again, with
    /// the keyboard still in it, until the next letter or a press.
    pub went: bool,
    /// It came there or left a moment ago.
    pub turns: bool,
    /// The box is on its way from one shape to the other, until `grown`.
    pub grows: bool,
    pub grown: f64,
    /// The chat's card whose line to answer from has the keyboard.
    pub answering: Option<CardId>,
    /// Something just made and not written in yet: its first words are the same step of Undo.
    pub fresh: Option<CardId>,
    /// The sides of what's selected that had a plus in the last build.
    pub nexts: RefCell<Vec<[i8; 2]>>,
    /// Where in the window a plus was last pressed.
    pub plus_at: Option<[f32; 2]>,
    /// How long the chat was when it was last read, or its answer put away from over the chat box:
    /// only what came since is said there.
    pub read: Option<usize>,
    /// The board was on the page at the last `tick`.
    pub shown: bool,
    /// A card was being written in at the last `tick`.
    pub wrote: bool,
    /// Where the open menu's next card goes; `None` is the middle of what shows.
    pub spot: Option<[f32; 2]>,
    /// What the list of chats is searched for.
    pub finding: rune::TextEdit,
    /// A chat from the sidebar is over the page.
    pub offered: bool,
    /// Whether the last build drew the selection's keys, and how wide they are.
    pub keys: Cell<Option<f32>>,
    /// Where the pointer rests on the page, while it does.
    pub pointer: Option<[f32; 2]>,
    /// The design someone is inside, and what for.
    pub inside: Option<(CardId, Inside)>,
    /// Designs the agent was asked for from their cards.
    pub asked: BTreeSet<CardId>,
    /// Pages changed by hand in this run.
    pub by_hand: BTreeSet<PageId>,
    /// The board as its agent last heard it was.
    pub told: Option<Board>,
    /// One of a page's own values while it's dragged.
    pub tuning: Option<(String, String)>,
    pub color: Option<design::Coloring>,
    /// Where the keys of the element picked in a design stand on the page, if the last build
    /// drew them.
    pub element_at: Live<[f32; 2]>,
    pub element: Cell<bool>,
    /// The designs that were in sight in the last build.
    pub running: RefCell<BTreeSet<CardId>>,
    /// What the last build told by a group's name, from far away.
    pub far: RefCell<far::Far>,
    /// What outlines things in a page, as the last build drew it, in CSS.
    pub ink: RefCell<String>,
}

impl Default for BoardUi {
    fn default() -> Self {
        BoardUi {
            zoom: ZoomPan::new_unbounded(),
            size: Cell::new([0.0; 2]),
            placed: Cell::new(false),
            sought: None,
            selected: BTreeSet::new(),
            cursor: None,
            kept: BTreeSet::new(),
            editing: None,
            paper: None,
            listed: cards::Listed::default(),
            tools_at: Live::new([0.0; 4]),
            gesture: input::Gesture::default(),
            tool: input::Tool::default(),
            mods: Mods::default(),
            guides: Rc::default(),
            guided: LiveRev::new(),
            form: Form::default(),
            words: TextSize::default(),
            pen: Tone::default(),
            history: History::default(),
            drawn: Cell::new([0.0; 4]),
            dock: Cell::new(view::DOCK_GUESS),
            moved: Live::new([0.0; 2]),
            landing: BTreeSet::new(),
            keys_at: Live::new([0.0; 2]),
            space: false,
            news: BTreeMap::new(),
            arrived: false,
            glide: Default::default(),
            arrive: Default::default(),
            ask_at: Live::new([0.0; 2]),
            ask_tall: Cell::new(None),
            ask: Cell::new(false),
            ask_short: Cell::new(false),
            away: false,
            held: false,
            went: false,
            turns: false,
            grows: false,
            grown: 0.0,
            answering: None,
            fresh: None,
            nexts: RefCell::default(),
            plus_at: None,
            read: None,
            shown: false,
            wrote: false,
            spot: None,
            finding: rune::TextEdit::new(""),
            offered: false,
            keys: Cell::new(None),
            pointer: None,
            inside: None,
            asked: BTreeSet::new(),
            by_hand: BTreeSet::new(),
            told: None,
            tuning: None,
            color: None,
            element_at: Live::new([0.0; 2]),
            element: Cell::new(false),
            running: RefCell::default(),
            far: RefCell::default(),
            ink: RefCell::default(),
        }
    }
}

impl BoardUi {
    /// The part of the board the page shows clear of the chat box.
    pub fn seen(&self) -> [f32; 4] {
        self.seen_from(self.view())
    }

    fn seen_from(&self, View { scale, x, y }: View) -> [f32; 4] {
        let [w, h] = self.size.get();
        [x - w / 2.0 / scale, y - h / 2.0 / scale, w / scale, (h - self.dock.get()).max(1.0) / scale]
    }

    /// Where the page looks now, as `Board::view` keeps it.
    pub fn view(&self) -> View {
        let [w, h] = self.size.get();
        let [x, y] = self.zoom.screen_to_world([w / 2.0, h / 2.0]);
        View { scale: self.zoom.scale(), x, y }
    }

    /// Looks at `v`, at once.
    pub fn look(&mut self, v: View, tx: &mut Tx) {
        self.zoom.set_view(held(v), tx);
        self.placed.set(true);
    }

    /// Lets go of whatever the pointer was doing. The cards are where they were.
    pub fn let_go(&mut self) {
        self.gesture = input::Gesture::Idle;
        self.tool = input::Tool::Select;
        self.moved.set([0.0; 2]);
        self.landing.clear();
        self.guide(Vec::new());
        self.space = false;
    }

    /// The selected card the keys are at: the one Tab came to, else the last.
    pub fn lead(&self) -> Option<CardId> {
        self.cursor.filter(|id| self.selected.contains(id)).or(self.selected.last().copied())
    }

    /// What stays selected when Tab goes on: what `⇧Enter` kept, until something else is selected.
    pub fn staying(&self) -> BTreeSet<CardId> {
        let mut now = self.kept.clone();
        now.extend(self.cursor);
        if now == self.selected { self.kept.clone() } else { BTreeSet::new() }
    }

    /// Shows these lines and no others.
    pub fn guide(&self, lines: Vec<[[f32; 2]; 2]>) {
        if *self.guides.borrow() == lines {
            return;
        }
        self.guides.replace(lines);
        self.guided.bump();
    }

    /// Forgets what is no longer on the board.
    fn keep(&mut self, ids: &BTreeSet<CardId>) {
        self.selected.retain(|id| ids.contains(id));
        self.news.retain(|id, _| ids.contains(id));
        if self.editing.as_ref().is_some_and(|(id, _)| !ids.contains(id)) {
            self.editing = None;
        }
        if self.paper.is_some_and(|id| !ids.contains(&id)) {
            self.paper = None;
        }
        if self.fresh.is_some_and(|id| !ids.contains(&id)) {
            self.fresh = None;
        }
    }
}

/// `v` as `ZoomPan` holds it: how far the board's own middle is from the page's.
pub(crate) fn held(v: View) -> ZoomPanView {
    ZoomPanView::Held { scale: v.scale, pan: [(0.5 - v.x) * v.scale, (0.5 - v.y) * v.scale] }
}

impl Molly {
    /// Which chat's board a Board tab on this page would show.
    pub(crate) fn board_key(&self) -> BoardKey {
        self.active_thread
    }

    /// A board and what the page keeps about it.
    fn board_and_ui(&mut self, key: BoardKey) -> Option<(&Board, &mut BoardUi)> {
        let ui = self.boards.get_mut(&key)?;
        let board = match key {
            None => &self.new_board,
            Some(id) => &self.threads.iter().find(|t| t.id == id)?.board,
        };
        Some((board, ui))
    }

    pub(crate) fn board(&self, key: BoardKey) -> Option<&Board> {
        match key {
            None => Some(&self.new_board),
            Some(id) => self.threads.iter().find(|t| t.id == id).map(|t| &t.board),
        }
    }

    pub(crate) fn board_mut(&mut self, key: BoardKey) -> Option<&mut Board> {
        match key {
            None => Some(&mut self.new_board),
            Some(id) => self.threads.iter_mut().find(|t| t.id == id).map(|t| &mut t.board),
        }
    }

    /// The board is what the main page shows: its tab is chosen, and the page holds one chat.
    pub(crate) fn board_showing(&self) -> bool {
        self.route == Route::Chat
            && self.backdrop_preview.is_none()
            && !self.onboarding.is_open()
            && self.live_tree().is_none()
            && self.board(self.board_key()).is_some_and(|b| b.open)
    }

    fn glide_of(&mut self, key: BoardKey) -> glide::Glide {
        self.boards.get_mut(&key).map(|ui| std::mem::take(&mut ui.glide)).unwrap_or_default()
    }

    /// Changes a board as one step of Undo. Every change to its cards goes through here: it
    /// keeps the cards sound (`Board::tidy`) and remembers what they were. `None`: no such board.
    pub(crate) fn edit_board<R>(
        &mut self,
        key: BoardKey,
        by: Author,
        what: &'static str,
        change: impl FnOnce(&mut Board) -> R,
    ) -> Option<R> {
        let writing =
            self.boards.get(&key).and_then(|ui| ui.editing.as_ref()).map(|(id, _)| *id).filter(|_| by == Author::Agent);
        let mut glide = self.glide_of(key);
        let grip = self
            .board(key)
            .zip(self.boards.get(&key))
            .filter(|_| by == Author::Agent)
            .and_then(|(board, ui)| input::grip(board, ui));
        let hand = self.boards.get(&key).map(|ui| ui.gesture.holds()).unwrap_or_default();
        let board = self.board_mut(key)?;
        let before = board.cards.clone();
        let out = change(board);
        // An agent can't take away what the person is writing in.
        let taken = before.iter().position(|c| writing == Some(c.id)).filter(|&at| board.get(before[at].id).is_none());
        if let Some(at) = taken {
            board.cards.insert(at.min(board.cards.len()), before[at].clone());
        }
        board.tidy();
        if board.make_room(&before) {
            board.tidy();
        }
        if by == Author::You {
            board.claim(&before);
        }
        let known: BTreeSet<CardId> = before.iter().map(|c| c.id).collect();
        if by == Author::Agent {
            glide.added(&before, board);
        }
        if by == Author::Agent || what == input::TIDY {
            glide.moved(&before, board);
            glide.leave(&board.with_held(&hand));
        }
        let step = model::Step::between(before, &board.cards, by, what);
        let places: BTreeMap<CardId, [f32; 4]> = board.cards.iter().map(|c| (c.id, c.rect())).collect();
        let ui = self.boards.entry(key).or_default();
        ui.glide = glide;
        let fresh = if by == Author::You && step.is_some() { ui.fresh.take() } else { None };
        ui.keep(&places.keys().copied().collect());
        if by == Author::You {
            ui.arrive.stay();
        }
        if by == Author::Agent
            && let Some(step) = &step
        {
            ui.arrived = true;
            ui.arrive.add(step.touched());
            let seen = ui.placed.get().then(|| ui.seen());
            for id in step.touched().filter(|id| seen.is_none_or(|seen| !model::overlaps(seen, places[id]))) {
                let new = !known.contains(&id) || ui.news.get(&id) == Some(&true);
                ui.news.insert(id, new);
            }
        }
        // A picture only a forgotten step still knew goes with it.
        let gone: Vec<String> = step
            .map(|step| ui.history.push(step))
            .unwrap_or_default()
            .iter()
            .flat_map(|step| crate::drafts::card_image_paths(step.remembered()))
            .collect();
        for path in gone {
            self.discard_unused_image(&path);
        }
        if let Some(id) = fresh {
            self.join_steps(key, self.adding(key, id));
        }
        if let Some(was) = grip
            && let Some((board, ui)) = self.board_and_ui(key)
        {
            input::keep_grip(board, ui, was);
        }
        Some(out)
    }

    /// What the step that made `id` is called.
    fn adding(&self, key: BoardKey, id: CardId) -> &'static str {
        match self.board(key).and_then(|b| b.get(id)).map(|c| &c.kind) {
            Some(model::Kind::Text { .. }) => "Add text",
            Some(model::Kind::Shape { .. }) => "Add shape",
            _ => "Add note",
        }
    }

    /// Makes the person's last two steps of Undo one: a new note and its first words, or the
    /// moves of a held arrow key.
    pub(crate) fn join_steps(&mut self, key: BoardKey, what: &'static str) {
        let Some(mut was) = self.board(key).cloned() else { return };
        let Some(ui) = self.boards.get_mut(&key) else { return };
        let last = [ui.history.take(false), ui.history.take(false)];
        let [Some(mut b), Some(mut a)] = last else {
            for step in last.into_iter().flatten() {
                ui.history.taken(step, true);
            }
            return;
        };
        if (a.by, b.by) != (Author::You, Author::You) {
            ui.history.taken(a, true);
            ui.history.taken(b, true);
            return;
        }
        let now = was.cards.clone();
        b.apply(&mut was, false);
        a.apply(&mut was, false);
        if let Some(step) = model::Step::between(was.cards, &now, Author::You, what) {
            ui.history.push(step);
        }
    }

    /// Takes back (or, with `redo`, puts back) the last change to a board; what it was called.
    pub(crate) fn step_board(&mut self, key: BoardKey, redo: bool) -> Option<&'static str> {
        // Words half written are a step of their own, the first to take back. So is a note just
        // begun, which goes with the step that made it.
        let done = |s: &Self| s.boards.get(&key).map_or(0, |ui| ui.history.done());
        let had = done(self);
        let made = self.boards.get(&key).and_then(|ui| ui.fresh).map(|id| self.adding(key, id));
        cards::finish_editing(self, key);
        if !redo && done(self) < had {
            return Some(made.unwrap_or("Add note"));
        }
        let mut step = self.boards.get_mut(&key)?.history.take(redo)?;
        let what = step.what;
        let mut glide = self.glide_of(key);
        let board = self.board_mut(key)?;
        let before = board.cards.clone();
        step.apply(board, redo);
        board.tidy();
        glide.moved(&before, board);
        let ids = board.cards.iter().map(|c| c.id).collect();
        let ui = self.boards.entry(key).or_default();
        ui.keep(&ids);
        ui.history.taken(step, redo);
        ui.glide = glide;
        Some(what)
    }

    /// Whether this page has a Board tab: one chat, with room to itself.
    pub(crate) fn has_board_tab(&self) -> bool {
        self.route == Route::Chat
            && self.backdrop_preview.is_none()
            && !self.onboarding.is_open()
            && self.live_tree().is_none()
            && self.board(self.board_key()).is_some()
    }

    /// Turns the page to the chat's board, or back to the chat.
    pub(crate) fn show_board(&mut self, open: bool) {
        let key = self.board_key();
        if !self.has_board_tab() || self.board_showing() == open {
            return;
        }
        if !open {
            cards::finish_editing(self, key);
            if let Some(ui) = self.boards.get_mut(&key) {
                ui.let_go();
            }
        }
        if let Some(board) = self.board_mut(key) {
            board.open = open;
        }
        let read = self.current_thread().map(|t| t.items.len());
        if open {
            let chats: BTreeSet<usize> = self.threads.iter().map(|t| t.id).collect();
            self.boards.retain(|key, _| key.is_none_or(|id| chats.contains(&id)));
            self.boards.entry(key).or_default().read = read;
        }
    }

    /// What was in the chat box went to the agent, so over a board the box is one line again.
    pub(crate) fn box_went(&mut self) {
        if !self.board_showing() || !self.box_is_empty() {
            return;
        }
        self.boards.entry(self.board_key()).or_default().went = true;
    }

    /// Whether the box is one line with the keyboard in it.
    pub(crate) fn box_folded(&self) -> bool {
        self.boards.get(&self.board_key()).is_some_and(|ui| ui.went)
    }

    pub(crate) fn box_unfolds(&mut self) {
        if let Some(ui) = self.boards.get_mut(&self.board_key()) {
            ui.went = false;
        }
    }

    /// An answer given beside what it's about.
    pub(crate) fn answer_on_board(&mut self, thread: usize, request: &str, option: &str) {
        self.answer_approval(thread, request, option);
        self.box_went();
    }

    /// The board's point in the middle of what the person sees (or last saw).
    pub(crate) fn board_middle(&self, key: BoardKey) -> [f32; 2] {
        let shown = self.boards.get(&key).filter(|ui| ui.placed.get());
        shown
            .map(|ui| {
                let [x, y, w, h] = ui.seen();
                [x + w / 2.0, y + h / 2.0]
            })
            .or_else(|| self.board(key)?.view.map(|v| [v.x, v.y]))
            .unwrap_or([0.0, 0.0])
    }

    /// Whether a board has the picture at `path`, or Undo or Paste could bring it back to one.
    pub(crate) fn board_has(&self, path: &str) -> bool {
        self.threads
            .iter()
            .map(|t| &t.board)
            .chain([&self.new_board])
            .flat_map(crate::drafts::board_image_paths)
            .chain(
                self.boards
                    .values()
                    .flat_map(|ui| ui.history.steps())
                    .flat_map(|step| crate::drafts::card_image_paths(step.remembered())),
            )
            .chain(self.board_clip.iter().flat_map(|(_, cards, _)| crate::drafts::card_image_paths(cards)))
            .any(|p| p == path)
    }

    /// Lets go of the pictures only `cards`, which are nowhere any more, still had.
    fn discard_pictures(&self, cards: &[model::Card]) {
        for path in crate::drafts::card_image_paths(cards) {
            self.discard_unused_image(&path);
        }
    }

    /// Lets go of every board's Undo and of what was copied as Molly quits, and of the pictures only
    /// they still had.
    pub(crate) fn forget_board_steps(&mut self) {
        if let Some((_, cards, _)) = self.board_clip.take() {
            self.discard_pictures(&cards);
        }
        let steps: Vec<History> = self.boards.values_mut().map(|ui| std::mem::take(&mut ui.history)).collect();
        for path in
            steps.iter().flat_map(History::steps).flat_map(|step| crate::drafts::card_image_paths(step.remembered()))
        {
            self.discard_unused_image(&path);
        }
    }

    /// The new chat became chat `id`: its board goes with it.
    pub(crate) fn hand_over_new_board(&mut self, id: usize) {
        let board = std::mem::take(&mut self.new_board);
        let Some(t) = self.threads.iter_mut().find(|t| t.id == id) else {
            self.new_board = board;
            return;
        };
        if board == Board::default() {
            return;
        }
        t.board = board;
        if let Some((_, _, from @ None)) = &mut self.board_clip {
            *from = Some(id);
        }
        if let Some(ui) = self.boards.remove(&None) {
            self.boards.insert(Some(id), ui);
        }
    }
}
