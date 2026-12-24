//! An archived chat opened from Settings › Archived chats, to read before it's restored or left
//! where it is.

use rune::{El, ScrollSpec, col, icon, row, text};
use rune_kit::Kit;

use crate::icons;
use crate::overlays::dialogs::primary_btn;
use crate::state::{Molly, SettingsSection};
use crate::streamer::one_line;
use crate::theme;
use crate::thread::Thread;

/// The whole chat, as its page shows it. What would go on with it waits for Restore chat, which
/// stands where no second press of a double press on the list can land.
pub(super) fn read(s: &Molly, t: &Thread, k: &Kit, dark: bool, width: f32) -> El {
    let mc = theme::colors(dark);
    let id = t.id;
    let list = SettingsSection::Archived.label();
    let back = crate::shell::header_icon_btn(
        "settings-back",
        &icons::ARROW_LEFT,
        "Back to Archived chats",
        false,
        k,
        &mc,
        Molly::leave_settings_page,
    );
    let place = (width - crate::shell::header_inset(s) >= super::TOOLS_IN_HEADER_W).then(|| {
        row()
            .gap(theme::GUTTER)
            .center_y()
            .shrink_by(0.0)
            .child(text(list).font(k.ty.ui).color(mc.text_muted))
            .child(icon(&icons::CHEVRON_RIGHT, theme::ICON_DETAIL).color(mc.text_quiet).a11y_hidden())
    });
    let header =
        crate::shell::pane_header(
            "settings-header",
            crate::shell::header_inset(s),
            k,
            row().center_y().gap(theme::GUTTER).child(back).children(place).child(
                one_line(t.title.clone()).role("heading").font(k.ty.ui_medium).color(mc.text).shrink().min_w(0.0),
            ),
            primary_btn(RESTORE, "Restore chat", false, k, &mc, move |s| {
                s.leave_settings();
                s.restore_thread(id);
                s.open_chat(id);
            }),
        );
    let words = col()
        .key(crate::pages::chat::timeline_key(id))
        .w_full()
        .grow(1.0)
        .min_h(0.0)
        .items_center()
        .child(crate::pages::timeline::build(s, t, k, dark, width))
        .scroll(ScrollSpec::stick_bottom());
    col()
        .key("settings-page-archived-chat")
        .w_full()
        .h_full()
        .items_center()
        .fill(k.c.bg_base)
        .child(header)
        .child(words)
}

pub(crate) const RESTORE: &str = "archived-restore";
