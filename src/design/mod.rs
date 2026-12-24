//! Designs: live pages of HTML, CSS and JavaScript on a board. Any model can write one, and so
//! can a person who drops, pastes or opens an HTML file.
//!
//! - `store.rs` keeps each page once, by what's in it. A change makes a new page and a card names
//!   the page it shows, so Undo, copies and variations never need the page's text.
//! - `source.rs` reads and changes a page's HTML as text: what can be tuned, and one element's
//!   words or style, without a model.
//! - `live.rs` runs pages in the browser engine, each cut off from the network, the person's
//!   files and every other page, and draws them on the board at its zoom.
//! - `starters/` are pages of Molly's own to begin with, for who has no agent or needs none.
//! - `guide.md` is the skill: what a model is told, only when someone asks for a design.

pub(crate) mod live;
pub(crate) mod source;
pub(crate) mod store;

pub(crate) use store::PageId;

/// What a design is told apart by while it's on a board: whose board, and which card.
pub(crate) type At = (crate::board::BoardKey, crate::board::model::CardId);

/// The size a design starts with, in CSS pixels, which are the board's points.
pub(crate) const DESKTOP: [f32; 2] = [1280.0, 800.0];
pub(crate) const TABLET: [f32; 2] = [820.0, 1180.0];
pub(crate) const PHONE: [f32; 2] = [390.0, 844.0];

/// The pages an empty design can start from: what each is called, and its HTML.
pub(crate) const STARTERS: [(&str, &str); 4] = [
    ("Landing page", include_str!("starters/landing.html")),
    ("Dashboard", include_str!("starters/dashboard.html")),
    ("Sign in", include_str!("starters/sign-in.html")),
    ("App screen", include_str!("starters/app.html")),
];

/// Everything about designs that lives while Molly runs.
#[derive(Default)]
pub(crate) struct Designs {
    pub store: store::Store,
    pub live: live::Live,
    /// What went wrong when a page ran, for the agent that made it.
    pub trouble: std::collections::HashMap<PageId, Trouble>,
    pub saving: Option<Saving>,
}

/// A picture of a whole page on its way to a file. It's taken while the person says where to.
pub(crate) struct Saving {
    pub page: PageId,
    pub screens: Option<Vec<live::Screen>>,
    pub to: Option<std::path::PathBuf>,
}

/// What went wrong in a page, in a few short lines.
#[derive(Debug, Default, PartialEq)]
pub(crate) struct Trouble {
    /// While it loaded. Loading it again without any clears these.
    pub loading: Vec<String>,
    /// Since then, as it was used: loading again says nothing about these.
    pub later: Vec<String>,
}

impl Trouble {
    pub fn lines(&self) -> Vec<&str> {
        self.loading.iter().chain(&self.later).map(String::as_str).collect()
    }
}
