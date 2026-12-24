//! Settings › Agents: every agent as a row that opens to its accounts, options and advanced
//! settings, then the machines Molly is paired with.
use super::choice::{Choice, choice_row};
use super::{
    count, icon_action, just_done, lined, link_row, list_row, molly_switch, press_row, row_action, row_text, section,
    setting_group, setting_row, stacked_row,
};
use crate::hosts::Pairing;
use crate::overlays::dialogs::quiet_labeled;
use crate::pages::welcome::{self, AgentState};
use crate::state::{Molly, ProviderInfo, SettingsSection};
use crate::streamer::{one_line, text};
use crate::{icons, streamer, theme};
use rune::{El, col, row};
use rune_kit::{Kit, TextInput};

// Rune's grow sets a zero flex basis, even for grow(0). Preserve intrinsic
// height in a stack and the configured width of fixed-size fields.
fn flexible(input: El, expand: bool) -> El {
    if expand { input.grow(1.0).min_w(0.0) } else { input }
}

/// The paired machines, and the fields for pairing another (`hosts.rs`).
fn host_rows(s: &Molly, k: &Kit, dark: bool, width: f32) -> Vec<El> {
    let mc = theme::colors(dark);
    let mut rows: Vec<El> = s
        .listed_hosts()
        .into_iter()
        .enumerate()
        .map(|(i, (h, gone))| {
            let id = h.id.clone();
            if gone {
                return undo_row(format!("host-undo-{i}"), &h.name, "Forgotten", "forgetting", k, &mc, move |s| {
                    s.undo_forget_host(&id)
                });
            }
            let host = h.clone();
            let description = match &h.endpoint {
                Some(ep) => {
                    format!("{} · {} · {}", crate::agent::provider_name(&ep.provider), ep.folder, h.access.label())
                }
                None => "Update molly host and pair again to start a chat.".into(),
            };
            let actions = row()
                .gap(4.0)
                .children((h.endpoint.is_some() && h.access != crate::hosts::HostAccess::ReadOnly).then(|| {
                    quiet_labeled(format!("host-chat-{i}"), "New chat", k, &mc, move |s| s.new_host_chat(&host))
                }))
                .child({
                    let forget =
                        quiet_labeled(format!("host-forget-{i}"), "Forget", k, &mc, move |s| s.forget_host(&id));
                    if s.host_at_work(&h.id) {
                        forget.help("Its chats are working. Stop them first").disabled(true).opacity(0.4)
                    } else {
                        forget
                    }
                });
            if width < 56.0 * theme::GUTTER {
                let detail = text(description).font(k.ty.small).color(k.c.text_muted).wrap_anywhere();
                col()
                    .w_full()
                    .py(theme::GUTTER)
                    .gap(theme::GUTTER)
                    .child(
                        col()
                            .w_full()
                            .gap(4.0)
                            .child(text(h.name.clone()).font(k.ty.ui).color(k.c.text_base).wrap_anywhere())
                            .child(detail),
                    )
                    .child(actions)
            } else {
                setting_row(h.name.clone(), description, actions, k)
            }
        })
        .collect();
    let pairing = s.show_pairing || !matches!(s.pairing, Pairing::Idle);
    if !matches!(s.pairing, Pairing::Waiting) {
        let toggle = press_row(
            "host-setup",
            "Pair another machine",
            "Work with an agent that runs on another computer.",
            crate::shell::disclosure(pairing, k, mc.text_muted),
            k,
            &mc,
        )
        .expanded(pairing)
        .on_press(move |s: &mut Molly| {
            s.show_pairing = !pairing;
            if s.show_pairing {
                s.pending_focus = Some("host-address");
            } else {
                s.pairing = Pairing::Idle;
                s.host_code.clear();
            }
        });
        rows.push(toggle);
    }
    if !pairing {
        return rows;
    }
    let compact = width < 56.0 * theme::GUTTER;
    let fields = if matches!(s.pairing, Pairing::Waiting) {
        row()
            .key("host-waiting")
            .w_full()
            .h(32.0)
            .center_y()
            .gap(theme::GUTTER)
            .busy(true)
            .child(rune_kit::Spinner::new().size(14.0).color(mc.text_muted).build(k))
            .child(
                text(format!("Pairing with {}", s.host_address.text.trim()))
                    .font(k.ty.ui)
                    .color(mc.text)
                    .truncate_middle()
                    .shrink()
                    .min_w(0.0),
            )
    } else {
        let fields = if compact { col() } else { row().center_y() };
        fields
            .w_full()
            .gap(theme::GUTTER)
            .child(flexible(
                TextInput::new(&s.host_address)
                    .height(32.0)
                    .width(None)
                    .label("Host address")
                    .placeholder("Local socket path")
                    .on_change(|s: &mut Molly, _| s.pairing = Pairing::Idle)
                    .on_edit(|s: &mut Molly| &mut s.host_address)
                    .build(k)
                    .key("host-address"),
                !compact,
            ))
            .child(
                TextInput::new(&s.host_code)
                    .height(32.0)
                    .width((!compact).then_some(128.0))
                    .label("Pairing code")
                    .placeholder("Pairing code")
                    .secure()
                    .on_change(|s: &mut Molly, _| s.pairing = Pairing::Idle)
                    .on_edit(|s: &mut Molly| &mut s.host_code)
                    .on_submit(|s: &mut Molly, _| s.pair_host())
                    .build(k)
                    .key("host-code"),
            )
            .child(quiet_labeled("host-pair", "Pair machine", k, &mc, Molly::pair_host))
    };
    rows.push(
        col()
            .w_full()
            .gap(12.0)
            .pb(theme::SETTINGS_PAD)
            .child(
                text("Start molly host in the project folder. Forward its socket over SSH, then enter the local socket path and pairing code.")
                    .font(k.ty.small)
                    .color(mc.text_muted)
                    .wrap(),
            )
            .child(fields)
            .children(match &s.pairing {
                Pairing::Failed { message, .. } => Some(text(message.clone()).key("host-error").font(k.ty.ui).color(mc.danger_text).wrap()),
                _ => None,
            }),
    );
    rows
}

/// Where an agent's settings start: under its name, past its mark.
const DETAIL_INSET: f32 = theme::ICON_TOOL + 12.0;

/// One agent that's here: a row that opens its settings, with the step it needs, if any, beside its mark.
fn provider_entry(s: &Molly, p: &ProviderInfo, k: &Kit, dark: bool, width: f32) -> El {
    let mc = theme::colors(dark);
    let id = p.id;
    let state = s.agent_state(p);
    let open = s.provider_focus == Some(id);
    // One line on what it brings, or what it's waiting for. That it's ready goes without saying.
    let account = s.agent_accounts.get(id).filter(|_| state == AgentState::Ready).cloned();
    let checking = account.is_none() && state == AgentState::Ready && s.model_probes.contains_key(id);
    let status = account.unwrap_or_else(|| {
        if checking { "Checking models".to_owned() } else { welcome::status_label(state).to_owned() }
    });
    let has = if state == AgentState::Ready { has(s, id) } else { String::new() };
    let quiet = state == AgentState::Ready && !checking && !s.agent_accounts.contains_key(id) && !has.is_empty();
    // A ready agent's step is signing out, which is inside.
    let step = (state != AgentState::Ready).then(|| welcome::next_step("prov", p, state, k, &mc)).flatten();
    let line = row()
        .key(format!("provider-chip-{id}"))
        .role("button")
        .label(format!("{} · {}", p.name, streamer::spoken(&format!("provider/{id}"), &status)))
        .expanded(open)
        .focusable(true)
        .mx(-super::ROW_INSET)
        .px(super::ROW_INSET)
        .h(theme::SETTINGS_ROW)
        .gap(12.0)
        .center_y()
        .radius(theme::RADIUS_ROW)
        .hover(mc.hover)
        .press(mc.press)
        .on_press(move |s: &mut Molly| {
            s.revealed_env = None;
            s.provider_focus = (!open).then_some(id);
        })
        .child(crate::shell::provider_mark(id, theme::ICON_TOOL, mc.text, k, &mc))
        .child(
            col().grow(1.0).min_w(0.0).child(one_line(p.name).font(k.ty.ui_compact).color(mc.text)).child(
                row()
                    .gap(theme::GUTTER)
                    .center_y()
                    .min_w(0.0)
                    .children(
                        (!quiet)
                            .then(|| streamer::words(&format!("provider/{id}"), &status, k.ty.small, mc.text_muted)),
                    )
                    .children(
                        (!has.is_empty())
                            .then(|| one_line(has).font(k.ty.small).color(mc.text_muted).shrink().min_w(0.0)),
                    ),
            ),
        )
        .children(step)
        .child(molly_switch(
            format!("prov-{id}"),
            format!("Use {}", p.name),
            p.enabled,
            k,
            dark,
            move |s: &mut Molly| {
                if let Some(p) = s.providers.iter_mut().find(|p| p.id == id) {
                    p.enabled = !p.enabled;
                }
            },
        ))
        .child(crate::shell::disclosure(open, k, mc.text_muted));
    let inset = if width < 56.0 * theme::GUTTER { 0.0 } else { DETAIL_INSET };
    // Installing one carries its row up from the agents to add, over the rows it passes.
    col()
        .key(format!("provider-place-{id}"))
        .w_full()
        .fill(mc.card_panel)
        .matched(format!("provider-place-{id}"))
        .matched_crop()
        .child(line)
        .children(open.then(|| {
            col()
                .key(format!("provider-{id}"))
                .w_full()
                .pl(inset)
                .pb(theme::GUTTER)
                .child(lined(provider_rows(s, p, state, k, dark, width - inset), k))
        }))
}

/// The agents that aren't on this computer. Pressing one starts its next step, which its row names.
/// The folder beside that is the way to say where a program Molly didn't find is, which opens
/// under the row.
fn available(s: &Molly, agents: Vec<&ProviderInfo>, k: &Kit, dark: bool, width: f32) -> El {
    let mc = theme::colors(dark);
    let rows = agents
        .into_iter()
        .map(|p| {
            let id = p.id;
            let open = s.provider_focus == Some(id);
            let set = move |s: &mut Molly| {
                s.revealed_env = None;
                s.provider_focus = (!open).then_some(id);
            };
            let step = welcome::install(s, p);
            let key = if step.is_some() { format!("prov-{id}-install") } else { format!("provider-chip-{id}") };
            let line = row()
                .key(key)
                .role("button")
                .focusable(true)
                .mx(-super::ROW_INSET)
                .px(super::ROW_INSET)
                .h(theme::SETTINGS_LINE)
                .gap(theme::GUTTER)
                .center_y()
                .radius(theme::RADIUS_ROW)
                .hover(mc.hover)
                .press(mc.press)
                .child(crate::shell::provider_mark(id, theme::ICON_TOOL, mc.text, k, &mc))
                .child(one_line(p.name).font(k.ty.ui_compact).color(mc.text).pl(4.0).grow(1.0).min_w(0.0));
            // The row is matched so that installing the agent carries it up to the others.
            let line = line.matched(format!("provider-place-{id}")).matched_crop();
            let line = match step {
                None => line
                    .label(format!("Choose the program for {}", p.name))
                    .expanded(open)
                    .on_press(set)
                    .child(super::does("Choose program", &icons::PLUS, k, &mc)),
                Some(step) => {
                    let place = icon_action(
                        format!("provider-chip-{id}"),
                        &icons::FOLDER,
                        format!("Say where {} is", p.name),
                        "It’s here already",
                        mc.text_muted,
                        &mc,
                        set,
                    )
                    .expanded(open);
                    let glyph = if step.outside { &icons::EXTERNAL } else { &icons::PLUS };
                    // While it installs there's nothing to add, only the word for it.
                    let end = if step.going {
                        text(step.word).font(k.ty.ui).color(mc.text_muted).a11y_hidden()
                    } else {
                        super::does(step.word, glyph, k, &mc)
                    };
                    line.label(step.said)
                        .help(step.help)
                        .child(place)
                        .child(end)
                        .on_press_tx(move |s: &mut Molly, tx| (step.press)(s, tx))
                }
            };
            col().w_full().child(line).children(open.then(|| {
                col()
                    .key(format!("provider-{id}"))
                    .w_full()
                    .pb(theme::GUTTER)
                    .child(lined(provider_rows(s, p, AgentState::NotInstalled, k, dark, width), k))
            }))
        })
        .collect();
    section("Add an agent", "Already have one that Molly didn’t find? Press its folder to say where it is.", rows, k)
        .key("other-providers")
}

/// How much an agent brings: the models it offers and the accounts it can run as.
fn has(s: &Molly, id: &str) -> String {
    let count = |n: usize, what: &str| (n > 0).then(|| format!("{n} {what}{}", if n == 1 { "" } else { "s" }));
    let models = s.models.iter().filter(|m| m.provider == id && !m.auto).count();
    // The agent's own sign-in counts beside the ones added to it.
    let accounts = match s.accounts_of(id).len() {
        0 => 0,
        added => added + 1,
    };
    [count(accounts, "account"), count(models, "model")].into_iter().flatten().collect::<Vec<_>>().join(" · ")
}

/// What an agent's row opens to: anything to know first, its accounts, its own options, then its
/// binary and environment.
fn provider_rows(s: &Molly, p: &ProviderInfo, state: AgentState, k: &Kit, dark: bool, width: f32) -> Vec<El> {
    let mc = theme::colors(dark);
    let id = p.id;
    let missing = state == AgentState::NotInstalled;
    let mut rows = Vec::new();
    let note = if id == "acp" && missing {
        Some("Choose a program that speaks the Agent Client Protocol on standard input and output.")
    } else if s.model_probe_failures.contains(id) {
        Some("Couldn’t refresh the model list. Check the program below, then open this page again.")
    } else if id == "pi" && state == AgentState::Ready {
        Some("API models come from Pi. Use /login in Pi or edit models.json, then open this page again.")
    } else {
        None
    };
    rows.extend(note.map(|note| text(note).font(k.ty.small).color(mc.text_muted).wrap().py(theme::GUTTER)));
    if state == AgentState::Ready
        && let Some(sign_out) = welcome::next_step("prov", p, state, k, &mc)
    {
        rows.push(setting_row("Signed in", "", sign_out, k));
    }
    let saved = s.settings.provider_paths.get(id).cloned().unwrap_or_default();
    let custom = s.custom_bin(id);
    let desc = match (&custom, &p.path, saved.trim().is_empty()) {
        (Some(path), _, _) => path.display().to_string(),
        (None, _, false) => "No program at that path.".to_owned(),
        (None, Some(found), true) => found.display().to_string(),
        (None, None, true) => format!("Couldn’t find {} on your path.", p.binary),
    };
    let temp = s.path_edits.get(id).cloned().unwrap_or_else(|| rune::TextEdit::new(&saved));
    let stacked = width < 64.0 * theme::GUTTER;
    let mut input = TextInput::new(&temp)
        .label(format!("{} program path", p.name))
        .height(28.0)
        .width((!stacked).then_some(240.0))
        .placeholder("Custom path")
        .on_edit(move |s: &mut Molly| {
            let saved = s.settings.provider_paths.get(id).cloned().unwrap_or_default();
            s.path_edits.entry(id).or_insert_with(|| rune::TextEdit::new(&saved))
        })
        .on_change(move |s: &mut Molly, _| s.set_provider_path(id));
    if !temp.text.is_empty() {
        input = input.trailing(crate::shell::clear_field(
            format!("binary-path-{id}"),
            "Clear custom path",
            k,
            move |s, _| {
                s.path_edits.entry(id).or_default().clear();
                s.set_provider_path(id);
            },
        ));
    }
    let executable = input.build(k).key(format!("binary-path-{id}"));
    let executable = if stacked {
        stacked_row("Program", desc, executable.w_full(), k)
    } else {
        setting_row("Program", desc, executable, k)
    };
    if crate::accounts::supports(id) {
        let add = match &s.account_login {
            Some(login) => one_line(format!("Connecting {}", streamer::plain(&login.account.label)))
                .font(k.ty.small)
                .color(mc.text_muted)
                .busy(true)
                .shrink()
                .min_w(0.0),
            None => quiet_labeled(format!("account-add-{id}"), "Add account", k, &mc, move |s| s.open_account_form(id)),
        };
        rows.push(setting_row("Accounts", "Keep work, personal and API key accounts side by side. New chats start with the one in use. Unlinking one keeps its profile and doesn’t sign it out.",
            add, k));
        let listed = s.listed_accounts(id);
        if !listed.is_empty() {
            let default = if s.active_account(id).is_none() {
                in_use_word(k)
            } else {
                row_action(format!("account-use-default-{id}"), "Use", k, &mc, move |s| {
                    s.use_provider_account(id, None)
                })
                .label("Use Default")
            };
            rows.push(account_row(id, 1, "Default", "", default, k, dark));
        }
        let mut number = 1;
        for (n, (account, gone)) in listed.into_iter().enumerate() {
            let account_id = account.id.clone();
            if gone {
                rows.push(
                    undo_row(
                        format!("account-undo-{id}-{n}"),
                        &account.label,
                        "Unlinked",
                        "unlinking",
                        k,
                        &mc,
                        move |s| s.undo_remove_account(id, &account_id),
                    )
                    .pl(DETAIL_INSET),
                );
                continue;
            }
            number += 1;
            if s.renaming_account.as_ref().is_some_and(|(a, _)| *a == account_id) {
                let field = &s.renaming_account.as_ref().expect("renaming").1;
                let input = TextInput::new(field)
                    .label("Account name")
                    .placeholder("New name")
                    .height(28.0)
                    .width((!stacked).then_some(180.0))
                    .on_edit(|s: &mut Molly| &mut s.renaming_account.as_mut().expect("renaming").1)
                    .on_submit(|s: &mut Molly, _| s.save_account_rename())
                    .build(k)
                    .key(format!("account-name-{id}"));
                let editor = row().gap(8.0).center_y().child(flexible(input, stacked)).child(quiet_labeled(
                    format!("account-name-save-{id}"),
                    "Save",
                    k,
                    &mc,
                    |s: &mut Molly| s.save_account_rename(),
                ));
                rows.push(if stacked {
                    stacked_row("Account name", "", editor.w_full(), k)
                } else {
                    setting_row("Account name", "", editor, k)
                });
                continue;
            }
            let in_use = s.settings.active_account.get(id) == Some(&account_id);
            let label = account.label.clone();
            // Each account has the same keys, so said aloud they name theirs.
            let said = streamer::plain(&label).into_owned();
            // A hidden address stays hidden: its field starts empty, and left empty it keeps the name.
            let known = if streamer::is_hidden("settings", &label) { String::new() } else { label.clone() };
            let (rename_id, remove_id, pick) = (account_id.clone(), account_id.clone(), account_id.clone());
            let controls = row()
                .gap(theme::GUTTER)
                .center_y()
                .child(
                    row_action(format!("account-rename-{id}-{n}"), "Rename", k, &mc, move |s: &mut Molly| {
                        s.begin_account_rename(&rename_id, &known)
                    })
                    .label(format!("Rename {said}")),
                )
                .child(
                    row_action(format!("account-remove-{id}-{n}"), "Unlink", k, &mc, move |s: &mut Molly| {
                        s.remove_provider_account(id, &remove_id)
                    })
                    .label(format!("Unlink {said}")),
                )
                .child(if in_use {
                    in_use_word(k)
                } else {
                    row_action(format!("account-use-{id}-{n}"), "Use", k, &mc, move |s: &mut Molly| {
                        s.use_provider_account(id, Some(&pick))
                    })
                    .label(format!("Use {said}"))
                });
            rows.push(account_row(id, number, &label, &account.dir, controls, k, dark));
        }
    }
    if id == "codex" && p.installed {
        rows.extend(codex_rows(s, k, dark));
    }
    rows.push(executable);
    {
        for (n, ((name, value), gone)) in s.listed_env(id).into_iter().enumerate() {
            let key = name.clone();
            if gone {
                rows.push(undo_row(format!("env-undo-{id}-{n}"), name, "Removed", "removing", k, &mc, move |s| {
                    s.undo_remove_env(id, &key)
                }));
                continue;
            }
            let shown = s.revealed_env.as_ref().is_some_and(|(agent, key)| *agent == id && key == name);
            let value = if shown { value.as_str() } else { "••••••••" };
            let actions = row()
                .gap(theme::GUTTER)
                .flex_wrap()
                .child({
                    let key = name.clone();
                    quiet_labeled(
                        format!("env-show-{id}-{n}"),
                        if shown { "Hide" } else { "Reveal" },
                        k,
                        &mc,
                        move |s| {
                            s.revealed_env = (!shown).then(|| (id, key.clone()));
                        },
                    )
                })
                .child(
                    crate::overlays::dialogs::quiet_copy(s, format!("env-copy-{id}-{n}"), "Copy", k, &mc)
                        .help("Copy value")
                        .on_press_tx({
                            let name = name.clone();
                            move |s: &mut Molly, tx| {
                                if let Some((_, value)) = s
                                    .settings
                                    .provider_env
                                    .get(id)
                                    .and_then(|vars| vars.iter().find(|(key, _)| *key == name))
                                {
                                    crate::row_actions::put_on_clipboard(value.clone(), tx);
                                    s.morphs.answer(format!("env-copy-{id}-{n}"));
                                }
                            }
                        }),
                )
                .child(quiet_labeled(format!("env-remove-{id}-{n}"), "Remove", k, &mc, move |s| {
                    s.revealed_env = None;
                    s.remove_provider_env(id, &key);
                }));
            // A variable is its name and value on one line, as it's typed below.
            let pair = row()
                .grow(1.0)
                .shrink()
                .min_w(0.0)
                .gap(2.0 * theme::GUTTER)
                .center_y()
                .child(text(name.clone()).font(k.ty.ui).color(k.c.text_base).truncate_middle().shrink().min_w(0.0))
                .child(
                    text(value.to_owned())
                        .font(k.ty.ui)
                        .color(mc.text_muted)
                        .wrap_anywhere()
                        .grow(1.0)
                        .shrink()
                        .min_w(0.0),
                );
            rows.push(if stacked {
                col().w_full().py(theme::GUTTER).gap(theme::GUTTER).child(pair.w_full()).child(actions.w_full())
            } else {
                list_row().gap(theme::GUTTER).child(pair).child(actions)
            });
        }
        let add = move |s: &mut Molly, tx: &mut rune::Tx| {
            s.revealed_env = None;
            s.add_provider_env(id);
            if s.env_refused == Some(id) {
                tx.focus(format!("env-name-{id}"), false);
            }
        };
        // Under the name it's about, or under the line when they share one.
        let refused = (s.env_refused == Some(id)).then(|| {
            text("Use only letters, numbers and _ in the name, like API_KEY.")
                .key(format!("env-error-{id}"))
                .role("alert")
                .font(k.ty.small)
                .color(mc.danger_text)
                .wrap()
        });
        let (name, value) =
            s.env_edits.get(id).cloned().unwrap_or_else(|| (rune::TextEdit::new(""), rune::TextEdit::new("")));
        rows.push(
            col()
                .w_full()
                .gap(theme::GUTTER)
                .py(theme::GUTTER)
                .child(row_text("Environment variables", format!("Given to {} each time it starts.", p.name), k))
                .child(
                    (if stacked { col() } else { row().center_y() })
                        .w_full()
                        .gap(theme::GUTTER)
                        .child(
                            TextInput::new(&name)
                                .height(28.0)
                                .width((!stacked).then_some(150.0))
                                .label(format!("{} variable name", p.name))
                                .placeholder("NAME")
                                .on_change(|s: &mut Molly, _| s.env_refused = None)
                                .on_edit(move |s: &mut Molly| {
                                    &mut s
                                        .env_edits
                                        .entry(id)
                                        .or_insert_with(|| (rune::TextEdit::new(""), rune::TextEdit::new("")))
                                        .0
                                })
                                .build(k)
                                .key(format!("env-name-{id}")),
                        )
                        .children(refused.clone().filter(|_| stacked))
                        .child(flexible(
                            TextInput::new(&value)
                                .height(28.0)
                                .width(None)
                                .secure()
                                .label(format!("{} variable value", p.name))
                                .placeholder("value")
                                .on_submit(add)
                                .on_edit(move |s: &mut Molly| {
                                    &mut s
                                        .env_edits
                                        .entry(id)
                                        .or_insert_with(|| (rune::TextEdit::new(""), rune::TextEdit::new("")))
                                        .1
                                })
                                .build(k)
                                .key(format!("env-value-{id}")),
                            !stacked,
                        ))
                        .child(quiet_labeled(format!("env-add-{id}"), "Add variable", k, &mc, |_| {}).on_press_tx(add)),
                )
                .children(refused.filter(|_| !stacked)),
        );
    }
    rows
}

/// The row of something just taken out of its list, with the way to put it back.
fn undo_row(
    key: String,
    name: &str,
    done: &'static str,
    doing: &'static str,
    k: &Kit,
    mc: &theme::MollyColors,
    undo: impl Fn(&mut Molly) + 'static,
) -> El {
    let said = format!("Undo {doing} {}", streamer::plain(name));
    just_done(name, done, Some(row_action(key, "Undo", k, mc, undo).label(said)), k, mc)
}

/// One of an agent's accounts, with the number it has in the model menu.
fn account_row(id: &str, number: usize, name: &str, dir: &str, control: El, k: &Kit, dark: bool) -> El {
    let mc = theme::colors(dark);
    list_row()
        .flex_wrap()
        .gap(theme::GUTTER)
        .child(
            row()
                .grow(1.0)
                .shrink()
                .min_w(super::WORDS_W)
                .gap(12.0)
                .center_y()
                .child(
                    crate::shell::account_mark(id, Some(number), theme::ICON_TOOL, mc.text_muted, k, &mc)
                        .shrink_by(0.0),
                )
                .child(row_text(name, dir, k)),
        )
        .child(control)
}

fn in_use_word(k: &Kit) -> El {
    text("In use").font(k.ty.ui).color(k.c.text_muted)
}

/// Codex's own options, applied when a chat's Codex thread starts.
fn codex_rows(s: &Molly, k: &Kit, dark: bool) -> Vec<El> {
    vec![
        choice_row(s, Choice::CodexSummary, "How much of Codex’s reasoning shows in the chat.", k, dark),
        choice_row(s, Choice::CodexVerbosity, "Only on models that support it.", k, dark),
        choice_row(s, Choice::CodexSearch, "Whether Codex can search the web, and how fresh the results are.", k, dark),
    ]
}

pub(super) fn build(s: &Molly, k: &Kit, dark: bool, width: f32) -> Vec<El> {
    let inner = width - 2.0 * theme::SETTINGS_PAD;
    let (installed, others): (Vec<_>, Vec<_>) = s.providers.iter().partition(|p| p.path.is_some());
    let mut groups = Vec::new();
    if !installed.is_empty() {
        let rows = installed.into_iter().map(|p| provider_entry(s, p, k, dark, inner)).collect();
        groups.push(section("Your agents", "Press one for its accounts, options and program.", rows, k));
    }
    // Another machine is a row among these until there's one to list.
    let mut machines = host_rows(s, k, dark, width);
    let mut more = vec![
        link_row(
            SettingsSection::Models,
            "Models",
            "For new chats and for the titles of chats.",
            s.default_model().map_or("", |m| m.name.as_str()),
            k,
            dark,
        ),
        link_row(
            SettingsSection::Mcp,
            "Extra tools (MCP servers)",
            "Programs that give agents more to work with.",
            count(s.mcp_servers.iter().filter(|m| m.enabled).count()),
            k,
            dark,
        ),
    ];
    if s.listed_hosts().is_empty() {
        more.append(&mut machines);
    }
    groups.push(setting_group("For every agent", more, k));
    if !machines.is_empty() {
        groups.push(setting_group("Other machines", machines, k));
    }
    if !others.is_empty() {
        groups.push(available(s, others, k, dark, inner));
    }
    groups
}
