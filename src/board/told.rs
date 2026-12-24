//! What the agent put on a chat's board, as a card in the chat: from there nothing else says that
//! there's something to see, or where.

use std::collections::BTreeSet;
use std::hash::{Hash, Hasher};

use rune::{El, SurfaceFit, col, el, icon, row};
use rune_kit::Kit;

use super::model::{Board, Card, CardId, Kind};
use super::{cards, find, input};
use crate::icons;
use crate::state::Molly;
use crate::streamer::{self, one_line};
use crate::theme::{self, MollyColors};
use crate::thread::{Item, ShownKind, Thread};

/// A picture's card has room for the name under it.
const MIN_W: f32 = 200.0;

/// Says in the chat what an edit made or changed. After one message there's one card for each
/// design, and one for the rest.
pub(super) fn tell(s: &mut Molly, thread: usize, was: &[Card]) {
    let Some(board) = s.board(Some(thread)) else { return };
    let new = |c: &&Card| was.iter().find(|w| w.id == c.id).is_none_or(|w| w.kind != c.kind);
    let (designs, rest): (Vec<&Card>, Vec<&Card>) = board.cards.iter().filter(new).partition(|c| is_design(c));
    let pictures: Vec<_> = designs
        .iter()
        .filter_map(|c| match &c.kind {
            Kind::Design { page: Some(page), .. } => Some((page.clone(), [c.w, c.h])),
            _ => None,
        })
        .collect();
    let rest: BTreeSet<CardId> = rest.iter().map(|c| c.id).collect();
    let said: Vec<BTreeSet<CardId>> =
        designs.iter().map(|c| [c.id].into()).chain((!rest.is_empty()).then_some(rest)).collect();
    for (page, size) in pictures {
        s.designs.live.picture_of(page, size);
    }
    for ids in said {
        say(s, thread, ids);
    }
}

fn say(s: &mut Molly, thread: usize, mut ids: BTreeSet<CardId>) {
    let Some(t) = s.threads.iter().find(|t| t.id == thread) else { return };
    let alone = |ids: &BTreeSet<CardId>| t.board.cards.iter().any(|c| ids.contains(&c.id) && is_design(c));
    let from = t.items.iter().rposition(|i| matches!(i, Item::User { .. })).map_or(0, |at| at + 1);
    let at = (from..t.items.len())
        .find(|&i| about(&t.items[i]).is_some_and(|had| if alone(&ids) { had == ids } else { !alone(&had) }));
    ids.extend(at.and_then(|i| about(&t.items[i])).into_iter().flatten());
    let cards = foremost(&t.board, &ids);
    let name = named(s, &cards).unwrap_or_default();
    let target = cards.iter().map(|c| c.id.to_string()).collect::<Vec<_>>().join(",");
    let item =
        Item::Shown { what: ShownKind::Board, target, name, caption: String::new(), detail: String::new(), size: None };
    let Some(t) = s.threads.iter_mut().find(|t| t.id == thread) else { return };
    match at {
        Some(i) => {
            t.items[i] = item;
            t.touch();
        }
        None => t.push(item),
    }
}

fn is_design(c: &Card) -> bool {
    matches!(c.kind, Kind::Design { .. })
}

/// The cards an item in the chat is about.
fn about(item: &Item) -> Option<BTreeSet<CardId>> {
    let Item::Shown { what: ShownKind::Board, target, .. } = item else { return None };
    Some(target.split(',').filter_map(|id| id.parse().ok()).collect())
}

/// Those of `ids` that say what was done: without what's in a group with them and the arrows
/// that join them.
fn foremost<'a>(board: &'a Board, ids: &BTreeSet<CardId>) -> Vec<&'a Card> {
    let groups = board.cards.iter().filter(|c| ids.contains(&c.id) && c.kind.is_group());
    let held: BTreeSet<CardId> = groups.flat_map(|c| board.held_by(c.id)).collect();
    let all: Vec<&Card> = board.cards.iter().filter(|c| ids.contains(&c.id) && !held.contains(&c.id)).collect();
    let but: Vec<&Card> = all.iter().filter(|c| !matches!(c.kind, Kind::Arrow { .. })).copied().collect();
    if but.is_empty() { all } else { but }
}

fn named(s: &Molly, cards: &[&Card]) -> Option<String> {
    match cards {
        [] => None,
        [one] => Some(cards::title(s, one)),
        many => Some(format!("{} {}", many.len(), input::noun(many.iter().copied()))),
    }
}

/// What a card in the chat says and shows now, which is what's on the board now.
struct Told {
    /// Where pressing it goes. None: it's all gone from the board.
    to: Option<CardId>,
    name: Option<String>,
    /// A design's size, and its picture once there is one. Only the last card about it has them.
    design: Option<([f32; 2], Option<(String, [f32; 2])>)>,
}

fn read(s: &Molly, t: &Thread, i: usize) -> Told {
    let ids = about(&t.items[i]).unwrap_or_default();
    let cards: Vec<&Card> = t.board.cards.iter().filter(|c| ids.contains(&c.id)).collect();
    let design = match cards[..] {
        [Card { kind: Kind::Design { page: Some(page), was, .. }, w, h, .. }]
            if !t.items[i + 1..].iter().any(|item| about(item).as_ref() == Some(&ids)) =>
        {
            let size = [*w, *h];
            // Until a change has its picture, the one before it does.
            let picture =
                std::iter::once(page).chain(was.iter().rev()).find_map(|page| s.designs.store.pictured(page, size));
            (picture.is_some() || s.designs.live.is_wanted(page, size)).then_some((size, picture))
        }
        _ => None,
    };
    Told { to: cards.first().map(|c| c.id), name: named(s, &cards), design }
}

/// How large a design's picture is in the chat.
fn fitted([w, h]: [f32; 2], most: (f32, f32)) -> [f32; 2] {
    let by = (most.0 / w).min(most.1 / h).min(1.0);
    [(w * by).round(), (h * by).round()]
}

/// Changes when the card in the chat looks another way.
pub(crate) fn stamp(s: &Molly, t: &Thread, i: usize, most: (f32, f32)) -> usize {
    let told = read(s, t, i);
    let mut hash = std::collections::hash_map::DefaultHasher::new();
    (told.to, told.name).hash(&mut hash);
    if let Some((size, picture)) = told.design {
        let [w, h] = fitted(size, most);
        (w as u32, h as u32).hash(&mut hash);
        picture.map(|(path, _)| (s.picture(&path, w.max(h)).is_ready(), path)).hash(&mut hash);
    }
    hash.finish() as usize
}

pub(crate) fn card(s: &Molly, t: &Thread, i: usize, most: (f32, f32), k: &Kit, mc: &MollyColors) -> El {
    let Item::Shown { name, .. } = &t.items[i] else { return el() };
    let told = read(s, t, i);
    let (name, key) = (told.name.unwrap_or_else(|| name.clone()), Some(t.id));
    let line = |words: String, font, ink| one_line(words).font(font).color(ink).min_w(0.0);
    let press = |e: El| match told.to {
        Some(card) => e
            .role("button")
            .label(streamer::plain(&format!("Show on the board: {name}")))
            .focusable(true)
            .press_on_return()
            .hover(mc.hover)
            .press(mc.press)
            .on_press(move |s: &mut Molly| find::open(s, key, card)),
        None => e,
    };
    let place = if told.to.is_some() { "On the board" } else { "No longer on the board" };
    if let Some((size, picture)) = told.design {
        let [w, h] = fitted(size, most);
        // A picture of another size keeps its shape, from the page's top left corner.
        let picture = picture.map(|(path, [pw, ph])| {
            el().absolute(0.0, 0.0)
                .size(w, w * ph / pw)
                .pixels_fit(s.picture(&path, w.max(h)).pixels(), SurfaceFit::Fill)
        });
        return press(
            col()
                .key(format!("shown-{i}"))
                .w(w.max(MIN_W) + 8.0)
                .gap(6.0)
                .px(4.0)
                .py(4.0)
                .radius(theme::RADIUS_ROW + 4.0)
                .child(
                    el().size(w, h)
                        .radius(theme::RADIUS_ROW)
                        .clip_rounded(theme::RADIUS_ROW)
                        .fill(mc.composer_surface)
                        .children(picture)
                        .child(
                            el().absolute(0.0, 0.0)
                                .size(w, h)
                                .radius(theme::RADIUS_ROW)
                                .border(1.0, mc.card_edge)
                                .inert(),
                        ),
                )
                .child(line(format!("{name} · {place}"), k.ty.small, mc.text_muted)),
        );
    }
    press(
        row()
            .key(format!("shown-{i}"))
            .h(theme::CHAT_ROW_H)
            .max_w(360.0)
            .px(8.0)
            .gap(8.0)
            .center_y()
            .radius(theme::RADIUS_ROW)
            .border(1.0, mc.card_edge)
            .child(icon(&icons::BOARD, 14.0).color(mc.text_muted))
            .child(
                col().grow(1.0).shrink().min_w(0.0).gap(1.0).child(line(name.clone(), k.ty.ui, mc.text)).child(line(
                    place.into(),
                    k.ty.small,
                    mc.text_muted,
                )),
            ),
    )
}

#[cfg(test)]
mod tests {
    use rune::Runtime;
    use serde_json::json;

    use super::*;
    use crate::board::agent::tests::{chats, edit};
    use crate::board::input::tests::{press_key, runtime, settle};

    const PAGE: &str = "<!DOCTYPE html><title>Tides</title><body><h1>Low water</h1></body>";

    fn ask(s: &mut Molly) {
        s.threads[0].push(Item::User {
            text: "go on".into(),
            attachments: Vec::new(),
            context: Vec::new(),
            checkpoint: None,
        });
    }

    /// What the chat says is on the board: which cards, and their name.
    fn told(s: &Molly) -> Vec<(String, String)> {
        s.threads[0]
            .items
            .iter()
            .filter_map(|i| match i {
                Item::Shown { what: ShownKind::Board, target, name, .. } => Some((target.clone(), name.clone())),
                _ => None,
            })
            .collect()
    }

    fn pairs(of: &[(&str, &str)]) -> Vec<(String, String)> {
        of.iter().map(|(a, b)| (a.to_string(), b.to_string())).collect()
    }

    #[test]
    fn a_chat_says_what_each_message_put_on_the_board() {
        let mut s = chats();
        s.settings.design = true;
        ask(&mut s);
        edit(&mut s, json!([{ "do": "note", "text": "Name it", "as": "a" }, { "do": "note", "text": "Ship it", "as": "b" }, { "do": "arrow", "from": "a", "to": "b" }])).unwrap();
        assert_eq!(told(&s), pairs(&[("1,2", "2 notes")]), "an arrow goes without saying");
        edit(&mut s, json!([{ "do": "note", "text": "Tell Ana" }, { "do": "design", "html": PAGE }])).unwrap();
        assert_eq!(told(&s), pairs(&[("1,2,4", "3 notes"), ("5", "Tides")]), "one card for a message, but for designs");
        edit(&mut s, json!([{ "do": "set", "id": 5, "find": "Low", "replace": "High" }, { "do": "move", "ids": [1], "x": 900, "y": 900 }])).unwrap();
        assert_eq!(told(&s).len(), 2, "the same design keeps its card, and a move isn't news");
        ask(&mut s);
        edit(
            &mut s,
            json!([{ "do": "group", "title": "Launch", "as": "g" }, { "do": "note", "text": "In it", "into": "g" }]),
        )
        .unwrap();
        edit(&mut s, json!([{ "do": "set", "id": 5, "title": "Tide tables" }])).unwrap();
        assert_eq!(told(&s)[2..], pairs(&[("6", "Launch"), ("5", "Tide tables")]), "the next message has its own");
    }

    #[test]
    fn it_goes_under_the_work_once_that_is_done_and_pressing_it_shows_it_on_the_board() {
        let work = |id: &str| Item::Tool {
            id: id.into(),
            name: "Read".into(),
            summary: "a.rs".into(),
            state: crate::thread::ToolState::Done,
            output: String::new(),
            diffs: Vec::new(),
            steps: Vec::new(),
        };
        let mut s = chats();
        s.open_chat(1);
        ask(&mut s);
        s.threads[0].push(work("1"));
        edit(
            &mut s,
            json!([{ "do": "note", "text": "Name it" }, { "do": "note", "text": "Ship it", "x": 4_000, "y": 0 }]),
        )
        .unwrap();
        s.threads[0].push(work("2"));
        s.threads[0].push(Item::Assistant { text: "There.".into() });
        s.threads[0].settle_turn();
        assert!(matches!(
            &s.threads[0].items[..],
            [Item::User { .. }, Item::Tool { .. }, Item::Tool { .. }, Item::Shown { .. }, Item::Assistant { .. }]
        ));

        let mut rt = runtime(s);
        let label = |rt: &Runtime<Molly>| {
            rt.elements().into_iter().find(|e| e.key.as_deref() == Some("shown-3")).and_then(|e| e.label)
        };
        assert_eq!(label(&rt).as_deref(), Some("Show on the board: 2 notes"));
        rt.update(|s, _| {
            s.edit_board(Some(1), crate::board::model::Author::You, "Delete", |b| b.remove(&[1].into()));
        });
        settle(&mut rt);
        assert_eq!(label(&rt).as_deref(), Some("Show on the board: Ship it"), "it says what's there now");
        press_key(&mut rt, "shown-3");
        settle(&mut rt);
        assert!(rt.state.board_showing() && rt.state.boards[&Some(1)].selected == [2].into());
        rt.update(|s, _| {
            s.show_board(false);
            s.edit_board(Some(1), crate::board::model::Author::You, "Delete", |b| b.remove(&[2].into()));
        });
        settle(&mut rt);
        assert_eq!(label(&rt), None, "nothing is left to go to");
        assert!(rt.elements().iter().any(|e| e.text.as_deref() == Some("No longer on the board")));
    }
}
