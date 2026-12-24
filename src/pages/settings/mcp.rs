//! Settings › MCP servers: the servers Molly hands to ACP agents, added by hand or imported
//! from Claude Code.

use rune::{El, col, row};
use crate::streamer::text;
use rune_kit::{Kit, TextInput};

use crate::pages::empty::empty;
use super::{in_sight, disclosure_row, icon_action, just_done, now, press_row, setting_group, setting_row, toggle};
use crate::overlays::dialogs::action_btn as button;
use crate::state::Molly;
use crate::{icons, theme};

/// Which agents these servers reach, since the others keep their own.
const REACH: &str = "For Antigravity, OpenCode and Copilot CLI. Claude Code and Codex use the servers in their own settings.";

/// The way to add one, in the header beside a list of servers.
pub(super) fn actions(s: &Molly, k: &Kit, mc: &theme::MollyColors) -> Option<El> {
    (!s.mcp_adding && !s.mcp_servers.is_empty()).then(|| add_button(k, mc))
}

fn add_button(k: &Kit, mc: &theme::MollyColors) -> El {
    button("mcp-add".into(), "Add server".into(), true, k, mc, |s: &mut Molly| {
        s.mcp_adding = true;
        s.mcp_form.error = None;
        s.pending_focus = Some("mcp-name");
    }).help(REACH)
}

pub fn build(s: &Molly, k: &Kit, dark: bool) -> Vec<El> {
    let mc = theme::colors(dark);
    if s.mcp_adding {
        return vec![add_form(s, k, dark)];
    }
    let listed = crate::mcp::listed(s);
    if listed.is_empty() {
        return vec![empty("An MCP server gives Antigravity, OpenCode and Copilot CLI more tools", None, Some(add_button(k, &mc)), k)];
    }
    // What a server runs, or where it is, waits for the pointer: its name is what tells it apart.
    let rows = listed.into_iter().map(|(srv, removed)| {
        let (gone, toggled) = (srv.name.clone(), srv.name.clone());
        if removed {
            let undo = in_sight(format!("mcp-undo-{gone}"), "Undo", k, &mc, move |s| s.undo_remove_mcp_server(&gone)).label(format!("Undo removing {}", srv.name));
            return just_done(&srv.name, "Removed", Some(undo), k, &mc);
        }
        let controls = row().gap(4.0).center_y()
            .child(icon_action(format!("mcp-remove-{}", srv.name), &icons::TRASH, format!("Remove {}", srv.name), "Remove server",
                mc.text_muted, &mc, move |s| s.remove_mcp_server(&gone)).group_opacity(0.0, 1.0))
            .child(toggle(format!("mcp-on-{}", srv.name), format!("Use {}", srv.name), srv.enabled, k, dark, move |s: &mut Molly| s.toggle_mcp_server(&toggled)));
        setting_row(srv.name.clone(), srv.target(), controls, k).key(format!("mcp-row-{}", srv.name)).hover_group()
    }).collect();
    vec![setting_group("", rows, k)]
}

fn add_form(s: &Molly, k: &Kit, dark: bool) -> El {
    let c = &k.c;
    let mc = theme::colors(dark);
    let f = &s.mcp_form;
    let web = f.target.text.trim_start().starts_with("http");
    let field = |label: &'static str, input: El| {
        col()
            .w_full()
            .gap(8.0)
            .child(text(label).font(k.ty.ui).color(c.text_base))
            .child(input)
    };
    let name = TextInput::new(&f.name)
        .label("Server name")
        .height(32.0)
        .width(None)
        .on_edit(|s: &mut Molly| &mut s.mcp_form.name)
        .on_submit(|s: &mut Molly, _| s.add_mcp_server())
        .build(k).key("mcp-name");
    let target = TextInput::new(&f.target)
        .label("Command or URL")
        .height(32.0)
        .width(None)
        .placeholder("npx some-server or https://example.com/mcp")
        .on_edit(|s: &mut Molly| &mut s.mcp_form.target)
        .on_submit(|s: &mut Molly, _| s.add_mcp_server())
        .build(k);
    let args = TextInput::new(&f.args)
        .label("Arguments")
        .height(32.0)
        .width(None)
        .placeholder("Optional")
        .on_edit(|s: &mut Molly| &mut s.mcp_form.args)
        .on_submit(|s: &mut Molly, _| s.add_mcp_server())
        .build(k);
    let env = TextInput::new(&f.env)
        .label(if web { "Headers" } else { "Environment variables" })
        .height(32.0)
        .width(None)
        .placeholder("Optional, like NAME=value OTHER=value")
        .on_edit(|s: &mut Molly| &mut s.mcp_form.env)
        .on_submit(|s: &mut Molly, _| s.add_mcp_server())
        .build(k);
    let mut form = col()
        .key("mcp-add-form")
        .w_full()
        .px(theme::SETTINGS_PAD)
        .gap(theme::SETTINGS_PAD)
        // The short way: no form at all.
        .child(press_row("mcp-import", "Import from Claude Code", "", now(if f.nothing_new { "No new servers" } else { "" }, &icons::CHEVRON_RIGHT, k, &mc), k, &mc).on_press(Molly::import_claude_mcp))
        .child(field("Name", name))
        .child(field("Command or URL", target));
    // Most servers need neither, so they wait behind a press.
    let open = s.settings_rest || !f.args.text.is_empty() || !f.env.text.is_empty();
    form = form.child(disclosure_row("mcp-more", if web { "Headers" } else { "Arguments and environment variables" }, open, k, &mc, move |s| s.settings_rest = !open));
    if open {
        if !web { form = form.child(field("Arguments", args)); }
        form = form.child(field(if web { "Headers" } else { "Environment variables" }, env))
            .child(text("Molly keeps these values in its settings file.").font(k.ty.small).color(mc.text_muted).wrap());
    }
    if let Some(e) = &f.error {
        form = form.child(text(e.clone()).font(k.ty.small).color(mc.danger_text).wrap());
    }
    form.child(
        row()
            .w_full()
            .gap(8.0)
            .center_y()
            .justify_end()
            .child(button("mcp-cancel".into(), "Cancel".into(), false, k, &mc, |s: &mut Molly| {
                s.mcp_adding = false;
                s.mcp_form = crate::mcp::McpForm::default();
            }))
            .child(button("mcp-save".into(), "Add server".into(), true, k, &mc, |s: &mut Molly| s.add_mcp_server())),
    )
}
