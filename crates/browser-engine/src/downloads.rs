//! Files a page gives the person. Molly says where each goes, and the engine checks that place again:
//! it's the engine that writes, and a page chose the name.

use std::cell::RefCell;
use std::collections::HashMap;
use std::path::{Path, PathBuf};

use browser_shared::message::{Id, ToMolly};
use browser_shared::{address, files};
use cef::*;

use crate::asks::Ask;
use crate::channel::say;
use crate::tabs::{self, Tab};
use crate::{profile, text};

/// How many downloads may wait for Molly's answer, in all tabs. Chromium writes one to the disk while it
/// waits, before anyone said where it goes or that it may. Molly answers at once, and each needs a press,
/// so this many wait only when Molly is held up. With fewer, a file could be lost that the person asked
/// for by a few quick presses. With no end, the disk could fill up with files nobody took.
const MOST_WAITING: usize = 10;

thread_local! {
    /// Downloads on their way, by Chromium's number, with Molly's and the tab when it held nothing else.
    static UNDER_WAY: RefCell<HashMap<u32, (Id, Option<u64>)>> = RefCell::new(HashMap::new());
}

wrap_download_handler! {
    pub struct Downloads { tab: u64 }

    impl DownloadHandler {
        fn can_download(&self, _browser: Option<&mut Browser>, url: Option<&CefString>, _method: Option<&CefString>) -> i32 {
            allowed(self.tab, &text::given(url)).is_some().into()
        }

        fn on_before_download(
            &self,
            _browser: Option<&mut Browser>,
            item: Option<&mut DownloadItem>,
            name: Option<&CefString>,
            callback: Option<&mut BeforeDownloadCallback>,
        ) -> i32 {
            // Always 1: handled. Letting go of the callback is a no. A page gets here at most once for
            // each press: Chromium would ask about the rest, and `permissions` says no.
            let (Some(item), Some(callback)) = (item, callback) else { return 1 };
            // Saving a picture skips the first check, and a redirect comes after it.
            let (url, original) = (text::owned(item.url()), text::owned(item.original_url()));
            let Some(tab) = allowed(self.tab, &url).filter(|_| address::may_download(&original) && waiting() < MOST_WAITING) else { return 1 };
            let mut name = text::given(name);
            if name.is_empty() { name = url.split(['?', '#']).next().and_then(|u| u.rsplit('/').next()).unwrap_or_default().into(); }
            let id = tab.asks.hold(Ask::Download { callback: callback.clone(), item: item.id() });
            say(ToMolly::AsksDownload { tab: self.tab, id, name: files::safe_name(&name) });
            1
        }

        fn on_download_updated(&self, _browser: Option<&mut Browser>, item: Option<&mut DownloadItem>, _callback: Option<&mut DownloadItemCallback>) {
            let Some(item) = item.filter(|i| i.is_in_progress() == 0) else { return };
            let whole = item.is_complete() != 0;
            if !whole && item.is_canceled() == 0 && item.is_interrupted() == 0 { return; }
            let Some((id, only)) = UNDER_WAY.with_borrow_mut(|all| all.remove(&item.id())) else { return };
            if whole { profile::mark_from_web(Path::new(&text::owned(item.full_path())), &text::owned(item.url())); }
            say(ToMolly::Downloaded { tab: self.tab, id, whole });
            if let Some(tab) = only { say(ToMolly::OnlyDownloaded { tab }); }
        }
    }
}

fn waiting() -> usize {
    tabs::all().iter().map(|tab| tab.asks.downloads()).sum()
}

/// The tab, if it may download that. A preview gives nothing to keep.
fn allowed(tab: u64, url: &str) -> Option<std::rc::Rc<Tab>> {
    tabs::get(tab).filter(|t| t.preview.is_none() && address::may_download(url))
}

pub fn answer(tab: &Tab, id: Id, to: Option<PathBuf>) {
    let Some(Ask::Download { callback, item }) = tab.asks.take(id, |a| matches!(a, Ask::Download { .. })) else {
        return;
    };
    // It was opened for this and never showed a page.
    let only = (tab.documents.get() == 0).then_some(tab.number);
    // Nothing a page names may land among the person's sign-ins.
    match to.and_then(|to| files::save_place(&to, &[profile::folder()])) {
        Some(place) => {
            UNDER_WAY.with_borrow_mut(|all| all.insert(item, (id, only)));
            callback.cont(Some(&text::cef(&place.to_string_lossy())), 0);
        }
        None => {
            say(ToMolly::Downloaded { tab: tab.number, id, whole: false });
            if let Some(tab) = only {
                say(ToMolly::OnlyDownloaded { tab });
            }
        }
    }
}
