//! Settings layout and shared controls.

mod appearance;
pub(crate) mod archived;
mod chats;
mod choice;
mod general;
mod mcp;
#[cfg(test)]
mod place_tests;
mod providers;
mod sections;

pub use choice::{Choice, menu as choice_menu};
pub use general::SETUP_KEY;
pub(crate) use sections::beside_archived;

use crate::streamer::{self, one_line, text};
use rune::{El, ScrollSpec, col, el, icon, row};
use rune_kit::Kit;

use crate::state::{Molly, Overlay, SettingsSection};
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
        (
            Appearance,
            "changed-lines",
            "Changed lines",
            "color blind colour blindness diff green red blue orange accessibility",
        ),
        (Appearance, "chats-wrap", "Wrap long lines in Changes", "diff word wrapping"),
        (Appearance, ADD_THEME, "Add a theme", "vs code open vsx colors colours install"),
        (
            Chats,
            "when-agents-ask",
            "When agents ask",
            "permissions approvals approve allow access asks first never commands edits",
        ),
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
    let shown = [
        ("glass", crate::glass::available()),
        ("appearance-glass-opacity", crate::glass::available() && s.settings.glass),
        ("advanced-reveal-storage", s.storage_location().is_some()),
        ("advanced-open-licences", s.notices.is_some()),
        (crate::updates::CHECK_KEY, s.update.is_none()),
    ];
    ROWS.iter().copied().filter(move |(_, key, _, _)| shown.iter().all(|(k, on)| k != key || *on))
}

/// The row on Appearance that opens the search for more themes.
const ADD_THEME: &str = "add-theme";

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
    el().size(32.0, 18.0)
        .shrink_by(0.0)
        .radius(theme::RADIUS_FULL)
        .fill(if on { mc.switch_on } else { mc.switch_off })
        .motion(k.motion.control)
        .child(
            el().key(format!("{key}-knob"))
                .size(14.0, 14.0)
                .radius(theme::RADIUS_FULL)
                .fill(if on { mc.switch_on_thumb } else { mc.switch_thumb })
                .absolute(if on { 16.0 } else { 2.0 }, 2.0),
        )
}

/// How far a switch's track sits inside its 40pt hit area. Settings pull the switch out by it,
/// so every control on a page ends on one edge.
const SWITCH_SLACK: f32 = 4.0;

/// [`molly_switch`] at the end of a settings row.
pub(crate) fn toggle(
    key: impl Into<String>,
    label: impl Into<String>,
    on: bool,
    k: &Kit,
    dark: bool,
    on_toggle: impl Fn(&mut Molly) + 'static,
) -> El {
    molly_switch(key, label, on, k, dark, on_toggle).mr(-SWITCH_SLACK)
}

/// A row that is one button, name and all, and fills when it's pointed at. `end` says what it holds
/// now and what a press does. The fill reaches past the words to the card's inner edge
/// ([`ROW_INSET`]), so the words of every row start on one line.
fn press_row(
    key: impl Into<String>,
    title: impl Into<String>,
    about: impl Into<String>,
    end: El,
    k: &Kit,
    mc: &theme::MollyColors,
) -> El {
    press_row_with(key, title, about, |words| words, end, k, mc)
}

/// [`press_row`], with `room` to say how its words take theirs.
fn press_row_with(
    key: impl Into<String>,
    title: impl Into<String>,
    about: impl Into<String>,
    room: impl FnOnce(El) -> El,
    end: El,
    k: &Kit,
    mc: &theme::MollyColors,
) -> El {
    let (title, about): (String, String) = (title.into(), about.into());
    let line = row()
        .key(key.into())
        .role("button")
        .label(streamer::plain(&title))
        .focusable(true)
        .hover_group()
        .min_h(row_height(&about))
        .mx(-ROW_INSET)
        .px(ROW_INSET)
        .py(theme::GUTTER)
        .gap(theme::SETTINGS_PAD)
        .center_y()
        .radius(theme::RADIUS_ROW)
        .hover(mc.hover)
        .press(mc.press);
    described(line, &about).child(room(row_text(title, about, k))).child(end)
}

/// A [`press_row`] that opens a menu, with `value` as the one in use. With large text in a small
/// window the value goes under the words, as in a [`setting_row`], so they aren't squeezed.
fn picks_row(
    key: &'static str,
    title: &'static str,
    about: impl Into<String>,
    value: &'static str,
    menu: Overlay,
    s: &Molly,
    k: &Kit,
    mc: &theme::MollyColors,
) -> El {
    let words = |words: El| words.min_w(WORDS_W);
    press_row_with(key, title, about, words, picks(key, value, k, mc), k, mc)
        .flex_wrap()
        .gaps(theme::GUTTER, theme::SETTINGS_PAD)
        .label(format!("{title}: {value}"))
        .expanded(s.overlay == Some(menu))
        .on_press(move |s: &mut Molly| s.toggle_overlay(menu))
}

/// A setting that's on or off: the whole row is its switch.
fn switch_row(
    key: &'static str,
    title: &'static str,
    about: impl Into<String>,
    on: bool,
    k: &Kit,
    dark: bool,
    on_toggle: impl Fn(&mut Molly) + 'static,
) -> El {
    let mc = theme::colors(dark);
    press_row(key, title, about, switch_track(key, on, k, &mc), k, &mc).role("switch").checked(on).on_press(on_toggle)
}

/// The end of a [`press_row`] that opens a page or a dialog: what it holds now, if that's worth
/// saying, and its mark.
fn now(value: impl Into<String>, glyph: &'static rune::Icon, k: &Kit, mc: &theme::MollyColors) -> El {
    let value: String = value.into();
    row()
        .gap(theme::GUTTER)
        .center_y()
        .shrink()
        .min_w(0.0)
        .children(
            (!value.is_empty())
                .then(|| text(value).font(k.ty.ui).color(mc.text_muted).truncate_middle().shrink().min_w(0.0)),
        )
        .child(mark(glyph, mc))
}

/// What the menu of the setting `key` hangs from.
pub(crate) fn menu_anchor(key: &str) -> String {
    format!("{key}-now")
}

/// The end of a [`press_row`] that opens a menu: the value in use, in a field that looks like the
/// menu it is, so it can't be taken for a switch or a way to another page.
fn picks(key: &str, value: impl Into<String>, k: &Kit, mc: &theme::MollyColors) -> El {
    row()
        .key(menu_anchor(key))
        .h(28.0)
        .pl(12.0)
        .pr(theme::GUTTER)
        .gap(theme::GUTTER)
        .center_y()
        .shrink_by(0.0)
        .radius(theme::RADIUS_ROW)
        .fill(mc.hover)
        .child(text(value.into()).font(k.ty.ui).color(mc.text))
        .child(mark(&icons::CHEVRON_DOWN, mc))
}

fn mark(glyph: &'static rune::Icon, mc: &theme::MollyColors) -> El {
    icon(glyph, theme::ICON_DETAIL).color(mc.text_muted).shrink_by(0.0).a11y_hidden()
}

/// The end of a [`press_row`] whose name doesn't say what a press does: the word for it, and its mark.
fn does(word: &'static str, glyph: &'static rune::Icon, k: &Kit, mc: &theme::MollyColors) -> El {
    row()
        .gap(theme::GUTTER)
        .center_y()
        .shrink_by(0.0)
        .child(text(word).font(k.ty.ui).color(mc.text_muted).a11y_hidden())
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
fn link_row(
    page: SettingsSection,
    title: &'static str,
    about: &'static str,
    holds: impl Into<String>,
    k: &Kit,
    dark: bool,
) -> El {
    let mc = theme::colors(dark);
    let holds: String = holds.into();
    let said = if holds.is_empty() { title.to_owned() } else { format!("{title}: {holds}") };
    press_row(link_key(page), title, about, now(holds, &icons::CHEVRON_RIGHT, k, &mc), k, &mc)
        .label(streamer::plain(&said))
        .on_press(move |s: &mut Molly| s.open_settings(page))
}

/// How many a list holds, as its row says it. An empty one says nothing.
fn count(n: usize) -> String {
    if n == 0 { String::new() } else { n.to_string() }
}

/// A 28pt icon button at the end of a row, named by its tooltip.
fn icon_action(
    key: String,
    glyph: &'static rune::Icon,
    label: String,
    tip: &'static str,
    ink: rune::Color,
    mc: &theme::MollyColors,
    on_press: impl Fn(&mut Molly) + 'static,
) -> El {
    icon_shell(key, label, tip, mc, on_press).child(icon(glyph, theme::ICON_ROW).color(ink))
}

/// `icon_action` without its icon, for a caller with one that moves.
fn icon_shell(
    key: String,
    label: String,
    tip: &'static str,
    mc: &theme::MollyColors,
    on_press: impl Fn(&mut Molly) + 'static,
) -> El {
    row()
        .key(key)
        .role("button")
        .label(streamer::plain(&label))
        .help(tip)
        .focusable(true)
        .size(28.0, 28.0)
        .center()
        .radius(theme::RADIUS_ROW)
        .hover(mc.hover)
        .press(mc.press)
        .on_press(on_press)
}

/// An action at the end of a row: a button with its word, always in sight.
pub fn row_action(
    key: impl Into<String>,
    label: &'static str,
    k: &Kit,
    mc: &theme::MollyColors,
    on_press: impl Fn(&mut Molly) + 'static,
) -> El {
    crate::overlays::dialogs::quiet_labeled(key, label, k, mc, on_press).shrink_by(0.0)
}

/// The row of something that was just removed or put back, in its old place
/// ([`crate::state::JustNow`]). What was pressed becomes the word for what it did, so the second
/// press of a double press lands on that and not on `next`.
pub fn just_done(title: &str, done: &'static str, next: Option<El>, k: &Kit, mc: &theme::MollyColors) -> El {
    list_row()
        .flex_wrap()
        .justify_end()
        .gap(theme::GUTTER)
        // As in the row it was, where an address someone uncovered stays so.
        .child(streamer::words("settings", title, k.ty.ui, mc.text_muted).grow(1.0).min_w(WORDS_W))
        // At the end also when they're under a long name, where the button pressed was. Without a key of
        // their own they'd slide there from that button, under a second press.
        .child(
            row()
                .key("just-done")
                .gap(theme::GUTTER)
                .center_y()
                .shrink()
                .min_w(0.0)
                .children(next)
                .child(done_word(done, k, mc)),
        )
}

/// The word for what a press did, in the place of the button pressed.
fn done_word(done: &'static str, k: &Kit, mc: &theme::MollyColors) -> El {
    row().w(DONE_W).shrink().min_w(0.0).justify_end().child(text(done).font(k.ty.ui).color(mc.text_muted))
}

/// The room of the widest button that [`done_word`] answers, "Restore chat".
const DONE_W: f32 = 12.0 * theme::GUTTER;

/// A row's name, over what it does or a fact about it.
pub fn row_text(title: impl Into<String>, about: impl Into<String>, k: &Kit) -> El {
    let (title, about): (String, String) = (title.into(), about.into());
    let name = if streamer::hides(&title) {
        streamer::words("settings", &title, k.ty.ui, k.c.text_base)
    } else {
        text(title).font(k.ty.ui).color(k.c.text_base).wrap()
    };
    col()
        .grow(1.0)
        .shrink()
        .min_w(0.0)
        .gap(theme::ITEM_GAP)
        .child(name)
        // It may be a path, which has no spaces to break at.
        .children((!about.is_empty()).then(|| text(about).font(k.ty.small).color(k.c.text_muted).wrap_anywhere()))
}

/// Every row with a second line has one height, and every row without one another.
fn row_height(about: &str) -> f32 {
    if about.is_empty() { theme::SETTINGS_LINE } else { theme::SETTINGS_ROW }
}

/// Says to a screen reader what the row's second line says.
fn described(control: El, about: &str) -> El {
    if about.is_empty() { control } else { control.description(streamer::plain(about)) }
}

/// The narrowest a row's words get before its control goes under them.
const WORDS_W: f32 = 22.0 * theme::GUTTER;

/// A setting: its name, what it does, then its control.
pub fn setting_row(title: impl Into<String>, about: impl Into<String>, control: El, k: &Kit) -> El {
    let about: String = about.into();
    list_row()
        .min_h(row_height(&about))
        .flex_wrap()
        .gap(theme::GUTTER)
        .child(row_text(title, about.clone(), k).min_w(WORDS_W))
        .child(described(control, &about))
}

/// A setting whose control is too wide to sit beside its name, so it goes under it.
pub fn stacked_row(title: impl Into<String>, about: impl Into<String>, control: El, k: &Kit) -> El {
    let about: String = about.into();
    col()
        .w_full()
        .py(theme::GUTTER)
        .gap(theme::GUTTER)
        .child(row().w_full().child(row_text(title, about.clone(), k)))
        .child(described(control, &about))
}

/// An empty row frame in a settings list, for rows with their own text side.
pub fn list_row() -> El {
    row().w_full().min_h(theme::SETTINGS_LINE).py(theme::GUTTER).gap(theme::SETTINGS_PAD).center_y()
}

/// How far a row's fill reaches past its words, and what's left from there to the card's edge. The
/// two make [`theme::SETTINGS_PAD`], so words in a card start where the title over it does.
const ROW_INSET: f32 = 12.0;
const CARD_INSET: f32 = theme::SETTINGS_PAD - ROW_INSET;

/// A section of a page: its title, then a card with its rows and a line between each two.
pub fn setting_group(title: &str, rows: Vec<El>, k: &Kit) -> El {
    section(title, "", rows, k)
}

/// [`setting_group`] with a sentence under its title, for what is true of every row in it.
pub fn section(title: &str, about: &str, rows: Vec<El>, k: &Kit) -> El {
    let head = (!title.is_empty()).then(|| {
        col()
            .w_full()
            .px(theme::SETTINGS_PAD)
            .gap(theme::ITEM_GAP)
            .child(text(title.to_owned()).role("heading").level(2).font(k.ty.ui_medium).color(k.c.text_base))
            .children((!about.is_empty()).then(|| text(about.to_owned()).font(k.ty.small).color(k.c.text_muted).wrap()))
    });
    col().w_full().gap(theme::GUTTER).children(head).child(card(lined(rows, k), k))
}

/// The card itself: its corners are a row's and the space round the row.
fn card(body: El, k: &Kit) -> El {
    let mc = theme::colors(k.dark);
    col()
        .w_full()
        .px(theme::SETTINGS_PAD)
        .py(CARD_INSET)
        .radius(theme::RADIUS_ROW + CARD_INSET)
        .fill(mc.card_panel)
        .border(1.0, mc.card_edge)
        .child(body)
}

/// Rows with a hairline between each two.
fn lined(rows: Vec<El>, k: &Kit) -> El {
    let edge = theme::colors(k.dark).card_edge;
    let mut list = col().w_full();
    for (i, line) in rows.into_iter().enumerate() {
        if i > 0 {
            list = list.child(rune::el().w_full().h(1.0).my(theme::ITEM_GAP).fill(edge).a11y_hidden());
        }
        list = list.child(line);
    }
    list
}

/// A search field in Settings: Esc empties it, and with nothing in it goes back, as it does on the
/// rest of the page.
pub(crate) fn esc_clears(field: El, query: fn(&mut Molly) -> &mut rune::TextEdit) -> El {
    field.on_key_preview(move |s: &mut Molly, ev, tx| {
        if ev.key != rune::Key::Escape || tx.key_repeat() || s.overlay.is_some() {
            return false;
        }
        if query(s).text.is_empty() {
            s.leave_settings_page()
        } else {
            query(s).clear()
        }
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

/// Between one section and the next: more than twice what lies between a title and its card.
const SECTION_GAP: f32 = 4.0 * theme::GUTTER;

/// The pane width that fits a page's tools beside its title; under it they lead the page.
const TOOLS_IN_HEADER_W: f32 = 60.0 * theme::GUTTER;
/// The same for its actions, which are shorter than a search, and too heavy as wide as the page.
const ACTIONS_IN_HEADER_W: f32 = 54.0 * theme::GUTTER;

pub fn build(s: &Molly, section: SettingsSection, k: &Kit, dark: bool, width: f32) -> El {
    if let Some(t) = s.archived_chat_read() {
        return archived::read(s, t, k, dark, width);
    }
    let c = &k.c;
    let inner = width.min(theme::SETTINGS_W) - 2.0 * theme::SETTINGS_GAP;

    let sections: Vec<El> = match section {
        SettingsSection::General => general::build(s, k, dark, inner),
        SettingsSection::Providers => providers::build(s, k, dark, inner),
        SettingsSection::Appearance => appearance::build(s, k, dark, inner),
        SettingsSection::Mcp => mcp::build(s, k, dark),
        SettingsSection::Chats => chats::build(s, k, dark),
        SettingsSection::BringIn => crate::bring_in::view::build(s, k, dark, inner),
        other => sections::build(s, other, k, dark),
    };

    let mc = theme::colors(dark);
    let from = s.settings_back();
    let whither = match from {
        Some(SettingsSection::Providers) => "Back to Agents",
        Some(_) => "Back to Chats",
        None => "Back to app",
    };
    let back = crate::shell::header_icon_btn(
        "settings-back",
        &icons::ARROW_LEFT,
        whither,
        false,
        k,
        &mc,
        Molly::leave_settings_page,
    );
    let back = if from.is_none() { back.help_keys(s.settings.keys.caps("⌘,")) } else { back };
    let tools = tools(s, section, k, &mc);
    let room = width - crate::shell::header_inset(s);
    let beside_title = room >= TOOLS_IN_HEADER_W;
    let acts = matches!(section, SettingsSection::Mcp | SettingsSection::BringIn);
    let (lead, trailing) = match tools {
        Some(tools) if beside_title || acts && room >= ACTIONS_IN_HEADER_W => (None, tools),
        Some(tools) => (
            Some(row().w_full().px(theme::SETTINGS_PAD).child(if acts { tools } else { tools.w_full() })),
            row().key("settings-no-tools"),
        ),
        None => (None, row().key("settings-no-tools")),
    };
    // The sidebar says Settings while it's open; with it closed the header does, where that fits.
    // A page that opens from another says which.
    let sidebar = s.sidebar_visible() && !s.sidebar_drawer();
    let place = [(!sidebar).then_some("Settings"), (section.home() != section).then(|| section.home().label())]
        .into_iter()
        .flatten()
        .filter(|_| beside_title)
        .map(|name| {
            row()
                .gap(theme::GUTTER)
                .center_y()
                .child(text(name).font(k.ty.ui).color(mc.text_muted))
                .child(icon(&icons::CHEVRON_RIGHT, theme::ICON_DETAIL).color(mc.text_quiet).a11y_hidden())
        });
    let header =
        crate::shell::pane_header(
            "settings-header",
            crate::shell::header_inset(s),
            k,
            row().center_y().gap(theme::GUTTER).child(back).children(place).child(
                one_line(section.label()).role("heading").font(k.ty.ui_medium).color(mc.text).shrink().min_w(0.0),
            ),
            trailing,
        );

    // Let the body fill short pages, retaining its intrinsic minimum and bottom inset on long ones.
    let scroll = col()
        .key(format!("settings-scroll-{}", section.label()))
        .w_full()
        .max_w(theme::SETTINGS_W)
        .grow(1.0)
        .min_h(0.0)
        .scroll_margin(theme::SETTINGS_PAD)
        .child(
            col()
                .key("settings-body")
                .w_full()
                .grow(1.0)
                .gap(SECTION_GAP)
                .py(theme::SETTINGS_PAD)
                .px(theme::SETTINGS_GAP)
                .children(crate::pages::storage_line::card(s, k, &mc))
                .children(lead)
                .children(sections),
        )
        .scroll(ScrollSpec::default());

    col()
        .key(format!("settings-page-{}", section.label().to_ascii_lowercase()))
        .w_full()
        .h_full()
        .items_center()
        .fill(c.bg_base)
        .child(header)
        .child(scroll)
}
