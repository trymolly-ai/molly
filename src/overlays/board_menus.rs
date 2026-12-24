//! The board's menus: what its Add adds, the chats it can show, and what can be done with
//! whatever was right-clicked (or, from the Menu key, with what's selected).

use rune::{El, col, icon, row};
use rune_kit::{Kit, Placement, TextInput, popover, scrim};

use super::context_menus::{card, divider, menu_row};
use super::row_menus::point_menu;
use crate::board::input::Tool;
use crate::board::model::{Form, Heads, Kind, TextSize, Tone};
use crate::board::view;
use crate::board::{design, input};
use crate::design::live::Inside;
use crate::state::{Molly, Overlay};
use crate::streamer::{self, one_line, text};
use crate::{icons, theme};

/// How many chats the list offers, latest first.
const CHATS: usize = 60;
const CHATS_H: f32 = 320.0;

/// Under one of the page's keys.
pub(super) fn under(
    anchor: &'static str,
    side: Placement,
    key: &'static str,
    width: f32,
    body: El,
    k: &Kit,
    mc: &theme::MollyColors,
) -> Vec<El> {
    vec![
        scrim("board-menu-scrim", |s: &mut Molly| s.overlay = None),
        popover::anchored(k, card(key, width, theme::RADIUS_PANEL, mc, body), anchor, side, 6.0),
    ]
}

/// Under one of the page's keys, or where the board was right-clicked.
fn menu(
    s: &Molly,
    anchor: &'static str,
    key: &'static str,
    width: f32,
    body: El,
    k: &Kit,
    mc: &theme::MollyColors,
) -> Vec<El> {
    if s.boards.get(&s.board_key()).is_some_and(|ui| ui.spot.is_some()) {
        return point_menu(s, key, width, body, k, mc);
    }
    under(anchor, Placement::BottomStart, key, width, body, k, mc)
}

/// Does `act` to the board on the page, with the menu closed.
fn on(
    act: impl Fn(&mut Molly, crate::board::BoardKey, &mut rune::Tx) + 'static,
) -> impl Fn(&mut Molly, &mut rune::Tx) + 'static {
    move |s, tx| {
        s.overlay = None;
        let key = s.board_key();
        act(s, key, tx);
    }
}

fn spot(s: &Molly) -> Option<[f32; 2]> {
    s.boards.get(&s.board_key())?.spot
}

/// What Add puts on the board, then what's drawn by hand. From the header it goes in the middle of
/// what shows, and from the page's own menu where that was opened.
pub fn add(s: &Molly, k: &Kit, dark: bool) -> Vec<El> {
    let mc = theme::colors(dark);
    let form = s.boards.get(&s.board_key()).map_or(Form::Box, |ui| ui.form);
    // A letter is on its row only while it works.
    let ask = input::letters_ask(s, s.board_key());
    let item = |key, glyph: &'static rune::Icon, label: &str, keys: Option<&'static str>| {
        menu_row(key, glyph, label, keys.filter(|_| !ask), false, false, k, &mc, |_| {})
    };
    let tool = |key, glyph, label: &str, letter, tool| {
        item(key, glyph, label, Some(letter)).on_press_tx(on(move |s, key, tx| input::take_tool(s, key, tool, tx)))
    };
    let body = col()
        .w_full()
        .child(item("board-add-note", &icons::NOTE, "Note", Some("N")).on_press_tx(on(|s, key, tx| {
            let at = spot(s);
            input::new_note(s, key, at, tx)
        })))
        .child(item("board-add-design", &icons::PALETTE, "Design", Some("D")).on_press_tx(on(|s, key, tx| {
            let at = spot(s);
            design::add(s, key, at, tx)
        })))
        .child(item("board-add-chat", &icons::COMMENT, "Chat", Some("C")).on_press(|s: &mut Molly| {
            let key = s.board_key();
            input::find_chat(s, key)
        }))
        .child(
            item("board-add-file", &icons::FILES, "File", None)
                .on_press_tx(on(|s, key, tx| input::pick_files(key, spot(s), tx))),
        )
        .child(item("board-add-group", &icons::GROUP, "Group", None).on_press_tx(on(|s, key, tx| {
            let at = spot(s);
            input::new_group(s, key, at, tx)
        })))
        .child(divider(&mc))
        .child(tool("board-add-text", &icons::TEXT, "Text", "T", Tool::Text))
        .child(tool("board-add-shape", view::form_icon(form), "Shape", "R", Tool::Shape(form)))
        .child(tool("board-add-arrow", &icons::CONNECT, "Arrow", "A", Tool::Arrow))
        .child(tool("board-add-pen", &icons::PEN, "Pen", "P", Tool::Pen));
    menu(s, view::ADD_KEY, "board-add-menu", 176.0, body, k, &mc)
}

/// How far the board is zoomed.
pub fn zoom(s: &Molly, k: &Kit, dark: bool) -> Vec<El> {
    let mc = theme::colors(dark);
    let any = s.boards.get(&s.board_key()).is_some_and(|ui| !ui.selected.is_empty());
    let item = |key, label: &str, keys| menu_row(key, None, label, Some(keys), false, false, k, &mc, |_| {});
    let body = col()
        .w_full()
        .child(item("board-zoom-in", "Zoom in", "+").on_press_tx(on(|s, key, tx| input::zoom_by(s, key, true, tx))))
        .child(item("board-zoom-out", "Zoom out", "−").on_press_tx(on(|s, key, tx| input::zoom_by(s, key, false, tx))))
        .child(divider(&mc))
        .child(item("board-zoom-full", "100%", "1").on_press_tx(on(|s, key, tx| input::zoom_to(s, key, 1.0, tx))))
        .children(any.then(|| item("board-zoom-selection", "Show selection", "2").on_press_tx(on(input::fit_selected))))
        .child(item("board-zoom-all", "Show everything", "0").on_press_tx(on(input::fit)));
    under(view::ZOOM_KEY, Placement::BottomStart, "board-zoom-menu", 200.0, body, k, &mc)
}

/// How what's selected looks: its colour, and what else there is to choose about it.
pub fn style(s: &Molly, k: &Kit, dark: bool) -> Vec<El> {
    let mc = theme::colors(dark);
    let key = s.board_key();
    let (Some(board), Some(ui)) = (s.board(key), s.boards.get(&key)) else { return Vec::new() };
    let chosen: Vec<_> = board.cards.iter().filter(|c| ui.selected.contains(&c.id)).collect();
    /// What all of them share, if they do.
    fn shared<T: PartialEq + Copy>(mut all: impl Iterator<Item = T>) -> Option<Option<T>> {
        let first = all.next()?;
        Some(Some(first).filter(|first| all.all(|next| next == *first)))
    }
    let at = |act: fn(&mut Molly, crate::board::BoardKey, usize)| {
        move |n: usize| {
            move |s: &mut Molly, _: &mut rune::Tx| {
                let key = s.board_key();
                act(s, key, n)
            }
        }
    };
    let line = |keys: Vec<El>| row().h(32.0).center_y().children(keys);
    let tone = shared(chosen.iter().filter(|c| c.kind.takes_tone()).map(|c| c.tone));
    let size =
        shared(chosen.iter().filter_map(|c| if let Kind::Text { size, .. } = c.kind { Some(size) } else { None }));
    let form =
        shared(chosen.iter().filter_map(|c| if let Kind::Shape { form, .. } = c.kind { Some(form) } else { None }));
    let heads =
        shared(chosen.iter().filter_map(|c| if let Kind::Arrow { heads, .. } = c.kind { Some(heads) } else { None }));
    let body = col()
        .w_full()
        .children(tone.map(|now| line(view::tones(now, dark, at(|s, key, n| input::set_tone(s, key, Tone::ALL[n]))))))
        .children(
            size.map(|now| line(view::sizes(now, k, &mc, at(|s, key, n| input::set_size(s, key, TextSize::ALL[n]))))),
        )
        .children(form.map(|now| line(view::forms(now, &mc, at(|s, key, n| input::set_form(s, key, Form::ALL[n]))))))
        .children(
            heads.map(|now| line(view::heads(now, &mc, at(|s, key, n| input::set_heads(s, key, Heads::ALL[n]))))),
        );
    under(view::STYLE_KEY, Placement::BottomStart, "board-style-menu", 6.0 * 28.0 + 8.0, body, k, &mc)
}

/// Every chat, latest first, to put on the board: found by name, or started there.
pub fn chats(s: &Molly, k: &Kit, dark: bool) -> Vec<El> {
    let mc = theme::colors(dark);
    let key = s.board_key();
    let Some((ui, board)) = s.boards.get(&key).zip(s.board(key)) else { return Vec::new() };
    let sought = ui.finding.text.trim().to_lowercase();
    let name =
        |t: &crate::thread::Thread| if t.title.trim().is_empty() { "New chat".to_owned() } else { t.title.clone() };
    let mut found: Vec<_> = s
        .threads
        .iter()
        .filter(|t| !t.archived && Some(t.id) != s.active_thread)
        .filter(|t| sought.split_whitespace().all(|word| name(t).to_lowercase().contains(word)))
        .collect();
    found.sort_by_key(|t| (std::cmp::Reverse(t.updated_at), std::cmp::Reverse(t.id)));
    found.truncate(CHATS);
    let first = found.first().map(|t| t.id).filter(|_| !sought.is_empty());
    let search = TextInput::new(&ui.finding)
        .plain()
        .leading_icon(&icons::SEARCH)
        .leading_icon_size(14.0)
        .height(32.0)
        .width(None)
        .label("Search chats")
        .placeholder("Search chats")
        .on_edit(move |s: &mut Molly| &mut s.boards.entry(key).or_default().finding)
        .on_submit(move |s: &mut Molly, tx| {
            if let Some(id) = first {
                let at = spot(s);
                s.overlay = None;
                input::add_chats(s, key, &[id], at, tx);
            }
        })
        .build(k)
        .key(view::FIND_KEY);
    let fresh = row()
        .key("board-chat-new")
        .role("menuitem")
        .label("New chat")
        .focusable(true)
        .w_full()
        .h(32.0)
        .px(theme::GUTTER)
        .gap(theme::GUTTER)
        .center_y()
        .radius(theme::RADIUS_ROW)
        .hover(mc.hover)
        .press(mc.press)
        .on_press_tx(on(|s, key, tx| {
            let at = spot(s);
            input::new_chat(s, key, at, tx)
        }))
        .child(icon(&icons::NEW_CHAT, theme::ICON_ROW).color(mc.text_muted).a11y_hidden())
        .child(text("New chat").font(k.ty.ui).color(mc.text));
    let mut list = col().key("board-chats").padding(theme::RING).mx(-theme::RING).my(-theme::RING);
    if found.is_empty() {
        let none = if sought.is_empty() { "No other chats" } else { "No chats found" };
        list =
            list.child(row().h(32.0).px(theme::GUTTER).center_y().child(text(none).font(k.ty.ui).color(mc.text_muted)));
    }
    for t in found {
        let id = t.id;
        let title = name(t);
        let there = board.cards.iter().any(|c| c.kind == Kind::Chat { chat: id });
        list = list.child(
            row()
                .key(format!("board-chat-{id}"))
                .role("menuitem")
                .label(streamer::plain(&title))
                .focusable(true)
                .w_full()
                .h(32.0)
                .px(theme::GUTTER)
                .gap(theme::GUTTER)
                .center_y()
                .radius(theme::RADIUS_ROW)
                .hover(mc.hover)
                .press(mc.press)
                .fill(if first == Some(id) { mc.hover } else { mc.transparent })
                .on_press_tx(on(move |s, key, tx| {
                    let at = spot(s);
                    input::add_chats(s, key, &[id], at, tx)
                }))
                .child(crate::pages::split::agent_mark(t, mc.text_muted, k, &mc))
                .child(one_line(title).font(k.ty.ui).color(mc.text).min_w(0.0).grow(1.0))
                .children(there.then(|| {
                    icon(&icons::CHECK, theme::ICON_DETAIL).color(mc.text_muted).label("On the board").shrink_by(0.0)
                })),
        );
    }
    let body = col()
        .w_full()
        .child(row().w_full().child(search.grow(1.0).min_w(0.0)))
        .child(divider(&mc))
        .child(fresh)
        .child(list.max_h(CHATS_H + 2.0 * theme::RING).scroll(rune::ScrollSpec::default()));
    menu(s, view::ADD_KEY, "board-chats-menu", 288.0, body, k, &mc)
}

/// The menu at the pointer.
pub fn here(s: &Molly, k: &Kit, dark: bool) -> Vec<El> {
    let mc = theme::colors(dark);
    let key = s.board_key();
    let (Some(board), Some(ui)) = (s.board(key), s.boards.get(&key)) else { return Vec::new() };
    let chosen: Vec<_> = board.cards.iter().filter(|c| ui.selected.contains(&c.id)).collect();
    // Whether a design's page is on this computer.
    let kept = |page| s.designs.store.html(page).is_some();
    let item = |key, glyph: &'static rune::Icon, label: &str, keys: Option<&'static str>| {
        menu_row(key, glyph, label, keys, false, false, k, &mc, |_| {})
    };
    let body = if chosen.is_empty() {
        let any = !board.cards.is_empty();
        let [x, y, w, h] = ui.seen();
        let all_shows =
            board.bounds().is_none_or(|r| r[0] >= x && r[1] >= y && r[0] + r[2] <= x + w && r[1] + r[3] <= y + h);
        col()
            .w_full()
            .child(
                leads_on(item("board-menu-add", &icons::PLUS, "Add", None), &mc)
                    .on_press(|s: &mut Molly| s.overlay = Some(Overlay::BoardAdd)),
            )
            .child(
                item("board-menu-paste", &icons::CLIPBOARD, "Paste", Some("⌘V"))
                    .on_press_tx(on(|s, key, tx| input::paste_at(key, spot(s), tx))),
            )
            .children(any.then(|| {
                item("board-menu-all", &icons::TEXT_SELECT, "Select all", Some("⌘A"))
                    .on_press_tx(on(|s, key, _| input::select_all(s, key)))
            }))
            .children((!all_shows).then(|| {
                item("board-menu-fit", &icons::EXPAND, "Show everything", Some("0")).on_press_tx(on(input::fit))
            }))
            .children(any.then(|| {
                item("board-menu-picture", &icons::IMAGE, "Save as picture", None).on_press_tx(on(input::save_picture))
            }))
    } else {
        let one = chosen.first().filter(|_| chosen.len() == 1);
        let open = one.and_then(|c| {
            match &c.kind {
                Kind::Note { .. } | Kind::Text { .. } => Some((&icons::PENCIL, "Edit")),
                Kind::Shape { .. } | Kind::Arrow { .. } => Some((&icons::PENCIL, "Write on it")),
                Kind::Group { .. } => Some((&icons::PENCIL, "Rename")),
                Kind::File { path } if !s.board_files.missing(path) => Some((&icons::FILES, "Open file")),
                Kind::Chat { chat }
                    if *chat == crate::board::cards::chat::NEW || s.threads.iter().any(|t| t.id == *chat) =>
                {
                    Some((&icons::ARROW_RIGHT, "Open chat"))
                }
                Kind::Design { page: Some(page), .. } if kept(page) => Some((&icons::PENCIL, "Edit")),
                Kind::File { .. }
                | Kind::Chat { .. }
                | Kind::Widget(_)
                | Kind::Ink { .. }
                | Kind::Drawing { .. }
                | Kind::Design { .. }
                | Kind::Later(_) => None,
            }
            .map(|(glyph, words)| (c.id, glyph, words))
        });
        let paper = one.filter(|c| matches!(c.kind, Kind::Note { .. })).map(|_| {
            item("board-menu-paper", &icons::EXPAND, crate::board::cards::PAGE, Some("⌘↩"))
                .on_press_tx(on(crate::board::paper::open_selected))
        });
        // What only a design has turns up in the same place.
        let page = one.and_then(|c| {
            if let Kind::Design { page: Some(page), .. } = &c.kind {
                Some((c.id, s.designs.trouble.contains_key(page)))
            } else {
                None
            }
        });
        let page = page.map(|(id, broken)| {
            let fix = broken.then(|| {
                item("board-menu-fix", &icons::ALERT, "Ask to fix its errors", None)
                    .on_press_tx(on(move |s, key, _| design::ask_to_fix(s, key, id)))
            });
            let more = leads_on(item("board-menu-more", &icons::MORE_HORIZONTAL, "More", None), &mc)
                .on_press(|s: &mut Molly| s.overlay = Some(Overlay::BoardMore));
            fix.into_iter().chain([more]).collect::<Vec<_>>()
        });
        // A design has a picture of its own to save: the whole page.
        let designed = page.is_some();
        let groups = chosen.iter().any(|c| c.kind.is_group());
        let says = input::can_say(board, ui);
        let own: Vec<El> = open
            .map(|(id, glyph, words)| {
                item("board-menu-open", glyph, words, Some("↩"))
                    .on_press_tx(on(move |s, key, tx| input::open(s, key, id, tx)))
            })
            .into_iter()
            .chain(paper)
            .chain(page.into_iter().flatten())
            .collect();
        let lone = own.is_empty();
        col()
            .w_full()
            .children(says.then(|| {
                item("board-menu-use", &icons::PAPERCLIP, "Use in chat", None)
                    .on_press_tx(on(|s, key, _| input::use_in_chat(s, key)))
            }))
            .children(
                says.then(|| {
                    [
                        item("board-menu-chat", &icons::COMMENT, "Start a chat", None)
                            .on_press_tx(on(|s, key, _| input::start_chat(s, key))),
                        divider(&mc),
                    ]
                })
                .into_iter()
                .flatten(),
            )
            .children(own)
            .children((!lone).then(|| divider(&mc)))
            .child(item("board-menu-copy", &icons::COPY, "Copy", Some("⌘C")).on_press_tx(on(|s, key, tx| {
                input::copy(s, key, tx);
            })))
            .children((!designed).then(|| {
                item("board-menu-copy-picture", &icons::IMAGE, "Copy as picture", Some("⇧⌘C"))
                    .on_press_tx(on(|s, key, _| input::copy_picture(s, key)))
            }))
            .child(
                item("board-menu-duplicate", &icons::DUPLICATE, "Duplicate", Some("⌘D"))
                    .on_press_tx(on(input::duplicate)),
            )
            .children(
                (chosen.len() > 1).then(|| {
                    item("board-menu-group", &icons::GROUP, "Group", Some("⌘G")).on_press_tx(on(input::group))
                }),
            )
            .children(groups.then(|| {
                item("board-menu-ungroup", &icons::GROUP, "Ungroup", Some("⇧⌘G")).on_press_tx(on(input::ungroup))
            }))
            .children((!input::in_groups(board, ui).is_empty()).then(|| {
                item("board-menu-out", &icons::ARROW_LEFT, "Take out of group", None).on_press_tx(on(input::take_out))
            }))
            .children(
                input::untidy(board, ui)
                    .then(|| item("board-menu-tidy", &icons::TIDY, "Tidy up", None).on_press_tx(on(input::tidy_up))),
            )
            .children(
                input::can_stack(board, ui)
                    .then(|| {
                        [
                            item("board-menu-front", &icons::ARROW_UP, "Bring to front", Some("]"))
                                .on_press_tx(on(|s, key, _| input::bring_to_front(s, key))),
                            item("board-menu-back", &icons::ARROW_DOWN, "Send to back", Some("["))
                                .on_press_tx(on(|s, key, _| input::send_to_back(s, key))),
                        ]
                    })
                    .into_iter()
                    .flatten(),
            )
            .child(divider(&mc))
            .child(
                menu_row(
                    "board-menu-delete",
                    &icons::TRASH,
                    input::delete_label(board, ui),
                    Some("⌫"),
                    false,
                    true,
                    k,
                    &mc,
                    |_| {},
                )
                .on_press_tx(on(input::delete)),
            )
    };
    point_menu(s, "board-menu", 232.0, body, k, &mc)
}

/// A row that turns the menu into another one, in the same place.
fn leads_on(row: El, mc: &theme::MollyColors) -> El {
    row.child(icon(&icons::CHEVRON_RIGHT, theme::ICON_DETAIL).color(mc.text_muted).a11y_hidden())
}

/// What can be done with a design and with nothing else, from the keys over it or its menu.
pub fn more(s: &Molly, k: &Kit, dark: bool) -> Vec<El> {
    let mc = theme::colors(dark);
    let key = s.board_key();
    let Some((board, ui)) = s.board(key).zip(s.boards.get(&key)) else { return Vec::new() };
    let Some(c) = ui.selected.first().filter(|_| ui.selected.len() == 1).and_then(|id| board.get(*id)) else {
        return Vec::new();
    };
    let Kind::Design { page: Some(page), was, .. } = &c.kind else { return Vec::new() };
    // Whether its page is on this computer.
    let (id, kept) = (c.id, s.designs.store.html(page).is_some());
    // Where it was right-clicked the keys over it are away, and Delete was in the menu before this.
    let pointed = spot(s).is_some();
    let item =
        |key, glyph: &'static rune::Icon, label: &str| menu_row(key, glyph, label, None, false, false, k, &mc, |_| {});
    let body = col()
        .w_full()
        .children((kept && pointed).then(|| {
            item("board-menu-try", &icons::PLAY, "Try it")
                .on_press_tx(on(move |s, key, tx| design::enter(s, key, id, Inside::Try, tx)))
        }))
        .children(kept.then(|| item("board-menu-adjust", &icons::SLIDERS, "Adjust").on_press(view::open_adjust)))
        .child(
            item("board-menu-rename", &icons::TEXT, "Rename")
                .on_press_tx(on(move |s, key, tx| design::rename(s, key, id, tx))),
        )
        .children((!was.is_empty()).then(|| {
            item("board-menu-versions", &icons::CLOCK, "Earlier versions").on_press_tx(on(move |s, key, _| {
                design::picture_versions(s, key, id);
                s.overlay = Some(Overlay::BoardVersions);
            }))
        }))
        .children(
            kept.then(|| {
                [
                    Some(divider(&mc)),
                    design::can_picture(s).then(|| {
                        item("board-menu-picture", &icons::IMAGE, "Save as picture")
                            .on_press_tx(on(move |s, key, tx| design::save_picture(s, key, id, tx)))
                    }),
                    Some(
                        item("board-menu-save", &icons::DOWNLOAD, "Save as HTML")
                            .on_press_tx(on(move |s, key, tx| design::save(s, key, id, tx))),
                    ),
                    Some(
                        item("board-menu-browser", &icons::EXTERNAL, "Open in your browser")
                            .on_press_tx(on(move |s, key, tx| design::open_outside(s, key, id, tx))),
                    ),
                ]
            })
            .into_iter()
            .flatten()
            .flatten(),
        )
        .children(
            (!pointed)
                .then(|| {
                    [
                        divider(&mc),
                        menu_row(
                            "board-menu-delete",
                            &icons::TRASH,
                            input::delete_label(board, ui),
                            Some("⌫"),
                            false,
                            true,
                            k,
                            &mc,
                            |_| {},
                        )
                        .on_press_tx(on(input::delete)),
                    ]
                })
                .into_iter()
                .flatten(),
        );
    menu(s, view::MORE_KEY, "board-more-menu", 200.0, body, k, &mc)
}
