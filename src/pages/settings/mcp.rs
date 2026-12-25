//! Settings › MCP servers: the servers Molly hands to ACP agents, added by hand or imported
//! from Claude Code.

use crate::streamer::text;
use rune::{El, col, row};
use rune_kit::{Kit, TextInput};

use super::{card, icon_action, just_done, now, press_row, row_action, section, setting_row, toggle};
use crate::overlays::dialogs::action_btn as button;
use crate::pages::empty::empty;
use crate::state::Molly;
use crate::{icons, theme};

/// Which agents these servers reach, since the others keep their own.
const REACH: &str =
    "For Antigravity, OpenCode and Copilot CLI. Claude Code and Codex use the servers in their own settings.";

/// The way to add one, in the header beside a list of servers.
pub(super) fn actions(s: &Molly, k: &Kit, mc: &theme::MollyColors) -> Option<El> {
    (!s.mcp_adding && !s.mcp_servers.is_empty()).then(|| add_button(k, mc))
}

fn add_button(k: &Kit, mc: &theme::MollyColors) -> El {
    button("mcp-add".into(), "Add server".into(), true, k, mc, |s: &mut Molly| {
        s.mcp_adding = true;
        s.mcp_form.error = None;
        s.pending_focus = Some("mcp-name");
    })
}

pub fn build(s: &Molly, k: &Kit, dark: bool) -> Vec<El> {
    let mc = theme::colors(dark);
    if s.mcp_adding {
        return vec![add_form(s, k, dark)];
    }
    let listed = crate::mcp::listed(s);
    if listed.is_empty() {
        return vec![empty(
            "An MCP server gives Antigravity, OpenCode and Copilot CLI more tools",
            None,
            Some(add_button(k, &mc)),
            k,
        )];
    }
    let rows = listed
        .into_iter()
        .map(|(srv, removed)| {
            let (gone, toggled) = (srv.name.clone(), srv.name.clone());
            if removed {
                let undo =
                    row_action(format!("mcp-undo-{gone}"), "Undo", k, &mc, move |s| s.undo_remove_mcp_server(&gone))
                        .label(format!("Undo removing {}", srv.name));
                return just_done(&srv.name, "Removed", Some(undo), k, &mc);
            }
            let controls = row()
                .gap(4.0)
                .center_y()
                .child(icon_action(
                    format!("mcp-remove-{}", srv.name),
                    &icons::TRASH,
                    format!("Remove {}", srv.name),
                    "Remove server",
                    mc.text_muted,
                    &mc,
                    move |s| s.remove_mcp_server(&gone),
                ))
                .child(toggle(
                    format!("mcp-on-{}", srv.name),
                    format!("Use {}", srv.name),
                    srv.enabled,
                    k,
                    dark,
                    move |s: &mut Molly| s.toggle_mcp_server(&toggled),
                ));
            setting_row(srv.name.clone(), srv.target(), controls, k).key(format!("mcp-row-{}", srv.name))
        })
        .collect();
    vec![section("Your servers", REACH, rows, k)]
}

/// Adds the server the form describes. The form goes once it's right, and the keyboard goes on to
/// what was added.
fn add_server(s: &mut Molly) {
    let name = s.mcp_form.name.text.trim().to_owned();
    s.add_mcp_server();
    if !s.mcp_adding {
        s.next_focus = Some(format!("mcp-on-{name}"));
    }
}

fn add_form(s: &Molly, k: &Kit, dark: bool) -> El {
    let c = &k.c;
    let mc = theme::colors(dark);
    let f = &s.mcp_form;
    let web = f.target.text.trim_start().starts_with("http");
    let field = |label: &'static str, input: El| {
        col().w_full().gap(8.0).child(text(label).font(k.ty.ui).color(c.text_base)).child(input)
    };
    let name = TextInput::new(&f.name)
        .label("Server name")
        .height(32.0)
        .width(None)
        .on_edit(|s: &mut Molly| &mut s.mcp_form.name)
        .on_submit(|s: &mut Molly, _| add_server(s))
        .build(k)
        .key("mcp-name");
    let target = TextInput::new(&f.target)
        .label("Command or URL")
        .height(32.0)
        .width(None)
        .placeholder("npx some-server or https://example.com/mcp")
        .on_edit(|s: &mut Molly| &mut s.mcp_form.target)
        .on_submit(|s: &mut Molly, _| add_server(s))
        .build(k);
    let args = TextInput::new(&f.args)
        .label("Arguments")
        .height(32.0)
        .width(None)
        .placeholder("Optional")
        .on_edit(|s: &mut Molly| &mut s.mcp_form.args)
        .on_submit(|s: &mut Molly, _| add_server(s))
        .build(k);
    let env = TextInput::new(&f.env)
        .label(if web { "Headers" } else { "Environment variables" })
        .height(32.0)
        .width(None)
        .placeholder("Optional, like NAME=value OTHER=value")
        .on_edit(|s: &mut Molly| &mut s.mcp_form.env)
        .on_submit(|s: &mut Molly, _| add_server(s))
        .build(k);
    let mut form = col()
        .key("mcp-add-form")
        .w_full()
        .py(theme::GUTTER)
        .gap(theme::SETTINGS_PAD)
        // The short way: no form at all.
        .child(
            press_row(
                "mcp-import",
                "Import from Claude Code",
                "Adds the servers it already uses.",
                now(if f.nothing_new { "No new servers" } else { "" }, &icons::CHEVRON_RIGHT, k, &mc),
                k,
                &mc,
            )
            .on_press(|s: &mut Molly| {
                s.import_claude_mcp();
                if !s.mcp_adding {
                    s.next_focus = Some("mcp-add".into());
                }
            }),
        )
        .child(field("Name", name))
        .child(field("Command or URL", target));
    if !web {
        form = form.child(field("Arguments", args));
    }
    form = form
        .child(field(if web { "Headers" } else { "Environment variables" }, env))
        .child(text("Molly keeps these values in its settings file.").font(k.ty.small).color(mc.text_muted).wrap());
    if let Some(e) = &f.error {
        form = form.child(text(e.clone()).font(k.ty.small).color(mc.danger_text).wrap());
    }
    card(
        form.child(
            row()
                .w_full()
                .gap(8.0)
                .center_y()
                .justify_end()
                .child(button("mcp-cancel".into(), "Cancel".into(), false, k, &mc, |s: &mut Molly| {
                    s.mcp_adding = false;
                    s.mcp_form = crate::mcp::McpForm::default();
                    s.next_focus = Some("mcp-add".into());
                }))
                .child(button("mcp-save".into(), "Add server".into(), true, k, &mc, |s: &mut Molly| add_server(s))),
        ),
        k,
    )
}
