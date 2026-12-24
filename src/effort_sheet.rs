//! Every agent's reasoning icons at every level it offers, large and at their real size: the
//! `reasoning-icons` scene. Look here after changing a drawing in `effort_shapes.rs`.

use rune::{Cx, El, col, row, text};

use crate::agent::models::effort_label;
use crate::effort_glyph::{Glyph, effort_glyph};
use crate::state::Molly;
use crate::theme;

/// The longest list each agent has been seen or is written to offer, in its own order. The ones
/// without a list name their levels when they start, so a plain three stands in.
pub const LISTS: [(&str, &[&str]); 11] = [
    ("claude", &["low", "medium", "high", "xhigh", "max"]),
    ("codex", &["low", "medium", "high", "xhigh", "max", "ultra", "persistent"]),
    ("opencode", &["none", "minimal", "low", "medium", "high", "xhigh", "max", "default"]),
    ("antigravity", &["low", "medium", "high", "extra"]),
    ("pi", &["off", "minimal", "low", "medium", "high", "xhigh", "max"]),
    ("muse", &["none", "minimal", "low", "medium", "high", "xhigh", "max", "ultra"]),
    ("copilot", &["low", "medium", "high"]),
    ("cursor", &["low", "medium", "high"]),
    ("kiro", &["low", "medium", "high"]),
    ("fx", &["low", "medium", "high"]),
    ("acp", &["low", "medium", "high"]),
];

const LARGE: f32 = 48.0;
const CELL: f32 = 104.0;

pub fn view(s: &Molly, cx: &mut Cx<Molly>) -> El {
    let dark = s.is_dark(cx.system_dark());
    let k = theme::kit(dark, true);
    let mc = theme::colors(dark);
    let cell = |glyph: Glyph, name: String| {
        col().w(CELL).gap(8.0).items_center().child(effort_glyph(glyph, LARGE, mc.text_muted)).child(
            row()
                .gap(4.0)
                .center_y()
                .child(effort_glyph(glyph, theme::ICON_ROW, mc.text_muted))
                .child(text(name).font(k.ty.ui_compact).color(mc.text_muted)),
        )
    };
    let line = |(id, levels): (&'static str, &'static [&'static str])| {
        let list: Vec<(&str, &str)> = levels.iter().map(|l| (*l, *l)).collect();
        let mut line = row()
            .key(format!("icons-{id}"))
            .gap(0.0)
            .center_y()
            .child(text(crate::agent::provider_name(id)).font(k.ty.ui).color(mc.text).w(120.0))
            .children(levels.iter().map(|l| cell(Glyph::new(&list, l), effort_label(l))));
        if id == "claude" {
            line = line.child(cell(Glyph::new(&list, "high").with_mode(), "Ultracode".to_owned()));
        }
        line
    };
    col().key("reasoning-icons").w_full().h_full().fill(mc.page_card).padding(24.0).gap(24.0).children(LISTS.map(line))
}
