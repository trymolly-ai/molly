//! Centralized Molly design tokens (WCAG AA >= 4.5:1 across every
//! surface and state, translucent state layers so hover/press never blend, and named
//! elevation tokens). Zero color or shadow literals belong outside this file.
//!
//! The look is quiet and flat: a near-black ground the sidebar sits on directly, pane cards a
//! step up with a hairline edge and no drop shadow, and a lighter composer and popovers above
//! them. Borders and state layers are translucent ink, so one token reads on every surface.

use std::cell::RefCell;
use std::hash::{DefaultHasher, Hash, Hasher};
use std::rc::Rc;
use std::sync::LazyLock;

use rune::color::hex;
use rune::{Color, El, Shadow, Spring, TextStyle};
use rune_kit::diff::DiffLook;
use rune_kit::syntax::SyntaxTheme;
use rune_kit::{Kit, PaletteSeed};

use crate::board::model::{TextSize, Tone};
use crate::state::{ChangedLines, Contrast, GlassOpacity, Molly};
use crate::vsx_themes::InstalledTheme;

// Radius scale. Rune borders take no layout space, so a nested pair is
// concentric when outer = inner + padding.

/// Small marks inside a row: key caps, badges, comment tick boxes.
pub const RADIUS_MARK: f32 = 5.0;
/// Rows, buttons, inputs, chips, tabs and segments.
pub const RADIUS_ROW: f32 = 8.0;
/// A track holding rows 2pt in: segmented controls, tabs that hold a close button.
pub const RADIUS_TRACK: f32 = RADIUS_ROW + 2.0;
/// Cards, menus and popovers: rows 4pt in.
pub const RADIUS_PANEL: f32 = RADIUS_ROW + 4.0;
/// The panes that float over the ground: the main sheet and the rail card.
pub const RADIUS_SHEET: f32 = 14.0;
/// Dialogs and floating cards that hold rows 6pt in.
pub const RADIUS_OVERLAY: f32 = RADIUS_ROW + 6.0;
/// Your messages in a chat.
pub const RADIUS_COMPOSER: f32 = RADIUS_ROW + GUTTER;
/// A square attachment, in the chat box and in the message it went with.
pub const RADIUS_TILE: f32 = 10.0;
/// The chat box's writing area, which only shows itself while a file is over it: its tiles sit
/// one gutter in.
pub const RADIUS_WRITING: f32 = RADIUS_TILE + GUTTER;
/// The chat box. The round controls on it are one gutter from its corners too: 14 + 8.
pub const RADIUS_TRAY: f32 = RADIUS_WRITING + TRAY_INSET;
/// Inset for grouped action rows inside a panel.
pub const TRAY_INSET: f32 = GUTTER / 2.0;

/// The project letter badge: a small rounded square.
pub const BADGE: f32 = 14.0;
pub const RADIUS_BADGE: f32 = 3.0;
/// Round ends on a pill or circle, clamped to half the short side.
pub const RADIUS_FULL: f32 = 999.0;

/// The space between the window edge and a pane card, and between two cards.
pub const GUTTER: f32 = 8.0;
pub const ICON_DETAIL: f32 = 12.0;
pub const ICON_ROW: f32 = 14.0;
pub const ICON_TOOL: f32 = 16.0;
/// Headings, icons, badges and avatars start on one line: the line their ink draws, not the
/// edge of the highlight box, which hangs outside it. A 16pt line icon keeps a point clear
/// inside its own box, so what fills its box (a badge, an avatar) starts that point in.
pub const MARK_INSET: f32 = (ICON_TOOL - BADGE) / 2.0;
/// Letters bring about half of that point themselves.
pub const LETTER_INSET: f32 = MARK_INSET / 2.0;
/// What a 12pt chevron keeps clear on each side; at a row's edge its box hangs out by this.
pub const CHEVRON_INSET: f32 = 3.0;
pub const SIDEBAR_MIN_W: f32 = 25.0 * GUTTER;
pub const SIDEBAR_MAX_W: f32 = 360.0;
pub const RAIL_MIN_W: f32 = 360.0;
/// The narrowest the rail is squeezed to when the window leaves no room for [`RAIL_MIN_W`].
pub const RAIL_FLOOR_W: f32 = 280.0;
/// The widest the rail can be dragged on any window.
pub const RAIL_MAX_W: f32 = 960.0;
/// From this width the Changes diff sets old and new side by side, one row per changed line,
/// instead of repeating each changed line above its replacement.
pub const RAIL_SPLIT_W: f32 = 760.0;
/// What a drag on the rail's edge always leaves the chat: wider than its hard minimum, so the
/// composer and messages keep a comfortable column.
pub const CHAT_COMFORT_W: f32 = 440.0;
pub const CHAT_MIN_W: f32 = 36.0 * GUTTER;
/// The narrowest a docked chat is allowed to get (`panes::Node::min_width`).
pub const PANE_MIN_W: f32 = CHAT_MIN_W;
pub const PANE_MIN_H: f32 = 15.0 * GUTTER;
/// The header row every pane card opens with.
pub const PANE_HEADER_H: f32 = 48.0;
/// Search results and picker choices allow a little more space than 28pt menu commands.
pub const PICKER_ROW_H: f32 = 4.0 * GUTTER;
/// A chat in the sidebar: its title over one line of facts, 34pt of text with 7pt around it.
pub const CHAT_ROW_H: f32 = 6.0 * GUTTER;
pub const ITEM_GAP: f32 = 2.0;
/// The room a list that scrolls leaves around its rows, which keep their place: it cuts off what
/// reaches past it, and the ring around the row the keyboard is on does.
pub const RING: f32 = 2.0;
/// The readable column a chat timeline keeps to.
pub const READING_W: f32 = 720.0;
/// A new draft matches the reply composer, so the box doesn't change width once the chat starts.
pub const DRAFT_W: f32 = READING_W - 2.0 * GUTTER;
pub const SUGGESTIONS_H: f32 = 19.0 * GUTTER;
pub const RUN_DETAILS_H: f32 = 12.0 * GUTTER;
/// The tallest the plan over a chat box gets before it scrolls: ten lines and the edge of the next.
pub const PROGRESS_H: f32 = 37.0 * GUTTER;

/// Settings align the pane title, choice galleries and inset rows to a single column.
pub const SETTINGS_W: f32 = READING_W;
pub const SETTINGS_PAD: f32 = 2.0 * GUTTER;
pub const SETTINGS_GAP: f32 = 3.0 * GUTTER;
pub const SETTINGS_ROW: f32 = 7.0 * GUTTER;
/// A setting on one line: its name and a 28pt control, 8pt clear above and below.
pub const SETTINGS_LINE: f32 = 28.0 + 2.0 * GUTTER;
/// A color mode's tile: a picture of a window, so it's rounded as a picture and not as a control.
pub const RADIUS_MODE: f32 = 3.0 * GUTTER;
pub const MODE_GAP: f32 = 2.0 * GUTTER;
/// The narrowest tile whose small window still reads.
pub const MODE_MIN_W: f32 = 18.0 * GUTTER;

fn c(s: &str) -> Color {
    hex(s).expect("valid hex color")
}

/// A macOS window's close, minimise and zoom lights, for a small picture of one.
pub fn window_lights() -> [Color; 3] {
    [c("#FF5F57"), c("#FEBC2E"), c("#28C840")]
}

/// Molly's signature brand orange (--orange-400).
pub fn brand_orange() -> Color {
    c("#FB6A22")
}

/// The colours of a comment's pin and outline as CSS: the page draws them, not Rune, so they are
/// strings. The ink is the brand orange, deep enough in light mode for the number on it.
pub struct AnnotateCss {
    pub ink: &'static str,
    pub tint: &'static str,
    pub dim: &'static str,
    pub number: &'static str,
    pub ring: &'static str,
    pub shadow: &'static str,
}

pub fn annotate_css(dark: bool) -> AnnotateCss {
    if dark {
        AnnotateCss {
            ink: "#FB6A22",
            tint: "rgba(251,106,34,0.12)",
            dim: "rgba(0,0,0,0.45)",
            number: "#171717",
            ring: "#262626",
            shadow: "0 2px 6px rgba(0,0,0,0.25)",
        }
    } else {
        AnnotateCss {
            ink: "#E5560F",
            tint: "rgba(229,86,15,0.12)",
            dim: "rgba(0,0,0,0.35)",
            number: "#171717",
            ring: "#FFFFFF",
            shadow: "0 2px 6px rgba(0,0,0,0.25)",
        }
    }
}

/// Named elevation tokens.
#[derive(Clone, Copy)]
pub struct ElevationScale {
    /// The hairline that outlines a pane card against the ground.
    pub sheet_contact: Shadow,
    /// The soft shadow that floats a pane card over the ground.
    pub sheet_ambient: Shadow,
    /// The chat box's own lift: a line's worth close by, and a faint one further out.
    pub box_contact: Shadow,
    pub box_ambient: Shadow,
    pub modal_contact: Shadow,
    pub modal_ambient: Shadow,
}

/// Semantic surface, state-layer, ink, and elevation tokens for Light and Dark modes.
#[derive(Clone, Copy)]
pub struct MollyColors {
    /// The window ground the sidebar sits on and the pane cards float over.
    pub tray: Color,
    /// The ground over a system material that already tints itself (macOS glass, Windows Mica):
    /// the ground's own colour, thin enough to let the material through.
    pub ground_glass: Color,
    /// The ground over compositor blur that draws no tint of its own (Linux Wayland): thicker,
    /// so text holds contrast whatever sits behind the window.
    pub ground_frost: Color,
    /// Pane cards: the chat sheet, the workspace rail, the terminal ground.
    pub page_card: Color,
    /// A quiet well inside a pane (code and output blocks).
    pub card_panel: Color,
    /// Translucent hairline for borders and dividers on any surface.
    pub card_edge: Color,
    /// The outline of a chat box that has to be seen: with more Contrast, and in a split.
    pub composer_edge: Color,
    /// The chat box's outline: a step firmer than a hairline, since the box has no fill of its own.
    pub box_edge: Color,
    pub focus_edge: Color,
    /// The line around what's selected on the board. Thin and pale on purpose: a firm one around a
    /// large card outweighs what's on it.
    pub pick_edge: Color,
    /// Around what's chosen, once someone asks for more contrast: its fill alone is about 1.2:1.
    /// Neutral and all the way round, never a stripe. Clear otherwise.
    pub chosen_edge: Color,
    /// The light mat under a shown picture, so a transparent or dark-on-clear image reads in either theme.
    pub picture_mat: Color,
    /// The rule under a pane header that separates it from its body (rail tabs).
    pub divider: Color,
    /// The dots of the board's page: seen when looked for, never against a card's words.
    pub board_dot: Color,
    /// The thin seam rule shown when hovering or focusing a pane resize handle.
    pub resize_hover: Color,
    /// The firmer seam rule while actively dragging a pane resize handle.
    pub resize_active: Color,
    /// The grip on a sidebar's seam (`grip.rs`), under the pointer and while it's held. Solid, so
    /// it reads the same over glass, the ground and a card's edge.
    pub grip: Color,
    pub grip_firm: Color,
    /// The line-number gutter Files and Changes share: a quiet band down the code's left edge,
    /// closed by a `card_edge` hairline.
    pub gutter: Color,
    pub composer_surface: Color,
    /// The tray under the chat box's writing area, where its controls sit.
    pub composer_tray: Color,
    /// A round control or a pill on that tray.
    pub composer_pill: Color,
    pub popover_bg: Color,
    pub bubble_user: Color,
    /// Inline `code` in prose.
    pub code_chip: Color,
    /// Under a block of code, a command or its output in a chat: told from the page by its fill.
    pub code_well: Color,
    /// A small status pill ("Following goal" style).
    pub chip_bg: Color,
    /// The project letter badge on chat rows and the chat header.
    pub badge_bg: Color,
    pub on_badge: Color,
    /// Links in prose.
    pub link: Color,
    /// Translucent ink state layers — remain distinct over ground, cards, and modals.
    pub hover: Color,
    pub press: Color,
    pub selected: Color,
    /// A selected sidebar row on the ground.
    pub nav_selected: Color,
    /// The ink levels: what someone came to read, what goes with it, and what stays in the
    /// background until it's looked for.
    pub text: Color,
    /// Holds on every solid surface in every state, a pressed selected row included.
    pub text_muted: Color,
    /// An agent's steps, a row's second line, times and counts. On a page, card or panel, at rest,
    /// hovered or pressed; never in a selected row or a pill, which are lighter.
    pub text_dim: Color,
    /// The secondary ink for the glass ground (`ground`), selected rows included: its worst
    /// backdrop asks far more of an ink than any solid surface does.
    pub ground_muted: Color,
    /// The ground's third ink: a row's facts, headings and passive marks. Never in a selected row,
    /// whose fill over bright glass would need it nearly as bright as the title.
    pub text_quiet: Color,
    pub primary_key: Color,
    pub primary_key_fg: Color,
    pub primary_key_hover: Color,
    /// Pressed primary key: one step past hover.
    pub primary_key_press: Color,
    pub disabled_send_bg: Color,
    pub disabled_send_fg: Color,
    /// A chat waiting on you: Molly orange, a mark rather than text.
    pub attention: Color,
    pub danger_bg: Color,
    pub danger_hover: Color,
    pub danger_press: Color,
    pub danger_text: Color,
    /// `danger_text` on the ground, which the desktop shows through.
    pub ground_danger: Color,
    pub on_danger: Color,
    pub success_text: Color,
    /// A solid amber, more saturated than the text tints and >= 3:1 on every surface it sits on.
    pub mark_running: Color,
    /// A merged pull request's state, in GitHub's purple.
    pub merged_text: Color,
    /// The hues under changed lines (`changed`, `diff_look`). In light they are far brighter than
    /// the marks, whose deep green and red turn grey once thinned over white.
    pub diff_add: Color,
    pub diff_remove: Color,
    /// The signs and counts of added and removed lines.
    pub diff_add_text: Color,
    pub diff_remove_text: Color,
    pub changed_lines: ChangedLines,
    /// Folded unchanged lines in a diff: a neutral band, so colour stays on the changes.
    pub diff_fold: Color,
    /// A switch that is on: the ink of the main button, so it differs from one that is off in
    /// lightness too, and orange keeps to what waits for someone.
    pub switch_on: Color,
    /// A switch that is off: >= 3:1 against the pane it sits on, so its track reads.
    pub switch_off: Color,
    pub switch_thumb: Color,
    /// The knob of a switch that is on.
    pub switch_on_thumb: Color,
    /// The chosen side of a segmented control, on its `hover` track: a clear step up in dark,
    /// where `popover_bg` comes out the same as the track.
    pub segment_thumb: Color,
    pub scrim: Color,
    /// A page comment's pin and the number on it, as [`annotate_css`] draws them in the page.
    pub pin: Color,
    pub on_pin: Color,
    /// One of the thin layers that cover a hidden email address in running text (`streamer.rs`).
    pub veil: Color,
    pub transparent: Color,
    pub elevation: ElevationScale,
}

const fn shadow(y: f32, blur: f32, spread: f32, color: Color) -> Shadow {
    Shadow { x: 0.0, y, blur, spread, color, inset: false }
}

fn default_colors(dark: bool) -> MollyColors {
    static DARK: LazyLock<MollyColors> = LazyLock::new(|| palette(true));
    static LIGHT: LazyLock<MollyColors> = LazyLock::new(|| palette(false));
    if dark { *DARK } else { *LIGHT }
}

pub(crate) struct FrameTheme {
    contrast: Contrast,
    opacity: GlassOpacity,
    changed_lines: ChangedLines,
    installed: [Option<InstalledTheme>; 2],
    colors: [MollyColors; 2],
    kits: [Kit; 2],
    code: [SyntaxTheme; 2],
    terminal: [TermPalette; 2],
    stamp: u64,
}

thread_local! {
    static FRAME: RefCell<Option<Rc<FrameTheme>>> = const { RefCell::new(None) };
    /// The last theme drawn in, without a picture under it and with one.
    static CACHED_FRAME: RefCell<[Option<Rc<FrameTheme>>; 2]> = const { RefCell::new([None, None]) };
}

pub(crate) fn capture() -> Option<Rc<FrameTheme>> {
    FRAME.with_borrow(Clone::clone)
}

pub(crate) fn stamp() -> u64 {
    FRAME.with_borrow(|frame| frame.as_ref().map_or(0, |f| f.stamp)) ^ crate::streamer::stamp().rotate_left(32)
}

pub(crate) fn in_frame<T>(frame: Option<Rc<FrameTheme>>, draw: impl FnOnce() -> T) -> T {
    struct Restore(Option<Rc<FrameTheme>>);
    impl Drop for Restore {
        fn drop(&mut self) {
            FRAME.replace(self.0.take());
        }
    }
    let _restore = Restore(FRAME.replace(frame));
    draw()
}

pub(crate) fn with_appearance<T>(s: &Molly, draw: impl FnOnce() -> T) -> T {
    in_appearance(s, s.backdrop_shown(), draw)
}

/// Draws what lies on a surface of its own (the rail, menus, dialogs) whatever is under the chat.
pub(crate) fn on_solid<T>(s: &Molly, draw: impl FnOnce() -> T) -> T {
    in_appearance(s, false, draw)
}

fn in_appearance<T>(s: &Molly, picture: bool, draw: impl FnOnce() -> T) -> T {
    let installed = s.themes_in_use();
    let (contrast, opacity, changed_lines) = (s.contrast(), s.settings.glass_opacity, s.settings.changed_lines);
    let frame = CACHED_FRAME.with_borrow_mut(|cached| {
        let cached = &mut cached[usize::from(picture)];
        if let Some(frame) = cached.as_ref().filter(|f| {
            f.contrast == contrast
                && f.opacity == opacity
                && f.changed_lines == changed_lines
                && f.installed.each_ref().map(Option::as_ref) == installed
        }) {
            return frame.clone();
        }
        let mut hash = DefaultHasher::new();
        (picture, contrast, opacity, changed_lines, installed).hash(&mut hash);
        let colors = [false, true].map(|dark| {
            let mc = with_changed_lines(
                appearance_colors(dark, contrast, opacity, installed[usize::from(dark)]),
                dark,
                contrast,
                changed_lines,
            );
            // Text straight on a picture stays as strong as the ground's.
            if picture { over_picture(mc, dark, contrast) } else { mc }
        });
        let kits = [false, true].map(|dark| base_kit(dark, colors[usize::from(dark)]));
        let code = [0, 1].map(|i| themed_code(&kits[i], &colors[i], contrast, installed[i]));
        let frame = Rc::new(FrameTheme {
            contrast,
            opacity,
            changed_lines,
            installed: installed.map(Option::<&_>::cloned),
            stamp: hash.finish(),
            colors,
            kits,
            code,
            terminal: [false, true].map(|dark| appearance_terminal(dark, contrast, installed[usize::from(dark)])),
        });
        *cached = Some(frame.clone());
        frame
    });
    in_frame(Some(frame), draw)
}

pub fn colors(dark: bool) -> MollyColors {
    FRAME.with_borrow(|frame| frame.as_ref().map_or_else(|| default_colors(dark), |f| f.colors[usize::from(dark)]))
}

/// The colours for what sits straight on the ground: the sidebar and the setup pages.
pub fn ground(dark: bool) -> MollyColors {
    let mc = colors(dark);
    MollyColors { text_muted: mc.ground_muted, text_dim: mc.text_quiet, ..mc }
}

/// The kit for the ground, as `ground` is for the colours.
pub fn ground_kit(dark: bool, reduced_motion: bool) -> Kit {
    let mc = colors(dark);
    let mut k = kit(dark, reduced_motion);
    k.c.text_muted = mc.ground_muted;
    k.c.text_faint = mc.text_quiet;
    k
}

/// A theme's own colours for code, each moved toward the ink only as far as reading takes on every
/// surface code sits on, changed lines included. Without one, or where it has none, Molly's.
fn themed_code(k: &Kit, mc: &MollyColors, contrast: Contrast, theme: Option<&InstalledTheme>) -> SyntaxTheme {
    let look = diff_look(k, mc);
    let mut code = look.code_colors(k);
    let Some(theme) = theme.filter(|t| !t.code.is_empty()) else { return code };
    let fills: Vec<Color> = look.code_fills().into_iter().chain([mc.card_panel, mc.code_well]).collect();
    for (kind, name, _) in crate::vsx_themes::CODE {
        let own = theme.code.get(*name).and_then(|c| parse_color(c));
        code = code.with(
            *kind,
            hued(own.map_or(mc.text, |c| over(c, mc.page_card)), k.dark, &fills, contrast_target(contrast)),
        );
    }
    code
}

/// A theme at a glance: its page, its sidebar, and three of its colours for code.
pub struct Swatch {
    pub page: Color,
    pub side: Color,
    pub edge: Color,
    pub code: [Color; 3],
}

pub fn swatch(dark: bool, theme: Option<&InstalledTheme>) -> Swatch {
    use rune_kit::syntax::Syntax;
    static OWN: [LazyLock<SyntaxTheme>; 2] = [
        LazyLock::new(|| {
            let mc = default_colors(false);
            diff_look(&base_kit(false, mc), &mc).code_colors(&base_kit(false, mc))
        }),
        LazyLock::new(|| {
            let mc = default_colors(true);
            diff_look(&base_kit(true, mc), &mc).code_colors(&base_kit(true, mc))
        }),
    ];
    let mc = default_colors(dark);
    let token = |name: &str, base| {
        theme.and_then(|t| t.colors.get(name)).and_then(|c| parse_color(c)).map(|c| bounded_surface(c, base, dark))
    };
    let page = token("editor.background", mc.page_card).unwrap_or(mc.page_card);
    let side = token("sideBar.background", mc.tray).unwrap_or(if theme.is_some() {
        mix(mc.tray, page, 0.65)
    } else {
        mc.tray
    });
    let code = [(Syntax::Keyword, "keyword"), (Syntax::Function, "function"), (Syntax::String, "string")].map(
        |(kind, name)| {
            theme
                .and_then(|t| t.code.get(name))
                .and_then(|c| parse_color(c))
                .unwrap_or(OWN[usize::from(dark)].color(kind))
        },
    );
    Swatch { page, side, edge: mc.card_edge, code }
}

/// The colours code is drawn in, in a chat as in Changes: each reads on a changed line's tint too.
pub fn code_colors(k: &Kit) -> SyntaxTheme {
    FRAME
        .with_borrow(|frame| frame.as_ref().map(|f| f.code[usize::from(k.dark)]))
        .unwrap_or_else(|| diff_look(k, &default_colors(k.dark)).code_colors(k))
}

/// Everything drawn on something of a board in one of its colours: `on` is what a card of that
/// colour draws with, `ink` its lines and its words straight on the page, `side` the line around
/// it, and `hue` the plain colour itself, for drawings.
pub struct Toned {
    pub on: MollyColors,
    pub ink: Color,
    pub side: Color,
    pub hue: Color,
}

pub fn toned(of: Tone, mc: &MollyColors, dark: bool) -> Toned {
    let hue = c(match (of, dark) {
        (Tone::Plain, _) => {
            return Toned {
                on: *mc,
                ink: mc.text_muted,
                side: tone(mc.composer_surface, mc.text, 0.24),
                hue: mc.text_muted,
            };
        }
        (Tone::Yellow, false) => "#F2B600",
        (Tone::Green, false) => "#2FA455",
        (Tone::Blue, false) => "#2F7DE8",
        (Tone::Purple, false) => "#8A55E0",
        (Tone::Pink, false) => "#DB4A86",
        (Tone::Yellow, true) => "#EBC04A",
        (Tone::Green, true) => "#62C681",
        (Tone::Blue, true) => "#6EA6FA",
        (Tone::Purple, true) => "#AE8BFA",
        (Tone::Pink, true) => "#F583AE",
    });
    let fill = tone(
        mc.composer_surface,
        hue,
        match (dark, of) {
            (true, _) => 0.18,
            (_, Tone::Yellow) => 0.20,
            _ => 0.13,
        },
    );
    let read = |color, target| readable(color, dark, &[fill, over(mc.hover, fill)], target);
    let side = tone(fill, hue, if dark { 0.34 } else { 0.48 });
    let on = MollyColors {
        composer_surface: fill,
        card_panel: tone(mc.card_panel, hue, if dark { 0.09 } else { 0.08 }),
        card_edge: hue.alpha(if dark { 0.18 } else { 0.34 }),
        code_well: tone(fill, ink(dark), 0.05),
        code_chip: tone(fill, ink(dark), 0.09),
        text: read(mc.text, 7.0),
        text_muted: read(mc.text_muted, 4.5),
        text_quiet: read(mc.text_quiet, 3.0),
        link: read(mc.link, 4.5),
        ..*mc
    };
    Toned { on, ink: readable(hue, dark, &[board_ground(mc), mc.card_panel, fill], 4.5), side, hue }
}

/// What a board's cards lie on: a step under them whether the app is dark or light, so that a card
/// stands out by itself.
pub fn board_ground(mc: &MollyColors) -> Color {
    if is_dark(mc) { mc.page_card } else { mc.tray }
}

pub fn is_dark(mc: &MollyColors) -> bool {
    mc.page_card.luminance() < 0.2
}

/// Words straight on a board's page, in each of their sizes.
pub fn board_text(size: TextSize) -> TextStyle {
    match size {
        TextSize::Small => TextStyle::new(14.0, 400.0).lh(20.0),
        TextSize::Medium => TextStyle::new(20.0, 500.0).lh(28.0).tracking(-0.35),
        TextSize::Large => TextStyle::new(32.0, 500.0).lh(40.0).tracking(-0.7),
        TextSize::Huge => TextStyle::new(56.0, 500.0).lh(64.0).tracking(-1.5),
    }
}

/// A changed line of code: the tint behind it, and its sign.
pub struct Changed {
    pub line: Color,
    pub sign: Color,
}

pub fn changed(added: bool, mc: &MollyColors) -> Changed {
    let (hue, sign) = if added { (mc.diff_add, mc.diff_add_text) } else { (mc.diff_remove, mc.diff_remove_text) };
    let alpha = if mc.page_card.luminance() < 0.2 { 0.12 } else { 0.13 };
    Changed { line: hue.alpha(alpha), sign }
}

/// Picked lines and the key that comments on them, in ink: color is only for what changed.
pub fn diff_marks(look: DiffLook, mc: &MollyColors) -> DiffLook {
    let picked = over(mc.press, over(mc.press, mc.page_card));
    look.selected(picked, picked).accent(mc.primary_key, mc.primary_key_fg)
}

/// The colours of a diff in the Changes tab, and what its code has to read on.
pub fn diff_look(k: &Kit, mc: &MollyColors) -> DiffLook {
    let look = diff_marks(DiffLook::from_kit(k), mc).gap(mc.page_card).header(mc.page_card).hover(mc.hover);
    let on = |hue: Color, alpha| over(hue.alpha(alpha), mc.page_card);
    if mc.changed_lines == ChangedLines::BlueOrange {
        let ([add, add_gutter, add_word], [del, del_gutter, del_word]) =
            if k.dark { ([0.16, 0.24, 0.38], [0.13, 0.20, 0.32]) } else { ([0.15, 0.25, 0.40], [0.18, 0.28, 0.46]) };
        let (add_gutter, del_gutter) = (on(mc.diff_add, add_gutter), on(mc.diff_remove, del_gutter));
        let number = |color, gutter| hued(color, k.dark, &[gutter], 4.52);
        return look
            .added(on(mc.diff_add, add), add_gutter, on(mc.diff_add, add_word))
            .removed(on(mc.diff_remove, del), del_gutter, on(mc.diff_remove, del_word))
            .added_number(number(mc.diff_add_text, add_gutter))
            .removed_number(number(mc.diff_remove_text, del_gutter))
            .added_count(mc.diff_add_text)
            .removed_count(mc.diff_remove_text)
            .flat();
    }
    if k.dark {
        return look.flat();
    }
    look.added(on(mc.diff_add, 0.14), on(mc.diff_add, 0.24), on(mc.diff_add, 0.42))
        .removed(on(mc.diff_remove, 0.12), on(mc.diff_remove, 0.20), on(mc.diff_remove, 0.34))
        .flat()
}

fn palette(dark: bool) -> MollyColors {
    let (text, text_muted, _) = inks(dark);
    if dark {
        MollyColors {
            // Near-black (never #000) ground, climbing in lightness with
            // elevation: ground < pane < card < composer < popover.
            tray: c("#0B0A0A"),
            ground_glass: c("#0B0A0A").alpha(0.78),
            ground_frost: c("#0B0A0A").alpha(0.96),
            page_card: c("#181717"),
            card_panel: c("#1E1D1C"),
            card_edge: Color::WHITE.alpha(0.07),
            composer_edge: Color::WHITE.alpha(0.07),
            box_edge: Color::WHITE.alpha(0.11),
            focus_edge: c("#A0A0A0"),
            pick_edge: Color::WHITE.alpha(0.24),
            chosen_edge: Color::TRANSPARENT,
            picture_mat: c("#E6E6E6"),
            divider: Color::WHITE.alpha(0.12),
            board_dot: Color::WHITE.alpha(0.12),
            resize_hover: Color::WHITE.alpha(0.24),
            resize_active: Color::WHITE.alpha(0.40),
            grip: c("#666666"),
            grip_firm: c("#A6A6A6"),
            gutter: c("#1B1A1A"),
            composer_surface: c("#222120"),
            composer_tray: c("#222120"),
            composer_pill: c("#2A2928"),
            popover_bg: c("#262524"),
            bubble_user: c("#282726"),
            code_chip: c("#2A2928"),
            chip_bg: c("#282726"),
            badge_bg: c("#3A3A3A"),
            on_badge: c("#EDEDED"),
            link: c("#A3B1FF"),
            // Translucent white ink layers: always visibly lighten every dark surface.
            hover: Color::WHITE.alpha(0.06),
            press: Color::WHITE.alpha(0.095),
            selected: Color::WHITE.alpha(0.08),
            nav_selected: Color::WHITE.alpha(0.12),
            text,
            text_muted,
            text_dim: c("#96928C"),
            ground_muted: c("#CFCBC5"),
            text_quiet: c("#A09B95"),
            code_well: c("#1E1D1C"),
            primary_key: c("#F4F2EF"),
            primary_key_fg: c("#141414"),
            primary_key_hover: c("#DCDCDC"),
            primary_key_press: c("#C9C9C9"),
            disabled_send_bg: c("#34322F"),
            disabled_send_fg: c("#ACA8A2"),
            attention: brand_orange(),
            danger_bg: c("#C93636"),
            danger_hover: c("#B22D2D"),
            danger_press: c("#982525"),
            danger_text: c("#FB9595"),
            ground_danger: c("#FB9595"),
            on_danger: c("#FFFFFF"),
            success_text: c("#6EE787"),
            // GitHub Primer's dark amber: 7.1:1 on the pane card.
            mark_running: c("#D29922"),
            merged_text: c("#C79FFF"),
            diff_add: c("#3FB950"),
            diff_remove: c("#F85149"),
            diff_add_text: c("#6EE787"),
            diff_remove_text: c("#FB9595"),
            changed_lines: ChangedLines::GreenRed,
            diff_fold: c("#1E1D1C"),
            switch_on: c("#F4F2EF"),
            switch_off: c("#6B6B6B"),
            switch_thumb: c("#F4F4F4"),
            switch_on_thumb: c("#141414"),
            segment_thumb: Color::WHITE.alpha(0.14),
            scrim: Color::BLACK.alpha(0.55),
            pin: c("#FB6A22"),
            on_pin: c("#171717"),
            veil: Color::WHITE.alpha(0.014),
            transparent: Color::TRANSPARENT,
            // Panes read by a hairline against the ground, and float over it by a soft shadow.
            elevation: ElevationScale {
                sheet_contact: shadow(0.0, 0.0, 1.0, Color::WHITE.alpha(0.08)),
                sheet_ambient: shadow(8.0, 32.0, 0.0, Color::BLACK.alpha(0.40)),
                box_contact: shadow(1.0, 2.0, 0.0, Color::BLACK.alpha(0.30)),
                box_ambient: shadow(6.0, 24.0, 0.0, Color::BLACK.alpha(0.28)),
                modal_contact: shadow(1.0, 3.0, 0.0, Color::BLACK.alpha(0.40)),
                modal_ambient: shadow(16.0, 44.0, 0.0, Color::BLACK.alpha(0.55)),
            },
        }
    } else {
        MollyColors {
            // A clear step under the white page, as dark's ground is under its page.
            tray: c("#F1EFEC"),
            // Allow for the darker backdrop showing through pressed, selected rows.
            ground_glass: c("#F1EFEC").alpha(0.80),
            ground_frost: c("#F1EFEC").alpha(0.97),
            page_card: c("#FFFFFF"),
            card_panel: c("#F8F7F5"),
            card_edge: Color::BLACK.alpha(0.08),
            composer_edge: Color::BLACK.alpha(0.08),
            box_edge: Color::BLACK.alpha(0.14),
            focus_edge: c("#707070"),
            pick_edge: Color::BLACK.alpha(0.22),
            chosen_edge: Color::TRANSPARENT,
            picture_mat: c("#F4F4F4"),
            divider: Color::BLACK.alpha(0.10),
            board_dot: Color::BLACK.alpha(0.18),
            resize_hover: Color::BLACK.alpha(0.20),
            resize_active: Color::BLACK.alpha(0.36),
            grip: c("#ABABAB"),
            grip_firm: c("#6E6E6E"),
            gutter: c("#FBFAF9"),
            composer_surface: c("#FFFFFF"),
            composer_tray: c("#FFFFFF"),
            composer_pill: c("#F2F0ED"),
            popover_bg: c("#FFFFFF"),
            bubble_user: c("#EDEBE7"),
            code_chip: c("#F1EFEC"),
            chip_bg: c("#F1EFEC"),
            badge_bg: c("#DCDCDC"),
            on_badge: c("#141414"),
            link: c("#2F55C8"),
            // The active session sits one step darker than the light sidebar.
            hover: Color::BLACK.alpha(0.06),
            press: Color::BLACK.alpha(0.11),
            selected: Color::BLACK.alpha(0.07),
            nav_selected: Color::BLACK.alpha(0.08),
            text,
            text_muted,
            text_dim: c("#64615C"),
            // Darker than on a page, so a chat's title stands off its facts on the pale ground.
            ground_muted: c("#3A3834"),
            text_quiet: c("#5C5954"),
            code_well: c("#F8F7F5"),
            primary_key: c("#1B1A18"),
            primary_key_fg: c("#F5F5F5"),
            primary_key_hover: c("#303030"),
            primary_key_press: c("#464646"),
            disabled_send_bg: c("#DAD7D2"),
            disabled_send_fg: c("#4F4C48"),
            attention: c("#DC4F0C"),
            danger_bg: c("#C62828"),
            danger_hover: c("#A91E1E"),
            danger_press: c("#921919"),
            danger_text: c("#A81B1B"),
            ground_danger: c("#A81B1B"),
            on_danger: c("#FFFFFF"),
            success_text: c("#1B672E"),
            // GitHub Primer's light amber: 4.9:1 on white.
            mark_running: c("#9A6700"),
            merged_text: c("#6B2FBA"),
            diff_add: c("#34CF63"),
            diff_remove: c("#FF5C5C"),
            diff_add_text: c("#1B672E"),
            diff_remove_text: c("#A81B1B"),
            changed_lines: ChangedLines::GreenRed,
            diff_fold: c("#F8F7F5"),
            switch_on: c("#1B1A18"),
            switch_off: c("#8A8A8A"),
            switch_thumb: c("#FFFFFF"),
            switch_on_thumb: c("#F5F5F5"),
            segment_thumb: c("#FFFFFF"),
            // Enough to set a dialog apart: any more turns a white window a heavy grey.
            scrim: Color::BLACK.alpha(0.14),
            pin: c("#E5560F"),
            on_pin: c("#171717"),
            veil: Color::BLACK.alpha(0.013),
            transparent: Color::TRANSPARENT,
            elevation: ElevationScale {
                sheet_contact: shadow(0.0, 0.0, 1.0, Color::BLACK.alpha(0.07)),
                sheet_ambient: shadow(8.0, 32.0, 0.0, Color::BLACK.alpha(0.07)),
                box_contact: shadow(1.0, 2.0, 0.0, Color::BLACK.alpha(0.04)),
                box_ambient: shadow(6.0, 24.0, 0.0, Color::BLACK.alpha(0.06)),
                modal_contact: shadow(1.0, 3.0, 0.0, Color::BLACK.alpha(0.08)),
                modal_ambient: shadow(16.0, 44.0, 0.0, Color::BLACK.alpha(0.14)),
            },
        }
    }
}

/// How much of the picture's light lies on the ground, and the darkest or lightest it may be there
/// (`backdrop::light`), so that the sidebar reads whatever the picture is.
pub(crate) const fn light_alpha(dark: bool) -> f32 {
    if dark { 0.50 } else { 0.34 }
}
pub(crate) const fn light_range(dark: bool) -> [u8; 2] {
    if dark { [0, 0x54] } else { [0xC8, 0xFF] }
}

/// The ground under the darkest and the lightest light a picture can put on it.
fn lit_grounds(mc: &MollyColors) -> [Color; 2] {
    let dark = mc.tray.luminance() < 0.2;
    light_range(dark).map(|v| {
        let v = dec(f32::from(v) / 255.0);
        over(Color { r: v, g: v, b: v, a: light_alpha(dark) }, mc.tray)
    })
}

fn mix(from: Color, to: Color, t: f32) -> Color {
    let lerp = |a: f32, b: f32| a + (b - a) * t;
    Color { r: lerp(from.r, to.r), g: lerp(from.g, to.g), b: lerp(from.b, to.b), a: lerp(from.a, to.a) }
}

fn dec(v: f32) -> f32 {
    rune::color::extended_srgb_decode(v)
}
fn enc(v: f32) -> f32 {
    rune::color::extended_srgb_encode(v)
}

/// Composite in sRGB as the window does, over an opaque backdrop.
pub fn over(layer: Color, bg: Color) -> Color {
    let channel = |l: f32, b: f32| dec(layer.a * enc(l) + (1.0 - layer.a) * enc(b));
    Color { r: channel(layer.r, bg.r), g: channel(layer.g, bg.g), b: channel(layer.b, bg.b), a: 1.0 }
}

fn ratio(a: Color, b: Color) -> f32 {
    let (x, y) = (a.luminance() + 0.05, b.luminance() + 0.05);
    x.max(y) / x.min(y)
}

fn toward(color: Color, fallback: Color, good: impl Fn(Color) -> bool) -> Color {
    if good(color) {
        return color;
    }
    if !good(fallback) {
        return fallback;
    }
    let (mut lo, mut hi) = (0.0, 1.0);
    for _ in 0..14 {
        let mid = (lo + hi) * 0.5;
        if good(mix(color, fallback, mid)) {
            hi = mid;
        } else {
            lo = mid;
        }
    }
    mix(color, fallback, hi)
}

fn ink(dark: bool) -> Color {
    if dark { c("#FAFAFA") } else { c("#101010") }
}

fn readable(color: Color, dark: bool, backgrounds: &[Color], target: f32) -> Color {
    let fits = |fg: Color, target| {
        backgrounds.iter().all(|&bg| {
            (if dark { fg.luminance() > bg.luminance() } else { fg.luminance() < bg.luminance() })
                && ratio(fg, bg) >= target
        })
    };
    let fallback = ink(dark);
    // If a tint cannot reach the requested higher ratio, still take the highest safe contrast.
    toward(color.alpha(1.0), fallback, |fg| fits(fg, target))
}

/// [`readable`], for a colour that means something: only its lightness moves, so a red stays red
/// where a mix with the ink would have washed it out.
fn hued(color: Color, dark: bool, backgrounds: &[Color], target: f32) -> Color {
    let color = color.alpha(1.0);
    let fits = |fg: Color| readable(fg, dark, backgrounds, target) == fg;
    if fits(color) {
        return color;
    }
    let [l, a, b, _] = color.to_oklab();
    let (chroma, hue) = (a.hypot(b), b.atan2(a).to_degrees());
    let end = ink(dark).to_oklab()[0];
    let at = |t: f32| rune::oklch_mapped(l + (end - l) * t, chroma, hue);
    let (mut lo, mut hi) = (0.0, 1.0);
    for _ in 0..12 {
        let mid = (lo + hi) * 0.5;
        if fits(at(mid)) {
            hi = mid;
        } else {
            lo = mid;
        }
    }
    let found = at(hi);
    if fits(found) { found } else { readable(color, dark, backgrounds, target) }
}

fn bounded_surface(color: Color, base: Color, dark: bool) -> Color {
    toward(over(color, base), base, |bg| if dark { bg.luminance() <= 0.045 } else { bg.luminance() >= 0.78 })
}

pub(crate) fn parse_color(value: &str) -> Option<Color> {
    let digits = value.strip_prefix('#')?;
    let byte = |start| u8::from_str_radix(digits.get(start..start + 2)?, 16).ok();
    match digits.len() {
        3 | 4 => {
            let mut n = digits.chars().map(|ch| ch.to_digit(16).map(|n| (n * 17) as u8));
            let decode = |v: u8| dec(f32::from(v) / 255.0);
            let (r, g, b) = (decode(n.next()??), decode(n.next()??), decode(n.next()??));
            let a = if digits.len() == 4 { f32::from(n.next()??) / 255.0 } else { 1.0 };
            Some(Color { r, g, b, a })
        }
        6 | 8 => {
            let decode = |v: u8| dec(f32::from(v) / 255.0);
            Some(Color {
                r: decode(byte(0)?),
                g: decode(byte(2)?),
                b: decode(byte(4)?),
                a: if digits.len() == 8 { f32::from(byte(6)?) / 255.0 } else { 1.0 },
            })
        }
        _ => None,
    }
}

fn contrast_target(contrast: Contrast) -> f32 {
    match contrast {
        Contrast::Standard => 4.52,
        Contrast::High => 5.65,
        Contrast::Maximum => 7.0,
    }
}

fn glass_tints(dark: bool, opacity: GlassOpacity) -> (f32, f32) {
    match (dark, opacity) {
        (true, GlassOpacity::Low) => (0.78, 0.90),
        (false, GlassOpacity::Low) => (0.82, 0.93),
        (true, GlassOpacity::Standard) => (0.83, 0.96),
        (false, GlassOpacity::Standard) => (0.87, 0.97),
        (true, GlassOpacity::High) => (0.93, 0.98),
        (false, GlassOpacity::High) => (0.94, 0.99),
        (_, GlassOpacity::Opaque) => (1.0, 1.0),
    }
}

/// The solid surfaces rows and text sit on, in every state they take there.
fn solid_backgrounds(mc: &MollyColors) -> impl Iterator<Item = Color> {
    let layers = [mc.transparent, mc.hover, mc.press];
    let rows = [mc.tray, mc.page_card, mc.card_panel, mc.composer_surface, mc.popover_bg];
    let plain = [
        mc.composer_tray,
        mc.composer_pill,
        mc.bubble_user,
        mc.gutter,
        mc.diff_fold,
        mc.code_chip,
        mc.chip_bg,
        mc.code_well,
    ];
    let selected = mc.selected;
    plain
        .into_iter()
        .chain(rows)
        .chain(rows.map(|bg| over(selected, bg)))
        .flat_map(move |bg| layers.map(|layer| over(layer, bg)))
}

/// Where the dim ink may go: pages, cards and panels, and lighter surfaces until they're pressed.
fn dim_backgrounds(mc: &MollyColors) -> impl Iterator<Item = Color> {
    let (rest, hover, press) = (mc.transparent, mc.hover, mc.press);
    let page = [mc.page_card, mc.card_panel, mc.composer_tray, mc.gutter, mc.diff_fold, mc.code_well]
        .into_iter()
        .flat_map(move |bg| [rest, hover, press].map(|layer| over(layer, bg)));
    page.chain(
        [mc.composer_surface, mc.popover_bg].into_iter().flat_map(move |bg| [rest, hover].map(|layer| over(layer, bg))),
    )
}

/// Where the ground's quiet ink may go: the ground over any backdrop, and pages, but no selection.
fn quiet_backgrounds(mc: &MollyColors) -> impl Iterator<Item = Color> {
    let layers = [mc.transparent, mc.hover, mc.press];
    [mc.ground_glass, mc.ground_frost]
        .into_iter()
        .flat_map(|ground| [over(ground, Color::WHITE), over(ground, Color::BLACK)])
        .chain(lit_grounds(mc))
        .chain([
            mc.tray,
            mc.page_card,
            mc.card_panel,
            mc.composer_surface,
            mc.composer_tray,
            mc.composer_pill,
            mc.popover_bg,
        ])
        .flat_map(move |bg| layers.map(|layer| over(layer, bg)))
}

fn text_backgrounds(mc: &MollyColors) -> impl Iterator<Item = Color> {
    let layers = [mc.transparent, mc.hover, mc.press];
    [
        mc.page_card,
        mc.card_panel,
        mc.composer_surface,
        mc.composer_tray,
        mc.composer_pill,
        mc.popover_bg,
        mc.bubble_user,
        mc.gutter,
        mc.diff_fold,
        mc.code_chip,
        mc.chip_bg,
        mc.tray,
    ]
    .into_iter()
    .chain(
        [mc.ground_glass, mc.ground_frost]
            .into_iter()
            .flat_map(|ground| [over(ground, Color::WHITE), over(ground, Color::BLACK)]),
    )
    .chain(lit_grounds(mc))
    .flat_map(move |bg| [bg, over(mc.selected, bg), over(mc.nav_selected, bg)])
    .flat_map(move |bg| layers.map(|layer| over(layer, bg)))
}

fn appearance_colors(
    dark: bool,
    contrast: Contrast,
    opacity: GlassOpacity,
    imported: Option<&InstalledTheme>,
) -> MollyColors {
    let mut mc = default_colors(dark);
    let theme = imported.filter(|t| t.dark == dark);
    let token = |name: &str| theme.and_then(|t| t.colors.get(name)).and_then(|s| parse_color(s));
    if let Some(bg) = token("editor.background") {
        let base = mc.page_card;
        mc.page_card = bounded_surface(bg, base, dark);
        // Every surface keeps Molly's own step from the page, in the theme's hue: a panel stays
        // above a dark page, and a well below a light one, however tinted the page is.
        let step = |page: f32, surface: f32, base: f32| dec((enc(page) + enc(surface) - enc(base)).clamp(0.0, 1.0));
        let page = mc.page_card;
        let stepped = |s: Color| Color {
            r: step(page.r, s.r, base.r),
            g: step(page.g, s.g, base.g),
            b: step(page.b, s.b, base.b),
            a: 1.0,
        };
        // What is as white as Molly's light page (the chat box, menus) is lighter than a tinted one.
        let tint =
            |surface: Color| if !dark && surface == base { tone(page, Color::WHITE, 0.55) } else { stepped(surface) };
        mc.card_panel = tint(mc.card_panel);
        mc.composer_surface = tint(mc.composer_surface);
        mc.composer_tray = tint(mc.composer_tray);
        mc.composer_pill = tint(mc.composer_pill);
        mc.popover_bg = tint(mc.popover_bg);
        if !dark {
            mc.segment_thumb = mc.popover_bg;
        }
        mc.bubble_user = tint(mc.bubble_user);
        mc.code_chip = tint(mc.code_chip);
        mc.code_well = tint(mc.code_well);
        mc.chip_bg = tint(mc.chip_bg);
        mc.badge_bg = tint(mc.badge_bg);
        mc.disabled_send_bg = tint(mc.disabled_send_bg);
        mc.gutter = tint(mc.gutter);
        mc.diff_fold = tint(mc.diff_fold);
    }
    if let Some(side) = token("sideBar.background") {
        mc.tray = bounded_surface(side, mc.tray, dark);
    } else if theme.is_some() {
        mc.tray = mix(mc.tray, mc.page_card, 0.65);
    }
    let (material, blur) = glass_tints(dark, opacity);
    // Keep the untinted material under a predictable range even with an imported surface.
    let tint = if theme.is_some() { mix(default_colors(dark).tray, mc.tray, 0.50) } else { mc.tray };
    let material = if theme.is_some() {
        match opacity {
            GlassOpacity::Low => 0.86,
            GlassOpacity::Standard => 0.90,
            GlassOpacity::High => 0.95,
            GlassOpacity::Opaque => 1.0,
        }
    } else {
        material
    };
    mc.ground_glass = tint.alpha(material);
    mc.ground_frost = tint.alpha(blur);
    let backgrounds = text_backgrounds(&mc).collect::<Vec<_>>();
    let high = contrast_target(contrast);
    let emphasis = match contrast {
        Contrast::Standard => 0.0,
        Contrast::High => 0.27,
        Contrast::Maximum => 0.58,
    };
    let adjusted = |color| readable(mix(color, ink(dark), emphasis), dark, &backgrounds, high);
    mc.text = adjusted(token("editor.foreground").unwrap_or(mc.text));
    let muted = token("descriptionForeground").unwrap_or(mc.text_muted);
    mc.ground_muted = adjusted(token("descriptionForeground").unwrap_or(mc.ground_muted));
    let within = |color, on: &[Color]| readable(mix(color, ink(dark), emphasis), dark, on, high);
    mc.text_muted = within(muted, &solid_backgrounds(&mc).collect::<Vec<_>>());
    // An imported theme has no third level of its own: it's its second, further toward the page.
    let dim = if theme.is_some() { tone(mc.page_card, mc.text_muted, 0.68) } else { mc.text_dim };
    mc.text_dim = within(dim, &dim_backgrounds(&mc).collect::<Vec<_>>());
    mc.text_quiet =
        within(token("sideBar.foreground").unwrap_or(mc.text_quiet), &quiet_backgrounds(&mc).collect::<Vec<_>>());
    let status = |color, on: &[Color]| hued(mix(color, ink(dark), emphasis), dark, on, high);
    mc.ground_danger = status(mc.danger_text, &backgrounds);
    // The rest sit on solid surfaces only. Checked against the glass too, they'd all go white.
    let solid = solid_backgrounds(&mc).collect::<Vec<_>>();
    // A theme that names no colour for links has one for blue.
    let link = token("textLink.foreground").or(token("terminal.ansiBlue")).unwrap_or(mc.link);
    mc.link = status(link, &solid);
    mc.danger_text = status(mc.danger_text, &solid);
    mc.success_text = status(mc.success_text, &solid);
    mc.merged_text = status(mc.merged_text, &solid);
    mc.disabled_send_fg =
        readable(if theme.is_some() { mc.text_muted } else { mc.disabled_send_fg }, dark, &[mc.disabled_send_bg], high);
    (mc.diff_add_text, mc.diff_remove_text) = (mc.success_text, mc.danger_text);
    // Marks sit on pane cards and their row states only; checking them against every glass
    // tint would wash their colour toward the ink.
    let card =
        [mc.page_card, over(mc.hover, mc.page_card), over(mc.press, mc.page_card), over(mc.selected, mc.page_card)];
    mc.mark_running = readable(mix(mc.mark_running, ink(dark), emphasis), dark, &card, 3.0);
    // The dot also sits on the sidebar, where the chat that waits may be the chosen one.
    let rows = [mc.page_card, over(mc.selected, mc.page_card), mc.tray, over(mc.nav_selected, mc.tray)];
    mc.attention = readable(mc.attention, dark, &rows, 3.0);
    let edge = token("panel.border").unwrap_or(mc.card_edge);
    let edge = readable(edge, dark, &[mc.tray, mc.page_card], 2.0);
    let extra = match contrast {
        Contrast::Standard => 0.0,
        Contrast::High => 0.14,
        Contrast::Maximum => 0.27,
    };
    let edge_alpha = (token("panel.border").map_or(mc.card_edge.a, |c| c.a.min(0.22)) + extra).min(1.0);
    mc.card_edge = edge.alpha(edge_alpha);
    let outline = match contrast {
        Contrast::Standard => 1.6,
        Contrast::High => 3.1,
        Contrast::Maximum => 4.5,
    };
    mc.composer_edge =
        readable(over(mc.card_edge, mc.composer_surface), dark, &[mc.page_card, mc.composer_surface], outline);
    mc.box_edge = if contrast == Contrast::Standard {
        edge.alpha((edge_alpha + 0.05).max(mc.box_edge.a))
    } else {
        mc.composer_edge
    };
    mc.divider = edge.alpha((edge_alpha + 0.04).max(mc.divider.a));
    let seam = [mc.tray, mc.page_card];
    mc.grip = readable(mix(mc.grip, ink(dark), emphasis), dark, &seam, 2.0);
    mc.grip_firm = readable(mix(mc.grip_firm, ink(dark), emphasis), dark, &seam, 3.0);
    mc.elevation.sheet_contact.color = mc.card_edge;
    let neutral = mc.focus_edge;
    mc.focus_edge = readable(token("focusBorder").unwrap_or(mc.focus_edge), dark, &backgrounds, 3.0);
    // More contrast asks for a line that can't be missed.
    if contrast != Contrast::Standard {
        mc.pick_edge = mc.focus_edge;
        mc.chosen_edge = readable(neutral, dark, &backgrounds, outline);
    }
    // Some themes draw their button by its edge, or in a grey halfway to the page. As Molly's main
    // button either looks switched off, so the main button stays Molly's there.
    let stands_out = |button: &Color| {
        let fill = over(*button, mc.composer_surface);
        let [_, a, b, _] = fill.to_oklab();
        let contrast = ratio(fill, mc.composer_surface);
        contrast >= 4.5 || contrast >= 1.9 && a.hypot(b) >= 0.05
    };
    if let Some(button) = token("button.background").filter(stands_out) {
        mc.primary_key = readable(button, dark, &[mc.composer_surface, mc.popover_bg], 3.0);
        // Keep the button fills on one side of their label through all interaction states.
        mc.primary_key_hover = mix(mc.primary_key, ink(dark), 0.10);
        mc.primary_key_press = mix(mc.primary_key, ink(dark), 0.20);
        let fills = [mc.primary_key, mc.primary_key_hover, mc.primary_key_press];
        let label = token("button.foreground").unwrap_or(mc.primary_key_fg);
        mc.primary_key_fg = readable(label, !dark, &fills, 4.52);
        if fills.iter().any(|&fill| ratio(mc.primary_key_fg, fill) < 4.5) {
            mc.primary_key = readable(button, dark, &[ink(!dark)], 4.8);
            mc.primary_key_hover = mix(mc.primary_key, ink(dark), 0.10);
            mc.primary_key_press = mix(mc.primary_key, ink(dark), 0.20);
            mc.primary_key_fg = ink(!dark);
        }
    }
    mc
}

/// `mc` for a chat whose text lies straight on a picture. Links and results are as strong as on the
/// ground there, which costs them some colour.
fn over_picture(mc: MollyColors, dark: bool, contrast: Contrast) -> MollyColors {
    let under = text_backgrounds(&mc).collect::<Vec<_>>();
    let strong = |color| hued(color, dark, &under, contrast_target(contrast));
    MollyColors {
        text_muted: mc.ground_muted,
        text_dim: mc.ground_muted,
        link: strong(mc.link),
        danger_text: mc.ground_danger,
        success_text: strong(mc.success_text),
        merged_text: strong(mc.merged_text),
        diff_add_text: strong(mc.diff_add_text),
        diff_remove_text: strong(mc.diff_remove_text),
        ..mc
    }
}

/// `mc` with changed lines in the colours chosen for them.
fn with_changed_lines(mut mc: MollyColors, dark: bool, contrast: Contrast, lines: ChangedLines) -> MollyColors {
    mc.changed_lines = lines;
    if lines == ChangedLines::GreenRed {
        return mc;
    }
    let [add, remove, add_text, remove_text] =
        if dark { ["#4C9BFF", "#F59A23", "#8FC1FF", "#FFB866"] } else { ["#2F8CFF", "#FF9A1A", "#0B57B8", "#8F4700"] }
            .map(c);
    // Counts sit on pages and cards, never on a chosen row.
    let under = dim_backgrounds(&mc).collect::<Vec<_>>();
    let read = |color| hued(color, dark, &under, contrast_target(contrast));
    MollyColors {
        diff_add: add,
        diff_remove: remove,
        diff_add_text: read(add_text),
        diff_remove_text: read(remove_text),
        ..mc
    }
}

impl MollyColors {
    /// The line around the raised part of a segmented control.
    pub fn thumb_edge(&self) -> Color {
        if self.chosen_edge.a > 0.0 { self.chosen_edge } else { self.card_edge }
    }
}

/// What's chosen among its neighbours: `fill`, and with more contrast a line all the way round.
/// Borders take no space, so choosing moves nothing.
pub fn chosen(e: El, fill: Color, mc: &MollyColors) -> El {
    e.fill(fill).border(1.0, mc.chosen_edge)
}

/// [`chosen`] if it is `on`. A row, tab or key that can be.
pub fn choice(e: El, on: bool, mc: &MollyColors) -> El {
    if on { chosen(e, mc.selected, mc) } else { e.fill(mc.transparent) }
}

/// Text inks per theme: (base, muted, faint). Muted and faint hold >= 4.5:1 on every surface
/// above, at rest and under hover and selected (see the contrast test below).
fn inks(dark: bool) -> (Color, Color, Color) {
    if dark { (c("#F4F2EF"), c("#BCB8B2"), c("#BCB8B2")) } else { (c("#1B1A18"), c("#4F4C47"), c("#4F4C47")) }
}

/// Molly's type scale: 13pt UI, 14pt body on a 22pt line, 12pt small labels, 13pt mono.
fn type_scale(k: &mut Kit) {
    let ty = &mut k.ty;
    ty.ui = TextStyle::new(13.0, 400.0).lh(20.0);
    ty.ui_medium = TextStyle::new(13.0, 500.0).lh(20.0);
    ty.ui_compact = TextStyle::new(13.0, 400.0).lh(16.0).tracking(-0.04);
    ty.small = TextStyle { features: "'tnum' 1", ..TextStyle::new(12.0, 400.0).lh(16.0) };
    ty.small_medium = TextStyle::new(12.0, 500.0).lh(16.0);
    ty.body = TextStyle::new(14.0, 400.0).lh(22.0);
    ty.body_medium = TextStyle::new(14.0, 500.0).lh(22.0);
    ty.text_small = TextStyle::new(13.0, 400.0).lh(20.0);
    ty.text_small_medium = TextStyle::new(13.0, 500.0).lh(20.0);
    ty.text_xsmall = TextStyle::new(12.0, 400.0).lh(18.0);
    ty.text_xsmall_medium = TextStyle::new(12.0, 500.0).lh(18.0);
    ty.mono = TextStyle::new(12.5, 400.0).mono().lh(20.0);
    k.metrics.text_area = Some(rune_kit::TextAreaMetrics { style: ty.body, padding: GUTTER });
}

/// An answer's words: the body size on a taller line, since its lines run about 100 characters.
pub fn prose(k: &Kit) -> TextStyle {
    k.ty.body.lh(24.0)
}

/// An answer's headings, from its title down to a label on a few lines.
pub fn prose_heading(level: u8) -> TextStyle {
    match level {
        1 => TextStyle::new(20.0, 600.0).lh(28.0).tracking(-0.3),
        2 => TextStyle::new(17.0, 600.0).lh(24.0).tracking(-0.2),
        3 => TextStyle::new(15.0, 600.0).lh(24.0).tracking(-0.1),
        _ => TextStyle::new(14.0, 600.0).lh(24.0),
    }
}

/// A page's own title (an open pull request): 20 on a 28 line, medium.
pub fn title_type(_k: &Kit) -> TextStyle {
    TextStyle::new(20.0, 500.0).lh(28.0).tracking(-0.35)
}

/// A short code to read and type elsewhere.
pub fn code_to_copy(k: &Kit) -> TextStyle {
    TextStyle { size: 24.0, weight: 500.0, ..k.ty.mono }.lh(32.0)
}

/// A new chat's heading, the largest words in the app; a step smaller in a narrow pane.
pub fn launch_title(narrow: bool) -> TextStyle {
    if narrow {
        TextStyle::new(24.0, 500.0).lh(30.0).tracking(-0.55)
    } else {
        TextStyle::new(34.0, 500.0).lh(42.0).tracking(-1.1)
    }
}

/// "Welcome to", over a wordmark `mark` points wide (`onboarding/arrival.rs`).
pub fn arrival_title(mark: f32) -> TextStyle {
    let size = (mark * 0.095).round().clamp(18.0, 40.0);
    TextStyle::new(size, 500.0).lh((size * 1.25).round()).tracking(size * -0.022)
}

/// What fills a chat's context (`context_card.rs`): one neutral ramp, quietest first, so its
/// parts read by weight and the gaps between them, never by hue.
#[derive(Clone, Copy)]
pub struct ContextInk {
    quiet: Color,
    strong: Color,
    /// The newest tokens, a step past the strongest part.
    pub newest: Color,
    pub track: Color,
    /// The number and the words near the limit, and the room that's left there.
    pub warn: Color,
    pub warn_track: Color,
}

impl ContextInk {
    /// Part `i` of `n`.
    pub fn part(&self, i: usize, n: usize) -> Color {
        if n < 2 { self.strong } else { tone(self.quiet, self.strong, i.min(n - 1) as f32 / (n - 1) as f32) }
    }
}

/// Halfway to the eye, where `mix` is halfway in light.
fn tone(from: Color, to: Color, t: f32) -> Color {
    let lerp = |a: f32, b: f32| dec(enc(a) + (enc(b) - enc(a)) * t);
    Color { r: lerp(from.r, to.r), g: lerp(from.g, to.g), b: lerp(from.b, to.b), a: 1.0 }
}

/// Every part holds 3:1 on the track, and the warning reads as text, on a popover and in a header.
pub fn context_ink(mc: &MollyColors) -> ContextInk {
    let dark = mc.page_card.luminance() < 0.2;
    let grounds = [mc.popover_bg, mc.page_card];
    let track = mc.press;
    let warn = readable(mc.mark_running, dark, &grounds, 4.52);
    ContextInk {
        quiet: readable(tone(mc.popover_bg, mc.text, 0.3), dark, &grounds.map(|bg| over(track, bg)), 3.0),
        strong: tone(mc.text, mc.popover_bg, 0.16),
        newest: mc.text,
        track,
        warn,
        warn_track: warn.alpha(0.42),
    }
}

/// The colours an attachment's small document mark comes in (`pages/attachments.rs`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Mark {
    Grey,
    Blue,
    Teal,
    Red,
    Green,
    Purple,
    Slate,
    Orange,
}

/// A mark's fill and the glyph on it. One set for both themes: each fill holds 3:1 under white.
pub fn mark_ink(mark: Mark) -> (Color, Color) {
    let fill = match mark {
        Mark::Grey => "#757575",
        Mark::Blue => "#3B74DB",
        Mark::Teal => "#1F8A83",
        Mark::Red => "#D24A41",
        Mark::Green => "#2F8F55",
        Mark::Purple => "#8559D6",
        Mark::Slate => "#5B6470",
        Mark::Orange => "#DB5A16",
    };
    (c(fill), Color::WHITE)
}

/// The remove key over a tile's picture: dark glass, so it reads on any of them.
pub fn on_picture() -> (Color, Color) {
    (Color::BLACK.alpha(0.58), Color::WHITE)
}

/// The profile picture's colours (`avatar.rs`), light to deep around the brand orange, as sRGB
/// bytes: they fill an image, not an element.
pub const AVATAR_RAMP: [[u8; 3]; 4] = [[0xFF, 0xD8, 0x9A], [0xFF, 0x9E, 0x4F], [0xFB, 0x6A, 0x22], [0xB8, 0x3A, 0x12]];

/// Each drawn picture's four colours, light to deep: one hue apiece, so they tell apart at 20pt.
pub fn avatar_ramp(picture: crate::avatar::Drawn) -> [[u8; 3]; 4] {
    use crate::avatar::Drawn;
    match picture {
        Drawn::Name => AVATAR_RAMP,
        Drawn::Tide => [[0xD6, 0xEE, 0xFF], [0x74, 0xBE, 0xFA], [0x2F, 0x7B, 0xEA], [0x17, 0x3F, 0x9C]],
        Drawn::Fern => [[0xE9, 0xF8, 0xB0], [0x9A, 0xD7, 0x5C], [0x3E, 0x9F, 0x48], [0x14, 0x57, 0x3A]],
        Drawn::Dusk => [[0xFF, 0xDC, 0xC4], [0xF9, 0x8F, 0xB4], [0x9A, 0x56, 0xD8], [0x43, 0x28, 0x9A]],
        Drawn::Bloom => [[0xFF, 0xE3, 0xEC], [0xFF, 0x9D, 0xBB], [0xEE, 0x4F, 0x86], [0xA0, 0x1C, 0x57]],
        Drawn::Ripple => [[0xD2, 0xFA, 0xEC], [0x6F, 0xDE, 0xC6], [0x1F, 0xA3, 0x9B], [0x0C, 0x55, 0x63]],
        Drawn::Moon => [[0xF6, 0xF4, 0xEF], [0xC0, 0xBE, 0xBB], [0x7A, 0x79, 0x80], [0x4A, 0x49, 0x52]],
        Drawn::Honey => [[0xFF, 0xF3, 0xB8], [0xFF, 0xD2, 0x50], [0xEF, 0xA2, 0x1E], [0xB4, 0x70, 0x0C]],
    }
}

/// The colours of someone else's picture, picked by their name.
pub fn person_ramp(hash: u32) -> [[u8; 3]; 4] {
    use crate::avatar::Drawn::{Bloom, Dusk, Fern, Honey, Name, Ripple, Tide};
    const HUES: [crate::avatar::Drawn; 7] = [Name, Tide, Fern, Dusk, Bloom, Ripple, Honey];
    avatar_ramp(HUES[hash as usize % HUES.len()])
}

/// The hairline inside a profile photo: a white one would vanish into a light card, and a black
/// one into a dark card. A middle grey, so it shows on both.
pub fn photo_edge() -> Color {
    c("#808080").alpha(0.28)
}

/// What a photo with clear parts is laid on when it becomes a profile picture.
pub const AVATAR_MAT: [u8; 3] = [0xF6, 0xF4, 0xEF];

/// A program's own words, or an address, in the small line's size.
pub fn mono_small(k: &Kit) -> TextStyle {
    TextStyle { size: k.ty.small.size, line_height: k.ty.small.line_height, ..k.ty.mono }
}

/// The letter inside a project badge.
pub fn badge_type(_k: &Kit) -> TextStyle {
    TextStyle::new(9.0, 600.0).lh(10.0)
}

/// Molly's kit. Under Reduce Motion its control spring is `Spring::NONE`, so the
/// switches, segmented thumbs and bars built from `k.motion` land in the same frame.
pub fn kit(dark: bool, reduced_motion: bool) -> Kit {
    // Palette derivation is independent of window state; only motion changes per frame.
    static DARK: LazyLock<Kit> = LazyLock::new(|| base_kit(true, default_colors(true)));
    static LIGHT: LazyLock<Kit> = LazyLock::new(|| base_kit(false, default_colors(false)));
    let mut k = FRAME.with_borrow(|frame| {
        frame
            .as_ref()
            .map_or_else(|| if dark { DARK.clone() } else { LIGHT.clone() }, |f| f.kits[usize::from(dark)].clone())
    });
    if reduced_motion {
        k.motion.control = Spring::NONE;
    }
    k
}

fn base_kit(dark: bool, mc: MollyColors) -> Kit {
    let (base, muted, faint) = (mc.text, mc.text_muted, mc.text_dim);
    let mut k = Kit::from_palette(PaletteSeed { bg: mc.page_card, fg: base, accent: brand_orange() });
    use crate::icons;
    k.glyph = rune_kit::Glyphs {
        check: &icons::CHECK,
        check_small: &icons::CHECK,
        chevron_down: &icons::CHEVRON_DOWN,
        chevron_up: &icons::CHEVRON_UP,
        caret_right: &icons::CHEVRON_RIGHT,
        triangle_down: &icons::CHEVRON_DOWN,
        triangle_right: &icons::CHEVRON_RIGHT,
        close: &icons::CLOSE,
        clear: &icons::CIRCLE_X,
        copy: &icons::COPY,
        search: &icons::SEARCH,
        lock: &icons::LOCK,
        eye: &icons::EYE,
        eye_off: &icons::EYE_OFF,
        circle_x: &icons::CIRCLE_X,
        ..k.glyph
    };
    k.c.page = mc.tray;
    k.c.bg_deep = mc.tray;
    k.c.bg_base = mc.page_card;
    k.c.layer_01 = mc.composer_surface;
    k.c.layer_02 = if dark { mc.bubble_user } else { mc.selected };
    k.c.hover = mc.hover;
    k.c.pressed = mc.press;
    k.c.border_muted = mc.card_edge;
    k.c.border_weak = mc.card_edge;
    k.c.border_base = mc.divider.alpha(mc.divider.a.max(0.14));
    k.c.border_focus = mc.focus_edge;
    k.c.text_base = base;
    k.c.text_muted = muted;
    k.c.text_faint = faint;
    k.c.text_accent = mc.link;
    k.radius.md = RADIUS_ROW;
    k.metrics.field = Some(rune_kit::FieldMetrics { filled_focus: true, ..rune_kit::FieldMetrics::kit(&k) });
    k.radius.xl = RADIUS_PANEL;
    type_scale(&mut k);
    k
}

/// The slower spring a bar takes as it fills, or none under Reduce Motion.
pub fn settle(k: &Kit) -> Spring {
    if k.motion.control == Spring::NONE { Spring::NONE } else { rune::tok::motion::SETTLE }
}

/// The terminal's colours as sRGB bytes: the 16 ANSI colours (tuned for AA on its ground),
/// then its ground (the sheet), ink, cursor and selection.
#[derive(Clone, Copy, Hash)]
pub struct TermPalette {
    pub ansi: [[u8; 3]; 16],
    pub bg: [u8; 3],
    pub fg: [u8; 3],
    pub cursor: [u8; 3],
    pub selection: [u8; 3],
}

fn bytes(s: &str) -> [u8; 3] {
    let h = s.trim_start_matches('#');
    let p = |i: usize| u8::from_str_radix(&h[i..i + 2], 16).expect("valid hex byte");
    [p(0), p(2), p(4)]
}

pub fn term_palette(dark: bool) -> TermPalette {
    FRAME.with_borrow(|frame| frame.as_ref().map_or_else(|| default_terminal(dark), |f| f.terminal[usize::from(dark)]))
}

fn default_terminal(dark: bool) -> TermPalette {
    let ansi = if dark {
        [
            "#484F58", "#FF7B72", "#56D364", "#E3B341", "#79A8FF", "#D2A8FF", "#56D4DD", "#C9D1D9", //
            "#8B949E", "#FFA198", "#7EE787", "#F2CC60", "#A5C8FF", "#E2C5FF", "#87E3EA", "#F4F4F5",
        ]
    } else {
        [
            "#24292F", "#CF222E", "#116329", "#7D4E00", "#0969DA", "#8250DF", "#1B7C83", "#6E7781", //
            "#57606A", "#A40E26", "#1A7F37", "#633C01", "#0550AE", "#6639BA", "#0E6670", "#6E7781",
        ]
    };
    let (bg, fg, selection) = if dark { ("#171717", "#EDEDED", "#3A3A3A") } else { ("#FFFFFF", "#141414", "#D6D6D6") };
    TermPalette { ansi: ansi.map(bytes), bg: bytes(bg), fg: bytes(fg), cursor: bytes(fg), selection: bytes(selection) }
}

fn appearance_terminal(dark: bool, contrast: Contrast, imported: Option<&InstalledTheme>) -> TermPalette {
    let mut p = default_terminal(dark);
    let Some(theme) = imported.filter(|t| t.dark == dark) else {
        if contrast != Contrast::Standard {
            p.fg = color_bytes(ink(dark));
        }
        return p;
    };
    let token = |name: &str| theme.colors.get(name).and_then(|s| parse_color(s));
    let from_bytes = |[r, g, b]: [u8; 3]| Color {
        r: dec(f32::from(r) / 255.0),
        g: dec(f32::from(g) / 255.0),
        b: dec(f32::from(b) / 255.0),
        a: 1.0,
    };
    let base = from_bytes(p.bg);
    let bg = token("terminal.background").map_or(base, |bg| bounded_surface(bg, base, dark));
    let colors = [
        "ansiBlack",
        "ansiRed",
        "ansiGreen",
        "ansiYellow",
        "ansiBlue",
        "ansiMagenta",
        "ansiCyan",
        "ansiWhite",
        "ansiBrightBlack",
        "ansiBrightRed",
        "ansiBrightGreen",
        "ansiBrightYellow",
        "ansiBrightBlue",
        "ansiBrightMagenta",
        "ansiBrightCyan",
        "ansiBrightWhite",
    ];
    let selection = token("terminal.selectionBackground")
        .map_or(from_bytes(p.selection), |selection| bounded_surface(selection, from_bytes(p.selection), dark));
    let bg_states = [bg, selection];
    p.bg = color_bytes(bg);
    p.selection = color_bytes(selection);
    p.fg = color_bytes(readable(
        token("terminal.foreground").unwrap_or(from_bytes(p.fg)),
        dark,
        &bg_states,
        contrast_target(contrast),
    ));
    p.cursor = color_bytes(readable(
        token("terminalCursor.foreground").unwrap_or(from_bytes(p.cursor)),
        dark,
        &bg_states,
        4.55,
    ));
    for (key, color) in colors.into_iter().zip(&mut p.ansi) {
        let imported = token(&format!("terminal.{key}")).unwrap_or(from_bytes(*color));
        *color = color_bytes(readable(imported, dark, &bg_states, 4.55));
    }
    p
}

fn color_bytes(c: Color) -> [u8; 3] {
    [c.r, c.g, c.b].map(|c| (enc(c).clamp(0.0, 1.0) * 255.0).round() as u8)
}

/// `ink` as it's drawn on `ground`, moved only as far as reading takes: toward the side it's on
/// already, or the other one where that can't be enough. Words drawn in their own ground stay hidden.
pub fn term_ink(ink: [u8; 3], ground: [u8; 3]) -> [u8; 3] {
    thread_local! {
        static KNOWN: RefCell<std::collections::HashMap<([u8; 3], [u8; 3]), [u8; 3]>> = RefCell::default();
    }
    if ink == ground {
        return ink;
    }
    KNOWN.with_borrow_mut(|known| {
        if known.len() > 4096 {
            known.clear();
        }
        *known.entry((ink, ground)).or_insert_with(|| {
            let (fg, bg) = (term_color(ink), term_color(ground));
            let reads = |c: Color| ratio(c, bg) >= 4.55;
            if reads(fg) {
                return ink;
            }
            let own = if fg.luminance() >= bg.luminance() { Color::WHITE } else { Color::BLACK };
            let other = if own == Color::WHITE { Color::BLACK } else { Color::WHITE };
            color_bytes(toward(fg, if reads(own) { own } else { other }, reads))
        })
    })
}

/// One of the 256 xterm colours past the 16 named ones: the 6×6×6 cube, then 24 greys.
pub fn term_indexed(i: u8) -> [u8; 3] {
    match i {
        16..=231 => {
            let i = i - 16;
            let level = |v: u8| if v == 0 { 0 } else { 55 + v * 40 };
            [level(i / 36), level((i / 6) % 6), level(i % 6)]
        }
        232..=255 => {
            let g = 8 + (i - 232) * 10;
            [g, g, g]
        }
        _ => [0, 0, 0],
    }
}

/// An sRGB colour a terminal program asked for.
pub fn term_color([r, g, b]: [u8; 3]) -> Color {
    let lin = |u: u8| {
        let c = f32::from(u) / 255.0;
        if c <= 0.040_45 { c / 12.92 } else { ((c + 0.055) / 1.055).powf(2.4) }
    };
    Color { r: lin(r), g: lin(g), b: lin(b), a: 1.0 }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Every text ink holds AA (4.5:1) on every surface, at rest and under hover, selected
    /// and press.
    #[test]
    fn text_inks_hold_aa_on_every_surface_and_state() {
        for dark in [false, true] {
            let mc = colors(dark);
            let (base, muted, faint) = inks(dark);
            let surfaces = [
                ("tray", mc.tray),
                ("page_card", mc.page_card),
                ("card_panel", mc.card_panel),
                ("gutter", mc.gutter),
                ("composer_surface", mc.composer_surface),
                ("composer_tray", mc.composer_tray),
                ("composer_pill", mc.composer_pill),
                ("popover_bg", mc.popover_bg),
                ("bubble_user", mc.bubble_user),
                ("diff_fold", mc.diff_fold),
            ];
            for (name, surface) in surfaces {
                for (state, layer) in
                    [("rest", mc.transparent), ("hover", mc.hover), ("selected", mc.selected), ("press", mc.press)]
                {
                    let bg = over(layer, surface);
                    for (ink, color) in [
                        ("base", base),
                        ("muted", muted),
                        ("faint", faint),
                        ("danger", mc.danger_text),
                        ("success", mc.success_text),
                        ("merged", mc.merged_text),
                    ] {
                        let r = ratio(color, bg);
                        assert!(r >= 4.5, "dark={dark}: {ink} on {name}/{state} is {r:.2}:1");
                    }
                }
            }
        }
    }

    /// Three levels that can be told apart at a glance, each still AA where it goes.
    #[test]
    fn the_ink_levels_step_apart_and_hold_aa() {
        for dark in [false, true] {
            for contrast in Contrast::OPTIONS {
                let mc = appearance_colors(dark, contrast, GlassOpacity::Standard, None);
                for bg in solid_backgrounds(&mc) {
                    assert!(
                        ratio(mc.text_muted, bg) >= 4.5,
                        "dark={dark} {contrast:?}: muted is {:.2}:1",
                        ratio(mc.text_muted, bg)
                    );
                }
                for bg in dim_backgrounds(&mc) {
                    assert!(
                        ratio(mc.text_dim, bg) >= 4.5,
                        "dark={dark} {contrast:?}: dim is {:.2}:1",
                        ratio(mc.text_dim, bg)
                    );
                }
            }
            let mc = colors(dark);
            let [text, muted, dim] = [mc.text, mc.text_muted, mc.text_dim].map(|ink| ratio(ink, mc.page_card));
            assert!(
                text / muted > 1.35 && muted / dim > 1.2 && text / dim > 2.0,
                "dark={dark}: {text:.1}, {muted:.1}, {dim:.1}"
            );
        }
    }

    /// Test the extremes for every glass path, including fully untinted native backdrops.
    #[test]
    fn text_on_the_glass_ground_holds_aa_over_its_worst_backdrop() {
        for dark in [false, true] {
            for contrast in Contrast::OPTIONS {
                for opacity in GlassOpacity::OPTIONS {
                    use crate::glass::{Look, ground};
                    let mc = appearance_colors(dark, contrast, opacity, None);
                    for look in [Look::Solid, Look::Material, Look::Mica, Look::Blur] {
                        for backdrop in [Color::BLACK, Color::WHITE] {
                            let glass = over(ground(look, &mc), backdrop);
                            for state in [mc.transparent, mc.hover, mc.press] {
                                let quiet = ratio(mc.text_quiet, over(state, glass));
                                assert!(quiet >= 4.5, "{dark} {contrast:?} {opacity:?} {look:?}: quiet is {quiet}");
                                for selection in [mc.transparent, mc.selected, mc.nav_selected] {
                                    let bg = over(state, over(selection, glass));
                                    for ink in [mc.text, mc.ground_muted] {
                                        assert!(
                                            ratio(ink, bg) >= 4.5,
                                            "{dark} {contrast:?} {opacity:?} {look:?}: {}",
                                            ratio(ink, bg)
                                        );
                                    }
                                }
                            }
                        }
                    }
                }
            }
            let [standard, high, max] =
                Contrast::OPTIONS.map(|c| appearance_colors(dark, c, GlassOpacity::Standard, None));
            for (a, b) in [(standard, high), (high, max)] {
                assert!(ratio(b.text, b.page_card) > ratio(a.text, a.page_card));
                assert!(ratio(b.text_muted, b.page_card) > ratio(a.text_muted, a.page_card));
                assert!(
                    ratio(over(b.card_edge, b.page_card), b.page_card)
                        > ratio(over(a.card_edge, a.page_card), a.page_card)
                );
            }
        }
    }

    #[test]
    fn imported_theme_maps_ui_and_terminal_tokens_and_falls_back_to_readable_inks() {
        for dark in [false, true] {
            let (surface, sidebar, accent) =
                if dark { ("#282039", "#19162b", "#bfd0ff") } else { ("#fffaf5", "#faeedd", "#302454") };
            let theme = InstalledTheme {
                id: "test".into(),
                package: "test.theme".into(),
                label: "Test".into(),
                dark,
                colors: [
                    ("editor.background", surface),
                    ("sideBar.background", sidebar),
                    ("editor.foreground", surface),
                    ("sideBar.foreground", sidebar),
                    ("descriptionForeground", surface),
                    ("focusBorder", accent),
                    ("button.background", accent),
                    ("button.foreground", accent),
                    ("terminal.background", surface),
                    ("terminal.foreground", surface),
                    ("terminal.ansiBlue", accent),
                ]
                .into_iter()
                .map(|(k, v)| (k.into(), v.into()))
                .collect(),
                code: Default::default(),
            };
            for contrast in Contrast::OPTIONS {
                for opacity in GlassOpacity::OPTIONS {
                    let mc = appearance_colors(dark, contrast, opacity, Some(&theme));
                    assert_eq!(mc.page_card, parse_color(surface).unwrap());
                    assert_ne!(mc.tray, default_colors(dark).tray);
                    assert_eq!(mc.focus_edge, parse_color(accent).unwrap());
                    for bg in solid_backgrounds(&mc) {
                        assert!(
                            ratio(mc.text_muted, bg) >= 4.5,
                            "{dark} {contrast:?} {opacity:?}: {}",
                            ratio(mc.text_muted, bg)
                        );
                    }
                    for bg in dim_backgrounds(&mc) {
                        assert!(
                            ratio(mc.text_dim, bg) >= 4.5,
                            "{dark} {contrast:?} {opacity:?}: {}",
                            ratio(mc.text_dim, bg)
                        );
                    }
                    for bg in quiet_backgrounds(&mc) {
                        assert!(
                            ratio(mc.text_quiet, bg) >= 4.5,
                            "{dark} {contrast:?} {opacity:?}: {}",
                            ratio(mc.text_quiet, bg)
                        );
                    }
                    for bg in text_backgrounds(&mc) {
                        let picture = over_picture(mc, dark, contrast);
                        for ink in [
                            mc.text,
                            mc.ground_muted,
                            mc.ground_danger,
                            picture.link,
                            picture.success_text,
                            picture.merged_text,
                            picture.diff_add_text,
                            picture.diff_remove_text,
                        ] {
                            assert!(
                                ratio(ink, bg) >= 4.5,
                                "{dark} {contrast:?} {opacity:?} {ink:?}: {}",
                                ratio(ink, bg)
                            );
                        }
                    }
                    for bg in solid_backgrounds(&mc) {
                        for ink in [mc.link, mc.danger_text, mc.success_text, mc.merged_text] {
                            assert!(
                                ratio(ink, bg) >= 4.5,
                                "{dark} {contrast:?} {opacity:?} {ink:?}: {}",
                                ratio(ink, bg)
                            );
                        }
                    }
                    for fill in [mc.primary_key, mc.primary_key_hover, mc.primary_key_press] {
                        assert!(ratio(mc.primary_key_fg, fill) >= 4.5);
                    }
                }
            }
            let term = appearance_terminal(dark, Contrast::Standard, Some(&theme));
            assert_eq!(term.bg, bytes(surface));
            assert_eq!(term.ansi[4], bytes(accent));
            let to_color = |[r, g, b]: [u8; 3]| c(&format!("#{r:02x}{g:02x}{b:02x}"));
            assert!(ratio(to_color(term.fg), to_color(term.bg)) >= 4.5);
            assert!(ratio(to_color(term.fg), to_color(term.selection)) >= 4.5);
        }
    }

    /// A theme's code keeps its colours, and reads on every surface and tint code sits on.
    #[test]
    fn a_themes_code_is_drawn_in_its_own_colours_and_reads() {
        use rune_kit::syntax::Syntax;
        for theme in crate::vsx_themes::scene_themes() {
            for contrast in Contrast::OPTIONS {
                let mc = appearance_colors(theme.dark, contrast, GlassOpacity::Standard, Some(&theme));
                let k = base_kit(theme.dark, mc);
                let code = themed_code(&k, &mc, contrast, Some(&theme));
                let own = parse_color(&theme.code["keyword"]).unwrap();
                let hue = |c: Color| {
                    let [_, a, b, _] = c.to_oklab();
                    b.atan2(a)
                };
                assert!(
                    (hue(code.color(Syntax::Keyword)) - hue(own)).abs() < 0.35,
                    "{}: keywords changed hue",
                    theme.label
                );
                for (kind, name, _) in crate::vsx_themes::CODE {
                    for fill in
                        diff_look(&k, &mc).code_fills().into_iter().chain([mc.card_panel, mc.code_well, mc.page_card])
                    {
                        let r = ratio(code.color(*kind), fill);
                        assert!(r >= 4.5, "{} {contrast:?}: {name} is {r:.2}:1", theme.label);
                    }
                }
            }
        }
    }

    /// Links look like links: apart from the words around them, in Molly's colours and a theme's.
    #[test]
    fn links_keep_their_colour_on_a_page() {
        for theme in crate::vsx_themes::scene_themes().iter().map(Some).chain([None]) {
            for dark in [false, true] {
                if theme.is_some_and(|t| t.dark != dark) {
                    continue;
                }
                let mc = appearance_colors(dark, Contrast::Standard, GlassOpacity::Standard, theme);
                let [_, a, b, _] = mc.link.to_oklab();
                assert!(
                    a.hypot(b) >= 0.07,
                    "dark={dark} {}: a link's chroma is {:.3}",
                    theme.map_or("Molly", |t| &t.label),
                    a.hypot(b)
                );
            }
        }
    }

    /// The send key at rest is part of the chat box, in a theme as in Molly's own colours.
    #[test]
    fn the_resting_send_key_takes_a_themes_hue_and_reads() {
        for theme in crate::vsx_themes::scene_themes() {
            for contrast in Contrast::OPTIONS {
                let mc = appearance_colors(theme.dark, contrast, GlassOpacity::Standard, Some(&theme));
                let (key, tray) = (mc.disabled_send_bg, mc.composer_tray);
                assert_eq!(key.r > key.b, tray.r > tray.b, "{}", theme.label);
                assert_eq!(key.luminance() > tray.luminance(), theme.dark, "{}", theme.label);
                assert!(
                    ratio(mc.disabled_send_fg, key) >= 4.5,
                    "{}: {:.2}:1",
                    theme.label,
                    ratio(mc.disabled_send_fg, key)
                );
                assert!(ratio(mc.on_badge, mc.badge_bg) >= 4.5, "{}", theme.label);
            }
        }
    }

    /// A theme's surfaces climb and sink as Molly's do, and take its hue.
    #[test]
    fn a_themes_surfaces_keep_mollys_steps() {
        for theme in crate::vsx_themes::scene_themes() {
            let mc = appearance_colors(theme.dark, Contrast::Standard, GlassOpacity::Standard, Some(&theme));
            let light = |c: Color| c.luminance();
            if theme.dark {
                assert!(
                    light(mc.page_card) < light(mc.card_panel) && light(mc.card_panel) < light(mc.composer_surface)
                );
                assert!(light(mc.composer_surface) < light(mc.popover_bg));
            } else {
                assert!(light(mc.card_panel) < light(mc.page_card) && light(mc.page_card) < light(mc.composer_surface));
            }
            let warm = |c: Color| (c.r > c.b) as u8;
            for c in [mc.card_panel, mc.composer_surface, mc.code_well, mc.popover_bg] {
                assert_eq!(warm(c), warm(mc.page_card), "{}: a surface lost the theme's hue", theme.label);
            }
        }
    }

    // Rune paints interaction layers over the selected fill.
    #[test]
    fn selected_labels_hold_aa_while_pressed_or_hovered() {
        for dark in [false, true] {
            let mc = colors(dark);
            let (base, muted, faint) = inks(dark);
            for layer in [mc.hover, mc.press] {
                for surface in [mc.tray, mc.page_card, mc.card_panel, mc.composer_surface, mc.popover_bg] {
                    let bg = over(layer, over(mc.selected, surface));
                    for ink in [base, muted, faint] {
                        assert!(ratio(ink, bg) >= 4.5);
                    }
                }
                let nav = over(layer, over(mc.nav_selected, mc.tray));
                for ink in [base, mc.ground_muted] {
                    assert!(ratio(ink, nav) >= 4.5);
                }
            }
        }
    }

    #[test]
    fn shortcuts_and_keyboard_focus_survive_selected_result_states() {
        for dark in [false, true] {
            let mc = colors(dark);
            let focus = kit(dark, false).c.border_focus;
            for layer in [mc.transparent, mc.hover, mc.press] {
                let row = over(layer, over(mc.selected, mc.popover_bg));
                assert!(ratio(mc.text_muted, row) >= 4.5);
                assert!(ratio(focus, row) >= 3.0);
            }
        }
    }

    #[test]
    fn action_labels_hold_aa() {
        for dark in [false, true] {
            let mc = colors(dark);
            for bg in [mc.danger_bg, mc.danger_hover, mc.danger_press] {
                assert!(ratio(mc.on_danger, bg) >= 4.5);
            }
            for bg in [mc.primary_key, mc.primary_key_hover, mc.primary_key_press] {
                assert!(ratio(mc.primary_key_fg, bg) >= 4.5);
            }
        }
    }

    /// A document mark's glyph reads on its colour (WCAG 1.4.11, 3:1), and the chat box's layers
    /// step apart: the page, the box's outline, a control on it.
    #[test]
    fn attachment_marks_and_the_chat_boxs_layers_read() {
        for mark in
            [Mark::Grey, Mark::Blue, Mark::Teal, Mark::Red, Mark::Green, Mark::Purple, Mark::Slate, Mark::Orange]
        {
            let (fill, glyph) = mark_ink(mark);
            assert!(ratio(glyph, fill) >= 3.0, "{mark:?} is {:.2}:1", ratio(glyph, fill));
        }
        let (glass, glyph) = on_picture();
        assert!(ratio(glyph, over(glass, Color::WHITE)) >= 3.0, "on the lightest picture");
        for dark in [false, true] {
            let mc = palette(dark);
            // The box is one piece, so its line is what sets it off the page, more than a hairline would.
            assert_eq!(mc.composer_surface, mc.composer_tray, "dark={dark}");
            let line = |edge| ratio(over(edge, mc.composer_tray), mc.page_card);
            assert!(
                line(mc.box_edge) >= 1.3,
                "dark={dark}: the box blends into the page at {:.2}:1",
                line(mc.box_edge)
            );
            assert!(line(mc.box_edge) > line(mc.card_edge), "dark={dark}");
            assert!(ratio(mc.composer_pill, mc.composer_tray) >= 1.08, "dark={dark}: a pill blends into the tray");
        }
    }

    /// Text on chips (inline code, the status pill) holds AA at rest and under hover.
    #[test]
    fn chip_text_holds_aa() {
        for dark in [false, true] {
            let mc = colors(dark);
            let (base, muted, faint) = inks(dark);
            for surface in [mc.code_chip, mc.chip_bg] {
                for layer in [mc.transparent, mc.hover] {
                    for ink in [base, muted, faint] {
                        let r = ratio(ink, over(layer, surface));
                        assert!(r >= 4.5, "dark={dark}: chip text is {r:.2}:1");
                    }
                }
            }
        }
    }

    /// The quiet ground ink and the link hold AA where they are used; the badge letter reads.
    #[test]
    fn quiet_ink_link_and_badge_hold_aa() {
        for dark in [false, true] {
            let mc = colors(dark);
            for layer in [mc.transparent, mc.hover, mc.press, mc.nav_selected] {
                let r = ratio(mc.text_quiet, over(layer, mc.tray));
                assert!(r >= 4.5, "dark={dark}: quiet ink on ground is {r:.2}:1");
            }
            for surface in [mc.page_card, mc.card_panel, mc.composer_surface] {
                let r = ratio(mc.link, surface);
                assert!(r >= 4.5, "dark={dark}: link is {r:.2}:1");
            }
            assert!(ratio(mc.on_badge, mc.badge_bg) >= 4.5);
        }
    }

    /// The chosen side of a segmented control stands out from its track without the pointer.
    #[test]
    fn a_segmented_controls_choice_stands_out_from_its_track() {
        for (dark, least) in [(true, 1.4), (false, 1.1)] {
            let mc = palette(dark);
            for surface in [mc.page_card, mc.popover_bg] {
                let track = over(mc.hover, surface);
                let thumb = over(mc.segment_thumb, track);
                let r = ratio(thumb, track);
                assert!(r >= least, "dark={dark}: the chosen side is {r:.2}:1 on its track");
                assert!(ratio(mc.text, thumb) >= 4.5, "dark={dark}: its label");
            }
        }
    }

    /// Both switch tracks read against the pane they sit on (WCAG 1.4.11, 3:1), and on and off
    /// differ without their colour or the knob's side (1.4.1).
    #[test]
    fn switch_tracks_read_on_the_pane_and_from_each_other() {
        for dark in [false, true] {
            let mc = colors(dark);
            for (track, thumb) in [(mc.switch_on, mc.switch_on_thumb), (mc.switch_off, mc.switch_thumb)] {
                for (what, r) in [("track", ratio(track, mc.page_card)), ("knob", ratio(thumb, track))] {
                    assert!(r >= 3.0, "dark={dark}: switch {what} is {r:.2}:1");
                }
            }
            let apart = ratio(mc.switch_on, mc.switch_off);
            assert!(apart >= 3.0, "dark={dark}: on and off are {apart:.2}:1");
        }
    }

    /// The words a search has got to are the ones being read: they read in every color a chat has
    /// for words, a link's and code's too.
    #[test]
    fn the_match_a_search_is_on_reads_whatever_its_color() {
        let mut faint = Vec::new();
        for dark in [false, true] {
            let mc = colors(dark);
            let k = kit(dark, false);
            let found = k.find_highlight_colors();
            let words = [("words", mc.text), ("quieter words", mc.text_muted), ("a link", mc.link)];
            let code = crate::vsx_themes::CODE.iter().map(|(kind, name, _)| (*name, code_colors(&k).color(*kind)));
            let on_page = words.into_iter().flat_map(|w| [mc.page_card, mc.bubble_user].map(|on| (w, on)));
            for ((name, ink), on) in on_page.chain(code.map(|c| (c, mc.code_well))) {
                for (fill, fg) in [(found.bg, found.fg), (found.current_bg, found.current_fg)] {
                    let r = ratio(fg.unwrap_or(ink), over(fill, on));
                    if r < 4.5 {
                        faint.push(format!("dark={dark}: {name} is {r:.2}:1"));
                    }
                }
            }
        }
        assert!(faint.is_empty(), "{}", faint.join("\n"));
    }

    /// Marks that say something on their own hold 3:1 where they sit, on a chosen row too.
    #[test]
    fn the_waiting_dot_and_the_no_status_ring_read_on_a_chosen_row() {
        for dark in [false, true] {
            for contrast in Contrast::OPTIONS {
                let mc = appearance_colors(dark, contrast, GlassOpacity::Opaque, None);
                let row =
                    |ground| [ground, over(if ground == mc.tray { mc.nav_selected } else { mc.selected }, ground)];
                for on in row(mc.tray).into_iter().chain(row(mc.page_card)) {
                    assert!(
                        ratio(mc.attention, on) >= 3.0,
                        "dark={dark} {contrast:?}: the dot is {:.2}:1",
                        ratio(mc.attention, on)
                    );
                }
            }
        }
    }

    /// What's chosen is a soft fill until someone asks for more contrast, which adds a line.
    #[test]
    fn more_contrast_draws_a_line_around_what_is_chosen() {
        for dark in [false, true] {
            for contrast in Contrast::OPTIONS {
                let mc = appearance_colors(dark, contrast, GlassOpacity::Opaque, None);
                if contrast == Contrast::Standard {
                    assert_eq!((mc.chosen_edge.a, mc.thumb_edge()), (0.0, mc.card_edge));
                    continue;
                }
                assert_eq!(mc.thumb_edge(), mc.chosen_edge);
                for ground in [mc.tray, mc.page_card, mc.card_panel, mc.popover_bg] {
                    for on in [ground, over(mc.nav_selected, ground)] {
                        assert!(
                            ratio(mc.chosen_edge, on) >= 3.0,
                            "dark={dark} {contrast:?}: {:.2}:1",
                            ratio(mc.chosen_edge, on)
                        );
                    }
                }
            }
        }
    }

    /// Hover and press stay visible on every surface, and dark surfaces
    /// climb in lightness with elevation.
    #[test]
    fn state_layers_show_and_dark_elevation_climbs() {
        for dark in [false, true] {
            let mc = colors(dark);
            for surface in [mc.tray, mc.page_card, mc.card_panel, mc.composer_surface, mc.popover_bg] {
                let (hover, press) = (over(mc.hover, surface), over(mc.press, surface));
                assert!(ratio(hover, surface) >= 1.1, "dark={dark}: hover blends in");
                assert!(ratio(press, hover) >= 1.08, "dark={dark}: press looks like hover");
            }
            for surface in [mc.tray, mc.page_card] {
                let (hover, active) = (over(mc.resize_hover, surface), over(mc.resize_active, surface));
                assert!(ratio(hover, surface) >= 1.5, "dark={dark}: resize hover blends in");
                assert!(ratio(active, hover) >= 1.25, "dark={dark}: resize active looks like hover");
                assert!(ratio(mc.grip, surface) >= 2.0, "dark={dark}: the grip blends in");
                assert!(
                    ratio(mc.grip_firm, surface) >= 3.0 && ratio(mc.grip_firm, mc.grip) >= 1.6,
                    "dark={dark}: a held grip looks like one at rest"
                );
            }
        }
        let mc = colors(true);
        let ramp = [mc.tray, mc.page_card, mc.composer_surface, mc.popover_bg];
        assert!(ramp.windows(2).all(|w| w[0].luminance() < w[1].luminance()));
    }

    /// Code keeps its contrast on the tint of a changed line and on the words that changed.
    #[test]
    fn diff_code_and_numbers_hold_aa_on_every_tint() {
        use rune_kit::syntax::Syntax;
        for dark in [false, true] {
            for contrast in Contrast::OPTIONS {
                let mc = appearance_colors(dark, contrast, GlassOpacity::Standard, None);
                let k = base_kit(dark, mc);
                let look = diff_look(&k, &mc);
                let code = look.code_colors(&k);
                for kind in [
                    Syntax::Keyword,
                    Syntax::String,
                    Syntax::Number,
                    Syntax::Comment,
                    Syntax::Type,
                    Syntax::Function,
                    Syntax::Property,
                    Syntax::Punctuation,
                    Syntax::Operator,
                    Syntax::Regex,
                    Syntax::Attribute,
                    Syntax::Variable,
                ] {
                    for (i, fill) in look.code_fills().into_iter().enumerate() {
                        let r = ratio(code.color(kind), fill);
                        assert!(r >= 4.5, "dark={dark} {contrast:?}: {kind:?} on fill {i} is {r:.2}:1");
                    }
                }
                for (number, gutter) in look.number_pairs() {
                    let r = ratio(number, gutter);
                    assert!(r >= 4.5, "dark={dark} {contrast:?}: a line number is {r:.2}:1");
                }
            }
        }
    }

    /// Blue and orange lines stay apart as people who can't tell red from green see them (Machado
    /// et al. 2009, full deuteranopia and protanopia), and everything on them reads.
    #[test]
    fn blue_and_orange_lines_stay_apart_for_color_blind_people() {
        const SEEN: [[[f32; 3]; 3]; 2] = [
            [[0.367322, 0.860646, -0.227968], [0.280085, 0.672501, 0.047413], [-0.011820, 0.042940, 0.968881]],
            [[0.152286, 1.052583, -0.204868], [0.114503, 0.786281, 0.099216], [-0.003882, -0.048116, 1.051998]],
        ];
        let apart = |a: Color, b: Color| {
            SEEN.iter()
                .map(|m| {
                    let seen = |c: Color| {
                        let [r, g, b] = m.map(|row| (row[0] * c.r + row[1] * c.g + row[2] * c.b).clamp(0.0, 1.0));
                        Color { r, g, b, a: 1.0 }.to_oklab()
                    };
                    seen(a).iter().zip(seen(b)).map(|(x, y)| (x - y).powi(2)).sum::<f32>().sqrt()
                })
                .fold(f32::MAX, f32::min)
        };
        for theme in crate::vsx_themes::scene_themes().iter().map(Some).chain([None]) {
            for dark in [false, true] {
                if theme.is_some_and(|t| t.dark != dark) {
                    continue;
                }
                for contrast in Contrast::OPTIONS {
                    let plain = appearance_colors(dark, contrast, GlassOpacity::Standard, theme);
                    let mc = with_changed_lines(plain, dark, contrast, ChangedLines::BlueOrange);
                    let k = base_kit(dark, mc);
                    let look = diff_look(&k, &mc);
                    let [_, _, add, add_word, del, del_word] = look.code_fills();
                    let [_, _, green, _, red, _] = diff_look(&k, &plain).code_fills();
                    let at = format!("dark={dark} {contrast:?} {}", theme.map_or("Molly", |t| &t.label));
                    assert!(
                        apart(add, del) >= 0.05 && apart(add, del) > 1.5 * apart(green, red),
                        "{at}: lines are {:.3} apart, green and red {:.3}",
                        apart(add, del),
                        apart(green, red)
                    );
                    assert!(apart(add_word, del_word) > apart(add, del), "{at}: words");
                    assert!(
                        apart(mc.diff_add_text, mc.diff_remove_text) >= 0.08,
                        "{at}: counts are {:.3} apart",
                        apart(mc.diff_add_text, mc.diff_remove_text)
                    );
                    for (number, gutter) in look.number_pairs() {
                        assert!(ratio(number, gutter) >= 4.5, "{at}: a line number");
                    }
                    for bg in dim_backgrounds(&mc) {
                        for ink in [mc.diff_add_text, mc.diff_remove_text] {
                            assert!(ratio(ink, bg) >= 4.5, "{at}: a count is {:.2}:1", ratio(ink, bg));
                        }
                    }
                    let code = themed_code(&k, &mc, contrast, theme);
                    for (kind, name, _) in crate::vsx_themes::CODE {
                        for fill in look.code_fills() {
                            assert!(ratio(code.color(*kind), fill) >= 4.5, "{at}: {name}");
                        }
                    }
                }
            }
        }
    }

    /// A name in code is what's read, a comment what's beside it: the two never come out alike.
    #[test]
    fn names_in_code_stand_off_comments() {
        use rune_kit::syntax::Syntax;
        for dark in [false, true] {
            let mc = colors(dark);
            let k = base_kit(dark, mc);
            let code = diff_look(&k, &mc).code_colors(&k);
            let (name, comment) = (code.color(Syntax::Variable), code.color(Syntax::Comment));
            assert!(
                ratio(name, mc.page_card) >= 1.3 * ratio(comment, mc.page_card),
                "dark={dark}: a name is {:.2}:1 and a comment {:.2}:1",
                ratio(name, mc.page_card),
                ratio(comment, mc.page_card)
            );
        }
    }

    /// The page stands off the ground in light as it does in dark.
    #[test]
    fn the_page_stands_off_the_ground_in_both_modes() {
        let step = |dark| {
            let mc = colors(dark);
            ratio(mc.page_card, mc.tray)
        };
        assert!(step(false) >= 1.1 && step(true) >= 1.1, "light {:.3}, dark {:.3}", step(false), step(true));
    }

    /// A light card on a board has no line of its own, and words straight on the page still read.
    #[test]
    fn a_boards_cards_stand_off_its_ground_and_words_on_it_read() {
        for dark in [false, true] {
            let mc = colors(dark);
            let ground = board_ground(&mc);
            let step = ratio(mc.composer_surface, ground);
            assert!(step >= 1.1, "dark={dark}: a card stands off by {step:.3}");
            for tone in Tone::ALL {
                assert!(ratio(toned(tone, &mc, dark).ink, ground) >= 4.5, "dark={dark}: {} on the page", tone.name());
            }
        }
    }

    /// The composer is where typing starts: its outline stands out from other edges, and holds
    /// 3:1 once someone asks for more contrast.
    #[test]
    fn the_line_around_a_selected_card_is_soft_until_more_contrast_is_asked_for() {
        for dark in [true, false] {
            let line = |contrast| {
                let mc = appearance_colors(dark, contrast, GlassOpacity::Opaque, None);
                [board_ground(&mc), mc.card_panel].map(|on| ratio(over(mc.pick_edge, on), on))
            };
            for seen in line(Contrast::Standard) {
                assert!((1.4..2.5).contains(&seen), "{seen} dark={dark}");
            }
            for contrast in [Contrast::High, Contrast::Maximum] {
                for seen in line(contrast) {
                    assert!(seen >= 3.0, "{seen} dark={dark}");
                }
            }
        }
    }

    #[test]
    fn the_composer_outline_is_stronger_than_a_card_edge() {
        for dark in [false, true] {
            for contrast in Contrast::OPTIONS {
                let mc = appearance_colors(dark, contrast, GlassOpacity::Standard, None);
                let edge = |c| ratio(over(c, mc.composer_surface), mc.page_card);
                assert!(edge(mc.composer_edge) > edge(mc.card_edge) + 0.1, "dark={dark} {contrast:?}");
                if contrast != Contrast::Standard {
                    assert!(edge(mc.composer_edge) >= 3.0, "dark={dark} {contrast:?}: {:.2}", edge(mc.composer_edge));
                }
            }
        }
    }
}
