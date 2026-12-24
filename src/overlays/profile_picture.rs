//! The profile picture as a key that changes it, and the popover it opens: Molly's drawn
//! pictures and a photo of your own, then the photo behind a circle to be placed.

use rune::{El, Key, KeyEvent, Phase, SurfaceFit, col, el, icon, row, text};
use rune_kit::{Kit, Placement, Slider, Spinner, popover, scrim};

use super::dialogs::{primary_btn, quiet_shell};
use crate::avatar::Drawn;
use crate::icons;
use crate::profile_picture::{CHOOSE_KEY, CIRCLE, Crop, ERROR_KEY, STAGE_KEY};
use crate::state::{Molly, Overlay};
use crate::theme::{self, GUTTER, MollyColors};

/// The key's side.
const KEY: f32 = 40.0;
const PADDING: f32 = 1.5 * GUTTER;
/// What the padding leaves: two keys side by side with whole labels.
const INNER: f32 = 240.0;
const HALF: f32 = (INNER - GUTTER) / 2.0;
/// The picture as it is now, shown large.
const LARGE: f32 = 100.0;
/// The drawn pictures: a circle, and the room its ring takes around it.
const COLUMNS: usize = 4;
const CELL: f32 = 6.0 * GUTTER;
const RING: f32 = 2.0;
/// Placing a photo takes exactly the room the pictures do, so the popover never changes size
/// around the pointer. The slider and its gap come off the picture and the grid.
const BODY: f32 = LARGE + 2.0 * GUTTER + 2.0 * CELL + GUTTER;
const SLIDER: f32 = 28.0;
const STAGE: f32 = BODY - SLIDER - GUTTER;
/// How much of the photo shows outside the circle.
const OUTSIDE: f32 = 0.38;
/// Under this the popover has no room above or below its picture, and opens beside it.
const SHORT: f32 = 640.0;
/// Under this it has none beside it either, and opens below.
const NARROW: f32 = INNER + 2.0 * PADDING + 13.0 * GUTTER;

/// The picture as a key: a quiet pencil comes up over it, and an image file can be dropped on it.
pub fn key(s: &Molly, id: &'static str) -> El {
    let open = s.overlay == Some(Overlay::ProfilePicture(id));
    let dropping = s.picture.drop_over == Some(id);
    let lit = open || dropping;
    let key = el()
        .key(id)
        .role("button")
        .label("Change picture")
        .help("Change picture")
        .expanded(open)
        .size(KEY, KEY)
        .radius(theme::RADIUS_FULL)
        .focusable(true)
        .press_on_return()
        .hover_group()
        .press_scale(0.96)
        .on_press(move |s: &mut Molly| s.toggle_overlay(Overlay::ProfilePicture(id)))
        .child(crate::avatar::build(s, KEY))
        .child(
            glass(
                icon(if dropping { &icons::IMAGE } else { &icons::PENCIL }, theme::ICON_TOOL)
                    .color(theme::on_picture().1),
            )
            .group_opacity(if lit { 1.0 } else { 0.0 }, 1.0),
        );
    takes_photo(key, id)
}

/// Dark glass over a picture, with `mark` in its middle.
fn glass(mark: El) -> El {
    row()
        .pin(Some(0.0), Some(0.0), Some(0.0), Some(0.0))
        .center()
        .radius(theme::RADIUS_FULL)
        .a11y_hidden()
        .fill(theme::on_picture().0)
        .child(mark)
}

/// Takes a photo dropped on it. A file that isn't one is answered in the popover.
fn takes_photo(target: El, id: &'static str) -> El {
    target
        .on_drop_files(move |s: &mut Molly, files: &[std::path::PathBuf], tx| {
            let Some(file) = files.first() else { return };
            if !matches!(s.overlay, Some(Overlay::ProfilePicture(_))) {
                s.overlay = Some(Overlay::ProfilePicture(id));
            }
            tx.animated();
            s.picture.by_key = false;
            s.open_photo(file.clone());
        })
        .on_drop_hover(move |s: &mut Molly, over, _| s.picture.drop_over = over.then_some(id))
}

pub fn build(s: &Molly, anchor: &'static str, k: &Kit, dark: bool) -> Vec<El> {
    let mc = theme::colors(dark);
    let step = match &s.picture.crop {
        Some(crop) => place(s, crop, k, &mc),
        None => choose(s, k, &mc),
    };
    // A sentence at the bottom moves nothing above it.
    let error =
        s.picture.error.as_ref().map(|why| {
            text(why.clone()).key(ERROR_KEY).role("alert").font(k.ty.text_small).color(mc.danger_text).wrap()
        });
    let card = col()
        .key("picture-card")
        .role("dialog")
        .label("Profile picture")
        .modal(true, crate::second_press::dismiss)
        .on_any_press(crate::second_press::note_in_menu)
        .focus_return(anchor)
        .w(INNER + 2.0 * PADDING)
        // Concentric with the keys in its corners.
        .radius(theme::RADIUS_ROW + PADDING)
        .fill(mc.popover_bg)
        .border(1.0, mc.card_edge)
        .box_shadow(mc.elevation.modal_contact)
        .box_shadow(mc.elevation.modal_ambient)
        .child(popover::fit_scroll(col().w_full().padding(PADDING).gap(1.5 * GUTTER).children(step).children(error)));
    let beside = s.viewport.get().1 < SHORT && s.viewport.get().0 >= NARROW;
    vec![
        scrim("picture-scrim", |s: &mut Molly| s.overlay = None),
        popover::anchored(
            k,
            takes_photo(card, "picture-card"),
            anchor,
            if beside { Placement::RightStart } else { Placement::BottomStart },
            GUTTER,
        ),
    ]
}

// ── The pictures ──

fn choose(s: &Molly, k: &Kit, mc: &MollyColors) -> Vec<El> {
    let chosen = &s.settings.profile_picture;
    let mark = |mark: El| glass(mark).animated_changes();
    let large = el().size(LARGE, LARGE).child(crate::avatar::build(s, LARGE)).children(
        if s.picture.drop_over == Some("picture-card") {
            Some(mark(icon(&icons::IMAGE, theme::ICON_TOOL).color(theme::on_picture().1)))
        } else {
            // Most photos open before it would show.
            s.picture.opening.then(|| {
                mark(Spinner::new().size(theme::ICON_TOOL).color(theme::on_picture().1).build(k)).enter_delay(0.25)
            })
        },
    );
    let name = s.profile_display_name();
    let rows = Drawn::ALL.chunks(COLUMNS).map(|drawn| {
        row().gap(GUTTER).children(
            drawn.iter().map(|&drawn| option(drawn, chosen.photo.is_none() && chosen.drawn == drawn, &name, mc)),
        )
    });
    let drawn = col()
        .key("picture-drawn")
        .role("radiogroup")
        .label("Molly’s pictures")
        .focus_group()
        .gap(GUTTER)
        .on_key(|s: &mut Molly, ev: &KeyEvent, tx| {
            let Some(at) = Drawn::ALL.iter().position(|&d| tx.focus_within(&option_key(d))) else { return false };
            let Some(to) = step(at, &ev.key) else { return false };
            tx.focus(option_key(to), true);
            // Radios choose as the focus moves. Over a photo it only moves, so passing through
            // never costs the photo; Space chooses.
            if s.settings.profile_picture.photo.is_none() {
                s.choose_drawn(to);
            }
            true
        })
        .children(rows);
    let photo = press(quiet_shell(CHOOSE_KEY, "Choose photo", mc), mc)
        .busy(s.picture.opening)
        .on_press_tx(|s: &mut Molly, tx| {
            s.picture.by_key = tx.focus_within(CHOOSE_KEY);
            s.choose_photo(tx);
        })
        .child(text("Choose photo").font(k.ty.ui).color(k.c.text_base));
    let keys = if chosen.photo.is_some() {
        row().w_full().gap(GUTTER).child(photo.w(HALF)).child(
            press(quiet_shell("picture-remove", "Remove photo", mc), mc)
                .w(HALF)
                .on_press_tx(|s: &mut Molly, tx| {
                    let by_key = tx.focus_within("picture-remove");
                    s.remove_photo(by_key);
                })
                .child(text("Remove photo").font(k.ty.ui).color(k.c.text_base)),
        )
    } else {
        row().w_full().child(photo.w_full())
    };
    vec![col().w_full().h(BODY).gap(2.0 * GUTTER).items_center().child(large).child(drawn), keys]
}

/// A key a click leaves without the focus, so its ring only shows for who came by keyboard.
fn press(key: El, mc: &MollyColors) -> El {
    key.px(0.0).keyboard_focus_only().press_on_return().hover(mc.hover).press(mc.press)
}

/// Where a key goes from the picture at `at`: along them and around, or to the other row.
fn step(at: usize, key: &Key) -> Option<Drawn> {
    let all = Drawn::ALL.len();
    let to = match key {
        Key::Left => (at + all - 1) % all,
        Key::Right => (at + 1) % all,
        Key::Up | Key::Down => (at + COLUMNS) % all,
        Key::Home => 0,
        Key::End => all - 1,
        _ => return None,
    };
    Some(Drawn::ALL[to])
}

fn option_key(drawn: Drawn) -> String {
    format!("picture-{drawn:?}")
}

fn option(drawn: Drawn, on: bool, name: &str, mc: &MollyColors) -> El {
    let ring = el()
        .pin(Some(0.0), Some(0.0), Some(0.0), Some(0.0))
        .radius(theme::RADIUS_FULL)
        .border(RING, if on { mc.text } else { mc.transparent });
    row()
        .key(option_key(drawn))
        .role("radio")
        .label(drawn.label())
        .help(drawn.label())
        .checked(on)
        .focusable(true)
        .keyboard_focus_only()
        .focus_selected(on)
        .press_on_return()
        .size(CELL, CELL)
        .center()
        .radius(theme::RADIUS_FULL)
        .hover(mc.hover)
        .press(mc.press)
        .on_press(move |s: &mut Molly| s.choose_drawn(drawn))
        .child(drawn.build(name, KEY))
        .child(ring)
}

// ── Placing a photo ──

/// Changes the photo's place, when there's still one to place.
fn placed(s: &mut Molly, change: impl FnOnce(&mut Crop)) {
    if let Some(crop) = s.picture.crop.as_mut().filter(|_| !s.picture.saving) {
        change(crop);
    }
}

fn place(s: &Molly, crop: &Crop, k: &Kit, mc: &MollyColors) -> Vec<El> {
    let (left, top) = ((INNER - CIRCLE) / 2.0, (STAGE - CIRCLE) / 2.0);
    let [x, y, w, h] = crop.points();
    // The same photo twice, both moved by one place: faint all over, and whole in the circle.
    let photo = || el().absolute(x, y).size(w, h).pixels_fit(&crop.pixels, SurfaceFit::Fill).live_rect(&crop.place);
    let circle = || el().absolute(left, top).size(CIRCLE, CIRCLE);
    let stage = el()
        .key(STAGE_KEY)
        .role("group")
        .label("Photo in its circle")
        .description("Drag the photo or use the arrow keys to move it. Scroll, or press plus and minus, to zoom.")
        .w_full()
        .h(STAGE)
        .radius(theme::RADIUS_ROW)
        .focusable(true)
        .cursor(rune::Cursor::Grab)
        .on_drag(|s: &mut Molly, d: &mut rune::Drag, tx| {
            placed(s, |crop| match d.phase {
                Phase::Down => crop.hold(),
                Phase::Up if d.cancelled() => crop.let_go(true),
                _ => crop.drag([d.dx, d.dy]),
            });
            tx.live_only();
        })
        .on_wheel(move |s: &mut Molly, e, _| {
            // A notch of a wheel is a long way in points, and a fifth closer. Coasting after the
            // fingers lift would zoom on past what they asked for.
            let rate = if e.precise { 0.006 } else { 0.0016 };
            if !e.momentum {
                placed(s, |crop| crop.zoom_by((e.dy * rate).exp(), [e.x - INNER / 2.0, e.y - STAGE / 2.0]));
            }
            true
        })
        .on_magnify(move |s: &mut Molly, e, _| {
            placed(s, |crop| crop.zoom_by(1.0 + e.delta, [e.x - INNER / 2.0, e.y - STAGE / 2.0]));
            true
        })
        .on_key(|s: &mut Molly, ev: &KeyEvent, _| {
            let step = if ev.mods.shift { 2.0 * GUTTER } else { GUTTER / 4.0 };
            let by = match &ev.key {
                Key::Left => [-step, 0.0],
                Key::Right => [step, 0.0],
                Key::Up => [0.0, -step],
                Key::Down => [0.0, step],
                Key::Text(t) if t == "+" || t == "=" => {
                    placed(s, |crop| crop.zoom_by(1.1, [0.0; 2]));
                    return true;
                }
                Key::Text(t) if t == "-" => {
                    placed(s, |crop| crop.zoom_by(1.0 / 1.1, [0.0; 2]));
                    return true;
                }
                _ => return false,
            };
            placed(s, |crop| crop.nudge(by));
            true
        })
        // Clipped inside, so the focus ring around it isn't.
        .child(
            el().w_full()
                .h_full()
                .radius(theme::RADIUS_ROW)
                .clip_rounded(theme::RADIUS_ROW)
                .fill(mc.card_panel)
                .child(circle().opacity(OUTSIDE).child(photo()))
                .child(circle().radius(theme::RADIUS_FULL).clip_rounded(theme::RADIUS_FULL).child(photo())),
        );
    // Tracks fill in ink: orange is kept for the one thing to act on.
    let mut quiet = k.clone();
    quiet.c.bg_accent = mc.text_quiet;
    let size = |size: f32| {
        row()
            .size(theme::ICON_TOOL, SLIDER)
            .center()
            .a11y_hidden()
            .child(icon(&icons::IMAGE, size).color(mc.text_quiet))
    };
    let zoom = row()
        .w_full()
        .h(SLIDER)
        .gap(GUTTER)
        .center_y()
        .child(size(theme::ICON_DETAIL))
        .child(
            row().grow(1.0).min_w(0.0).child(
                Slider::new("picture-zoom", crop.slide())
                    .range(0.0..=1.0)
                    .keyboard_step(0.05)
                    .label("Zoom")
                    .hide_label()
                    .value_text(format!("{}%", (crop.zoom() * 100.0).round()))
                    .fill()
                    .on_change(|s: &mut Molly, at, _| placed(s, |crop| crop.slide_to(at)))
                    .build(&quiet),
            ),
        )
        .child(size(theme::ICON_TOOL));
    let cancel = press(quiet_shell("picture-cancel", "Cancel", mc), mc)
        .w(HALF)
        .on_press_tx(|s: &mut Molly, tx| {
            let by_key = tx.focus_within("picture-cancel");
            s.leave_photo(by_key);
        })
        .child(text("Cancel").font(k.ty.ui).color(k.c.text_base));
    let accept = primary_btn("picture-use", "Use photo", false, k, mc, Molly::use_photo)
        .w(HALF)
        .keyboard_focus_only()
        .default_button()
        .busy(s.picture.saving);
    vec![
        col().w_full().h(BODY).gap(GUTTER).child(stage).child(zoom),
        row().w_full().gap(GUTTER).child(cancel).child(accept),
    ]
}
