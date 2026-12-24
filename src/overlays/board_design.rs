//! A design's popovers: its size and the values its page offers, a colour for what's picked in
//! it, and the pages it showed before.

use rune::{Align, El, SurfaceFit, col, el, icon, row};
use rune_kit::{ColorPicker, Hsv, Kit, Placement, Slider, TextInput};

use super::board_menus::under;
use super::context_menus::{divider, menu_row};
use crate::board::design::{self, Colored};
use crate::board::model::{CardId, Kind};
use crate::board::{BoardKey, view};
use crate::clock;
use crate::design::live::Part;
use crate::design::source::{self, Token, TokenKind};
use crate::state::Molly;
use crate::streamer::{one_line, text};
use crate::{icons, theme};

const ADJUST_W: f32 = 264.0;
/// How tall the page's own values get before they scroll.
const VALUES_H: f32 = 392.0;
const TRACK_W: f32 = 96.0;
const VALUE_W: f32 = 52.0;
const THUMB_W: f32 = 116.0;

/// The one design that's selected.
fn chosen(s: &Molly) -> Option<(BoardKey, CardId)> {
    let key = s.board_key();
    let selected = &s.boards.get(&key)?.selected;
    let id = selected.first().copied().filter(|_| selected.len() == 1)?;
    design::shown(s, key, id).map(|_| (key, id))
}

/// Its size, and a control for each value its page names.
pub fn adjust(s: &Molly, k: &Kit, dark: bool) -> Vec<El> {
    let mc = theme::colors(dark);
    let Some((key, id)) = chosen(s) else { return Vec::new() };
    let Some((card, page)) = design::shown(s, key, id) else { return Vec::new() };
    let now = design::sizes().iter().position(|(_, size, _)| *size == [card.w, card.h]);
    let sizes = row()
        .h(32.0)
        .pl(theme::GUTTER)
        .center_y()
        .child(
            text(format!("{} × {}", card.w.round(), card.h.round()))
                .font(k.ty.ui)
                .font_features([(*b"tnum", 1)])
                .color(mc.text)
                .grow(1.0),
        )
        .children(view::frames(now, &mc, |n| {
            move |s: &mut Molly, tx: &mut rune::Tx| design::resize(s, key, id, design::sizes()[n].1, tx)
        }));
    // What's worked out from the others follows them by itself.
    let mut tokens = s.designs.store.html(page).map(|html| source::tokens(&html)).unwrap_or_default();
    tokens.retain(|t| t.kind != TokenKind::Other);
    let values = (!tokens.is_empty()).then(|| {
        let rows = tokens.iter().enumerate().flat_map(|(n, token)| value_row(s, key, id, n, token, k, &mc));
        col().key("board-values").w_full().max_h(VALUES_H).scroll(rune::ScrollSpec::default()).children(rows)
    });
    let body = col().w_full().child(sizes).children(values.map(|values| [divider(&mc), values]).into_iter().flatten());
    // From inside the design it has a key of its own.
    let anchor =
        if s.boards.get(&key).is_some_and(|ui| ui.inside.is_some()) { view::ADJUST_KEY } else { view::MORE_KEY };
    under(anchor, Placement::BottomStart, "board-adjust-menu", ADJUST_W, body, k, &mc)
}

fn value_row(
    s: &Molly,
    key: BoardKey,
    id: CardId,
    n: usize,
    token: &Token,
    k: &Kit,
    mc: &theme::MollyColors,
) -> Vec<El> {
    let ui = s.boards.get(&key);
    let name = token.name.clone();
    // While it's dragged, the page is ahead of what's kept.
    let value = ui
        .and_then(|ui| ui.tuning.as_ref())
        .filter(|(tuning, _)| *tuning == name)
        .map_or(token.value.clone(), |(_, value)| value.clone());
    let line =
        || row().key(format!("board-value-{n}")).w_full().h(32.0).px(theme::GUTTER).gap(theme::GUTTER).center_y();
    let label = one_line(token.label.clone()).font(k.ty.ui).color(mc.text).min_w(0.0).grow(1.0);
    let number = |words: String| {
        text(words)
            .font(k.ty.ui_compact)
            .font_features([(*b"tnum", 1)])
            .color(mc.text_muted)
            .align(Align::End)
            .w(VALUE_W)
            .shrink_by(0.0)
    };
    let track = |now: f32, min: f32, max: f32, step: f32, unit: String| {
        let said = format!("{}{unit}", short(now));
        let mut quiet = k.clone();
        quiet.c.bg_accent = mc.text_quiet;
        let slider = Slider::new(format!("board-slide-{n}"), now)
            .range(min..=max.max(now))
            .step(step)
            .label(&token.label)
            .hide_label()
            .value_text(said.clone())
            .width(TRACK_W)
            .on_change(move |s: &mut Molly, to: f32, done| {
                design::tune(s, key, id, &name, format!("{}{unit}", short(to)), done)
            })
            .build(&quiet);
        (slider.shrink_by(0.0), number(said))
    };
    match &token.kind {
        TokenKind::Color => {
            let rgb = source::color(&value);
            let (name, was) = (token.name.clone(), value.clone());
            let what = Colored::Token(name);
            let open = ui.and_then(|ui| ui.color.as_ref()).is_some_and(|c| c.what == what);
            let swatch = el().size(18.0, 18.0).shrink_by(0.0).radius(theme::RADIUS_FULL).border(1.0, mc.pick_edge);
            let swatch = match rgb {
                Some(rgb) => swatch.fill(Hsv::from_srgb8(rgb).to_color()),
                None => swatch,
            };
            let line = line()
                .role("button")
                .label(token.label.clone())
                .focusable(true)
                .radius(theme::RADIUS_ROW)
                .hover(mc.hover)
                .press(mc.press)
                .on_press(move |s: &mut Molly| design::start_color(s, key, what.clone(), &was))
                .child(label)
                .child(swatch);
            let picker = if open { picker(s, key, id, ADJUST_W - 8.0 - 2.0 * theme::GUTTER, k) } else { None };
            std::iter::once(line).chain(picker.map(|p| row().px(theme::GUTTER).py(theme::GUTTER).child(p))).collect()
        }
        TokenKind::Length { min, max, step, unit, .. } => {
            let now = leading(&value).unwrap_or(*min);
            let (slider, said) = track(now, *min, *max, *step, unit.clone());
            vec![line().child(label).child(slider).child(said)]
        }
        TokenKind::Number { min, max, step } => {
            let now = leading(&value).unwrap_or(*min);
            let (slider, said) = track(now, *min, *max, *step, String::new());
            vec![line().child(label).child(slider).child(said)]
        }
        TokenKind::Font | TokenKind::Other => {
            let (draft, name) = (format!("board-value-{}-{id}-{n}", key.unwrap_or(0)), token.name.clone());
            let blank = rune::TextEdit::new(&value);
            let kept = draft.clone();
            let field = TextInput::new(s.window_text.get(&draft).unwrap_or(&blank))
                .height(26.0)
                .width(None)
                .label(&token.label)
                .on_edit(move |s: &mut Molly| {
                    s.window_text.entry(draft.clone()).or_insert_with(|| rune::TextEdit::new(&value))
                })
                .on_submit(move |s: &mut Molly, _| {
                    if let Some(edit) = s.window_text.remove(&kept) {
                        design::tune(s, key, id, &name, edit.text.trim().to_owned(), true)
                    }
                })
                .build(k);
            vec![line().child(label).child(field.w(TRACK_W + VALUE_W + theme::GUTTER).shrink_by(0.0))]
        }
    }
}

/// The number a CSS value begins with.
fn leading(value: &str) -> Option<f32> {
    let value = value.trim();
    let end = value
        .char_indices()
        .find(|(i, c)| !(c.is_ascii_digit() || *c == '.' || *i == 0 && matches!(c, '-' | '+')))
        .map_or(value.len(), |(i, _)| i);
    value[..end].parse().ok().filter(|v: &f32| v.is_finite())
}

/// A number as someone would write it.
fn short(v: f32) -> String {
    let said = format!("{v:.3}");
    said.trim_end_matches('0').trim_end_matches('.').to_owned()
}

fn picker(s: &Molly, key: BoardKey, id: CardId, width: f32, k: &Kit) -> Option<El> {
    let color = s.boards.get(&key)?.color.as_ref()?;
    let own = !matches!(color.what, Colored::Token(_));
    let mut swatches: Vec<Hsv> = Vec::new();
    if own {
        for (_, hsv) in design::palette(s, key, id) {
            if !swatches.iter().any(|had| had.hex() == hsv.hex()) {
                swatches.push(hsv);
            }
        }
    }
    swatches.truncate(8);
    Some(
        ColorPicker::new(color.hsv)
            .size(width, 120.0)
            .swatches(swatches)
            .inputs(&color.fields, move |s: &mut Molly| {
                let ui = s.boards.entry(key).or_default();
                &mut ui.color.get_or_insert_with(design::Coloring::plain).fields
            })
            .on_change(move |s: &mut Molly, hsv, _| design::set_color(s, key, id, hsv, false))
            .on_commit(move |s: &mut Molly, hsv, _| design::set_color(s, key, id, hsv, true))
            .on_cancel(move |s: &mut Molly, hsv, _| design::set_color(s, key, id, hsv, true))
            .build(k),
    )
}

/// A colour for the element that's picked.
pub fn color(s: &Molly, k: &Kit, dark: bool) -> Vec<El> {
    let mc = theme::colors(dark);
    let key = s.board_key();
    let Some((id, _)) = design::picked(s, key) else { return Vec::new() };
    let Some(picker) = picker(s, key, id, 208.0, k) else { return Vec::new() };
    under(
        view::COLOR_KEY,
        Placement::BottomStart,
        "board-color-menu",
        232.0,
        col().w_full().padding(theme::GUTTER).child(picker),
        k,
        &mc,
    )
}

const LOOK_W: f32 = 248.0;

/// How the picked element looks: what its words are like, what's behind it, its corners and space.
pub fn look(s: &Molly, k: &Kit, dark: bool) -> Vec<El> {
    let mc = theme::colors(dark);
    let key = s.board_key();
    let Some((_, picked)) = design::picked(s, key) else { return Vec::new() };
    let (look, [_, _, w, h]) = (&picked.look, picked.rect);
    let line = |label: &'static str| {
        row()
            .w_full()
            .h(32.0)
            .pl(theme::GUTTER)
            .pr(2.0)
            .gap(theme::GUTTER)
            .center_y()
            .child(one_line(label).font(k.ty.ui).color(mc.text).min_w(0.0).grow(1.0))
    };
    let key_for = |name: &'static str, label: &str, on: bool| {
        let button = view::strip_key(name, label, &[], &mc).role("menuitemradio").a11y_selected(on);
        theme::choice(button, on, &mc)
    };
    let ink = |on: bool| if on { mc.text } else { mc.text_muted };
    let set =
        move |prop: &'static str, to: String| move |s: &mut Molly| design::restyle(s, key, prop, to.clone(), true);

    let weight = look.words.then(|| {
        line("Weight").children(
            [(400, "Regular"), (500, "Medium"), (600, "Semibold"), (700, "Bold")].into_iter().enumerate().map(
                |(n, (weight, label))| {
                    let on = look.weight == weight;
                    key_for(["board-look-400", "board-look-500", "board-look-600", "board-look-700"][n], label, on)
                        .on_press(set("font-weight", weight.to_string()))
                        .child(
                            text("A")
                                .font(rune::TextStyle { size: 14.0, weight: f32::from(weight), ..k.ty.ui })
                                .color(ink(on)),
                        )
                },
            ),
        )
    });
    let align = (look.words && !look.run).then(|| {
        line("Align").children(
            [
                ("left", &icons::ALIGN_LEFT, "Left"),
                ("center", &icons::ALIGN_CENTER, "Center"),
                ("right", &icons::ALIGN_RIGHT, "Right"),
            ]
            .into_iter()
            .enumerate()
            .map(|(n, (align, glyph, label))| {
                let on = look.align == align;
                key_for(["board-look-left", "board-look-center", "board-look-right"][n], label, on)
                    .on_press(set("text-align", align.into()))
                    .child(icon(glyph, theme::ICON_TOOL).color(ink(on)))
            }),
        )
    });
    // Of words, the strip has the colour of the letters.
    let back = (look.words && !look.art).then(|| {
        let was = look.back.clone();
        let clear = look.back.contains("rgba(") && look.back.trim_end().ends_with(", 0)");
        let swatch = el().size(18.0, 18.0).mr(5.0).shrink_by(0.0).radius(theme::RADIUS_FULL).border(1.0, mc.pick_edge);
        let swatch = match source::color(&look.back).filter(|_| !clear) {
            Some(rgb) => swatch.fill(Hsv::from_srgb8(rgb).to_color()),
            None => swatch,
        };
        line("Background")
            .key("board-look-back")
            .role("button")
            .label("Background")
            .focusable(true)
            .radius(theme::RADIUS_ROW)
            .hover(mc.hover)
            .press(mc.press)
            .on_press(move |s: &mut Molly| {
                design::start_color(s, key, Colored::Back, &was);
                s.overlay = Some(crate::state::Overlay::BoardColor);
            })
            .child(swatch)
    });

    // A length, with the next one down and up to either side.
    let stepper =
        |label: &'static str, names: [&'static str; 2], said: String, prop: &'static str, to: [Option<String>; 2]| {
            let [less, more] = to;
            let end = |name, glyph, label: String, to: Option<String>| {
                let button = view::strip_key(name, &label, &[], &mc).disabled(to.is_none()).child(
                    icon(glyph, theme::ICON_DETAIL).color(if to.is_some() { mc.text_muted } else { mc.text_quiet }),
                );
                match to {
                    Some(to) => button.on_press(set(prop, to)),
                    None => button,
                }
            };
            line(label)
                .child(end(names[0], &icons::MINUS, format!("Less {}", label.to_lowercase()), less))
                .child(
                    text(said)
                        .font(k.ty.ui_compact)
                        .font_features([(*b"tnum", 1)])
                        .color(mc.text_muted)
                        .align(Align::Center)
                        .w(VALUE_W)
                        .shrink_by(0.0),
                )
                .child(end(names[1], &icons::PLUS, format!("More {}", label.to_lowercase()), more))
        };
    let px = |v: f32| format!("{}px", short(v));
    let round = look.corner.is_some_and(|c| c > 0.0 && c >= w.min(h) / 2.0);
    let said = if round { "Round".into() } else { look.corner.map_or("Mixed".into(), short) };
    let corners = stepper(
        "Corners",
        ["board-look-corner-less", "board-look-corner-more"],
        said,
        "border-radius",
        [false, true].map(|up| design::rounder(look.corner, w.min(h), up).map(px)),
    );
    let inside = (!look.run && !look.art).then(|| {
        let [top, right, foot, left] = look.inside;
        let said = if top != foot || right != left {
            "Mixed".into()
        } else if top == right {
            short(top)
        } else {
            format!("{}, {}", short(top), short(right))
        };
        stepper(
            "Space inside",
            ["board-look-inside-less", "board-look-inside-more"],
            said,
            "padding",
            [false, true].map(|wider| design::inset(look.inside, wider).map(design::sides)),
        )
    });
    let between = look.between.map(|now| {
        stepper(
            "Space between",
            ["board-look-between-less", "board-look-between-more"],
            short(now),
            "gap",
            [false, true].map(|up| design::step(now, up).map(px)),
        )
    });
    let body = col()
        .w_full()
        .children(weight)
        .children(align)
        .child(corners)
        .children(inside)
        .children(between)
        .children(back);
    under(view::LOOK_KEY, Placement::BottomStart, "board-look-menu", LOOK_W, body, k, &mc)
}

/// What can be done with the picked element whole.
pub fn part(s: &Molly, k: &Kit, dark: bool) -> Vec<El> {
    let mc = theme::colors(dark);
    let key = s.board_key();
    let Some((_, picked)) = design::picked(s, key) else { return Vec::new() };
    let ours = picked.n.is_some();
    let item = |name, glyph: &'static rune::Icon, label: &str, keys: Option<&'static str>, part: Part| {
        menu_row(name, glyph, label, keys, false, part == Part::Remove, k, &mc, move |s| {
            design::rearrange(s, key, part)
        })
    };
    let [before, after] = if picked.across {
        [("Move left", &icons::ARROW_LEFT), ("Move right", &icons::ARROW_RIGHT)]
    } else {
        [("Move up", &icons::ARROW_UP), ("Move down", &icons::ARROW_DOWN)]
    };
    let around = picked.around.then(|| {
        menu_row(
            "board-part-around",
            &icons::GROUP,
            "Select what’s around it",
            None,
            false,
            false,
            k,
            &mc,
            move |s| {
                s.overlay = None;
                design::pick_around(s, key);
            },
        )
    });
    let whole = ours.then(|| {
        let moves = [
            picked.before.map(|_| item("board-part-before", before.1, before.0, None, Part::Before)),
            picked.after.map(|_| item("board-part-after", after.1, after.0, None, Part::After)),
        ];
        moves.into_iter().flatten().chain([
            item("board-part-copy", &icons::DUPLICATE, "Duplicate", Some("⌘D"), Part::Copy),
            divider(&mc),
            item("board-part-remove", &icons::TRASH, "Delete", Some("⌫"), Part::Remove),
        ])
    });
    let between = (around.is_some() && whole.is_some()).then(|| divider(&mc));
    let body = col().w_full().children(around).children(between).children(whole.into_iter().flatten());
    under(view::PART_KEY, Placement::BottomStart, "board-part-menu", 216.0, body, k, &mc)
}

/// The pages a design showed before, the latest first.
pub fn versions(s: &Molly, k: &Kit, dark: bool) -> Vec<El> {
    let mc = theme::colors(dark);
    let Some((key, id)) = chosen(s) else { return Vec::new() };
    let Some((card, _)) = design::shown(s, key, id) else { return Vec::new() };
    let Kind::Design { was, .. } = &card.kind else { return Vec::new() };
    let (size, now) = ([card.w, card.h], clock::now());
    let tall = (THUMB_W * card.h / card.w).clamp(56.0, 168.0);
    let thumbs: Vec<El> = was
        .iter()
        .rev()
        .take(view::VERSIONS)
        .enumerate()
        .map(|(n, page)| {
            let when = s
                .designs
                .store
                .made(page)
                .map(|at| match crate::pull_requests::ago(at, now).as_str() {
                    "now" => "Just now".to_owned(),
                    ago if ago.starts_with(|c: char| c.is_ascii_digit()) => format!("{ago} ago"),
                    ago => ago.to_owned(),
                })
                .unwrap_or_default();
            let picture = s.designs.store.pictured(page, size).map(|(path, [w, h])| {
                let image = s.picture(&path, THUMB_W.max(tall) * 2.0);
                row().absolute(0.0, 0.0).size(THUMB_W, THUMB_W * h / w).pixels_fit(image.pixels(), SurfaceFit::Fill)
            });
            let page = page.clone();
            col()
                .key(format!("board-version-{n}"))
                .role("menuitem")
                .label(format!("Version from {}", when.to_lowercase()))
                .focusable(true)
                .padding(4.0)
                .gap(4.0)
                .radius(theme::RADIUS_ROW)
                .hover(mc.hover)
                .press(mc.press)
                .on_press(move |s: &mut Molly| {
                    s.overlay = None;
                    design::go_back(s, key, id, page.clone())
                })
                .child(
                    el().size(THUMB_W, tall)
                        .radius(theme::RADIUS_MARK)
                        .fill(mc.card_panel)
                        .child(
                            el().size(THUMB_W, tall)
                                .radius(theme::RADIUS_MARK)
                                .clip_rounded(theme::RADIUS_MARK)
                                .children(picture),
                        )
                        .child(
                            el().pin(Some(0.0), Some(0.0), Some(0.0), Some(0.0))
                                .radius(theme::RADIUS_MARK)
                                .border(1.0, mc.card_edge)
                                .inert(),
                        ),
                )
                .child(text(when).font(k.ty.small).color(mc.text_muted))
        })
        .collect();
    let across = thumbs.len().clamp(1, 3);
    let mut lines = col().w_full();
    let mut thumbs = thumbs.into_iter().peekable();
    while thumbs.peek().is_some() {
        lines = lines.child(row().children(thumbs.by_ref().take(across).collect::<Vec<_>>()));
    }
    let body = lines.max_h(VALUES_H).scroll(rune::ScrollSpec::default());
    under(
        view::MORE_KEY,
        Placement::BottomStart,
        "board-versions",
        across as f32 * (THUMB_W + 8.0) + 10.0,
        body,
        k,
        &mc,
    )
}
