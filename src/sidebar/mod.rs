//! Workspace navigation and Settings share the sidebar.

pub(crate) mod chat_facts;
mod main_nav;
pub(crate) mod settings_nav;
#[cfg(test)]
mod tests;

pub(crate) use chat_facts::{failed_scene, place as chat_place, scene as chats_scene, time_changes};
pub(crate) use main_nav::{SIDE_PAD_L, SIDE_PAD_R, in_sight, list_key, nav_row, out_of_sight, status_mark};

use rune::El;
use rune_kit::Kit;

use crate::state::{Molly, Route};

pub fn build(s: &Molly, k: &Kit, dark: bool) -> El {
    // Customizing the background: its choices take the sidebar, as Settings does, so the chat
    // card keeps its own layout and shows the background with nothing over it.
    if s.backdrop_preview.is_some() && s.route == Route::Chat {
        return crate::pages::backdrop_preview::panel(s, k, dark);
    }
    // One goes before the other can be read.
    crate::motion::piece(match s.route {
        Route::Settings(section) => settings_nav::build(s, section, k, dark),
        _ => main_nav::build(s, k, dark),
    })
}
