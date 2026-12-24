//! Spring-animated segmented control: equal-width segments inside a quiet translucent,
//! borderless groove with a raised thumb that smoothly glides between options on click.

use rune::{El, Spring, el, row, text};
use rune_kit::Kit;

use crate::state::Molly;
use crate::theme;

pub struct SegOption<'a> {
    pub key: &'a str,
    pub label: &'a str,
}

/// The narrowest track that shows every one of `options` whole.
pub fn least_width(options: &[SegOption], k: &Kit) -> f32 {
    let name = options.iter().map(|o| rune::text::advance(o.label, k.ty.text_xsmall_medium)).fold(0.0, f32::max);
    options.len() as f32 * (name + 2.0 * 8.0 + 2.0) + 2.0 * (theme::RADIUS_TRACK - theme::RADIUS_ROW)
}

/// Builds a spring-animated segmented control whose raised indicator slides cleanly
/// between cells via Rune's grid_cell layout spring (`k.motion.control`, none under Reduce
/// Motion). `label` names the group for VoiceOver: the visible row title it sets.
pub fn build(
    group_key: &'static str,
    label: &str,
    options: &[SegOption],
    selected: usize,
    height: f32,
    width: Option<f32>,
    k: &Kit,
    dark: bool,
    on_pick: impl Fn(&mut Molly, usize) + Clone + 'static,
) -> El {
    let c = &k.c;
    let mc = theme::colors(dark);
    let n = options.len().max(1);
    let outer_r = theme::RADIUS_TRACK;
    let inner_r = theme::RADIUS_ROW;
    let inset = outer_r - inner_r;
    let inner_h = height - 2.0 * inset;

    let indicator = el()
        .key(format!("{group_key}-thumb"))
        .grid_cell(selected.min(n - 1))
        .h(inner_h)
        .radius(inner_r)
        .fill(mc.segment_thumb)
        .border(1.0, mc.thumb_edge())
        .motion(k.motion.control)
        .a11y_hidden();

    let mut container = row()
        .key(group_key)
        .role("radiogroup")
        .label(label)
        // One Tab stop, on the choice; the arrow keys move it.
        .focus_group()
        .equal_columns(n)
        .h(height)
        .padding(inset)
        .gap(2.0)
        .radius(outer_r)
        // A translucent layer, not a recessed well, so it reads the same on any card.
        .fill(mc.hover)
        .center_y()
        .child(indicator);

    if let Some(w) = width {
        container = container.w(w);
    } else {
        container = container.w_full();
    }

    for (i, opt) in options.iter().enumerate() {
        let active = i == selected;
        let cb = on_pick.clone();
        let mut name = text(opt.label)
            .font(k.ty.text_xsmall_medium)
            .color(if active { c.text_base } else { c.text_muted });
        if !active {
            name = name.group_color(c.text_base);
        }
        let mut seg = row()
            .key(opt.key)
            .role("radio")
            .label(opt.label)
            .checked(active)
            .focusable(true)
            .focus_selected(active)
            .grid_cell(i)
            .h(inner_h)
            .px(8.0)
            .center()
            .radius(inner_r)
            .motion(Spring::NONE)
            .on_press(move |s: &mut Molly| cb(s, i))
            .child(name);
        // Only the thumb has a fill. A hover or press fill here looks like a second choice, and
        // shows as a box of its own while the thumb slides in. The choice already made has
        // nothing to offer the pointer, so it doesn't react.
        if !active {
            seg = seg.hover_group().press_scale(0.96);
        }
        container = container.child(seg);
    }

    container
}
