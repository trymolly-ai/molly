//! What went wrong with Molly's saved files, and the ways on. It sits on the chat box, tucked
//! behind it like a usage limit (`composer::shelf`). A page without a box says it at its top, and
//! only while Molly can't save; anything else waits at the box.

use rune::{El, icon, row, text};
use rune_kit::Kit;

use crate::icons;
use crate::overlays::dialogs::{quiet_labeled, quiet_shell};
use crate::state::Molly;
use crate::theme::{self, MollyColors};

/// Room for the words beside the keys. With less, the keys go under them.
const WORDS: f32 = 260.0;

/// The line for the chat box.
pub(crate) fn build(s: &Molly, k: &Kit, mc: &MollyColors) -> Option<El> {
    let store = s.store.as_ref()?;
    let message = store.alert()?;
    let reveal = quiet_labeled("storage-reveal", "Show files", k, mc, Molly::reveal_storage)
        .label(format!("Show Molly’s files in {}", crate::desktop::FILE_MANAGER))
        .tab_always(true);
    let update = store.needs_update().then(|| {
        let update = if s.update.is_some() {
            quiet_labeled("storage-update", "View update", k, mc, Molly::open_update)
        } else if s.update_checking {
            let status = "Checking for updates";
            // Keep existing keyboard focus until the result arrives. Skip new Tab visits.
            quiet_shell("storage-update", status, mc)
                .busy(true)
                .aria_disabled(true)
                .tab_index(-1)
                .child(text(status).font(k.ty.ui).color(mc.text_muted))
        } else {
            quiet_labeled("storage-update", "Check for updates", k, mc, Molly::check_for_updates)
        };
        update.min_w(172.0).tab_always(true)
    });
    // Over once read, unlike a save that still fails.
    let close = (!store.not_saving()).then(|| {
        row()
            .key("storage-close")
            .role("button")
            .label("Close message")
            .help("Close")
            .focusable(true)
            .size(28.0, 28.0)
            .shrink_by(0.0)
            .center()
            .radius(theme::RADIUS_ROW)
            .hover(mc.hover)
            .press(mc.press)
            .on_press(|s: &mut Molly| {
                if let Some(store) = &mut s.store {
                    store.close_alert();
                }
            })
            .child(icon(&icons::CLOSE, theme::ICON_ROW).color(mc.text_muted))
    });
    let words = row()
        .grow(1.0)
        .min_w(WORDS)
        .gap(theme::GUTTER)
        .center_y()
        .child(icon(&icons::ALERT, theme::ICON_ROW).color(mc.text_muted).shrink_by(0.0).a11y_hidden())
        .child(text(message.into_owned()).font(k.ty.ui).color(mc.text).wrap().min_w(0.0).shrink());
    Some(
        row()
            .key("workspace-save-error")
            .role("alert")
            .w_full()
            .min_h(28.0)
            .pl(theme::GUTTER)
            .gap(4.0)
            .center_y()
            .flex_wrap()
            .child(words)
            .child(row().min_w(0.0).shrink().gap(4.0).flex_wrap().child(reveal).children(update).children(close)),
    )
}

/// The same at the top of a page with no chat box.
pub(crate) fn card(s: &Molly, k: &Kit, mc: &MollyColors) -> Option<El> {
    s.store.as_ref().filter(|store| store.not_saving())?;
    build(s, k, mc).map(|line| {
        rune::col().w_full().shrink_by(0.0).padding(4.0).radius(theme::RADIUS_OVERLAY).fill(mc.card_panel).child(line)
    })
}
