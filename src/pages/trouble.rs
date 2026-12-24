//! What a turn that ended in trouble offers (`src/trouble.rs` has the words). The working line
//! says what happened (`trail.rs`): the one thing to do sits at its end, and the rest, with the
//! agent's own words, under its arrow.

use rune::{El, col, el, icon, row};
use rune_kit::Kit;

use super::timeline::disclosure;
use super::trail::{GAP, GUTTER_W, HANG, LINE_H, working_mark};
use crate::icons;
use crate::overlays::dialogs::action_btn;
use crate::state::{Molly, SettingsSection};
use crate::streamer::{self, text};
use crate::theme::{self, MollyColors};
use crate::thread::{Item, NoticeAction, Thread};

type Press = Box<dyn Fn(&mut Molly, &mut rune::Tx)>;

struct Choice {
    key: String,
    label: String,
    press: Press,
}

fn choice(key: String, label: impl Into<String>, press: impl Fn(&mut Molly) + 'static) -> Choice {
    Choice { key, label: label.into(), press: Box::new(move |s, _| press(s)) }
}

/// What can be done about the notice at `i`, the best first. `latest`: nothing was asked since.
fn choices(s: &Molly, t: &Thread, i: usize, latest: bool) -> (Option<Choice>, Vec<Choice>) {
    let id = t.id;
    // An archived chat is only read.
    let Some(Item::Notice { action: Some(action), .. }) = t.items.get(i).filter(|_| !t.archived) else {
        return (None, Vec::new());
    };
    let can_send = s.can_send_again(t, *action);
    let cancel = |key: &str| {
        (!t.held.is_empty()).then(|| {
            let label = match t.held.len() {
                1 => "Cancel message".to_owned(),
                n => format!("Cancel {n} messages"),
            };
            choice(format!("{key}-{i}"), label, move |s| s.cancel_held_message(id, i))
        })
    };
    match action {
        NoticeAction::SendAgain if latest && t.reconnect.as_ref().is_some_and(|w| w.waits()) => (
            None,
            vec![choice(format!("notice-try-now-{i}"), "Try again now", move |s| {
                s.reconnect_now(id, crate::clock::now())
            })],
        ),
        NoticeAction::SendAgain if can_send => {
            let again = choice(format!("notice-send-again-{i}"), "Send message again", move |s| s.send_again(id, i));
            if !latest {
                return (None, vec![again]);
            }
            if !crate::trouble::cut_short(t, i) {
                return (Some(again), Vec::new());
            }
            (
                Some(choice(format!("notice-continue-{i}"), "Continue work", move |s| s.carry_on(id, i, None))),
                vec![again],
            )
        }
        NoticeAction::ProviderUnavailable { .. } if can_send => {
            (Some(choice(format!("notice-send-held-{i}"), "Send message", move |s| s.send_again(id, i))), Vec::new())
        }
        NoticeAction::OpenProviders | NoticeAction::ProviderUnavailable { .. } => (
            Some(choice(format!("notice-providers-{i}"), "Open agent settings", |s| {
                s.open_settings(SettingsSection::Providers)
            })),
            Vec::new(),
        ),
        NoticeAction::Reconnect => {
            (Some(choice(format!("notice-reconnect-{i}"), "Reconnect", move |s| s.reconnect(id))), Vec::new())
        }
        NoticeAction::WorktreeFailed => (
            Some(choice(format!("notice-worktree-retry-{i}"), "Try again", move |s| s.retry_worktree(id, i))),
            [
                Some(choice(format!("notice-worktree-project-{i}"), "Work in the project folder", move |s| {
                    s.work_in_project(id, i)
                })),
                cancel("notice-worktree-cancel"),
            ]
            .into_iter()
            .flatten()
            .collect(),
        ),
        NoticeAction::FolderMissing => {
            let choose = Choice {
                key: format!("notice-folder-choose-{i}"),
                label: "Choose a folder".into(),
                press: Box::new(move |s, tx| s.choose_chat_folder(id, i, tx)),
            };
            let project = s.chat_project_folder(id).map(|(name, _)| {
                choice(format!("notice-folder-project-{i}"), format!("Use {name}"), move |s| {
                    s.use_project_folder(id, i)
                })
            });
            (Some(choose), project.into_iter().chain(cancel("notice-folder-cancel")).collect())
        }
        NoticeAction::CheckpointFailed if !t.held.is_empty() => (
            Some(choice(format!("notice-checkpoint-retry-{i}"), "Try again", move |s| s.retry_checkpoint(id, i))),
            vec![
                choice(format!("notice-checkpoint-bypass-{i}"), "Send without a checkpoint", move |s| {
                    s.send_without_checkpoint(id, i)
                }),
                choice(format!("notice-checkpoint-discard-{i}"), "Cancel message", move |s| {
                    s.discard_checkpoint_message(id, i)
                }),
            ],
        ),
        _ => (None, Vec::new()),
    }
}

/// Names what the notice at `i` offers, so what is drawn from it knows when to be drawn again.
pub(super) fn version(s: &Molly, t: &Thread, i: usize, latest: bool) -> Vec<String> {
    let (main, others) = choices(s, t, i, latest);
    main.into_iter().chain(others).map(|c| c.label).collect()
}

/// The one thing to do, as the only filled button in the chat.
pub(super) fn main(s: &Molly, t: &Thread, i: usize, k: &Kit, mc: &MollyColors) -> Option<El> {
    let Choice { key, label, press } = choices(s, t, i, true).0?;
    Some(action_btn(key, label, true, k, mc, |_: &mut Molly| {}).on_press_tx(press).shrink_by(0.0))
}

/// The agent's own words, where Molly's took their place.
fn own(item: &Item) -> Option<&str> {
    let Item::Notice { text, error, action } = item else { return None };
    let said = crate::trouble::plainly(text, *error, *action);
    if said == text {
        return None;
    }
    // Only what the line leaves out.
    Some(text.strip_prefix(said).map(str::trim).filter(|rest| !rest.is_empty()).unwrap_or(text))
}

pub(super) fn words(own: &str, k: &Kit, mc: &MollyColors) -> El {
    rune::text(own.to_owned()).font(theme::mono_small(k)).color(mc.text_muted).wrap().selectable(true).w_full().py(5.0)
}

/// Whether the arrow has anything to show for it.
pub(super) fn opens(s: &Molly, t: &Thread, i: usize, latest: bool) -> bool {
    own(&t.items[i]).is_some() || !choices(s, t, i, latest).1.is_empty()
}

/// What is under the arrow. `past`: the turn went on after it, so it says what happened too.
pub(super) fn rest(s: &Molly, t: &Thread, i: usize, latest: bool, past: bool, k: &Kit, mc: &MollyColors) -> El {
    let mut body = col().w_full().gap(4.0);
    if past {
        body = body.child(
            row().min_h(28.0).center_y().child(
                text(crate::trouble::line(&t.items[i]).to_owned())
                    .font(k.ty.ui)
                    .color(mc.text_dim)
                    .wrap()
                    .shrink()
                    .min_w(0.0),
            ),
        );
    }
    if let Some(own) = own(&t.items[i]) {
        body = body.child(words(own, k, mc).key(format!("notice-own-{i}")));
    }
    let others = choices(s, t, i, latest).1;
    if others.is_empty() {
        return body;
    }
    body.child(quiet(others, k, mc))
}

/// The other choices, as plain words.
fn quiet(others: Vec<Choice>, k: &Kit, mc: &MollyColors) -> El {
    row().w_full().flex_wrap().gap(theme::GUTTER).mx(-theme::GUTTER).children(others.into_iter().map(
        |Choice { key, label, press }| {
            row()
                .key(key)
                .role("button")
                .label(streamer::plain(&label))
                .focusable(true)
                .h(28.0)
                .px(theme::GUTTER)
                .center_y()
                .radius(theme::RADIUS_ROW)
                .hover(mc.hover)
                .press(mc.press)
                .on_press_tx(press)
                .child(text(label).font(k.ty.ui).color(mc.text_muted))
        },
    ))
}

/// A still mark in the line's gutter.
pub(super) fn dot(ink: rune::Color) -> El {
    row()
        .size(GUTTER_W, GUTTER_W)
        .center()
        .shrink_by(0.0)
        .a11y_hidden()
        .child(el().size(6.0, 6.0).radius(theme::RADIUS_FULL).fill(ink))
}

/// Names the open state of the sign-in at `i`.
pub(crate) fn sign_in_key(chat: usize, i: usize) -> String {
    format!("{chat}:sign-in:{i}")
}

/// An agent that wants its person to sign in, on a line like the one that says it works.
/// `waiting`: a sign-in is under way, and Molly listens for its end.
pub(super) fn sign_in(s: &Molly, t: &Thread, i: usize, waiting: bool, k: &Kit, mc: &MollyColors) -> El {
    let Some(Item::SignIn { provider, methods, done }) = t.items.get(i) else { return col() };
    let (id, name) = (t.id, crate::agent::provider_name(provider));
    let line = row().key(format!("sign-in-{i}")).min_h(LINE_H).min_w(0.0).shrink().gap(GAP).center_y();
    if *done {
        return line
            .child(
                row()
                    .size(GUTTER_W, GUTTER_W)
                    .center()
                    .shrink_by(0.0)
                    .child(icon(&icons::CHECK, 14.0).color(mc.text_dim)),
            )
            .child(text(format!("Signed in to {name}")).font(k.ty.ui).color(mc.text_dim));
    }
    // The agent asked again further on, and is answered there. In an archived chat nobody is.
    if t.archived || t.history().sign_in != Some(i) {
        return line
            .child(dot(mc.text_dim))
            .child(text(format!("You weren’t signed in to {name}")).font(k.ty.ui).color(mc.text_dim));
    }
    let method = |m: &crate::thread::AuthMethod| {
        let of = m.id.clone();
        choice(format!("sign-in-{i}-{of}"), m.name.clone(), move |s| s.sign_in(id, &of))
    };
    let (mark, said, detail, main, others) = if let Some(way) = t.signing_in.as_ref().filter(|_| waiting) {
        let way = methods.iter().find(|m| m.name == *way);
        let in_terminal = way.is_some_and(|m| m.terminal.is_some());
        // A page that never opened, or was closed. Asking again takes the place of the first time.
        let again = way.filter(|_| !in_terminal).map(|m| {
            let of = m.id.clone();
            choice(format!("sign-in-{i}-again"), "Open the page again", move |s| s.sign_in(id, &of))
        });
        (
            working_mark(k, mc),
            format!("Finish signing in to {name} in {}", if in_terminal { "Terminal" } else { "your browser" }),
            None,
            None,
            again
                .into_iter()
                .chain([choice(format!("sign-in-{i}-cancel"), "Cancel sign-in", move |s| s.cancel_sign_in(id))])
                .collect::<Vec<_>>(),
        )
    } else {
        // With another way in to show, what the agent says about this one only repeats the button.
        let detail = (methods.len() < 2).then(|| {
            methods
                .iter()
                .map(|m| &m.description)
                .find(|d| !d.is_empty())
                .cloned()
                .unwrap_or_else(|| format!("You sign in with {name} itself. Molly never sees your password."))
        });
        (
            dot(mc.attention),
            format!("Sign in to {name} to go on"),
            detail,
            methods.first().map(method),
            methods.iter().skip(1).map(method).collect(),
        )
    };
    let key = sign_in_key(id, i);
    let open = s.expanded_tools.contains(&key);
    let line = line
        .role("button")
        .expanded(open)
        .focusable(true)
        .label(streamer::plain(&said))
        .mx(-HANG)
        .px(HANG)
        .radius(theme::RADIUS_ROW)
        .hover(mc.hover)
        .press(mc.press)
        .on_press(move |s: &mut Molly| {
            if !s.expanded_tools.remove(&key) {
                s.expanded_tools.insert(key.clone());
            }
        })
        .child(mark)
        .child(text(said).font(k.ty.ui).color(mc.text).wrap().shrink().min_w(0.0))
        .child(disclosure(open, k));
    let main = main.map(|Choice { key, label, press }| {
        action_btn(key, label, true, k, mc, |_: &mut Molly| {}).on_press_tx(press).shrink_by(0.0)
    });
    let under = open.then(|| {
        let body = col().w_full().pl(GUTTER_W + GAP).gap(4.0).children(detail.map(|d| {
            row().min_h(LINE_H).center_y().child(text(d).font(k.ty.ui).color(mc.text_muted).wrap().shrink().min_w(0.0))
        }));
        if others.is_empty() { body } else { body.child(quiet(others, k, mc)) }
    });
    col().w_full().child(row().w_full().gap(theme::GUTTER).center_y().child(line).children(main)).children(under)
}
