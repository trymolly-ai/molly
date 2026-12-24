//! Pages that aren't from the web: a file with what's beside it, or HTML that Molly gives.
//!
//! Each has an address of its own that nobody can guess, so two are strangers to each other, and
//! can load nothing but what's served here. That and the rules sent with every answer keep it in,
//! not scripts in the page, which could be got around.

use std::cell::RefCell;
use std::fs::File;
use std::io::{self, Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::Duration;

use browser_shared::address::Place;
use browser_shared::files::{self, Folder};
use browser_shared::message::{Id, Tab as Number, ToMolly};
use cef::*;

use crate::pump::{self, Carry};
use crate::{asks, channel, tabs, text};

/// Never shown and never stored.
pub const SCHEME: &str = "molly-page";

/// The biggest file a page may load, and the biggest page Molly may give.
const BIGGEST_FILE: u64 = 128 << 20;
const BIGGEST_PAGE: usize = 32 << 20;

/// How long Molly may take to give a page, and how many of its answers a tab waits for.
const TIME_TO_GIVE: Duration = Duration::from_secs(20);
const MOST_WAITING: usize = 16;

pub struct Site {
    host: String,
    holds: Holds,
}

enum Holds {
    File { folder: Folder, path: PathBuf, name: String },
    Held { tab: Number, address: String },
}

impl Site {
    pub fn file(folder: &Path, name: &str) -> io::Result<Arc<Self>> {
        // The folder stays open while the tab lives, so nothing can take its place.
        let holds = Holds::File { folder: Folder::open(folder)?, path: folder.into(), name: name.into() };
        Ok(Arc::new(Self { host: text::random()?, holds }))
    }

    pub fn held(tab: Number, address: String) -> io::Result<Arc<Self>> {
        Ok(Arc::new(Self { host: text::random()?, holds: Holds::Held { tab, address } }))
    }

    pub fn host(&self) -> &str {
        &self.host
    }

    fn origin(&self) -> String {
        format!("{SCHEME}://{}", self.host)
    }

    /// The address of the page it was opened for.
    pub fn start(&self) -> String {
        let name = match &self.holds {
            Holds::File { name, .. } => text::encoded(name),
            Holds::Held { .. } => String::new(),
        };
        format!("{}/{name}", self.origin())
    }

    /// What follows the host in one of its own addresses.
    fn within<'a>(&self, url: &'a str) -> Option<&'a str> {
        url.strip_prefix(&*self.origin())?.strip_prefix('/')
    }

    /// The name in the folder that an address means. Each part is decoded once.
    fn name(&self, url: &str) -> Option<String> {
        let path = self.within(url)?.split(['?', '#']).next()?;
        let parts: Option<Vec<String>> = path.split('/').map(files::decoded).collect();
        Some(parts?.join("/"))
    }

    /// One of its addresses as the person knows it.
    pub fn shown(&self, url: &str) -> String {
        match &self.holds {
            Holds::Held { address, .. } => address.clone(),
            Holds::File { path, name, .. } => {
                let name = self.name(url).unwrap_or_else(|| name.clone());
                let end = self.within(url).and_then(|rest| Some(&rest[rest.find(['?', '#'])?..])).unwrap_or_default();
                file_address(&path.join(name)) + end
            }
        }
    }

    /// Where a frame may go, whoever sends it there.
    pub fn may_show(&self, url: &str, main: bool) -> bool {
        if url == "about:blank" || self.within(url).is_some() {
            return true;
        }
        !main && matches!(self.holds, Holds::File { .. }) && (url == "about:srcdoc" || self.own_blob(url))
    }

    fn own_blob(&self, url: &str) -> bool {
        url.strip_prefix("blob:").is_some_and(|inner| self.within(inner).is_some())
    }

    /// `from` is empty or "null" for what the engine itself opened, and for frames without an
    /// origin, which get nothing.
    pub fn allows(&self, url: &str, place: Place, method: &str, from: &str) -> bool {
        if !matches!(method, "GET" | "HEAD") {
            return false;
        }
        if place != Place::Part && !self.may_show(url, place == Place::Page) {
            return false;
        }
        let own = from == self.origin() || (place == Place::Page && matches!(from, "" | "null"));
        own && (self.within(url).is_some()
            || self.own_blob(url)
            || url.starts_with("data:")
            || matches!(url, "about:blank" | "about:srcdoc"))
    }

    fn rules(&self) -> String {
        let (also, workers) = match self.holds {
            Holds::File { .. } => (" data: blob:", "'self' blob:"),
            Holds::Held { .. } => ("", "'none'"),
        };
        let frames = if matches!(self.holds, Holds::File { .. }) { "'self' blob:" } else { "'self'" };
        format!(
            "sandbox allow-scripts allow-same-origin; default-src 'self'; script-src 'self' 'unsafe-inline'; style-src 'self' 'unsafe-inline'; \
             img-src 'self' data: blob:; font-src 'self' data:; media-src 'self' data: blob:; connect-src 'self'{also}; worker-src {workers}; \
             frame-src {frames}; object-src 'none'; base-uri 'none'; form-action 'none'; frame-ancestors 'self'"
        )
    }
}

/// `path` as a `file:` address.
pub fn file_address(path: &Path) -> String {
    let path = path.to_string_lossy();
    let path = if cfg!(windows) { path.trim_start_matches(r"\\?\").replace('\\', "/") } else { path.into_owned() };
    let parts: Vec<String> = path
        .trim_start_matches('/')
        .split('/')
        .enumerate()
        .map(|(i, part)| {
            // A drive keeps its colon.
            if cfg!(windows) && i == 0 && part.ends_with(':') { part.into() } else { text::encoded(part) }
        })
        .collect();
    format!("file:///{}", parts.join("/"))
}

/// What a request gets.
struct Answer {
    status: i32,
    kind: &'static str,
    length: u64,
    body: Body,
    range: Option<String>,
}

/// A file is given up to the last byte that was asked for.
enum Body {
    Nothing,
    File(io::Take<File>),
    Page(io::Cursor<Vec<u8>>),
}

impl Answer {
    fn without(status: i32) -> Self {
        Self { status, kind: "text/plain", length: 0, body: Body::Nothing, range: None }
    }

    fn page(bytes: Option<Vec<u8>>) -> Self {
        match bytes {
            Some(bytes) if bytes.len() <= BIGGEST_PAGE => Self {
                status: 200,
                kind: "text/html; charset=utf-8",
                length: bytes.len() as u64,
                body: Body::Page(io::Cursor::new(bytes)),
                range: None,
            },
            _ => Self::without(404),
        }
    }

    fn file(folder: &Folder, name: &str, opened: bool, range: &str) -> Self {
        let Ok(file) = folder.file(name, opened) else { return Self::without(404) };
        let Ok(length) = file.metadata().map(|m| m.len()) else { return Self::without(404) };
        if length > BIGGEST_FILE {
            return Self::without(413);
        }
        let answer = Self {
            status: 200,
            kind: files::content_type(name),
            length,
            body: Body::File(file.take(length)),
            range: None,
        };
        if range.is_empty() {
            return answer;
        }
        match part(range, length) {
            // Chromium skips to the start by itself, and wants to know the whole file's length.
            Some((first, last)) => {
                let mut answer = Self { status: 206, range: Some(format!("bytes {first}-{last}/{length}")), ..answer };
                if let Body::File(file) = &mut answer.body {
                    file.set_limit(last + 1);
                }
                answer
            }
            None => {
                Self { status: 416, range: Some(format!("bytes */{length}")), length: 0, body: Body::Nothing, ..answer }
            }
        }
    }
}

/// The first and last byte that a `Range` asks for. Players can't move about in a recording without.
fn part(range: &str, length: u64) -> Option<(u64, u64)> {
    let (first, last) = range.strip_prefix("bytes=")?.split_once('-')?;
    let number = |text: &str| text.bytes().all(|b| b.is_ascii_digit()).then(|| text.parse::<u64>().ok()).flatten();
    let end = length.checked_sub(1)?;
    match (first, last) {
        ("", last) => {
            let many = number(last).filter(|n| *n > 0)?;
            Some((length.saturating_sub(many), end))
        }
        (first, "") => number(first).filter(|f| *f <= end).map(|f| (f, end)),
        (first, last) => {
            let (f, l) = (number(first)?, number(last)?);
            (f <= l && f <= end).then_some((f, l.min(end)))
        }
    }
}

wrap_scheme_handler_factory! {
    struct Serve { site: Arc<Site> }

    impl SchemeHandlerFactory {
        fn create(
            &self,
            _browser: Option<&mut Browser>,
            _frame: Option<&mut Frame>,
            _scheme: Option<&CefString>,
            _request: Option<&mut Request>,
        ) -> Option<ResourceHandler> {
            Some(Serving::new(self.site.clone(), Arc::new(Mutex::new(Answer::without(404)))))
        }
    }
}

pub fn factory(site: Arc<Site>) -> SchemeHandlerFactory {
    Serve::new(site)
}

type Shared = Arc<Mutex<Answer>>;

// One request. Chromium opens and reads on threads where waiting for a disk is fine.
wrap_resource_handler! {
    struct Serving { site: Arc<Site>, answer: Shared }

    impl ResourceHandler {
        fn open(&self, request: Option<&mut Request>, handled: Option<&mut i32>, callback: Option<&mut Callback>) -> i32 {
            let (Some(request), Some(handled), Some(callback)) = (request, handled, callback) else { return 0 };
            *handled = 1;
            let url = text::owned(request.url());
            if text::owned(request.method()) != "GET" && text::owned(request.method()) != "HEAD" { return 0; }
            match &self.site.holds {
                Holds::File { folder, name: opened, .. } => {
                    let range = text::owned(request.header_by_name(Some(&text::cef("Range"))));
                    let answer = match self.site.name(&url) {
                        Some(name) => Answer::file(folder, &name, name == *opened, &range),
                        None => Answer::without(404),
                    };
                    *self.answer.lock().unwrap_or_else(PoisonError::into_inner) = answer;
                }
                Holds::Held { tab, .. } => {
                    // It's one page. Anything else it names isn't there.
                    if self.site.within(&url).is_none_or(|rest| !rest.split(['?', '#']).next().unwrap_or_default().is_empty()) { return 1; }
                    *handled = 0;
                    let (tab, callback, answer) = (*tab, Carry(callback.clone()), self.answer.clone());
                    pump::hand_over(move || ask(tab, callback.take(), answer));
                }
            }
            1
        }

        fn response_headers(&self, response: Option<&mut Response>, length: Option<&mut i64>, _redirect: Option<&mut CefString>) {
            let (Some(response), Some(length)) = (response, length) else { return };
            let answer = self.answer.lock().unwrap_or_else(PoisonError::into_inner);
            let (kind, charset) = answer.kind.split_once("; charset=").unwrap_or((answer.kind, ""));
            response.set_status(answer.status);
            response.set_mime_type(Some(&text::cef(kind)));
            if !charset.is_empty() { response.set_charset(Some(&text::cef(charset))); }
            let rules = self.site.rules();
            let headers = [
                ("Content-Type", answer.kind),
                ("Content-Security-Policy", &rules),
                ("Permissions-Policy", "camera=(), microphone=(), geolocation=(), clipboard-read=(), clipboard-write=(), display-capture=()"),
                ("Cross-Origin-Resource-Policy", "same-origin"),
                ("Referrer-Policy", "no-referrer"),
                ("Cache-Control", "no-store"),
                ("X-Content-Type-Options", "nosniff"),
                ("X-DNS-Prefetch-Control", "off"),
                ("Accept-Ranges", if matches!(self.site.holds, Holds::File { .. }) { "bytes" } else { "none" }),
                ("Content-Range", answer.range.as_deref().unwrap_or_default()),
            ];
            for (name, value) in headers.into_iter().filter(|(_, value)| !value.is_empty()) {
                response.set_header_by_name(Some(&text::cef(name)), Some(&text::cef(value)), 1);
            }
            *length = answer.length as i64;
        }

        fn skip(&self, bytes: i64, skipped: Option<&mut i64>, _callback: Option<&mut ResourceSkipCallback>) -> i32 {
            let Some(skipped) = skipped else { return 0 };
            let mut answer = self.answer.lock().unwrap_or_else(PoisonError::into_inner);
            let moved = match &mut answer.body {
                Body::Nothing => return 0,
                Body::File(file) => {
                    file.set_limit(file.limit().saturating_sub(bytes.unsigned_abs()));
                    file.get_mut().seek(SeekFrom::Current(bytes))
                }
                Body::Page(page) => page.seek(SeekFrom::Current(bytes)),
            };
            // -2 is Chromium's number for a request that failed.
            *skipped = if moved.is_ok() { bytes } else { -2 };
            moved.is_ok().into()
        }

        fn read(&self, to: *mut u8, room: i32, read: Option<&mut i32>, _callback: Option<&mut ResourceReadCallback>) -> i32 {
            let Some(read) = read else { return 0 };
            *read = 0;
            if to.is_null() || room <= 0 { return 0; }
            // SAFETY: Chromium gives `room` bytes to write to, for as long as this call lasts.
            let to = unsafe { std::slice::from_raw_parts_mut(to, room as usize) };
            let mut answer = self.answer.lock().unwrap_or_else(PoisonError::into_inner);
            let got = match &mut answer.body {
                Body::Nothing => Ok(0),
                Body::File(file) => file.read(to),
                Body::Page(page) => page.read(to),
            };
            *read = got.as_ref().map_or(-2, |n| *n as i32);
            (*read > 0).into()
        }
    }
}

struct Waiting {
    tab: Number,
    id: Id,
    callback: Callback,
    answer: Shared,
}

thread_local! {
    /// Pages Molly was asked for.
    static WAITING: RefCell<Vec<Waiting>> = const { RefCell::new(Vec::new()) };
}

fn ask(tab: Number, callback: Callback, answer: Shared) {
    let many = WAITING.with_borrow(|w| w.iter().filter(|w| w.tab == tab).count());
    if tabs::get(tab).is_none() || many >= MOST_WAITING {
        return callback.cancel();
    }
    let id = asks::number();
    WAITING.with_borrow_mut(|w| w.push(Waiting { tab, id, callback, answer }));
    channel::say(ToMolly::WantsPage { tab, id });
    pump::after(TIME_TO_GIVE, move || arrived(tab, id, None));
}

/// Molly's answer, or that there is none.
pub fn arrived(tab: Number, id: Id, page: Option<Vec<u8>>) {
    let Some(waiting) = WAITING.with_borrow_mut(|w| {
        let at = w.iter().position(|w| (w.tab, w.id) == (tab, id))?;
        Some(w.remove(at))
    }) else {
        return;
    };
    *waiting.answer.lock().unwrap_or_else(PoisonError::into_inner) = Answer::page(page);
    waiting.callback.cont();
}

#[cfg(test)]
mod tests {
    use super::*;

    fn site() -> Site {
        Site { host: "h0st".into(), holds: Holds::Held { tab: 1, address: "design:1".into() } }
    }

    #[test]
    fn a_range_is_read_as_players_send_it() {
        for (range, expected) in [
            ("bytes=0-9", Some((0, 9))),
            ("bytes=90-", Some((90, 99))),
            ("bytes=-10", Some((90, 99))),
            ("bytes=90-500", Some((90, 99))),
            ("bytes=-500", Some((0, 99))),
            ("bytes=100-", None),
            ("bytes=9-3", None),
            ("bytes=-0", None),
            ("bytes=a-b", None),
            ("bytes=0-1,5-6", None),
            ("bytes=+1-2", None),
            ("bytes=-", None),
            ("chars=0-1", None),
        ] {
            assert_eq!(part(range, 100), expected, "{range}");
        }
        assert_eq!(part("bytes=0-", 0), None);
    }

    #[test]
    fn a_preview_loads_only_its_own() {
        let site = site();
        let own = "molly-page://h0st";
        for (url, place, method, from, allowed) in [
            ("molly-page://h0st/", Place::Page, "GET", "null", true),
            ("molly-page://h0st/", Place::Page, "GET", "", true),
            ("molly-page://h0st/", Place::Frame, "GET", "null", false),
            ("molly-page://h0st/a", Place::Part, "GET", own, true),
            ("molly-page://h0st/a", Place::Part, "POST", own, false),
            ("molly-page://h0st/a", Place::Part, "GET", "molly-page://other", false),
            ("molly-page://h0st.evil/a", Place::Part, "GET", own, false),
            ("molly-page://other/a", Place::Part, "GET", own, false),
            ("data:image/png;base64,x", Place::Part, "GET", own, true),
            ("data:text/html,x", Place::Frame, "GET", own, false),
            ("blob:molly-page://h0st/1", Place::Part, "GET", own, true),
            ("blob:https://a.com/1", Place::Part, "GET", own, false),
            ("https://a.com/", Place::Page, "GET", own, false),
            ("wss://a.com/", Place::Part, "GET", own, false),
            ("file:///etc/passwd", Place::Part, "GET", own, false),
        ] {
            assert_eq!(site.allows(url, place, method, from), allowed, "{url} {place:?} {method} {from}");
        }
    }

    #[test]
    fn its_private_address_is_never_shown() {
        assert_eq!(site().shown("molly-page://h0st/?a#b"), "design:1");
        #[cfg(unix)]
        assert_eq!(file_address(Path::new("/home/ana/a b/é.html")), "file:///home/ana/a%20b/%C3%A9.html");
        #[cfg(windows)]
        assert_eq!(file_address(Path::new(r"C:\Ana\a b.html")), "file:///C:/Ana/a%20b.html");
    }
}
