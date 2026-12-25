//! Customize background: the chat background tried on live. The card shows a sample
//! conversation (a message, a reply with code, tool runs, the composer) over the background as
//! it will be, and the sidebar holds the choices; each change shows at once behind it.
//! Keep background keeps them; Cancel (or Esc) puts back what was there when it opened.
//!
//! The sample is the preview's own `Thread`, never one of your chats, and is never saved.

use rune::{El, ScrollSpec, col, el, icon, row, text};
use rune_kit::Kit;

use crate::backdrop::{Choice, Effect, Preset, Scope, Settings, Source};
use crate::state::{Molly, Overlay};
use crate::thread::{FileDiff, Item, Thread, ToolState};
use crate::{icons, theme};

/// What the preview holds while it's open.
pub struct Preview {
    /// The settings when it opened, put back by Cancel.
    pub before: Settings,
    pub sample: Thread,
    /// Whether Finish (tint, motion, grain) is unfolded.
    pub more: bool,
}

fn sample() -> Thread {
    let mut t = Thread::new(usize::MAX, "Background preview".into(), None);
    t.provider = "claude".into();
    t.push(Item::User {
        text: "Add a retry with backoff to `fetch_json`, then run the tests.".into(),
        attachments: Vec::new(),
        context: Vec::new(),
        checkpoint: None,
    });
    t.push(Item::Assistant {
        text: "I'll wrap the request in a small **exponential backoff**: three attempts, starting at 200 ms.\n\n```rust\nlet body = retry(3, Duration::from_millis(200), || get(url))?;\n```".into(),
    });
    t.push(Item::Tool {
        id: "p1".into(),
        name: "Read".into(),
        summary: "src/net/fetch.rs".into(),
        state: ToolState::Done,
        output: String::new(),
        diffs: Vec::new(),
        steps: Vec::new(),
    });
    t.push(Item::Tool { id: "p2".into(), name: "Edit".into(), summary: "src/net/fetch.rs".into(), state: ToolState::Done, output: String::new(),
        diffs: vec![FileDiff { path: "src/net/fetch.rs".into(), patch: " pub fn fetch_json(url: &str) -> Result<Value> {\n-    let body = get(url)?;\n+    let body = retry(3, BASE, || get(url))?;\n     Ok(serde_json::from_str(&body)?)".into() }],
        steps: Vec::new() });
    t.push(Item::Tool {
        id: "p3".into(),
        name: "Bash".into(),
        summary: "cargo test net".into(),
        state: ToolState::Done,
        output: String::new(),
        diffs: Vec::new(),
        steps: Vec::new(),
    });
    t.push(Item::Assistant {
        text: "Done. `fetch_json` now retries up to three times, and all 14 net tests pass.".into(),
    });
    t
}

impl Molly {
    /// Opens the preview over the chat card, from Settings or ⌘K.
    pub fn open_backdrop_preview(&mut self) {
        if self.backdrop_preview.is_none() {
            self.backdrop_preview = Some(Preview {
                before: self.settings.backdrop.clone(),
                sample: sample(),
                // Open when something in there is in use, so nothing on screen is unexplained.
                more: self.settings.backdrop.finished(),
            });
        }
        if matches!(self.route, crate::state::Route::Settings(_)) {
            self.leave_settings();
        }
        self.route = crate::state::Route::Chat;
        self.overlay = None;
        // Its choices live in the sidebar, as Settings' do, so the sidebar shows.
        self.show_sidebar();
        // A chosen picture needs one to show; Molly's first is the starting point.
        if self.settings.backdrop.source == Source::Off {
            self.settings.backdrop.source = Source::Preset(Preset::ALL[0]);
        }
        self.pending_focus = Some("preview-done");
    }

    /// Keeps the choices and goes back to Appearance.
    pub fn finish_backdrop_preview(&mut self) {
        if self.backdrop_preview.take().is_some() {
            self.open_settings(crate::state::SettingsSection::Appearance);
        }
    }

    /// Puts back the background as it was and goes back to Appearance.
    pub fn cancel_backdrop_preview(&mut self) {
        if let Some(p) = self.backdrop_preview.take() {
            self.settings.backdrop = p.before;
            self.open_settings(crate::state::SettingsSection::Appearance);
        }
    }
}

/// The card while previewing: the sample conversation in the reading column over the
/// background, and the composer as a still sample, so text over the picture can be judged.
pub fn build(s: &Molly, p: &Preview, k: &Kit, dark: bool, width: f32) -> El {
    let mc = theme::colors(dark);
    // Kept for new chats only, it's tried on a new chat's page.
    if s.settings.backdrop.scope == Scope::Empty {
        return col()
            .key("preview-page")
            .w_full()
            .h_full()
            .fill(crate::backdrop::page_fill(s, mc.page_card))
            .child(super::launch::sample(s, k, dark, width))
            .inert();
    }
    let list = super::timeline::build(s, &p.sample, k, dark, width);
    let composer = row()
        .key("preview-composer")
        .w_full()
        .max_w(super::chat::COMPOSER_W)
        .h(52.0)
        .px(14.0)
        .center_y()
        .radius(theme::RADIUS_COMPOSER)
        .fill(mc.composer_surface)
        .border(1.0, mc.card_edge)
        .child(text("Send a follow-up").font(k.ty.body).color(mc.text_muted).grow(1.0))
        .child(
            row()
                .size(28.0, 28.0)
                .radius(theme::RADIUS_FULL)
                .center()
                .fill(mc.disabled_send_bg)
                .child(icon(&icons::SEND_ARROW, theme::ICON_ROW).color(mc.disabled_send_fg)),
        );
    col()
        .key("preview-page")
        .w_full()
        .h_full()
        .fill(crate::backdrop::page_fill(s, mc.page_card))
        .child(
            col()
                .key("preview-timeline")
                .w_full()
                .grow(1.0)
                .min_h(0.0)
                .items_center()
                .child(list)
                .scroll(ScrollSpec::stick_bottom()),
        )
        .child(col().w_full().items_center().px(theme::GUTTER).pt(4.0).pb(theme::GUTTER).child(composer))
        // The sample is a picture of a chat: it reads, but takes no presses or focus.
        .inert()
}

/// The space around a tile's picture, which its chosen and hover fills use.
const TILE_PAD: f32 = 4.0;
/// Between two tiles' pictures.
const TILE_GAP: f32 = 2.0 * TILE_PAD;

/// A picture to choose, over its name. The chosen one has the neutral fill and bright ink.
struct Tile {
    key: String,
    name: &'static str,
    /// What it shows; without one it's a place to add yours.
    picture: Option<String>,
    dots: bool,
    chosen: bool,
    /// Its picture is being prepared: light passes over it.
    busy: bool,
    /// The picture's size.
    size: (f32, f32),
    /// A press opens the file window.
    opens: bool,
}

impl Tile {
    fn build(self, s: &Molly, k: &Kit, dark: bool, mc: &theme::MollyColors) -> El {
        let (w, h) = self.size;
        let mut face = el().w(w).h(h).radius(theme::RADIUS_ROW).fill(mc.hover).clip_rounded(theme::RADIUS_ROW);
        if let Some(path) = &self.picture {
            // An empty path is one still being drawn: the face waits as it is.
            if let Some(image) = (!path.is_empty()).then(|| s.picture(path, w * 2.0)).filter(rune::Image::is_ready) {
                face = face.child(crate::backdrop::preview(
                    el().pixels_fit(image.pixels(), rune::SurfaceFit::Fill),
                    self.dots,
                    dark,
                    mc.page_card,
                ));
            }
        } else {
            face = face.center().child(icon(&icons::PLUS, theme::ICON_ROW).color(mc.text_quiet).a11y_hidden());
        }
        if self.busy {
            face = face.child(crate::backdrop::shimmer(mc.page_card, dark));
        }
        // An edge over the picture, so a pale one still ends somewhere on a light sidebar.
        if self.picture.is_some() {
            face = face.child(
                el().pin(Some(0.0), Some(0.0), Some(0.0), Some(0.0))
                    .radius(theme::RADIUS_ROW)
                    .border(1.0, mc.card_edge),
            );
        }
        // Arrows choose as they go. Yours opens the file window, so they only pass over it.
        let tile = if self.opens {
            col().role("button").a11y_selected(self.chosen)
        } else {
            col().role("radio").checked(self.chosen)
        };
        tile.key(self.key)
            .label(self.name)
            .focusable(true)
            .focus_selected(self.chosen)
            .w(w + 2.0 * TILE_PAD)
            .padding(TILE_PAD)
            .gap(TILE_PAD)
            .radius(theme::RADIUS_ROW + TILE_PAD)
            .fill(if self.chosen { mc.nav_selected } else { mc.transparent })
            .border(1.0, if self.chosen { mc.chosen_edge } else { mc.transparent })
            .hover(mc.hover)
            .press(mc.press)
            .child(face)
            .child(
                text(self.name)
                    .font(k.ty.small)
                    .color(if self.chosen { mc.text } else { mc.text_quiet })
                    .truncate_fade()
                    .min_w(0.0),
            )
    }
}

/// A row of the panel: the sidebar's own height and inset, its name at the start.
fn line(title: &'static str, k: &Kit, mc: &theme::MollyColors) -> El {
    row()
        .w_full()
        .h(ROW_H)
        .px(theme::GUTTER)
        .gap(theme::GUTTER)
        .center_y()
        .radius(theme::RADIUS_ROW)
        .child(text(title).font(k.ty.ui_compact).color(mc.text_quiet))
}

const ROW_H: f32 = 28.0;

/// A setting with a few named values: the whole row opens its menu.
fn choice(choice: Choice, s: &Molly, k: &Kit, mc: &theme::MollyColors) -> El {
    let now = choice.options(&s.settings.backdrop).into_iter().find(|(_, on, _)| *on).map_or("", |(label, ..)| label);
    let title = choice.title();
    line(title, k, mc)
        .key(choice.key())
        .role("button")
        .label(format!("{title}: {now}"))
        .expanded(s.overlay == Some(Overlay::BackdropMenu(choice)))
        .focusable(true)
        .hover(mc.hover)
        .press(mc.press)
        .on_press(move |s: &mut Molly| s.toggle_overlay(Overlay::BackdropMenu(choice)))
        .child(el().grow(1.0))
        .child(text(now).font(k.ty.ui_compact).color(mc.text))
        .child(icon(&icons::CHEVRON_DOWN, theme::ICON_DETAIL).color(mc.text_muted).a11y_hidden())
}

/// A 0 to 1 setting on one line: its name, a track and its value. The names and values take the
/// same widths in every row, so the tracks line up.
fn slider(
    key: &'static str,
    title: &'static str,
    value: f32,
    shown: String,
    set: fn(&mut Settings, f32),
    k: &Kit,
    mc: &theme::MollyColors,
) -> El {
    // Tracks fill in ink: orange is kept for the one thing to act on.
    let mut quiet = k.clone();
    quiet.c.bg_accent = mc.text_quiet;
    let track = rune_kit::Slider::new(key, value)
        .range(0.0..=1.0)
        .keyboard_step(0.05)
        .label(title)
        .hide_label()
        .value_text(shown.clone())
        .fill()
        .on_change(move |s: &mut Molly, v: f32, _done| set(&mut s.settings.backdrop, v))
        .build(&quiet);
    row()
        .w_full()
        .h(ROW_H)
        .px(theme::GUTTER)
        .gap(theme::GUTTER)
        .center_y()
        .child(text(title).font(k.ty.ui_compact).color(mc.text_quiet).w(60.0))
        .child(row().grow(1.0).min_w(0.0).child(track))
        .child(row().w(36.0).justify_end().child(text(shown).font(k.ty.ui_compact).color(mc.text)))
}

fn percent(v: f32) -> String {
    if v <= 0.0 { "Off".into() } else { format!("{}%", (v * 100.0).round()) }
}

/// The sidebar while customizing: a way back, the picture and its texture as pictures of
/// themselves, how strong and where, and the rarer finishes folded away. The chat card beside
/// it shows every change as it's made.
pub fn panel(s: &Molly, k: &Kit, dark: bool) -> El {
    let mc = theme::colors(dark);
    let b = &s.settings.backdrop;
    let i = usize::from(dark);
    let still = s.reduced_motion_seen.get();
    let prepared = s.settings.backdrop_prepared[i].as_ref();
    let preparing = s.backdrop_job.running.iter().any(Option::is_some) && !still;
    let dots = b.effect == Effect::Dots;

    // Pictures start and end on the rows' text, and split what's between evenly.
    let room = s.sidebar.width() - crate::sidebar::SIDE_PAD_L - crate::sidebar::SIDE_PAD_R - 2.0 * theme::GUTTER;
    let faces = |across: f32, shape: f32| {
        let w = ((room - (across - 1.0) * TILE_GAP) / across).floor();
        (w, (w * shape).round())
    };
    let tiles = |key: &'static str, label: &'static str, all: Vec<El>| {
        row()
            .key(key)
            .role("radiogroup")
            .label(label)
            .focus_group()
            .w_full()
            .flex_wrap()
            .gaps(TILE_PAD, 0.0)
            .px(theme::GUTTER - TILE_PAD)
            .children(all)
    };

    let half = faces(2.0, 0.625);
    let thumb = |p: Preset| {
        s.backdrop_job.thumbs[i].as_ref().and_then(|t| t.iter().find(|(q, _)| *q == p)).map(|(_, path)| path.clone())
    };
    let mut pictures: Vec<El> = Preset::ALL
        .into_iter()
        .map(|p| {
            Tile {
                key: p.key().into(),
                name: p.label(),
                picture: thumb(p),
                dots,
                chosen: b.source == Source::Preset(p),
                busy: false,
                size: half,
                opens: false,
            }
            .build(s, k, dark, &mc)
            .on_press(move |s: &mut Molly| s.settings.backdrop.source = Source::Preset(p))
        })
        .collect();
    let yours = matches!(b.source, Source::Custom(_));
    pictures.push(
        Tile {
            key: "backdrop-custom".into(),
            name: "Your picture",
            picture: prepared.filter(|_| yours).map(|p| p.path.clone()),
            dots,
            chosen: yours,
            busy: false,
            size: half,
            opens: true,
        }
        .build(s, k, dark, &mc)
        .help("Choose a picture")
        .on_press_tx(|s: &mut Molly, tx| s.choose_backdrop_image(tx)),
    );

    // Three across where their names fit, two in a narrow sidebar.
    let small = if room >= 190.0 { faces(3.0, 0.6) } else { faces(2.0, 0.6) };
    let swatch = |e: Effect| {
        s.backdrop_job.textures[i]
            .as_ref()
            .and_then(|(_, t)| t.iter().find(|(q, _)| *q == e))
            .map(|(_, path)| path.clone())
    };
    let textures = Effect::ALL
        .into_iter()
        .map(|e| {
            Tile {
                key: format!("preview-texture-{}", e.label().to_lowercase()),
                name: e.label(),
                picture: Some(swatch(e).unwrap_or_default()),
                dots: e == Effect::Dots,
                chosen: b.effect == e,
                busy: b.effect == e && preparing,
                size: small,
                opens: false,
            }
            .build(s, k, dark, &mc)
            .on_press(move |s: &mut Molly| s.settings.backdrop.effect = e)
        })
        .collect();

    let mut visibility = slider(
        "preview-visibility",
        "Visibility",
        b.visibility,
        format!("{}%", (b.visibility * 100.0).round()),
        |b, v| b.visibility = v,
        k,
        &mc,
    );
    if let Some(advice) = crate::backdrop::advice(b, prepared.map(|p| p.tone)) {
        visibility = visibility.help(advice);
    }
    let title = |words: &'static str| {
        row()
            .w_full()
            .h(ROW_H)
            .px(theme::GUTTER)
            .center_y()
            .radius(theme::RADIUS_ROW)
            .child(text(words).font(k.ty.ui_medium).color(mc.text).role("heading").grow(1.0))
    };

    let open = s.backdrop_preview.as_ref().is_some_and(|p| p.more);
    let more = title("Finish")
        .key("preview-more")
        .role("button")
        .label("Finish")
        .expanded(open)
        .focusable(true)
        .hover(mc.hover)
        .press(mc.press)
        .on_press(|s: &mut Molly| {
            if let Some(p) = &mut s.backdrop_preview {
                p.more = !p.more
            }
        })
        .child(crate::shell::disclosure(open, k, mc.text_muted));
    // Once open, its rows say what it holds and a tooltip would only cover them.
    let more = if open { more } else { more.help("Tint, motion and grain") };
    let mut extra = col().key("preview-extra").w_full();
    if open {
        extra = extra.child(choice(Choice::Tint, s, k, &mc));
        // With Reduce motion on the picture holds still whatever's chosen, so it says so in
        // place of choices that would do nothing.
        extra = if still {
            extra.child(
                line("Motion", k, &mc)
                    .key("preview-still")
                    .child(el().grow(1.0))
                    .child(text("Off").font(k.ty.ui_compact).color(mc.text_muted))
                    .help("Reduce motion is on, so the picture holds still"),
            )
        } else {
            extra
                .child(choice(Choice::Motion, s, k, &mc))
                .child(choice(Choice::Pointer, s, k, &mc).help("What the picture does under the pointer"))
                .child(
                    line("Ripple", k, &mc)
                        .pr(theme::GUTTER)
                        .help("Ripples spread through the picture from where you click empty space")
                        .child(el().grow(1.0))
                        .child(super::settings::toggle("preview-ripple", "Ripple", b.ripple, k, dark, |s| {
                            s.settings.backdrop.ripple = !s.settings.backdrop.ripple
                        })),
                )
        };
        extra =
            extra.child(slider("preview-grain", "Grain", b.grain, percent(b.grain), |b, v| b.grain = v, k, &mc)).child(
                slider("preview-vignette", "Vignette", b.vignette, percent(b.vignette), |b, v| b.vignette = v, k, &mc),
            );
    }

    let body = col()
        .w_full()
        .gap(2.0 * theme::GUTTER)
        .child(
            col().w_full().gap(TILE_PAD).child(tiles("preview-pictures", "Picture", pictures)).children(
                s.backdrop_job
                    .error
                    .clone()
                    .map(|why| text(why).font(k.ty.small).color(mc.danger_text).wrap().px(theme::GUTTER)),
            ),
        )
        .child(col().w_full().child(title("Texture")).child(tiles("preview-texture", "Texture", textures)))
        .child(
            col()
                .w_full()
                .child(visibility)
                .child(slider("preview-blur", "Blur", b.blur, percent(b.prepared_blur()), |b, v| b.blur = v, k, &mc))
                .child(choice(Choice::Scope, s, k, &mc)),
        )
        .child(col().w_full().child(more).child(extra));

    // Back on the sidebar's first row, as in Settings, with Reset at its end while there's
    // something to reset. Its place is kept, so nothing moves when it comes.
    let changed = *b != b.fresh();
    let reset = row().key("preview-reset").size(ROW_H, ROW_H).center().radius(theme::RADIUS_ROW);
    let reset = if changed {
        reset
            .role("button")
            .label("Reset look")
            .help("Reset look")
            .focusable(true)
            .hover(mc.hover)
            .press(mc.press)
            .on_press(|s: &mut Molly| s.settings.backdrop = s.settings.backdrop.fresh())
            .child(icon(&icons::RESTORE, theme::ICON_ROW).color(mc.text_quiet))
    } else {
        reset.a11y_hidden()
    };
    let head = row()
        .w_full()
        .gap(theme::ITEM_GAP)
        .center_y()
        .child(
            crate::sidebar::nav_row("preview-back", &icons::ARROW_LEFT, "Background", false, k, &mc)
                .grow(1.0)
                .min_w(0.0)
                .label("Back to Appearance, keeping the background")
                .on_press(Molly::finish_backdrop_preview),
        )
        .child(reset);
    let actions = row()
        .key("preview-actions")
        .w_full()
        .gap(theme::GUTTER)
        .px(theme::GUTTER)
        .py(theme::GUTTER)
        .child(crate::overlays::dialogs::secondary_btn(
            "preview-cancel",
            "Cancel",
            k,
            &mc,
            Molly::cancel_backdrop_preview,
        ))
        .child(
            crate::overlays::dialogs::primary_btn(
                "preview-done",
                "Keep background",
                false,
                k,
                &mc,
                Molly::finish_backdrop_preview,
            )
            .grow(1.0),
        );
    let pad = |e: El| e.pl(crate::sidebar::SIDE_PAD_L).pr(crate::sidebar::SIDE_PAD_R);
    col()
        .key("backdrop-preview-panel")
        .role("region")
        .label("Customize background")
        .w_full()
        .h_full()
        .child(pad(col().w_full().pt(2.0).pb(theme::GUTTER).child(head)))
        .child(
            col()
                .key("preview-controls")
                .w_full()
                .grow(1.0)
                .min_h(0.0)
                .scroll_margin(2.0 * theme::GUTTER)
                .scroll_edge_fade(2.0 * theme::GUTTER)
                .child(pad(body.pb(theme::GUTTER)))
                .scroll(ScrollSpec::default()),
        )
        .child(pad(col().w_full().child(actions)))
}
