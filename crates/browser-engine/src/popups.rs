//! Pages that a page opens. No window ever appears: each becomes a tab of Molly's, one for each press
//! or key of the person's, and the rest wait until the person asks for them.

use std::cell::{Cell, RefCell};

use browser_shared::address::{self, Place};
use browser_shared::message::ToMolly;
use cef::*;

use crate::channel::say;
use crate::tabs::{self, Tab};
use crate::text;

/// Longer ones aren't opened. Signing in can put a whole request in an address, and RFC 9110 has every
/// server take 8000 bytes. Few take more than twice that. A page could fill the memory otherwise, with
/// `MOST_BLOCKED` of these in each tab.
pub const LONGEST_ADDRESS: usize = 16 << 10;
/// As many as Chromium keeps (`kMaximumNumberOfPopups`).
const MOST_BLOCKED: usize = 25;

#[derive(Default)]
pub struct Popups {
    /// The person pressed something since the last one opened.
    pressed: Cell<bool>,
    blocked: RefCell<Vec<String>>,
}

impl Popups {
    pub fn pressed(&self) {
        self.pressed.set(true);
    }

    /// Another page is there, which didn't ask for these.
    pub fn clear(&self, tab: &Tab) {
        if !self.blocked.take().is_empty() {
            say(ToMolly::Blocked { tab: tab.number, count: 0 });
        }
    }

    /// `gesture` is what Chromium says. It counts a press too often, so the engine keeps its own count.
    pub fn wants(&self, tab: &Tab, url: &str, gesture: bool, behind: bool) {
        let url = if url.is_empty() { "about:blank" } else { url };
        if url.len() > LONGEST_ADDRESS {
            return;
        }
        if !address::may_load(url, Place::Page) {
            if gesture {
                offer_app_link(tab, url);
            }
            return;
        }
        if tab.preview.is_none() && gesture && self.pressed.replace(false) {
            say(ToMolly::OpensTab { from: tab.number, url: url.into(), behind });
        } else {
            self.block(tab, url);
        }
    }

    pub fn block(&self, tab: &Tab, url: &str) {
        let count = {
            let mut blocked = self.blocked.borrow_mut();
            if blocked.len() >= MOST_BLOCKED {
                return;
            }
            blocked.push(url.into());
            blocked.len() as u32
        };
        say(ToMolly::Blocked { tab: tab.number, count });
    }

    pub fn open_blocked(&self, tab: &Tab) {
        let Some(url) = self.blocked.borrow_mut().pop() else { return };
        say(ToMolly::OpensTab { from: tab.number, url, behind: false });
        say(ToMolly::Blocked { tab: tab.number, count: self.blocked.borrow().len() as u32 });
    }
}

/// The person pressed a link that another app opens. Molly asks before it does.
pub fn offer_app_link(tab: &Tab, url: &str) -> bool {
    let offered = tab.origin().is_some() && address::app_link(url);
    if offered {
        say(ToMolly::AppLink { tab: tab.number, url: url.into() });
    }
    offered
}

wrap_life_span_handler! {
    pub struct Life { tab: u64 }

    impl LifeSpanHandler {
        fn on_before_popup(
            &self,
            _browser: Option<&mut Browser>,
            _frame: Option<&mut Frame>,
            _popup: i32,
            url: Option<&CefString>,
            _name: Option<&CefString>,
            disposition: WindowOpenDisposition,
            gesture: i32,
            _features: Option<&PopupFeatures>,
            _window: Option<&mut WindowInfo>,
            _client: Option<&mut Option<Client>>,
            _settings: Option<&mut BrowserSettings>,
            _extra: Option<&mut Option<DictionaryValue>>,
            _no_javascript: Option<&mut i32>,
        ) -> i32 {
            wants(self.tab, &text::given(url), gesture != 0, disposition);
            1
        }

        fn on_before_dev_tools_popup(
            &self,
            _browser: Option<&mut Browser>,
            _window: Option<&mut WindowInfo>,
            _client: Option<&mut Option<Client>>,
            _settings: Option<&mut BrowserSettings>,
            _extra: Option<&mut Option<DictionaryValue>>,
            use_default_window: Option<&mut i32>,
        ) {
            if let Some(default) = use_default_window { *default = 0; }
        }

        fn on_before_close(&self, _browser: Option<&mut Browser>) { tabs::closed(self.tab); }
    }
}

/// A new window, or a link pressed so that it opens in another tab.
pub fn wants(tab: u64, url: &str, gesture: bool, disposition: WindowOpenDisposition) {
    // A private window or a picture in a picture is nothing Molly has.
    if matches!(disposition, WindowOpenDisposition::OFF_THE_RECORD | WindowOpenDisposition::NEW_PICTURE_IN_PICTURE) {
        return;
    }
    let Some(tab) = tabs::get(tab) else { return };
    tab.popups.wants(&tab, url, gesture, disposition == WindowOpenDisposition::NEW_BACKGROUND_TAB);
}
