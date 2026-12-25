//! Right-click menus for the sidebar's chats and projects and the lists in Settings, opened where the pointer was (or
//! under the row, from the Menu key or Shift+F10). The chat menu's rows are the chat header's
//! menu too, so a chat offers the same actions wherever it's asked.

use crate::streamer::text;
use rune::{El, col, el};
use rune_kit::{Kit, Placement, popover, scrim};

use super::context_menus::{card, copy_row, divider, menu_row};
use super::dialogs::{primary_btn, question, secondary_btn};
use crate::row_actions::{RowTarget, chat_markdown};
use crate::state::{Molly, Overlay};
use crate::{icons, theme};

const MENU_W: f32 = 216.0;
const POINT_KEY: &str = "row-menu-point";

/// The actions on one chat, in the order both its menus list them; on several when it's
/// one of the chats selected together.
pub fn chat_items(s: &Molly, id: usize, from_header: bool, k: &Kit, mc: &theme::MollyColors) -> Option<El> {
    let t = s.threads.iter().find(|t| t.id == id)?;
    let targets = s.chat_targets(id);
    let snooze = if from_header { Overlay::HeaderSnoozeMenu(id) } else { Overlay::SnoozeMenu(id) };
    if targets.len() > 1 {
        return Some(bulk_items(s, id, targets, snooze, k, mc));
    }
    let pinned = t.pinned;
    // In the project's own folder, these are on the project's menu.
    let of_project =
        |path: &String| t.project.is_some_and(|pid| s.projects.iter().any(|p| p.id == pid && p.path == *path));
    let folder = s.chat_folder_path(id).filter(|path| !of_project(path));
    let mut body = col().w_full().gap(0.0);
    // A working chat can be stopped from here, without opening it.
    if s.turn_running(id) {
        let shortcut = (s.active_thread == Some(id)).then(|| s.settings.keys.now("⌘.")).flatten();
        body = body.child(menu_row(
            "chat-menu-stop",
            &icons::STOP,
            "Stop agent",
            shortcut,
            false,
            false,
            k,
            mc,
            move |s| {
                s.overlay = None;
                s.stop_chat(id);
            },
        ));
    }
    body = body
        .child(menu_row("chat-menu-rename", &icons::PENCIL, "Rename chat", None, false, false, k, mc, move |s| {
            s.begin_rename(id)
        }))
        .child(menu_row(
            "chat-menu-pin",
            &icons::PIN,
            if pinned { "Unpin chat" } else { "Pin chat" },
            None,
            false,
            false,
            k,
            mc,
            move |s| s.pin_chats(&[id], !pinned),
        ));
    if s.can_mark_unread(t) {
        body = body.child(menu_row(
            "chat-menu-unread",
            &icons::CIRCLE,
            "Mark as unread",
            None,
            false,
            false,
            k,
            mc,
            move |s| s.mark_unread(id),
        ));
    }
    if s.can_compact(t) {
        body = body.child(menu_row(
            "chat-menu-compact",
            &icons::LAYERS,
            "Compact conversation",
            None,
            false,
            false,
            k,
            mc,
            move |s| {
                s.overlay = None;
                s.compact_thread(id);
            },
        ));
    }
    body = body
        .children(s.can_dock(&[id]).then(|| {
            menu_row(
                "chat-menu-split",
                &icons::WORKSPACE_RIGHT,
                "Open beside this chat",
                None,
                false,
                false,
                k,
                mc,
                move |s| {
                    s.overlay = None;
                    s.dock_chats(&[id], crate::panes::Edge::Right);
                },
            )
        }))
        .child(
            menu_row("chat-menu-window", &icons::EXTERNAL, "Open in a new window", None, false, false, k, mc, |_| {})
                .on_press_tx(move |s: &mut Molly, tx: &mut rune::Tx| {
                    s.overlay = None;
                    crate::pages::chat::open_chat_window(s, tx, id);
                }),
        );
    if let Some(path) = folder {
        let reveal = path.clone();
        body = body
            .child(menu_row(
                "chat-menu-terminal",
                &icons::TERMINAL,
                "Open terminal here",
                None,
                false,
                false,
                k,
                mc,
                move |s| s.open_terminal_for_chat(id),
            ))
            .child(menu_row(
                "chat-menu-finder",
                &icons::FOLDER,
                crate::desktop::REVEAL,
                None,
                false,
                false,
                k,
                mc,
                move |s| s.reveal_in_finder(&reveal),
            ))
            .child(copy_row(s, "chat-menu-copy-path", &icons::FILES, "Copy folder path", k, mc, move |_| {
                Some(path.clone())
            }));
    }
    if !t.items.is_empty() {
        if from_header && !s.board_showing() {
            body = body.child(menu_row(
                "chat-menu-find",
                &icons::SEARCH,
                "Find in this chat",
                Some("⌘F"),
                false,
                false,
                k,
                mc,
                |s| s.find_asked = true,
            ));
        }
        body = body.child(copy_row(s, "chat-menu-copy", &icons::CODE_FILE, "Copy chat as Markdown", k, mc, move |s| {
            s.threads.iter().find(|t| t.id == id).map(chat_markdown)
        }));
    }
    body = body.child(divider(mc));
    if t.snoozed_until.is_some() {
        body = body.child(menu_row(
            "chat-menu-wake",
            &icons::BELL,
            "Wake chat now",
            None,
            false,
            false,
            k,
            mc,
            move |s| s.wake_chats(&[id]),
        ));
    } else if t.settled {
        body = body.child(menu_row(
            "chat-menu-back",
            &icons::UNDO,
            "Bring back to Recent",
            None,
            false,
            false,
            k,
            mc,
            move |s| s.settle_chats(&[id], false),
        ));
    }
    Some(
        body.child(opens(
            menu_row("chat-menu-snooze", &icons::CLOCK, "Snooze", None, false, false, k, mc, move |s| {
                s.overlay = Some(snooze)
            }),
            k,
            mc,
        ))
        .child(menu_row("chat-menu-archive", &icons::ARCHIVE, "Archive chat", None, false, false, k, mc, move |s| {
            s.request_archive(vec![id])
        }))
        .child(menu_row(
            "chat-menu-delete",
            &icons::TRASH,
            "Delete chat",
            None,
            false,
            true,
            k,
            mc,
            move |s| s.request_delete_thread(id),
        )),
    )
}

/// A menu row that opens to more rows.
fn opens(line: El, k: &Kit, mc: &theme::MollyColors) -> El {
    line.expanded(false).child(crate::shell::disclosure(false, k, mc.text_muted))
}

/// The menu for several chats chosen together: each action names how many it touches.
fn bulk_items(s: &Molly, id: usize, targets: Vec<usize>, snooze: Overlay, k: &Kit, mc: &theme::MollyColors) -> El {
    let n = targets.len();
    let chosen: Vec<&crate::thread::Thread> = s.threads.iter().filter(|t| targets.contains(&t.id)).collect();
    let all_pinned = chosen.iter().all(|t| t.pinned);
    let all_settled = chosen.iter().all(|t| t.settled);
    let (t1, t2, t3, t4, t5) = (targets.clone(), targets.clone(), targets.clone(), targets.clone(), targets.clone());
    col()
        .w_full()
        .gap(0.0)
        .child(menu_row(
            "chats-menu-pin",
            &icons::PIN,
            format!("{} {n} chats", if all_pinned { "Unpin" } else { "Pin" }),
            None,
            false,
            false,
            k,
            mc,
            move |s| s.pin_chats(&t1, !all_pinned),
        ))
        .children(s.can_dock(&targets).then(|| {
            let ids = targets.clone();
            menu_row(
                "chats-menu-split",
                &icons::WORKSPACE_RIGHT,
                format!("Open {n} chats beside this one"),
                None,
                false,
                false,
                k,
                mc,
                move |s| {
                    s.overlay = None;
                    s.dock_chats(&ids, crate::panes::Edge::Right);
                },
            )
        }))
        .child(menu_row(
            "chats-menu-unread",
            &icons::CIRCLE,
            format!("Mark {n} chats unread"),
            None,
            false,
            false,
            k,
            mc,
            move |s| s.mark_chats_unread(&t2),
        ))
        .child(menu_row(
            "chats-menu-title",
            &icons::SPARKLE,
            format!("Regenerate {n} titles"),
            None,
            false,
            false,
            k,
            mc,
            move |s| {
                for &id in &t4 {
                    s.regenerate_title(id);
                }
                s.selected_chats.clear();
            },
        ))
        .child(divider(mc))
        .children(all_settled.then(|| {
            menu_row(
                "chats-menu-back",
                &icons::UNDO,
                format!("Bring back {n} chats"),
                None,
                false,
                false,
                k,
                mc,
                move |s| s.settle_chats(&t3, false),
            )
        }))
        .child(opens(
            menu_row(
                "chats-menu-snooze",
                &icons::CLOCK,
                format!("Snooze {n} chats"),
                None,
                false,
                false,
                k,
                mc,
                move |s| s.overlay = Some(snooze),
            ),
            k,
            mc,
        ))
        .child(menu_row(
            "chats-menu-archive",
            &icons::ARCHIVE,
            format!("Archive {n} chats"),
            None,
            false,
            false,
            k,
            mc,
            move |s| s.request_archive(t5.clone()),
        ))
        .child(menu_row(
            "chats-menu-delete",
            &icons::TRASH,
            format!("Delete {n} chats"),
            None,
            false,
            true,
            k,
            mc,
            move |s| s.request_delete_chats(id),
        ))
}

/// How long to snooze a chat (or the chats chosen with it), where its menu was. Settled is snoozed
/// with no time to come back, so it ends the list.
pub fn snooze_menu(s: &Molly, id: usize, from_header: bool, k: &Kit, dark: bool) -> Vec<El> {
    let mc = theme::colors(dark);
    let now = crate::clock::now();
    let targets = s.chat_targets(id);
    let what = if targets.len() == 1 { "chat".to_owned() } else { format!("{} chats", targets.len()) };
    let settled = s.threads.iter().filter(|t| targets.contains(&t.id)).all(|t| t.settled);
    let mut body = col().w_full().gap(0.0);
    for choice in crate::chat_org::SnoozeFor::ALL {
        let until = choice.until(now, &crate::clock::Local);
        body = body.child(
            menu_row(choice.key(), None, choice.label(), None, false, false, k, &mc, move |s| {
                let targets = s.chat_targets(id);
                s.snooze_chats(&targets, until);
            })
            .label(format!("Snooze {}", choice.label().to_lowercase())),
        );
    }
    if !settled {
        body = body.child(divider(&mc)).child(
            menu_row("snooze-settle", None, format!("Settle {what}"), None, false, false, k, &mc, move |s| {
                let targets = s.chat_targets(id);
                s.settle_chats(&targets, true);
            })
            .help("Keep it under Settled in the sidebar"),
        );
    }
    if from_header {
        let anchor = "thread-menu-trigger";
        vec![
            scrim("snooze-menu-scrim", |s: &mut Molly| s.overlay = None),
            popover::anchored(
                k,
                card("snooze-menu-card", MENU_W, theme::RADIUS_PANEL, &mc, body).label("Snooze").focus_return(anchor),
                anchor,
                Placement::BottomStart,
                6.0,
            ),
        ]
    } else {
        point_menu(s, "snooze-menu-card", MENU_W, body, k, &mc)
    }
}

/// Asks before deleting the chats chosen together.
pub fn confirm_delete_chats(s: &Molly, id: usize, k: &Kit, dark: bool) -> El {
    let mc = theme::colors(dark);
    let targets = s.chat_targets(id);
    let n = targets.len();
    let body = text("Their messages can’t be brought back.").font(k.ty.ui).color(k.c.text_muted).wrap();
    let footer = rune::row()
        .gap(8.0)
        .child(secondary_btn("confirm-del-chats-cancel", "Cancel", k, &mc, |s| s.overlay = None))
        .child(primary_btn("confirm-del-chats-ok", "Delete chats", true, k, &mc, move |s| s.delete_chats(&targets)));
    question("dialog-delete-chats", format!("Delete {n} chats?"), 400.0, k, &mc, body, footer)
}

/// Asks before archiving `Molly::archive_pending`, and says when that stops a running turn.
pub fn confirm_archive(s: &Molly, k: &Kit, dark: bool) -> El {
    let mc = theme::colors(dark);
    let ids = &s.archive_pending;
    let n = ids.len();
    let busy = ids.iter().filter(|&&id| s.chat_busy(id)).count();
    let title = match n {
        1 => {
            let name =
                s.threads.iter().find(|t| t.id == ids[0]).map_or_else(|| "this chat".to_owned(), |t| t.title.clone());
            format!("Archive “{name}”?")
        }
        n => format!("Archive {n} chats?"),
    };
    let body = match (n, busy) {
        (1, 0) => "It waits under Archived chats in Settings.".to_owned(),
        (_, 0) => "They wait under Archived chats in Settings.".to_owned(),
        (1, _) => "Its agent is still working. Archiving stops the running turn.".to_owned(),
        (_, 1) => "One of them is still working. Archiving stops its running turn.".to_owned(),
        (_, b) => format!("{b} of them are still working. Archiving stops their running turns."),
    };
    let body = text(body).font(k.ty.ui).color(k.c.text_muted).wrap();
    let label = if n == 1 { "Archive chat" } else { "Archive chats" };
    let footer = rune::row()
        .gap(8.0)
        .child(secondary_btn("confirm-archive-cancel", "Cancel", k, &mc, |s| {
            s.archive_pending.clear();
            s.overlay = None;
        }))
        .child(primary_btn("confirm-archive-ok", label, busy > 0, k, &mc, |s| s.confirm_archive()));
    question("dialog-confirm-archive", title, 400.0, k, &mc, body, footer)
}

/// A menu card at `Molly::menu_at`, over a scrim.
pub(super) fn point_menu(
    s: &Molly,
    key: &'static str,
    width: f32,
    body: El,
    k: &Kit,
    mc: &theme::MollyColors,
) -> Vec<El> {
    let (x, y) = s.menu_at;
    vec![
        scrim("row-menu-scrim", |s: &mut Molly| s.overlay = None),
        el().key(POINT_KEY).absolute(x, y).size(0.0, 0.0).unmirrored().a11y_hidden(),
        popover::anchored(k, card(key, width, theme::RADIUS_PANEL, mc, body), POINT_KEY, Placement::BottomStart, 2.0)
            .anchored_in("below-window-chrome"),
    ]
}

fn project_items(s: &Molly, pid: usize, k: &Kit, mc: &theme::MollyColors) -> Option<El> {
    let p = s.projects.iter().find(|p| p.id == pid)?;
    let exists = s.project_away(pid).is_none() && s.project_folders.there(&p.path);
    let path = p.path.clone();
    let reveal = p.path.clone();
    let mut body = col()
        .w_full()
        .gap(0.0)
        .child(menu_row("project-menu-new-chat", &icons::NEW_CHAT, "New chat", None, false, false, k, mc, move |s| {
            s.new_chat_in_project(pid)
        }))
        .child(menu_row("project-menu-rename", &icons::PENCIL, "Rename project", None, false, false, k, mc, move |s| {
            s.begin_project_rename(pid)
        }))
        .child(divider(mc));
    if exists {
        body = body
            .child(menu_row(
                "project-menu-terminal",
                &icons::TERMINAL,
                "Open terminal here",
                None,
                false,
                false,
                k,
                mc,
                move |s| s.open_terminal_for_project(pid),
            ))
            .child(menu_row(
                "project-menu-finder",
                &icons::FOLDER,
                crate::desktop::REVEAL,
                None,
                false,
                false,
                k,
                mc,
                move |s| s.reveal_in_finder(&reveal),
            ));
    }
    Some(
        body.child(copy_row(s, "project-menu-copy-path", &icons::FILES, "Copy folder path", k, mc, move |_| {
            Some(path.clone())
        }))
        .child(divider(mc))
        .child(menu_row(
            "project-menu-remove",
            &icons::TRASH,
            "Remove project",
            None,
            false,
            true,
            k,
            mc,
            move |s| s.request_remove_project(pid),
        )),
    )
}

/// What can be done with an archived chat, which its row only shows once it's pointed at.
fn archived_items(id: usize, k: &Kit, mc: &theme::MollyColors) -> El {
    col()
        .w_full()
        .child(menu_row("archived-menu-restore", &icons::UNDO, "Restore chat", None, false, false, k, mc, move |s| {
            s.overlay = None;
            s.restore_thread(id);
        }))
        .child(menu_row("archived-menu-delete", &icons::TRASH, "Delete chat", None, false, true, k, mc, move |s| {
            s.request_delete_thread(id)
        }))
}

/// What can be done with a chat's own copy.
fn copy_items(s: &Molly, id: usize, k: &Kit, mc: &theme::MollyColors) -> El {
    let chat = s.threads.iter().any(|t| t.id == id);
    col()
        .w_full()
        .children(chat.then(|| {
            menu_row("copy-menu-open", &icons::EXTERNAL, "Open chat", None, false, false, k, mc, move |s| {
                crate::worktrees::open_chat_of(s, id)
            })
        }))
        .children(crate::worktrees::folder_of(s, id).map(|folder| {
            menu_row("copy-menu-reveal", &icons::FOLDER, crate::desktop::REVEAL, None, false, false, k, mc, move |s| {
                s.reveal_in_finder(&folder)
            })
        }))
        .children(crate::worktrees::may_remove(s, id).then(|| {
            menu_row("copy-menu-remove", &icons::TRASH, "Remove copy", None, false, true, k, mc, move |s| {
                s.overlay = None;
                s.remove_worktree(id);
            })
        }))
}

pub fn build(s: &Molly, target: RowTarget, k: &Kit, dark: bool) -> Vec<El> {
    let mc = theme::colors(dark);
    let body = match target {
        RowTarget::Chat(id) => chat_items(s, id, false, k, &mc),
        RowTarget::Project(pid) => project_items(s, pid, k, &mc),
        RowTarget::Archived(id) => Some(archived_items(id, k, &mc)),
        RowTarget::Copy(id) => Some(copy_items(s, id, k, &mc)),
    };
    let Some(body) = body else {
        return Vec::new();
    };
    point_menu(s, "row-menu-card", MENU_W, body, k, &mc)
}

/// Asks before taking a project out of the sidebar, and says what stays.
pub fn confirm_remove_project(s: &Molly, pid: usize, k: &Kit, dark: bool) -> El {
    let mc = theme::colors(dark);
    let name = s.projects.iter().find(|p| p.id == pid).map(|p| p.name.clone()).unwrap_or_else(|| "this project".into());
    let body = text("Its folder and its chats stay as they are. Open the folder again to bring it back.")
        .font(k.ty.ui)
        .color(k.c.text_muted)
        .wrap();
    let footer = rune::row()
        .gap(8.0)
        .child(secondary_btn("confirm-remove-project-cancel", "Cancel", k, &mc, |s| s.overlay = None))
        .child(primary_btn("confirm-remove-project-ok", "Remove project", true, k, &mc, move |s| {
            s.remove_project(pid)
        }));
    question("dialog-remove-project", format!("Remove “{name}” from Molly?"), 400.0, k, &mc, body, footer)
}
