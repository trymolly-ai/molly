//! Pages that aren't from the web: a file with what's beside it, or HTML that Molly gives.
//!
//! Each has an address of its own that nobody can guess, so two are strangers to each other, and
//! can load nothing but what's served here. That and the rules sent with every answer keep it in,
//! not scripts in the page, which could be got around.

use std::borrow::Cow;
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

/// The biggest file a page may load: a few minutes of a recording. It's read piece by piece, so the
/// engine never has it whole.
const BIGGEST_FILE: u64 = 128 << 20;
/// The biggest page Molly may give, with its pictures in it as text. The engine has it whole until
/// Chromium has read it.
const BIGGEST_PAGE: usize = 32 << 20;

/// How long Molly may take to give a page. It does so the next time it draws, so only a page it no
/// longer has takes this long. Without an end that tab would load forever.
const TIME_TO_GIVE: Duration = Duration::from_secs(20);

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

    /// The page's Content Security Policy. Its frames and workers have it too.
    fn rules(&self) -> String {
        // The sandbox leaves out windows, forms, dialogs, downloads and moving the tab. `'self'` is this
        // preview and no other, and what `data:` and `blob:` name is in the page already.
        let every = "sandbox allow-scripts allow-same-origin; default-src 'self' 'unsafe-inline'; \
                     img-src 'self' data: blob:; media-src 'self' data: blob:; font-src 'self' data: blob:; \
                     object-src 'none'; base-uri 'none'; frame-ancestors 'self'";
        let own = match self.holds {
            Holds::File { .. } => "connect-src 'self' data: blob:; frame-src 'self' blob:; worker-src 'self' blob:",
            // One page without anything beside it has nothing to start.
            Holds::Held { .. } => "worker-src 'none'",
        };
        format!("{every}; {own}")
    }

    /// What comes with an answer besides its bytes.
    fn headers<'a>(&self, answer: &'a Answer) -> Vec<(&'static str, Cow<'a, str>)> {
        let mut headers: Vec<(_, Cow<str>)> = vec![
            ("Content-Type", answer.kind.into()),
            ("Content-Security-Policy", self.rules().into()),
            // `preferences` blocks all that Chromium would ask about. It gives these without asking.
            ("Permissions-Policy", "clipboard-write=(), display-capture=()".into()),
            // A file is what its name says, whatever it looks like.
            ("X-Content-Type-Options", "nosniff".into()),
            // Loading again shows the file as it is now.
            ("Cache-Control", "no-store".into()),
        ];
        if matches!(self.holds, Holds::File { .. }) {
            headers.push(("Accept-Ranges", "bytes".into()));
        }
        headers.extend(answer.range.as_deref().map(|range| ("Content-Range", range.into())));
        headers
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
                    let main = request.resource_type() == ResourceType::MAIN_FRAME;
                    let (tab, callback, answer) = (*tab, Carry(callback.clone()), self.answer.clone());
                    pump::hand_over(move || ask(tab, Asker { main, callback: callback.take(), answer }));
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
            for (name, value) in self.site.headers(&answer) {
                response.set_header_by_name(Some(&text::cef(name)), Some(&text::cef(&value)), 1);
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

/// A request for the page Molly holds.
struct Asker {
    /// It's the tab itself that loads, not something in its page.
    main: bool,
    callback: Callback,
    answer: Shared,
}

struct Waiting {
    tab: Number,
    id: Id,
    asker: Asker,
}

thread_local! {
    /// Pages Molly was asked for, one for each tab.
    static WAITING: RefCell<Vec<Waiting>> = const { RefCell::new(Vec::new()) };
}

/// A page can ask for itself without end, and each answer can be as big as `BIGGEST_PAGE`. So Molly is
/// asked once at a time for each tab, and gives the page as it then is to whoever asked last. Only the
/// tab itself keeps its place, or a page could stop its own reloading.
fn ask(tab: Number, asker: Asker) {
    if tabs::get(tab).is_none() {
        return asker.callback.cancel();
    }
    let id = asks::number();
    let left_out = WAITING.with_borrow_mut(|all| match all.iter_mut().find(|w| w.tab == tab) {
        Some(waiting) if waiting.asker.main && !asker.main => Some(asker),
        Some(waiting) => Some(std::mem::replace(&mut waiting.asker, asker)),
        None => {
            all.push(Waiting { tab, id, asker });
            None
        }
    });
    if let Some(asker) = left_out {
        return asker.callback.cancel();
    }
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
    *waiting.asker.answer.lock().unwrap_or_else(PoisonError::into_inner) = Answer::page(page);
    waiting.asker.callback.cont();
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
            ("molly-page://h0st/a", Place::Part, "GET", "null", false),
            ("molly-page://h0st/a", Place::Part, "GET", "https://a.com", false),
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

    /// No address of the web can be in them, and nothing that would let any in.
    #[test]
    fn the_rules_name_only_what_the_page_has() {
        // macOS keeps it behind a link, which Molly follows before it asks. Windows' `\\?\` isn't Molly's way.
        let folder = std::env::temp_dir().canonicalize().unwrap();
        let folder = Folder::open(Path::new(folder.to_str().unwrap().trim_start_matches(r"\\?\"))).unwrap();
        let file =
            Site { host: "h0st".into(), holds: Holds::File { folder, path: "/a".into(), name: "a.html".into() } };
        for site in [site(), file] {
            let rules = site.rules();
            let mut words = rules.split("; ").map(|rule| rule.split_once(' ').unwrap());
            assert_eq!(words.next(), Some(("sandbox", "allow-scripts allow-same-origin")));
            for (what, from) in words {
                assert!(
                    from.split(' ')
                        .all(|from| ["'self'", "'none'", "'unsafe-inline'", "data:", "blob:"].contains(&from)),
                    "{what} {from}"
                );
            }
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
