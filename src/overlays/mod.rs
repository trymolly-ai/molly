//! Modal overlays, natively anchored popovers (rune_kit::popover::anchored),
//! dialogs, and toast notifications.

mod add_account;
mod board_design;
mod board_menus;
mod clone_repo;
mod command_palette;
pub(crate) mod composer_menus;
pub(crate) mod context_menus;
pub(crate) mod dialogs;
#[cfg(test)]
mod fit_tests;
mod github_sign_in;
pub mod model_picker;
mod pr_create;
pub(crate) mod profile_picture;
mod put_on_github;
#[cfg(test)]
mod reader_tests;
mod row_menus;
pub mod toast;
mod update;
mod workflows;

use rune::El;
use rune_kit::Kit;

use crate::state::{Molly, Overlay};

#[cfg(target_os = "linux")]
pub fn open_native_popup(s: &mut Molly, req: rune::PopupMenuRequest, tx: &mut rune::Tx) {
    s.native_popup = Some((tx.window_key().map(str::to_owned), req));
}

#[cfg(target_os = "linux")]
pub fn native_popup(s: &Molly, k: &Kit, window: Option<&str>) -> Vec<El> {
    let mut layer = Vec::new();
    if let Some((key, req)) = &s.native_popup
        && key.as_deref() == window
        && req.is_open()
    {
        rune_kit::Menu::from_popup_menu("native-popup", req, |s: &mut Molly, picked, tx: &mut rune::Tx| {
            s.native_popup = None;
            tx.resolve_popup_menu(picked);
        })
        .build_overlay(k, &mut layer);
    }
    layer
}

/// `page` is the left edge and the width of what the window is showing beside its sidebar.
pub fn build(s: &Molly, k: &Kit, dark: bool, page: [f32; 2], cx: &rune::Cx<Molly>) -> Vec<El> {
    let Some(ov) = s.overlay else {
        return Vec::new();
    };
    dialogs::PAGE.set((page, cx.window_size().0));
    match ov {
        Overlay::AddAccount(provider) => vec![add_account::build(s, provider, k, dark)],
        Overlay::Agents { send } => vec![crate::onboarding::sheet::build(s, send, k, dark)],
        Overlay::CommandPalette => vec![command_palette::build(s, k, dark)],
        Overlay::Workflows => vec![workflows::build(s, k, dark)],
        Overlay::EditWorkflow(id) => vec![workflows::editor(s, id, k, dark)],
        Overlay::RemoveWorkflow(id) => vec![workflows::remove(id, k, dark)],
        Overlay::ComposerMenu(kind) => composer_menus::build(s, kind, k, dark, cx),
        Overlay::SettingMenu(choice) => crate::pages::settings::choice_menu(s, choice, k, dark),
        Overlay::WhenAgentsAskMenu => composer_menus::when_agents_ask(s, k, dark),
        Overlay::BackdropMenu(choice) => context_menus::backdrop_choice(s, choice, k, dark),
        Overlay::Answers(at) => context_menus::answers(s, at, k, dark),
        Overlay::ThreadMenu => context_menus::thread_menu(s, k, dark),
        Overlay::FileMenu => context_menus::file_menu(s, k, dark),
        Overlay::MergeMethod => context_menus::merge_method(s, k, dark),
        Overlay::PrActions => context_menus::pr_actions(s, k, dark),
        Overlay::SidebarSortMenu => context_menus::sidebar_sort_menu(s, k, dark),
        Overlay::AddProjectMenu(anchor) => context_menus::add_project_menu(anchor, k, dark),
        Overlay::ChangedFiles => crate::reviewed::files_menu(s, k, dark),
        Overlay::ChangesScope => context_menus::changes_scope(s, k, dark),
        Overlay::HelpMenu => context_menus::help_menu(s, k, dark),
        Overlay::ConfirmDelete(id) => vec![dialogs::confirm_delete(s, id, k, dark)],
        Overlay::ConfirmQuit => vec![dialogs::confirm_quit(k, dark)],
        Overlay::ConfirmArchive => vec![row_menus::confirm_archive(s, k, dark)],
        Overlay::Update => vec![update::build(s, k, dark)],
        Overlay::ProfilePicture(anchor) => profile_picture::build(s, anchor, k, dark),
        Overlay::ConfirmRemoveWorktree(id) => vec![crate::worktrees::confirm_remove(s, id, k, dark)],
        Overlay::TrustFolder => vec![crate::trust::ask(s, k, dark)],
        Overlay::CommitFiles => crate::git_actions::commit_files(s, k, dark),
        Overlay::GitHubSignIn => vec![github_sign_in::build(s, k, dark)],
        Overlay::CreatePr => vec![pr_create::build(s, k, dark)],
        Overlay::PutOnGitHub => vec![put_on_github::build(s, k, dark)],
        Overlay::RowMenu(target) => row_menus::build(s, target, k, dark),
        Overlay::BoardAdd => board_menus::add(s, k, dark),
        Overlay::BoardChats => board_menus::chats(s, k, dark),
        Overlay::BoardMenu => board_menus::here(s, k, dark),
        Overlay::BoardMore => board_menus::more(s, k, dark),
        Overlay::BoardZoom => board_menus::zoom(s, k, dark),
        Overlay::BoardStyle => board_menus::style(s, k, dark),
        Overlay::BoardAdjust => board_design::adjust(s, k, dark),
        Overlay::BoardColor => board_design::color(s, k, dark),
        Overlay::BoardLook => board_design::look(s, k, dark),
        Overlay::BoardPart => board_design::part(s, k, dark),
        Overlay::BoardVersions => board_design::versions(s, k, dark),
        Overlay::SnoozeMenu(id) => row_menus::snooze_menu(s, id, false, k, dark),
        Overlay::HeaderSnoozeMenu(id) => row_menus::snooze_menu(s, id, true, k, dark),
        Overlay::ConfirmDeleteChats(id) => vec![row_menus::confirm_delete_chats(s, id, k, dark)],
        Overlay::ConfirmRemoveProject(pid) => vec![row_menus::confirm_remove_project(s, pid, k, dark)],
        Overlay::CiLog => vec![ci_log(s, k, dark)],
        Overlay::CloneRepo => vec![clone_repo::build(s, k, dark)],
    }
}

/// A check's CI log in a dialog: the log text, scrollable, with a way out.
fn ci_log(s: &Molly, k: &Kit, dark: bool) -> El {
    let mc = crate::theme::colors(dark);
    let Some(log) = &s.ci_log else { return rune::col() };
    let run = crate::links::run_id(&log.url).unwrap_or_default();
    let (message, output) = match &log.result {
        None => ("Reading the log from GitHub", false),
        Some(Err(why)) => (why.as_str(), false),
        Some(Ok(out)) if out.trim().is_empty() => {
            ("GitHub returned no output for this check. Open it to see the full run.", false)
        }
        Some(Ok(out)) => (out.as_str(), true),
    };
    let body = rune::col()
        .key(format!("ci-output-{}", log.request))
        .w_full()
        .max_h(460.0)
        .shrink()
        .min_h(0.0)
        .child(crate::streamer::prose(
            rune::text(message.to_owned())
                .font(if output { k.ty.mono } else { k.ty.ui })
                .color(k.c.text_base)
                .selectable(true)
                .wrap(),
            "ci-log",
            message,
        ))
        .scroll(rune::ScrollSpec::default());
    let mut footer = rune::row().gap(crate::theme::GUTTER);
    if matches!(log.result, Some(Err(_))) {
        let url = log.url.clone();
        footer =
            footer.child(dialogs::secondary_btn("ci-log-retry", "Retry log", k, &mc, move |s| s.show_check_log(&url)));
    }
    let url = log.url.clone();
    footer = footer.child(dialogs::secondary_btn("ci-open", "Open check", k, &mc, move |s| {
        s.overlay = None;
        s.open_link_later(url.clone());
    }));
    dialogs::modal_frame("ci-log-dialog", format!("Check log · run {run}"), 720.0, k, &mc, body, footer)
}
