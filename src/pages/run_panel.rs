//! The composer keeps one bounded area for the workflow and, on a board, the messages that wait. The plan and the agents at
//! work have theirs on the box itself (`progress.rs`).
use super::chat::tiny_key;
use crate::icons;
use crate::state::Molly;
use crate::streamer::one_line;
use crate::theme::{self, MollyColors};
use crate::thread::{RunPanel, Thread};
use rune::{El, ScrollSpec, col, icon, row};
use rune_kit::Kit;

fn followups(s: &Molly, t: &Thread, busy: bool, k: &Kit, mc: &MollyColors) -> El {
    let id = t.id;

    let mut list = col().w_full();
    for (i, draft) in t.followups.iter().enumerate() {
        let preview = crate::drafts::first_words(&draft.text, &draft.attachments, &draft.context)
            .unwrap_or_else(|| "Queued message".into());
        let n = i + 1;
        let attached = draft.attachments.len() + draft.context.len();
        let label = if attached == 0 {
            format!("Edit message {n}: {preview}")
        } else {
            format!("Edit message {n}: {preview}, {attached} attached")
        };
        let mut line = row().w_full().h(32.0).px(theme::GUTTER).center_y().child(
            row()
                .key(format!("queue-edit-{i}"))
                .role("button")
                .label(crate::streamer::plain(&label))
                .help("Edit in composer")
                .focusable(true)
                .grow(1.0)
                .min_w(0.0)
                .h(28.0)
                .gap(theme::GUTTER)
                .px(theme::GUTTER)
                .center_y()
                .radius(theme::RADIUS_ROW)
                .hover(mc.hover)
                .press(mc.press)
                .on_press(move |s: &mut Molly| s.edit_followup(id, i))
                .child(one_line(preview).font(k.ty.ui).color(mc.text).grow(1.0).min_w(0.0))
                .children(super::attachments::small_row(s, &draft.attachments, &draft.context, k, mc)),
        );
        if i > 0 {
            line = line.child(tiny_key(
                format!("queue-up-{i}"),
                &icons::CHEVRON_UP,
                format!("Move message {n} up"),
                k,
                mc,
                move |s| {
                    if let Some(t) = s.threads.iter_mut().find(|t| t.id == id && i < t.followups.len()) {
                        t.followups.swap(i, i - 1);
                        t.touch();
                    }
                },
            ));
        }
        if t.remote.is_none() && (busy || i == 0) {
            line = line.child(tiny_key(
                format!("queue-send-{i}"),
                &icons::PLAY,
                if busy { format!("Send message {n} now") } else { "Resume queue".into() },
                k,
                mc,
                move |s| s.send_followup(id, i),
            ));
        }
        list = list.child(line.child(tiny_key(
            format!("queue-remove-{i}"),
            &icons::CLOSE,
            format!("Remove message {n}"),
            k,
            mc,
            move |s| s.remove_followup(id, i),
        )));
    }
    list
}

pub fn build(s: &Molly, t: &Thread, k: &Kit, mc: &MollyColors) -> Option<El> {
    use crate::workflow::Phase;
    use RunPanel::*;
    // In the chat itself they stand under the answer (`waiting.rs`).
    let queued = if s.board_showing() { t.followups.len() } else { 0 };
    let workflow = t.workflow.as_ref().filter(|w| !matches!(w.phase, Phase::Ready | Phase::Complete));
    if queued == 0 && workflow.is_none() {
        return None;
    }

    let id = t.id;
    // Borderless keys with a glyph each, so queue and workflow tell apart at a
    // glance; what goes out with the message (chips) has a border, and these do not.
    let action = |key: &'static str, glyph: &'static rune::Icon, label: String| {
        row()
            .key(key)
            .role("button")
            .label(label.clone())
            .focusable(true)
            .h(28.0)
            .px(theme::GUTTER)
            .gap(6.0)
            .center_y()
            .radius(theme::RADIUS_ROW)
            .hover(mc.hover)
            .press(mc.press)
            .child(icon(glyph, 14.0).color(mc.text_muted))
            .child(one_line(label).font(k.ty.ui).color(mc.text_muted).shrink().min_w(0.0))
    };
    let toggle = |key, glyph, panel, label| {
        let open = t.panel == Some(panel);
        action(key, glyph, label)
            .expanded(open)
            .child(crate::shell::turned(
                &icons::CHEVRON_DOWN,
                if open { std::f32::consts::PI } else { 0.0 },
                k,
                mc.text_muted,
            ))
            .on_press(move |s: &mut Molly| {
                if let Some(t) = s.threads.iter_mut().find(|t| t.id == id) {
                    t.panel = (!open).then_some(panel);
                }
            })
    };
    let busy = s.turn_running(id);
    // The keys' own padding starts at the box's, so their glyphs stand over its words.
    let mut head = row().w_full().px(theme::GUTTER).center_y().flex_wrap().gap(2.0);
    if queued > 0 {
        let status = if busy && t.queue_access.is_some() || t.queue_later.is_some() { "queued" } else { "paused" };
        head = head.child(toggle(
            "queue-toggle",
            &icons::CLOCK,
            Queue,
            format!("{queued} message{} {status}", if queued == 1 { "" } else { "s" }),
        ));
    }
    if let Some(w) = workflow {
        head = head.child(
            action("chat-workflow", &icons::LAYERS, w.status(s.settings.use_24h_time))
                .help("Open workflows")
                .min_w(0.0)
                .shrink()
                .on_press(|s: &mut Molly| s.overlay = Some(crate::state::Overlay::Workflows)),
        );
    }
    let mut line = col().key("run-panel").w_full().child(head);
    let (section, body) = match t.panel {
        Some(Queue) if queued > 0 => ("queue", followups(s, t, busy, k, mc)),
        _ => return Some(line),
    };
    let mut details = col()
        .key(format!("run-details-{id}-{section}"))
        .w_full()
        .max_h(theme::RUN_DETAILS_H)
        .child(body)
        .scroll(ScrollSpec::default());
    if k.motion.control != rune::Spring::NONE {
        details = details.transition(rune::Transition::opacity());
    }
    line = line.child(details);
    Some(line)
}
