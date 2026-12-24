//! What checkpoints add to the screen: the Changes head's scope picker
//! and its empty state, and a message's Restore files action.

use crate::streamer::{self, text};
use rune::{El, icon, row};
use rune_kit::Kit;

use crate::state::{Molly, Overlay};
use crate::{icons, theme};

/// The branch is the all-changes scope. Never imply a choice without a checkpoint.
pub fn scope_control(s: &Molly, k: &Kit, mc: &theme::MollyColors) -> El {
    let enabled = s.latest_checkpoint().is_some();
    let turn = enabled && s.checkpoints.turn_scope;
    let open = s.overlay == Some(Overlay::ChangesScope);
    // Git calls it HEAD when a commit is checked out and not a branch.
    let loose = s.rail_branch == "HEAD";
    let branch = if loose { "No branch" } else { s.rail_branch.as_str() };
    let scope = if turn { "Last message" } else { "All changes" };
    let name = if turn || branch.is_empty() { scope } else { branch };
    let help = if loose {
        format!("{scope}. To commit, switch to a branch first.")
    } else if branch.is_empty() {
        scope.to_owned()
    } else {
        format!("{scope} on {branch}")
    };
    let trigger = row()
        .key("changes-scope")
        .h(28.0)
        .px(6.0)
        .gap(6.0)
        .min_w(28.0)
        .shrink()
        .center_y()
        .label(streamer::plain(&help))
        .help(streamer::plain(&help))
        .child(text(name.to_owned()).font(k.ty.ui_compact).color(mc.text).truncate_middle().shrink().min_w(0.0));
    if !enabled {
        return trigger;
    }
    trigger
        .role("button")
        .expanded(open)
        .focusable(true)
        .radius(theme::RADIUS_ROW)
        .fill(if open { mc.selected } else { mc.transparent })
        .hover(mc.hover)
        .press(mc.press)
        .on_press_tx(move |s: &mut Molly, tx| {
            s.toggle_overlay(Overlay::ChangesScope);
            tx.focus(if turn { "changes-scope-turn" } else { "changes-scope-all" }, true);
        })
        .child(icon(&icons::CHEVRON_DOWN, 12.0).color(mc.text_muted))
}

/// The Changes tab with nothing changed since the last message: a way back to all changes.
pub fn turn_empty(s: &Molly, k: &Kit, mc: &theme::MollyColors) -> Option<El> {
    s.turn_target()?;
    let all = crate::overlays::dialogs::quiet_labeled("changes-show-all", "Show all changes", k, mc, |s| {
        s.set_turn_scope(false)
    });
    Some(crate::pages::empty::empty("No changes since your last message", None, Some(all), k).key("changes-turn-empty"))
}

/// A message's Restore files action, shown while the message is hovered or the action has focus.
pub fn restore_button(thread_id: usize, item: usize, busy: bool, k: &Kit, mc: &theme::MollyColors) -> El {
    let b = row()
        .key(format!("msg-{item}-restore"))
        .role("button")
        .label("Restore files to before this message")
        .help(if busy { "Wait for the agent to finish" } else { "Restore files" })
        .size(28.0, 28.0)
        .radius(theme::RADIUS_ROW)
        .center()
        .child(icon(&icons::RESTORE, 14.0).color(k.c.text_muted).opacity(if busy { 0.4 } else { 1.0 }));
    let b = if busy {
        b.disabled(true)
    } else {
        b.focusable(true)
            .hover(mc.hover)
            .press(mc.press)
            .on_press(move |s: &mut Molly| s.restore_message(thread_id, item))
    };
    b.group_opacity(0.0, 1.0)
}
