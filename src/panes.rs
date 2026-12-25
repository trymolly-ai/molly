//! Split view: up to four chats side by side in the main sheet. Dragging a chat from the sidebar
//! onto the edge of an open chat splits that chat's pane: the new chats take half of it, on the
//! side they were dropped. The focused pane is always `active_thread` (it keeps the full
//! composer); the others draw a compact transcript and composer (`pages/split.rs`).

use rune::TextEdit;

use crate::state::{Molly, Route};

/// Chats shown at once, the focused one included.
pub const MAX_PANES: usize = 4;

/// Where on a pane a dragged chat is dropped.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Edge {
    Left,
    Right,
    Top,
    Bottom,
}

impl Edge {
    pub const ALL: [Edge; 4] = [Edge::Left, Edge::Right, Edge::Top, Edge::Bottom];

    /// The dropped chats come before the pane they split.
    pub fn before(self) -> bool {
        matches!(self, Edge::Left | Edge::Top)
    }

    /// The axis the pane is split along: left and right make a row.
    pub fn axis(self) -> Axis {
        match self {
            Edge::Left | Edge::Right => Axis::Row,
            Edge::Top | Edge::Bottom => Axis::Column,
        }
    }
}

/// The edge a pointer at (`x`, `y`) in a pane of `w` by `h` is aiming for: the nearest side, or
/// none in the middle, where a drop does nothing.
pub fn edge_at(x: f32, y: f32, w: f32, h: f32) -> Option<Edge> {
    if w <= 0.0 || h <= 0.0 {
        return None;
    }
    let (u, v) = ((x / w).clamp(0.0, 1.0), (y / h).clamp(0.0, 1.0));
    if (0.3..=0.7).contains(&u) && (0.3..=0.7).contains(&v) {
        return None;
    }
    let (du, dv) = (u.min(1.0 - u), v.min(1.0 - v));
    Some(if du <= dv {
        if u < 0.5 { Edge::Left } else { Edge::Right }
    } else if v < 0.5 {
        Edge::Top
    } else {
        Edge::Bottom
    })
}

/// The chats a drag carries: the selection when the dragged row is part of it, else that row.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ChatDrag(pub Vec<usize>);

#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum Axis {
    /// Side by side.
    Row,
    /// One above the next.
    Column,
}

/// Each split distributes space above its children's minima by weight. Older layouts omit
/// the weights and start with an equal share of that space.
#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum Node {
    Pane(usize),
    Split(Axis, Vec<Node>, #[serde(default)] Vec<u32>),
}

pub const DIVIDER: f32 = 1.0;
const DEFAULT_WEIGHT: u32 = 10_000;

impl Node {
    /// Every chat in reading order.
    pub fn ids(&self) -> Vec<usize> {
        match self {
            Node::Pane(id) => vec![*id],
            Node::Split(_, kids, _) => kids.iter().flat_map(Node::ids).collect(),
        }
    }

    /// Puts `with` where pane `target` is.
    fn replace(&mut self, target: usize, with: &Node) -> bool {
        match self {
            Node::Pane(id) if *id == target => {
                *self = with.clone();
                true
            }
            Node::Pane(_) => false,
            Node::Split(_, kids, _) => kids.iter_mut().any(|k| k.replace(target, with)),
        }
    }

    /// Keeps the panes `keep` says to; a split left with one arrangement becomes it.
    fn pruned(self, keep: &dyn Fn(usize) -> bool) -> Option<Node> {
        match self {
            Node::Pane(id) => keep(id).then_some(Node::Pane(id)),
            Node::Split(axis, kids, weights) => {
                let weighted = weights.len() == kids.len();
                let (mut kids, weights): (Vec<_>, Vec<_>) = kids
                    .into_iter()
                    .enumerate()
                    .filter_map(|(i, k)| k.pruned(keep).map(|k| (k, weights.get(i).copied().unwrap_or(DEFAULT_WEIGHT))))
                    .unzip();
                match kids.len() {
                    0 => None,
                    1 => kids.pop(),
                    _ => Some(Node::Split(axis, kids, if weighted { weights } else { Vec::new() })),
                }
            }
        }
    }

    pub fn min_width(&self) -> f32 {
        self.minimum(Axis::Row)
    }

    pub fn minimum(&self, along: Axis) -> f32 {
        match self {
            Node::Pane(_) => {
                if along == Axis::Row {
                    crate::theme::PANE_MIN_W
                } else {
                    crate::theme::PANE_MIN_H
                }
            }
            Node::Split(axis, kids, _) if *axis == along => {
                kids.iter().map(|k| k.minimum(along)).sum::<f32>() + kids.len().saturating_sub(1) as f32 * DIVIDER
            }
            Node::Split(_, kids, _) => kids.iter().map(|k| k.minimum(along)).fold(0.0, f32::max),
        }
    }

    pub fn weights(kids: &[Node], weights: &[u32]) -> Vec<u32> {
        if weights.len() == kids.len()
            && weights.iter().any(|&w| w != 0)
            && weights.iter().all(|&w| w <= MAX_PANES as u32 * DEFAULT_WEIGHT)
        {
            weights.to_vec()
        } else {
            vec![DEFAULT_WEIGHT; kids.len()]
        }
    }
}

/// The panes open, and a drag in flight over them.
#[derive(Clone, Debug, Default)]
pub struct Panes {
    /// How the chats are split, with the focused one among them. `None`: one chat.
    pub tree: Option<Node>,
    /// The chats being dragged, while a drag is in flight.
    pub drag: Option<Vec<usize>>,
    /// The pane and edge the drag is aiming at.
    pub hover: Option<(usize, Edge)>,
}

/// What dropping on a pane's edge would make.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Docked {
    pub tree: Node,
    /// The chats added, in order.
    pub added: Vec<usize>,
    /// Chats left out for want of room.
    pub left_out: usize,
}

/// The key of a docked chat's own composer text (`window_text`).
pub fn text_key(id: usize) -> String {
    format!("pane-{id}")
}

impl Molly {
    pub(crate) fn set_pane_divider(&mut self, path: &[usize], index: usize, first: u32, pair: u32) {
        let Some(mut tree) = self.live_tree() else { return };
        let mut node = &mut tree;
        for &i in path {
            let Node::Split(_, kids, _) = node else { return };
            let Some(child) = kids.get_mut(i) else { return };
            node = child;
        }
        let Node::Split(_, kids, weights) = node else { return };
        let mut next = Node::weights(kids, weights);
        if next.get(index).zip(next.get(index + 1)).is_none_or(|(&a, &b)| a + b != pair) {
            return;
        }
        next[index] = first.min(pair);
        next[index + 1] = pair - next[index];
        *weights = if next.iter().all(|&w| w == next[0]) { Vec::new() } else { next };
        self.panes.tree = Some(tree);
    }

    fn is_live(&self, id: usize) -> bool {
        self.threads.iter().any(|t| t.id == id && !t.archived)
    }

    /// Restore the saved arrangement after the ordinary chat drafts have been loaded.
    pub(crate) fn restore_panes(&mut self, tree: Option<Node>) {
        let Some(tree) = tree.and_then(|tree| tree.pruned(&|id| self.is_live(id))) else { return };
        let ids = tree.ids();
        if ids.len() < 2 || ids.len() > MAX_PANES || ids.iter().enumerate().any(|(i, id)| ids[..i].contains(id)) {
            return;
        }
        for id in ids {
            self.take_draft_text(id);
        }
        self.panes.tree = Some(tree);
    }

    /// The split on screen, without chats that were archived or deleted since: at least two
    /// panes, and the open chat is one of them.
    pub fn live_tree(&self) -> Option<Node> {
        if self.route != Route::Chat {
            return None;
        }
        let active = self.active_thread?;
        let tree = self.panes.tree.clone()?.pruned(&|id| self.is_live(id))?;
        (matches!(tree, Node::Split(..)) && tree.ids().contains(&active)).then_some(tree)
    }

    /// The chats on screen when split.
    pub fn split_chats(&self) -> Option<Vec<usize>> {
        self.live_tree().map(|t| t.ids())
    }

    /// The panes now on screen: the split, or just the open chat.
    fn open_tree(&self) -> Option<Node> {
        self.live_tree().or_else(|| self.active_thread.map(Node::Pane))
    }

    /// What dropping `ids` on `edge` of pane `target` would make, or `None` when nothing can be
    /// added: no such pane, the four panes are full, or every dragged chat is already open.
    pub fn docked(&self, target: usize, ids: &[usize], edge: Edge) -> Option<Docked> {
        if self.route != Route::Chat {
            return None;
        }
        let mut tree = self.open_tree()?;
        let open = tree.ids();
        if !open.contains(&target) {
            return None;
        }
        let mut fresh: Vec<usize> = Vec::new();
        for id in ids {
            if self.is_live(*id) && !open.contains(id) && !fresh.contains(id) {
                fresh.push(*id);
            }
        }
        let room = MAX_PANES.saturating_sub(open.len());
        let left_out = fresh.len().saturating_sub(room);
        fresh.truncate(room);
        if fresh.is_empty() {
            return None;
        }
        // The new chats share one half of the pane, across the other axis.
        let axis = edge.axis();
        let across = if axis == Axis::Row { Axis::Column } else { Axis::Row };
        let group = match fresh.as_slice() {
            [one] => Node::Pane(*one),
            many => Node::Split(across, many.iter().copied().map(Node::Pane).collect(), Vec::new()),
        };
        let pair = if edge.before() { vec![group, Node::Pane(target)] } else { vec![Node::Pane(target), group] };
        tree.replace(target, &Node::Split(axis, pair, Vec::new()));
        Some(Docked { tree, added: fresh, left_out })
    }

    /// Whether any of `ids` could be docked beside the open chat.
    pub fn can_dock(&self, ids: &[usize]) -> bool {
        self.active_thread.is_some_and(|a| self.docked(a, ids, Edge::Right).is_some())
    }

    /// Whether the four panes are open.
    pub fn panes_full(&self) -> bool {
        self.open_tree().is_some_and(|t| t.ids().len() >= MAX_PANES)
    }

    /// Opens `ids` beside the open chat, on `edge`'s side of it.
    pub fn dock_chats(&mut self, ids: &[usize], edge: Edge) {
        if let Some(active) = self.active_thread {
            self.dock_at(active, ids, edge);
        }
    }

    /// Opens `ids` as panes on `edge`'s side of pane `target`.
    pub fn dock_at(&mut self, target: usize, ids: &[usize], edge: Edge) {
        self.panes.drag = None;
        self.panes.hover = None;
        let Some(d) = self.docked(target, ids, edge) else {
            if self.panes_full() {
                self.notify("Four chats are open. Close one to add another.");
            }
            return;
        };
        for id in &d.added {
            self.take_draft_text(*id);
        }
        self.panes.tree = Some(d.tree);
        self.selected_chats.clear();
        if d.left_out > 0 {
            self.notify(format!("Four chats fit. {} left out.", d.left_out));
        }
    }

    pub(crate) fn place_fork_in_split(&mut self, source: usize, fork: usize) {
        let Some(mut tree) = self.live_tree() else { return };
        let open = tree.ids();
        if !open.contains(&source) {
            return;
        }
        if open.len() < MAX_PANES {
            if let Some(d) = self.docked(source, &[fork], Edge::Right) {
                self.panes.tree = Some(d.tree);
            }
        } else {
            tree.replace(source, &Node::Pane(fork));
            self.stash_pane_text(source);
            self.panes.tree = Some(tree);
        }
    }

    /// What was typed in a pane stays with the chat when the pane closes.
    fn stash_pane_text(&mut self, id: usize) {
        if let Some(edit) = self.window_text.remove(&text_key(id))
            && !edit.text.is_empty()
        {
            let draft = self.drafts.entry(Some(id)).or_default();
            draft.text = edit.text.clone();
            draft.thread = Some(id);
        }
    }

    /// Closes a pane. Closing the focused one hands focus to its neighbour.
    pub fn close_pane(&mut self, id: usize) {
        let Some(tree) = self.live_tree() else { return };
        let order = tree.ids();
        let Some(at) = order.iter().position(|c| *c == id) else { return };
        let rest = tree.pruned(&|c| c != id);
        self.stash_pane_text(id);
        if self.active_thread == Some(id) {
            let others: Vec<usize> = order.iter().copied().filter(|c| *c != id).collect();
            if let Some(next) = others.get(at.min(others.len().saturating_sub(1))).copied() {
                self.panes.tree = rest.clone();
                self.open_chat(next);
            }
        }
        self.panes.tree = rest.filter(|t| matches!(t, Node::Split(..)));
    }

    /// The open chat moved to `to`: a docked pane follows (the pane that was focused shows the
    /// new chat), and a chat already docked just takes focus.
    pub(crate) fn follow_panes(&mut self, from: Option<usize>, to: usize) {
        let Some(tree) = self.panes.tree.as_mut() else { return };
        if tree.ids().contains(&to) {
            return;
        }
        if let Some(from) = from {
            tree.replace(from, &Node::Pane(to));
        }
    }

    /// Moves what a chat's composer holds into its pane's own field, when it was docked with a
    /// draft already typed.
    fn take_draft_text(&mut self, id: usize) {
        if self.active_thread == Some(id) {
            return;
        }
        let Some(d) = self.drafts.get_mut(&Some(id)) else { return };
        if d.text.is_empty() {
            return;
        }
        let text = std::mem::take(&mut d.text);
        if d.is_empty() {
            self.drafts.remove(&Some(id));
        }
        self.window_text.insert(text_key(id), TextEdit::new(text));
    }

    /// The composer changed hands (`sync_draft`): the chat that lost it, if docked, keeps its
    /// draft in its pane, and the chat that got it takes what its pane held.
    pub(crate) fn carry_pane_drafts(&mut self, from: Option<usize>, to: Option<usize>) {
        // A link being typed was for the chat that lost it.
        self.linking = false;
        self.link_input = TextEdit::new("");
        let docked = self.panes.tree.as_ref().map(Node::ids).unwrap_or_default();
        if let Some(from) = from.filter(|f| docked.contains(f)) {
            self.take_draft_text(from);
        }
        let Some(to) = to else { return };
        let key = text_key(to);
        let held = self.window_text.get_mut(&key).filter(|e| !e.text.is_empty() && self.composer.text.is_empty());
        if let Some(edit) = held {
            let focused = self.composer.focused;
            self.composer = TextEdit::new(std::mem::take(&mut edit.text));
            self.composer.focused = focused;
            *edit = TextEdit::new("");
        }
    }

    /// Sends what a docked pane's own field holds into its chat (queues it while a turn runs).
    pub fn send_pane_message(&mut self, id: usize) {
        self.send_draft_from(&text_key(id), id);
    }

    /// Brings a pane into focus.
    pub fn focus_pane(&mut self, id: usize) {
        if self.active_thread != Some(id) && self.panes.tree.as_ref().is_some_and(|t| t.ids().contains(&id)) {
            self.open_chat(id);
        }
    }

    /// The chats a drag from row `id` carries: the whole selection when the row is part of it.
    pub fn dragged_chats(&self, id: usize) -> Vec<usize> {
        if self.selected_chats.len() > 1 && self.selected_chats.contains(&id) {
            self.sidebar_order().into_iter().filter(|c| self.selected_chats.contains(c)).collect()
        } else {
            vec![id]
        }
    }
}

/// Headless snapshots (`--scene split*`); never default state.
pub mod scenes {
    use super::{Edge, Molly};
    use crate::thread::{Item, Thread};

    pub(crate) fn chats(s: &mut Molly) {
        let rows = [
            ("Fix the login redirect", "The redirect drops the query string after sign-in."),
            ("Add dark mode to settings", "Settings now follow the system appearance."),
            ("Speed up the test suite", "Most of the time goes to the browser fixtures."),
            ("Write the release notes", "Drafting the notes from the merged pull requests."),
            ("Clean up old worktrees", "Three worktrees have no branch left."),
        ];
        for (i, (title, reply)) in rows.iter().enumerate() {
            let mut t = Thread::new(i + 1, (*title).into(), None);
            t.push(Item::User {
                text: (*title).into(),
                attachments: Vec::new(),
                context: Vec::new(),
                checkpoint: None,
            });
            t.push(Item::Assistant { text: (*reply).into() });
            t.updated_at = crate::thread::now_secs().saturating_sub(600 * (i as u64 + 1));
            s.threads.push(t);
        }
        s.next_thread_id = rows.len() + 1;
        s.open_chat(1);
    }

    /// Four chats docked in a grid.
    pub fn grid(s: &mut Molly) {
        chats(s);
        for (t, provider) in s.threads.iter_mut().zip(["claude", "codex", "opencode", "pi"]) {
            t.provider = provider.into();
        }
        s.dock_at(1, &[2], Edge::Right);
        s.dock_at(1, &[3], Edge::Bottom);
        s.dock_at(2, &[4], Edge::Bottom);
    }

    /// Two chats beside the open one.
    pub fn trio(s: &mut Molly) {
        chats(s);
        s.dock_chats(&[2, 3], Edge::Right);
    }

    /// One chat open, two dragged over its right edge.
    pub fn drag_right(s: &mut Molly) {
        chats(s);
        s.panes.drag = Some(vec![2, 3]);
        s.panes.hover = Some((1, Edge::Right));
    }

    /// One chat open, one dragged over its top edge.
    pub fn drag_top(s: &mut Molly) {
        chats(s);
        s.panes.drag = Some(vec![2]);
        s.panes.hover = Some((1, Edge::Top));
    }

    /// Three docked, two dragged over the left of the middle one: only one fits.
    pub fn drag_over_full(s: &mut Molly) {
        chats(s);
        s.dock_chats(&[2, 3], Edge::Right);
        s.panes.drag = Some(vec![4, 5]);
        s.panes.hover = Some((2, Edge::Left));
    }

    /// A drag in flight that is not over an edge yet.
    pub fn drag_idle(s: &mut Molly) {
        chats(s);
        s.panes.drag = Some(vec![2]);
    }

    /// One reply with every Markdown construct, to see what the renderer misses.
    pub fn markdown(s: &mut Molly) {
        markdown_part(s, include_str!("../fixtures/markdown-test.md"));
    }

    /// The same reply between two of its headings (a snapshot shows the bottom of a long reply).
    fn markdown_between(s: &mut Molly, from: &str, to: &str) {
        let all = include_str!("../fixtures/markdown-test.md");
        let start = all.find(from).unwrap_or(0);
        let end = all.find(to).unwrap_or(all.len());
        markdown_part(s, &all[start..end]);
    }

    pub fn markdown_top(s: &mut Molly) {
        markdown_between(s, "# Markdown Test", "## Links and Images");
    }

    pub fn markdown_lists(s: &mut Molly) {
        markdown_between(s, "## Lists", "## Code");
    }

    pub fn markdown_code(s: &mut Molly) {
        markdown_between(s, "```diff", "## Horizontal Rules");
    }

    pub fn markdown_end(s: &mut Molly) {
        markdown_between(s, "## Horizontal Rules", "## Edge Cases");
    }

    fn markdown_part(s: &mut Molly, body: &str) {
        let mut t = Thread::new(1, "Markdown test".into(), None);
        t.push(Item::User {
            text: "stream a markdown test in chat everything markdown related".into(),
            attachments: Vec::new(),
            context: Vec::new(),
            checkpoint: None,
        });
        t.push(Item::Assistant { text: body.into() });
        s.threads.push(t);
        s.next_thread_id = 2;
        s.open_chat(1);
    }

    /// A chat with everything that can sit above its box: a plan, queued messages, a linked item
    /// and a mix of page context and files (a snapshot of how they line up).
    pub fn above_box(s: &mut Molly) {
        use crate::thread::{Attachment, ContextKind, ContextRef, PlanEntry, PlanStatus};
        let mut t = Thread::new(1, "Search box tweaks".into(), None);
        t.push(Item::User {
            text: "Make the search box wider".into(),
            attachments: Vec::new(),
            context: Vec::new(),
            checkpoint: None,
        });
        t.push(Item::Assistant { text: "Working on it.".into() });
        t.push(Item::Plan {
            entries: vec![
                PlanEntry { content: "Find the box".into(), status: PlanStatus::Completed },
                PlanEntry { content: "Widen it".into(), status: PlanStatus::Pending },
            ],
        });
        t.followups.push(crate::drafts::Draft {
            thread: Some(1),
            text: "Then add a clear button".into(),
            ..Default::default()
        });
        s.threads.push(t);
        s.next_thread_id = 2;
        s.open_chat(1);
        s.draft_thread = Some(1);
        let mut pick = ContextRef::new(
            ContextKind::Element,
            "textarea \"Search\"",
            "google.com",
            "Browser page: google - Google Search (https://www.google.com/search?q=molly&oq=molly&gs_lcrp=EgZjaHJvbWUyBggAEEUYOQ)\nElement: textarea \"Search\" (`textarea#APjFqb`)\nText: \"google\"",
        );
        pick.note = "testing testing testing".into();
        let mut region = ContextRef::new(
            ContextKind::Annotation,
            "Marked region",
            "google.com",
            "Browser page: google - Google Search (https://www.google.com/)\nThe person marked a region of the page and drew 2 marks on it. The screenshot is attached as annotation-1797114433751.png.",
        );
        region.note = "testing testing testing".into();
        let drawing = ContextRef::new(ContextKind::Annotation, "1 drawing", "google.com", "drawing");
        let page = ContextRef::new(ContextKind::Selection, "Selected text", "docs.rs", "the selection");
        s.composer_context = vec![pick, region, drawing, page];
        let file = |name: &str, image: bool| Attachment {
            path: format!("/tmp/{name}"),
            name: name.into(),
            image: image.then(|| "image/png".into()),
        };
        s.composer_files = vec![
            file("annotation-1797114433751.png", true),
            file("annotation-1797114445631.png", true),
            file("notes.md", false),
        ];
    }

    /// The same chat with its first chip open to edit.
    pub fn above_box_edit(s: &mut Molly) {
        above_box(s);
        s.open_chip(crate::state::ChipRef::Context(0));
    }

    /// The marked-up screenshot's chip, open.
    pub fn above_box_edit_mark(s: &mut Molly) {
        above_box(s);
        s.open_chip(crate::state::ChipRef::Context(1));
    }

    /// An attached picture, open.
    pub fn above_box_edit_file(s: &mut Molly) {
        above_box(s);
        s.open_chip(crate::state::ChipRef::File(0));
    }

    /// Four docked chats that each stopped with an error, to see notices in narrow panes.
    pub fn errors(s: &mut Molly) {
        use crate::thread::NoticeAction;
        grid(s);
        for t in s.threads.iter_mut().take(4) {
            t.push(Item::Notice {
                text: "OpenCode stopped unexpectedly (exit 1). Database is not empty and has no session table".into(),
                error: true,
                action: Some(NoticeAction::SendAgain),
            });
        }
    }
}
