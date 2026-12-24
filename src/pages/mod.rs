//! Main route dispatcher for Molly's page card.

pub(crate) mod ask;
pub(crate) mod ask_scenes;
pub(crate) mod attachments;
pub(crate) mod backdrop_preview;
pub(crate) mod changed;
pub(crate) mod chat;
pub(crate) mod choices;
mod code;
pub(crate) mod composer;
pub(crate) mod composer_scenes;
#[cfg(test)]
mod composer_tests;
pub(crate) mod empty;
pub(crate) mod find;
mod form_card;
pub(crate) mod launch;
pub(crate) mod model_scenes;
pub(crate) mod place;
pub(crate) mod pr_detail;
pub(crate) mod progress;
mod pull_requests;
pub(crate) mod resume;
pub(crate) mod run_panel;
pub(crate) mod send_button;
pub(crate) mod settings;
pub(crate) mod split;
pub(crate) mod storage_line;
pub(crate) mod timeline;
pub(crate) mod trail;
mod trouble;
pub(crate) use trouble::sign_in_key;
pub(crate) mod reading_scenes;
pub(crate) mod trail_scenes;
mod waiting;
pub(crate) mod welcome;

use rune::El;
use rune_kit::Kit;

use crate::state::{Molly, Route};

pub fn build(
    s: &Molly,
    k: &Kit,
    dark: bool,
    layout: Option<&crate::panes::Node>,
    size: (f32, f32),
    show_toast: bool,
) -> El {
    let page = route(s, k, dark, layout, size, show_toast);
    // The box of a chat just begun is seen all the way to its place, so only what's new fades in.
    if s.active_thread.is_some_and(|id| s.just_begun(id)) {
        crate::motion::leaves(page)
    } else {
        crate::motion::page(page)
    }
}

fn route(
    s: &Molly,
    k: &Kit,
    dark: bool,
    layout: Option<&crate::panes::Node>,
    size: (f32, f32),
    show_toast: bool,
) -> El {
    let (width, _) = size;
    // Customizing the background: its sample chat stands in for the page.
    if let (Route::Chat, Some(p)) = (s.route, s.backdrop_preview.as_ref()) {
        return backdrop_preview::build(s, p, k, dark, width);
    }
    if s.board_showing() {
        return crate::board::view::build(s, k, dark, size, show_toast);
    }
    match s.route {
        Route::Chat => match layout {
            Some(tree) => split::build(s, k, dark, tree, size, show_toast),
            None => chat::build(s, k, dark, width, show_toast),
        },
        Route::PullRequests => pull_requests::build(s, k, dark, width),
        Route::Settings(section) => settings::build(s, section, k, dark, width),
    }
}
