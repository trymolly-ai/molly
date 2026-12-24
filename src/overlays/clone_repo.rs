//! Clone from GitHub palette: one borderless search/URL bar over compact repository rows,
//! transitioning cleanly into a focused live progress card while cloning.

use std::rc::Rc;

use rune::{El, Key, KeyEvent, ScrollSpec, Tx, col, el, icon, row};
use crate::streamer::{self, one_line, text};
use rune_kit::{Kit, Skeleton, Spinner, TextInput};

use super::dialogs;
use crate::github_clone::{
    CloneChoice, CloneProgress, RepoListState, active_target, display_path, effective_clone_dir, matching_choices,
};
use crate::state::{Molly, Overlay};
use crate::{icons, theme};

const INPUT_KEY: &str = "clone-repo-input";
const LIST_KEY: &str = "clone-repo-list";
const PICKER_W: f32 = 520.0;
const PROGRESS_W: f32 = 440.0;
const BAR_H: f32 = 4.0;

fn step_selection(current: usize, len: usize, key: &Key) -> Option<usize> {
    if len == 0 {
        return None;
    }
    match key {
        Key::Down => Some((current + 1) % len),
        Key::Up => Some((current + len - 1) % len),
        Key::Home => Some(0),
        Key::End => Some(len - 1),
        _ => None,
    }
}

pub fn build(s: &Molly, k: &Kit, dark: bool) -> El {
    let mc = theme::colors(dark);
    let (card, width) = if let Some(progress) = &s.clone_repo.cloning {
        (build_progress_card(progress, k, &mc), PROGRESS_W)
    } else {
        (build_picker_card(s, k, &mc), PICKER_W)
    };
    let [left, width] = dialogs::over_page(width, theme::SETTINGS_PAD);

    let place = col()
        .key("clone-repo-scrim")
        .pin(Some(0.0), Some(0.0), Some(0.0), Some(0.0))
        .items_start()
        .pl(left)
        .pb(theme::SETTINGS_PAD)
        .pt(96.0)
        .on_press(|s: &mut Molly| s.overlay = None);
    crate::motion::dialog(place, mc.scrim, card.w(width))
}

fn split_repo_name(label: &str, k: &Kit, mc: &theme::MollyColors, medium: bool) -> El {
    let font = if medium { k.ty.ui_medium } else { k.ty.ui };
    if let Some((owner, repo)) = label.split_once('/')
        && !owner.contains(':')
    {
        row()
            .center_y()
            .grow(1.0)
            .shrink()
            .min_w(0.0)
            .child(text(format!("{owner}/")).font(k.ty.ui).color(mc.text_muted))
            .child(one_line(repo.to_owned()).font(font).color(k.c.text_base).shrink().min_w(0.0))
    } else {
        row()
            .center_y()
            .grow(1.0)
            .shrink()
            .min_w(0.0)
            .child(one_line(label.to_owned()).font(font).color(k.c.text_base).shrink().min_w(0.0))
    }
}

fn build_progress_card(progress: &CloneProgress, k: &Kit, mc: &theme::MollyColors) -> El {
    let frac = progress.fraction.unwrap_or(0.04).clamp(0.03, 1.0);
    let track_w = PROGRESS_W - 32.0;
    let fill = el()
        .key("clone-bar-fill")
        .w(frac * track_w)
        .h(BAR_H)
        .radius(BAR_H / 2.0)
        .fill(mc.primary_key);

    let indicator = if let Some(f) = progress.fraction {
        text(format!("{}%", (f * 100.0).round() as u32))
            .key("clone-progress-pct")
            .font(k.ty.small.features("'tnum' 1"))
            .color(mc.text_muted)
    } else {
        Spinner::new().size(14.0).color(mc.text_muted).build(k).key("clone-progress-spinner")
    };

    let heading = row()
        .key("clone-progress-head")
        .w_full()
        .gap(8.0)
        .center_y()
        .child(icon(&icons::GITHUB, 14.0).color(mc.text_muted).a11y_hidden())
        .child(split_repo_name(&progress.label, k, mc, true))
        .child(indicator);

    let bar_label = match progress.fraction {
        Some(f) => format!("{}, {}%", progress.phase, (f * 100.0).round() as u32),
        None => progress.phase.clone(),
    };
    let bar = row()
        .key("clone-progress-bar")
        .role("progressbar")
        .label(bar_label)
        .w_full()
        .h(BAR_H)
        .radius(BAR_H / 2.0)
        .fill(mc.card_edge)
        .child(fill);

    let mut status_row = row()
        .key("clone-progress-status")
        .w_full()
        .gap(theme::GUTTER)
        .center_y()
        .role("status")
        .child(
            one_line(progress.phase.clone())
                .font(k.ty.small)
                .color(mc.text_muted)
                
                .grow(1.0)
                .min_w(0.0),
        );
    if !progress.detail.is_empty() {
        status_row = status_row.child(
            text(progress.detail.clone())
                .key("clone-progress-detail")
                .font(k.ty.small.features("'tnum' 1"))
                .color(mc.text_muted),
        );
    }

    let dest = display_path(&progress.dest);
    let footer = row()
        .key("clone-progress-footer")
        .w_full()
        .h(44.0)
        .px(12.0)
        .gap(8.0)
        .center_y()
        .border_sides([1.0, 0.0, 0.0, 0.0], mc.card_edge)
        .child(icon(&icons::FOLDER, 14.0).color(mc.text_muted).a11y_hidden())
        .child(
            text(dest)
                .key("clone-repo-dest")
                .font(k.ty.small)
                .color(mc.text_muted)
                .truncate_middle()
                .grow(1.0)
                .shrink()
                .min_w(0.0),
        )
        .child(dialogs::quiet_labeled("clone-repo-cancel", "Cancel", k, mc, |s| {
            s.cancel_clone_github();
        }));

    col()
        .key("clone-progress-dialog")
        .role("dialog")
        .label(streamer::plain(&format!("Cloning {}", progress.label)))
        .modal(true, crate::second_press::dismiss)
        .on_any_press(crate::second_press::note)
        .min_h(0.0)
        .shrink()
        .radius(theme::RADIUS_PANEL)
        .fill(mc.popover_bg)
        .border(1.0, mc.card_edge)
        .box_shadow(mc.elevation.modal_contact)
        .box_shadow(mc.elevation.modal_ambient)
        .on_press(|_: &mut Molly| {})
        .child(
            col()
                .key("clone-progress-body")
                .w_full()
                .px(16.0)
                .py(16.0)
                .gap(12.0)
                .child(heading)
                .child(bar)
                .child(status_row),
        )
        .child(footer)
}

fn build_picker_card(s: &Molly, k: &Kit, mc: &theme::MollyColors) -> El {
    let c = &k.c;
    let state = &s.clone_repo;
    let choices = Rc::new(matching_choices(state));
    let n = choices.len();
    let sel = if n == 0 { 0 } else { state.sel.min(n - 1) };
    let nav = choices.clone();

    let mut search_builder = TextInput::new(&state.query)
        .plain()
        .leading_icon(&icons::GITHUB)
        .leading_icon_size(14.0)
        .width(None)
        .placeholder("Search your GitHub repositories, or paste a URL")
        .label("Search your GitHub repositories, or paste a URL")
        .active_descendant(choices.get(sel).map(CloneChoice::key))
        .on_edit(|s: &mut Molly| &mut s.clone_repo.query)
        .on_change(|s: &mut Molly, tx| {
            s.clone_repo.sel = 0;
            s.clone_repo.error = None;
            s.clone_repo.existing_path = None;
            tx.scroll_to_instant(LIST_KEY, 0.0, 0.0);
        })
        .on_key(move |s: &mut Molly, ev: &KeyEvent, tx: &mut Tx| {
            if ev.mods.cmd || ev.mods.alt || ev.mods.ctrl {
                return false;
            }
            let Some(next) = step_selection(s.clone_repo.sel, n, &ev.key) else {
                return false;
            };
            s.clone_repo.sel = next;
            s.clone_repo.error = None;
            s.clone_repo.existing_path = None;
            tx.scroll_into_view(nav[next].key());
            true
        })
        .on_submit(|s: &mut Molly, _| s.submit_clone_github());

    if !state.query.text.is_empty() {
        search_builder = search_builder.trailing(crate::shell::clear_field(
            INPUT_KEY,
            "Clear repository search",
            k,
            |s, tx| {
                s.clone_repo.query.clear();
                s.clone_repo.sel = 0;
                s.clone_repo.error = None;
                s.clone_repo.existing_path = None;
                tx.scroll_to_instant(LIST_KEY, 0.0, 0.0);
            },
        ));
    }

    let search = search_builder
        .build(k)
        .key(INPUT_KEY)
        .radius(theme::RADIUS_ROW)
        .focus_visible_within_ring(1.0, -1.0, c.border_focus)
        .focus_within_ring_except("clone-repo-input-clear-button");

    let header = row()
        .key("clone-picker-header")
        .w_full()
        .h(theme::PANE_HEADER_H)
        .pl(6.0)
        .pr(12.0)
        .gap(6.0)
        .center_y()
        .border_sides([0.0, 0.0, 1.0, 0.0], mc.card_edge)
        .child(search.grow(1.0))
        .child(
            row()
                .key("clone-repo-refresh")
                .role("button")
                .label("Refresh repositories")
                .help("Refresh GitHub repository list")
                .focusable(true)
                .size(28.0, 28.0)
                .center()
                .radius(theme::RADIUS_ROW)
                .hover(mc.hover)
                .press(mc.press)
                .on_press(|s: &mut Molly| s.refresh_github_repos())
                .child(if state.refreshing {
                    Spinner::new().size(14.0).color(mc.text_muted).build(k)
                } else {
                    icon(&icons::REFRESH, 14.0).color(mc.text_muted)
                }),
        )
        // As in the palette: the way out while there's nothing to clear.
        .children(s.clone_repo.query.text.is_empty().then(|| crate::shortcuts::keycaps(&["Esc"], k, mc)));

    let list_inner = if !choices.is_empty() {
        let rows: Vec<El> = choices
            .iter()
            .enumerate()
            .map(|(i, choice)| choice_row(choice, i, i == sel, k, mc))
            .collect();
        col()
            .w_full()
            .padding(4.0)
            .role("listbox")
            .label("GitHub repositories")
            .children(rows)
    } else if matches!(state.repos, RepoListState::Idle | RepoListState::Loading) {
        skeleton_rows(k, mc)
    } else {
        let message = match &state.repos {
            RepoListState::Ready(repos) if repos.is_empty() => {
                "No repositories found. Paste owner/repo or a URL above to clone.".to_owned()
            }
            RepoListState::Ready(_) => format!(
                "No repositories matching “{}”. Enter owner/repo or a URL to clone directly.",
                state.query.text.trim()
            ),
            RepoListState::Unavailable(why) => why.clone(),
            RepoListState::Idle | RepoListState::Loading => String::new(),
        };
        col()
            .w_full()
            .py(28.0)
            .px(theme::SETTINGS_PAD)
            .center()
            .role("status")
            .child(text(message).font(k.ty.small).color(mc.text_muted).wrap())
    };

    let list = col()
        .key(LIST_KEY)
        .w_full()
        .max_h(10.0 * theme::PICKER_ROW_H + 4.0)
        .min_h(0.0)
        .shrink()
        .child(list_inner)
        .scroll(ScrollSpec::default());

    let target_now = active_target(state);
    let base_dir = effective_clone_dir(&s.settings.clone_dir);
    let preview_path = match &target_now {
        Some(t) => base_dir.join(&t.folder_name),
        None => base_dir.clone(),
    };
    let preview_text = display_path(&preview_path);

    let dest_picker = row()
        .key("clone-repo-choose-dir")
        .role("button")
        .label(streamer::plain(&format!("Clone into {preview_text}")))
        .help("Change destination folder")
        .focusable(true)
        .h(28.0)
        .px(8.0)
        .gap(6.0)
        .center_y()
        .radius(theme::RADIUS_ROW)
        .shrink()
        .min_w(0.0)
        .hover(mc.hover)
        .press(mc.press)
        .on_press_tx(move |_: &mut Molly, tx| {
            let options = rune::FileDialogOptions {
                title: "Choose folder for cloned repositories".into(),
                ..Default::default()
            };
            tx.open_folder(options, |s: &mut Molly, picked, _| {
                if s.overlay != Some(Overlay::CloneRepo) {
                    return;
                }
                match picked {
                    Ok(Some(path)) => s.set_clone_dir(&path),
                    Ok(None) => {}
                    Err(e) => s.pick_folder_without_portal(
                        "Choose folder for cloned repositories",
                        e.to_string(),
                        |s, path| {
                            if s.overlay == Some(Overlay::CloneRepo) {
                                s.set_clone_dir(&path);
                            }
                        },
                    ),
                }
            });
        })
        .child(icon(&icons::FOLDER, 14.0).color(mc.text_muted))
        .child(
            text(preview_text)
                .key("clone-repo-dest")
                .font(k.ty.small)
                .color(mc.text_muted)
                .truncate_middle()
                .shrink()
                .min_w(0.0),
        );

    let clone_btn = if target_now.is_some() {
        dialogs::primary_btn("clone-repo-submit", "Clone", false, k, mc, |s| s.submit_clone_github())
    } else {
        dialogs::primary_shell("clone-repo-submit", "Clone".to_owned(), false, k, mc)
            .opacity(0.45)
            .disabled(true)
    };

    let footer = row()
        .key("clone-picker-footer")
        .w_full()
        .h(44.0)
        .px(8.0)
        .gap(8.0)
        .center_y()
        .border_sides([1.0, 0.0, 0.0, 0.0], mc.card_edge)
        .child(dest_picker)
        .child(row().grow(1.0).min_w(0.0))
        .child(clone_btn);

    let mut dialog = col()
        .key("clone-repo-dialog")
        .role("dialog")
        .label("Clone from GitHub")
        .modal(true, crate::second_press::dismiss)
        .on_any_press(crate::second_press::note)
        .min_h(0.0)
        .shrink()
        .radius(theme::RADIUS_PANEL)
        .fill(mc.popover_bg)
        .border(1.0, mc.card_edge)
        .box_shadow(mc.elevation.modal_contact)
        .box_shadow(mc.elevation.modal_ambient)
        .on_press(|_: &mut Molly| {})
        .child(header)
        .child(list);

    if let Some(err) = &state.error {
        let mut alert = row()
            .key("clone-picker-error")
            .w_full()
            .px(14.0)
            .py(8.0)
            .gap(8.0)
            .center_y()
            .border_sides([1.0, 0.0, 0.0, 0.0], mc.card_edge)
            .child(
                text(err.clone())
                    .role("alert")
                    .font(k.ty.small)
                    .color(mc.danger_text)
                    .wrap()
                    .grow(1.0)
                    .min_w(0.0),
            );
        if state.existing_path.is_some() {
            alert = alert.child(dialogs::quiet_labeled(
                "clone-repo-open-existing",
                "Open folder",
                k,
                mc,
                |s| s.open_existing_clone_folder(),
            ));
        }
        dialog = dialog.child(alert);
    }

    dialog.child(footer)
}

fn skeleton_rows(k: &Kit, mc: &theme::MollyColors) -> El {
    // Match real row geometry (14pt icon slot + varied owner/repo bar widths, tapered opacity)
    // so the list lands with zero layout shift.
    const SPEC: &[(f32, f32)] = &[
        (152.0, 1.0),
        (124.0, 0.90),
        (176.0, 0.78),
        (138.0, 0.64),
        (162.0, 0.48),
        (118.0, 0.34),
    ];
    let rows: Vec<El> = SPEC
        .iter()
        .enumerate()
        .map(|(i, &(bar_w, alpha))| {
            row()
                .key(format!("clone-skel-{i}"))
                .w_full()
                .h(theme::PICKER_ROW_H - theme::ITEM_GAP)
                .my(theme::ITEM_GAP / 2.0)
                .px(10.0)
                .gap(8.0)
                .center_y()
                .opacity(alpha)
                .child(Skeleton::new().circle(14.0).color(mc.hover).build(k))
                .child(Skeleton::new().size(bar_w, 12.0).radius(theme::RADIUS_MARK).color(mc.hover).build(k))
        })
        .collect();
    col()
        .key("clone-repo-skeleton")
        .w_full()
        .padding(4.0)
        .role("status")
        .label("Loading GitHub repositories")
        .busy(true)
        .children(rows)
}

fn choice_row(
    choice: &CloneChoice,
    index: usize,
    highlighted: bool,
    k: &Kit,
    mc: &theme::MollyColors,
) -> El {
    let c = &k.c;
    let key = choice.key();
    let target = choice.target();

    let (glyph, a11y_label, help_text, name_el, trail) = match choice {
        CloneChoice::Direct(t) => (
            &icons::GITHUB,
            format!("Clone {}", t.label),
            format!("Clone {} into {}", t.label, t.folder_name),
            row()
                .gap(4.0)
                .center_y()
                .grow(1.0)
                .shrink()
                .min_w(0.0)
                .child(text("Clone").font(k.ty.ui).color(mc.text_muted))
                .child(one_line(t.label.clone()).font(k.ty.ui).color(c.text_base).shrink().min_w(0.0)),
            Some(if t.github_slug.is_some() { "GitHub" } else { "Git URL" }),
        ),
        CloneChoice::Repo(r) => {
            let help = if r.description.is_empty() {
                String::new()
            } else {
                format!("{} — {}", r.name_with_owner, r.description)
            };
            (
                if r.is_private { &icons::LOCK } else { &icons::GITHUB },
                r.name_with_owner.clone(),
                help,
                split_repo_name(&r.name_with_owner, k, mc, false),
                r.is_private.then_some("Private"),
            )
        }
    };

    let mut r = row()
        .key(key)
        .role("option")
        .a11y_selected(highlighted)
        .label(streamer::plain(&a11y_label))
        .help(streamer::plain(&help_text))
        .focusable(true)
        .w_full()
        .h(theme::PICKER_ROW_H - theme::ITEM_GAP)
        .my(theme::ITEM_GAP / 2.0)
        .px(10.0)
        .gap(8.0)
        .center_y()
        .radius(theme::RADIUS_ROW)
        .hover(mc.hover)
        .press(mc.press)
        .on_press(move |s: &mut Molly| {
            s.clone_repo.sel = index;
            s.clone_repo.error = None;
            s.clone_repo.existing_path = None;
        })
        .on_double_press(move |s: &mut Molly| {
            s.clone_repo.sel = index;
            if let Some(t) = target.clone() {
                s.start_clone_target(t);
            }
        })
        .child(icon(glyph, 14.0).color(if highlighted { mc.text } else { mc.text_muted }).a11y_hidden())
        .child(name_el);

    if highlighted {
        r = r.fill(mc.selected);
    }
    if let Some(tag) = trail {
        r = r.child(text(tag).font(k.ty.small).color(mc.text_muted));
    }
    r
}
