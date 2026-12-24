//! A permission the board's chat waits for, answered on the board: the whole request and the chat's
//! own answers (`pages::choices`). It stands beside what it's about, the notes an agent wants to
//! delete or the design it was asked in, or else on the chat box. It's the chat's request, so an
//! answer in either place settles it in both.

use rune::{El, ScrollSpec, col, row};
use rune_kit::Kit;

use super::agent::Loss;
use super::model::{self, Board, Card, CardId, Kind};
use super::view::{AWAY, Place, TOOLS_FOOT};
use super::{BoardKey, BoardUi, cards, design};
use crate::pages::choices;
use crate::state::Molly;
use crate::streamer::{self, text};
use crate::theme;
use crate::thread::{ApprovalState, FormState, Item, Thread};

/// How wide it is beside something: room for three answers in one line.
const W: f32 = 344.0;
/// How tall what's asked can be before it scrolls: beside something, and on the chat box.
const TALL: [f32; 2] = [240.0, 176.0];
/// How tall it's taken to be until it has been drawn once.
const GUESS: f32 = 180.0;

/// The permission the chat waits for. Plans, questions and sign-ins are answered in the chat.
pub(crate) fn pending(t: &Thread) -> Option<&Item> {
    let last = t.items.iter().rev().find(|i| {
        matches!(
            i,
            Item::Approval { state: ApprovalState::Pending, .. }
                | Item::Form { state: FormState::Pending, .. }
                | Item::SignIn { done: false, .. }
        )
    })?;
    let Item::Approval { tool, options, .. } = last else { return None };
    (!options.is_empty() && !matches!(tool.as_str(), "ExitPlanMode" | "AskUserQuestion")).then_some(last)
}

fn of(s: &Molly, key: BoardKey) -> Option<(&Thread, &Item)> {
    let t = s.threads.iter().find(|t| Some(t.id) == key)?;
    Some((t, pending(t)?))
}

/// What on the board the request is about: what the agent wants to take away or rewrite, or the
/// design it's making.
fn about(s: &Molly, key: BoardKey, item: &Item) -> Vec<CardId> {
    let Item::Approval { request_id, .. } = item else { return Vec::new() };
    let losing = s.board_losses(request_id);
    if !losing.is_empty() {
        return losing.iter().map(|loss| loss.id).collect();
    }
    let empty = |c: &&Card| matches!(c.kind, Kind::Design { page: None, .. }) && design::on_its_way(s, key, c.id);
    s.board(key).into_iter().flat_map(|b| &b.cards).filter(empty).map(|c| c.id).collect()
}

/// Where it stands on the page: right of what it's about, or else left, under or over it, where it
/// covers nothing else. `None` when there's no such place, and it stands on the chat box. While
/// someone moves something it's away, and comes back once they let go.
pub(super) fn spot(s: &Molly, key: BoardKey, board: &Board, ui: &BoardUi, at: Place) -> Option<[f32; 2]> {
    if !ui.placed.get() || ui.paper.is_some() {
        return None;
    }
    let about = about(s, key, of(s, key)?.1);
    let r = at.on_page(model::bounds(board.cards.iter().filter(|c| about.contains(&c.id)).map(Card::rect))?);
    let ([w, h], tall) = (ui.size.get(), ui.ask_tall.get().unwrap_or(GUESS));
    let foot = h - ui.dock.get();
    let room = [AWAY, TOOLS_FOOT, w - 2.0 * AWAY, foot - AWAY - TOOLS_FOOT];
    let inside =
        |[x, y]: [f32; 2]| x >= room[0] && y >= room[1] && x + W <= room[0] + room[2] && y + tall <= room[1] + room[3];
    // Out of sight, there's nothing to stand beside.
    if !model::overlaps(r, room) {
        return None;
    }
    let top = r[1].min(room[1] + room[3] - tall).max(room[1]);
    let middle = (r[0] + r[2] / 2.0 - W / 2.0).min(w - AWAY - W).max(AWAY);
    let spots =
        [[r[0] + r[2] + AWAY, top], [r[0] - AWAY - W, top], [middle, r[1] + r[3] + AWAY], [middle, r[1] - AWAY - tall]];
    let covers = |[x, y]: [f32; 2]| {
        board.cards.iter().any(|c| {
            !about.contains(&c.id)
                && c.kind.takes_room()
                && !c.kind.is_group()
                && model::overlaps([x, y, W, tall], at.on_page(c.rect()))
        })
    };
    let fits: Vec<[f32; 2]> = spots.into_iter().filter(|&spot| inside(spot)).collect();
    fits.iter().copied().find(|&spot| !covers(spot)).or(fits.first().copied()).map(|spot| spot.map(f32::round))
}

/// What the agent wants to take away or rewrite: the board shows it going, half gone already.
pub(super) fn asked(s: &Molly, key: BoardKey) -> &[Loss] {
    match of(s, key) {
        Some((_, Item::Approval { request_id, .. })) => s.board_losses(request_id),
        _ => &[],
    }
}

/// Whether the board says by itself what goes: all of it is in sight, and near enough to read.
fn in_view(s: &Molly, key: BoardKey, board: &Board, ui: &BoardUi, at: Place) -> bool {
    let (asked, [w, h]) = (asked(s, key), ui.size.get());
    let foot = h - ui.dock.get();
    let seen = |c: &Card| {
        let [x, y, wide, tall] = at.on_page(c.rect());
        c.kind.takes_room() && x >= 0.0 && y >= 0.0 && x + wide <= w && y + tall <= foot
    };
    !asked.is_empty() && at.scale >= cards::FAR && asked.iter().all(|loss| board.get(loss.id).is_some_and(seen))
}

/// Takes the card along as the page pans; whether it still stands as the last build had it.
pub(super) fn follow(s: &Molly, key: BoardKey, board: &Board, ui: &BoardUi, at: Place) -> bool {
    let spot = spot(s, key, board, ui, at);
    if let Some(spot) = spot {
        ui.ask_at.set(spot);
    }
    spot.is_some() == ui.ask.get() && (spot.is_none() || in_view(s, key, board, ui, at) == ui.ask_short.get())
}

/// The request itself: what it asks, all of what that covers, and the answers side by side. A
/// `short` one leaves out what the board shows.
fn whole(
    s: &Molly,
    t: &Thread,
    item: &Item,
    [room, tall]: [f32; 2],
    short: bool,
    k: &Kit,
    mc: &theme::MollyColors,
) -> Option<Vec<El>> {
    let Item::Approval { request_id, tool, summary, options, diffs, .. } = item else { return None };
    let (headline, _) = choices::asks(tool, summary, diffs);
    let head = row()
        .w_full()
        .gap(theme::GUTTER)
        .child(text(headline).font(k.ty.ui_medium).color(mc.text).wrap_anywhere().min_w(0.0).grow(1.0).shrink())
        .children(choices::size(item, k, mc));
    let body = if short {
        let lines = super::agent::becoming(s, s.board_losses(request_id));
        (!lines.is_empty()).then(|| {
            col().w_full().gap(theme::GUTTER).children(
                lines.into_iter().map(|line| text(line).font(k.ty.ui).color(mc.text).wrap_anywhere().selectable(true)),
            )
        })
    } else {
        Some(choices::body(t.id, item, &s.expanded_tools, &s.morphs, k, mc)?)
    };
    let body = body.map(|body| {
        col().w_full().max_h(tall).child(body).scroll(ScrollSpec::default()).scroll_edge_fade(2.0 * theme::GUTTER)
    });
    let answers = choices::line(
        s,
        "board-answer",
        t.id,
        request_id,
        &choices::of(tool, summary, diffs, options),
        Some(choices::At::Board(t.id)),
        room,
        Molly::answer_on_board,
        k,
        mc,
    );
    Some([Some(head), body, Some(answers)].into_iter().flatten().collect())
}

/// The card beside what it's about.
pub(super) fn beside(
    s: &Molly,
    key: BoardKey,
    board: &Board,
    ui: &BoardUi,
    at: Place,
    k: &Kit,
    mc: &theme::MollyColors,
) -> Option<El> {
    let spot = spot(s, key, board, ui, at);
    ui.ask.set(spot.is_some());
    ui.ask_at.set(spot?);
    let short = in_view(s, key, board, ui, at);
    ui.ask_short.set(short);
    if ui.gesture.moving() {
        return None;
    }
    let (t, item) = of(s, key)?;
    let Item::Approval { tool, summary, detail, diffs, .. } = item else { return None };
    let known = ui.ask_tall.get().is_some();
    let ask = col().key("board-ask").role("group").label(streamer::plain(&choices::asks(tool, summary, diffs).0));
    // Who can't see what goes on the board hears it here.
    let ask = if short { ask.description(streamer::plain(detail)) } else { ask };
    Some(
        ask.w(W)
            .padding(12.0)
            .gap(12.0)
            .radius(theme::RADIUS_ROW + 12.0)
            .fill(mc.popover_bg)
            .border(1.0, mc.card_edge)
            .box_shadow(mc.elevation.modal_contact)
            .absolute(0.0, 0.0)
            .live_offset(&ui.ask_at)
            .instant_changes()
            // How tall it is says where it goes.
            .opacity(if known { 1.0 } else { 0.0 })
            .on_layout_tx(move |s: &mut Molly, [_, _, _, h], tx| {
                let Some(ui) = s.boards.get(&key) else { return };
                if ui.ask_tall.replace(Some(h)) == Some(h) {
                    tx.live_only();
                }
            })
            .children(whole(s, t, item, [W - 2.0 * 12.0, TALL[0]], short, k, mc)?),
    )
}

/// The same on the chat box, for `view::reply`.
pub(super) fn docked(s: &Molly, t: &Thread, item: &Item, room: f32, k: &Kit, mc: &theme::MollyColors) -> Option<El> {
    let Item::Approval { tool, summary, diffs, .. } = item else { return None };
    let mut all = whole(s, t, item, [room, TALL[1]], false, k, mc)?;
    let answers = all.pop()?.mt(4.0);
    all.push(answers);
    Some(
        col()
            .key("board-ask")
            .role("group")
            .label(streamer::plain(&choices::asks(tool, summary, diffs).0))
            .w_full()
            .px(theme::GUTTER)
            .pt(4.0)
            .pb(theme::GUTTER)
            .gap(theme::GUTTER)
            .children(all),
    )
}

#[cfg(test)]
#[path = "ask_tests.rs"]
mod tests;
