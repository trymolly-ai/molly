//! The dialog that adds another account of a coding agent.

use rune::{El, col, icon, row, text};
use rune_kit::{Kit, TextInput};

use super::dialogs;
use crate::state::{Molly, Overlay};
use crate::{icons, theme};

pub fn build(s: &Molly, provider: &'static str, k: &Kit, dark: bool) -> El {
    let mc = theme::colors(dark);
    let form = &s.account_form;
    let title = format!("Add {} account", crate::agent::provider_name(provider));
    let name = TextInput::new(&form.name)
        .label("Account name (optional)")
        .placeholder("Account name (optional)")
        .height(32.0)
        .width(None)
        .on_edit(|s: &mut Molly| &mut s.account_form.name)
        .build(k)
        .key("account-label");
    let mut body = col().w_full().gap(theme::GUTTER).child(name);
    let mut footer = None;
    if form.using_key {
        let hint = if provider == "codex" {
            "Codex saves this key in its own profile. API usage is billed separately from ChatGPT."
        } else {
            "Your Mac stores this key in Keychain. API usage is billed separately from Claude."
        };
        let key = TextInput::new(&form.key)
            .secure()
            .label("API key")
            .placeholder("API key")
            .height(32.0)
            .width(None)
            .on_edit(|s: &mut Molly| &mut s.account_form.key)
            .on_change(|s: &mut Molly, _| s.account_form.error = None)
            .on_submit(move |s: &mut Molly, _| s.start_account_login(provider, false))
            .build(k)
            .key("account-key");
        body = body.child(key).child(text(hint).font(k.ty.small).color(mc.text_muted).wrap());
        footer = Some(
            row()
                .gap(theme::GUTTER)
                .child(dialogs::quiet_labeled("account-back", "Back", k, &mc, |s| {
                    s.account_form.key = Default::default();
                    s.account_form.using_key = false;
                    s.account_form.error = None;
                    s.pending_focus = Some("account-api");
                }))
                .child(dialogs::primary_btn("account-save", "Save API key", false, k, &mc, move |s| {
                    s.start_account_login(provider, false)
                })),
        );
    } else {
        let choice = |key: &'static str, glyph: &'static rune::Icon, title: &'static str, note: &'static str| {
            row()
                .key(key)
                .role("button")
                .label(title)
                .help(note)
                .focusable(true)
                .w_full()
                .center_y()
                .gap(12.0)
                .padding(theme::GUTTER)
                .radius(theme::RADIUS_ROW)
                .hover(mc.hover)
                .press(mc.press)
                .child(icon(glyph, theme::ICON_ROW).color(mc.text_muted))
                .child(
                    col()
                        .grow(1.0)
                        .min_w(0.0)
                        .child(text(title).font(k.ty.ui_medium).color(mc.text))
                        .child(text(note).font(k.ty.small).color(mc.text_muted).wrap()),
                )
                .child(icon(&icons::CHEVRON_RIGHT, 12.0).color(mc.text_muted))
        };
        if s.provider_bin(provider).is_some() {
            let (title, note) = match provider {
                "claude" => ("Sign in with Claude", "Keep your own work and personal profiles separate."),
                "codex" => ("Sign in with ChatGPT", "Use a personal or workspace subscription."),
                _ => ("Connect with OpenCode", "Choose a provider, then sign in or use an API key."),
            };
            body = body.child(
                choice("account-sign-in", &icons::USER, title, note)
                    .on_press(move |s: &mut Molly| s.start_account_login(provider, false)),
            );
            if provider == "claude" {
                body = body.child(
                    choice(
                        "account-console",
                        &icons::EXTERNAL,
                        "Sign in with Claude Console",
                        "Use API billing through your organization.",
                    )
                    .on_press(move |s: &mut Molly| s.start_account_login(provider, true)),
                );
            }
            if provider == "codex" || provider == "claude" && cfg!(target_os = "macos") {
                body = body.child(
                    choice(
                        "account-api",
                        &icons::KEY,
                        "Use an API key",
                        "Pay for usage separately from your subscription.",
                    )
                    .on_press(|s: &mut Molly| {
                        s.account_form.using_key = true;
                        s.account_form.error = None;
                        s.pending_focus = Some("account-key");
                    }),
                );
            }
        } else {
            body = body.child(
                text("Install the agent and turn it on to sign in, or link an existing profile.")
                    .font(k.ty.ui)
                    .color(mc.text_muted)
                    .wrap(),
            );
        }
        body = body.child(
            choice(
                "account-folder",
                &icons::FOLDER,
                "Link an existing profile",
                "Choose a configuration folder you already use.",
            )
            .on_press_tx(move |_: &mut Molly, tx| {
                let options = rune::FileDialogOptions { title: "Choose a profile folder".into(), ..Default::default() };
                tx.open_folder(options, move |s: &mut Molly, picked, _| {
                    if s.overlay != Some(Overlay::AddAccount(provider)) {
                        return;
                    }
                    match picked {
                        Ok(Some(path)) => s.link_account(provider, &path),
                        Ok(None) => {}
                        Err(e) => {
                            s.pick_folder_without_portal("Choose a profile folder", e.to_string(), move |s, path| {
                                if s.overlay == Some(Overlay::AddAccount(provider)) {
                                    s.link_account(provider, &path);
                                }
                            })
                        }
                    }
                });
            }),
        );
    }
    body = body.children(
        form.error
            .map(|message| crate::streamer::text(message).role("alert").font(k.ty.small).color(mc.danger_text).wrap()),
    );
    dialogs::modal_frame("add-account", title, 408.0, k, &mc, body, footer)
}
