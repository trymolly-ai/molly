//! A project whose drive is unplugged, beside one that is there. Fixture only.

use super::Away;
use crate::state::{Molly, RailTab};
use crate::thread::Item;

/// A chat of its own on screen, with the workspace tools open.
pub(crate) fn chat(s: &mut Molly) {
    away(s, Away::Unplugged);
    s.active_thread = Some(9);
    s.rail.toggle();
    s.rail_tab = RailTab::Files;
}

/// A new chat about to start there, with words already in the box.
pub(crate) fn new_chat(s: &mut Molly) {
    away(s, Away::Unplugged);
    s.active_thread = None;
    s.composer = rune::TextEdit::new("Sort the photographs by year");
}

pub(crate) fn refused(s: &mut Molly) {
    away(s, Away::Refused);
    s.active_thread = None;
}

fn away(s: &mut Molly, why: Away) {
    crate::sidebar::chats_scene(s, 12);
    s.projects[1].path = "/Volumes/Archive/Field notes".into();
    s.threads.retain(|t| matches!(t.id, 1 | 5 | 6 | 9 | 10));
    for t in s.threads.iter_mut().filter(|t| t.project == Some(2)) {
        (t.cwd, t.resume_at) = (Some(s.projects[1].path.clone()), None);
    }
    if let Some(t) = s.threads.iter_mut().find(|t| t.id == 9) {
        t.push(Item::Assistant { text: "Three pieces are ready: the walk along the coast, the interview about seed libraries and the letters page. That leaves six pages for photographs.".into() });
    }
    s.project_folders.away.insert(2, why);
    s.active_project = Some(2);
}
