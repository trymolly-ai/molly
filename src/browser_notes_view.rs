//! Commenting on a page (`browser_notes.rs`), as drawn over it: the toolbar with its count, the
//! list of comments, and the card that opens by a pin. The pins themselves are the page's to
//! draw, so they move with it.

use crate::streamer::{self, one_line, text};
use rune::{El, Icon, Key, Transition, Tx, col, el, icon, row};
use rune_kit::{Kit, RollingText, TextArea};

use crate::browser::{NOTE_KEY, SURFACE_KEY};
use crate::browser_notes::{Kind, Note, PILL_KEY, Place, Set, TOOLS_KEY, Tool, count, row_key};
use crate::browser_view::{GAP, button, icon_btn, place_card, toggle_btn};
use crate::state::Molly;
use crate::{icons, theme};

const CARD_W: f32 = 320.0;
/// A comment's card, before a line saying where it went.
const CARD_H: f32 = 136.0;
/// The toolbar and its count: 28pt buttons in 4pt of padding.
const BAR_H: f32 = 36.0;
const PIN: f32 = 20.0;
/// The narrowest page with room for the count beside a toolbar in the middle.
const COUNT_BESIDE: f32 = 432.0;
/// The first comment's pin travels under this name from its card to the count.
const PIN_FLIGHT: &str = "browser-notes-pin";

/// Escape and ⌘↵ anywhere in comment mode.
pub(crate) fn keys(s: &mut Molly, ev: &rune::KeyEvent, tx: &mut Tx) -> bool {
    match ev.key {
        Key::Escape => ev.mods == rune::Mods::default() && s.browser_key(ev, tx),
        Key::Enter => s.notes_key(ev, tx),
        _ => false,
    }
}

/// The one button in the browser's bar that turns comment mode on and off. Comments that haven't
/// gone to the chat show as a dot on it once the mode is off.
pub(crate) fn nav_button(s: &Molly, unavailable: Option<&'static str>, k: &Kit, mc: &theme::MollyColors) -> El {
    let on = s.browser.commenting();
    let waiting = s.browser.notes_here().map_or(0, |s| s.notes.len());
    let act = |s: &mut Molly, tx: &mut Tx| s.toggle_page_notes(tx);
    // Leaving always works, whatever the page is doing.
    let b = toggle_btn(
        "browser-comment",
        &icons::COMMENT,
        "Comment on the page",
        on,
        unavailable.filter(|_| !on),
        k,
        mc,
        act,
    );
    if on || waiting == 0 {
        return b;
    }
    let label = format!("Comment on the page · {} not in the chat yet", count(waiting));
    b.label(label.clone()).help(label).child(el().absolute(19.0, 4.0).size(6.0, 6.0).radius(3.0).fill(mc.pin).inert())
}

/// Everything comment mode puts over a page `area` in size.
pub(crate) fn layer(s: &Molly, set: &Set, k: &Kit, mc: &theme::MollyColors, area: (f32, f32)) -> Vec<El> {
    let mut out = Vec::new();
    let ready = s.browser.notes.ready();
    if !ready && set.tool != Tool::Use {
        // Until the page can take a mark, a click must not follow a link instead.
        out.push(
            el().key("browser-notes-wait").pin(Some(0.0), Some(0.0), Some(0.0), Some(0.0)).on_press(|_: &mut Molly| {}),
        );
    }
    let room = (area.0, area.1 - BAR_H - GAP);
    // In a page too short for both, the open card's own keys come before the toolbar.
    let mut crowded = false;
    if let Some(note) = set.opened().filter(|_| set.open.as_ref().is_some_and(|o| !o.in_list)) {
        crowded = room.1 < CARD_H + 2.0 * GAP;
        out.extend(card(s, set, note, k, mc, room));
    }
    let foot = |key: &'static str, bottom: f32| {
        let row =
            row().key(key).pin(Some(GAP), None, Some(GAP), Some(bottom)).justify_center().gap(GAP).on_key_preview(keys);
        if still(k) { at_once(row) } else { row }
    };
    // Apart from the toolbar, so opening it moves nothing else.
    out.extend(set.list.then(|| foot("browser-notes-over", BAR_H + 2.0 * GAP).child(list(s, set, k, mc, room))));
    if !crowded {
        // The count comes in beside the toolbar, which stays in the middle under the pointer. Only
        // a page too narrow for that moves it over.
        let (tools, count) = (toolbar(set, ready, k, mc), pill(set, k, mc, area.0));
        let foot = foot("browser-notes", GAP);
        let side = || row().w(0.0).grow(1.0);
        out.push(if area.0 < COUNT_BESIDE {
            foot.child(tools).children(count)
        } else {
            foot.child(side()).child(tools).child(side().children(count))
        });
    }
    out
}

fn float(e: El, mc: &theme::MollyColors) -> El {
    e.fill(mc.popover_bg)
        .border(1.0, mc.card_edge)
        .box_shadow(mc.elevation.modal_contact)
        .box_shadow(mc.elevation.modal_ambient)
}

/// Reduce Motion: the count, list and card come, change and go without so much as a fade.
fn still(k: &Kit) -> bool {
    k.motion.control == rune::Spring::NONE
}

fn at_once(e: El) -> El {
    e.transition(Transition::none()).instant_changes()
}

fn enters(e: El, k: &Kit) -> El {
    if still(k) { at_once(e) } else { e.transition(Transition::offset(0.0, 6.0).combined(Transition::opacity())) }
}

fn toolbar(set: &Set, ready: bool, k: &Kit, mc: &theme::MollyColors) -> El {
    let wait = (!ready).then_some("Wait for the page to finish loading");
    let tool = |key: &'static str, glyph: &'static Icon, label: &'static str, tool: Tool, wait| {
        toggle_btn(key, glyph, label, set.tool == tool, wait, k, mc, move |s: &mut Molly, tx: &mut Tx| {
            if let Some(set) = s.browser.set_here() {
                set.tool = tool;
            }
            tx.focus(SURFACE_KEY, false);
        })
    };
    float(row(), mc)
        .key("browser-notes-tools")
        .role("toolbar")
        .label("Comment on the page")
        .h(BAR_H)
        .px(4.0)
        .gap(2.0)
        .center_y()
        // Concentric: 10 = buttons 6 + padding 4.
        .radius(theme::RADIUS_PANEL)
        .motion(k.motion.control)
        // Presses between the buttons stay off the page.
        .on_press(|_: &mut Molly| {})
        .child(tool(TOOLS_KEY, &icons::POINTER, "Use the page", Tool::Use, None))
        .child(tool("browser-notes-point", &icons::COMMENT, "Comment on an element or region", Tool::Point, wait))
        .child(tool("browser-notes-draw", &icons::PENCIL, "Draw on the page", Tool::Draw, wait))
        .child(icon_btn("browser-notes-page", &icons::IMAGE, "Comment on the visible page", wait, k, mc, |s, tx| {
            s.note_whole_page(tx)
        }))
        .child(icon_btn("browser-notes-close", &icons::CLOSE, "Stop commenting", None, k, mc, |s, tx| {
            s.browser.stop_notes();
            tx.focus(SURFACE_KEY, false);
        }))
}

/// A pin as the page draws it, for the count and the card.
fn pin(number: El, mc: &theme::MollyColors) -> El {
    row().size(PIN, PIN).center().corners([10.0, 10.0, 10.0, 2.5]).fill(mc.pin).child(number)
}

fn number_font(k: &Kit) -> rune::TextStyle {
    k.ty.small_medium.features("'tnum' 1")
}

/// How many comments there are, which opens the list.
fn pill(set: &Set, k: &Kit, mc: &theme::MollyColors, width: f32) -> Option<El> {
    let n = set.notes.len();
    if n == 0 {
        return None;
    }
    let label = if set.list { format!("Hide {}", count(n)) } else { format!("Show {}", count(n)) };
    let digits = RollingText::new("browser-notes-count", n.to_string())
        .font(number_font(k))
        .color(mc.on_pin)
        .duration(0.36)
        .reduced_motion(still(k))
        .build(k);
    let b = float(row(), mc)
        .key(PILL_KEY)
        .role("button")
        .label(streamer::plain(&label))
        .expanded(set.list)
        .focusable(true)
        .press_on_return()
        .h(BAR_H)
        .px(GAP)
        .gap(6.0)
        .center_y()
        .radius(theme::RADIUS_PANEL)
        .hover(mc.hover)
        .press(mc.press)
        .motion(k.motion.control)
        .on_press_tx(|s: &mut Molly, tx| s.toggle_note_list(tx))
        .child(pin(digits, mc).key("browser-notes-count-pin").matched(PIN_FLIGHT));
    // Over the open list, a tip would cover its Add key.
    let b = if set.list { b } else { b.help(streamer::plain(&label)) };
    // A narrow page keeps the number and lets the word go.
    Some(if width < 300.0 {
        b
    } else {
        b.pr(12.0).child(text(if n == 1 { "comment" } else { "comments" }).font(k.ty.ui_medium).color(k.c.text_base))
    })
}

/// The field a comment is written in, on its card or in its row, where it lies just over the
/// words it changes.
fn field(set: &Set, note: &Note, k: &Kit) -> El {
    let in_list = set.open.as_ref().is_some_and(|o| o.in_list);
    let (rows, padding) = if in_list { (1, 0.0) } else { (2, GAP) };
    let mut k = k.clone();
    k.metrics.text_area = Some(rune_kit::TextAreaMetrics { style: k.ty.ui, padding });
    TextArea::new(&set.edit)
        .plain()
        .auto_grow(rows, 5)
        .width(None)
        .placeholder("Say what to change")
        .label(streamer::plain(&format!("Comment {} on {}", set.number(note.id), note.mark.label())))
        .on_edit(|s: &mut Molly| s.browser.note_edit())
        .on_submit(|s: &mut Molly, tx| s.save_page_note(tx))
        .build(&k)
        .key(NOTE_KEY)
}

/// Says when a comment's element can't be pointed at any more.
fn whereabouts(s: &Molly, note: &Note) -> Option<String> {
    let here = s.browser.active_tab().is_some_and(|t| crate::browser_notes::same_page(&note.url, &t.url));
    if !here {
        let title = if note.title.is_empty() { crate::browser_pick::host(&note.url) } else { note.title.clone() };
        return Some(format!("On “{}”", crate::browser_pick::snippet(&title, 40)));
    }
    (note.place == Place::Gone && note.mark.kind != Kind::Page).then(|| "No longer on the page".to_owned())
}

fn card(s: &Molly, set: &Set, note: &Note, k: &Kit, mc: &theme::MollyColors, room: (f32, f32)) -> Option<El> {
    let open = set.open.as_ref()?;
    let c = &k.c;
    let gone = whereabouts(s, note);
    // The page says where the pin is a moment after it's asked to open one.
    if open.at.is_none() && note.mark.kind != Kind::Page && gone.is_none() {
        return None;
    }
    let scale = s.browser.page_scale();
    let height = CARD_H + if gone.is_some() { 24.0 } else { 0.0 };
    let width = CARD_W.min((room.0 - 2.0 * GAP).max(180.0));
    let (left, top) = place(open.at.map(|at| at.map(|v| v * scale)), (width, height), room);
    let number = set.number(note.id);
    let id = note.id;
    let more = set.notes.iter().filter(|n| n.on && n.id != id).count();
    let add = if more == 0 { "Add to chat".to_owned() } else { format!("Add {} to chat", more + 1) };
    let mut glyph =
        pin(text(number.to_string()).font(number_font(k)).color(mc.on_pin), mc).key("browser-note-card-pin");
    if set.notes.is_empty() {
        glyph = glyph.matched(PIN_FLIGHT);
    }
    let head = row()
        .w_full()
        .pl(4.0)
        .gap(GAP)
        .center_y()
        .child(glyph)
        .child(one_line(note.mark.label()).font(k.ty.ui_medium).color(c.text_base).grow(1.0).min_w(0.0))
        .child(
            row()
                .gap(2.0)
                .children(open.new.is_none().then(|| {
                    icon_btn("browser-note-remove", &icons::TRASH, "Remove comment", None, k, mc, move |s, tx| {
                        s.remove_page_note(id, false, tx)
                    })
                }))
                .child(icon_btn("browser-note-cancel", &icons::CLOSE, "Close without saving", None, k, mc, |s, tx| {
                    s.cancel_page_note(tx)
                })),
        );
    // Concentric: 12 = field and buttons 6 + padding 6.
    let card = float(col(), mc)
        .key("browser-note-card")
        .role("dialog")
        .label(streamer::plain(&format!("Comment {number} on {}", note.mark.label())))
        .absolute(left, top)
        .w(width)
        .padding(6.0)
        .gap(6.0)
        .radius(theme::RADIUS_OVERLAY)
        .on_key_preview(keys)
        // Presses on the card stay on the card.
        .on_press(|_: &mut Molly| {})
        .child(head)
        .children(gone.map(|gone| one_line(gone).key("browser-note-gone").font(k.ty.small).color(c.text_muted).px(6.0)))
        .child(col().w_full().radius(theme::RADIUS_ROW).fill(mc.hover).child(field(set, note, k)))
        .child(
            row()
                .w_full()
                .gap(GAP)
                .justify_end()
                .child(button("browser-note-add", add, false, true, k, mc, |s, tx| s.add_page_notes(tx)))
                .child(button("browser-note-save", "Save comment", true, true, k, mc, |s, tx| s.save_page_note(tx))),
        );
    Some(enters(card, k))
}

/// Where the card goes: beside its element when the page has room there, else beside the pin.
fn place(at: Option<[f32; 6]>, card: (f32, f32), room: (f32, f32)) -> (f32, f32) {
    let Some([x, y, w, h, px, py]) = at else { return place_card(None, card, room) };
    let fits = y + h + GAP + card.1 <= room.1 - GAP && y + h > 0.0 || y - GAP - card.1 >= GAP && y < room.1;
    // Near the pin along a wide element, not at its far left.
    let left = if w > card.0 { px - 24.0 } else { x };
    let rect = if fits { [left, y, w, h] } else { [px - 24.0, py - 28.0, 48.0, 32.0] };
    place_card(Some(rect), card, room)
}

fn list(s: &Molly, set: &Set, k: &Kit, mc: &theme::MollyColors, room: (f32, f32)) -> El {
    let c = &k.c;
    let ticked = set.ticked();
    let width = CARD_W.min(room.0 - 2.0 * GAP);
    let head = row()
        .w_full()
        .h(28.0)
        .pl(GAP)
        .gap(GAP)
        .center_y()
        .child(text("Comments").role("heading").font(k.ty.ui_medium).color(c.text_base).grow(1.0).min_w(0.0))
        .child(
            row()
                .key("browser-notes-clear")
                .role("button")
                .label("Clear all comments")
                .focusable(true)
                .h(28.0)
                .px(GAP)
                .center_y()
                .radius(theme::RADIUS_ROW)
                .hover(mc.hover)
                .press(mc.press)
                .on_press_tx(|s: &mut Molly, tx| s.clear_page_notes(tx))
                .child(text("Clear all").font(k.ty.ui).color(c.text_muted)),
        );
    let rows = col()
        .key("browser-notes-rows")
        .role("list")
        .label("Comments on the page")
        .w_full()
        .shrink()
        .min_h(0.0)
        .child(col().w_full().gap(theme::ITEM_GAP).children(set.notes.iter().map(|n| note_row(s, set, n, k, mc))))
        .scroll(rune::ScrollSpec::default());
    let label = if ticked < 2 { "Add to chat".to_owned() } else { format!("Add {ticked} to chat") };
    let mut add = button("browser-notes-add", label, true, true, k, mc, |s, tx| s.add_page_notes(tx));
    if ticked == 0 {
        add = add.disabled(true).opacity(0.4).help("Tick a comment to add it");
    }
    let panel = float(col(), mc)
        .key("browser-notes-list")
        .role("dialog")
        .label("Comments on the page")
        .w(width)
        .max_h((room.1 - 2.0 * GAP).clamp(120.0, 420.0))
        .padding(6.0)
        .gap(6.0)
        .radius(theme::RADIUS_OVERLAY)
        .on_press(|_: &mut Molly| {})
        .child(head)
        .child(rows)
        .child(row().w_full().justify_end().child(add));
    enters(panel, k)
}

/// One comment: whether it goes to the chat, its words, and what they're about.
fn note_row(s: &Molly, set: &Set, note: &Note, k: &Kit, mc: &theme::MollyColors) -> El {
    let c = &k.c;
    let id = note.id;
    let number = set.number(id);
    let lit = set.lit == Some(id);
    let editing = set.open.as_ref().is_some_and(|o| o.in_list && o.id == id);
    let about = format!("#{number} · {}", note.mark.label());
    let gone = whereabouts(s, note);
    let label = [Some(words_or(note)), Some(about.as_str()), gone.as_deref()]
        .into_iter()
        .flatten()
        .collect::<Vec<_>>()
        .join(", ");
    let tick = row()
        .key(format!("browser-note-tick-{id}"))
        .role("checkbox")
        .checked(note.on)
        .label(format!("Add comment {number} to the chat"))
        .size(28.0, 28.0)
        .center()
        .radius(theme::RADIUS_ROW)
        .hover(mc.hover)
        .press(mc.press)
        .on_press(move |s: &mut Molly| tick(s, id))
        .child(crate::reviewed::tick_box(Some(note.on), mc));
    // Its room is always kept, so a row's words don't move as the pointer passes.
    let remove = row()
        .key(format!("browser-note-remove-{id}"))
        .role("button")
        .label(format!("Remove comment {number}"))
        .help("Remove comment")
        .size(28.0, 28.0)
        .center()
        .radius(theme::RADIUS_ROW)
        .hover(mc.hover)
        .press(mc.press)
        .opacity(if lit { 1.0 } else { 0.0 })
        .on_press_tx(move |s: &mut Molly, tx| s.remove_page_note(id, false, tx))
        .child(icon(&icons::CLOSE, theme::ICON_DETAIL).color(c.text_muted));
    let said = if editing {
        field(set, note, k)
    } else {
        text(words_or(note).to_owned())
            .font(k.ty.ui)
            .color(if note.text.is_empty() { c.text_muted } else { c.text_base })
            .max_lines(2)
    };
    let body = col()
        .grow(1.0)
        .min_w(0.0)
        .py(5.0)
        .gap(2.0)
        .child(said)
        .child(one_line(about).font(k.ty.small).color(c.text_muted).w_full())
        .children(gone.map(|gone| one_line(gone).font(k.ty.small).color(c.text_muted).w_full()));
    let line = row()
        .key(row_key(id))
        .role("listitem")
        .label(streamer::plain(&label))
        .w_full()
        .gap(4.0)
        .items_start()
        .radius(theme::RADIUS_ROW)
        .fill(if lit || editing { mc.hover } else { mc.transparent })
        .on_hover_change(move |s: &mut Molly, inside, _| s.browser.light_note(id, inside))
        .on_focus_within_change(move |s: &mut Molly, inside, _| s.browser.light_note(id, inside))
        .child(tick)
        .child(body)
        .child(remove);
    if editing {
        return line;
    }
    line.focusable(true)
        // Inside the row, which the list's edge would cut otherwise.
        .focus_ring(2.0, -2.0, c.border_focus)
        .press_on_return()
        .press(mc.press)
        .on_press_tx(move |s: &mut Molly, tx| s.open_page_note(id, tx))
        .on_key(move |s: &mut Molly, ev, tx| row_keys(s, id, ev, tx))
}

fn words_or(note: &Note) -> &str {
    if note.text.is_empty() { "No words yet" } else { &note.text }
}

fn tick(s: &mut Molly, id: u64) {
    if let Some(note) = s.browser.set_here().and_then(|s| s.notes.iter_mut().find(|n| n.id == id)) {
        note.on = !note.on;
    }
}

/// Up and Down move between comments, Space ticks one, Delete removes it; Enter opens its words.
fn row_keys(s: &mut Molly, id: u64, ev: &rune::KeyEvent, tx: &mut Tx) -> bool {
    if ev.mods != rune::Mods::default() {
        return false;
    }
    let by: isize = match &ev.key {
        Key::Up => -1,
        Key::Down => 1,
        Key::Backspace | Key::Delete => {
            s.remove_page_note(id, true, tx);
            return true;
        }
        Key::Text(t) if t == " " => {
            tick(s, id);
            return true;
        }
        _ => return false,
    };
    let to = s.browser.notes_here().and_then(|set| {
        let at = set.notes.iter().position(|n| n.id == id)?;
        set.notes.get(at.checked_add_signed(by)?).map(|n| n.id)
    });
    if let Some(to) = to {
        tx.focus(row_key(to), true);
        tx.scroll_into_view(row_key(to));
    }
    true
}

#[cfg(test)]
mod tests {
    use rune::{Env, Key, Mods, Runtime};

    use super::*;
    use crate::browser_notes::Picture;
    use crate::browser_notes_scene as scene;
    use crate::tests::press;

    /// Molly beside a stand-in page, as one of the scenes sets it up.
    fn molly(build: fn(&mut Molly)) -> Runtime<Molly> {
        let mut s = crate::tests::hermetic();
        build(&mut s);
        let mut rt = Runtime::new(s, crate::shell::view, (1600.0, 900.0), Env::new(false, 1.0));
        rt.on_key = Some(crate::shell::on_key);
        rest(&mut rt);
        rt
    }

    fn rest(rt: &mut Runtime<Molly>) {
        for _ in 0..60 {
            rt.frame(1.0 / 60.0);
        }
    }

    fn click(rt: &mut Runtime<Molly>, key: &str) {
        rt.try_click(key).unwrap_or_else(|e| panic!("{key}: {e:?}"));
        rest(rt);
    }

    fn set(rt: &Runtime<Molly>) -> &Set {
        rt.state.browser.notes_here().expect("the page has comments")
    }

    fn ids(rt: &Runtime<Molly>) -> Vec<u64> {
        rt.state.browser.notes_here().map(|s| s.notes.iter().map(|n| n.id).collect()).unwrap_or_default()
    }

    #[test]
    fn ticked_comments_go_to_the_chat_box_together() {
        let mut rt = molly(scene::list);
        rt.update(|s, _| {
            s.browser.set_here().unwrap().notes[1].picture = Some(Picture(b"\x89PNG\r\n\x1a\n"[..].into()))
        });
        rest(&mut rt);
        click(&mut rt, "browser-notes-add");
        let sent = &rt.state.composer_context;
        assert_eq!(sent.len(), 2);
        assert_eq!(
            (sent[0].title.as_str(), sent[0].note.as_str()),
            ("button \"See the new glazes\"", "Make this the only filled button on the page")
        );
        assert_eq!(sent[1].title, "Region with 1 drawing");
        let files = rt.state.composer_files.clone();
        assert_eq!(files.len(), 1, "only the region has a picture");
        assert!(sent[1].body.ends_with(&format!("The screenshot is attached as {}.", files[0].name)));
        assert_eq!(ids(&rt), [3], "the one left out stays");
        assert!(!set(&rt).list && rt.find("browser-notes-pill").is_some());
        assert!(rt.find("composer-context-1").is_some(), "both show in the chat box");
        // Taking the chip out takes its picture with it, once the file is out too.
        rt.update(|s, _| {
            s.remove_attachment(&files[0].path);
            s.remove_context(1);
        });
        assert!(!std::path::Path::new(&files[0].path).exists());
    }

    #[test]
    fn pictures_stay_behind_when_a_chat_cannot_take_them() {
        let picture = || Some(Picture(b"\x89PNG\r\n\x1a\n"[..].into()));
        let mut rt = molly(scene::list);
        rt.update(|s, _| {
            s.threads[0].host = Some("studio".into());
            s.browser.set_here().unwrap().notes[1].picture = picture();
        });
        rest(&mut rt);
        click(&mut rt, "browser-notes-add");
        assert_eq!((rt.state.composer_context.len(), rt.state.composer_files.len()), (2, 0));
        assert!(!rt.state.composer_context[1].body.contains("screenshot"), "nothing it can't have is mentioned");
        assert!(rt.state.toast.is_some(), "and Molly says so");

        let mut rt = molly(scene::list);
        rt.update(|s, _| {
            let file = |n: usize| crate::thread::Attachment {
                path: format!("/nonexistent/{n}.txt"),
                name: format!("{n}.txt"),
                image: None,
            };
            s.composer_files = (0..crate::agent::MAX_ATTACHMENTS).map(file).collect();
            s.browser.set_here().unwrap().notes[1].picture = picture();
        });
        rest(&mut rt);
        click(&mut rt, "browser-notes-add");
        assert_eq!(rt.state.composer_context.len(), 1);
        assert_eq!(ids(&rt), [2, 3], "a comment whose picture won't fit waits with it");
        assert!(rt.state.toast.is_some());
    }

    #[test]
    fn saving_a_comment_starts_the_count() {
        let mut rt = molly(scene::card);
        assert!(rt.find("browser-note-card").is_some() && rt.find(PILL_KEY).is_none());
        let pencil = rt.find("browser-notes-draw");
        click(&mut rt, "browser-note-save");
        assert!(rt.find("browser-note-card").is_none() && rt.find(PILL_KEY).is_some());
        rest(&mut rt);
        assert_eq!(rt.find("browser-notes-draw"), pencil, "the tools stay under the pointer");
        assert_eq!(set(&rt).notes[0].text, "Make this the only filled button on the page");
        assert!(rt.state.composer_context.is_empty(), "saving sends nothing");
        assert_eq!(rt.presented_focus_key(), Some(SURFACE_KEY), "ready for the next one");
    }

    #[test]
    fn one_comment_can_go_straight_to_the_chat() {
        for by_key in [false, true] {
            let mut rt = molly(scene::card);
            if by_key {
                rt.update(|_, tx| tx.focus(NOTE_KEY, false));
                rest(&mut rt);
                let mods = if cfg!(target_os = "macos") {
                    Mods { cmd: true, ..Mods::default() }
                } else {
                    Mods { ctrl: true, ..Mods::default() }
                };
                press(&mut rt, Key::Enter, mods);
            } else {
                click(&mut rt, "browser-note-add");
            }
            assert_eq!(rt.state.composer_context.len(), 1);
            assert!(!rt.state.browser.commenting(), "with nothing left to add, comment mode ends");
        }
    }

    #[test]
    fn the_list_works_from_the_keyboard() {
        let mut rt = molly(scene::list);
        // Closing and opening again puts the keyboard on the first row.
        click(&mut rt, PILL_KEY);
        assert!(!set(&rt).list);
        click(&mut rt, PILL_KEY);
        assert_eq!(rt.presented_focus_key(), Some("browser-note-1"));
        assert_eq!(set(&rt).lit, Some(1), "its pin lights up");

        press(&mut rt, Key::Down, Mods::default());
        press(&mut rt, Key::Down, Mods::default());
        rest(&mut rt);
        assert_eq!(rt.presented_focus_key(), Some("browser-note-3"));
        assert_eq!(set(&rt).lit, Some(3));
        assert_eq!(set(&rt).ticked(), 2);
        press(&mut rt, Key::Text(" ".into()), Mods::default());
        assert_eq!(set(&rt).ticked(), 3);

        press(&mut rt, Key::Enter, Mods::default());
        rest(&mut rt);
        assert!(set(&rt).open.as_ref().is_some_and(|o| o.id == 3 && o.in_list));
        press(&mut rt, Key::Text("!".into()), Mods::default());
        press(&mut rt, Key::Enter, Mods::default());
        rest(&mut rt);
        assert_eq!(set(&rt).notes[2].text, "Show how many pieces are in it!");
        assert_eq!(rt.presented_focus_key(), Some("browser-note-3"));

        press(&mut rt, Key::Up, Mods::default());
        press(&mut rt, Key::Backspace, Mods::default());
        rest(&mut rt);
        assert_eq!(ids(&rt), [1, 3]);
        assert_eq!(rt.presented_focus_key(), Some("browser-note-3"), "the next row takes its place");

        // Out one step at a time.
        press(&mut rt, Key::Escape, Mods::default());
        assert!(!set(&rt).list && rt.state.browser.commenting());
        press(&mut rt, Key::Escape, Mods::default());
        assert!(!rt.state.browser.commenting());
        assert_eq!(ids(&rt), [1, 3], "the comments wait for next time");
        click(&mut rt, "browser-comment");
        assert!(rt.state.browser.commenting() && rt.find(PILL_KEY).is_some());
    }

    #[test]
    fn escape_drops_only_the_changes_to_an_open_comment() {
        let mut rt = molly(scene::list);
        click(&mut rt, "browser-note-1");
        press(&mut rt, Key::Text("?".into()), Mods::default());
        press(&mut rt, Key::Escape, Mods::default());
        assert!(set(&rt).open.is_none() && set(&rt).list);
        assert_eq!(set(&rt).notes[0].text, "Make this the only filled button on the page");
    }

    #[test]
    fn taken_comments_come_back_where_they_were() {
        let mut rt = molly(scene::list);
        rt.update(|s, tx| s.remove_page_note(2, false, tx));
        assert_eq!(ids(&rt), [1, 3]);
        rt.update(|s, _| assert!(s.undo_last()));
        assert_eq!(ids(&rt), [1, 2, 3]);

        rest(&mut rt);
        rt.update(|s, _| s.browser.set_here().unwrap().list = true);
        rest(&mut rt);
        click(&mut rt, "browser-notes-clear");
        assert!(ids(&rt).is_empty() && rt.find(PILL_KEY).is_none());
        rt.update(|s, _| assert!(s.undo_last()));
        assert_eq!(ids(&rt), [1, 2, 3]);
        assert!(!set(&rt).notes[2].on, "still left out");
    }

    #[test]
    fn a_closed_tabs_comments_come_back_with_its_page() {
        let mut rt = molly(scene::waiting);
        rt.update(|s, tx| {
            let tab = s.browser.active.unwrap();
            s.browser.close(tab);
            s.land_notes(Default::default(), tx);
        });
        assert!(ids(&rt).is_empty());
        assert!(rt.state.toast.as_ref().is_some_and(|t| t.undo));
        rt.update(|s, _| assert!(s.undo_last()));
        assert_eq!(ids(&rt), [1, 2, 3]);
        assert_eq!(rt.state.browser.active_tab().unwrap().url, "http://localhost:5173/");
    }

    #[test]
    fn only_a_page_takes_comments() {
        let mut b = crate::browser::Browser::default();
        assert!(b.toggle_notes().is_err() && !b.commenting());
    }

    #[test]
    fn the_count_and_card_hold_still_with_reduced_motion() {
        let mut rt = molly(scene::card);
        rt.set_system_reduced_motion(true);
        rest(&mut rt);
        rt.update(|s, tx| {
            tx.animated();
            s.save_page_note(tx);
        });
        rt.frame(0.0);
        let first = rt.find(PILL_KEY).expect("the count shows at once");
        rest(&mut rt);
        assert_eq!(rt.find(PILL_KEY), Some(first));
    }

    #[test]
    fn a_card_opens_by_its_element_and_inside_the_page() {
        let (card, room) = ((320.0, 136.0), (504.0, 748.0));
        let inside = |(x, y): (f32, f32)| x >= 0.0 && y >= 0.0 && x + card.0 <= room.0 && y + card.1 <= room.1;
        let button = place(Some([24.0, 224.0, 168.0, 40.0, 162.0, 238.0]), card, room);
        assert!(inside(button) && button.1 >= 264.0, "under a button near the top: {button:?}");
        // A tall section fills the page, so the card goes by the pin instead.
        let section = place(Some([0.0, -400.0, 504.0, 2000.0, 300.0, 500.0]), card, room);
        assert!(inside(section), "{section:?}");
        for at in
            [None, Some([-500.0, -500.0, 10.0, 10.0, -495.0, -495.0]), Some([900.0, 2000.0, 10.0, 10.0, 905.0, 2005.0])]
        {
            assert!(inside(place(at, card, room)), "{at:?}");
        }
    }
}
