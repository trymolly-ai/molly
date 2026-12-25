//! The list of workflows, and the dialogs that edit and remove one.

use super::dialogs::{modal_frame, primary_btn, question, quiet_labeled};
use crate::pages::chat::icon_key;
use crate::segmented::{self, SegOption};
use crate::state::{Molly, Overlay, Permission, Route};
use crate::streamer::{self, one_line, text};
use crate::thread::Thread;
use crate::workflow::{Phase, Workflow};
use crate::{icons, theme};
use rune::{El, ScrollSpec, col, icon, row};
use rune_kit::{Kit, TextArea};
use std::rc::Rc;

/// More workflows or steps than this and a list builds only the rows near the ones on screen.
const LONG_LIST: usize = 64;

const EDITOR_W: f32 = 520.0;
/// Its two switches, in a card wide enough for them.
const SWITCH_W: f32 = 280.0;

/// What the editor needs above and below its steps, with the room it keeps from the window's edges.
const AROUND_STEPS: f32 = 350.0;

/// One step of the editor: its number, its prompt, and its controls.
fn step_line(s: &Molly, id: usize, i: usize, k: &Kit, mc: &theme::MollyColors) -> El {
    let e = &s.workflow_editor;
    let Some(prompt) = e.steps.get(i) else { return col() };
    let shape = e.shape;
    let n = i + 1;
    let field = TextArea::new(prompt)
        .label(format!("Step {n}"))
        .placeholder(if i == 0 { "Describe what the agent does first" } else { "Describe what happens next" })
        .width(None)
        .auto_grow(1, 6)
        .return_inserts_newline(true)
        .reveal_caret_on_focus(true)
        .on_edit(move |s: &mut Molly| s.workflow_editor.step(shape, i))
        .on_change(|s: &mut Molly, _| s.workflow_editor.error = None)
        .on_submit(move |s: &mut Molly, _| s.save_workflow(id))
        .build(k)
        .key(format!("workflow-step-{i}"));
    let mut line = row()
        .key(format!("workflow-line-{i}"))
        .w_full()
        .center_y()
        .gap(8.0)
        .child(text(n.to_string()).w(16.0).font(k.ty.ui).color(k.c.text_muted))
        .child(field.grow(1.0).shrink().min_w(0.0));
    if e.steps.len() > 1 {
        let control = |key: &str, glyph, label| icon_key(format!("workflow-{key}-{i}"), glyph, label, k, mc);
        line = line.child(
            row()
                .gap(2.0)
                .child(if i == 0 {
                    row().size(24.0, 24.0)
                } else {
                    control("up", &icons::CHEVRON_UP, format!("Move step {n} up")).on_press_tx(
                        move |s: &mut Molly, tx| {
                            if s.workflow_editor.move_up(shape, i) {
                                tx.focus(
                                    if i > 1 { format!("workflow-up-{}", i - 1) } else { "workflow-step-0".into() },
                                    false,
                                );
                            }
                        },
                    )
                })
                .child(control("remove", &icons::CLOSE, format!("Remove step {n}")).on_press_tx(
                    move |s: &mut Molly, tx| {
                        let e = &mut s.workflow_editor;
                        if e.remove(shape, i) {
                            tx.focus(format!("workflow-step-{}", i.min(e.steps.len() - 1)), false);
                        }
                    },
                )),
        );
    }
    line
}

pub fn editor(s: &Molly, id: usize, k: &Kit, dark: bool) -> El {
    let mc = theme::colors(dark);
    let e = &s.workflow_editor;
    let c = &k.c;
    let mut steps = col().w_full().py(4.0).gap(8.0);
    if e.steps.len() > LONG_LIST {
        let k = k.clone();
        steps = steps.key("workflow-lines").growth(rune::GrowthSpec::default()).virtual_rows(
            e.steps.len(),
            40.0,
            |_: &Molly, i| format!("workflow-row-{i}").into(),
            move |s: &Molly, i| step_line(s, id, i, &k, &theme::colors(dark)),
        );
    } else {
        for i in 0..e.steps.len() {
            steps = steps.child(step_line(s, id, i, k, &mc));
        }
    }
    // Side by side with their names where there's room, and under them with large text.
    let track = SWITCH_W.min(super::dialogs::over_page(EDITOR_W, super::dialogs::INSET)[1] - 32.0);
    let cadence = segmented::build(
        "workflow-cadence",
        "Repeat after completion",
        &[
            SegOption { key: "wf-once", label: "Once" },
            SegOption { key: "wf-hour", label: "Every hour" },
            SegOption { key: "wf-day", label: "Every day" },
        ],
        e.cadence,
        28.0,
        Some(track),
        k,
        dark,
        |s, i| s.workflow_editor.cadence = i,
    );
    let gate = segmented::build(
        "workflow-gate",
        "Between steps",
        &[SegOption { key: "wf-review", label: "Review first" }, SegOption { key: "wf-auto", label: "Automatic" }],
        usize::from(!e.review),
        28.0,
        Some(track),
        k,
        dark,
        |s, i| s.workflow_editor.review = i == 0,
    );
    // The steps give way first, down to two of them. In a window shorter than that, all of it scrolls.
    let steps_h = (s.viewport.get().1 - AROUND_STEPS).clamp(84.0, 260.0);
    let choice = |label: &'static str, control| {
        row()
            .key(label)
            .w_full()
            .center_y()
            .flex_wrap()
            .gap(theme::GUTTER)
            .child(text(label).font(k.ty.ui).color(c.text_base).grow(1.0))
            .child(control)
    };
    let body = col()
        .gap(12.0)
        // As wide as the card, so nothing cuts the ring around a field.
        .mx(-16.0)
        .px(16.0)
        .shrink()
        .min_h(0.0)
        .child(
            col()
                .key("workflow-steps")
                .w_full()
                .max_h(steps_h)
                .shrink_by(0.0)
                .child(steps)
                .scroll(ScrollSpec::default()),
        )
        .child(
            row().w_full().child(
                row()
                    .key("workflow-add")
                    .role("button")
                    .label("Add step")
                    .focusable(true)
                    .h(28.0)
                    .px(theme::GUTTER)
                    .center_y()
                    .gap(4.0)
                    .radius(theme::RADIUS_ROW)
                    .hover(mc.hover)
                    .press(mc.press)
                    .on_press_tx(|s: &mut Molly, tx| {
                        s.workflow_editor.add();
                        tx.focus_when_shown(format!("workflow-step-{}", s.workflow_editor.steps.len() - 1), false);
                        tx.scroll_to_bottom_instant("workflow-steps");
                    })
                    .child(icon(&icons::PLUS, 14.0).color(mc.text_muted))
                    .child(text("Add step").font(k.ty.ui).color(mc.text)),
            ),
        )
        .children((e.steps.len() > 1).then(|| choice("Between steps", gate)))
        .child(choice("Repeat", cadence))
        .child(
            text(if e.cadence == 0 {
                "The agent works in this chat and asks first."
            } else {
                "The agent asks first. It runs again after it finishes, while Molly is open."
            })
            .key("workflow-access")
            .font(k.ty.small)
            .color(c.text_muted)
            .wrap(),
        )
        .children(
            s.threads.iter().find(|t| t.id == id).and_then(|t| t.workflow.as_ref()).filter(|w| e.starts_over(w)).map(
                |_| {
                    text("Saving starts again from step 1.")
                        .key("workflow-restarts")
                        .font(k.ty.small)
                        .color(c.text_muted)
                        .wrap()
                },
            ),
        )
        // A window too short for all of it scrolls, and what saves it stays in sight.
        .scroll(ScrollSpec::default());
    // Why it wasn't saved stays in sight too, by the button that was pressed.
    let error = e.error.as_ref().map(|error| {
        text(error.clone()).key("workflow-error").font(k.ty.ui).color(mc.danger_text).wrap().shrink_by(0.0)
    });
    let body = col().w_full().gap(12.0).shrink().min_h(0.0).child(body).children(error);
    let footer = row()
        .gap(8.0)
        .flex_wrap()
        .justify_end()
        .shrink()
        .min_w(0.0)
        .child(quiet_labeled(
            "workflow-cancel",
            if e.changed() { "Discard changes" } else { "Cancel" },
            k,
            &mc,
            move |s| {
                s.discard_workflow_edits(id);
                s.overlay = Some(Overlay::Workflows);
            },
        ))
        .child(primary_btn("workflow-save", "Save workflow", false, k, &mc, move |s| s.save_workflow(id)));
    let title = s.threads.iter().find(|t| t.id == id).map(|t| t.title.as_str()).unwrap_or_default();
    modal_frame("workflow-editor", format!("Workflow · {title}"), EDITOR_W, k, &mc, body, footer)
}

/// One workflow: its name and state, what it waits for, and its steps when open.
fn workflow_row(s: &Molly, t: &Thread, w: &Workflow, k: &Kit, mc: &theme::MollyColors) -> El {
    let c = &k.c;
    let id = t.id;
    let mut actions = row().gap(4.0).center_y();
    let action = |name: &'static str, f: fn(&mut Molly, usize)| {
        quiet_labeled(format!("wf-{name}-{id}"), name, k, mc, move |s| f(s, id))
    };
    match w.phase {
        Phase::Running | Phase::Joining => actions = actions.child(action("Stop", Molly::stop_workflow)),
        Phase::Scheduled(_) => {
            actions = actions.child(action("Pause schedule", |s, id| {
                if let Some(t) = s.threads.iter_mut().find(|t| t.id == id) {
                    if let Some(w) = &mut t.workflow {
                        w.phase = Phase::Ready;
                    }
                    t.touch();
                }
            }))
        }
        // The automatic next step waits for the chat.
        Phase::Review if w.waiting => {
            actions = actions.child(action("Pause", |s, id| {
                if let Some(t) = s.threads.iter_mut().find(|t| t.id == id) {
                    if let Some(w) = &mut t.workflow {
                        w.waiting = false;
                    }
                    t.touch();
                }
            }))
        }
        phase => {
            let label = match phase {
                Phase::Review => "Run next step",
                Phase::Ready if w.cursor > 0 => "Run next step",
                Phase::Interrupted => "Retry step",
                _ => "Run now",
            };
            actions = actions.child(quiet_labeled(format!("wf-run-{id}"), label, k, mc, move |s| {
                s.open_chat(id);
                s.run_step(id);
            }));
        }
    }
    let expanded = s.expanded_workflow == Some(id);
    let repeat = w.repeats().map(|r| format!(" · {r}")).unwrap_or_default();
    let unsaved = if s.workflow_unsaved(id) { " · Unsaved changes" } else { "" };
    let status = w.status(s.settings.use_24h_time);
    let detail = format!("{} · {status}{repeat}{unsaved}", crate::agent::provider_name(&w.provider));
    let toggle = row()
        .key(format!("wf-summary-{id}"))
        .role("button")
        .expanded(expanded)
        .label(streamer::plain(&format!("{} · {detail}", t.title)))
        .help(streamer::plain(&format!("{} · {detail}", t.title)))
        .focusable(true)
        .grow(1.0)
        .min_w(0.0)
        .h(theme::SETTINGS_ROW)
        .center_y()
        .gap(theme::GUTTER)
        .px(theme::GUTTER)
        .radius(theme::RADIUS_ROW)
        .hover(mc.hover)
        .press(mc.press)
        .on_press(move |s: &mut Molly| s.expanded_workflow = (!expanded).then_some(id))
        .child(crate::shell::disclosure(expanded, k, mc.text_muted))
        .child(
            col()
                .grow(1.0)
                .min_w(0.0)
                .gap(2.0)
                .child(one_line(t.title.clone()).font(k.ty.ui_medium).color(mc.text).min_w(0.0))
                .child(one_line(detail).font(k.ty.small).color(mc.text_muted).min_w(0.0)),
        );
    let mut item = col()
        .key(format!("wf-row-{id}"))
        .w_full()
        .gap(2.0)
        .child(row().w_full().center_y().gap(theme::GUTTER).child(toggle).child(actions));
    // What it waits for, or why it stopped and what the button does about it.
    let note = match w.phase {
        Phase::Interrupted => t.workflow_pause().map(|why| format!("{why} Retry sends step {} again.", w.cursor + 1)),
        Phase::Joining => {
            let names: Vec<String> = s
                .threads
                .iter()
                .filter(|c| w.children.contains(&c.id) && s.delegated.contains_key(&c.id))
                .map(|c| format!("“{}”", super::toast::short_title(&c.title)))
                .collect();
            (!names.is_empty()).then(|| format!("Waiting for {}.", names.join(", ")))
        }
        _ => None,
    };
    item = item.children(note.map(|note| {
        row()
            .key(format!("wf-note-{id}"))
            .w_full()
            .pl(theme::GUTTER * 2.0 + 12.0)
            .pr(theme::GUTTER)
            .pb(4.0)
            .child(text(note).font(k.ty.small).color(mc.text_muted).wrap().grow(1.0).min_w(0.0))
    }));
    if expanded {
        let mut steps = col().w_full().key(format!("wf-steps-{id}")).gap(theme::GUTTER).px(theme::SETTINGS_PAD);
        for (i, step) in w.steps.iter().enumerate() {
            let current = i == w.cursor && w.phase != Phase::Complete;
            let state = match w.phase {
                _ if i < w.cursor || w.phase == Phase::Complete => "Done",
                _ if !current => "",
                Phase::Running => "Running",
                Phase::Joining => "Waiting",
                Phase::Interrupted => "Paused",
                _ => "Next",
            };
            steps = steps.child(
                row()
                    .w_full()
                    .gap(theme::GUTTER)
                    .child(text((i + 1).to_string()).font(k.ty.ui).color(c.text_muted))
                    .child(
                        text(step.clone())
                            .font(k.ty.ui)
                            .color(if current { mc.text } else { mc.text_muted })
                            .wrap()
                            .grow(1.0)
                            .min_w(0.0),
                    )
                    .child(text(state).font(k.ty.small).color(mc.text_muted)),
            );
        }
        let gate = if w.review && w.steps.len() > 1 { "Review between steps" } else { Permission::Supervised.label() };
        let history = if w.completed == 0 {
            gate.to_owned()
        } else {
            format!("{gate} · {} run{} completed", w.completed, if w.completed == 1 { "" } else { "s" })
        };
        let mut controls = row()
            .w_full()
            .gap(4.0)
            .center_y()
            .flex_wrap()
            .child(text(history).font(k.ty.small).color(mc.text_muted).grow(1.0))
            .child(quiet_labeled(format!("wf-open-{id}"), "Open chat", k, mc, move |s| s.open_chat(id)));
        if !matches!(w.phase, Phase::Running | Phase::Joining | Phase::Scheduled(_)) {
            controls = controls
                .child(action("Edit", Molly::edit_workflow))
                .child(action("Remove", |s, id| s.overlay = Some(Overlay::RemoveWorkflow(id))));
        }
        item = item.child(steps.child(controls));
    }
    item
}

pub fn build(s: &Molly, k: &Kit, dark: bool) -> El {
    let mc = theme::colors(dark);
    let c = &k.c;
    let mut list = col().w_full().gap(2.0);
    let shown =
        || s.threads.iter().filter(|t| !t.archived && t.host.is_none()).filter_map(|t| Some((t, t.workflow.as_ref()?)));
    let count = shown().count();
    if count > LONG_LIST {
        let ids: Rc<[usize]> = shown().map(|(t, _)| t.id).collect();
        let (keys, k) = (ids.clone(), k.clone());
        list = list.child(
            col()
                .key("workflow-rows")
                .w_full()
                .gap(2.0)
                .growth(rune::GrowthSpec::default())
                .virtual_rows(count, theme::SETTINGS_ROW, move |_: &Molly, i| format!("wf-row-{}", keys[i]).into(), {
                    let ids = ids.clone();
                    move |s: &Molly, i| {
                        let t = s.threads.iter().find(|t| t.id == ids[i]);
                        match t.and_then(|t| Some((t, t.workflow.as_ref()?))) {
                            Some((t, w)) => workflow_row(s, t, w, &k, &theme::colors(dark)),
                            None => col(),
                        }
                    }
                })
                .virtual_rows_version(ids),
        );
    } else {
        for (t, w) in shown() {
            list = list.child(workflow_row(s, t, w, k, &mc));
        }
    }
    // "This chat" is the one on screen.
    let current =
        s.current_thread().filter(|t| s.route == Route::Chat && t.host.is_none() && t.workflow.is_none()).map(|t| t.id);
    if count == 0 {
        let help = if current.is_some() {
            "Save prompts to run in this chat, once or on a schedule."
        } else {
            "Choose a local chat to run a sequence of prompts."
        };
        list = list.child(text(help).font(k.ty.ui).color(c.text_muted).wrap());
    }
    let footer = if let Some(id) = current {
        Some(primary_btn(
            "workflow-new",
            if s.workflow_unsaved(id) { "Continue editing" } else { "Create for this chat" },
            false,
            k,
            &mc,
            move |s| s.edit_workflow(id),
        ))
    } else if count == 0 && !s.threads.iter().any(|t| !t.archived && t.host.is_none()) {
        Some(primary_btn("workflow-start", "Start a chat", false, k, &mc, Molly::start_new_chat))
    } else if count == 0 {
        Some(primary_btn("workflow-search", "Find a chat", false, k, &mc, Molly::open_palette))
    } else {
        None
    };
    modal_frame(
        "workflows",
        "Workflows".into(),
        520.0,
        k,
        &mc,
        col().w_full().max_h(360.0).child(list).scroll(ScrollSpec::default()),
        footer,
    )
}

pub fn remove(id: usize, k: &Kit, dark: bool) -> El {
    let mc = theme::colors(dark);
    let body = text("This deletes the saved steps. The chat and its replies stay in place.")
        .font(k.ty.ui)
        .color(k.c.text_muted)
        .wrap();
    let footer = row()
        .gap(8.0)
        .child(quiet_labeled("wf-keep", "Keep workflow", k, &mc, |s| s.overlay = Some(Overlay::Workflows)))
        .child(primary_btn("wf-delete", "Remove workflow", true, k, &mc, move |s| {
            if let Some(t) = s.threads.iter_mut().find(|t| t.id == id) {
                s.expanded_workflow = None;
                t.workflow = None;
                t.touch();
            }
            s.discard_workflow_edits(id);
            s.overlay = Some(Overlay::Workflows);
        }));
    question("wf-confirm", "Remove workflow?".into(), 420.0, k, &mc, body, footer)
}
