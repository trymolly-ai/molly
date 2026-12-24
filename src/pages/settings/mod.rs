//! Settings layout and shared controls.

mod appearance;
pub(crate) mod archived;
mod chats;
mod choice;
mod general;
mod mcp;
mod sections;
mod providers;

pub use choice::{Choice, menu as choice_menu};
pub use general::SETUP_KEY;

use rune::{El, ScrollSpec, col, el, icon, row};
use crate::streamer::{self, one_line, text};
use rune_kit::Kit;

use crate::state::{Molly, SettingsSection};
use crate::{icons, theme};

/// The settings with a row of their own, for ⌘K: the page each is on, its control, its name there,
/// and the other words it goes by.
const ROWS: &[(SettingsSection, &str, &str, &str)] = {
    use SettingsSection::*;
    &[
        (General, "settings-name", "Display name", "profile user"),
        (General, "open-links", "Open links in Molly", "browser url default"),
        (General, "notif-toasts", "Show notifications", "alerts toasts mute quiet"),
        (General, "streamer-mode", "Blur email addresses", "streamer mode privacy hide"),
        (General, "time-24h", "24-hour time", "clock 12 hour am pm"),
        (Appearance, "seg-color-mode", "Color mode", "colour theme light dark system night"),
        (Appearance, "interface-scale", "Interface size", "zoom bigger smaller text font scale"),
        (Appearance, "appearance-contrast", "Contrast", "accessibility bold stronger"),
        (Appearance, "glass", "Glass window", "transparency translucent blur"),
        (Appearance, "appearance-glass-opacity", "Glass opacity", "transparency see through"),
        (Appearance, "changed-lines", "Changed lines", "color blind colour blindness diff green red blue orange accessibility"),
        (Appearance, "chats-wrap", "Wrap long lines in Changes", "diff word wrapping"),
        (Appearance, ADD_THEME, "Add a theme", "vs code open vsx colors colours install"),
        (Chats, "when-agents-ask", "When agents ask", "permissions approvals approve allow access asks first never commands edits"),
        (Chats, "new-chats-in", "New chats work in", "start own copy local worktree default folder"),
        (Chats, "chats-design", "Let agents make pages on the board", "live design designs"),
        (Chats, "send-shortcut", "Send messages with", "enter return key"),
        (Chats, "followup-behavior", "Messages while an agent works", "queue steer follow-up wait"),
        (Chats, "resume-after-limit", "Resume chats when a usage limit resets", "continue automatically quota wait"),
        (Chats, "rich-text-composer", "Format Markdown as you type", "rich text bold"),
        (Chats, "resize-image-attachments", "Shrink pictures before sending", "resize large images attachments"),
        (Chats, "chats-del", "Ask before deleting a chat", "confirm delete warning"),
        (Chats, "chats-arch", "Ask before archiving a chat", "confirm archive warning"),
        (General, crate::updates::CHECK_KEY, "Check for updates", "upgrade new version release"),
        #[cfg(any(target_os = "macos", target_os = "linux", windows))]
        (General, "auto-download", "Download updates automatically", "upgrade new version release"),
        (General, "advanced-open-licences", "Open-source licenses", "licence credits"),
        (General, SETUP_KEY, "Go through setup again", "onboarding first run welcome"),
        (General, "advanced-reveal-storage", "Workspace data", "storage folder location files"),
        (General, "advanced-show-logs", "Show logs", "crash reports debug"),
        (General, "advanced-release-notes", "Release notes", "changelog what's new"),
    ]
};

/// [`ROWS`], without those this computer or this moment has no use for.
pub(crate) fn rows(s: &Molly) -> impl Iterator<Item = (SettingsSection, &'static str, &'static str, &'static str)> {
    let shown = [("glass", crate::glass::available()), ("appearance-glass-opacity", crate::glass::available() && s.settings.glass), ("advanced-reveal-storage", s.storage_location().is_some()), ("advanced-open-licences", s.notices.is_some()), (crate::updates::CHECK_KEY, s.update.is_none())];
    ROWS.iter().copied().filter(move |(_, key, _, _)| shown.iter().all(|(k, on)| k != key || *on))
}

/// The row on Appearance that opens the search for more themes.
const ADD_THEME: &str = "add-theme";

/// Whether `key` is on the part of its page that waits behind a press ([`Molly::settings_rest`]).
pub(crate) fn waits(key: &str) -> bool {
    key.starts_with("advanced-") && key != crate::updates::CHECK_KEY || key == "auto-download" || key == SETUP_KEY
}

/// Molly's pill switch. The track sits in a 40×28 hit area that carries the hover and
/// press layers. `label` is what VoiceOver reads: the row's visible title.
/// The knob springs across with `k.motion.control` (none under Reduce Motion).
pub fn molly_switch(
    key: impl Into<String>,
    label: impl Into<String>,
    on: bool,
    k: &Kit,
    dark: bool,
    on_toggle: impl Fn(&mut Molly) + 'static,
) -> El {
    let key: String = key.into();
    let mc = theme::colors(dark);
    let track = switch_track(&key, on, k, &mc);
    row()
        .key(key)
        .role("switch")
        .label(streamer::plain(&label.into()))
        .checked(on)
        .focusable(true)
        .size(40.0, 28.0)
        .radius(theme::RADIUS_ROW)
        .center()
        .hover(mc.hover)
        .press(mc.press)
        .on_press(on_toggle)
        .child(track)
}

/// The pill alone, for a row that is the switch.
pub(crate) fn switch_track(key: &str, on: bool, k: &Kit, mc: &theme::MollyColors) -> El {
    el()
        .size(32.0, 18.0)
        .shrink_by(0.0)
        .radius(theme::RADIUS_FULL)
        .fill(if on { mc.switch_on } else { mc.switch_off })
        .motion(k.motion.control)
        .child(el()
            .key(format!("{key}-knob"))
            .size(14.0, 14.0)
            .radius(theme::RADIUS_FULL)
            .fill(if on { mc.switch_on_thumb } else { mc.switch_thumb })
            .absolute(if on { 16.0 } else { 2.0 }, 2.0))
}

/// How far a switch's track sits inside its 40pt hit area. Settings pull the switch out by it,
/// so every control on a page ends on one edge.
const SWITCH_SLACK: f32 = 4.0;

/// [`molly_switch`] at the end of a settings row.
pub(crate) fn toggle(key: impl Into<String>, label: impl Into<String>, on: bool, k: &Kit, dark: bool, on_toggle: impl Fn(&mut Molly) + 'static) -> El {
    molly_switch(key, label, on, k, dark, on_toggle).mr(-SWITCH_SLACK)
}

/// A row that is one button, name and all, and fills when it's pointed at. `end` says what it holds
/// now and carries one small mark for what a press does. The fill reaches past the words, which
/// stay on the page's edge.
fn press_row(key: impl Into<String>, title: impl Into<String>, help: impl Into<String>, end: El, k: &Kit, mc: &theme::MollyColors) -> El {
    let (title, help): (String, String) = (title.into(), help.into());
    let line = row().key(key.into()).role("button").label(streamer::plain(&title)).focusable(true).hover_group()
        .min_h(theme::SETTINGS_LINE).mx(-theme::GUTTER).px(theme::GUTTER).py(theme::GUTTER).gap(2.0 * theme::GUTTER).center_y()
        .radius(theme::RADIUS_ROW).hover(mc.hover).press(mc.press)
        .child(row_name(title, !help.is_empty(), k)).child(end);
    explained(described(line, &help), help)
}

/// A setting that's on or off: the whole row is its switch.
fn switch_row(key: &'static str, title: &'static str, help: impl Into<String>, on: bool, k: &Kit, dark: bool, on_toggle: impl Fn(&mut Molly) + 'static) -> El {
    let mc = theme::colors(dark);
    press_row(key, title, help, switch_track(key, on, k, &mc), k, &mc).role("switch").checked(on).on_press(on_toggle)
}

/// The end of a [`press_row`]: what it holds now, if that's worth saying, and its mark.
fn now(value: impl Into<String>, glyph: &'static rune::Icon, k: &Kit, mc: &theme::MollyColors) -> El {
    let value: String = value.into();
    row().gap(theme::GUTTER).center_y().shrink().min_w(0.0)
        .children((!value.is_empty()).then(|| text(value).font(k.ty.ui).color(mc.text_muted).truncate_middle().shrink().min_w(0.0)))
        .child(mark(glyph, mc))
}

fn mark(glyph: &'static rune::Icon, mc: &theme::MollyColors) -> El {
    icon(glyph, theme::ICON_DETAIL).color(mc.text_muted).shrink_by(0.0).a11y_hidden()
}

/// A plus, which becomes an arrow out of the window once its row is pointed at if that's where a
/// press goes.
fn adds(outside: bool, mc: &theme::MollyColors) -> El {
    if !outside { return mark(&icons::PLUS, mc); }
    el().size(theme::ICON_DETAIL, theme::ICON_DETAIL).shrink_by(0.0)
        .child(mark(&icons::PLUS, mc).absolute(0.0, 0.0).group_opacity(1.0, 0.0))
        .child(mark(&icons::EXTERNAL, mc).absolute(0.0, 0.0).group_opacity(0.0, 1.0))
}

/// The end of a [`press_row`] whose name doesn't say what a press does: its mark, then the word for
/// it once the pointer or the keyboard is on the row.
fn does(word: &'static str, glyph: &'static rune::Icon, k: &Kit, mc: &theme::MollyColors) -> El {
    row().gap(theme::GUTTER).center_y().shrink_by(0.0)
        .child(text(word).font(k.ty.ui).color(mc.text_muted).group_opacity(0.0, 1.0).a11y_hidden())
        .child(mark(glyph, mc))
}

/// The key of the row that opens `page`, which takes the focus back when that page closes.
pub fn link_key(page: SettingsSection) -> &'static str {
    match page {
        SettingsSection::Models => "settings-open-models",
        SettingsSection::Mcp => "settings-open-mcp",
        SettingsSection::Worktrees => "settings-open-worktrees",
        SettingsSection::Archived => "settings-open-archived",
        SettingsSection::BringIn => "settings-open-bring-in",
        _ => "settings-back",
    }
}

/// A list too long for the page it belongs to: its name, what it holds now, and the way there.
fn link_row(page: SettingsSection, title: &'static str, holds: impl Into<String>, k: &Kit, dark: bool) -> El {
    let mc = theme::colors(dark);
    let holds: String = holds.into();
    let said = if holds.is_empty() { title.to_owned() } else { format!("{title}: {holds}") };
    press_row(link_key(page), title, "", now(holds, &icons::CHEVRON_RIGHT, k, &mc), k, &mc)
        .label(streamer::plain(&said)).on_press(move |s: &mut Molly| s.open_settings(page))
}

/// How many a list holds, as its row says it. An empty one says nothing.
fn count(n: usize) -> String {
    if n == 0 { String::new() } else { n.to_string() }
}

/// A 28pt icon button at the end of a row, named by its tooltip.
fn icon_action(key: String, glyph: &'static rune::Icon, label: String, tip: &'static str, ink: rune::Color, mc: &theme::MollyColors,
    on_press: impl Fn(&mut Molly) + 'static) -> El {
    icon_shell(key, label, tip, mc, on_press).child(icon(glyph, theme::ICON_ROW).color(ink))
}

/// `icon_action` without its icon, for a caller with one that moves.
fn icon_shell(key: String, label: String, tip: &'static str, mc: &theme::MollyColors, on_press: impl Fn(&mut Molly) + 'static) -> El {
    row().key(key).role("button").label(streamer::plain(&label)).help(tip).focusable(true)
        .size(28.0, 28.0).center().radius(theme::RADIUS_ROW)
        .hover(mc.hover).press(mc.press).on_press(on_press)
}

/// An action every row of a list repeats, out of sight until the row is pointed at
/// ([`when_pointed`]), so a long list isn't a column of buttons. The words end on the rows' edge.
pub fn row_action(key: impl Into<String>, label: &'static str, k: &Kit, mc: &theme::MollyColors, on_press: impl Fn(&mut Molly) + 'static) -> El {
    when_pointed(crate::overlays::dialogs::quiet_labeled(key, label, k, mc, on_press), mc).px(theme::GUTTER).mr(-theme::GUTTER)
}

/// [`row_action`] that stays in sight: what a row offers right after something was done to it, or
/// the one thing a short list is there for.
pub fn in_sight(key: impl Into<String>, label: &'static str, k: &Kit, mc: &theme::MollyColors, on_press: impl Fn(&mut Molly) + 'static) -> El {
    crate::overlays::dialogs::quiet_labeled(key, label, k, mc, on_press).fill(mc.transparent).px(theme::GUTTER).mr(-theme::GUTTER)
}

/// The row of something that was just removed or put back, in its old place
/// ([`crate::state::JustNow`]). What was pressed becomes the word for what it did, so the second
/// press of a double press lands on that and not on `next`.
pub fn just_done(title: &str, done: &'static str, next: Option<El>, k: &Kit, mc: &theme::MollyColors) -> El {
    list_row().gap(theme::GUTTER)
        // As in the row it was, where an address someone uncovered stays so.
        .child(streamer::words("settings", title, k.ty.ui, mc.text_muted).grow(1.0).min_w(0.0))
        .children(next)
        .child(done_word(done, k, mc))
}

/// The word for what a press did, in the place of the button pressed.
fn done_word(done: &'static str, k: &Kit, mc: &theme::MollyColors) -> El {
    row().min_w(DONE_W).shrink_by(0.0).justify_end().child(text(done).font(k.ty.ui).color(mc.text_muted))
}

/// The room of the widest button that [`done_word`] answers, "Restore chat".
const DONE_W: f32 = 12.0 * theme::GUTTER;

/// What a row can do, out of sight until the pointer or the keyboard is on the row, which is a
/// `hover_group`. It keeps its room, so nothing moves.
pub fn when_pointed(action: El, mc: &theme::MollyColors) -> El { action.fill(mc.transparent).group_opacity(0.0, 1.0) }

/// A row that opens and closes what sits under it.
fn disclosure_row(key: impl Into<String>, title: impl Into<String>, open: bool, k: &Kit, mc: &theme::MollyColors, on_press: impl Fn(&mut Molly) + 'static) -> El {
    press_row(key, title, "", crate::shell::disclosure(open, k, mc.text_muted), k, mc).expanded(open).on_press(on_press)
}

/// A row's name. With `hint`, a help mark shows beside it while the pointer or the keyboard is
/// on the row, to say its tooltip has more.
fn row_name(title: impl Into<String>, hint: bool, k: &Kit) -> El {
    let title: String = title.into();
    row().grow(1.0).shrink().min_w(0.0).gap(6.0).center_y()
        .child(if crate::streamer::hides(&title) { crate::streamer::words("settings", &title, k.ty.ui, k.c.text_base) } else { text(title).font(k.ty.ui).color(k.c.text_base).wrap().shrink().min_w(0.0) })
        .children(hint.then(|| icon(&icons::HELP_CIRCLE, theme::ICON_DETAIL).color(k.c.text_muted).group_opacity(0.0, 1.0).a11y_hidden()))
}

/// A row's name over a fact about it that changes (an address, a state), in a list where every
/// row has one. What a setting does goes in its tooltip instead ([`setting_row`]).
pub fn row_text(title: impl Into<String>, detail: impl Into<String>, k: &Kit) -> El {
    let c = &k.c;
    let detail: String = detail.into();
    let mut t = col()
        .grow(1.0)
        .shrink()
        .min_w(0.0)
        .gap(theme::ITEM_GAP)
        .child(text(title.into()).font(k.ty.ui).color(c.text_base).wrap());
    if !detail.is_empty() {
        // It may be a path, which has no spaces to break at.
        t = t.child(text(detail).font(k.ty.small).color(c.text_muted).wrap_anywhere());
    }
    t
}

/// Says what a row's name can't: a tooltip for the pointer, a description for VoiceOver.
fn explained(line: El, help: String) -> El {
    if help.is_empty() { line } else { line.hover_group().help(breakable(&streamer::plain(&help))) }
}

/// A tooltip only wraps between words, so a long path would run out of a narrow window: it gets
/// places to break that don't show.
fn breakable(help: &str) -> String {
    let mut out = String::with_capacity(help.len());
    let mut run = 0;
    for c in help.chars() {
        run = if c.is_whitespace() { 0 } else { run + 1 };
        if run > 40 { out.push('\u{200B}'); run = 1; }
        out.push(c);
    }
    out
}

fn described(control: El, help: &str) -> El {
    if help.is_empty() { control } else { control.description(streamer::plain(&help)) }
}

/// A setting on one line: its name, then its control. `help` is for what the name can't say.
pub fn setting_row(
    title: impl Into<String>,
    help: impl Into<String>,
    control: El,
    k: &Kit,
) -> El {
    let help: String = help.into();
    let line = list_row().flex_wrap().gap(theme::GUTTER)
        .child(row_name(title, !help.is_empty(), k).w(28.0 * theme::GUTTER))
        .child(described(control, &help));
    explained(line, help)
}

/// A setting whose control is too wide to sit beside its name, so it goes under it.
pub fn stacked_row(
    title: impl Into<String>,
    help: impl Into<String>,
    control: El,
    k: &Kit,
) -> El {
    let help: String = help.into();
    let line = col().w_full().py(theme::GUTTER).gap(theme::GUTTER)
        .child(row().w_full().child(row_name(title, !help.is_empty(), k)))
        .child(described(control, &help));
    explained(line, help)
}

/// A row that also shows a changing fact under its name ([`row_text`]).
pub fn detail_row(
    title: impl Into<String>,
    detail: impl Into<String>,
    control: El,
    k: &Kit,
) -> El {
    list_row().flex_wrap().gap(theme::GUTTER)
        .child(row_text(title, detail, k).w(28.0 * theme::GUTTER))
        .child(control)
}

/// An empty row frame in a settings list, for rows with their own text side. Rows are told apart by
/// their even height and the one edge their controls end on, not by lines.
pub fn list_row() -> El {
    row().w_full().min_h(theme::SETTINGS_LINE).py(theme::GUTTER).gap(theme::SETTINGS_PAD).center_y()
}

pub fn group_title(label: &'static str, k: &Kit) -> El {
    text(label).role("heading").level(2).font(k.ty.ui_medium).color(k.c.text_base)
}

/// A section of a page: its rows, under a title when the page needs one. Space sets it apart from
/// the next ([`SECTION_GAP`]), so nothing here has a line or a box around it.
pub fn setting_group(label: &'static str, rows: Vec<El>, k: &Kit) -> El {
    col().w_full().px(theme::SETTINGS_PAD)
        .children((!label.is_empty()).then(|| group_title(label, k).py(theme::GUTTER / 2.0)))
        // In a column of their own, so a title that comes with the first row doesn't move the rest.
        .child(col().w_full().children(rows))
}

/// A search field in Settings: Esc empties it, and with nothing in it goes back, as it does on the
/// rest of the page.
pub(crate) fn esc_clears(field: El, query: fn(&mut Molly) -> &mut rune::TextEdit) -> El {
    field.on_key_preview(move |s: &mut Molly, ev, tx| {
        if ev.key != rune::Key::Escape || tx.key_repeat() || s.overlay.is_some() { return false; }
        if query(s).text.is_empty() { s.leave_settings_page() } else { query(s).clear() }
        true
    })
}

/// What a page keeps in its header: a list's search, or the actions that add to it.
fn tools(s: &Molly, section: SettingsSection, k: &Kit, mc: &theme::MollyColors) -> Option<El> {
    match section {
        SettingsSection::Mcp => mcp::actions(s, k, mc),
        SettingsSection::BringIn => crate::bring_in::view::actions(s, k, mc),
        other => sections::search(s, other, k),
    }
}

/// Between one section and the next: more than twice what lies between two rows, so it needs no line.
const SECTION_GAP: f32 = 4.0 * theme::GUTTER;

/// The pane width that fits a page's tools beside its title; under it they lead the page.
const TOOLS_IN_HEADER_W: f32 = 60.0 * theme::GUTTER;
/// The same for its actions, which are shorter than a search, and too heavy as wide as the page.
const ACTIONS_IN_HEADER_W: f32 = 54.0 * theme::GUTTER;

pub fn build(s: &Molly, section: SettingsSection, k: &Kit, dark: bool, width: f32) -> El {
    if let Some(t) = s.archived_chat_read() { return archived::read(s, t, k, dark, width); }
    let c = &k.c;
    let inner = width.min(theme::SETTINGS_W) - 2.0 * theme::SETTINGS_GAP;

    let sections: Vec<El> = match section {
        SettingsSection::General => general::build(s, k, dark, inner),
        SettingsSection::Providers => providers::build(s, k, dark, inner),
        SettingsSection::Appearance => appearance::build(s, k, dark, inner),
        SettingsSection::Mcp => mcp::build(s, k, dark),
        SettingsSection::Chats => chats::build(s, k, dark),
        SettingsSection::BringIn => crate::bring_in::view::build(s, k, dark, inner),
        other => sections::build(s, other, k, dark, inner),
    };

    let mc = theme::colors(dark);
    let from = s.settings_back();
    let whither = match from { Some(SettingsSection::Providers) => "Back to Agents", Some(_) => "Back to Chats", None => "Back to app" };
    let back = crate::shell::header_icon_btn("settings-back", &icons::ARROW_LEFT, whither, false, k, &mc, Molly::leave_settings_page);
    let back = if from.is_none() { back.help_keys(s.settings.keys.caps("⌘,")) } else { back };
    let tools = tools(s, section, k, &mc);
    let room = width - crate::shell::header_inset(s);
    let beside_title = room >= TOOLS_IN_HEADER_W;
    let acts = matches!(section, SettingsSection::Mcp | SettingsSection::BringIn);
    let (lead, trailing) = match tools {
        Some(tools) if beside_title || acts && room >= ACTIONS_IN_HEADER_W => (None, tools),
        Some(tools) => (Some(row().w_full().px(theme::SETTINGS_PAD).child(if acts { tools } else { tools.w_full() })), row().key("settings-no-tools")),
        None => (None, row().key("settings-no-tools")),
    };
    // The sidebar says Settings while it's open; with it closed the header does, where that fits.
    // A page that opens from another says which.
    let sidebar = s.sidebar_visible() && !s.sidebar_drawer();
    let place = [(!sidebar).then_some("Settings"), (section.home() != section).then(|| section.home().label())].into_iter().flatten()
        .filter(|_| beside_title).map(|name| row().gap(theme::GUTTER).center_y()
            .child(text(name).font(k.ty.ui).color(mc.text_muted))
            .child(icon(&icons::CHEVRON_RIGHT, theme::ICON_DETAIL).color(mc.text_quiet).a11y_hidden()));
    let header = crate::shell::pane_header("settings-header", crate::shell::header_inset(s), k,
        row().center_y().gap(theme::GUTTER).child(back).children(place)
            .child(one_line(section.label()).role("heading").font(k.ty.ui_medium).color(mc.text).shrink().min_w(0.0)), trailing);

    // Let the body fill short pages, retaining its intrinsic minimum and bottom inset on long ones.
    let scroll = col()
        .key(format!("settings-scroll-{}", section.label()))
        .w_full()
        .max_w(theme::SETTINGS_W)
        .grow(1.0)
        .min_h(0.0)
        .scroll_margin(theme::SETTINGS_PAD)
        .child(col().key("settings-body").w_full().grow(1.0).gap(SECTION_GAP)
            .py(theme::SETTINGS_PAD).px(theme::SETTINGS_GAP)
            .children(crate::pages::storage_line::card(s, k, &mc)).children(lead).children(sections))
        .scroll(ScrollSpec::default());

    col().key(format!("settings-page-{}", section.label().to_ascii_lowercase()))
        .w_full().h_full().items_center().fill(c.bg_base).child(header).child(scroll)
}
