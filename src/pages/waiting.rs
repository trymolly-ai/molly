//! The messages written while an agent works. Each one stands in the chat at once, outlined, under
//! the answer it waits for, and fills in where it is as its turn starts.

use rune::{El, Tx, col, icon, row};
use rune_kit::Kit;

use crate::icons;
use crate::state::Molly;
use crate::streamer;
use crate::theme::{self, MollyColors};
use crate::thread::Thread;

const KEY: f32 = 28.0;

pub(super) fn messages(s: &Molly, t: &Thread, k: &Kit, mc: &MollyColors) -> Vec<El> {
    (0..t.followups.len()).map(|n| message(s, t, n, k, mc)).collect()
}

/// A message has left the line. With another in its place the keyboard stays there, else it's back
/// where that chat's next one is written.
fn keep_keyboard(s: &Molly, id: usize, n: usize, tx: &mut Tx) {
    if s.threads.iter().find(|t| t.id == id).is_some_and(|t| t.followups.len() <= n) {
        let own_window = tx.window_key().is_some_and(|key| s.detached.contains_key(key));
        let writes = match s.active_thread {
            _ if own_window => "detached-composer-input".into(),
            Some(open) if open == id => crate::browser::COMPOSER_KEY.into(),
            _ => format!("pane-{id}-composer-input"),
        };
        hand_over(writes, tx);
    }
}

/// Gives the keyboard to `key` in the window that was pressed, if that's what pressed it.
fn hand_over(key: String, tx: &mut Tx) {
    if tx.focus_visible() {
        tx.focus_when_shown(key, true);
    }
}

fn message(s: &Molly, t: &Thread, n: usize, k: &Kit, mc: &MollyColors) -> El {
    let (id, draft) = (t.id, &t.followups[n]);
    let busy = s.turn_running(id);
    // Stopped, undone or opened again: nothing sends it until you do.
    let resets = t.queue_later.is_some();
    let held = !resets && (!busy || t.queue_access.is_none());
    let when = if held {
        "Not sent yet"
    } else if n == 0 && resets {
        "Sends when the usage limit resets"
    } else if n == 0 {
        "Sends when this answer is done"
    } else {
        "Sends after the message above"
    };
    let says = crate::drafts::first_words(&draft.text, &draft.attachments, &draft.context)
        .unwrap_or_else(|| "Your message".into());

    let named = |key: &str, what: &str| {
        row()
            .key(format!("waiting-{id}-{n}-{key}"))
            .role("button")
            .label(streamer::plain(&format!("{what}: {says}")))
            .focusable(true)
            .h(KEY)
            .min_w(KEY)
            .radius(theme::RADIUS_ROW)
            .center()
            .hover(mc.hover)
            .press(mc.press)
    };
    let small = |key: &str, what: &'static str, glyph| {
        named(key, what).help(what).child(icon(glyph, theme::ICON_ROW).color(mc.text_muted))
    };
    let send = move |s: &mut Molly, tx: &mut Tx| {
        s.send_followup(id, n);
        keep_keyboard(s, id, n, tx);
    };
    let sends = t.remote.is_none() && (busy || n == 0);
    let mut tools = row().key(format!("waiting-{id}-{n}-tools")).gap(2.0).center_y().shrink_by(0.0);
    // Its words go back to the chat box, which a chat beside the open one doesn't have.
    if s.active_thread == Some(id) {
        tools =
            tools.child(small("edit", "Edit", &icons::PENCIL).on_press(move |s: &mut Molly| s.edit_followup(id, n)));
    }
    if n > 0 {
        tools = tools.child(small("up", "Move up", &icons::ARROW_UP).on_press_tx(move |s: &mut Molly, tx| {
            if let Some(t) = s.threads.iter_mut().find(|t| t.id == id && n < t.followups.len()) {
                t.followups.swap(n, n - 1);
                t.touch();
                // The keyboard goes up with it, so a second press doesn't bring it back down.
                if n > 1 {
                    hand_over(format!("waiting-{id}-{}-up", n - 1), tx);
                } else if s.active_thread == Some(id) {
                    hand_over(format!("waiting-{id}-0-edit"), tx);
                }
            }
        }));
    }
    if sends && !held {
        tools = tools.child(small("send", "Send now", &icons::STEER).on_press_tx(send));
    }
    let tools = tools
        .child(small("remove", "Remove", &icons::CLOSE).on_press_tx(move |s: &mut Molly, tx| {
            s.remove_followup(id, n);
            keep_keyboard(s, id, n, tx);
        }))
        .group_opacity(0.0, 1.0);
    // The first one held says what to do about it, without a pointer over it.
    let send = (sends && held && n == 0).then(|| {
        named("send", "Send")
            .px(theme::GUTTER)
            .child(rune::text("Send").font(k.ty.ui_medium).color(mc.text))
            .on_press_tx(send)
    });

    let words = (!draft.text.is_empty()).then(|| {
        super::timeline::said_words(
            s,
            format!("waiting-{id}-{n}-words"),
            &format!("{id}/waiting/{n}"),
            &draft.text,
            k,
            mc,
        )
        .help(when)
        .border(1.0, mc.box_edge)
    });
    let tiles = super::attachments::waiting(s, &format!("waiting-{id}-{n}"), &draft.attachments, &draft.context, k, mc);
    let line = row().w_full().center_y().gap(4.0).justify_end().child(tools).children(send);
    let message = col()
        .key(format!("waiting-{id}-{n}"))
        .role("group")
        .label(format!("Your message. {when}"))
        .w_full()
        .gap(theme::GUTTER)
        .hover_group();
    match (tiles, words) {
        (Some(tiles), None) => message.child(line.child(tiles)),
        (tiles, words) => {
            message.children(tiles.map(|tiles| row().w_full().justify_end().child(tiles))).child(line.children(words))
        }
    }
}
