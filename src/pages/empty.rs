//! What an empty page or panel says: what belongs there or how to start, in one line, and its action.
//! One shape everywhere: no picture, no second title. The action is filled on a page of its own.
//! Beside a chat it's quiet (`dialogs::quiet_labeled`), because the chat has the main key.

use rune::{Align, El, col, row};
use rune_kit::Kit;

use crate::streamer::text;
use crate::theme;

/// `more` is for what someone has to know first, such as where a sign-in goes. Without a picture
/// or a title over it, the line itself is what the page is for.
pub(crate) fn empty(says: impl Into<String>, more: Option<String>, action: Option<El>, k: &Kit) -> El {
    let c = &k.c;
    col().w_full().grow(1.0).min_h(24.0 * theme::GUTTER).center().px(theme::SETTINGS_GAP).child(
        col()
            .key("page-empty")
            .w_full()
            .items_center()
            .gap(theme::GUTTER)
            .child(
                text(says.into())
                    .font(k.ty.ui_medium)
                    .color(c.text_base)
                    .align(Align::Center)
                    .wrap()
                    .max_w(60.0 * theme::GUTTER),
            )
            .children(more.map(|more| {
                text(more).font(k.ty.ui).color(c.text_muted).align(Align::Center).wrap().max_w(45.0 * theme::GUTTER)
            }))
            .children(
                action
                    .map(|action| row().w_full().justify_center().pt(theme::GUTTER).child(action.shrink().min_w(0.0))),
            ),
    )
}
