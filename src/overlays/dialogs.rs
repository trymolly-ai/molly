//! Quiet modal dialogs on a popover card (hairline edge, radius 10): Delete Chat Confirmation.

use crate::streamer::{self, one_line, text};
use rune::{El, col, icon, row};
use rune_kit::Kit;

use crate::state::Molly;
use crate::{icons, theme};

thread_local! {
    /// The left edge and width of the page beside the sidebar, and the window's width, for the
    /// dialog being built.
    pub(super) static PAGE: std::cell::Cell<([f32; 2], f32)> = const { std::cell::Cell::new(([0.0; 2], 0.0)) };
}

/// The left edge and width of a dialog's card, at most `width` wide and `inset` from the window's
/// sides: over the middle of the page, which is where the eye takes the middle to be while the
/// sidebar is open. A page too narrow for the card lends it the room beside.
pub(super) fn over_page(width: f32, inset: f32) -> [f32; 2] {
    let ([left, page], window) = PAGE.get();
    let card = width.min(window - 2.0 * inset).max(0.0);
    let furthest = (window - inset - card).max(inset);
    [(left + (page - card) / 2.0).clamp(inset, furthest), card]
}

/// The least room between a dialog and the window's edges.
pub(super) const INSET: f32 = 24.0;

/// A dialog to read or fill in, with a close button in its corner.
pub(crate) fn modal_frame(
    key: &'static str,
    title: String,
    width: f32,
    k: &Kit,
    mc: &theme::MollyColors,
    body: El,
    footer: impl Into<Option<El>>,
) -> El {
    frame(key, title, width, k, mc, body, footer.into(), true)
}

/// A question. The answer that changes nothing also closes it, so it has no close button.
pub(crate) fn question(
    key: &'static str,
    title: String,
    width: f32,
    k: &Kit,
    mc: &theme::MollyColors,
    body: El,
    answers: El,
) -> El {
    frame(key, title, width, k, mc, body, Some(answers), false)
}

fn frame(
    key: &'static str,
    title: String,
    width: f32,
    k: &Kit,
    mc: &theme::MollyColors,
    body: El,
    footer: Option<El>,
    closes: bool,
) -> El {
    let c = &k.c;
    let label = streamer::plain(&title).into_owned();
    // Title, body and actions share one 16pt inset and no rules between them: the card's own
    // hairline is the only line (one quiet surface, no nested boxes).
    // A question names what it's about in full, over as many lines as that takes.
    let title = if closes { one_line(title) } else { text(title).wrap() };
    let header = row()
        .w_full()
        .min_h(44.0)
        .pl(16.0)
        .pr(if closes { 8.0 } else { 16.0 })
        .py(if closes { 0.0 } else { 12.0 })
        .gap(8.0)
        .center_y()
        .child(title.font(k.ty.ui_medium).color(c.text_base).grow(1.0).shrink().min_w(0.0))
        .children(closes.then(|| {
            row()
                .key(format!("{key}-close"))
                .role("button")
                .label("Close dialog")
                .focusable(true)
                .size(28.0, 28.0)
                .radius(theme::RADIUS_ROW)
                .center()
                .hover(mc.hover)
                .press(mc.press)
                .on_press(|s: &mut Molly| s.overlay = None)
                .child(icon(&icons::CLOSE, 14.0).color(c.text_muted))
        }));

    let body =
        col().w_full().min_h(0.0).shrink().px(16.0).pt(2.0).pb(if footer.is_some() { 8.0 } else { 16.0 }).child(body);
    // With large text in a small window, what a question says scrolls and its answers go under each
    // other, so both stay in sight.
    let (body, footer) = if closes {
        (body, footer)
    } else {
        (
            body.scroll(rune::ScrollSpec::default()),
            footer.map(|answers| answers.flex_wrap().justify_end().shrink().min_w(0.0)),
        )
    };

    modal_card(
        key,
        label,
        width,
        mc,
        [header, body].into_iter().chain(footer.map(|actions| {
            row().w_full().shrink_by(0.0).px(16.0).pt(8.0).pb(16.0).gap(8.0).center_y().justify_end().child(actions)
        })),
    )
}

/// The dialog's card and scrim alone, for one whose words say what it is without a heading.
pub(crate) fn modal_card(
    key: &'static str,
    label: String,
    width: f32,
    mc: &theme::MollyColors,
    parts: impl IntoIterator<Item = El>,
) -> El {
    let [left, width] = over_page(width, INSET);
    let card = col()
        .key(key)
        .role("dialog")
        .label(label)
        // Focus can't fall behind the dialog; Esc or a click outside closes it.
        .modal(true, crate::second_press::dismiss)
        .on_any_press(crate::second_press::note)
        .w(width)
        .shrink()
        .min_h(0.0)
        .radius(theme::RADIUS_PANEL)
        .fill(mc.popover_bg)
        .border(1.0, mc.card_edge)
        .box_shadow(mc.elevation.modal_contact)
        .box_shadow(mc.elevation.modal_ambient)
        .on_press(|_: &mut Molly| {})
        .children(parts);

    let place = col()
        .key(format!("{key}-backdrop"))
        .pin(Some(0.0), Some(0.0), Some(0.0), Some(0.0))
        .items_start()
        .justify_center()
        .pl(left)
        .py(INSET)
        .on_press(|s: &mut Molly| s.overlay = None);
    crate::motion::dialog(place, mc.scrim, card)
}

/// The one secondary button: a faint ink fill, no border, so it reads as a control on any
/// surface (page, card, popover) without boxing it in. Hover and press stack on the fill.
pub(crate) fn quiet_button(
    key: impl Into<String>,
    label: impl Into<String>,
    mc: &theme::MollyColors,
    on_press: impl Fn(&mut Molly) + 'static,
) -> El {
    quiet_shell(key, label, mc).on_press(on_press).hover(mc.hover).press(mc.press)
}

/// `quiet_button`'s look without its states, for callers that add their own (busy, glyphs).
pub(crate) fn quiet_shell(key: impl Into<String>, label: impl Into<String>, mc: &theme::MollyColors) -> El {
    let label: String = label.into();
    row()
        .key(key.into())
        .role("button")
        .label(streamer::plain(&label))
        .focusable(true)
        .h(28.0)
        .px(12.0)
        .gap(8.0)
        .center()
        .radius(theme::RADIUS_ROW)
        .fill(mc.hover)
}

/// `quiet_shell` for a button that copies: the icon before its words turns into a check once
/// `Morphs::answer` names its key. The caller adds the press.
pub(crate) fn quiet_copy(s: &Molly, key: impl Into<String>, label: &str, k: &Kit, mc: &theme::MollyColors) -> El {
    let key = key.into();
    let glyph = s.morphs.answering(key.clone(), &icons::COPY, theme::ICON_ROW, [mc.text_muted, mc.text]);
    quiet_shell(key, label, mc)
        .hover(mc.hover)
        .press(mc.press)
        .child(glyph)
        .child(text(label.to_owned()).font(k.ty.ui).color(k.c.text_base))
}

/// A `quiet_button` showing its label (and an optional leading glyph).
pub(crate) fn quiet_labeled(
    key: impl Into<String>,
    label: impl Into<String>,
    k: &Kit,
    mc: &theme::MollyColors,
    on_press: impl Fn(&mut Molly) + 'static,
) -> El {
    let label = label.into();
    quiet_button(key, label.clone(), mc, on_press).child(text(label).font(k.ty.ui).color(k.c.text_base))
}

/// The one button for pages, settings and dialogs: `primary` is the light key for the main
/// action; otherwise the quiet ink-filled button.
pub(crate) fn action_btn(
    key: String,
    label: String,
    primary: bool,
    k: &Kit,
    mc: &theme::MollyColors,
    on_press: impl Fn(&mut Molly) + 'static,
) -> El {
    if primary {
        primary_shell(key, label.clone(), false, k, mc).on_press(on_press)
    } else {
        quiet_labeled(key, label, k, mc, on_press)
    }
}

/// The primary key's look and states, without its action.
pub(crate) fn primary_shell(
    key: impl Into<String>,
    label: String,
    danger: bool,
    k: &Kit,
    mc: &theme::MollyColors,
) -> El {
    row()
        .key(key.into())
        .role("button")
        .label(streamer::plain(&label))
        .focusable(true)
        .h(28.0)
        .px(12.0)
        .center()
        .radius(theme::RADIUS_ROW)
        .fill(if danger { mc.danger_bg } else { mc.primary_key })
        .hover(if danger { mc.danger_hover } else { mc.primary_key_hover })
        .press(if danger { mc.danger_press } else { mc.primary_key_press })
        .child(text(label).font(k.ty.ui_medium).color(if danger { mc.on_danger } else { mc.primary_key_fg }))
}

pub(crate) fn secondary_btn(
    key: &'static str,
    label: &'static str,
    k: &Kit,
    mc: &theme::MollyColors,
    on_press: impl Fn(&mut Molly) + 'static,
) -> El {
    quiet_labeled(key, label, k, mc, on_press)
}

pub(crate) fn primary_btn(
    key: &'static str,
    label: &'static str,
    danger: bool,
    k: &Kit,
    mc: &theme::MollyColors,
    on_press: impl Fn(&mut Molly) + 'static,
) -> El {
    primary_shell(key, label.to_owned(), danger, k, mc).on_press(on_press)
}

/// Asked when Molly is closed while its last changes can't be saved.
pub fn confirm_quit(k: &Kit, dark: bool) -> El {
    let mc = theme::colors(dark);
    let body = text("Molly can’t write to its folder, most often because the disk is full. Make some room and it saves by itself. If you quit now, what changed since the last save is lost.")
        .font(k.ty.ui).color(k.c.text_muted).wrap();
    let quit = primary_shell("confirm-quit-ok", "Quit without saving".to_owned(), true, k, &mc)
        .on_press_tx(|_: &mut Molly, tx| tx.quit());
    let footer = row()
        .gap(8.0)
        .child(secondary_btn("confirm-quit-cancel", "Keep Molly open", k, &mc, |s| s.overlay = None))
        .child(quit);
    question("dialog-confirm-quit", "Your latest changes aren’t saved".to_owned(), 400.0, k, &mc, body, footer)
}

pub fn confirm_delete(s: &Molly, id: usize, k: &Kit, dark: bool) -> El {
    let mc = theme::colors(dark);
    let title =
        s.threads.iter().find(|t| t.id == id).map(|t| t.title.clone()).unwrap_or_else(|| "this chat".to_owned());

    let body = text("Its messages can’t be brought back.").font(k.ty.ui).color(k.c.text_muted).wrap();

    let footer = row()
        .gap(8.0)
        .child(secondary_btn("confirm-del-cancel", "Cancel", k, &mc, |s| {
            s.overlay = None;
        }))
        .child(primary_btn("confirm-del-ok", "Delete chat", true, k, &mc, move |s| {
            let next = crate::pages::settings::beside_archived(s, id);
            s.delete_thread(id);
            // In Settings the keyboard goes on with the list, as the row it was on is gone.
            if next.is_some() && s.threads.iter().all(|t| t.id != id) {
                s.next_focus = next;
            }
        }));

    question("dialog-confirm-delete", format!("Delete “{title}”?"), 400.0, k, &mc, body, footer)
}
