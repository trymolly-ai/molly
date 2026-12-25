//! Theme samples built from the same pane, composer and sidebar colors as the app.
use rune::{El, col, el, icon, row, text};
use rune_kit::{Kit, TextInput};

use super::choice::{Choice, choice_row};
use super::{does, icon_action, press_row, setting_group, setting_row, switch_row};
use crate::overlays::dialogs::quiet_labeled;
use crate::segmented::{self, SegOption};
use crate::state::{ColorMode, Molly};
use crate::theme_reveal::Origin;
use crate::vsx_themes::InstalledTheme;
use crate::{icons, theme};

/// A window in `dark`'s colours, cropped by its tile. It's drawn from that theme's own palette
/// whichever theme is on, so it looks the same before and after and the new theme can open out
/// of it (`theme_reveal.rs`). Sizes are for a 320pt tile, scaled to `w`.
fn window(dark: bool, w: f32, h: f32) -> El {
    let mc = theme::colors(dark);
    let u = w / 320.0;
    let at = |x: f32, y: f32, w: f32, h: f32| el().absolute(x * u, y * u).size(w * u, h * u);
    let line = |x: f32, y: f32, len: f32| at(x, y, len, 6.0).radius(theme::RADIUS_FULL);
    let (strong, faint) = (mc.text.alpha(0.24), mc.selected);
    let side = [(12.0, 45.0, 32.0), (12.0, 57.0, 48.0), (12.0, 69.0, 24.0), (32.0, 187.0, 24.0), (32.0, 196.0, 17.0)];
    // The window and its pane run past the tile's right and lower edges, which crop them.
    let pane = at(74.0, 11.0, 320.0, 320.0)
        .corners([10.0 * u, 0.0, 0.0, 0.0])
        .fill(mc.page_card)
        .border(1.0, mc.card_edge)
        .child(line(22.0, 33.0, 32.0).fill(strong))
        .child(line(22.0, 47.0, 62.0).fill(faint))
        .children([22.0, 94.0, 166.0].map(|x| at(x, 76.0, 62.0, 44.0).radius(8.0 * u).fill(faint)))
        .child(line(22.0, 176.0, 62.0).fill(faint));
    let window = at(51.0, 50.0, 320.0, 320.0)
        .corners([16.0 * u, 0.0, 0.0, 0.0])
        .fill(mc.tray)
        .border(1.0, mc.card_edge)
        .children(
            theme::window_lights()
                .into_iter()
                .zip([12.0, 24.0, 36.0])
                .map(|(light, x)| at(x, 11.0, 8.0, 8.0).radius(theme::RADIUS_FULL).fill(light)),
        )
        .children(side.map(|(x, y, len)| line(x, y, len).fill(strong)))
        .child(at(12.0, 187.0, 15.0, 15.0).radius(theme::RADIUS_FULL).fill(strong))
        .child(pane);
    el().size(w, h).clip_rounded(theme::RADIUS_MODE).radius(theme::RADIUS_MODE).fill(mc.page_card).child(window).child(
        el().pin(Some(0.0), Some(0.0), Some(0.0), Some(0.0))
            .radius(theme::RADIUS_MODE)
            .border(1.0, mc.card_edge)
            .group_border(mc.resize_hover),
    )
}

/// What a mode looks like. System is one window, half in each theme.
fn sample(mode: ColorMode, w: f32, h: f32) -> El {
    let half = (w / 2.0).round();
    match mode {
        ColorMode::Light => window(false, w, h),
        ColorMode::Dark => window(true, w, h),
        ColorMode::System => el()
            .size(w, h)
            .child(
                el().absolute(0.0, 0.0).size(half, h).clip_rounded(0.0).child(window(false, w, h).absolute(0.0, 0.0)),
            )
            .child(
                el().absolute(half, 0.0)
                    .size(w - half, h)
                    .clip_rounded(0.0)
                    .child(window(true, w, h).absolute(-half, 0.0)),
            ),
    }
}

/// System, Light and Dark as three small windows, each over its name, and a tick on the chosen one.
/// `w` is one tile's width.
fn modes(s: &Molly, options: [SegOption<'static>; 3], w: f32, k: &Kit, mc: &theme::MollyColors) -> El {
    let h = (w * 13.0 / 16.0).round();
    let named = s.named_color_mode().index();
    row().key("seg-color-mode").role("radiogroup").label("Color mode").focus_group().gap(theme::MODE_GAP).children(
        options.into_iter().enumerate().map(|(i, option)| {
            let mode = ColorMode::from_index(i);
            let key = option.key;
            let on = s.settings.color_mode == mode;
            let tile = el()
                .key(key)
                .role("radio")
                .label(option.label)
                .checked(on)
                .focusable(true)
                .focus_selected(on)
                .size(w, h)
                .radius(theme::RADIUS_MODE)
                .hover_group()
                .on_press(move |s: &mut Molly| {
                    s.reveal_color_mode(mode, Origin { key, radius: theme::RADIUS_MODE }, false)
                })
                .child(sample(mode, w, h).a11y_hidden());
            // The tick has the same room on both sides, so it moves no name.
            let ink = |on: bool| if on { mc.text } else { mc.text_muted };
            let name = row()
                .key(format!("{key}-name"))
                .h(20.0)
                .gap(4.0)
                .center()
                .a11y_hidden()
                .child(icon(&icons::CHECK, theme::ICON_DETAIL).color(if named == i { mc.text } else { mc.transparent }))
                .child(text(option.label).font(k.ty.ui).color(ink(named == i)))
                .child(el().w(theme::ICON_DETAIL));
            col().items_center().gap(theme::GUTTER).child(tile).child(name)
        }),
    )
}

/// The color mode picker, as tiles or, where they don't fit, one row of words. The first run asks
/// with it too.
fn color_mode(s: &Molly, k: &Kit, dark: bool, width: f32) -> El {
    let options = [
        SegOption { key: "theme-system", label: "System" },
        SegOption { key: "theme-light", label: "Light" },
        SegOption { key: "theme-dark", label: "Dark" },
    ];
    let tile = ((width - 2.0 * theme::MODE_GAP) / 3.0).floor();
    if tile < theme::MODE_MIN_W {
        segmented::build(
            "seg-color-mode",
            "Color mode",
            &options,
            s.settings.color_mode.index(),
            theme::PICKER_ROW_H,
            None,
            k,
            dark,
            |s: &mut Molly, i| {
                let key = ["theme-system", "theme-light", "theme-dark"][i];
                s.reveal_color_mode(ColorMode::from_index(i), Origin { key, radius: theme::RADIUS_ROW }, false);
            },
        )
    } else {
        modes(s, options, tile, k, &theme::colors(dark))
    }
}

pub fn build(s: &Molly, k: &Kit, dark: bool, width: f32) -> Vec<El> {
    let st = &s.settings;
    let mc = theme::colors(dark);
    let modes = row().w_full().py(12.0).child(color_mode(s, k, dark, width - 2.0 * theme::SETTINGS_PAD));
    let auto = if cfg!(target_os = "macos") {
        "A Mac has no text size for apps to follow, so Auto is 100%."
    } else {
        "Auto follows the system text size."
    };
    // The row says High while the computer asks for more than Standard.
    let about = if s.contrast() == st.contrast {
        "Stronger text, dividers and pane edges."
    } else {
        "Your computer asks every app for more contrast."
    };
    let mut rows =
        vec![choice_row(s, Choice::InterfaceSize, auto, k, dark), choice_row(s, Choice::Contrast, about, k, dark)];
    if crate::glass::available() {
        rows.push(switch_row(
            "glass",
            "Glass window",
            "Blurs the desktop behind the sidebar. Reduce Transparency turns it off.",
            st.glass,
            k,
            dark,
            |s| s.settings.glass = !s.settings.glass,
        ));
        if st.glass {
            rows.push(choice_row(s, Choice::GlassOpacity, "How much of the desktop shows through.", k, dark));
        }
    }
    if crate::window_buttons::AVAILABLE {
        rows.push(switch_row(
            "window-buttons",
            "Window buttons",
            "Close, minimize and zoom, at the top of the sidebar.",
            st.window_buttons,
            k,
            dark,
            Molly::toggle_window_buttons,
        ));
    }
    let changes = vec![
        choice_row(s, Choice::ChangedLines, "Blue and orange are easier to tell apart if you're color-blind.", k, dark),
        switch_row(
            "chats-wrap",
            "Wrap long lines in Changes",
            "Off, a long line scrolls sideways.",
            st.diff_line_wrap,
            k,
            dark,
            Molly::toggle_diff_wrap,
        ),
    ];
    let mut look = vec![modes];
    look.extend(add_theme(s, k, &mc));
    let mut groups = vec![setting_group("Theme", look, k)];
    groups.extend(theme_library(s, k, &mc));
    groups.extend([
        setting_group("Window", rows, k),
        chat_background(s, k, dark, &mc),
        setting_group("Code changes", changes, k),
    ]);
    groups
}

/// The space around a background tile's picture.
const TILE_PAD: f32 = 6.0;
const TILE_W: f32 = 112.0;
/// Its picture's height.
const TILE_H: f32 = 64.0;

/// A chat background's tile: what it shows, under its name. Tiles draw the prepared picture for
/// the theme on screen, or a quiet placeholder while it's prepared.
fn backdrop_tile(
    s: &Molly,
    key: &'static str,
    name: &str,
    source: crate::backdrop::Source,
    picture: Option<&str>,
    k: &Kit,
    mc: &theme::MollyColors,
    on: impl Fn(&mut Molly, &mut rune::Tx) + 'static,
) -> El {
    let chosen = s.settings.backdrop.source == source
        || matches!(
            (&s.settings.backdrop.source, &source),
            (crate::backdrop::Source::Custom(_), crate::backdrop::Source::Custom(_))
        );
    let mut preview = el()
        .w_full()
        .h(TILE_H)
        .radius(theme::RADIUS_ROW)
        .fill(mc.card_panel)
        .border(1.0, mc.card_edge)
        .clip_rounded(theme::RADIUS_ROW);
    if let Some(path) = picture {
        preview = preview.children(crate::backdrop::preview(
            s,
            path,
            240.0,
            [TILE_W - 2.0 * TILE_PAD, TILE_H],
            s.settings.backdrop.effect == crate::backdrop::Effect::Dots,
            s.is_dark(false),
            mc.page_card,
        ));
    }
    // The chosen tile's picture is being prepared: light sweeps over it, no words.
    if chosen && s.backdrop_job.running.iter().any(Option::is_some) && !s.reduced_motion_seen.get() {
        preview = preview.child(crate::backdrop::shimmer(mc.page_card, s.is_dark(false)));
    } else if matches!(source, crate::backdrop::Source::Custom(_)) {
        // Your own picture, not chosen yet: say that a press picks one.
        preview = preview.center().child(icon(&icons::PLUS, theme::ICON_ROW).color(mc.text_muted).a11y_hidden());
    }
    let caption = row()
        .w_full()
        .center_y()
        .justify_between()
        .child(text(name.to_owned()).font(k.ty.small_medium).color(mc.text).truncate_fade().min_w(0.0).shrink())
        .child(icon(&icons::CHECK, 12.0).color(if chosen { mc.text } else { mc.transparent }).a11y_hidden());
    col()
        .key(key)
        .role("radio")
        .label(name.to_owned())
        .checked(chosen)
        .focusable(true)
        .w(TILE_W)
        .padding(TILE_PAD)
        .gap(TILE_PAD)
        .radius(theme::RADIUS_ROW + TILE_PAD)
        .fill(if chosen { mc.selected } else { mc.transparent })
        .border(1.0, if chosen { mc.chosen_edge } else { mc.transparent })
        .hover(mc.hover)
        .press(mc.press)
        .on_press_tx(on)
        .child(preview)
        .child(caption)
}

fn chat_background(s: &Molly, k: &Kit, dark: bool, mc: &theme::MollyColors) -> El {
    use crate::backdrop::{Preset, Source};
    let b = &s.settings.backdrop;
    let prepared = s.settings.backdrop_prepared[usize::from(dark)].as_ref().map(|p| p.path.as_str());
    let mut tiles =
        row().key("backdrop-sources").role("radiogroup").label("Chat background").w_full().gap(4.0).flex_wrap().child(
            backdrop_tile(s, "backdrop-off", "None", Source::Off, None, k, mc, |s, _| {
                s.settings.backdrop.source = Source::Off
            }),
        );
    for p in Preset::ALL {
        // Each of Molly's pictures shows its preview (`sync_backdrop_thumbs`).
        let picture = s.backdrop_job.thumbs[usize::from(dark)]
            .as_ref()
            .and_then(|t| t.iter().find(|(q, _)| *q == p))
            .map(|(_, path)| path.as_str());
        tiles = tiles.child(backdrop_tile(s, p.key(), p.label(), Source::Preset(p), picture, k, mc, move |s, _| {
            s.settings.backdrop.source = Source::Preset(p)
        }));
    }
    let custom = match &b.source {
        Source::Custom(path) => Some(path.clone()),
        _ => None,
    };
    let custom_name = custom
        .as_deref()
        .and_then(|p| std::path::Path::new(p).file_name())
        .map_or("Your picture".to_owned(), |n| n.to_string_lossy().into_owned());
    tiles = tiles.child(backdrop_tile(
        s,
        "backdrop-custom",
        &custom_name,
        Source::Custom(String::new()),
        custom.is_some().then_some(prepared).flatten(),
        k,
        mc,
        |s, tx| s.choose_backdrop_image(tx),
    ));

    // The tiles' own 6pt padding comes out of the section's, so the pictures start on its text edge.
    let mut rows = vec![col().w_full().py(theme::GUTTER).child(tiles.mx(-TILE_PAD))];
    if let Some(why) = &s.backdrop_job.error {
        rows.push(status(why.clone(), true, k, mc).py(4.0));
    }
    // Everything else is tried live (`pages/backdrop_preview.rs`): one row in, and what's
    // chosen now under its name.
    let summary = if b.source == Source::Off {
        String::new()
    } else {
        let mut parts: Vec<&str> = Vec::new();
        if b.effect != crate::backdrop::Effect::None {
            parts.push(b.effect.label());
        }
        if b.prepared_blur() > 0.0 {
            parts.push("Blurred");
        }
        if b.tint != crate::backdrop::Tint::Natural {
            parts.push(b.tint.label());
        }
        if b.motion != crate::backdrop::Motion::Still {
            parts.push(b.motion.label());
        }
        if b.pointer != crate::backdrop::Pointer::Off {
            parts.push(b.pointer.label());
        }
        if b.ripple {
            parts.push("Ripple");
        }
        if b.grain > 0.0 {
            parts.push("Grain");
        }
        if b.vignette > 0.0 {
            parts.push("Vignette");
        }
        parts.push(b.scope.label());
        format!("{} · {}% visible", parts.join(" · "), (b.visibility * 100.0).round())
    };
    rows.push(
        press_row(
            "backdrop-customize",
            "Texture and motion",
            summary,
            does("Customize", &icons::CHEVRON_RIGHT, k, mc),
            k,
            mc,
        )
        .on_press(|s: &mut Molly| s.open_backdrop_preview()),
    );
    setting_group("Chat background", rows, k)
}

fn status(body: impl Into<String>, error: bool, k: &Kit, mc: &theme::MollyColors) -> El {
    text(body.into()).font(k.ty.text_small).color(if error { mc.danger_text } else { mc.text_muted }).wrap()
}

/// A theme at a glance: its sidebar and page, with three lines in its colors for code.
fn swatch(dark: bool, installed: Option<&InstalledTheme>) -> El {
    let theme::Swatch { page, side, edge, code } = theme::swatch(dark, installed);
    let line = |x: f32, y: f32, w: f32, ink| el().absolute(x, y).size(w, 3.0).radius(theme::RADIUS_FULL).fill(ink);
    el().size(44.0, 28.0)
        .radius(theme::RADIUS_ROW)
        .clip_rounded(theme::RADIUS_ROW)
        .fill(page)
        .a11y_hidden()
        .child(el().absolute(0.0, 0.0).size(12.0, 28.0).fill(side))
        .children(
            [(18.0, 7.0, 10.0), (22.0, 13.0, 16.0), (18.0, 19.0, 13.0)]
                .into_iter()
                .zip(code)
                .map(|((x, y, w), ink)| line(x, y, w, ink)),
        )
        .child(el().pin(Some(0.0), Some(0.0), Some(0.0), Some(0.0)).radius(theme::RADIUS_ROW).border(1.0, edge))
}

/// The themes one mode can be drawn in, Molly's own first.
fn mode_themes(s: &Molly, of: bool, k: &Kit, mc: &theme::MollyColors) -> Vec<El> {
    let themes = &s.vsx_themes;
    let using = s.themes_in_use()[usize::from(of)].map(|t| t.id.as_str());
    let own = std::iter::once(None).chain(themes.installed.iter().filter(|t| t.dark == of).map(Some));
    own.map(|installed| {
        let id = installed.map(|t| t.id.clone());
        let name = installed.map_or(if of { "Molly Dark" } else { "Molly Light" }, |t| &t.label);
        let slug = id.clone().unwrap_or_else(|| if of { "molly-dark" } else { "molly-light" }.to_owned());
        let choose = if using == id.as_deref() {
            status("In use", false, k, mc)
        } else {
            quiet_labeled(format!("vsx-use-{slug}"), "Use theme", k, mc, move |s| s.use_theme(of, id.clone()))
                .label(format!("Use theme {name}"))
        };
        let remove = installed.filter(|_| !themes.changing).map(|t| {
            let id = t.id.clone();
            icon_action(
                format!("vsx-remove-{id}"),
                &icons::TRASH,
                format!("Remove theme {name}"),
                "Remove theme",
                mc.text_muted,
                mc,
                move |s| s.remove_vsx_theme(id.clone()),
            )
        });
        super::list_row()
            .key(format!("vsx-installed-{slug}"))
            .gap(12.0)
            .child(swatch(of, installed))
            .child(super::row_text(name, installed.map_or("", |t| &t.package), k))
            .child(row().gap(4.0).center_y().children(remove).child(choose))
    })
    .collect()
}

/// The themes of each mode, once there's more than Molly's.
fn theme_library(s: &Molly, k: &Kit, mc: &theme::MollyColors) -> Vec<El> {
    [false, true]
        .into_iter()
        .filter(|&of| s.vsx_themes.installed.iter().any(|t| t.dark == of))
        .map(|of| setting_group(if of { "Dark theme" } else { "Light theme" }, mode_themes(s, of, k, mc), k))
        .collect()
}

/// The row that adds more themes: pressed, it opens a search under it.
fn add_theme(s: &Molly, k: &Kit, mc: &theme::MollyColors) -> Vec<El> {
    let themes = &s.vsx_themes;
    let open = s.settings_rest;
    // A plus that turns into a cross. Only a graphics card draws one at a slant, and a computer
    // without one would draw all of Molly more slowly from then on: there the cross takes its place.
    let plus = if crate::backdrop::BY_PROCESSOR.get() {
        icon(if open { &icons::CLOSE } else { &icons::PLUS }, theme::ICON_DETAIL).color(mc.text_muted).a11y_hidden()
    } else {
        crate::shell::turned(&icons::PLUS, if open { std::f32::consts::FRAC_PI_4 } else { 0.0 }, k, mc.text_muted)
    };
    let mut rows = vec![
        press_row(
            super::ADD_THEME,
            "Add a theme",
            "VS Code themes, from Open VSX. Only their colors: Molly never runs extensions.",
            plus,
            k,
            mc,
        )
        .expanded(open)
        .on_press(move |s: &mut Molly| {
            s.settings_rest = !open;
            if !open {
                s.pending_focus = Some("vsx-query");
            }
        }),
    ];
    rows.extend(themes.library_error.iter().map(|error| status(error.clone(), true, k, mc).py(theme::GUTTER)));
    if themes.changing {
        rows.push(status("Updating installed themes", false, k, mc).py(theme::GUTTER));
    }
    if open {
        rows.extend(theme_search(s, k, mc));
    }
    rows
}

/// A search of Open VSX and what it found.
fn theme_search(s: &Molly, k: &Kit, mc: &theme::MollyColors) -> Vec<El> {
    let themes = &s.vsx_themes;
    let written = !themes.query.text.is_empty();
    let mut input = TextInput::new(&themes.query)
        .leading_icon(&icons::SEARCH)
        .leading_icon_size(14.0)
        .height(28.0)
        .width(None)
        .label("Search Open VSX themes")
        .placeholder("Search themes on Open VSX")
        .on_edit(|s: &mut Molly| &mut s.vsx_themes.query)
        .on_submit(|s: &mut Molly, _| s.search_vsx_themes());
    if written {
        input = input
            .trailing(crate::shell::clear_field("vsx-query", "Clear search", k, |s, _| s.vsx_themes.query.clear()));
    }
    let mut rows = vec![
        super::list_row()
            .gap(theme::GUTTER)
            .child(input.build(k).key("vsx-query").grow(1.0).shrink().min_w(0.0))
            .children(written.then(|| {
                quiet_labeled("vsx-search", "Search", k, mc, Molly::search_vsx_themes).label("Search Open VSX themes")
            })),
    ];
    if themes.searching {
        rows.push(status("Searching Open VSX", false, k, mc).py(theme::GUTTER));
    } else if let Some(error) = &themes.search_error {
        rows.push(status(error.clone(), true, k, mc).py(theme::GUTTER));
    } else if themes.submitted.is_some() && themes.results.is_empty() {
        rows.push(status("No theme packages found. Try another name or publisher.", false, k, mc).py(theme::GUTTER));
    }
    rows.extend(themes.results.iter().map(|ext| {
        let package = ext.package();
        let title = ext.title().to_owned();
        let action = if themes.installed.iter().any(|theme| theme.package == package) {
            status("Installed", false, k, mc)
        } else if themes.changing {
            el()
        } else {
            let ext = ext.clone();
            quiet_labeled(format!("vsx-install-{package}"), "Install themes", k, mc, move |s| {
                s.install_vsx_theme(ext.clone())
            })
            .label(format!("Install themes from {title}"))
        };
        setting_row(title, package.clone(), action, k).key(format!("vsx-result-{package}"))
    }));
    rows
}
