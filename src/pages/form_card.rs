//! A form an MCP server or the agent asks the user to fill in (an elicitation): a flat
//! hairline card with its fields while it waits, then one compact line saying what was sent.

use crate::streamer::{self, one_line, text};
use rune::{El, TextEdit, col, icon, row};
use rune_kit::{Kit, TextInput};

use crate::agent::forms::draft_key;
use crate::icons;
use crate::pages::settings::molly_switch;
use crate::pages::timeline::{button, card_head, request_card};
use crate::state::Molly;
use crate::theme::{self, MollyColors};
use crate::thread::{FieldKind, FieldValue, FormField, FormState, Item};

/// The form, or what became of it. The form goes before that can be read.
pub fn build(s: &Molly, thread_id: usize, item: &Item, k: &Kit, mc: &MollyColors, dark: bool) -> Option<El> {
    let waits = matches!(item, Item::Form { state: FormState::Pending, .. });
    let shown = shown(s, thread_id, item, k, mc, dark)?;
    Some(crate::motion::piece(col().key(if waits { "form-asks" } else { "form-answered" })).w_full().child(shown))
}

fn shown(s: &Molly, thread_id: usize, item: &Item, k: &Kit, mc: &MollyColors, dark: bool) -> Option<El> {
    let Item::Form { request_id, source, message, fields, url, state, answers } = item else {
        return None;
    };
    let c = &k.c;
    if *state != FormState::Pending {
        let (glyph, verdict) = match (state, url.is_some()) {
            (FormState::Sending, _) => (&icons::CLOCK, "Sending response"),
            (FormState::Sent, true) => (&icons::CHECK, "Opened page"),
            (FormState::Sent, false) => (&icons::CHECK, "Sent details"),
            (FormState::Declined, _) => (&icons::CLOSE, "Declined"),
            _ => (&icons::CLOCK, "Not answered"),
        };
        if item.questions().is_some() && matches!(state, FormState::Sent | FormState::Sending) {
            return Some(crate::pages::ask::settled(request_id, answers, k, mc));
        }
        let sent: Vec<String> = answers.iter().map(|(k, v)| format!("{k}: {v}")).collect();
        if *state == FormState::Expired && !sent.is_empty() {
            return Some(
                col()
                    .key(format!("form-{request_id}"))
                    .w_full()
                    .gap(8.0)
                    .child(text(format!("Unsent draft · {source}")).font(k.ty.ui_medium).color(c.text_muted).wrap())
                    .child(text(sent.join("\n")).font(k.ty.ui).color(c.text_base).wrap().selectable(true)),
            );
        }
        let detail = if sent.is_empty() { message.lines().next().unwrap_or("").to_owned() } else { sent.join(" · ") };
        return Some(
            row()
                .key(format!("form-{request_id}"))
                .w_full()
                .h(28.0)
                .gap(8.0)
                .center_y()
                .child(icon(glyph, 14.0).color(c.text_muted))
                .child(text(format!("{verdict} · {source}")).font(k.ty.ui).color(c.text_muted))
                .child(one_line(detail).font(k.ty.ui).color(c.text_muted).grow(1.0)),
        );
    }

    let draft = s.form_drafts.get(&draft_key(thread_id, request_id));
    let headline =
        if url.is_some() { format!("{source} asks you to open a page") } else { format!("{source} needs details") };
    let mut body = col().w_full().gap(12.0);
    if !message.trim().is_empty() {
        body = body.child(text(message.clone()).font(k.ty.ui).color(c.text_base).wrap().selectable(true));
    }
    if let Some(u) = url {
        body = body.child(text(u.clone()).font(k.ty.mono).color(c.text_muted).wrap().selectable(true));
    }
    for f in fields {
        let error = draft.and_then(|d| d.errors.get(&f.key)).cloned();
        body = body.child(field(s, thread_id, request_id, f, error, k, mc, dark));
    }

    let mut buttons = row().w_full().gap(8.0).justify_end().flex_wrap();
    let rid = request_id.clone();
    buttons = buttons.child(button(
        format!("form-{request_id}-decline"),
        "Decline".into(),
        false,
        k,
        mc,
        move |s: &mut Molly| s.decline_form(thread_id, &rid),
    ));
    let rid = request_id.clone();
    buttons = if url.is_some() {
        buttons.child(
            button(format!("form-{request_id}-open"), "Open page".into(), true, k, mc, |_: &mut Molly| {})
                .on_press_tx(move |s: &mut Molly, tx| s.open_form_page(thread_id, &rid, tx)),
        )
    } else {
        buttons.child(button(
            format!("form-{request_id}-send"),
            "Send details".into(),
            true,
            k,
            mc,
            move |s: &mut Molly| s.submit_form(thread_id, &rid),
        ))
    };

    Some(
        request_card(format!("form-{request_id}"), &headline, mc)
            .child(card_head(if url.is_some() { &icons::GLOBE } else { &icons::SLIDERS }, headline, k))
            .child(body)
            .child(buttons),
    )
}

fn field(
    s: &Molly,
    tid: usize,
    rid: &str,
    f: &FormField,
    error: Option<String>,
    k: &Kit,
    mc: &MollyColors,
    dark: bool,
) -> El {
    let c = &k.c;
    let mut label = row().gap(4.0).center_y().child(text(f.title.clone()).font(k.ty.ui_medium).color(c.text_base));
    if !f.required && !matches!(f.kind, FieldKind::Bool) {
        label = label.child(text("Optional").font(k.ty.ui).color(c.text_muted));
    }
    let draft = s.form_drafts.get(&draft_key(tid, rid));
    let picked = draft.and_then(|d| d.values.get(&f.key)).or(f.default.as_ref());
    let control = match &f.kind {
        FieldKind::Text { .. } | FieldKind::Number { .. } => {
            let shown = draft.and_then(|d| d.texts.get(&f.key)).cloned().unwrap_or_else(|| {
                let mut edit = TextEdit::new(match &f.default {
                    // The agent filled it in: what it holds shows once it's clicked, which makes the draft.
                    Some(FieldValue::Text(t)) => streamer::plain(t).into_owned(),
                    _ => String::new(),
                });
                if f.secret {
                    edit.set_secure(true);
                }
                edit
            });
            let placeholder = match &f.kind {
                _ if f.secret => "Secret",
                FieldKind::Number { integer: true, .. } => "Whole number",
                FieldKind::Number { .. } => "Number",
                FieldKind::Text { format: Some(fmt), .. } if fmt == "email" => "name@example.com",
                FieldKind::Text { format: Some(fmt), .. } if fmt == "uri" => "https://",
                FieldKind::Text { format: Some(fmt), .. } if fmt == "date" => "YYYY-MM-DD",
                _ => "",
            };
            let (r1, k1) = (rid.to_owned(), f.key.clone());
            let r2 = rid.to_owned();
            let input = TextInput::new(&shown)
                .label(streamer::plain(&f.title))
                .height(28.0)
                .width(None)
                .placeholder(placeholder)
                .invalid(error.is_some())
                .on_edit_opt(move |s: &mut Molly| s.form_text(tid, &r1, &k1))
                .on_submit(move |s: &mut Molly, _| s.submit_form(tid, &r2))
                .build(k);
            if f.secret {
                col().w_full().gap(4.0).child(input).child(
                    text("Sent to the agent; only a mask is kept in this chat.").font(k.ty.small).color(c.text_muted),
                )
            } else {
                input
            }
        }
        FieldKind::Bool => {
            let on = matches!(picked, Some(FieldValue::Bool(true)));
            let (r, key) = (rid.to_owned(), f.key.clone());
            return col()
                .w_full()
                .gap(4.0)
                .child(
                    row()
                        .w_full()
                        .gap(12.0)
                        .center_y()
                        .child(
                            col()
                                .grow(1.0)
                                .gap(2.0)
                                .child(text(f.title.clone()).font(k.ty.ui_medium).color(c.text_base))
                                .children(
                                    (!f.description.is_empty())
                                        .then(|| text(f.description.clone()).font(k.ty.ui).color(c.text_muted).wrap()),
                                ),
                        )
                        .child(molly_switch(
                            format!("form-{rid}-{}", f.key),
                            f.title.clone(),
                            on,
                            k,
                            dark,
                            move |s: &mut Molly| s.set_form_value(tid, &r, &key, FieldValue::Bool(!on)),
                        )),
                )
                .children(error.map(|e| text(e).font(k.ty.ui).color(mc.danger_text)));
        }
        FieldKind::Choice { options } | FieldKind::Multi { options, .. } => {
            let multi = matches!(f.kind, FieldKind::Multi { .. });
            let mut chips = row().w_full().gap(4.0).flex_wrap();
            for (j, o) in options.iter().enumerate() {
                let on = match picked {
                    Some(FieldValue::Text(v)) => *v == o.value,
                    Some(FieldValue::List(l)) => l.contains(&o.value),
                    _ => false,
                };
                let (r, key, value) = (rid.to_owned(), f.key.clone(), o.value.clone());
                chips = chips.child(
                    row()
                        .key(format!("form-{rid}-{}-{j}", f.key))
                        .role(if multi { "checkbox" } else { "radio" })
                        .checked(on)
                        .label(streamer::plain(&o.label))
                        .focusable(true)
                        .h(28.0)
                        .px(10.0)
                        .gap(4.0)
                        .center_y()
                        .radius(theme::RADIUS_ROW)
                        .fill(if on { mc.selected } else { mc.transparent })
                        .border(1.0, if on { mc.thumb_edge() } else { mc.card_edge })
                        .hover(mc.hover)
                        .press(mc.press)
                        .on_press(move |s: &mut Molly| {
                            if multi {
                                s.toggle_form_option(tid, &r, &key, &value);
                            } else {
                                s.set_form_value(tid, &r, &key, FieldValue::Text(value.clone()));
                            }
                        })
                        .child(icon(&icons::CHECK, 12.0).color(if on { c.text_base } else { mc.transparent }))
                        .child(text(o.label.clone()).font(k.ty.ui_medium).color(c.text_base)),
                );
            }
            chips
        }
    };
    col()
        .w_full()
        .gap(4.0)
        .child(label)
        .children(
            (!f.description.is_empty()).then(|| text(f.description.clone()).font(k.ty.ui).color(c.text_muted).wrap()),
        )
        .child(control)
        .children(error.map(|e| text(e).font(k.ty.ui).color(mc.danger_text)))
}
