//! The main sheet with several chats open side by side (`panes.rs`): each pane has a title bar,
//! the focused one carries the full chat page and composer, the others a compact transcript
//! and composer. While a chat is dragged, every pane shows where a drop on its nearest edge
//! would put it: the half of that pane the new chats would take.

use crate::activity::Attention;
use crate::streamer::{self, one_line, text};
use rune::{Drag, El, Key, KeyEvent, PayloadHoverPhase, Phase, ScrollSpec, Tx, col, el, icon, row};
use rune_kit::Kit;

use crate::pages::{chat, timeline};
use crate::panes::{Axis, ChatDrag, DIVIDER, Edge, Node, edge_at, text_key};
use crate::state::Molly;
use crate::theme::{self, MollyColors};
use crate::{icons, shell};

/// The split: panes laid out as `tree` says.
pub fn build(s: &Molly, k: &Kit, dark: bool, tree: &Node, size: (f32, f32), show_toast: bool) -> El {
    let mc = theme::colors(dark);
    if !fits(tree, size) {
        return compact(s, tree, k, dark, &mc, size.0, show_toast);
    }
    // The switcher and rail toggle stay together, independent of which pane is focused.
    let tools = shares_header(s).then(|| {
        row()
            .gap(2.0)
            .center_y()
            .children(s.active_thread.map(|id| switcher(s, tree, id, &mc)))
            .child(shell::chat_tools(s, false, size.0, k, &mc))
    });
    render(s, k, dark, &mc, tree, size, [true, true], &mut Vec::new(), tools, show_toast).key("split")
}

pub(crate) fn fits(tree: &Node, (width, height): (f32, f32)) -> bool {
    width >= tree.min_width() && height >= tree.minimum(Axis::Column)
}

/// The window's top line or an inline rename needs the full width of the sheet.
pub(crate) fn shares_header(s: &Molly) -> bool {
    s.sidebar_visible() && s.renaming_thread.is_none()
}

pub(crate) fn switcher(s: &Molly, tree: &Node, focused: usize, mc: &MollyColors) -> El {
    let ids = tree.ids();
    let at = ids.iter().position(|id| *id == focused).unwrap_or(0);
    let next = ids[(at + 1) % ids.len()];
    let label = format!("Pane {} of {}. Focus next pane", at + 1, ids.len());
    row()
        .key("pane-locator")
        .role("button")
        .label(label.clone())
        .help(label)
        .help_keys(s.settings.keys.caps("⌥⌘→"))
        .focusable(true)
        .size(28.0, 28.0)
        .center()
        .radius(theme::RADIUS_ROW)
        .hover(mc.hover)
        .press(mc.press)
        .on_press(move |s: &mut Molly| s.focus_pane(next))
        .child(locator(tree, focused, mc).size(16.0, 14.0).a11y_hidden())
}

/// The miniature mirrors the real split, including nested rows and columns: the focused pane
/// in ink, the others in the split's own divider tone.
pub(crate) fn locator(tree: &Node, focused: usize, mc: &MollyColors) -> El {
    match tree {
        Node::Pane(id) => el().fill(if *id == focused { mc.text } else { mc.divider }),
        Node::Split(axis, children, _) => {
            let across = *axis == Axis::Row;
            let group = if across { row() } else { col() };
            group.gap(1.0).children(children.iter().map(|child| {
                let cell = locator(child, focused, mc).grow(1.0);
                if across { cell.w(0.0).h_full() } else { cell.h(0.0).w_full() }
            }))
        }
    }
}

pub(crate) fn agent_mark(t: &crate::thread::Thread, ink: rune::Color, k: &Kit, mc: &MollyColors) -> El {
    if t.provider.is_empty() {
        icon(&icons::NEW_CHAT, 16.0).color(ink).a11y_hidden()
    } else {
        crate::shell::provider_mark(&t.provider, 16.0, ink, k, mc)
    }
}

fn close_button(t: &crate::thread::Thread, k: &Kit, mc: &MollyColors) -> El {
    let id = t.id;
    row()
        .key(format!("pane-close-{id}"))
        .role("button")
        .label(streamer::plain(&format!("Close {}", t.title)))
        .help("Close pane")
        .focusable(true)
        .size(28.0, 28.0)
        .radius(theme::RADIUS_ROW)
        .center()
        .hover(mc.hover)
        .press(mc.press)
        .on_press(move |s: &mut Molly| {
            s.close_pane(id);
            // The key goes with its pane. From the keyboard, writing goes on in the chat that's open.
            s.next_focus = Some(crate::browser::COMPOSER_KEY.into());
        })
        .child(icon(&icons::CLOSE, 14.0).color(k.c.text_muted))
}

/// When the actual sheet cannot accommodate the grid, keep every pane reachable in one row.
/// The saved layout stays in place so widening the window restores the same neighbours.
fn compact(s: &Molly, tree: &Node, k: &Kit, dark: bool, mc: &MollyColors, width: f32, show_toast: bool) -> El {
    let mut tabs = row().key("split-tabs").role("tablist").label("Open chat panes").grow(1.0).min_w(0.0).gap(2.0);
    for id in tree.ids() {
        let Some(t) = s.threads.iter().find(|t| t.id == id) else { continue };
        let selected = s.active_thread == Some(id);
        let state = t.attention().map(|a| a.label());
        let title = streamer::plain(&t.title);
        let tab = crate::tips::cut_and(
            row().key(format!("split-tab-{id}")),
            "title",
            title.clone(),
            state.unwrap_or_default(),
        );
        tabs = tabs.child(
            tab.role("tab")
                .label(match state {
                    Some(state) => format!("Focus {} · {state}", title),
                    None => format!("Focus {}", title),
                })
                .a11y_selected(selected)
                .focusable(true)
                .w(0.0)
                .grow(1.0)
                .min_w(0.0)
                .h(32.0)
                .px(theme::GUTTER)
                .gap(4.0)
                .center_y()
                .radius(theme::RADIUS_ROW)
                .fill(if selected { mc.selected } else { mc.transparent })
                .border(1.0, if selected { mc.chosen_edge } else { mc.transparent })
                .hover(mc.hover)
                .press(mc.press)
                .on_press(move |s: &mut Molly| s.focus_pane(id))
                .child(agent_mark(t, if selected { mc.text } else { mc.text_muted }, k, mc))
                .child(
                    one_line(t.title.clone())
                        .key("title")
                        .font(k.ty.ui)
                        .color(if selected { mc.text } else { mc.text_muted })
                        .min_w(0.0)
                        .shrink(),
                )
                .child(row().grow(1.0))
                .children(crate::sidebar::status_mark(t, k, mc).map(|mark| {
                    row()
                        .key(format!("split-tab-{id}-state"))
                        .size(12.0, 12.0)
                        .center()
                        .shrink_by(0.0)
                        .a11y_hidden()
                        .child(mark)
                })),
        );
    }
    let bar = row()
        .w_full()
        .h(36.0)
        .px(4.0)
        .center_y()
        .child(tabs)
        .children(s.current_thread().map(|t| close_button(t, k, mc)));
    col().key("split").w_full().h_full().child(bar).child(
        col()
            .w_full()
            .grow(1.0)
            .min_h(0.0)
            .child(chat::build(s, k, dark, width, show_toast))
            .children(s.active_thread.and_then(|id| dock_layer(s, k, dark, id))),
    )
}

/// `outer` says whether the node's left and right ends are at the card's own edges.
fn render(
    s: &Molly,
    k: &Kit,
    dark: bool,
    mc: &MollyColors,
    node: &Node,
    (width, height): (f32, f32),
    outer: [bool; 2],
    path: &mut Vec<usize>,
    mut tools: Option<El>,
    show_toast: bool,
) -> El {
    match node {
        Node::Pane(id) => pane(s, k, dark, mc, *id, width, tools, show_toast),
        Node::Split(axis, kids, stored) => {
            let across = *axis == Axis::Row;
            let mut r = if across { row() } else { col() };
            r = r.w_full().h_full().fill(mc.card_edge);
            // Each split shows the ones around it through its lines.
            let line_ink = mc.card_edge.alpha(1.0 - (1.0 - mc.card_edge.a).powi(path.len() as i32 + 1));
            let extent = if across { width } else { height };
            let spare = (extent - node.minimum(*axis)).max(0.0);
            let weights = Node::weights(kids, stored);
            let points = spare / weights.iter().sum::<u32>().max(1) as f32;
            // Follow the top right corner through nested horizontal and vertical splits.
            let corner = if across { kids.len().saturating_sub(1) } else { 0 };
            for (i, kid) in kids.iter().enumerate() {
                let slot = if i == corner { tools.take() } else { None };
                let length = kid.minimum(*axis) + points * weights[i] as f32;
                let size = if across { (length, height) } else { (width, length) };
                path.push(i);
                let ends = [outer[0] && (i == 0 || !across), outer[1] && (i + 1 == kids.len() || !across)];
                let cell = render(s, k, dark, mc, kid, size, ends, path, slot, show_toast);
                path.pop();
                r = r.child(if across {
                    cell.w(0.0).grow(length).min_w(0.0).h_full()
                } else {
                    cell.h(0.0).grow(length).min_h(0.0).w_full()
                });
                if let Some(&next) = weights.get(i + 1) {
                    let line = if across {
                        el().w(DIVIDER).h_full()
                    } else {
                        s.grips.chat_line(el().w_full().h(DIVIDER), outer, line_ink)
                    };
                    let handle = (points > 0.0 && weights[i] + next > 0 && s.panes.drag.is_none())
                        .then(|| divider(s, *axis, path.to_vec(), i, points, weights[i], weights[i] + next, k, mc));
                    r = r.child(line.shrink_by(0.0).paint_order(1).children(handle));
                }
            }
            r
        }
    }
}

fn divider(
    s: &Molly,
    axis: Axis,
    path: Vec<usize>,
    index: usize,
    points: f32,
    first: u32,
    pair: u32,
    k: &Kit,
    mc: &MollyColors,
) -> El {
    let across = axis == Axis::Row;
    let key = format!("split-divider-{path:?}-{index}");
    let inset = (DIVIDER - shell::RESIZE_TARGET) / 2.0;
    let label = if across { "Resize side-by-side chats" } else { "Resize stacked chats" };
    let active = s.resizing.as_deref() == Some(key.as_str());
    let drag_key = key.clone();
    let handle = shell::resize_handle(key, label, across, 0.0, active, k, mc);
    let handle = if across {
        handle.pin(Some(inset), Some(0.0), None, Some(0.0)).w(shell::RESIZE_TARGET)
    } else {
        handle.pin(Some(0.0), Some(inset), Some(0.0), None).h(shell::RESIZE_TARGET)
    };
    let moved = move |from: f32, delta: f32| (from + delta / points).round().clamp(0.0, pair as f32) as u32;
    let drag_path = path.clone();
    let reset_path = path.clone();
    let handle = handle
        .on_drag(move |s: &mut Molly, d: &mut Drag, tx: &mut Tx| match d.phase {
            Phase::Down => {
                d.data = first as f32;
                s.resizing = Some(drag_key.clone());
            }
            Phase::Move => {
                tx.instant();
                let next = moved(d.data, if across { d.dx } else { d.dy });
                if next != first {
                    s.set_pane_divider(&drag_path, index, next, pair);
                }
            }
            Phase::Up if d.cancelled() => {
                s.resizing = None;
                s.set_pane_divider(&drag_path, index, d.data as u32, pair);
            }
            Phase::Up => s.resizing = None,
        })
        .on_double_press(move |s: &mut Molly| s.set_pane_divider(&reset_path, index, pair / 2, pair));
    let step = move |s: &mut Molly, steps: f32| {
        s.set_pane_divider(&path, index, moved(first as f32, steps * shell::RESIZE_STEP), pair)
    };
    handle.on_key(move |s: &mut Molly, ev: &KeyEvent, tx| {
        if ev.mods.cmd || ev.mods.ctrl || ev.mods.alt || ev.mods.shift {
            return false;
        }
        let steps = match ev.key {
            Key::Left if across => -1.0,
            Key::Right if across => 1.0,
            Key::Up if !across => -1.0,
            Key::Down if !across => 1.0,
            Key::Home => f32::NEG_INFINITY,
            Key::End => f32::INFINITY,
            _ => return false,
        };
        tx.instant();
        step(s, steps);
        true
    })
}

/// Holds what is drawn anew as a pane takes or loses the focus. One takes the other's place at once.
fn still(holder: El, focused: bool) -> El {
    holder
        .key(if focused { "with-focus" } else { "without-focus" })
        .transition(rune::Transition::none())
        .instant_entrances()
}

fn pane(
    s: &Molly,
    k: &Kit,
    dark: bool,
    mc: &MollyColors,
    id: usize,
    width: f32,
    tools: Option<El>,
    show_toast: bool,
) -> El {
    let focused = s.active_thread == Some(id);
    let Some(t) = s.threads.iter().find(|t| t.id == id) else { return col().w_full().h_full() };
    let ink = if focused { mc.text } else { mc.text_muted };
    let provider = (!t.provider.is_empty()).then(|| crate::agent::provider_name(&t.provider));
    let location = t
        .worktree_branch
        .as_deref()
        .or_else(|| s.projects.iter().find(|p| Some(p.id) == t.project).map(|p| p.name.as_str()));
    let context =
        [provider, t.attention().map(|a| a.label()).or(location)].into_iter().flatten().collect::<Vec<_>>().join(" · ");
    let label = if context.is_empty() { t.title.clone() } else { format!("{} · {context}", t.title) };
    let name = row()
        .key(format!("pane-name-{id}"))
        .shrink()
        .min_w(28.0)
        .h(28.0)
        .px(theme::GUTTER)
        .gap(theme::GUTTER)
        .center_y()
        .radius(theme::RADIUS_ROW)
        .child(one_line(t.title.clone()).key("title").font(k.ty.ui_medium).color(ink).min_w(0.0).shrink())
        // The pane itself shows a chat at work, and what one asks.
        .children(
            t.attention()
                .filter(|a| *a == Attention::Unread)
                .map(|a| one_line(a.label()).font(k.ty.small).color(mc.text_muted).min_w(0.0).shrink()),
        );
    let name = if focused {
        shell::chat_title_menu(s, name, &t.title, &label, mc)
    } else {
        crate::tips::when_cut(name, "title", streamer::plain(&t.title))
            .role("button")
            .label(streamer::plain(&format!("Focus {label}")))
            .focusable(true)
            .hover(mc.hover)
            .press(mc.press)
            .on_press(move |s: &mut Molly| s.focus_pane(id))
    };
    let bar = row()
        .key(format!("pane-bar-{id}"))
        .w_full()
        .h(theme::PANE_HEADER_H)
        // The name's own padding is the rest of the chat's margin.
        .pl(super::timeline::SIDE_INSET - theme::GUTTER)
        .pr(theme::GUTTER)
        .gap(2.0)
        .center_y()
        .window_drag()
        .hover_group()
        .child(still(row().min_w(0.0).shrink(), focused).child(name))
        .child(row().grow(1.0))
        .child(close_button(t, k, mc).group_opacity(0.0, 1.0))
        .children(crate::context_card::ring_button(s, t, None, k, mc))
        .children(tools);

    let body = if focused {
        chat::build(s, k, dark, width, show_toast)
    } else {
        let scroll = col()
            .key(chat::timeline_key(id))
            .w_full()
            .grow(1.0)
            .min_h(0.0)
            .items_center()
            .child(timeline::build(s, t, k, dark, width))
            .scroll(ScrollSpec::stick_bottom());
        let composer = chat::compact_composer(s, &format!("pane-{id}"), &text_key(id), id, width, k, mc, move |s| {
            s.send_pane_message(id)
        });
        let page = col().w_full().h_full();
        if chat::crowded(&format!("pane-body-{id}"), &format!("pane-{id}-dock")) {
            page.child(chat::over_box(s, t, k, scroll, composer))
        } else {
            page.child(super::progress::clear(s, t, scroll, k)).child(composer)
        }
    };
    // The chat is drawn anew as it takes or loses the focus, with the same words in the same place:
    // they stay as they are, rather than fade out and in under someone who reads.
    let body = still(col().w_full().h_full(), focused).child(body);
    let mut body = col().key(format!("pane-body-{id}")).w_full().grow(1.0).min_h(0.0).child(body);
    if !focused {
        // Pressing anywhere in a pane takes focus into it (its composer then becomes the full one).
        // Not `on_focus_within_change`: a pane that has just lost focus still holds the old focus
        // for a frame and would take it straight back.
        body = body.on_any_press(move |s: &mut Molly, _, p, _| {
            if !crate::shell::outside(&p) {
                s.focus_pane(id);
            }
        });
    }
    col()
        .key(format!("pane-{id}"))
        .fill(crate::backdrop::page_fill(s, k.c.bg_base))
        .hover_group()
        .role("group")
        .label(streamer::plain(&t.title))
        .child(bar)
        .child(body)
        .children(dock_layer(s, k, dark, id))
}

/// What lies over the sheet while a chat is dragged: the hint, and for a lone chat its drop
/// layer (a split's panes each carry their own).
pub fn sheet_overlay(s: &Molly, k: &Kit, dark: bool) -> Vec<El> {
    let mut out = Vec::new();
    if s.panes.drag.is_none() {
        return out;
    }
    // Over a board, a chat is put on the board.
    if s.live_tree().is_none() && !s.board_showing() {
        out.extend(s.active_thread.and_then(|a| dock_layer(s, k, dark, a)));
    }
    out.extend(hint(s, k, dark));
    out
}

/// One line that says what a drop would do right now.
fn hint(s: &Molly, k: &Kit, dark: bool) -> Option<El> {
    let ids = s.panes.drag.as_ref()?;
    let mc = theme::colors(dark);
    let said = if s.board_showing() {
        "Drop to add to the board".to_owned()
    } else if s.panes_full() {
        "Four chats are open. Close one to add another.".to_owned()
    } else if let Some(d) = s.panes.hover.and_then(|(t, e)| s.docked(t, ids, e)) {
        if d.left_out == 0 {
            return None;
        }
        format!("{} of {} fit. The rest stay in the list.", d.added.len(), d.added.len() + d.left_out)
    } else if s.can_dock(ids) {
        "Drop on the edge of a chat to open beside it".to_owned()
    } else {
        return None;
    };
    Some(
        row().key("dock-hint").pin(Some(0.0), Some(12.0), Some(0.0), None).justify_center().child(
            row()
                .h(28.0)
                .px(12.0)
                .center_y()
                .radius(theme::RADIUS_FULL)
                .fill(mc.popover_bg)
                .border(1.0, mc.card_edge)
                .box_shadow(mc.elevation.modal_contact)
                .child(text(said).font(k.ty.ui).color(mc.text)),
        ),
    )
}

/// Over pane `target` while a chat is dragged: it takes the drop, and shades the half of the
/// pane the dragged chats would take, divided among them.
fn dock_layer(s: &Molly, k: &Kit, dark: bool, target: usize) -> Option<El> {
    let ids = s.panes.drag.as_ref()?;
    if !Edge::ALL.iter().any(|e| s.docked(target, ids, *e).is_some()) {
        return None;
    }
    let mc = theme::colors(dark);
    let aimed = s.panes.hover.filter(|(t, _)| *t == target).map(|(_, e)| e);
    let lengthwise = aimed.is_none_or(|e| e.axis() == Axis::Row);
    let mut layer = (if lengthwise { row() } else { col() }).key(format!("dock-layer-{target}")).pin(
        Some(0.0),
        Some(0.0),
        Some(0.0),
        Some(0.0),
    );

    if let Some((edge, d)) = aimed.and_then(|e| s.docked(target, ids, e).map(|d| (e, d))) {
        let half = |e: El| {
            if lengthwise { e.w(0.0).grow(1.0).min_w(0.0).h_full() } else { e.h(0.0).grow(1.0).min_h(0.0).w_full() }
        };
        // The new chats stack across the half: a column beside the pane, a row above or below it.
        let mut region =
            (if lengthwise { col() } else { row() }).gap(theme::GUTTER).px(theme::GUTTER).py(theme::GUTTER);
        for (i, id) in d.added.iter().enumerate() {
            let title = s.threads.iter().find(|t| t.id == *id).map_or_else(String::new, |t| t.title.clone());
            // A solid card under the shade, so the chat beneath never shows through the label.
            let cell =
                col().key(format!("dock-cell-{target}-{i}")).radius(theme::RADIUS_PANEL).fill(mc.page_card).child(
                    col()
                        .w_full()
                        .h_full()
                        .radius(theme::RADIUS_PANEL)
                        .fill(mc.hover)
                        .center()
                        .px(theme::GUTTER)
                        .child(one_line(title).font(k.ty.ui_medium).color(mc.text).max_w(280.0)),
                );
            region = region.child(if lengthwise {
                cell.h(0.0).grow(1.0).min_h(0.0).w_full()
            } else {
                cell.w(0.0).grow(1.0).min_w(0.0).h_full()
            });
        }
        let (region, spacer) = (half(region), half(el()));
        layer = if edge.before() { layer.child(region).child(spacer) } else { layer.child(spacer).child(region) };
    }

    Some(
        layer
            .on_payload_hover(move |s: &mut Molly, hover, _| {
                if hover.phase() == PayloadHoverPhase::Leave {
                    if s.panes.hover.is_some_and(|(t, _)| t == target) {
                        s.panes.hover = None;
                    }
                } else {
                    s.panes.hover = hover.point().and_then(|p| edge_at(p.x, p.y, p.w, p.h)).map(|e| (target, e));
                }
            })
            .on_payload_drop_as::<Molly, ChatDrag>(move |s, drag, p, _| match edge_at(p.x, p.y, p.w, p.h) {
                Some(edge) => s.dock_at(target, &drag.0, edge),
                None => {
                    s.panes.drag = None;
                    s.panes.hover = None;
                }
            }),
    )
}
