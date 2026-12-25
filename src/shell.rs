//! Molly's shell: the sidebar sits straight on the window ground, with the traffic lights, the
//! small wordmark and the sidebar toggle on its header line; the chat sheet and the workspace
//! rail float as cards 8pt in from the window edges and 8pt apart. Every card opens with a
//! 48pt header of its own (`pane_header`): the chat's breadcrumb and context, a page's title,
//! the workspace tools' tabs (`rail.rs`).

use crate::streamer::{self, one_line, text};
use rune::{Cx, Drag, El, Icon, Key, KeyEvent, Phase, Spring, Tx, col, el, icon, row};
use rune_kit::shell::is_sidebar_toggle;
use rune_kit::{Kit, TextInput};

use crate::grip::{self, Seam};
use crate::onboarding::arrival::{self, Part};
use crate::overlays::dialogs;
use crate::state::{Molly, Overlay, Project, Route};
use crate::theme::MollyColors;
use crate::{icons, overlays, pages, rail, sidebar, theme, window_buttons, wordmark};

use theme::{GUTTER, PANE_HEADER_H};
const SHEET_RADIUS: f32 = theme::RADIUS_SHEET;

/// A single curved tree branch row: a 1pt spine drops from x = 5.5 under the header's 12pt
/// spinner/chevron, bends smoothly around a 6pt bottom-left arc into the row's 14pt icon
/// midline (y = 14.0), and continues downward only when more sibling steps follow — with zero
/// overlapping translucent border segments.
pub(crate) fn branch_gutter(elbow_key: Option<String>, is_last: bool, reach: f32, mc: &MollyColors) -> El {
    let mut elbow = el()
        .pin(Some(5.5), Some(6.5), None, None)
        .w(9.0 + reach)
        .h(8.0)
        .corners([0.0, 0.0, 0.0, 6.0])
        .border_sides([0.0, 0.0, 1.0, 1.0], mc.divider)
        .a11y_hidden();
    if let Some(k) = elbow_key {
        elbow = elbow.key(k);
    }
    let mut gutter = el()
        .w(18.0 + reach)
        .child(el().pin(Some(5.5), Some(0.0), None, None).w(1.0).h(6.5).fill(mc.divider).a11y_hidden())
        .child(elbow);
    if !is_last {
        // Starts at y = 8.5, where the 6pt bottom-left curve peels away from x = 5.5.
        gutter = gutter.child(el().pin(Some(5.5), Some(8.5), None, Some(0.0)).w(1.0).fill(mc.divider).a11y_hidden());
    }
    gutter
}

/// Rotate only the disclosure mark. The label and its hit area stay still.
pub(crate) fn disclosure(open: bool, k: &Kit, ink: rune::Color) -> El {
    turned(&icons::CHEVRON_RIGHT, if open { std::f32::consts::FRAC_PI_2 } else { 0.0 }, k, ink)
}

thread_local! {
    static BY_PROCESSOR: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

/// Whether the processor draws this window. It can't draw what is blurred or caught partway round,
/// and one frame with either hands the window to a slower way of drawing until Molly is restarted.
pub(crate) fn drawn_by_processor() -> bool {
    BY_PROCESSOR.get()
}

/// An arrow that turns to its new direction, in radians.
pub(crate) fn turned(glyph: &'static rune::Icon, to: f32, k: &Kit, ink: rune::Color) -> El {
    let turn =
        if k.motion.control == Spring::NONE || drawn_by_processor() { Spring::NONE } else { Spring::new(0.16, 0.0) };
    icon(glyph, theme::ICON_DETAIL).color(ink).a11y_hidden().rotate(to).rotate_motion(turn)
}

/// Where the wordmark starts at 100%: past the traffic lights (from x 20) with a clear gap, so
/// the brand reads as its own mark and not a fourth light.
#[cfg(target_os = "macos")]
const LIGHTS_END: f32 = 94.0;
/// Elsewhere the window's own bar has its buttons.
#[cfg(not(target_os = "macos"))]
const LIGHTS_END: f32 = 2.0 * GUTTER;

/// Where a header starts clear of the window's traffic lights. They keep their size while the
/// line beside them grows with the zoom, so in the view's points they end sooner.
pub(crate) fn lights_end(cx: &Cx<Molly>, zoom: f32) -> f32 {
    if window_buttons::AVAILABLE {
        return window_buttons::reach(zoom) + 14.0;
    }
    (cx.titlebar_inset() + 14.0).max(LIGHTS_END)
}
/// The wordmark's box on the sidebar's header line.
pub(crate) const WORDMARK_W: f32 = 44.0;
pub(crate) const WORDMARK_H: f32 = 8.0;
/// Narrower than this, at 100%, the top-left line drops the wordmark.
const WORDMARK_ROOM: f32 = 380.0;

/// The window's lights and top-left line for this build: past the lights, or in their place.
pub(crate) fn top_line(s: &Molly, cx: &mut Cx<Molly>, zoom: f32) -> window_buttons::Lead {
    let room = lights_end(cx, zoom);
    let named = cx.window_size().0 >= WORDMARK_ROOM - (LIGHTS_END - room);
    window_buttons::lead(s, cx, zoom, room, buttons_place(named), named)
}

/// Where the top-left line starts in a window without its buttons: the wordmark takes their
/// place on the sidebar's content edge. The toggle alone puts its glyph there, not its box.
fn buttons_place(named: bool) -> f32 {
    let edge = sidebar::SIDE_PAD_L + GUTTER;
    if named { edge } else { edge - (28.0 - theme::ICON_TOOL) / 2.0 }
}

/// The chrome that stays on the window's top-left line while the sidebar is closed:
/// lights, wordmark if there's room, and toggle.
fn closed_chrome_w(s: &Molly) -> f32 {
    let (start, named) = s.window_buttons.main().map_or((LIGHTS_END, true), |top| (top.start, top.named));
    start + if named { WORDMARK_W + 8.0 } else { 0.0 } + 28.0 + 8.0
}

/// Rune Kit's built-in clear glyph is not a Tab stop. Return to the editor
/// before this accessory disappears so typing can resume immediately.
pub(crate) fn clear_field(
    field: impl Into<String>,
    label: &'static str,
    k: &Kit,
    clear: impl Fn(&mut Molly, &mut Tx) + 'static,
) -> El {
    let field = field.into();
    row()
        .key(format!("{field}-clear-button"))
        .role("button")
        .label(label)
        .help(label)
        .focusable(true)
        .press_on_return()
        .size(28.0, 28.0)
        .mr(-theme::GUTTER)
        .center()
        .radius(theme::RADIUS_ROW)
        .hover(k.c.hover)
        .press(k.c.pressed)
        .focus_ring(2.0, -2.0, k.c.border_focus)
        .on_press_tx(move |s: &mut Molly, tx| {
            clear(s, tx);
            tx.focus(field.clone(), true);
        })
        .child(icon(&icons::CLOSE, theme::ICON_ROW).color(k.c.text_muted))
}

/// Uniform 28×28 header icon button (16pt glyph) with translucent state layers.
pub fn header_icon_btn(
    key: &'static str,
    glyph: &'static Icon,
    label: &'static str,
    active: bool,
    k: &Kit,
    mc: &MollyColors,
    on_press: impl Fn(&mut Molly) + 'static,
) -> El {
    let c = &k.c;
    let mut b = row()
        .key(key)
        .role("button")
        .label(label)
        .help(label)
        .focusable(true)
        .size(28.0, 28.0)
        .radius(theme::RADIUS_ROW)
        .center()
        .hover(mc.hover)
        .press(mc.press)
        .on_press(on_press)
        .child(icon(glyph, theme::ICON_TOOL).color(if active { c.text_base } else { c.text_muted }));
    if active {
        b = b.fill(mc.selected);
    }
    b
}

/// A pane's own header inside its card: `leading` from the start (shrinking first), `trailing`
/// at the end, 28pt controls centred. Empty space drags the window. `pl` is the leading inset;
/// a header at the sheet's left edge takes `header_inset(s)` so it clears the window chrome
/// while the sidebar is closed.
pub fn pane_header(key: &'static str, pl: f32, k: &Kit, leading: El, trailing: El) -> El {
    // The inset is a keyed spacer, not padding, so it glides when the sidebar opens or closes
    // and the title travels with the sheet instead of jumping.
    row()
        .key(key)
        .w_full()
        .h(PANE_HEADER_H)
        .pr(10.0)
        .center_y()
        .window_drag()
        .motion(sheet_spring(k))
        .child(el().key("header-inset").w(pl).h(PANE_HEADER_H))
        .child(leading.grow(1.0).shrink().min_w(0.0))
        .child(el().w(8.0).h(PANE_HEADER_H))
        .child(trailing)
}

/// The sidebar and the rail sit on the ground beneath the chat card, so as one closes and
/// fades out the card glides over it. A removed element is kept drawing until its fade ends,
/// and without an order of its own it would paint over the card for that moment.
const BEHIND_SHEET: i16 = 0;
/// The sheet, the window chrome over it, and the overlays above both paint over the sidebar
/// and rail by order (a negative order would put those behind the ground's own fill).
pub(crate) const SHEET: i16 = 1;
pub(crate) const CHROME: i16 = 2;
pub(crate) const OVERLAY: i16 = 3;
/// The old theme leaves over everything the window draws.
pub(crate) const REVEAL: i16 = 4;
/// macOS draws its buttons over everything the app does, and so do a picture's stand-ins.
pub(crate) const LIGHTS: i16 = 5;

/// The main window's ground: everything in it is inside this.
pub const ROOT: &str = "molly-root";

/// The spring the sheet and its header follow as the sidebar opens or closes; none under
/// Reduce Motion.
pub fn sheet_spring(k: &Kit) -> Spring {
    if k.motion.control == Spring::NONE { Spring::NONE } else { Spring::new(0.28, 0.0) }
}

/// The leading inset for a header at the main sheet's left edge: 16pt, or clear of the
/// lights, wordmark and sidebar toggle while the sidebar is closed.
pub fn header_inset(s: &Molly) -> f32 {
    if s.sidebar_visible() && !s.sidebar_drawer() { 16.0 } else { closed_chrome_w(s) - GUTTER + 4.0 }
}

pub fn empty_icon(glyph: &'static Icon, k: &Kit) -> El {
    icon(glyph, theme::ICON_TOOL).color(k.c.text_muted).a11y_hidden()
}

pub fn provider_mark(id: &str, size: f32, ink: rune::Color, k: &Kit, mc: &MollyColors) -> El {
    match icons::provider_logo(id) {
        Some(logo) => icon(logo, size).color(ink).a11y_hidden(),
        // Any program that speaks the protocol: plugged in, with no logo of its own.
        None if id == "acp" => icon(&icons::PLUG, size).color(ink).a11y_hidden(),
        None => letter_badge(crate::agent::provider_name(id), k, mc),
    }
}

/// An agent's mark, with a small tab on its corner that numbers one of its accounts. The tab hangs
/// past the mark's own box, so marks line up with or without one.
pub fn account_mark(id: &str, number: Option<usize>, size: f32, ink: rune::Color, k: &Kit, mc: &MollyColors) -> El {
    let mark = provider_mark(id, size, ink, k, mc);
    let Some(number) = number else { return mark };
    el().size(size, size).a11y_hidden().child(mark).child(
        row()
            .absolute(size - 5.0, size - 6.0)
            .h(11.0)
            .min_w(11.0)
            .px(2.0)
            .center()
            .radius(theme::RADIUS_BADGE)
            .fill(mc.badge_bg)
            .child(text(number.to_string()).font(theme::badge_type(k)).color(mc.on_badge)),
    )
}

/// An agent's initial on a small rounded square, for one whose logo Molly doesn't have.
fn letter_badge(name: &str, k: &Kit, mc: &MollyColors) -> El {
    let letter: String =
        name.chars().find(|c| c.is_alphanumeric()).map(|c| c.to_uppercase().collect()).unwrap_or_default();
    row()
        .size(theme::BADGE, theme::BADGE)
        .radius(theme::RADIUS_BADGE)
        .center()
        .fill(mc.badge_bg)
        .a11y_hidden()
        .child(text(letter).font(theme::badge_type(k)).color(mc.on_badge))
}

/// A project's badge: its own logo once it's found and loaded, on a light mat so any mark reads
/// in either theme, else the picture its name makes.
pub fn project_badge(s: &Molly, project: &Project, mc: &MollyColors) -> El {
    if let Some(image) = s.project_icon(project.id) {
        return el()
            .size(theme::BADGE, theme::BADGE)
            .radius(theme::RADIUS_BADGE)
            .fill(mc.picture_mat)
            .a11y_hidden()
            .pixels_fit(image.pixels(), rune::SurfaceFit::Fit);
    }
    crate::avatar::project(&project.name)
}

/// A token count, briefly: `950`, `12k`, `1M`, `1.2M`.
pub fn short_count(n: u64) -> String {
    match n {
        0..1_000 => n.to_string(),
        1_000..1_000_000 => format!("{}k", n / 1_000),
        _ => format!("{}M", format!("{:.1}", n as f64 / 1_000_000.0).trim_end_matches(".0")),
    }
}

/// The project the chat header names: the chat's own, else the one open.
pub fn header_project(s: &Molly) -> Option<&Project> {
    s.current_thread()
        .and_then(|t| t.project)
        .and_then(|pid| s.projects.iter().find(|p| p.id == pid))
        .or_else(|| s.current_project())
}

/// Whether a press an element observed with `on_any_press` landed outside it.
pub(crate) fn outside(p: &rune::PointerEvent) -> bool {
    p.x < 0.0 || p.y < 0.0 || p.x > p.w || p.y > p.h
}

fn is_adjacent_chat_key(s: &Molly, ev: &KeyEvent, tx: &Tx) -> bool {
    s.overlay.is_none()
        && s.route == Route::Chat
        && ev.mods.cmd
        && ev.mods.alt
        && !ev.mods.shift
        && matches!(ev.key, Key::Up | Key::Down)
        && !tx.focus_within("rail-sheet")
}

/// ⌘Z takes back the last archive, settle, snooze or unpin, before a focused field sees it, unless
/// that field has typing of its own to undo (the composer often holds focus while chats are tidied).
pub fn on_key_capture(s: &mut Molly, ev: &KeyEvent, tx: &mut Tx) -> bool {
    s.tab_pressed = ev.key == Key::Tab;
    // Writing a name with the keys doesn't change how it was begun.
    if s.renaming_thread.is_none() && s.renaming_project.is_none() {
        s.pressed.key_down();
    }
    crate::pages::send_button::key_down(s, tx);
    crate::chat_numbers::key_down(s, ev, tx);
    if crate::window_buttons::full_screen_key(ev, tx) {
        return true;
    }
    if s.new_keys(ev, tx) {
        return true;
    }
    if s.arrival_key(tx) {
        return true;
    }
    if s.onboarding.is_open() {
        return false;
    }
    let first = crate::keymap::first(s, ev, tx);
    let Some(ev) = &s.settings.keys.meant(ev, tx.key_base()) else { return false };
    if first && shortcut(s, ev, tx) {
        return true;
    }
    // Arrow keys in a text field are handled before window shortcuts.
    if s.overlay.is_none()
        && s.route == Route::Chat
        && !tx.focus_within("rail-sheet")
        && !tx.window_key().is_some_and(|key| s.detached.contains_key(key))
        && ev.mods.cmd
        && ev.mods.alt
        && !ev.mods.shift
        && !extra_ctrl(ev)
        && matches!(ev.key, Key::Left | Key::Right)
        && let Some(ids) = s.split_chats()
    {
        let at = ids.iter().position(|id| Some(*id) == s.active_thread);
        if let Some(next) = crate::navigation::adjacent(at, ids.len(), ev.key == Key::Right) {
            s.focus_pane(ids[next]);
            return true;
        }
    }
    if crate::pages::find::on_key(s, ev, tx) || crate::pages::place::on_key(s, ev, tx) {
        return true;
    }
    if cfg!(target_os = "linux") && is_adjacent_chat_key(s, ev, tx) {
        s.adjacent_chat(ev.key == Key::Up, tx);
        return true;
    }
    if !ev.is_command('z') || ev.mods.shift || ev.mods.alt || extra_ctrl(ev) || s.undo_stack.is_empty() {
        return false;
    }
    // A web page has an undo of its own, and off macOS Ctrl+Z is the shell's, to pause a program.
    if tx.focused() == Some(crate::browser::SURFACE_KEY)
        || !cfg!(target_os = "macos") && tx.focused() == Some("terminal-screen")
    {
        return false;
    }
    // The board has its own.
    if s.board_showing() && tx.focused() == Some(crate::board::input::CANVAS) {
        return false;
    }
    let field_has_undo =
        tx.text_focused() && (!tx.focus_within(crate::browser::COMPOSER_KEY) || s.composer.history_len().0 > 0);
    !field_has_undo && s.undo_last()
}

/// ⌃ held beside ⌘ on a Mac (elsewhere Ctrl is the command key itself, so it's always held).
fn extra_ctrl(ev: &KeyEvent) -> bool {
    cfg!(target_os = "macos") && ev.mods.ctrl
}

/// ⌘ and `c`, with no other modifier.
fn plain_command(ev: &KeyEvent, c: char) -> bool {
    ev.is_command(c) && !ev.mods.shift && !ev.mods.alt && !extra_ctrl(ev)
}

/// The main window shows a chat box, with nothing over it but the box's own menus.
fn box_on_screen(s: &Molly, tx: &Tx) -> bool {
    s.route == Route::Chat
        && s.backdrop_preview.is_none()
        && s.overlay.is_none_or(|over| matches!(over, Overlay::ComposerMenu(_)))
        && !tx.window_key().is_some_and(|key| s.detached.contains_key(key))
}

/// The window's shortcuts (each listed in `shortcuts::SHORTCUTS`).
pub fn on_key(s: &mut Molly, ev: &KeyEvent, tx: &mut Tx) -> bool {
    if s.onboarding.is_open() {
        return crate::onboarding::on_key(s, ev, tx);
    }
    if s.browser_key(ev, tx) || s.terminal_chord(ev, tx) || s.changes_find_key(ev, tx) {
        return true;
    }
    let Some(ev) = &s.settings.keys.meant(ev, tx.key_base()) else { return false };
    shortcut(s, ev, tx) || write_in_box(s, ev, tx)
}

/// Words and what is pasted have one place to go in a chat, so they go there when no field has the
/// keyboard: after a press on the page, or a walk through its messages.
fn box_waits(s: &Molly, tx: &Tx) -> bool {
    box_on_screen(s, tx)
        && s.overlay.is_none()
        && !s.board_showing()
        && !tx.text_focused()
        && !tx.focus_within("rail-sheet")
        && s.draft_protection(s.active_thread).is_none()
}

/// A letter with nowhere of its own to go. Space stays a press or a page down.
fn write_in_box(s: &mut Molly, ev: &KeyEvent, tx: &mut Tx) -> bool {
    let Key::Text(words) = &ev.key else { return false };
    if ev.mods.cmd || words.trim().is_empty() || words.chars().any(char::is_control) || !box_waits(s, tx) {
        return false;
    }
    s.composer.insert_user(words);
    crate::pages::composer::written(s);
    tx.focus(crate::browser::COMPOSER_KEY, false);
    true
}

/// `ev` by the keys each shortcut came with, whatever Settings has changed them to.
fn shortcut(s: &mut Molly, ev: &KeyEvent, tx: &mut Tx) -> bool {
    if ev.key == Key::Escape {
        if s.sidebar_drawer() && s.overlay.is_none() && s.renaming_thread.is_none() && s.renaming_project.is_none() {
            s.close_sidebar_drawer();
            tx.focus_when_shown("sidebar-toggle", true);
            return true;
        }
        if s.renaming_thread.is_some() {
            title_left(s, tx);
            return true;
        }
        if s.renaming_project.is_some() {
            s.cancel_project_rename();
            return true;
        }
        if let Some(ov) = s.overlay {
            if matches!(ov, Overlay::ComposerMenu(_)) {
                s.close_composer_menu();
            } else {
                s.overlay = None;
                if ov == Overlay::FileMenu {
                    tx.focus("file-menu-trigger", true);
                }
                if ov == Overlay::ChangedFiles {
                    tx.focus(crate::reviewed::SUMMARY, true);
                }
                if ov == Overlay::ChangesScope {
                    tx.focus("changes-scope", true);
                }
                if let Overlay::Answers(at) = ov {
                    tx.focus(at.key(), true);
                }
                if ov == Overlay::MergeMethod {
                    tx.focus("pr-merge-method", true);
                }
                if ov == Overlay::PrActions {
                    tx.focus("pr-actions", true);
                }
                if let Overlay::SettingMenu(choice) = ov {
                    tx.focus(choice.key(), true);
                }
                if ov == Overlay::WhenAgentsAskMenu {
                    tx.focus("when-agents-ask", true);
                }
                if let Overlay::BackdropMenu(choice) = ov {
                    tx.focus(choice.key(), true);
                }
            }
            return true;
        }
        if crate::pages::progress::escape(s, tx) {
            return true;
        }
        if s.message_match().is_some() {
            s.search = Default::default();
            return true;
        }
        if crate::pages::find::escape(s, tx) {
            return true;
        }
        if s.backdrop_preview.is_some() {
            s.cancel_backdrop_preview();
            tx.focus_when_shown("backdrop-customize", true);
            return true;
        }
        if !s.selected_chats.is_empty() {
            s.selected_chats.clear();
            return true;
        }
        // Not from a form being filled in: it has Cancel. Left open, it waits on its own page.
        let filling_in = s.mcp_adding && s.route == Route::Settings(crate::state::SettingsSection::Mcp);
        if matches!(s.route, Route::Settings(_)) && !filling_in && !tx.key_repeat() {
            s.leave_settings_page();
            return true;
        }
    }
    if matches!(ev.key, Key::PageUp | Key::PageDown)
        && ev.mods == rune::Mods::default()
        && s.route == Route::Chat
        && !s.board_showing()
        && s.overlay.is_none()
        && !tx.focus_within("rail-sheet")
        && (!tx.text_focused() || (tx.focus_within(crate::browser::COMPOSER_KEY) && s.composer.text.is_empty()))
        && let Some(id) = s.active_thread
    {
        tx.scroll_page(crate::pages::chat::timeline_key(id), if ev.key == Key::PageUp { -1 } else { 1 });
        return true;
    }
    // Some layouts need ⇧ for a full stop: French has it over ;.
    let stop = ev.is_command('.') && !ev.mods.alt && !extra_ctrl(ev);
    if stop
        && (!ev.mods.shift || tx.key_base().is_some_and(|c| c != '.'))
        && !tx.key_repeat()
        && s.active_turn_running()
    {
        s.stop_active_turn();
        return true;
    }
    if plain_command(ev, 'l') && !tx.focus_within("terminal-screen") {
        if s.overlay.is_none() && s.ask_about_words(tx) {
            return true;
        }
        s.focus_composer();
        return true;
    }
    if ev.key == Key::Enter
        && !ev.mods.shift
        && !ev.mods.cmd
        && !ev.mods.alt
        && !ev.mods.ctrl
        && s.renaming_thread.is_some()
    {
        title_kept(s, tx);
        return true;
    }
    if ev.is_command('g') && !ev.mods.alt && !extra_ctrl(ev) && s.overlay.is_none() && s.step_find(ev.mods.shift, tx) {
        return true;
    }
    if ev.is_command('g') && !ev.mods.alt && !extra_ctrl(ev) && s.overlay.is_none() && s.message_match().is_some() {
        s.step_match(ev.mods.shift, tx);
        return true;
    }
    if is_adjacent_chat_key(s, ev, tx) {
        s.adjacent_chat(ev.key == Key::Up, tx);
        return true;
    }
    if crate::chat_numbers::on_key(s, ev, tx) {
        return true;
    }
    // The terminal's shell has its own Ctrl+J.
    if plain_command(ev, 'j') && s.overlay.is_none() && !tx.focus_within("terminal-screen") {
        s.open_next_needing();
        return true;
    }
    // What a key opens and closes, it does once however long it's held.
    let toggles = plain_command(ev, 'k')
        || plain_command(ev, ',')
        || ev.is_command('/') && !ev.mods.alt && !extra_ctrl(ev)
        || ev.is_command('i') && ev.mods.alt && !ev.mods.shift && !extra_ctrl(ev)
        || is_sidebar_toggle(ev);
    if toggles && tx.key_repeat() {
        return true;
    }
    if plain_command(ev, 'k') {
        if s.overlay == Some(Overlay::CommandPalette) {
            s.overlay = None;
        } else {
            s.open_palette();
        }
        return true;
    }
    // A terminal, page or note that finds in itself took it before this.
    if plain_command(ev, 'f') && s.route == Route::Chat && s.overlay.is_none() {
        // With no chat to look through, what every chat and board says.
        if !s.find_in_chat(tx) {
            s.open_palette();
        }
        return true;
    }
    if plain_command(ev, 'f') && matches!(s.route, Route::Settings(_)) && s.overlay.is_none() {
        if !s.sidebar_visible() {
            s.toggle_sidebar();
        }
        s.pending_focus = Some("settings-search");
        return true;
    }
    if plain_command(ev, ',') {
        s.toggle_settings();
        return true;
    }
    if plain_command(ev, 'n') {
        s.start_new_chat();
        return true;
    }
    // ⇧ too, since some layouts need it for /.
    if ev.is_command('/') && !ev.mods.alt && !extra_ctrl(ev) {
        s.open_shortcuts();
        return true;
    }
    if is_sidebar_toggle(ev) {
        s.toggle_sidebar();
        return true;
    }
    if ev.mods.alt && !ev.mods.shift && !extra_ctrl(ev) && box_on_screen(s, tx) {
        if ev.is_command('n') {
            s.new_draft();
            return true;
        }
        if ev.is_command('[') || ev.is_command(']') {
            s.step_draft(ev.is_command(']'));
            s.focus_composer_soon();
            return true;
        }
    }
    if ev.is_command('i') && ev.mods.alt && !ev.mods.shift && !extra_ctrl(ev) {
        s.toggle_tools();
        return true;
    }
    if ev.is_command('b')
        && ev.mods.alt
        && !ev.mods.shift
        && !extra_ctrl(ev)
        && box_on_screen(s, tx)
        && s.has_board_tab()
    {
        if !tx.key_repeat() {
            s.show_board(!s.board_showing());
        }
        return true;
    }
    false
}

/// The chat title renames in place. A split can host these actions in its own headers.
fn chat_header(s: &Molly, k: &Kit, mc: &MollyColors, grid: Option<&crate::panes::Node>, width: f32) -> El {
    let c = &k.c;
    let mut leading = row().key("chat-header-leading").gap(4.0).center_y();
    let thread = s.current_thread();
    if let Some(proj) = header_project(s).filter(|_| thread.is_some() && grid.is_none()) {
        // Drop the project's name before taking space from the chat's title, and then its mark.
        let room = width - header_inset(s);
        // The sidebar shows it, right over the chat.
        let fits = room >= 30.0 * GUTTER && !s.sidebar_visible();
        let place = [
            row()
                .key("chat-header-project")
                .gap(6.0)
                .center_y()
                .label(streamer::plain(&proj.name))
                .help(streamer::plain(&proj.path))
                .child(project_badge(s, proj, mc))
                .children((room >= theme::CHAT_COMFORT_W).then(|| {
                    streamer::fade(text(proj.name.clone()).font(k.ty.ui_compact).color(mc.text_dim), &proj.name)
                        .max_w(room * 0.22)
                })),
            // As far from the project as from the title, whose own padding is on its other side.
            text("/").font(k.ty.ui).color(mc.text_dim).ml(4.0),
        ];
        // Its room stays when it's gone, so the title uncovers and covers it as it passes.
        leading = leading.child(
            row()
                .key("chat-header-where")
                .h(28.0)
                .gap(4.0)
                .center_y()
                .clip_x()
                .shrink_by(0.0)
                .mr(if fits { 0.0 } else { -4.0 })
                .children(fits.then_some(place).into_iter().flatten()),
        );
    }
    if s.renaming_thread.is_some() {
        let width = rune::text::advance(&s.rename_input.text, k.ty.ui_compact).ceil() + 24.0;
        let rename_field = TextInput::new(&s.rename_input)
            .height(28.0)
            .width(Some((width + 28.0).clamp(120.0, 480.0)))
            .placeholder("Chat title")
            .label("Chat title")
            .on_edit(|s: &mut Molly| &mut s.rename_input)
            .on_submit(title_kept)
            .trailing(suggest_title(k))
            .build(k)
            .key(crate::state::RENAME_FIELD)
            .on_escape(title_left)
            .shrink()
            .min_w(0.0)
            // Clicking away keeps what was typed, as in Finder.
            .chain_on_focus_change(|s: &mut Molly, focused, _| {
                if !focused && s.renaming_thread.is_some() {
                    s.commit_rename();
                }
            })
            // Empty space doesn't take focus, so also handle presses outside the field.
            .on_any_press(|s: &mut Molly, _, p: rune::PointerEvent, _| {
                if s.renaming_thread.is_some() && outside(&p) {
                    s.commit_rename();
                }
            });
        leading = leading.child(rename_field);
    } else if let Some(t) = thread {
        if let Some(tree) = grid {
            leading = leading.child(pages::split::switcher(s, tree, t.id, mc));
        } else {
            // Hang the padding into the inset to keep the title on the 16pt header line.
            let hang = if header_project(s).is_none() || s.sidebar_visible() { -8.0 } else { -4.0 };
            let title = row()
                .ml(hang)
                .h(28.0)
                .px(8.0)
                .gap(6.0)
                .center_y()
                .radius(theme::RADIUS_TRACK)
                .shrink()
                .min_w(28.0)
                .children(t.pinned.then(|| icon(&icons::PIN, theme::ICON_DETAIL).color(c.text_muted)))
                .child(
                    one_line(t.title.clone()).key("title").font(k.ty.ui_medium).color(c.text_base).shrink().min_w(0.0),
                );
            leading = leading.child(crate::motion::piece(chat_title_menu(s, title, &t.title, &t.title, mc)));
        }
    }
    if grid.is_none() {
        leading = leading.children(crate::board::view::header(s, width - header_inset(s), k, k.dark));
    }
    let tools =
        arrival::come(
            s,
            Part::Tools,
            row()
                .center_y()
                .gap(4.0)
                .children(grid.is_none().then(|| board_switch(s, k, mc)).flatten())
                .child(chat_tools(s, grid.is_none(), width, k, mc)),
        );
    pane_header("chat-header", header_inset(s), k, leading, tools)
}

/// The title's field goes: the keyboard is back on the title it stood in for, not on the key beside it.
fn title_kept(s: &mut Molly, tx: &mut Tx) {
    s.commit_rename();
    tx.focus_when_shown(TITLE, s.pressed.by_keys());
}

/// The same, with the title as it was.
fn title_left(s: &mut Molly, tx: &mut Tx) {
    s.cancel_rename();
    tx.focus_when_shown(TITLE, s.pressed.by_keys());
}

/// The open chat's title, which opens its menu.
const TITLE: &str = "thread-menu-trigger";

/// In the title's field, for who would rather have the agent name the chat.
fn suggest_title(k: &Kit) -> El {
    row()
        .key("rename-suggest")
        .role("button")
        .label("Regenerate title")
        .help("Regenerate title")
        .focusable(true)
        .press_on_return()
        .size(24.0, 24.0)
        .mr(-4.0)
        .center()
        .radius(theme::RADIUS_MARK)
        .hover(k.c.hover)
        .press(k.c.pressed)
        .on_press_tx(|s: &mut Molly, tx| {
            let Some(id) = s.renaming_thread else { return };
            title_left(s, tx);
            s.regenerate_title(id);
        })
        .child(icon(&icons::SPARKLE, theme::ICON_ROW).color(k.c.text_muted))
}

/// The way to the chat's board, and back: one key, which says where it goes.
fn board_switch(s: &Molly, k: &Kit, mc: &MollyColors) -> Option<El> {
    if !s.has_board_tab() {
        return None;
    }
    let on = s.board_showing();
    let (label, keys) = (if on { "Show the chat" } else { "Show the board" }, s.settings.keys.caps("⌥⌘B"));
    // As wide for either word, so nothing beside it moves.
    let width =
        ["Chat", "Board"].map(|word| rune::text::advance(word, k.ty.ui_compact)).into_iter().fold(0.0, f32::max).ceil()
            + 16.0;
    Some(
        row()
            .key("chat-or-board")
            .role("button")
            .label(label)
            .help(label)
            .help_keys(keys)
            .focusable(true)
            .size(width, 28.0)
            .shrink_by(0.0)
            .radius(theme::RADIUS_ROW)
            .center()
            .hover(mc.hover)
            .press(mc.press)
            .hover_group_focus()
            .on_press(move |s: &mut Molly| s.show_board(!on))
            .child(
                text(if on { "Chat" } else { "Board" }).font(k.ty.ui_compact).color(mc.text_muted).group_color(mc.text),
            ),
    )
}

/// `title` holds the chat's `name` in a text keyed `title`; `label` says more about it.
pub(crate) fn chat_title_menu(s: &Molly, title: El, name: &str, label: &str, mc: &MollyColors) -> El {
    let open = matches!(s.overlay, Some(Overlay::ThreadMenu | Overlay::HeaderSnoozeMenu(_)));
    crate::tips::when_cut(title.key(TITLE), "title", streamer::plain(name))
        .role("button")
        .expanded(open)
        .label(streamer::plain(&format!("Chat actions: {label}")))
        .focusable(true)
        .fill(if open { mc.selected } else { mc.transparent })
        .hover(mc.hover)
        .press(mc.press)
        .on_press(|s: &mut Molly| s.toggle_overlay(Overlay::ThreadMenu))
        .child(icon(&icons::CHEVRON_DOWN, theme::ICON_DETAIL).color(mc.text_muted).a11y_hidden())
}

/// `ring` leaves the context ring out where each pane's own header has one. `width`: the page's.
pub(crate) fn chat_tools(s: &Molly, ring: bool, width: f32, k: &Kit, mc: &MollyColors) -> El {
    let thread = s.current_thread();
    let mut trailing = row().key("chat-header-trailing").gap(4.0).center_y();
    // Only replace the sidebar's commands when it is out of reach, and they all fit beside Board.
    if thread.is_none() && !s.sidebar_visible() && width >= header_inset(s) + 20.0 * GUTTER {
        trailing = trailing
            .child(header_icon_btn(
                "launch-folder",
                &icons::FOLDER_PLUS,
                "Open a project folder",
                false,
                k,
                mc,
                Molly::open_add_project,
            ))
            .child(
                header_icon_btn(
                    "launch-search",
                    &icons::SEARCH,
                    "Search chats and commands",
                    false,
                    k,
                    mc,
                    Molly::open_palette,
                )
                .help_keys(s.settings.keys.caps("⌘K")),
            );
    }
    // How much of the model's context the chat has used, as the agent last reported it.
    trailing =
        trailing.children(thread.filter(|_| ring).and_then(|t| crate::context_card::ring_button(s, t, None, k, mc)));
    // The workspace button belongs to the rightmost visible pane.
    if s.rail.is_open() {
        return trailing;
    }
    trailing.child(crate::motion::piece(rail_key(s, "rail-toggle", "Show Changes, Files, Browser and Terminal", k, mc)))
}

/// The key that opens the workspace tools, and the one in their head that shuts them. Each comes
/// where the other was pressed, and says nothing over what opened until the pointer has left.
pub(crate) fn rail_key(s: &Molly, key: &'static str, label: &'static str, k: &Kit, mc: &MollyColors) -> El {
    let open = s.rail.is_open();
    let b = header_icon_btn(key, &icons::WORKSPACE_RIGHT, label, false, k, mc, |s: &mut Molly| {
        s.toggle_tools();
        s.rail_pressed = true;
        // The keyboard goes along to the one that takes its place.
        s.next_focus = Some(if s.rail.is_open() { "rail-close" } else { "rail-toggle" }.into());
    })
    .help_keys(s.settings.keys.caps("⌥⌘I"))
    // The key that was pressed goes, which isn't the pointer leaving.
    .on_hover_change(move |s: &mut Molly, over, _| {
        if !over && s.rail.is_open() == open {
            s.rail_pressed = false;
        }
    });
    if s.rail_pressed { b.help_delay(f64::MAX) } else { b }
}

/// A page's header: its title where the chat's sits.
fn pr_header(s: &Molly, k: &Kit, mc: &MollyColors) -> El {
    pane_header(
        "prs-header",
        header_inset(s),
        k,
        row()
            .min_w(0.0)
            .gap(theme::GUTTER)
            .center_y()
            .child(text("Pull requests").font(k.ty.ui_medium).color(k.c.text_base))
            .children(
                s.current_project()
                    .map(|p| one_line(p.name.clone()).font(k.ty.ui).color(k.c.text_muted).shrink().min_w(0.0)),
            ),
        // A plain word: most people come here to answer one. Only with something to send, beside a list. Where there's none the page has the next step.
        row().children((s.pr_work_waits() && matches!(s.pr_listing(), Some(Ok(rows)) if !rows.is_empty())).then(
            || {
                dialogs::quiet_labeled("pr-create-open", "Create pull request", k, mc, |s| s.open_pr_create(false))
                    .fill(mc.transparent)
            },
        )),
    )
}

/// Molly's wordmark: small on the window's top-left line, large where the first run starts.
pub(crate) fn wordmark(key: &'static str, width: f32, ink: rune::Color) -> El {
    row()
        .key(key)
        .label("Molly")
        .size(width, (width * WORDMARK_H / WORDMARK_W).round())
        .center_y()
        .clip_soft(0.0)
        .child(icon(&wordmark::MOLLY_WORDMARK, width).color(ink).transition(rune::Transition::none()))
}

fn sidebar_toggle(open: bool, keys: Vec<String>, k: &Kit, mc: &MollyColors) -> El {
    header_icon_btn(
        "sidebar-toggle",
        &icons::SIDEBAR,
        if open { "Hide sidebar" } else { "Show sidebar" },
        false,
        k,
        mc,
        |s: &mut Molly| s.toggle_sidebar(),
    )
    .help_keys(keys)
}

/// How wide the sidebar and the rail are drawn, and how far the rail may be dragged, for one
/// window width. The saved widths are preferences: a narrow window draws less of them and a
/// wider one gives them back, so shrinking the window never rewrites what the user chose.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Extents {
    pub sidebar: f32,
    pub sidebar_max: f32,
    pub rail: f32,
    /// The widest a drag may leave the rail: the chat keeps [`theme::CHAT_COMFORT_W`] (never
    /// less than its own minimum), and no window gives it more than [`theme::RAIL_MAX_W`].
    pub rail_max: f32,
    /// The window is too narrow for one chat beside even the rail's floor, so the rail floats
    /// over the chat card instead of squeezing it.
    pub rail_floats: bool,
}

impl Extents {
    /// `sidebar_shown` and `rail_shown` are the preferred widths of the panes that are open.
    pub fn fit(
        window: f32,
        sidebar_shown: Option<f32>,
        sidebar_pref: f32,
        rail_shown: Option<f32>,
        chat_min: f32,
    ) -> Extents {
        let rail_open = rail_shown.is_some();
        let sidebar_limit = |room: f32| room.clamp(theme::SIDEBAR_MIN_W, theme::SIDEBAR_MAX_W);
        let sidebar_max = sidebar_limit(window - 2.0 * GUTTER - theme::CHAT_MIN_W);
        let narrowest_sidebar = sidebar_shown.map_or(0.0, |_| sidebar_pref.min(theme::SIDEBAR_MIN_W));
        if let Some(w) =
            rail_shown.filter(|_| window - GUTTER - narrowest_sidebar - theme::CHAT_MIN_W < theme::RAIL_FLOOR_W)
        {
            let sidebar = sidebar_pref.min(sidebar_max);
            // At most over the chat card itself, so the sidebar stays in reach.
            let rail = w.min(theme::RAIL_MIN_W).min(window - sidebar_shown.map_or(0.0, |_| sidebar));
            return Extents { sidebar, sidebar_max, rail, rail_max: rail, rail_floats: true };
        }
        // The sidebar gives way first, down to its own minimum, so the rail keeps its minimum.
        let sidebar_max = if rail_open {
            let room = window - GUTTER - chat_min - theme::RAIL_MIN_W;
            sidebar_max.min(sidebar_limit(room))
        } else {
            sidebar_max
        };
        let sidebar = sidebar_pref.min(sidebar_max);
        let available = window - GUTTER - sidebar_shown.map_or(0.0, |_| sidebar);
        // Then the rail may shrink past its minimum, down to a floor, before the chat does.
        let fit = (available - chat_min).max(theme::RAIL_FLOOR_W);
        let comfort = (available - chat_min.max(theme::CHAT_COMFORT_W)).min(theme::RAIL_MAX_W);
        let rail_max = comfort.max(theme::RAIL_MIN_W).min(fit.max(theme::RAIL_MIN_W));
        // A rail dragged wide gives back as the window narrows, so the chat keeps its comfortable
        // column rather than being squeezed to its minimum; only a window too small for both
        // takes the rail below its minimum.
        let rail = rail_shown.map_or(0.0, |w| w.min(rail_max).min(fit).max(theme::RAIL_FLOOR_W.min(w)));
        Extents { sidebar, sidebar_max, rail, rail_max, rail_floats: false }
    }
}

/// How the tools stand to the room for them beside the chat.
#[derive(Clone, Copy, Default, PartialEq, Eq)]
pub enum RailPlace {
    /// Shut, or opened over the chat in a window with no room for both.
    #[default]
    Free,
    Beside,
    /// The window lost the room for them. They come back with it.
    Aside,
}

impl Molly {
    fn rail_moves(&self) -> RailPlace {
        match (self.rail.is_open(), self.rail_fits.get(), self.rail_place) {
            (true, true, _) => RailPlace::Beside,
            (true, false, RailPlace::Beside) | (false, false, RailPlace::Aside) => RailPlace::Aside,
            _ => RailPlace::Free,
        }
    }

    /// Called from `poll`: tools that stood beside the chat step aside when the window has no room
    /// left for both, rather than lie over what's being read. Their key still opens them there.
    pub(crate) fn keep_rail_beside(&mut self) -> bool {
        let (was, now) = (self.rail_place, self.rail_moves());
        self.rail_place = now;
        match (was, now) {
            (RailPlace::Beside, RailPlace::Aside) => self.rail = self.rail.collapsed(),
            (RailPlace::Aside, RailPlace::Free) if !self.rail.is_open() => {
                self.rail.toggle();
                self.rail_place = RailPlace::Beside;
            }
            _ => return false,
        }
        true
    }
}

pub(crate) const RESIZE_STEP: f32 = 16.0;
/// Pointer hit strip centred on a pane seam: wide enough to grab cleanly without overlapping
/// sidebar controls (4pt from the 8pt gutter) or split-pane content.
pub(crate) const RESIZE_TARGET: f32 = 10.0;
/// Visible hairline rule centred inside the hit strip on hover, drag or keyboard focus.
const RESIZE_BAR: f32 = 2.0;

pub(crate) fn resize_handle(
    key: impl Into<String>,
    label: &str,
    vertical: bool,
    inset: f32,
    active: bool,
    k: &Kit,
    mc: &MollyColors,
) -> El {
    let key = key.into();
    let margin = (RESIZE_TARGET - RESIZE_BAR) / 2.0;
    let bar = el()
        .key(format!("{key}-bar"))
        .inert()
        .a11y_hidden()
        .radius(theme::RADIUS_FULL)
        .fill(if active { mc.resize_active } else { mc.transparent })
        .group_fill(if active { mc.resize_active } else { mc.resize_hover })
        .focus_ring_for(key.clone(), 2.0, 1.0, k.c.border_focus);
    let bar = if vertical {
        bar.pin(Some(margin), Some(inset), Some(margin), Some(inset))
    } else {
        bar.pin(Some(inset), Some(margin), Some(inset), Some(margin))
    };
    resize_strip(key, label, vertical).child(bar)
}

/// What every resize handle is before its mark: a separator to grab, focus and step.
pub(crate) fn resize_strip(key: impl Into<String>, label: &str, vertical: bool) -> El {
    el().key(key)
        .role("separator")
        .label(label)
        .cursor(if vertical { rune::Cursor::ResizeColumn } else { rune::Cursor::ResizeRow })
        .focusable(true)
        .no_focus_ring()
        .hover_group()
}

fn sidebar_edge(s: &Molly, width: f32, max: f32, k: &Kit, mc: &MollyColors) -> El {
    let min = theme::SIDEBAR_MIN_W;
    let left = GUTTER / 2.0 - RESIZE_TARGET / 2.0;
    let set = move |s: &mut Molly, w: f32| s.sidebar.set_width(w.clamp(min, max));
    grip::strip(s, Seam::Sidebar, "Resize the sidebar", k, mc)
        .paint_order(CHROME)
        .pin(Some(width + left), Some(GUTTER), None, Some(GUTTER))
        .w(RESIZE_TARGET)
        .motion(sheet_spring(k))
        .on_drag(move |s: &mut Molly, d: &mut Drag, tx: &mut Tx| match d.phase {
            Phase::Down => {
                d.data = s.sidebar.width();
                s.resizing = Some(Seam::Sidebar.key().to_owned());
                s.grips.hold(Seam::Sidebar, d.window_point()[0], tx);
            }
            Phase::Move => {
                let x = d.window_point()[0];
                let next = s.grips.pull(Seam::Sidebar, x, x - d.start_x - left, [min, max], tx).round();
                // Only the grip and the cards' edges move past a limit.
                if next == s.sidebar.width().min(max).round() {
                    return tx.live_only();
                }
                tx.instant();
                set(s, next);
            }
            Phase::Up => {
                s.resizing = None;
                s.grips.release(Seam::Sidebar, tx);
                if d.cancelled() {
                    s.sidebar.set_width(d.data);
                }
            }
        })
        .on_step(move |s: &mut Molly, steps: i32, tx| {
            set(s, s.sidebar.width().min(max) + steps as f32 * RESIZE_STEP);
            s.grips.nudge(Seam::Sidebar, steps > 0, tx);
        })
        .on_step_limit(move |s: &mut Molly, to_max: bool, tx| {
            set(s, if to_max { max } else { min });
            s.grips.nudge(Seam::Sidebar, to_max, tx);
        })
        .on_double_press(|s: &mut Molly| s.sidebar.reset_width())
}

/// The strip on the rail's left edge that resizes it: drag it, step it with the arrow keys
/// while focused, or double-click it to go back to the default width. Its grip rests in the
/// 8pt gutter between the chat card and the rail card.
fn rail_edge(s: &Molly, rail_w: f32, rail_max: f32, k: &Kit, mc: &MollyColors) -> El {
    let min = theme::RAIL_MIN_W;
    let max = rail_max.max(min);
    // A rail squeezed below its minimum has nowhere to go.
    let limits = if rail_w < min { [rail_w, rail_w] } else { [min, max] };
    let set = move |s: &mut Molly, w: f32| s.rail.set_width(w.clamp(min, max));
    grip::strip(s, Seam::Rail, "Resize the workspace tools", k, mc)
        .paint_order(CHROME)
        .pin(None, Some(GUTTER), Some(rail_w - GUTTER / 2.0 - RESIZE_TARGET / 2.0), Some(GUTTER))
        .w(RESIZE_TARGET)
        .motion(sheet_spring(k))
        .on_drag(move |s: &mut Molly, d: &mut Drag, tx: &mut Tx| match d.phase {
            Phase::Down => {
                d.data = rail_w;
                d.set_data_xy([s.rail.width(), 0.0]);
                s.resizing = Some(Seam::Rail.key().to_owned());
                s.grips.hold(Seam::Rail, d.window_point()[0], tx);
            }
            Phase::Move => {
                let next = s.grips.pull(Seam::Rail, d.window_point()[0], d.data - d.dx, limits, tx).round();
                if next == s.rail.width().min(limits[1]).round() {
                    return tx.live_only();
                }
                tx.instant();
                set(s, next);
            }
            Phase::Up => {
                s.resizing = None;
                s.grips.release(Seam::Rail, tx);
                if d.cancelled() {
                    s.rail.set_width(d.data_xy()[0]);
                }
            }
        })
        .on_step(move |s: &mut Molly, steps: i32, tx| {
            set(s, s.rail.width().min(rail_w) - steps as f32 * RESIZE_STEP);
            s.grips.nudge(Seam::Rail, steps < 0, tx);
        })
        .on_step_limit(move |s: &mut Molly, to_max: bool, tx| {
            set(s, if to_max { max } else { min });
            s.grips.nudge(Seam::Rail, to_max, tx);
        })
        .on_double_press(|s: &mut Molly| s.rail.reset_width())
}

impl Molly {
    pub fn sidebar_drawer(&self) -> bool {
        self.compact_sidebar.get() == Some(true)
            && self.viewport.get().0 < theme::SIDEBAR_MIN_W + theme::CHAT_MIN_W + 2.0 * GUTTER
    }

    pub fn close_sidebar_drawer(&self) {
        if self.sidebar_drawer() {
            self.compact_sidebar.set(Some(false));
        }
    }

    pub fn sidebar_visible(&self) -> bool {
        self.compact_sidebar.get().unwrap_or_else(|| self.sidebar.is_open())
    }

    /// Opens the sidebar if it's closed (a page whose controls live there opens it).
    pub fn show_sidebar(&mut self) {
        if !self.sidebar_visible() {
            self.toggle_sidebar();
        }
    }

    pub(crate) fn toggle_sidebar(&mut self) {
        if let Some(open) = self.compact_sidebar.get() {
            self.compact_sidebar.set(Some(!open));
        } else {
            self.sidebar.toggle();
        }
    }
}

pub fn view(s: &Molly, cx: &mut Cx<Molly>) -> El {
    if s.effort_glyphs.sheet {
        return crate::effort_sheet::view(s, cx);
    }
    // Return presses what the keyboard is on, as Space does and as every other app's does on Windows
    // and Linux. A control that has its own use for the key still gets it first. In setup Return goes
    // on once a row is ticked, and each key there says for itself that it takes it.
    if !s.onboarding.is_open() {
        cx.press_on_return();
    }
    let zoom = interface_zoom(s, cx);
    let window = theme::with_appearance(s, || view_with_appearance(s, zoom, cx));
    crate::second_press::over(s, window, cx)
}

/// Draws this window at the Interface size, the one chosen or the system's text size, and hears
/// whether the computer asks for more contrast (`Molly::contrast`).
pub(crate) fn interface_zoom(s: &Molly, cx: &mut Cx<Molly>) -> f32 {
    let zoom = s.settings.interface_scale.map_or_else(|| cx.system_text_scale(), |n| n as f32 / 100.0).clamp(1.0, 2.0);
    cx.zoom(zoom);
    s.system_contrast.set(cx.system_increased_contrast());
    BY_PROCESSOR.set(cx.renderer_kind().is_cpu());
    zoom
}

fn view_with_appearance(s: &Molly, zoom: f32, cx: &mut Cx<Molly>) -> El {
    crate::streamer::begin(s, cx);
    crate::tips::dress(cx, s.is_dark(cx.system_dark()));
    // A chat opened in its own window draws alone there; the main window keeps the shell.
    if cx.window_key().is_some_and(|key| s.detached.contains_key(key)) {
        return crate::pages::chat::detached(s, zoom, cx);
    }
    if let Some(step) = s.onboarding.step() {
        return crate::onboarding::build(s, step, zoom, cx);
    }
    if s.arriving() && !s.arrival_under_way() {
        return arrival::build(s, zoom, cx);
    }
    let dark = s.is_dark(cx.system_dark());
    let reduced = cx.is_reduced_motion();
    let k = theme::kit(dark, reduced);
    cx.focus_ring(2.0, 0.0, k.c.border_focus);
    let mc = theme::colors(dark);
    let sheet_motion = sheet_spring(&k);

    s.viewport.set(cx.window_size());
    let narrow = cx.window_size().0 < theme::SIDEBAR_MIN_W + 56.0 * GUTTER;
    if narrow != s.compact_sidebar.get().is_some() {
        s.compact_sidebar.set(narrow.then_some(false));
    }
    let drawer = s.sidebar_drawer();
    let sidebar_open = s.sidebar_visible() && !drawer;
    let show_rail = matches!(s.route, Route::Chat);
    let rail_open = show_rail && s.rail.is_open() && !drawer;

    // The chat card keeps room for its panes: a split needs more than one chat does.
    let split = s.live_tree();
    let chat_min = split.as_ref().map_or(theme::CHAT_MIN_W, |tree| tree.min_width().max(theme::CHAT_MIN_W));

    // Constrain the rendered panes without overwriting the user's preferred widths.
    let Extents { sidebar: sidebar_w, sidebar_max, rail: rail_w, rail_max, rail_floats } = Extents::fit(
        cx.window_size().0,
        sidebar_open.then(|| s.sidebar.width()),
        s.sidebar.width(),
        rail_open.then(|| s.rail.width()),
        chat_min,
    );
    if show_rail && !drawer {
        s.rail_fits.set(
            !Extents::fit(
                cx.window_size().0,
                sidebar_open.then(|| s.sidebar.width()),
                s.sidebar.width(),
                Some(s.rail.width()),
                chat_min,
            )
            .rail_floats,
        );
    }
    // `keep_rail_beside` closes it before the next frame.
    let rail_open = rail_open && !(rail_floats && s.rail_place == RailPlace::Beside);
    s.rail_over_chat.set(rail_open && rail_floats);
    let line = top_line(s, cx, zoom);

    // ── The sidebar, straight on the ground: lights, wordmark and toggle on its header line ──
    let left = s
        .sidebar_visible()
        .then(|| {
            // The lights, wordmark and toggle are drawn once, above everything (`window-chrome`),
            // so they stay put as the sidebar opens and closes; this strip only drags the window.
            let header = row().key("sidebar-header").w_full().h(PANE_HEADER_H).window_drag();
            let panel = col().key("back-left-page");
            let panel = if drawer {
                panel.paint_order(CHROME).fill(mc.page_card).box_shadow(mc.elevation.modal_ambient)
            } else {
                panel.paint_order(BEHIND_SHEET)
            };
            panel
                .pin(Some(0.0), Some(0.0), None, Some(0.0))
                .w(sidebar_w)
                .child(el().key("sidebar-top-gutter").w_full().h(GUTTER).window_drag())
                .child(header)
                // A landmark, as the chat and the workspace tools are: F6 goes from one to the next.
                .child(
                    sidebar::build(s, &theme::ground_kit(dark, reduced), dark)
                        .grow(1.0)
                        .min_h(0.0)
                        .role("navigation")
                        .label(if matches!(s.route, Route::Settings(_)) { "Settings" } else { "Sidebar" }),
                )
        })
        .map(|panel| arrival::come(s, Part::Pane, panel));

    // ── The workspace rail: its own card (rail.rs), 8pt off the window's edges; in a window too
    // narrow for both, it floats over the chat card instead ──
    // Reaching as far as the lights and the toggle, it starts under their line.
    let rail_top =
        if rail_floats && cx.window_size().0 - rail_w + GUTTER < header_inset(s) { PANE_HEADER_H } else { 0.0 };
    let right = rail_open
        .then(|| {
            col()
                .key("back-right-page")
                .paint_order(if rail_floats { CHROME } else { BEHIND_SHEET })
                .pin(None, Some(rail_top), Some(0.0), Some(0.0))
                .w(rail_w)
                .child(theme::on_solid(s, || {
                    rail::build(
                        s,
                        &theme::kit(dark, reduced),
                        dark,
                        (rail_w, cx.window_size().1 - rail_top),
                        rail_floats,
                        cfg!(target_os = "linux") && cx.renderer_kind().is_cpu(),
                    )
                }))
        })
        .map(|rail| arrival::come(s, Part::Pane, arrival::come(s, Part::Tools, rail)));

    // The rail's edge: a strip over the gap between the chat card and the rail card.
    let edge =
        (rail_open && !rail_floats).then(|| arrival::come(s, Part::Seam, rail_edge(s, rail_w, rail_max, &k, &mc)));

    let sheet_left = if sidebar_open { sidebar_w + GUTTER } else { GUTTER };
    let sheet_right = if rail_open && !rail_floats { rail_w } else { GUTTER };

    let sheet_width = cx.window_size().0 - sheet_left - sheet_right;
    let sheet_height = cx.window_size().1 - 2.0 * GUTTER;
    let split_height =
        if pages::split::shares_header(s) && !s.board_showing() { sheet_height } else { sheet_height - PANE_HEADER_H };
    let grid = split.as_ref().filter(|tree| pages::split::fits(tree, (sheet_width, split_height)));
    let header = match s.route {
        Route::Chat if grid.is_some() && pages::split::shares_header(s) => None,
        Route::Chat => Some(chat_header(s, &k, &mc, grid, sheet_width)),
        Route::PullRequests if s.pr_detail.open.is_some() && s.current_project().is_some() => {
            Some(pages::pr_detail::header(s, &k, &mc))
        }
        Route::PullRequests => Some(pr_header(s, &k, &mc)),
        // Settings pages open with their own header (`pane_header` at `header_inset`).
        Route::Settings(_) => None,
    }
    .map(crate::motion::piece);
    let rail_owns_toast = rail_open && rail_floats;
    let main_content = pages::build(s, &k, dark, split.as_ref(), (sheet_width, split_height), !rail_owns_toast);
    let dock = if s.route == Route::Chat { pages::split::sheet_overlay(s, &k, dark) } else { Vec::new() };

    // Settings has its own, over its first group.
    let storage = (s.route == Route::PullRequests)
        .then(|| pages::storage_line::card(s, &k, &mc))
        .flatten()
        .map(|card| col().w_full().px(GUTTER).pb(GUTTER).child(card));
    let in_chat = s.route == Route::Chat && s.current_thread().is_some() || s.board_showing();
    let page_toast = overlays::toast::dock(
        s,
        &k,
        dark,
        20.0,
        None,
        !in_chat && !rail_owns_toast && !(s.route == Route::Chat && pages::chat::on_box(s)),
    );

    // The chat background lies under everything on the card, once for the whole card, so a
    // split's panes show one picture between them rather than one each.
    crate::backdrop::COLUMN_SHARE.with(|c| c.set(Some((pages::chat::COLUMN_W / sheet_width.max(1.0)).min(1.0))));
    let target = crate::backdrop::text_target(s.contrast());
    // A new chat's quieter words sit on their own panels; only its heading is on the picture.
    let landing = if s.backdrop_preview.is_some() {
        s.settings.backdrop.scope == crate::backdrop::Scope::Empty
    } else {
        grid.is_none() && s.current_thread().is_none()
    };
    let ink = if landing { mc.text } else { mc.text_muted };
    s.reduced_motion_seen.set(cx.is_reduced_motion());
    s.grips.fit(cx.is_reduced_motion() || cx.renderer_kind().is_cpu(), sheet_width, rail_w - 2.0 * GUTTER);
    s.theme_reveal.seen.set(Some(crate::theme_reveal::Seen {
        system_dark: cx.system_dark(),
        still: cx.is_reduced_motion() || cx.renderer_kind().is_cpu(),
        ground: mc.tray,
        zoom,
    }));
    let stage = arrival::stage(
        s,
        cx.window_size(),
        [sheet_left, GUTTER, sheet_width, sheet_height],
        line.named.then_some(line.start),
        cx.renderer_kind().is_cpu(),
        dark,
        &mc,
    );
    let (under, over, veil) = stage.map_or_else(Default::default, |stage| (stage.under, stage.over, stage.veil));
    let veiled = veil.is_some();
    let card_fill = if veiled { mc.transparent } else { crate::board::view::ground(s, &mc) };
    let backdrop = crate::backdrop::layers(
        s,
        dark,
        mc.page_card,
        ink,
        target,
        (landing, sheet_height),
        cx.is_reduced_motion(),
        veil.as_ref(),
    );
    let backdrop = arrival::veiled(veil, backdrop, s.settings.backdrop.shaded(), &mc);
    // A picture on its way has its place already. Without it the page would move up one and be a new
    // page to Rune, which couldn't give the keyboard back to its box as a dialog closes.
    let backdrop = backdrop.or_else(|| s.backdrop_shown().then(el));
    let sheet_inner = col()
        .key("main-sheet-inner")
        .w_full()
        .h_full()
        .radius(SHEET_RADIUS)
        .clip_rounded(SHEET_RADIUS)
        .fill(card_fill)
        // Only setup closed early brings this in while the card stays: after its words have gone.
        .enter_delay(0.09)
        .children(backdrop)
        .children(header)
        .children(storage)
        .child(
            // The dock outline lies over the page (pinned) while a chat is dragged.
            col()
                // Named, or a header coming or going would trade the whole page for a copy of it.
                // It takes the header's room at once: the page has its own way in. What stays in it still glides.
                .key("sheet-page")
                .frame_motion(rune::Anim::INSTANT)
                .w_full()
                .grow(1.0)
                .min_h(0.0)
                .child(main_content)
                .children(dock)
                .children(page_toast),
        );

    let sheet = el()
        .key("main-sheet")
        .role("main")
        .pin(Some(sheet_left), Some(GUTTER), Some(sheet_right), Some(GUTTER))
        .radius(SHEET_RADIUS)
        .fill(card_fill)
        .motion(sheet_motion)
        .paint_order(SHEET)
        .box_shadow(mc.elevation.sheet_contact)
        .box_shadow(if veiled {
            rune::Shadow { color: mc.transparent, ..mc.elevation.sheet_ambient }
        } else {
            mc.elevation.sheet_ambient
        })
        // New only when setup closes from its first page, whose words go first.
        .enter_delay(0.12)
        .child(s.grips.chat_part(sheet_inner));
    let sheet = arrival::come(s, Part::Pane, arrival::edged(s, s.grips.chat_part(sheet)));

    // The ground lets the desktop through where the system can show it (`glass.rs`).
    let glass = crate::glass::look(s, cx);
    let leave = if reduced { rune::Anim::INSTANT } else { rune::Curve::tween(0.12, rune::Easing::EASE_OUT).into() };
    let mut root = el()
        .key(ROOT)
        .w_full()
        .h_full()
        .fill(crate::glass::ground(glass, &mc))
        .hover_motion_within(rune::Anim::INSTANT, leave);
    if rail_open && rail_floats {
        root = root.on_key_preview(|s: &mut Molly, ev, tx| {
            if ev.key != Key::Escape
                || ev.mods != rune::Mods::default()
                || s.overlay.is_some()
                || s.renaming_thread.is_some()
                || s.renaming_project.is_some()
            {
                return false;
            }
            if s.browser_key(ev, tx) || s.terminal_chord(ev, tx) {
                return true;
            }
            s.rail.toggle();
            tx.focus_when_shown("rail-toggle", true);
            true
        });
    }
    // Tools over a narrow chat would cut its lines mid-word: dim it and take it out of reach
    // until they go. The sidebar stays usable beside them.
    let covered = rail_open && rail_floats;
    let shade = covered.then(|| {
        el().key("rail-dismiss")
            .paint_order(CHROME)
            .pin(Some(sheet_left), Some(GUTTER), Some(sheet_right), Some(GUTTER))
            .radius(SHEET_RADIUS)
            .fill(mc.scrim)
            .a11y_hidden()
            .on_press_tx(|s: &mut Molly, tx| {
                s.rail.toggle();
                tx.focus_when_shown("rail-toggle", false);
            })
    });
    let sheet = if drawer || covered { sheet.inert() } else { sheet };
    root = root.on_paste_content(|s: &mut Molly, content, tx| {
        if s.board_showing() {
            if tx.focus_within(crate::board::input::CANVAS) {
                let key = s.board_key();
                crate::board::input::paste(s, key, content, None, tx);
            }
        } else if box_waits(s, tx) {
            if !s.paste_into_composer(content) {
                s.composer.insert_user(content.text());
            }
            tx.focus(crate::browser::COMPOSER_KEY, false);
        }
    });
    let light = (!s.arriving())
        .then(|| crate::backdrop::ground(s, dark, glass != crate::glass::Look::Solid, reduced))
        .flatten();
    root = root
        .children(crate::glass::underlay(glass, &mc))
        .children(light)
        .children(under)
        .children(drawer.then(|| {
            el().key("sidebar-dismiss")
                .paint_order(CHROME)
                .pin(Some(0.0), Some(0.0), Some(0.0), Some(0.0))
                .fill(mc.hover)
                .a11y_hidden()
                .on_press(|s: &mut Molly| s.close_sidebar_drawer())
        }))
        .children(left)
        .children(shade)
        .children(right)
        .child(sheet)
        .children(edge)
        .child(el().key("below-window-chrome").pin(Some(0.0), Some(PANE_HEADER_H), Some(0.0), Some(0.0)).a11y_hidden())
        .children(
            (sidebar_open && s.panes.drag.is_none())
                .then(|| arrival::come(s, Part::Seam, sidebar_edge(s, sidebar_w, sidebar_max, &k, &mc))),
        );

    // Wordmark and toggle sit in one fixed spot on the lights' line, open or closed: nothing
    // swaps or travels when the sidebar moves, and the toggle stays under the pointer. The
    // sheet's header insets its content to clear them (`header_inset`), and glides with them
    // when the lights go and they take their place (`window_buttons.rs`).
    root = root.child(arrival::come(
        s,
        Part::Pane,
        row()
            .key("window-chrome")
            .paint_order(CHROME)
            .pin(Some(line.start), Some(GUTTER), None, None)
            .h(PANE_HEADER_H)
            .motion(sheet_motion)
            .drawn_rect_into(&line.drawn)
            .gap(8.0)
            .center_y()
            .children(
                line.named
                    .then(|| arrival::come(s, Part::Mark, wordmark("sidebar-wordmark", WORDMARK_W, mc.text_quiet))),
            )
            .child(arrival::come(
                s,
                Part::Toggle,
                sidebar_toggle(
                    s.sidebar_visible(),
                    s.settings.keys.caps("⇧⌘B"),
                    &theme::ground_kit(dark, reduced),
                    &mc,
                ),
            )),
    ));

    root = root.children(crate::ask_words::layer(s, cx, &k, &mc).into_iter().map(|el| el.paint_order(CHROME)));
    root = root.children(
        crate::context_card::layer(s, cx.window_key(), cx.window_size(), zoom, &k, &mc)
            .map(|el| el.paint_order(OVERLAY)),
    );
    root = root.children(crate::board::cards::writing(s, &k, dark).map(|el| el.paint_order(OVERLAY)));
    for overlay in
        theme::on_solid(s, || overlays::build(s, &theme::kit(dark, reduced), dark, [sheet_left, sheet_width], cx))
    {
        root = root.child(overlay.paint_order(OVERLAY));
    }
    // The pointer at the model menu after a sign-in, until dismissed.
    if s.model_hint && s.route == Route::Chat {
        let mut layer = Vec::new();
        pages::composer::model_hint(&k, dark).build_overlay(&k, &mut layer);
        for el in layer {
            root = root.child(el.paint_order(OVERLAY));
        }
    }
    #[cfg(target_os = "linux")]
    {
        root =
            root.children(overlays::native_popup(s, &k, cx.window_key()).into_iter().map(|el| el.paint_order(OVERLAY)));
    }
    root.children(over)
        .children(s.theme_reveal.layer().map(|el| el.paint_order(REVEAL)))
        .children(crate::window_buttons::layer(s, cx).into_iter().map(|el| el.paint_order(LIGHTS)))
}

#[cfg(test)]
mod key_tests {
    use rune::{Env, Mods, Runtime};

    use super::*;
    use crate::state::RailTab;
    use crate::thread::Thread;

    fn held() -> Mods {
        Mods { cmd: true, ctrl: !cfg!(target_os = "macos"), logo: cfg!(target_os = "macos"), ..Mods::default() }
    }

    /// Molly's window, which hears a key before what has the keyboard, with three chats.
    fn window() -> Runtime<Molly> {
        let size = (1240.0, 780.0);
        let spec = rune::AppSpec::new("Molly", size, crate::tests::hermetic, view);
        let mut rt = crate::molly_app(spec).on_key_capture(on_key_capture).headless_runtime(size, Env::new(false, 1.0));
        rt.poll = None;
        rt.on_key = Some(on_key);
        rt.set_system_reduced_motion(true);
        rt.update(|s, _| {
            s.threads.extend((1..=3).map(|id| Thread::new(id, format!("Chat {id}"), None)));
            s.active_thread = Some(1);
            s.archive_chats(&[3]);
        });
        rt
    }

    fn rest(rt: &mut Runtime<Molly>) {
        for _ in 0..6 {
            rt.frame(0.05);
        }
    }

    /// Off macOS Ctrl+Z is the shell's, to pause a program. It never brings back a chat put away a
    /// while ago.
    #[test]
    #[cfg(not(target_os = "macos"))]
    fn ctrl_z_in_the_terminal_is_the_shells() {
        let mut rt = window();
        rt.update(|s, _| {
            s.rail.toggle();
            s.rail_tab = RailTab::Terminal;
            let cwd = s.terminal_cwd().unwrap();
            let fit = crate::terminal::Fit::new(420.0, 480.0, 1.0);
            s.shells.push(crate::terminal::Shell::fixture(1, &cwd, b"$ ", &fit, false, s.jobs.sender()));
            s.term_active.insert(cwd.clone(), 1);
            s.term_started.insert(cwd);
        });
        rest(&mut rt);
        rt.update(|_, tx| tx.focus("terminal-screen", false));
        rest(&mut rt);
        assert_eq!(rt.presented_focus_key(), Some("terminal-screen"));
        rt.key(KeyEvent { key: Key::Command('z'), mods: held() });
        rest(&mut rt);
        assert!(rt.state.threads[2].archived, "the chat came back, and the shell never heard the key");
        assert_eq!(rt.state.undo_stack.len(), 1);
    }

    /// A page has an undo of its own, for what's typed on it.
    #[test]
    fn undo_on_a_web_page_is_the_pages() {
        let mut rt = window();
        rt.update(|s, _| {
            let _sent = s.browser.host.capture_sent();
            s.browser.host.set_mock_status(browser_pane::EngineStatus::Ready);
            s.rail.toggle();
            s.rail_tab = RailTab::Browser;
            s.browser.go("http://localhost:46321/");
        });
        rest(&mut rt);
        rt.update(|_, tx| tx.focus(crate::browser::SURFACE_KEY, false));
        rest(&mut rt);
        assert_eq!(rt.presented_focus_key(), Some(crate::browser::SURFACE_KEY));
        rt.key(KeyEvent { key: Key::Command('z'), mods: held() });
        rest(&mut rt);
        assert!(rt.state.threads[2].archived, "the chat came back, and the page never heard the key");
    }

    /// A search opens its result with the keyboard in the message box. Escape puts the search away
    /// there, and leaves the agent at its work.
    #[test]
    fn escape_puts_a_search_away_before_it_stops_the_agent() {
        let mut rt = window();
        rt.update(|s, _| {
            s.threads[0].push(crate::thread::Item::Assistant { text: "Then came the walrus.".into() });
            s.threads[0].preparing = Some("Working".into());
            s.open_palette();
        });
        rest(&mut rt);
        rt.key(KeyEvent { key: Key::Text("walrus".into()), mods: Mods::default() });
        rest(&mut rt);
        rt.key(KeyEvent { key: Key::Enter, mods: Mods::default() });
        rest(&mut rt);
        rt.update(|s, tx| {
            // As the window's own poll does.
            if let Some(key) = s.pending_focus.take() {
                tx.focus(key, false);
            }
        });
        rest(&mut rt);
        assert!(rt.state.message_match().is_some() && rt.state.active_turn_running());
        assert!(rt.state.composer.focused);
        rt.key(KeyEvent { key: Key::Escape, mods: Mods::default() });
        rest(&mut rt);
        assert!(rt.state.active_turn_running(), "Escape stopped the agent, with the search still open");
        assert!(rt.state.message_match().is_none(), "the search is put away");
    }

    /// The same with find in the chat open, once the keyboard is back in the message box.
    #[test]
    fn escape_puts_find_away_before_it_stops_the_agent() {
        let mut rt = window();
        rt.update(|s, _| {
            s.threads[0].push(crate::thread::Item::Assistant { text: "Then came the walrus.".into() });
            s.threads[0].preparing = Some("Working".into());
        });
        rest(&mut rt);
        rt.update(|s, tx| {
            s.find_in_chat(tx);
        });
        rest(&mut rt);
        rt.update(|_, tx| tx.focus(crate::browser::COMPOSER_KEY, false));
        rest(&mut rt);
        assert!(rt.state.find.is_some() && rt.state.composer.focused);
        rt.key(KeyEvent { key: Key::Escape, mods: Mods::default() });
        rest(&mut rt);
        assert!(rt.state.find.is_none() && rt.state.active_turn_running());
        rt.key(KeyEvent { key: Key::Escape, mods: Mods::default() });
        rest(&mut rt);
        assert!(!rt.state.active_turn_running(), "then it stops the agent, as ever");
    }

    /// A French keyboard types the full stop with ⇧, as it does /.
    #[test]
    fn stop_works_where_a_full_stop_needs_shift() {
        let mut rt = window();
        rt.update(|s, _| s.threads[0].preparing = Some("Working".into()));
        rest(&mut rt);
        for (key, code, base) in [('/', rune::PhysicalKeyCode::Period, ':'), ('.', rune::PhysicalKeyCode::Comma, ';')] {
            let ev = KeyEvent { key: Key::Command(key), mods: Mods { shift: true, ..held() } };
            rt.update(|s, _| s.route = Route::Chat);
            let before = rt.state.active_turn_running();
            rt.key_with(ev, code, Some(base));
            rest(&mut rt);
            match key {
                '/' => assert!(matches!(rt.state.route, Route::Settings(_)), "⌘/ opens the shortcuts there"),
                _ => assert!(before && !rt.state.active_turn_running(), "⌘. stops the agent there too"),
            }
        }
        // Given to something else, it's no longer the stop key there either.
        rt.update(|s, _| {
            s.threads[0].preparing = Some("Working".into());
            s.settings.keys.set("⌘.", "⌘U");
            s.route = Route::Chat;
        });
        rest(&mut rt);
        let ev = KeyEvent { key: Key::Command('.'), mods: Mods { shift: true, ..held() } };
        rt.key_with(ev, rune::PhysicalKeyCode::Comma, Some(';'));
        rest(&mut rt);
        assert!(rt.state.active_turn_running());
    }

    /// A key held a moment too long opens a page once, rather than opening and closing it until
    /// it's let go.
    #[test]
    fn a_held_key_opens_once() {
        let shift = Mods { shift: true, ..held() };
        let alt = Mods { alt: true, ..held() };
        for (key, mods) in [('k', held()), (',', held()), ('/', held()), ('b', shift), ('i', alt)] {
            let mut rt = window();
            rest(&mut rt);
            let ev = KeyEvent { key: Key::Command(key), mods };
            let now = |rt: &Runtime<Molly>| {
                (rt.state.route, rt.state.overlay, rt.state.sidebar.is_open(), rt.state.rail.is_open())
            };
            let was = now(&rt);
            rt.key(ev.clone());
            rest(&mut rt);
            let opened = now(&rt);
            assert_ne!(opened, was, "{key}");
            rt.repeat_key(ev);
            rest(&mut rt);
            assert_eq!(now(&rt), opened, "{key}, still held");
        }
    }
}
