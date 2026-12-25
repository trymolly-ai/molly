//! What a page may load, judged in every place Chromium asks: each catches something the others
//! don't see.

use std::sync::Arc;

use browser_shared::address::{self, Place};
use browser_shared::message::ToMolly;
use cef::*;

use crate::channel::say;
use crate::pump::{self, Carry};
use crate::tabs::{self, Tab};
use crate::{popups, preview, text};

/// Whose rules hold.
#[derive(Clone)]
pub enum Ground {
    /// The web's.
    Web,
    /// Only what this preview serves.
    Preview(Arc<preview::Site>),
}

/// Chromium's own viewer for PDF files, whose frame loads its parts from itself.
const PDF_VIEWER: &str = "chrome-extension://mhjfbmdgcfjbbpaeojofohoefgiehjai";

impl Ground {
    /// `from` is the origin that asks. Nobody is, for what the person opened.
    fn allows(&self, url: &str, place: Place, method: &str, from: &str) -> bool {
        match self {
            Self::Web => {
                address::may_load(url, place) || (place == Place::Part && from == PDF_VIEWER && viewers_own(url))
            }
            Self::Preview(site) => site.allows(url, place, method, from),
        }
    }
}

fn viewers_own(url: &str) -> bool {
    url.starts_with("chrome://resources/") || url.strip_prefix(PDF_VIEWER).is_some_and(|rest| rest.starts_with('/'))
}

fn place_of(request: &Request) -> Place {
    match request.resource_type() {
        ResourceType::MAIN_FRAME => Place::Page,
        ResourceType::SUB_FRAME => Place::Frame,
        _ => Place::Part,
    }
}

// Judges one request, on Chromium's thread for them.
wrap_resource_request_handler! {
    struct Guard { ground: Ground, tab: Option<u64>, from: String }

    impl ResourceRequestHandler {
        fn on_before_resource_load(
            &self,
            _browser: Option<&mut Browser>,
            _frame: Option<&mut Frame>,
            request: Option<&mut Request>,
            _callback: Option<&mut Callback>,
        ) -> ReturnValue {
            let Some(request) = request else { return ReturnValue::CANCEL };
            let (url, method) = (text::owned(request.url()), text::owned(request.method()));
            if self.ground.allows(&url, place_of(request), &method, &self.from) { ReturnValue::CONTINUE } else { ReturnValue::CANCEL }
        }

        fn on_resource_redirect(
            &self,
            _browser: Option<&mut Browser>,
            _frame: Option<&mut Frame>,
            request: Option<&mut Request>,
            _response: Option<&mut Response>,
            new: Option<&mut CefString>,
        ) {
            let (Some(request), Some(new)) = (request, new) else { return };
            let place = place_of(request);
            if self.ground.allows(&new.to_string(), place, &text::owned(request.method()), &self.from) { return; }
            // An empty address ends the request.
            new.try_set("");
            if let (Place::Page, Some(tab)) = (place, self.tab) { say(ToMolly::Refused { tab }); }
        }

        fn on_protocol_execution(
            &self,
            _browser: Option<&mut Browser>,
            _frame: Option<&mut Frame>,
            _request: Option<&mut Request>,
            allow: Option<&mut i32>,
        ) {
            // Chromium never starts another program. Molly asks the person first.
            if let Some(allow) = allow { *allow = 0; }
        }
    }
}

pub fn guard(ground: Ground, tab: Option<u64>, from: String) -> ResourceRequestHandler {
    Guard::new(ground, tab, from)
}

// Answers every address with nothing.
wrap_scheme_handler_factory! {
    pub struct Nothing;

    impl SchemeHandlerFactory {
        fn create(
            &self,
            _browser: Option<&mut Browser>,
            _frame: Option<&mut Frame>,
            _scheme: Option<&CefString>,
            _request: Option<&mut Request>,
        ) -> Option<ResourceHandler> {
            Some(NoAnswer::new())
        }
    }
}

wrap_resource_handler! {
    struct NoAnswer;

    impl ResourceHandler {
        fn open(&self, _request: Option<&mut Request>, handled: Option<&mut i32>, _callback: Option<&mut Callback>) -> i32 {
            if let Some(handled) = handled { *handled = 1; }
            0
        }
    }
}

wrap_request_handler! {
    pub struct Requests { tab: u64, ground: Ground }

    impl RequestHandler {
        fn on_before_browse(
            &self,
            _browser: Option<&mut Browser>,
            frame: Option<&mut Frame>,
            request: Option<&mut Request>,
            gesture: i32,
            _redirect: i32,
        ) -> i32 {
            let (Some(frame), Some(request), Some(tab)) = (frame, request, tabs::get(self.tab)) else { return 1 };
            let url = text::owned(request.url());
            let main = frame.is_main() != 0;
            // Who asks is known, and judged, where the request is made.
            let allowed = match &self.ground {
                Ground::Web => address::may_load(&url, if main { Place::Page } else { Place::Frame }),
                Ground::Preview(site) => site.may_show(&url, main),
            };
            if allowed {
                if main { tab.heading.replace(address::origin(&url)); }
                return 0;
            }
            if main { refused(&tab, &url, gesture != 0); }
            1
        }

        fn on_open_urlfrom_tab(
            &self,
            _browser: Option<&mut Browser>,
            _frame: Option<&mut Frame>,
            url: Option<&CefString>,
            disposition: WindowOpenDisposition,
            gesture: i32,
        ) -> i32 {
            // The PDF viewer tries to put a page of its own here when nobody pressed anything.
            if disposition != WindowOpenDisposition::CURRENT_TAB { popups::wants(self.tab, &text::given(url), gesture != 0, disposition); }
            1
        }

        fn resource_request_handler(
            &self,
            _browser: Option<&mut Browser>,
            _frame: Option<&mut Frame>,
            _request: Option<&mut Request>,
            _is_navigation: i32,
            _is_download: i32,
            initiator: Option<&CefString>,
            _disable_default: Option<&mut i32>,
        ) -> Option<ResourceRequestHandler> {
            Some(guard(self.ground.clone(), Some(self.tab), text::given(initiator)))
        }

        fn auth_credentials(
            &self,
            _browser: Option<&mut Browser>,
            origin: Option<&CefString>,
            is_proxy: i32,
            _host: Option<&CefString>,
            _port: i32,
            realm: Option<&CefString>,
            scheme: Option<&CefString>,
            callback: Option<&mut AuthCallback>,
        ) -> i32 {
            // Always 1, also for a no: Chromium would open a window of its own.
            let Some(callback) = callback else { return 1 };
            let scheme = text::given(scheme).to_ascii_lowercase();
            let known = matches!(&*scheme, "basic" | "digest" | "ntlm" | "negotiate");
            let origin = address::origin(&text::given(origin)).filter(|_| known && is_proxy == 0 && matches!(self.ground, Ground::Web));
            let (number, realm, callback) = (self.tab, text::given(realm), Carry(callback.clone()));
            pump::hand_over(move || {
                let callback = callback.take();
                match (tabs::get(number), origin) {
                    // Any picture in a page can ask for a password. Over a page the person trusts
                    // that's a trap, so only the page's own server is asked for.
                    (Some(tab), Some(origin)) if tab.origin().as_ref() == Some(&origin) || tab.heading.borrow().as_ref() == Some(&origin) =>
                        tab.asks.sign_in(&tab, origin, scheme, &realm, callback),
                    _ => callback.cancel(),
                }
            });
            1
        }

        fn on_select_client_certificate(
            &self,
            _browser: Option<&mut Browser>,
            _is_proxy: i32,
            _host: Option<&CefString>,
            _port: i32,
            _certificates: Option<&[Option<X509Certificate>]>,
            callback: Option<&mut SelectClientCertificateCallback>,
        ) -> i32 {
            // One would tell the server who the person is, and there's no window to choose it in.
            if let Some(callback) = callback { callback.select(None); }
            1
        }

        fn on_render_process_terminated(&self, _browser: Option<&mut Browser>, _status: TerminationStatus, _code: i32, _words: Option<&CefString>) {
            if let Some(tab) = tabs::get(self.tab) { tab.crashed(); }
        }
    }
}

/// The page, or the person in it, asked for an address that doesn't open. The page stays.
fn refused(tab: &Tab, url: &str, gesture: bool) {
    if gesture && popups::offer_app_link(tab, url) {
        return;
    }
    match &tab.preview {
        // A link out of a preview can still open, in a tab for the web.
        Some(_) if gesture && url != "about:blank" && address::may_load(url, Place::Page) => tab.popups.block(tab, url),
        _ if address::app_link(url) => {}
        _ => say(ToMolly::Refused { tab: tab.number }),
    }
}
