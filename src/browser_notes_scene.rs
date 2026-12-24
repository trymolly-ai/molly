//! Scenes of commenting on a page (`--scene browser-comments`), over a stand-in page: the picture
//! `MOLLY_SCENE_PAGE` names (a PNG at 2x), or a plain gradient. The page draws its own pins, so
//! they're in the picture or not at all.

use rune::TextEdit;
use serde_json::{Value, json};

use crate::browser_notes::{Open, Place, Set};
use crate::state::{Molly, RailTab};
use crate::thread::{Item, Thread};

const URL: &str = "http://localhost:5173/";

/// The stand-in page open in the rail beside its chat, with comment mode on.
fn page(s: &mut Molly) -> &mut Set {
    let mut t = Thread::new(1, "Fernhill home page".into(), None);
    t.push(Item::User {
        text: "Build the home page from the sketch".into(),
        attachments: Vec::new(),
        context: Vec::new(),
        checkpoint: None,
    });
    t.push(Item::Assistant { text: "The page is running at http://localhost:5173. The three newest pieces come from the shop, so they change on their own.".into() });
    s.threads.push(t);
    s.next_thread_id = 2;
    s.open_chat(1);
    s.draft_thread = Some(1);
    s.rail.toggle();
    s.rail_tab = RailTab::Browser;
    let b = &mut s.browser;
    // Calls to the engine go nowhere, but they go.
    std::mem::forget(b.host.capture_sent());
    let tab = b.host.insert_mock_tab(URL, "Fernhill Pottery", browser_pane::EngineStatus::Ready);
    let picture = std::env::var_os("MOLLY_SCENE_PAGE").and_then(|path| image::open(path).ok());
    if let Some(picture) = picture {
        let mut page = picture.into_rgba8();
        for px in page.pixels_mut() {
            px.0.swap(0, 2);
        }
        b.host.set_mock_frame(tab, page.width(), page.height(), page.into_raw());
    }
    b.tabs.push(tab);
    b.active = Some(tab);
    b.address = TextEdit::new(URL);
    s.browser.notes.chat = s.active_thread;
    s.browser.notes.stand_in(tab);
    s.browser.toggle_notes().expect("a page is open");
    s.browser.set_here().expect("comment mode is on")
}

fn mark(kind: &str, tag: &str, name: &str, strokes: usize) -> Value {
    let area = if kind == "element" { Value::Null } else { json!([0.0, 0.0, 1.0, 120.0]) };
    let line = json!([[0.1, 0.2], [0.8, 0.7]]);
    json!({
        "kind": kind, "at": [0.5, 0.5], "box": area, "strokes": vec![line; strokes],
        "anchor": { "path": "main", "tag": tag, "text": name }, "about": { "selector": tag, "name": name, "text": "" },
    })
}

/// Three comments as they'd be after a minute with the page.
fn comments(set: &mut Set) {
    set.keep(
        1,
        URL,
        &mark("element", "button", "See the new glazes", 0),
        "Make this the only filled button on the page",
    );
    set.keep(
        2,
        URL,
        &mark("region", "section", "", 1),
        "These three cards should line up with the heading above them, and the photos need the same height",
    );
    set.keep(3, URL, &mark("element", "button", "Basket", 0), "Show how many pieces are in it");
}

/// The first comment, being written beside its button.
pub fn card(s: &mut Molly) {
    let set = page(s);
    set.draft(1, URL, &mark("element", "button", "See the new glazes", 0), [24.0, 224.6, 168.0, 40.0, 162.0, 238.6]);
    set.edit = TextEdit::new("Make this the only filled button on the page");
}

/// The list, open, with one comment left out and one under the pointer.
pub fn list(s: &mut Molly) {
    let set = page(s);
    comments(set);
    set.list = true;
    set.notes[2].on = false;
    set.lit = Some(2);
}

/// Comments whose elements went away or are on another page, one of them being edited.
pub fn gone(s: &mut Molly) {
    let set = page(s);
    comments(set);
    set.notes[0].place = Place::Gone;
    set.notes[2].url = "http://localhost:5173/classes".into();
    set.notes[2].title = "Classes at Fernhill".into();
    set.list = true;
    set.edit = TextEdit::new(set.notes[1].text.clone());
    set.open = Some(Open::row(2));
}

/// Comment mode left with comments still to send.
pub fn waiting(s: &mut Molly) {
    comments(page(s));
    s.browser.stop_notes();
}
