//! The bar that finds words, the same wherever it opens: over a chat, in Changes and in the terminal.

use rune::{El, Tx, icon, row};
use rune_kit::Kit;

use crate::icons;
use crate::state::Molly;
use crate::streamer::text;
use crate::theme::{self, MollyColors};

/// How tall it is, before what it lies on adds to it.
const HEIGHT: f32 = 28.0;

/// The words found: which one is being looked at, if any is, and how many there are.
#[derive(Clone, Copy)]
pub(crate) struct Found {
    pub at: Option<usize>,
    pub total: usize,
}

impl Found {
    fn says(self) -> String {
        match (self.at, self.total) {
            (_, 0) => "No matches".into(),
            (Some(at), total) => format!("{} of {total}", at + 1),
            (None, 1) => "1 match".into(),
            (None, total) => format!("{total} matches"),
        }
    }
}

/// `input` and all that goes with it in one row, which the caller gives a surface. `name` starts
/// each key. `found`: nothing while there are no words to find, and the keys that go from one match
/// to another wait until there is one. `step` goes on, or back.
pub(crate) fn bar(
    name: &str,
    input: El,
    found: Option<Found>,
    k: &Kit,
    mc: &MollyColors,
    step: impl Fn(&mut Molly, bool, &mut Tx) + Clone + 'static,
    close: impl Fn(&mut Molly, &mut Tx) + 'static,
) -> El {
    let key = |what: &str, glyph: &'static rune::Icon, label: &'static str| {
        row()
            .key(format!("{name}-{what}"))
            .role("button")
            .label(label)
            .help(label)
            .focusable(true)
            .size(24.0, 24.0)
            .radius(theme::RADIUS_ROW)
            .shrink_by(0.0)
            .center()
            .hover(mc.hover)
            .press(mc.press)
            .child(icon(glyph, theme::ICON_ROW).color(mc.text_muted))
    };
    let (back, on) = (step.clone(), step);
    let some = found.is_some_and(|f| f.total > 0);
    row()
        .key(format!("{name}-bar"))
        .role("search")
        .w_full()
        .h(HEIGHT)
        .pr(2.0)
        .gap(2.0)
        .center_y()
        .child(input.grow(1.0).min_w(0.0))
        .children(found.map(|f| {
            text(f.says())
                .key(format!("{name}-count"))
                .live_region(rune::LiveRegion::Polite)
                .font(k.ty.small)
                .color(mc.text_muted)
                .px(4.0)
                .shrink_by(0.0)
        }))
        .children(some.then(|| {
            key("prev", &icons::CHEVRON_UP, "Previous match").on_press_tx(move |s: &mut Molly, tx| back(s, false, tx))
        }))
        .children(some.then(|| {
            key("next", &icons::CHEVRON_DOWN, "Next match").on_press_tx(move |s: &mut Molly, tx| on(s, true, tx))
        }))
        .child(key("close", &icons::CLOSE, "Close find").on_press_tx(close))
}

/// The bar as a field of a panel's own.
pub(crate) fn docked(bar: El, focused: bool, k: &Kit, mc: &MollyColors) -> El {
    bar.radius(theme::RADIUS_TRACK).fill(if focused { mc.selected } else { mc.hover }).focus_visible_within_ring(
        1.0,
        -1.0,
        k.c.border_focus,
    )
}

/// The bar over a page: a small card, which is all the field there is.
pub(crate) fn floating(bar: El, mc: &MollyColors) -> El {
    row()
        .w_full()
        .padding(4.0)
        .radius(theme::RADIUS_PANEL)
        .fill(mc.popover_bg)
        .border(1.0, mc.card_edge)
        .box_shadow(mc.elevation.modal_contact)
        .child(bar)
}
