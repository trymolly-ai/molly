//! Natively anchored composer popovers (+ Extras, Reasoning, Environment, Permission; the model
//! menu is in `model_picker.rs`)
//! using rune_kit::popover::anchored + scrim so every menu hugs its trigger and never overlaps.

use crate::streamer::{self, one_line, text};
use rune::{El, Icon, ScrollSpec, col, icon, row};
use rune_kit::{Kit, Placement, TextArea, TextInput, popover, scrim};

use crate::overlays::dialogs::{quiet_button, quiet_labeled};
use crate::state::{ChipRef, ComposerMenuKind, EnvMode, Molly, Overlay, Permission, SettingsSection};
use crate::thread::{ContextKind, Control, ControlKind, Item, Thread};
use crate::{icons, theme};

pub(super) fn surface(key: &'static str, width: f32, mc: &theme::MollyColors, body: El) -> El {
    col()
        .key(key)
        .role("menu")
        .directional_focus()
        .w(width)
        .radius(theme::RADIUS_PANEL)
        .fill(mc.popover_bg)
        .border(1.0, mc.card_edge)
        .box_shadow(mc.elevation.modal_contact)
        .box_shadow(mc.elevation.modal_ambient)
        .child(body.shrink().min_h(0.0))
}

/// A menu's rows, scrolling when the window is short. The rows' inset lives on them, inside
/// the viewport, so the last row stops as far from the card's edge as the first.
fn scrolling(rows: El) -> El {
    col().w_full().min_h(0.0).shrink().scroll_margin(4.0).child(rows).scroll(ScrollSpec::default())
}

const CHIP_W: f32 = 340.0;

/// A chip's card, scrolling when the window is short, over its keys, which stay in reach.
fn chip_card(body: El, keys: El, mc: &theme::MollyColors) -> El {
    surface(
        "popover-chip",
        CHIP_W,
        mc,
        col()
            .w_full()
            .child(scrolling(body.w_full().pt(12.0).px(12.0).pb(10.0).gap(10.0)).scroll_edge_fade(2.0 * theme::GUTTER))
            .child(keys.w_full().px(12.0).pb(12.0).gap(8.0).justify_end()),
    )
}

fn menu_row(
    key: impl Into<String>,
    glyph: Option<&'static Icon>,
    label: &str,
    desc: Option<&str>,
    selected: bool,
    k: &Kit,
    mc: &theme::MollyColors,
    on_press: impl Fn(&mut Molly) + 'static,
) -> El {
    menu_row_body(key, glyph, label, desc, selected, k, mc)
        .focusable(true)
        .hover(mc.hover)
        .press(mc.press)
        .on_press(on_press)
}

fn menu_row_body(
    key: impl Into<String>,
    glyph: Option<&'static Icon>,
    label: &str,
    desc: Option<&str>,
    selected: bool,
    k: &Kit,
    mc: &theme::MollyColors,
) -> El {
    let c = &k.c;
    // The words take the room left beside the icons and wrap inside it, so a long description
    // never pushes the check past the card's edge.
    let mut text_col = col()
        .grow(1.0)
        .shrink()
        .min_w(0.0)
        .gap(4.0)
        .child(one_line(label.to_owned()).font(k.ty.ui_compact).color(c.text_base).min_w(0.0));
    if let Some(d) = desc.filter(|d| !d.is_empty()) {
        text_col = text_col.child(text(d.to_owned()).font(k.ty.small).color(c.text_muted).wrap());
    }
    let mut r = row()
        .key(key.into())
        .label(streamer::plain(label))
        .w_full()
        .px(8.0)
        .min_h(theme::PICKER_ROW_H)
        .py(8.0)
        .gap(8.0)
        .center_y()
        .radius(theme::RADIUS_ROW);
    if let Some(glyph) = glyph {
        r = r.role("menuitem").child(icon(glyph, theme::ICON_ROW).color(if selected {
            c.text_base
        } else {
            c.text_muted
        }));
    } else {
        r = r.role("menuitemradio").checked(selected);
    }
    if selected {
        r = r.fill(mc.selected);
    }
    r.child(text_col).child(icon(&icons::CHECK, theme::ICON_ROW).color(if selected {
        c.text_base
    } else {
        mc.transparent
    }))
}

/// Says in a row's tooltip what its name can't: a list's rows all have a second line or none do.
/// It opens beside the menu, off the rows under it.
fn hinted(row: El, about: &str) -> El {
    if about.is_empty() { row } else { row.help(streamer::plain(about)).help_side(rune::Side::Right) }
}

/// Every choice of one agent setting, under its name. What the agent says about them shows
/// under each when it describes them all, and in the tooltips of the ones it does otherwise.
/// `title` names the control where a menu holds several; alone, its choices say what it is.
fn control_section(
    thread_id: usize,
    control: &Control,
    first: bool,
    title: bool,
    k: &Kit,
    mc: &theme::MollyColors,
) -> El {
    let c = &k.c;
    let mut section = col().w_full().padding(4.0).gap(theme::ITEM_GAP);
    if !first {
        section = section.mt(4.0);
    }
    section = section.children(title.then(|| {
        row().w_full().h(24.0).px(8.0).center_y().child(text(control.name.clone()).font(k.ty.small).color(c.text_muted))
    }));
    let all_described = control.choices.iter().all(|ch| !ch.description.is_empty());
    for ch in &control.choices {
        let (cid, value) = (control.id.clone(), ch.value.clone());
        let row = menu_row(
            format!("control-{}-{}", control.id, ch.value),
            None,
            &ch.name,
            all_described.then_some(ch.description.as_str()),
            ch.value == control.current,
            k,
            mc,
            move |s: &mut Molly| {
                s.set_agent_control(thread_id, &cid, &value);
                s.close_composer_menu();
            },
        );
        section = section.child(if all_described { row } else { hinted(row, &ch.description) });
    }
    section
}

pub(super) fn manage_providers(k: &Kit, mc: &theme::MollyColors) -> El {
    col().w_full().padding(4.0).child(
        row()
            .key("model-manage-providers")
            .role("button")
            .label("Manage agents")
            .focusable(true)
            .w_full()
            .h(super::context_menus::MENU_ROW_H)
            .px(8.0)
            .gap(8.0)
            .center_y()
            .radius(theme::RADIUS_ROW)
            .hover(mc.hover)
            .press(mc.press)
            .on_press(|s: &mut Molly| s.open_settings(SettingsSection::Providers))
            .child(icon(&icons::PLUG, theme::ICON_ROW).color(k.c.text_muted))
            .child(text("Manage agents").font(k.ty.ui_compact).color(k.c.text_muted)),
    )
}

/// The chat's own agent settings that aren't the model or reasoning (its extra options), each
/// under its name, in the model's card.
pub(super) fn agent_options(s: &Molly, k: &Kit, mc: &theme::MollyColors) -> Option<El> {
    let t = s.current_thread().filter(|t| !s.composer_signed_out() && !t.provider.is_empty())?;
    let others: Vec<&Control> = t
        .controls
        .iter()
        .filter(|c| {
            !c.choices.is_empty() && (c.kind == ControlKind::Other || c.kind == ControlKind::Effort && c.boolean)
        })
        .collect();
    if others.is_empty() {
        return None;
    }
    let mut body = col().key("model-agent-options").w_full();
    for (i, control) in others.into_iter().enumerate() {
        body = body.child(control_section(t.id, control, i == 0, true, k, mc));
    }
    Some(body.mt(4.0))
}

/// The model's speeds come down to Fast on or off; with more of them, they're a list.
pub(super) fn one_speed(m: &crate::agent::models::ModelOption) -> bool {
    m.tiers.is_empty() || (m.tiers.len() == 1 && m.fast_tier.is_some())
}

/// Every reasoning level the model offers, lowest first, the current one checked. One press
/// picks it and closes the menu, as a model row does.
fn build_reasoning_picker(s: &Molly, k: &Kit, mc: &theme::MollyColors) -> El {
    let mut body = col().w_full().padding(4.0).gap(theme::ITEM_GAP).child(
        row()
            .w_full()
            .h(24.0)
            .px(8.0)
            .center_y()
            .child(text("Reasoning").font(k.ty.small_medium).color(k.c.text_muted)),
    );
    if let Some(r) = s.reasoning() {
        for level in &r.levels {
            let (agent, value) = (r.agent.clone(), level.value.clone());
            body = body.child(level_row(&r, level, k, mc).on_press(move |s: &mut Molly| {
                s.pick_reasoning(agent.as_ref(), &value);
                s.close_composer_menu();
            }));
        }
    }
    // One Tab stop, on the current level; the arrow keys move from there.
    // In a short window a row can stop at the card's edge: it's cut to the card's corners.
    let rows = scrolling(body).clip_rounded(theme::RADIUS_PANEL - 1.0);
    surface("popover-reasoning", REASONING_W, mc, rows).label("Reasoning").focus_group()
}

/// One level: its icon and its name. What an agent says about a level is in its tooltip.
fn level_row(r: &crate::reasoning::Reasoning, level: &crate::reasoning::Level, k: &Kit, mc: &theme::MollyColors) -> El {
    let current = r.is_current(level);
    let ink = if current { mc.text } else { mc.text_muted };
    let line = row()
        .key(format!("effort-{}", level.value))
        .role("menuitemradio")
        .checked(current)
        .label(level.name.clone())
        .w_full()
        .px(8.0)
        .py(8.0)
        .min_h(theme::PICKER_ROW_H)
        .gap(8.0)
        .center_y()
        .radius(theme::RADIUS_ROW)
        .fill(if current { mc.selected } else { mc.transparent })
        .focusable(true)
        .focus_selected(current)
        .hover(mc.hover)
        .press(mc.press)
        // Rune leaves the ring out of a menu whose rows share one Tab stop.
        .focus_ring(2.0, 0.0, k.c.border_focus)
        .child(crate::effort_glyph::effort_glyph(r.glyph(&level.value), theme::ICON_ROW, ink))
        .child(one_line(level.name.clone()).font(k.ty.ui_compact).color(mc.text).grow(1.0).min_w(0.0))
        .child(icon(&icons::CHECK, theme::ICON_ROW).color(if current { mc.text } else { mc.transparent }));
    hinted(line, &level.description)
}

const REASONING_W: f32 = 200.0;

/// A chat's environment, read only: it was set when the chat began, so the menu says where the
/// chat works and offers a new chat for a different choice.
fn build_chat_environment(t: &Thread, k: &Kit, mc: &theme::MollyColors) -> El {
    let c = &k.c;
    let worktree = t.in_worktree();
    let (glyph, what) = if worktree { (&icons::WORKTREE, EnvMode::Worktree) } else { (&icons::FOLDER, EnvMode::Local) };
    let place = match (&t.worktree_branch, worktree) {
        (Some(branch), _) => branch.clone(),
        (None, true) => t.preparing.as_ref().map_or("No copy yet", |p| &p.what).into(),
        (None, false) => t.cwd.clone().unwrap_or_default(),
    };
    let info = crate::tips::when_cut(row().key("env-chat-current"), "place", streamer::plain(&place))
        .w_full()
        .px(8.0)
        .py(8.0)
        .gap(8.0)
        .center_y()
        .child(icon(glyph, theme::ICON_ROW).color(c.text_muted))
        .child(text(what.label()).font(k.ty.ui_compact).color(c.text_base))
        .child(
            text(place).key("place").font(k.ty.ui_compact).color(c.text_muted).truncate_middle().grow(1.0).min_w(0.0),
        );
    let body = col().w_full().padding(4.0).gap(2.0).child(info).child(
        col().w_full().pt(4.0).border_sides([1.0, 0.0, 0.0, 0.0], mc.card_edge).child(menu_row(
            "env-new-chat",
            Some(&icons::NEW_CHAT),
            "Start a new chat",
            None,
            false,
            k,
            mc,
            |s| s.start_new_chat(),
        )),
    );
    surface("popover-env", 276.0, mc, body).label("Where this chat works")
}

/// How far a focus ring reaches past its row.
const RING: f32 = 2.0;

fn build_environment_picker(s: &Molly, k: &Kit, mc: &theme::MollyColors) -> El {
    if let Some(t) = s.current_thread() {
        return build_chat_environment(t, k, mc);
    }
    let mut body = col().w_full().padding(4.0).gap(2.0);
    let c = &k.c;
    let filtering = s.projects.len() > 8;
    let query = if filtering { s.project_filter.text.trim().to_lowercase() } else { String::new() };
    if filtering {
        let mut filter = TextInput::new(&s.project_filter)
            .leading_icon(&icons::SEARCH)
            .leading_icon_size(14.0)
            .height(theme::PICKER_ROW_H)
            .width(None)
            .label("Filter projects")
            .placeholder("Filter projects")
            .autofocus()
            .on_edit(|s: &mut Molly| &mut s.project_filter)
            .on_change(|_: &mut Molly, tx| tx.scroll_to_instant("project-choices", 0.0, 0.0));
        if !s.project_filter.text.is_empty() {
            filter = filter.clear_button();
        }
        body = body.child(filter.build(k).key("env-project-filter").w_full());
    }
    let mut proj_section = col().w_full().gap(2.0);
    let mut matched = false;
    for p in &s.projects {
        if !query.is_empty() && !p.name.to_lowercase().contains(&query) && !p.path.to_lowercase().contains(&query) {
            continue;
        }
        matched = true;
        let pid = p.id;
        let active = s.active_project == Some(pid);
        let mut r = row()
            .key(format!("env-proj-{pid}"))
            .role("menuitem")
            .label(streamer::plain(&format!(
                "{} · {}",
                p.name,
                crate::project_folders::help(s, p).replace('\n', " · ")
            )))
            .help(streamer::plain(&crate::project_folders::help(s, p)))
            .help_side(rune::Side::Right)
            .focusable(true)
            .w_full()
            .h(theme::PICKER_ROW_H)
            .px(8.0)
            .gap(8.0)
            .center_y()
            .radius(theme::RADIUS_ROW)
            .hover(mc.hover)
            .press(mc.press)
            .on_press(move |s: &mut Molly| {
                s.select_project(Some(pid));
                s.close_composer_menu();
            })
            .child(icon(&icons::FOLDER, theme::ICON_ROW).color(c.text_muted))
            .child(one_line(p.name.clone()).font(k.ty.ui_compact).color(c.text_base).grow(1.0).min_w(0.0));
        if active {
            r = r.fill(mc.selected).child(icon(&icons::CHECK, theme::ICON_ROW).color(c.text_base));
        }
        proj_section = proj_section.child(r);
    }
    if !matched && !query.is_empty() {
        proj_section = proj_section.child(
            text("No matching projects")
                .font(k.ty.ui_compact)
                .color(c.text_muted)
                .h(theme::PICKER_ROW_H)
                .px(8.0)
                .center_y(),
        );
    }
    if query.is_empty() && s.active_project.is_some() {
        proj_section = proj_section.child(menu_row(
            "env-no-project",
            Some(&icons::FOLDER),
            "Home folder",
            None,
            false,
            k,
            mc,
            |s| {
                s.select_project(None);
                // It has nothing to copy.
                s.env_mode = EnvMode::Local;
                s.close_composer_menu();
            },
        ));
    }
    if !s.projects.is_empty() {
        // Room for the ring around the row the keyboard is on, which would be cut off at the edge.
        body = body.child(
            col()
                .key("project-choices")
                .mx(-RING)
                .my(-RING)
                .min_h(0.0)
                .shrink()
                .max_h(200.0 + 2.0 * RING)
                .scroll_margin(4.0)
                .child(proj_section.padding(RING))
                .scroll(ScrollSpec::default()),
        );
    }
    let ways_in = col().w_full().gap(2.0);
    let ways_in = if s.projects.is_empty() {
        ways_in
    } else {
        ways_in.pt(4.0).mt(4.0).border_sides([1.0, 0.0, 0.0, 0.0], mc.card_edge)
    };
    body = body.child(
        ways_in
            .child(menu_row("env-add-project", Some(&icons::FOLDER_PLUS), "Open folder", None, false, k, mc, |s| {
                s.open_add_project()
            }))
            .child(menu_row("env-clone-github", Some(&icons::GITHUB), "Clone from GitHub", None, false, k, mc, |s| {
                s.open_clone_github()
            })),
    );

    // The projects scroll by themselves until the rows around them alone fill the window.
    let body = if s.viewport.get().1 < crate::pages::composer::TINY {
        scrolling(body).scroll_edge_fade(2.0 * theme::GUTTER)
    } else {
        body
    };
    surface("popover-env", 276.0, mc, body).label("Where this chat works")
}

/// Behind the plus: files, what can be switched on for the next message (each then shows as a pill
/// on the box, with its own way off), and where a local chat works.
fn build_add(s: &Molly, k: &Kit, mc: &theme::MollyColors) -> El {
    let mut body = col()
        .w_full()
        .padding(4.0)
        .gap(theme::ITEM_GAP)
        .child(
            menu_row_body("composer-attach", Some(&icons::PAPERCLIP), "Attach files", None, false, k, mc)
                .focusable(true)
                .hover(mc.hover)
                .press(mc.press)
                .on_press_tx(|s: &mut Molly, tx| {
                    s.overlay = None;
                    crate::pages::composer::pick_files(tx);
                }),
        )
        .child(
            menu_row_body("composer-attach-folder", Some(&icons::FOLDER_OPEN), "Attach folder", None, false, k, mc)
                .focusable(true)
                .hover(mc.hover)
                .press(mc.press)
                .on_press_tx(|s: &mut Molly, tx| {
                    s.overlay = None;
                    crate::pages::composer::pick_attached_folder(tx);
                }),
        );
    let switch = |key: &'static str, glyph, label: &str, about: &str, on: bool, flip: fn(&mut Molly)| {
        hinted(
            menu_row(key, Some(glyph), label, None, on, k, mc, move |s: &mut Molly| {
                flip(s);
                s.close_composer_menu();
            }),
            about,
        )
        .role("menuitemcheckbox")
        .checked(on)
    };
    body = body.child(design_row(s, k, mc));
    // With nothing written there's no draft to keep.
    if !s.box_is_empty() {
        body = body.child(new_draft_row(s, k, mc)).child(save_to_board_row(k, mc));
    }
    let own_modes = s
        .current_thread()
        .filter(|t| !crate::agent::composer_drives_mode(&t.provider))
        .is_some_and(|t| t.control(ControlKind::Mode).is_some());
    if !own_modes {
        body = body.child(
            switch(
                "add-plan",
                &icons::CHECKLIST,
                "Plan",
                "Propose a plan first",
                s.mode == crate::state::InteractionMode::Plan,
                |s| s.mode = s.mode.toggle(),
            )
            .help_keys(crate::keys::caps(&["⇧", "Tab"])),
        );
    }
    let agent_settings = s.current_thread().is_some_and(|t| t.controls.iter().any(|c| c.kind != ControlKind::Mode));
    if let Some(caps) = s.composer_caps().filter(|_| !agent_settings && !s.composer_signed_out()) {
        if one_speed(caps) && caps.fast_tier.is_some() {
            body = body.child(switch(
                "add-fast",
                &icons::ZAP,
                "Fast",
                "Quicker replies, for more usage",
                s.service_tier(caps) == caps.fast_tier,
                Molly::toggle_fast,
            ));
        }
        if caps.ultracode {
            body = body.child(switch(
                "add-ultracode",
                &icons::SPARKLE,
                "Ultracode",
                "Several agents on each task, for much more usage",
                s.ultracode,
                |s| s.ultracode = !s.ultracode,
            ));
        }
    }
    if !own_modes && crate::pages::composer::quiet_permission(s) {
        body = body.child(
            standing_row("permission", &icons::SHIELD, "When agents ask", s.asks(s.active_thread).label(), k, mc)
                .on_press(|s: &mut Molly| s.overlay = Some(Overlay::ComposerMenu(ComposerMenuKind::Permission))),
        );
    }
    if let Some(place) = crate::pages::composer::quiet_place(s) {
        // "Works in" says that it's a folder.
        let place = place
            .rsplit_once(&format!("{} · ", crate::state::EnvMode::Local.label()))
            .map_or(place.as_str(), |(_, folder)| folder);
        body = body.child(
            standing_row("composer-env", &icons::FOLDER, "Works in", place, k, mc)
                .on_press(|s: &mut Molly| s.overlay = Some(Overlay::ComposerMenu(ComposerMenuKind::Environment))),
        );
    }
    surface("popover-add", ADD_W, mc, scrolling(body)).label("Add files and options")
}

const ADD_W: f32 = 248.0;

/// What already holds for the chat: its name, and what's chosen now at the end of the row.
fn standing_row(key: &str, glyph: &'static Icon, what: &str, now: &str, k: &Kit, mc: &theme::MollyColors) -> El {
    row()
        .key(key)
        .role("menuitem")
        .label(streamer::plain(&format!("{what} · {now}")))
        .focusable(true)
        .w_full()
        .px(8.0)
        .min_h(theme::PICKER_ROW_H)
        .py(8.0)
        .gap(8.0)
        .center_y()
        .radius(theme::RADIUS_ROW)
        .hover(mc.hover)
        .press(mc.press)
        .child(icon(glyph, theme::ICON_ROW).color(mc.text_muted))
        .child(text(what.to_owned()).font(k.ty.ui_compact).color(k.c.text_base).shrink_by(0.0))
        .child(
            row()
                .grow(1.0)
                .min_w(0.0)
                .justify_end()
                .child(one_line(now.to_owned()).font(k.ty.ui_compact).color(mc.text_muted).min_w(0.0).shrink()),
        )
}

/// Every draft of the chat by its first words, the one in the box checked. When the strip has no
/// room for its other keys, `more` puts them under the list.
fn build_drafts(s: &Molly, more: bool, k: &Kit, mc: &theme::MollyColors) -> El {
    let (at, _) = s.draft_place();
    let mut rows = col().w_full().padding(4.0).gap(theme::ITEM_GAP);
    for (n, line) in s.draft_lines().into_iter().enumerate() {
        let current = n + 1 == at;
        let ink = if line.is_some() { mc.text } else { mc.text_muted };
        let line = line.unwrap_or_else(|| "Empty draft".into());
        rows = rows.child(
            row()
                .key(format!("draft-{n}"))
                .role("menuitemradio")
                .checked(current)
                .label(streamer::plain(&format!("Draft {}: {line}", n + 1)))
                .w_full()
                .px(8.0)
                .min_h(theme::PICKER_ROW_H)
                .gap(8.0)
                .center_y()
                .radius(theme::RADIUS_ROW)
                .fill(if current { mc.selected } else { mc.transparent })
                .focusable(true)
                .focus_selected(current)
                .hover(mc.hover)
                .press(mc.press)
                .focus_ring(2.0, 0.0, k.c.border_focus)
                .on_press(move |s: &mut Molly| {
                    s.open_draft(n);
                    s.close_composer_menu();
                })
                .child(one_line(line).font(k.ty.ui_compact).color(ink).grow(1.0).min_w(0.0))
                .child(icon(&icons::CHECK, theme::ICON_ROW).color(if current { mc.text } else { mc.transparent })),
        );
    }
    let list = scrolling(rows).key("drafts-list").max_h(DRAFTS_H).scroll_edge_fade(2.0 * theme::GUTTER);
    let mut body = col().w_full().min_h(0.0).child(list);
    if more {
        let mut keys =
            col().w_full().padding(4.0).gap(theme::ITEM_GAP).border_sides([1.0, 0.0, 0.0, 0.0], mc.card_edge);
        if !s.box_is_empty() {
            keys = keys.child(new_draft_row(s, k, mc)).child(save_to_board_row(k, mc));
        }
        body = body.child(keys.child(menu_row(
            "menu-delete-draft",
            Some(&icons::TRASH),
            "Delete draft",
            None,
            false,
            k,
            mc,
            Molly::delete_draft,
        )));
    }
    surface("popover-drafts", DRAFTS_W, mc, body).label("Drafts").focus_group()
}

const DRAFTS_W: f32 = 288.0;
/// Ten rows, and half of the next to say there are more.
const DRAFTS_H: f32 = 10.5 * (theme::PICKER_ROW_H + theme::ITEM_GAP) + 4.0;

fn new_draft_row(s: &Molly, k: &Kit, mc: &theme::MollyColors) -> El {
    menu_row_body("menu-new-draft", Some(&icons::PLUS), "New draft", None, false, k, mc)
        .help("Keep this draft and start another")
        .help_side(rune::Side::Right)
        .help_keys(s.settings.keys.caps("⌥⌘N"))
        .focusable(true)
        .hover(mc.hover)
        .press(mc.press)
        .on_press(|s: &mut Molly| {
            s.close_composer_menu();
            s.new_draft();
        })
}

/// Asks for a design. An agent that can't make one has the row say so.
fn design_row(s: &Molly, k: &Kit, mc: &theme::MollyColors) -> El {
    let row = menu_row_body("menu-design", Some(&icons::PALETTE), "Design", None, false, k, mc);
    if let Some(why) = s.no_designs(s.current_thread()) {
        return hinted(row, &why).disabled(true).opacity(0.4);
    }
    hinted(row, "Make a live page on the board").focusable(true).hover(mc.hover).press(mc.press).on_press(
        |s: &mut Molly| {
            s.close_composer_menu();
            s.ask_for_design();
        },
    )
}

fn save_to_board_row(k: &Kit, mc: &theme::MollyColors) -> El {
    menu_row("menu-draft-to-board", Some(&icons::BOARD), "Save to board", None, false, k, mc, |s| {
        s.close_composer_menu();
        s.save_draft_to_board();
    })
}

/// How the agent works. An agent with its own modes (ACP: Build, Plan, Research…) lists those;
/// every other agent gets Molly's Chat and Plan.
fn build_mode_picker(s: &Molly, k: &Kit, mc: &theme::MollyColors) -> El {
    if let Some((tid, mode)) = s
        .current_thread()
        .filter(|t| !crate::agent::composer_drives_mode(&t.provider))
        .and_then(|t| t.control(ControlKind::Mode).map(|m| (t.id, m)))
    {
        let body = scrolling(col().w_full().child(control_section(tid, mode, true, false, k, mc)));
        return surface("popover-mode", MODE_W, mc, body).label("Mode");
    }
    use crate::state::InteractionMode;
    let mut body = col().w_full().padding(4.0).gap(theme::ITEM_GAP);
    for (mode, key, description) in [
        (InteractionMode::Chat, "mode-chat", "Works on the task: reads, edits and runs commands."),
        (InteractionMode::Plan, "mode-plan", "Reads and explores, then proposes a plan before changing anything."),
    ] {
        body = body.child(menu_row(key, None, mode.label(), Some(description), s.mode == mode, k, mc, move |s| {
            s.mode = mode;
            s.close_composer_menu();
        }));
    }
    surface("popover-mode", MODE_W, mc, scrolling(body)).label("Mode")
}

const MODE_W: f32 = 288.0;

fn permission_glyph(perm: Permission) -> &'static Icon {
    match perm {
        Permission::Supervised => &icons::SHIELD,
        Permission::AcceptEdits => &icons::EDIT_CHECK,
        Permission::Auto => &icons::SHIELD_CHECK,
        Permission::FullAccess => &icons::UNLOCK,
    }
}

/// The same choice from Settings, where no agent is chosen: the answers every agent has, and Claude's
/// own when it's the one in use.
pub(super) fn when_agents_ask(s: &Molly, k: &Kit, dark: bool) -> Vec<El> {
    let mc = theme::colors(dark);
    let answers = Permission::ALL.iter().copied().filter(|&p| p != Permission::Auto || s.permission == p);
    let body = col().w_full().padding(4.0).gap(theme::ITEM_GAP).children(answers.map(|perm| {
        menu_row(
            format!("ask-{perm:?}"),
            Some(permission_glyph(perm)),
            perm.label(),
            Some(perm.description()),
            s.permission == perm,
            k,
            &mc,
            move |s| {
                s.overlay = None;
                (s.permission, s.new_chat_asks) = (perm, None);
            },
        )
        .role("menuitemradio")
        .checked(s.permission == perm)
    }));
    vec![
        rune_kit::scrim("when-agents-ask-scrim", |s: &mut Molly| s.overlay = None),
        popover::anchored(
            k,
            surface("when-agents-ask-menu", 320.0, &mc, scrolling(body))
                .label("When agents ask")
                .modal(true, crate::second_press::dismiss)
                .on_any_press(crate::second_press::note_in_menu)
                .modal_secondary_repost(false)
                .focus_return("when-agents-ask"),
            &crate::pages::settings::menu_anchor("when-agents-ask"),
            Placement::BottomEnd,
            4.0,
        ),
    ]
}

fn build_permission_picker(s: &Molly, k: &Kit, mc: &theme::MollyColors) -> El {
    let mut body = col().w_full().padding(4.0).gap(2.0);
    let pi = s.composer_agent() == Some("pi");
    let codex = s.composer_agent() == Some("codex");
    let current = s.permission_for(s.asks(s.active_thread), s.composer_model());
    let most = s.current_thread().and_then(|t| s.asks_at_most(t));
    let auto = s.composer_caps().is_some_and(|m| m.auto_mode);
    for &perm in Permission::ALL {
        if perm == Permission::Auto && !auto || most.is_some_and(|most| perm > most) {
            continue;
        }
        let plan = pi && s.mode == crate::state::InteractionMode::Plan;
        if pi && (perm == Permission::AcceptEdits || (plan && perm == Permission::FullAccess)) {
            continue;
        }
        let read_only = pi && perm == Permission::Supervised;
        let key = match perm {
            Permission::Supervised => "perm-supervised",
            Permission::AcceptEdits => "perm-accept-edits",
            Permission::Auto => "perm-auto",
            Permission::FullAccess => "perm-full-access",
        };
        let chosen = current == perm || (read_only && (plan || current == Permission::AcceptEdits));
        body = body.child(
            menu_row(
                key,
                Some(permission_glyph(perm)),
                if read_only { "Read only" } else { perm.label() },
                Some(if plan {
                    "Pi can only read files in Plan mode."
                } else if read_only {
                    "Read and search files. Shell, edits and extensions stay off."
                } else {
                    match perm {
                        // Codex runs what its sandbox allows and asks for the rest.
                        Permission::Supervised if codex => {
                            "Reads files and runs read-only commands, asks for anything more"
                        }
                        Permission::AcceptEdits if codex => {
                            "Edits and runs commands in the project, asks for anything outside it"
                        }
                        _ => perm.description(),
                    }
                }),
                chosen,
                k,
                mc,
                move |s| {
                    s.set_asks(s.active_thread, perm);
                    s.close_composer_menu();
                },
            )
            .role("menuitemradio")
            .checked(chosen),
        );
    }
    if most.is_some_and(|most| most < Permission::FullAccess) {
        body = body.child(
            row().px(10.0).py(6.0).child(
                text("A subagent never does more than the chat that started it may.")
                    .font(k.ty.small)
                    .color(mc.text_muted)
                    .wrap()
                    .shrink()
                    .min_w(0.0),
            ),
        );
    }
    surface("popover-permission", 320.0, mc, scrolling(body)).label("When agents ask")
}

/// What a piece of page context is, in words for the person rather than the text the agent
/// reads: the page, the element, the words selected. Context without those lines (a diff, a
/// terminal) is shown whole.
fn facts(ctx: &crate::thread::ContextRef) -> Vec<(&'static str, String)> {
    let unquote = |t: &str| t.trim().trim_matches('"').to_owned();
    // Words from the chat, or a long paste, are the whole of it.
    if ctx.kind == ContextKind::Pasted {
        return vec![("Text", ctx.body.trim().to_owned())];
    }
    if ctx.kind == ContextKind::Selection && !ctx.body.starts_with("Browser page: ") {
        return vec![("Selection", ctx.body.clone())];
    }
    let mut out = Vec::new();
    let mut known = false;
    for line in ctx.body.lines() {
        if let Some(rest) = line.strip_prefix("Browser page: ") {
            known = true;
            match rest.rsplit_once(" (").filter(|(_, u)| u.ends_with(')')) {
                Some((title, url)) => {
                    out.push(("Page", title.to_owned()));
                    out.push(("Address", url.trim_end_matches(')').to_owned()));
                }
                None => out.push(("Address", rest.to_owned())),
            }
        } else if let Some(rest) = line.strip_prefix("Element: ") {
            known = true;
            match rest.split_once(" (`") {
                Some((label, sel)) => {
                    out.push(("Element", label.to_owned()));
                    out.push(("Selector", sel.trim_end_matches(")").trim_end_matches('`').to_owned()));
                }
                None => out.push(("Element", rest.to_owned())),
            }
        } else if let Some(rest) = line.strip_prefix("Selected text: ") {
            known = true;
            out.push(("Selection", unquote(rest)));
        } else if let Some(rest) = line.strip_prefix("Text: ") {
            known = true;
            out.push(("Text", unquote(rest)));
        }
    }
    let page =
        matches!(ctx.kind, ContextKind::Element | ContextKind::Selection | ContextKind::Page | ContextKind::Annotation);
    if !known || !page {
        out = vec![("Details", ctx.body.trim().to_owned())];
    }
    out.retain(|(_, v)| !v.is_empty());
    // What you picked comes first; the page it was on after.
    out.sort_by_key(|(label, _)| matches!(*label, "Page" | "Address"));
    out
}

/// A picture in the popover: the whole image, kept in proportion.
fn picture(s: &Molly, path: &str, mc: &theme::MollyColors) -> El {
    let image = s.picture(path, 316.0);
    rune::el()
        .key("chip-picture")
        .w_full()
        .h(176.0)
        .shrink()
        .min_h(72.0)
        .radius(theme::RADIUS_ROW)
        .fill(mc.hover)
        .pixels_fit(image.pixels(), rune::SurfaceFit::Fit)
}

/// What `facts` says of `ctx`, a part each. `shot`: its picture is on show.
fn told(ctx: &crate::thread::ContextRef, shot: bool, k: &Kit, mc: &theme::MollyColors) -> El {
    let label = |words| text(words).font(k.ty.small).color(k.c.text_muted);
    let mut list = col().w_full().gap(8.0);
    // A picture speaks for itself: its page is named, not spelled out, and a board's list of
    // places is for the agent.
    let known = |label: &str| shot && (label == "Address" || ctx.kind == ContextKind::Board);
    for (name, value) in facts(ctx).into_iter().filter(|(name, _)| !known(name)) {
        let long = matches!(name, "Text" | "Selection" | "Details");
        let mono = matches!(name, "Selector" | "Address");
        // Past this nobody reads on in a small card, and a tooltip would cover the window.
        let words = if long {
            value.char_indices().nth(LONG_READ).map_or(value.as_str(), |(cut, _)| &value[..cut])
        } else {
            &value
        };
        let shown =
            text(words.to_owned()).font(if mono { k.ty.mono } else { k.ty.ui }).color(k.c.text_base).selectable(true);
        // Where it was and its address are one line cut in the middle; what you picked wraps, and
        // scrolls once it's long.
        list = list.child(
            col().w_full().gap(2.0).children((ctx.kind != ContextKind::Pasted).then(|| label(name))).child(if long {
                col()
                    .key(format!("chip-{name}"))
                    .w_full()
                    .max_h(LONG_H)
                    .px(8.0)
                    .radius(theme::RADIUS_ROW)
                    .fill(mc.code_well)
                    .child(shown.wrap_anywhere().py(6.0))
                    .scroll(rune::ScrollSpec::default())
                    .scroll_edge_fade(2.0 * theme::GUTTER)
            } else {
                let shown = if matches!(name, "Page" | "Address" | "Selector") {
                    shown.truncate_middle()
                } else {
                    shown.wrap_anywhere().max_lines(6)
                };
                shown.help_when_truncated(streamer::plain(&value))
            }),
        );
    }
    list
}

/// How much of a long text a chip's card reads out, and how tall that gets before it scrolls.
const LONG_READ: usize = 20_000;
const LONG_H: f32 = 200.0;

/// A chip above the box, opened: what you picked or marked, the note the agent reads with it
/// (edited in place, kept as you type), and the way to take it out.
fn build_chip_editor(s: &Molly, chip: ChipRef, k: &Kit, mc: &theme::MollyColors) -> Option<(String, El)> {
    let c = &k.c;
    let head = |glyph: &'static Icon, title: &str, detail: &str| {
        row()
            .w_full()
            .gap(8.0)
            .center_y()
            .child(icon(glyph, theme::ICON_ROW).color(c.text_muted))
            .child(text(title.to_owned()).font(k.ty.ui).color(c.text_base).truncate_middle().shrink().min_w(0.0))
            .child(one_line(detail.to_owned()).font(k.ty.ui).color(c.text_muted).shrink().min_w(0.0))
    };
    // A paste starts the text below, so its first words aren't its name here.
    let about = |ctx: &crate::thread::ContextRef| {
        head(
            icons::context_icon(ctx.kind),
            if ctx.kind == ContextKind::Pasted { "Pasted text" } else { &ctx.title },
            &ctx.source,
        )
    };
    match chip {
        ChipRef::Context(n) => {
            let ctx = s.composer_context.get(n)?;
            let field = TextArea::new(&s.chip_note)
                .plain()
                .auto_grow(2, 5)
                .width(None)
                .placeholder("Tell the agent what to do about this")
                .on_edit(|s: &mut Molly| &mut s.chip_note)
                .on_change(|s: &mut Molly, _| s.sync_chip_note())
                .on_submit(|s: &mut Molly, _| s.close_composer_menu())
                .build(k)
                .key("chip-note");
            let mut body = col().child(about(ctx));
            // A marked-up screenshot is the thing you made, and so is what's on a board: show it.
            let shot = (ctx.kind == ContextKind::Annotation)
                .then(|| s.composer_files.iter().find(|f| f.image.is_some() && ctx.body.contains(&f.name)))
                .flatten()
                .map(|f| &f.path)
                .or(ctx.picture.as_ref());
            if let Some(path) = shot {
                body = body.child(picture(s, path, mc));
            }
            body = body
                .child(col().w_full().px(8.0).py(6.0).radius(theme::RADIUS_ROW).border(1.0, mc.card_edge).child(field));
            let list = told(ctx, shot.is_some(), k, mc);
            let keys = row()
                .child(
                    quiet_button("chip-remove", format!("Remove {}", streamer::plain(&ctx.title)), mc, move |s| {
                        s.remove_context(n);
                        s.close_composer_menu();
                    })
                    .child(text("Remove").font(k.ty.ui).color(c.text_base)),
                )
                .children((ctx.kind == ContextKind::Pasted).then(|| {
                    quiet_labeled("chip-unwrap", "Put in message", k, mc, move |s| {
                        s.unwrap_paste(n);
                        s.close_composer_menu();
                    })
                }))
                .child(quiet_labeled("chip-done", "Done", k, mc, |s| s.close_composer_menu()));
            Some((format!("composer-context-{n}"), chip_card(body.child(list), keys, mc)))
        }
        ChipRef::Sent { item, n } => {
            let Item::User { context, .. } = s.current_thread()?.items.get(item)? else { return None };
            let ctx = context.get(n)?;
            let note = (!ctx.note.is_empty())
                .then(|| text(ctx.note.clone()).font(k.ty.ui).color(c.text_base).wrap_anywhere().selectable(true));
            let body = col().child(about(ctx)).children(note).child(told(ctx, false, k, mc));
            let keys = row().child(quiet_labeled("chip-done", "Done", k, mc, |s| s.close_composer_menu()));
            Some((crate::pages::attachments::sent_key(s.active_thread?, item, n), chip_card(body, keys, mc)))
        }
        ChipRef::File(n) => {
            let f = s.composer_files.get(n)?;
            let path = f.path.clone();
            let (shown, gone) = (f.path.clone(), f.path.clone());
            let (glyph, what): (&'static Icon, _) = if f.image.is_some() {
                (&icons::IMAGE, "Image")
            } else if f.is_folder() {
                (&icons::FOLDER, "Folder")
            } else {
                (&icons::FILES, "File")
            };
            let mut body = col().child(head(glyph, &f.name, what));
            if f.image.is_some() {
                body = body.child(picture(s, &f.path, mc));
            }
            body = body.child(text(path.clone()).font(k.ty.mono).color(c.text_muted).wrap_anywhere().selectable(true));
            let keys = row()
                .child(
                    quiet_button("chip-remove", format!("Remove {}", f.name), mc, move |s| {
                        s.remove_attachment(&gone);
                        s.close_composer_menu();
                    })
                    .child(text("Remove").font(k.ty.ui).color(c.text_base)),
                )
                .child(quiet_labeled("chip-reveal", crate::desktop::REVEAL, k, mc, move |s| {
                    s.reveal_in_finder(&shown);
                    s.close_composer_menu();
                }));
            Some((format!("file-{path}"), chip_card(body, keys, mc)))
        }
    }
}

pub fn build(s: &Molly, kind: ComposerMenuKind, k: &Kit, dark: bool, cx: &rune::Cx<Molly>) -> Vec<El> {
    let mc = theme::colors(dark);
    let close = || scrim("composer-menu-scrim", |s: &mut Molly| s.close_composer_menu());
    if let ComposerMenuKind::Chip(chip) = kind {
        return match build_chip_editor(s, chip, k, &mc) {
            Some((anchor, panel)) => {
                let panel = panel
                    .modal(true, crate::second_press::dismiss_composer_menu)
                    .on_any_press(crate::second_press::note_in_menu);
                let (width, height) = cx.window_size();
                vec![
                    close(),
                    if height < 42.0 * theme::GUTTER {
                        // Neither over nor under its chip is there room to write: it goes over the box.
                        let room = width - 2.0 * theme::GUTTER;
                        let left = cx
                            .window_layout(&anchor)
                            .map_or(0.0, |at| at[0])
                            .min(width - theme::GUTTER - CHIP_W)
                            .max(theme::GUTTER);
                        col()
                            .key("popover-chip-place")
                            .pin(Some(left), Some(theme::GUTTER + theme::PANE_HEADER_H), None, Some(theme::GUTTER))
                            .justify_end()
                            .child(panel.max_w(room).min_h(0.0).shrink())
                    } else {
                        popover::anchored(k, panel, &anchor, Placement::TopStart, 6.0)
                            .anchored_in("below-window-chrome")
                    },
                ]
            }
            None => vec![close()],
        };
    }
    // A new chat's box sits high on the page, so its menus open under it.
    let launch = cx.layout_with("launch-project", |_| ()).is_some();
    let (anchor, placement, panel) = match kind {
        ComposerMenuKind::Chip(_) => unreachable!("handled above"),
        // It fills the window, so it hears its presses as a window does.
        ComposerMenuKind::Model => {
            return super::model_picker::build(s, k, &mc, cx)
                .into_iter()
                .map(|picker| crate::second_press::over_menu(s, picker, super::model_picker::level_with_button, cx))
                .collect();
        }
        ComposerMenuKind::Reasoning => (
            "composer-effort",
            if launch { Placement::BottomEnd } else { Placement::TopEnd },
            build_reasoning_picker(s, k, &mc),
        ),
        ComposerMenuKind::Mode => (
            "composer-mode",
            if launch { Placement::BottomStart } else { Placement::TopStart },
            build_mode_picker(s, k, &mc),
        ),
        ComposerMenuKind::Add => {
            ("composer-add", if launch { Placement::BottomStart } else { Placement::TopStart }, build_add(s, k, &mc))
        }
        ComposerMenuKind::Drafts => (
            "composer-drafts",
            if launch { Placement::BottomEnd } else { Placement::TopEnd },
            build_drafts(
                s,
                cx.layout_with("draft-new", |_| ()).is_none() && s.draft_protection(s.active_thread).is_none(),
                k,
                &mc,
            ),
        ),
        ComposerMenuKind::Environment if launch => {
            ("launch-project", Placement::BottomStart, build_environment_picker(s, k, &mc))
        }
        ComposerMenuKind::Environment => (
            // A local chat's opened from the plus, which is still there.
            if crate::pages::composer::quiet_place(s).is_some() { "composer-add" } else { "composer-env" },
            Placement::TopStart,
            build_environment_picker(s, k, &mc),
        ),
        ComposerMenuKind::Permission => (
            if crate::pages::composer::quiet_permission(s) { "composer-add" } else { "permission" },
            if launch { Placement::BottomStart } else { Placement::TopStart },
            build_permission_picker(s, k, &mc),
        ),
    };
    vec![
        scrim("composer-menu-scrim", |s: &mut Molly| s.close_composer_menu()),
        popover::anchored(
            k,
            panel
                .children(crate::second_press::cover(s))
                .modal(true, crate::second_press::dismiss_composer_menu)
                .on_any_press(crate::second_press::note_in_menu),
            anchor,
            placement,
            6.0,
        )
        .anchored_in("below-window-chrome"),
    ]
}

#[cfg(test)]
mod tests {
    use super::facts;
    use crate::thread::{ContextKind, ContextRef};

    #[test]
    fn a_picked_element_reads_as_words_with_what_you_picked_first() {
        let body = "Browser page: google - Google Search (https://www.google.com/search?q=a)\nElement: textarea \"Search\" (`textarea#q`)\nText: \"google\"";
        let got = facts(&ContextRef::new(ContextKind::Element, "t", "google.com", body));
        let labels: Vec<_> = got.iter().map(|(l, _)| *l).collect();
        assert_eq!(labels, ["Element", "Selector", "Text", "Page", "Address"]);
        assert_eq!(got[1].1, "textarea#q");
        assert_eq!(got[4].1, "https://www.google.com/search?q=a");
    }

    #[test]
    fn other_context_is_shown_whole() {
        let got = facts(&ContextRef::new(ContextKind::Diff, "a.rs", "v1", "+ added\n- removed"));
        assert_eq!(got, [("Details", "+ added\n- removed".to_owned())]);
    }
}
