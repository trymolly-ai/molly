//! What Chromium is started with: its switches, its features, and Molly's scheme for previews.

use std::collections::BTreeSet;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

use cef::*;

use crate::{contexts, preview, pump, text};

/// Chromium comes with a whole browser around the pages. Molly wants the pages, so this turns off what
/// would call home, open a window that nobody sees, or answer in Molly's place.
const SWITCHES: &[(&str, &str)] = &[
    // The updates and lists that the browser fetches by itself.
    ("disable-background-networking", ""),
    ("disable-sync", ""),
    // Parts that are downloaded later. Some ask for theirs without looking at the first switch, so they
    // are sent to a port that Chromium never opens.
    ("disable-component-update", ""),
    ("component-updater", "url-source=http://127.0.0.1:1/"),
    // Extensions, and those Chromium brings along that run without a page.
    ("disable-extensions", ""),
    ("disable-component-extensions-with-background-pages", ""),
    // Chromium turns experiments kept in the profile into switches, after these. `preferences::clean`
    // takes them out of it, and with them those that this doesn't stop, which have a choice.
    ("no-experiments", ""),
    ("no-startup-window", ""),
    ("noerrdialogs", ""),
    // Asks the engine for a password. The page waits for ever otherwise.
    ("disable-chrome-login-prompt", ""),
    // The engine hears of every pop-up this way, and decides itself.
    ("disable-popup-blocking", ""),
    // Molly says that a page failed. The person loads it again.
    ("disable-auto-reload", ""),
    // A page may play sound and video without a click.
    ("autoplay-policy", "no-user-gesture-required"),
];

const FEATURES_OFF: &[&str] = &[
    // They listen on the network, and the system asks the person whether that's fine. One looks for
    // screens to cast to. The other answers for the names that calls between pages give instead of this
    // computer's address, and they give neither with `webrtc.ip_handling_policy` as it is.
    "MediaRouter",
    "WebRtcHideLocalIpsWithMdns",
    // They call home: for the time, for whether a search by AI is offered, with the fields of each
    // form, and for models and hints about pages.
    "NetworkTimeServiceQuerying",
    "AimEnabled",
    "AutofillServerCommunication",
    "OptimizationHints",
    // Opens a window to pay in.
    "WebPayments",
    // A page at an IPv6 address that names itself in this header ends the network process of every tab:
    // `RestrictNetworkForIds` in `network_context.cc` takes `[::1]` for a pattern, which it isn't.
    "ConnectionAllowlists",
];

/// What pages don't find. Chromium has these only under the names that its pages know.
const NOT_FOR_PAGES: &str = concat!(
    // Goes on after the page is closed. It has no setting that could say no.
    "BackgroundFetch,",
    // Lets sites know a person again.
    "PrivateStateTokens,",
    // The system's window for sharing.
    "WebShare,",
    // Without a window to ask in, this ends the engine.
    "WebIdentityDigitalCredentials,WebIdentityDigitalCredentialsCreation",
);

/// More switches, for the system and what it draws with.
pub type Own = Arc<Vec<(&'static str, String)>>;

wrap_app! {
    pub struct Engine { own: Own }

    impl App {
        fn on_before_command_line_processing(&self, process: Option<&CefString>, line: Option<&mut CommandLine>) {
            // Every other process gets its line from this one. Nothing on it came from outside:
            // `command_line_args_disabled` has emptied it.
            let Some(line) = line.filter(|_| text::given(process).is_empty()) else { return };
            let own = self.own.iter().map(|(name, value)| (*name, value.as_str()));
            for (name, value) in SWITCHES.iter().copied().chain([("disable-blink-features", NOT_FOR_PAGES)]).chain(own) {
                match value {
                    "" => line.append_switch(Some(&text::cef(name))),
                    value => line.append_switch_with_value(Some(&text::cef(name)), Some(&text::cef(value))),
                }
            }
            // CEF has turned some off already.
            let name = text::cef("disable-features");
            let there = text::owned(line.switch_value(Some(&name)));
            let all: Vec<&str> = there.split(',').filter(|f| !f.is_empty()).chain(FEATURES_OFF.iter().copied()).collect();
            line.append_switch_with_value(Some(&name), Some(&text::cef(&all.join(","))));
        }

        fn on_register_custom_schemes(&self, registrar: Option<&mut SchemeRegistrar>) { register(registrar); }

        fn browser_process_handler(&self) -> Option<BrowserProcessHandler> { Some(Process::new(contexts::web())) }
    }
}

// In every process that Chromium starts. They must know the scheme just as the engine does.
wrap_app! {
    pub struct Child;

    impl App {
        fn on_register_custom_schemes(&self, registrar: Option<&mut SchemeRegistrar>) { register(registrar); }

        fn render_process_handler(&self) -> Option<RenderProcessHandler> { Some(Scripts::new()) }
    }
}

/// A web tab's page processes are told so. Any other page is taken for a preview.
const OF_THE_WEB: &str = "web";

pub fn told(web: bool) -> Option<DictionaryValue> {
    let told = dictionary_value_create()?;
    told.set_bool(Some(&text::cef(OF_THE_WEB)), web.into());
    Some(told)
}

/// The web tabs in this process. Chromium asks for the handler anew each time, so it can't keep them.
static WEB: Mutex<BTreeSet<i32>> = Mutex::new(BTreeSet::new());

fn web() -> MutexGuard<'static, BTreeSet<i32>> {
    WEB.lock().unwrap_or_else(PoisonError::into_inner)
}

// Before any script of a page or a frame. Calls between pages go past all the rules for what a page
// loads, so a preview could send what's beside it anywhere. It has none.
wrap_render_process_handler! {
    struct Scripts;

    impl RenderProcessHandler {
        fn on_browser_created(&self, browser: Option<&mut Browser>, told: Option<&mut DictionaryValue>) {
            let is_web = told.is_some_and(|told| told.bool(Some(&text::cef(OF_THE_WEB))) != 0);
            if let Some(browser) = browser.filter(|_| is_web) { web().insert(browser.identifier()); }
        }

        fn on_browser_destroyed(&self, browser: Option<&mut Browser>) {
            if let Some(browser) = browser { web().remove(&browser.identifier()); }
        }

        fn on_context_created(&self, browser: Option<&mut Browser>, _frame: Option<&mut Frame>, context: Option<&mut V8Context>) {
            if browser.is_some_and(|b| web().contains(&b.identifier())) { return; }
            let Some(page) = context.and_then(|c| c.global()) else { return };
            for name in ["RTCPeerConnection", "webkitRTCPeerConnection"] { page.delete_value_bykey(Some(&text::cef(name))); }
        }
    }
}

/// Like the web's, secure, and only for pages of its own. Not "local", which could read files.
fn register(registrar: Option<&mut SchemeRegistrar>) {
    const STANDARD: i32 = 1;
    const DISPLAY_ISOLATED: i32 = 1 << 2;
    const SECURE: i32 = 1 << 3;
    const CORS: i32 = 1 << 4;
    const FETCH: i32 = 1 << 6;
    if let Some(registrar) = registrar {
        registrar
            .add_custom_scheme(Some(&text::cef(preview::SCHEME)), STANDARD | DISPLAY_ISOLATED | SECURE | CORS | FETCH);
    }
}

wrap_browser_process_handler! {
    struct Process { web: RequestContextHandler }

    impl BrowserProcessHandler {
        fn on_context_initialized(&self) { contexts::web_is_there(); }

        fn on_schedule_message_pump_work(&self, delay: i64) { pump::work_in(delay); }

        fn default_request_context_handler(&self) -> Option<RequestContextHandler> { Some(self.web.clone()) }

        // Chromium was started again on the same profile. There's nothing to open for it.
        fn on_already_running_app_relaunch(&self, _line: Option<&mut CommandLine>, _folder: Option<&CefString>) -> i32 { 1 }
    }
}
