//! What's known about a tab.

use std::time::Instant;

use browser_shared::message::{Cursor, Dialog, Permission, Rect, Size, Source};

use crate::TabId;
use crate::picture::Picture;
use crate::question::Question;

pub struct Tab {
    pub id: TabId,
    pub source: Source,
    pub url: String,
    pub title: String,
    pub loading: bool,
    /// Whether there's a page to go back to, and one to go forward to.
    pub back: bool,
    pub forward: bool,
    /// Why there's no page to see.
    pub broke: Option<Broke>,
    /// The last address asked for was one that doesn't open here, so the page before stayed.
    pub refused: bool,
    /// What's looked for in the page, and which match it stands at out of how many.
    pub finds: String,
    pub found: Option<(u32, u32)>,
    pub dialog: Option<Question<Dialog>>,
    /// One is answered at a time, the first one first.
    pub permissions: Vec<Question<Permissions>>,
    pub sign_in: Option<Question<Asks>>,
    /// The person pressed a link that another app opens.
    pub app_link: Option<Question<String>>,
    /// How many pop-ups were blocked. None that weren't waved away yet.
    pub blocked: Option<Question<u32>>,
    pub cursor: Cursor,
    /// The page's size next to how it was made: 1 is as it was made.
    pub zoom: f64,

    /// The engine's number for it. It changes when the tab begins again.
    pub(crate) number: u64,
    /// Where the engine last said it is. `url` is ahead of it while a page that was asked for loads.
    pub(crate) told_url: String,
    pub(crate) picture: Picture,
    /// A list the page opened, drawn above it, and where.
    pub(crate) list: Picture,
    pub(crate) list_at: Option<Rect>,
    pub(crate) size: Size,
    pub(crate) told_size: Size,
    pub(crate) shown: bool,
    pub(crate) hidden: Option<Instant>,
    pub(crate) awake: bool,
    pub(crate) frozen: bool,
    pub(crate) held: Held,
    pub(crate) over: bool,
    pub(crate) composing: bool,
    pub(crate) caret: Rect,
    /// Since when a list or a page scrolls, and the cursor that waits for it to end.
    pub(crate) scrolled: Option<Instant>,
    pub(crate) next_cursor: Option<Cursor>,
    pub(crate) wants: Option<u64>,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) struct Held {
    pub left: bool,
    pub middle: bool,
    pub right: bool,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Broke {
    /// The page's process ended.
    Crashed,
    /// It didn't load. The words are Chromium's, such as `ERR_NAME_NOT_RESOLVED`.
    Load(String),
}

/// What a site wants to use.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Permissions {
    pub origin: String,
    pub of: Vec<Permission>,
}

/// Who wants a name and a password.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Asks {
    pub origin: String,
    pub realm: String,
}

impl Tab {
    pub(crate) fn new(id: TabId, source: Source, url: String, size: Size) -> Tab {
        Tab {
            id,
            source,
            url,
            title: String::new(),
            loading: true,
            back: false,
            forward: false,
            broke: None,
            refused: false,
            finds: String::new(),
            found: None,
            dialog: None,
            permissions: Vec::new(),
            sign_in: None,
            blocked: None,
            app_link: None,
            cursor: Cursor::Arrow,
            zoom: 1.0,
            number: 0,
            told_url: String::new(),
            picture: Picture::default(),
            list: Picture::default(),
            list_at: None,
            size,
            told_size: size,
            shown: false,
            hidden: None,
            awake: false,
            frozen: false,
            held: Held::default(),
            over: false,
            composing: false,
            caret: Rect { x: 0.0, y: 0.0, w: 2.0, h: 18.0 },
            scrolled: None,
            next_cursor: None,
            wants: None,
        }
    }

    /// Its name for a strip of tabs.
    pub fn label(&self) -> String {
        if !self.title.is_empty() {
            return self.title.clone();
        }
        let bare = self.url.trim_start_matches("https://").trim_start_matches("http://").trim_end_matches('/');
        if matches!(bare, "" | "about:blank") { "New tab".to_owned() } else { bare.to_owned() }
    }

    /// The pixels of the picture it shows now.
    pub fn drawn(&self) -> Option<(u32, u32)> {
        self.picture.size()
    }

    /// How many pixels of the screen there are to a point of it.
    pub fn scale(&self) -> f64 {
        self.size.scale
    }

    /// Whether it's a page of the web, and not a file or a page Molly made.
    pub fn is_web(&self) -> bool {
        matches!(self.source, Source::Web(_))
    }

    /// A question that the page waits on. Until it's answered the page gets no clicks and no keys.
    pub(crate) fn asks(&self) -> bool {
        self.dialog.is_some() || self.sign_in.is_some()
    }

    /// Nothing of the page is left but where it was.
    pub(crate) fn clear(&mut self) {
        self.picture.clear();
        self.close_list();
        (self.dialog, self.sign_in, self.blocked, self.app_link, self.wants) = (None, None, None, None, None);
        self.permissions.clear();
        (self.held, self.over, self.composing) = (Held::default(), false, false);
        (self.cursor, self.next_cursor, self.scrolled) = (Cursor::Arrow, None, None);
    }

    pub(crate) fn close_list(&mut self) {
        self.list_at = None;
        self.list.clear();
    }

    /// It's in sight from now on, and so is what it asks.
    pub(crate) fn appears(&mut self, now: Instant) {
        self.hidden = None;
        if let Some(q) = &mut self.dialog {
            q.shows(now);
        }
        if let Some(q) = &mut self.sign_in {
            q.shows(now);
        }
        if let Some(q) = &mut self.blocked {
            q.shows(now);
        }
        if let Some(q) = &mut self.app_link {
            q.shows(now);
        }
        if let Some(q) = self.permissions.first_mut() {
            q.shows(now);
        }
    }
}
