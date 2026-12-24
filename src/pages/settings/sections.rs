//! Remaining Settings sections: Shortcuts, Models, Worktrees (`worktrees.rs`), and Archived (live
//! restore/delete); and what General says about Molly itself.

use rune::{El, icon, row};
use crate::streamer::{self, one_line, text};
use rune_kit::{Kit, TextInput};

use crate::overlays::dialogs::{quiet_labeled, quiet_shell};
use crate::pages::empty::empty;
use crate::pages::settings::{does, icon_action, icon_shell, in_sight, just_done, list_row, press_row, row_action, setting_group, setting_row, switch_row};
use crate::state::{JustNow, Molly, SettingsSection};
use crate::{icons, theme, updates};

/// Keeps the update button's width while its words change.
const CHECK_W: f32 = 17.0 * theme::GUTTER;

fn filter_field(
    key: &'static str,
    label: &'static str,
    value: &rune::TextEdit,
    edit: fn(&mut Molly) -> &mut rune::TextEdit,
    k: &Kit,
) -> El {
    let mut search = TextInput::new(value)
        .label(label)
        .leading_icon(&icons::SEARCH)
        .leading_icon_size(14.0)
        .height(28.0)
        .width(None)
        .placeholder(label)
        .on_edit(edit);
    if !value.text.is_empty() {
        search = search.trailing(crate::shell::clear_field(key, "Clear search", k, move |s, _| edit(s).clear()));
    }
    super::esc_clears(search.build(k).key(key), edit)
}

/// The most models an agent can have and still show them without being asked.
const SHORT_LIST: usize = 12;

/// Where a model's name starts in its row: under its agent's name, past the mark.
const MODEL_INSET: f32 = theme::GUTTER + theme::ICON_TOOL + 12.0;

/// The search a page's header holds, where there's a list to search.
pub(super) fn search(s: &Molly, section: SettingsSection, k: &Kit) -> Option<El> {
    let field = match section {
        SettingsSection::Shortcuts => filter_field("settings-shortcuts-search", "Search shortcuts",
            &s.settings_shortcuts_query, |s| &mut s.settings_shortcuts_query, k),
        SettingsSection::Models if s.picker_models().iter().any(|m| !m.auto) => filter_field("settings-models-search", "Search models",
            &s.settings_models_query, |s| &mut s.settings_models_query, k),
        SettingsSection::Archived if s.threads.iter().any(|t| t.archived) => filter_field("settings-archive-search", "Search archived chats",
            &s.settings_archive_query, |s| &mut s.settings_archive_query, k),
        _ => return None,
    };
    Some(field.w(28.0 * theme::GUTTER))
}

/// Settings › Shortcuts: the shortcuts table's groups that match the search.
fn shortcut_groups(s: &Molly, k: &Kit, dark: bool) -> Vec<El> {
    use crate::shortcuts::{GROUPS, matching};
    let keymap = &s.settings.keys;
    let mc = theme::colors(dark);
    let mut groups = Vec::new();
    let found = matching(&s.settings_shortcuts_query.text, keymap);
    if found.is_empty() {
        let clear = quiet_labeled("settings-shortcuts-clear", "Show all shortcuts", k, &mc, |s: &mut Molly| {
            s.settings_shortcuts_query.clear();
            s.pending_focus = Some("settings-shortcuts-search");
        });
        groups.push(empty("No matching shortcuts", None, Some(clear), k));
    }
    if !found.is_empty() {
        let about = text("Press a shortcut’s keys to change them.").font(k.ty.ui).color(mc.text_muted).wrap().grow(1.0).shrink().min_w(0.0);
        groups.push(row().w_full().min_h(28.0).px(theme::SETTINGS_PAD).gap(theme::GUTTER).center_y().child(about)
            .children((!keymap.is_empty()).then(|| quiet_labeled("shortcuts-reset", "Reset all", k, &mc, Molly::reset_all_keys).label("Reset all shortcuts")))
            // "Reset" beside it, with nothing left to reset, would look like a second thing to press.
            .children(s.keys_before_reset().is_some().then(|| in_sight("shortcuts-undo", "Undo", k, &mc, Molly::undo_reset_keys).label("Undo resetting all shortcuts"))));
    }
    for group in GROUPS {
        let rows: Vec<El> = found
            .iter()
            .filter(|(_, sh)| sh.group == group)
            .map(|(i, sh)| {
                // A long list to read down, so these sit closer than other rows with a control.
                shortcut_row(s, *i, sh, k, &mc).key(format!("settings-shortcut-{i}")).min_h(36.0).py(6.0)
            })
            .collect();
        if !rows.is_empty() {
            groups.push(setting_group(group, rows, k).key(format!("settings-shortcuts-{group}")));
        }
    }
    groups
}

/// What a keycap has on each side of its words, which end on the page's edge.
const CAP_PAD: f32 = 6.0;

/// One shortcut. Each of its keys that can be changed is a button that waits for new ones.
fn shortcut_row(s: &Molly, i: usize, sh: &'static crate::shortcuts::Shortcut, k: &Kit, mc: &theme::MollyColors) -> El {
    use crate::keymap::{SWAP_KEY, Trouble, button_key, changeable, elsewhere, name};
    use crate::shortcuts::{cap, shortcut_keys};
    let keymap = &s.settings.keys;
    if !sh.keys.iter().any(|key| changeable(sh, key)) {
        // Bare, as there's nothing to press.
        let keys = row().gap(4.0).mr(-CAP_PAD).center_y().children(shortcut_keys(sh, keymap).into_iter().map(|keys| {
            row().h(22.0).px(CAP_PAD).center_y().child(text(keys).font(k.ty.text_xsmall).color(mc.text_muted))
        }));
        return setting_row(sh.name, sh.desc, keys, k);
    }
    // A Mac's second way (⌃⌘S) isn't written elsewhere.
    let ids = || sh.keys.iter().copied().filter(|key| !crate::keys::label(key).is_empty());
    let waiting = s.changing_keys.as_ref().filter(|changing| changing.row == i);
    let trouble = waiting.and_then(|changing| changing.trouble.as_ref());
    let mut keys = row().gap(4.0).mr(if waiting.is_some() { 0.0 } else { -CAP_PAD }).center_y();
    if let Some(Trouble::Taken { by, chord }) = trouble {
        let (id, chord) = (waiting.map_or("", |changing| changing.id), chord.clone());
        keys = keys.child(quiet_shell(SWAP_KEY, format!("Swap keys with {}", name(by)), mc).h(24.0).press_on_return().hover(mc.hover).press(mc.press)
            .on_press_tx(move |s: &mut Molly, tx| s.give_keys(i, id, &chord, tx))
            .child(text("Swap keys").font(k.ty.ui).color(mc.text)));
    } else if waiting.is_none() && ids().any(|id| keymap.changed(id)) {
        keys = keys.child(icon_action(format!("shortcut-reset-{i}"), &icons::UNDO, format!("Reset {}", sh.name), "Reset", mc.text_muted, mc, move |s| {
            for id in sh.keys { s.settings.keys.reset(id); }
            s.say(format!("{} has its original keys", sh.name));
        }).size(24.0, 24.0));
    }
    keys = keys.children(ids().map(|id| {
        let now = keymap.label(id);
        let key = button_key(i, id);
        if let Some(changing) = waiting.filter(|changing| changing.id == id) {
            let tried = match trouble { Some(Trouble::Taken { chord, .. }) => Some(crate::keys::label(chord)), _ => changing.so_far() };
            let ink = if tried.is_some() { mc.text } else { mc.text_muted };
            return row().key(key).role("button").label(format!("Press new keys for {}", sh.name)).focusable(true)
                .h(24.0).min_w(13.0 * theme::GUTTER).px(6.0).center().radius(theme::RADIUS_MARK).fill(mc.selected).border(1.0, mc.chosen_edge)
                .hover(mc.hover).press(mc.press).on_press_tx(|s: &mut Molly, tx| s.keep_keys(tx))
                .child(text(tried.unwrap_or_else(|| "Press new keys".into())).font(k.ty.text_xsmall).color(ink));
        }
        let said = if now.is_empty() { format!("Add keys for {}", sh.name) } else { format!("Change {}, {now}", sh.name) };
        row().key(key).role("button").label(said).focusable(true).h(24.0).center_y().radius(theme::RADIUS_MARK)
            .fill(mc.transparent).group_fill(mc.hover).hover(mc.hover).press(mc.press)
            .on_press(move |s: &mut Molly| s.changing_keys = Some(crate::keymap::Changing::new(i, id)))
            // Bare until its row is pointed at, so the page isn't a column of keycaps.
            .child(cap(if now.is_empty() { "Add keys".into() } else { now }, k, mc).fill(mc.transparent))
    }));
    let detail = match trouble {
        Some(Trouble::Refused(why)) => Some(why.clone()),
        Some(Trouble::Taken { by, chord }) => Some(format!("{} is taken by {}", crate::keys::label(chord), name(by))),
        // It said so when it was pressed, and goes on saying it: elsewhere the keys do another thing.
        None => ids().filter(|id| keymap.changed(id)).filter_map(|id| keymap.now(id)).find_map(|now| {
            let places = elsewhere(now);
            (!places.is_empty()).then(|| format!("In {}, {} keeps its own use", places.join(" and "), crate::keys::label(now)))
        }),
    };
    let line = match detail {
        Some(detail) => super::detail_row(sh.name, detail, keys, k),
        None => setting_row(sh.name, sh.desc, keys, k),
    }.hover_group();
    if waiting.is_none() { return line; }
    // A press anywhere else is a change of mind.
    line.on_any_press(|s: &mut Molly, _, p: rune::PointerEvent, _| if crate::shell::outside(&p) { s.changing_keys = None; })
}

pub fn build(s: &Molly, section: SettingsSection, k: &Kit, dark: bool, width: f32) -> Vec<El> {
    let c = &k.c;
    let mc = theme::colors(dark);

    match section {
        SettingsSection::Shortcuts => shortcut_groups(s, k, dark),
        SettingsSection::Models => {
            let compact = cfg!(target_os = "linux") && width < 44.0 * theme::GUTTER;
            let available: Vec<_> = s.picker_models().into_iter().filter(|m| !m.auto).collect();
            let mut groups = Vec::new();

            if available.is_empty() {
                let open = quiet_labeled("models-open-providers", "Open agent settings", k, &mc, |s: &mut Molly| {
                    s.open_settings(SettingsSection::Providers)
                });
                groups.push(empty("Turn on an agent to choose its models here", None, Some(open), k));
            } else {
                let fresh = s.default_model().map_or("Choose one below", |m| m.name.as_str()).to_owned();
                let fresh = text(fresh).font(k.ty.ui).color(c.text_muted).truncate_middle().shrink().min_w(0.0);
                // Titles default to each chat's own model; this row shows which model does it.
                let titles = row().key("settings-model-titles-chat").h(28.0).gap(theme::GUTTER).center_y().shrink().min_w(0.0);
                let titles = match s.naming_model() {
                    None => titles.child(text("Each chat’s model").font(k.ty.ui).color(c.text_muted)),
                    Some(model) => titles
                        .child(text(model.name.clone()).font(k.ty.ui).color(c.text_muted).truncate_middle().shrink().min_w(0.0))
                        .child(quiet_labeled("settings-model-titles-clear", "Reset", k, &mc, |s: &mut Molly| s.set_naming_model(None))
                            .label("Use each chat's model for titles")),
                };
                groups.push(setting_group("", vec![
                    setting_row("New chats", "", fresh, k),
                    setting_row("Chat titles", "The model that names chats. Pick one for all titles from the list below.", titles, k),
                ], k));
                let query = s.settings_models_query.text.trim().to_lowercase();
                let mut providers = Vec::new();
                let model_row = |m: &crate::agent::models::ModelOption, names: Option<f32>| {
                    let provider = crate::agent::provider_name(m.provider);
                    let provider_id = m.provider;
                    let mid = m.id.clone();
                    let key = s.model_row_id(m);
                    let selected = s.default_model().is_some_and(|o| o.provider == provider_id && o.id == m.id);
                    let tid = m.id.clone();
                    let titled = s.naming_model().is_some_and(|o| o.provider == provider_id && o.id == m.id);
                    let words = if titled { "For titles" } else { "Use for titles" };
                    let titles = row().key(format!("settings-model-titles-{key}"))
                        .role("button").label(streamer::plain(&format!("{words}: {}", m.name)))
                        .a11y_selected(titled).focusable(true).h(28.0).px(theme::GUTTER)
                        .center().radius(theme::RADIUS_ROW)
                        .hover(mc.hover).press(mc.press)
                        .on_press(move |s: &mut Molly| {
                            let already_titled = s.naming_model().is_some_and(|o| o.provider == provider_id && o.id == tid);
                            s.set_naming_model((!already_titled).then_some((provider_id, tid.as_str())));
                        })
                        .child(text(words).font(k.ty.ui).color(mc.text_muted))
                        .group_opacity(if titled { 1.0 } else { 0.0 }, 1.0);
                    let name = text(m.name.clone()).key(format!("settings-model-name-{key}"))
                        .font(k.ty.ui).color(mc.text)
                        .label(streamer::plain(&format!("{provider}: {}", m.name))).truncate_middle().min_w(0.0);
                    // The chosen one has a tick. The rest say what a press does once they're pointed at.
                    let end = if selected {
                        icon(&icons::CHECK, theme::ICON_ROW).color(mc.text).a11y_hidden()
                    } else if width < 52.0 * theme::GUTTER {
                        // Words nobody sees yet don't take the name's room.
                        rune::el()
                    } else {
                        text("Use for new chats").font(k.ty.ui).color(mc.text).group_opacity(0.0, 1.0).a11y_hidden()
                    };
                    let actions = row().gap(theme::GUTTER).center_y().child(titles).child(end);
                    let line = row().key(format!("settings-model-pick-{key}")).role("radio").checked(selected).focusable(true)
                        .label(streamer::plain(&format!("{provider}: {}", m.name))).hover_group().w_full()
                        .pl(MODEL_INSET).pr(theme::GUTTER).gap(theme::GUTTER).center_y().radius(theme::RADIUS_ROW).hover(mc.hover).press(mc.press)
                        .on_press(move |s: &mut Molly| s.set_default_model(provider_id, &mid));
                    if compact {
                        line.child(rune::col().grow(1.0).min_w(0.0).py(theme::ITEM_GAP).gap(theme::ITEM_GAP)
                            .child(name.w_full()).child(actions.w_full().justify_end()))
                    } else {
                        line.h(34.0).child(match names {
                            None => name.grow(1.0),
                            Some(names) => row().grow(1.0).min_w(0.0).gap(12.0).center_y()
                                .child(name.w(names).shrink_by(0.0))
                                .child(one_line(m.about.clone()).font(k.ty.ui).color(mc.text_dim).grow(1.0).min_w(0.0)),
                        }).child(actions)
                    }
                };
                for spec in crate::agent::PROVIDERS {
                    let id = spec.id;
                    let provider = spec.name;
                    let models: Vec<_> = available.iter().copied().filter(|m| m.provider == id).filter(|m| {
                        if query.is_empty() { return true; }
                        let terms = format!("{provider} {} {}", m.name, m.id).to_lowercase();
                        query.split_whitespace().all(|word| terms.contains(word))
                    }).collect();
                    if models.is_empty() { continue; }
                    let count = models.len();
                    // A short list starts open. `model_groups` holds the ones turned the other way.
                    let open = !query.is_empty() || (count <= SHORT_LIST) != s.model_groups.contains(id);
                    // All of an agent's models say what they're for, or none does.
                    // The names share a column as wide as the longest.
                    let names = models.iter().all(|m| !m.about.trim().is_empty()).then(|| {
                        let longest = models.iter().map(|m| m.name.chars().count()).max().unwrap_or_default();
                        (longest as f32 * k.text_size(7.0)).clamp(9.0 * theme::GUTTER, 26.0 * theme::GUTTER)
                    });
                    let head = row().key(format!("settings-models-{id}")).w_full().h(36.0)
                        .px(theme::GUTTER).gap(12.0).center_y()
                        .child(crate::shell::provider_mark(id, theme::ICON_TOOL, mc.text, k, &mc))
                        .child(one_line(provider).font(k.ty.ui).color(mc.text).grow(1.0).min_w(0.0))
                        .children(query.is_empty().then(|| crate::shell::disclosure(open, k, mc.text_muted)));
                    let head = if query.is_empty() {
                        head.role("button").label(format!("{provider}, {count} models")).expanded(open)
                            .focusable(true).radius(theme::RADIUS_ROW).hover(mc.hover).press(mc.press)
                            .on_press(move |s: &mut Molly| {
                                if !s.model_groups.remove(id) { s.model_groups.insert(id); }
                            })
                    } else { head.role("heading") };
                    providers.push(head);
                    if open { providers.extend(models.into_iter().map(|m| model_row(m, names))); }
                }
                if providers.is_empty() {
                    let clear = quiet_labeled("models-reset", "Show all models", k, &mc, |s| {
                        s.settings_models_query.clear();
                        s.pending_focus = Some("settings-models-search");
                    });
                    groups.push(empty("No matching models", None, Some(clear), k));
                } else {
                    // Arrows go from row to row, as in a menu, and choose nothing on the way.
                    groups.push(rune::col().directional_focus().w_full().gap(theme::ITEM_GAP).px(theme::SETTINGS_PAD - theme::GUTTER).children(providers));
                }
            }
            groups
        }
        SettingsSection::Worktrees => crate::worktrees::section(s, k, dark),
        SettingsSection::Archived => {
            // One just restored keeps its place, to say so and to be opened from.
            let restored = |id: usize| s.just_now.contains(&JustNow::ChatRestored(id));
            let archived: Vec<_> = s.threads.iter().filter(|t| t.archived || restored(t.id)).collect();
            if archived.is_empty() {
                vec![empty("Chats you archive wait here until you want them back", None, None, k)]
            } else {
                let query = s.settings_archive_query.text.trim().to_lowercase();
                let mut rows = Vec::new();
                let narrow = width < 43.0 * theme::GUTTER;
                for t in archived {
                    let place = crate::sidebar::chat_place(s, t, false);
                    if !query.is_empty() && !t.title.to_lowercase().contains(&query) && !place.to_lowercase().contains(&query) { continue; }
                    let id = t.id;
                    let title = &t.title;
                    if !t.archived {
                        let open = in_sight(format!("open-restored-{id}"), "Open chat", k, &mc, move |s| {
                            s.leave_settings();
                            s.open_chat(id);
                        }).label(streamer::plain(&format!("Open {title}")));
                        rows.push(just_done(title, "Restored", Some(open), k, &mc).key(format!("archived-row-{id}")));
                        continue;
                    }
                    // Its project makes way for what can be done, in the same place, so the name keeps the rest.
                    let place = (!narrow).then(|| one_line(place).font(k.ty.ui).color(c.text_muted).shrink().min_w(0.0).group_opacity(1.0, 0.0));
                    // The name is the button to the keyboard and to a screen reader, and a press
                    // anywhere on the row is a press on it.
                    let open = row().key(format!("archived-open-{id}")).role("button").label(streamer::plain(&format!("Read {title}")))
                        .focusable(true).grow(1.0).min_w(0.0).h(28.0).center_y().radius(theme::RADIUS_ROW)
                        .on_press(move |s: &mut Molly| s.read_archived(id))
                        .child(one_line(title.clone()).font(k.ty.ui).color(c.text_base).min_w(0.0));
                    let r = list_row()
                        .key(format!("archived-row-{id}"))
                        // The fill reaches past the words, which stay on the page's line.
                        .mx(-theme::GUTTER).px(theme::GUTTER).radius(theme::RADIUS_ROW).hover(mc.hover).press(mc.press)
                        .on_press(move |s: &mut Molly| s.read_archived(id))
                        .on_secondary_press(move |s: &mut Molly, p, _| s.open_row_menu(crate::row_actions::RowTarget::Archived(id), p.x, p.y))
                        .hover_group().gap(3.0 * theme::GUTTER).child(open)
                        .child(row().w(16.0 * theme::GUTTER).h(28.0).justify_end().center_y().children(place)
                            .child(row().pin(None, Some(0.0), Some(0.0), None).gap(4.0).center_y()
                                .child(icon_action(format!("delete-archived-{id}"), &icons::TRASH, format!("Delete {}", streamer::plain(&title)), "Delete chat",
                                    mc.danger_text, &mc, move |s| s.request_delete_thread(id)).group_opacity(0.0, 1.0))
                                .child(row_action(format!("restore-thread-{id}"), "Restore chat", k, &mc, move |s: &mut Molly| s.restore_thread(id))
                                    .label(streamer::plain(&format!("Restore {title}"))))));
                    rows.push(r);
                }
                vec![if rows.is_empty() {
                    let clear = quiet_labeled("archived-reset", "Show all chats", k, &mc, |s| {
                        s.settings_archive_query.clear();
                        s.pending_focus = Some("settings-archive-search");
                    });
                    empty("No matching chats", None, Some(clear), k)
                } else {
                    setting_group("", rows, k)
                }]
            }
        }
        SettingsSection::General | SettingsSection::Chats | SettingsSection::BringIn | SettingsSection::Appearance | SettingsSection::Mcp | SettingsSection::Providers => vec![],
    }
}

/// Settings › General, below what you choose: Molly's version on one line, and a press on it for
/// updates, licenses, setup, storage and logs.
pub(super) fn about(s: &Molly, k: &Kit, dark: bool) -> Vec<El> {
    let c = &k.c;
    let mc = theme::colors(dark);
    let copy = icon_shell("advanced-copy-version".into(), "Copy version".into(), "Copy version", &mc, |s| {
        s.copy_text(format!("Molly {} on {}", updates::VERSION, updates::os_version()), "advanced-copy-version");
    }).child(s.morphs.answering("advanced-copy-version", &icons::COPY, theme::ICON_ROW, [mc.text_muted, mc.text])).group_opacity(0.0, 1.0);
    // The button says what it's doing, and what came of it. With a newer Molly out, it opens that.
    let check = if s.update.is_some() {
        quiet_labeled("advanced-view-update", "View update", k, &mc, Molly::open_update)
    } else if s.update_checking {
        quiet_shell(updates::CHECK_KEY, "Checking for updates", &mc).busy(true).aria_disabled(true)
            .child(text("Checking").font(k.ty.ui).color(c.text_muted)).min_w(CHECK_W)
    } else if s.morphs.answered(updates::CHECK_KEY) {
        quiet_shell(updates::CHECK_KEY, "Up to date", &mc).gap(6.0).aria_disabled(true)
            .child(icon(&icons::CHECK, theme::ICON_ROW).color(mc.text))
            .child(text("Up to date").font(k.ty.ui).color(c.text_base)).min_w(CHECK_W)
    } else {
        quiet_labeled(updates::CHECK_KEY, "Check for updates", k, &mc, Molly::check_for_updates_here).min_w(CHECK_W)
    };
    let about = match &s.update {
        Some(update) => format!("Molly {} is available.", update.version),
        None => format!("Running on {}. Molly looks for a newer release when it opens and every 6 hours.", updates::os_version()),
    };
    let open = s.settings_rest;
    let version = press_row("about-molly", format!("Molly {}", updates::VERSION), about,
        row().gap(theme::GUTTER).center_y().shrink_by(0.0).child(copy).child(check).child(crate::shell::disclosure(open, k, mc.text_muted)), k, &mc)
        .flex_wrap().expanded(open).on_press(|s: &mut Molly| s.settings_rest = !s.settings_rest);
    if !open { return vec![version]; }

    let mut rows = vec![version];
    if cfg!(any(target_os = "macos", target_os = "linux", windows)) {
        rows.push(switch_row("auto-download", "Download updates automatically", "Molly waits for you to install them and never restarts on its own.",
            s.settings.download_updates, k, dark, |s| {
                s.settings.download_updates = !s.settings.download_updates;
                if s.settings.download_updates { s.download_update(); }
            }));
    }
    let row = |key: &'static str, title: &'static str, help: String, word: &'static str, glyph| press_row(key, title, help, does(word, glyph, k, &mc), k, &mc);
    rows.push(row("advanced-release-notes", "Release notes", String::new(), "View on GitHub", &icons::EXTERNAL)
        .on_press_tx(|_: &mut Molly, tx| {
            let _ = tx.open_url(updates::RELEASES);
        }));
    // The open-source licenses a packaged build ships (`licences.rs`). One run from source has none to show.
    if s.notices.is_some() {
        rows.push(row("advanced-open-licences", "Open-source licenses", String::new(), "Open", &icons::EXTERNAL).on_press(|s: &mut Molly| s.open_licences()));
    }
    if let Some(location) = s.storage_location() {
        rows.push(row("advanced-reveal-storage", "Workspace data", location, crate::desktop::REVEAL, &icons::EXTERNAL).on_press(|s: &mut Molly| s.reveal_storage()));
    }
    // Crash reports (`crash.rs`), revealed in the file manager.
    rows.push(row("advanced-show-logs", "Logs", "Crash reports, the newest five. Nothing from your chats goes in.".into(), crate::desktop::REVEAL, &icons::EXTERNAL)
        .label("Show logs").on_press_tx(|s: &mut Molly, tx| s.show_logs(tx)));
    rows.push(row(super::SETUP_KEY, "Go through setup again", "Starts from what you have now. Nothing is reset.".into(), "Open", &icons::CHEVRON_RIGHT)
        .on_press(Molly::replay_onboarding));
    rows
}
