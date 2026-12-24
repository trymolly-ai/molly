//! What Chromium is started with: its switches, its features, and Molly's scheme for previews.

use std::collections::BTreeSet;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

use cef::*;

use crate::{contexts, preview, pump, text};

/// No windows of its own, no calls home, nothing that waits for a window that never comes.
const SWITCHES: &[(&str, &str)] = &[
    ("autoplay-policy", "no-user-gesture-required"),
    ("component-updater", "url-source=http://127.0.0.1:9/"),
    // Molly says when a page failed, and the person decides when to try it again.
    ("disable-auto-reload", ""),
    ("disable-background-networking", ""),
    ("disable-blink-features", "BackgroundFetch,PeriodicBackgroundSync,WebShare"),
    // Without a window Chromium's own question for a password never shows, and the page waits for ever.
    ("disable-chrome-login-prompt", ""),
    ("disable-client-side-phishing-detection", ""),
    ("disable-component-extensions-with-background-pages", ""),
    ("disable-component-update", ""),
    ("disable-extensions", ""),
    ("disable-field-trial-config", ""),
    // Not to let pop-ups through, but so the engine hears of each and decides.
    ("disable-popup-blocking", ""),
    ("disable-sync", ""),
    ("disable-variations-seed-fetch", ""),
    ("force-webrtc-ip-handling-policy", "disable_non_proxied_udp"),
    ("hide-crash-restore-bubble", ""),
    ("no-startup-window", ""),
    ("noerrdialogs", ""),
    ("safebrowsing-disable-auto-update", ""),
    ("safebrowsing-disable-download-protection", ""),
];

const FEATURES_OFF: &[&str] = &[
    // They listen on the network, and the system's firewall asks the person about it.
    "MediaRouter",
    "DialMediaRouteProvider",
    "CastMediaRouteProvider",
    "WebRtcHideLocalIpsWithMdns",
    // A page's header for it can end Chromium's network process in this version.
    "ConnectionAllowlists",
    // They call home.
    "AutofillServerCommunication",
    "NetworkTimeServiceQuerying",
    "AimEnabled",
    "SafeBrowsingHashPrefixRealTimeLookups",
    "ExtensionTelemetry",
    "PasswordLeakDetection",
    "AutofillEnableAccountWalletStorage",
    // Advertising.
    "BrowsingTopics",
    "Fledge",
    "AdInterestGroupAPI",
    "ConversionMeasurement",
    "SharedStorageAPI",
    "PrivateStateTokens",
    "FencedFrames",
    // They need windows.
    "WebPayments",
    "ServiceWorkerPaymentApps",
    "FedCmDelegation",
    "FedCmMultipleIdentityProviders",
    // They fetch models.
    "Translate",
    "TranslationAPI",
    "LanguageDetectionAPI",
    "OptimizationHints",
    "OptimizationHintsFetching",
    "OnDeviceModelService",
    "OptimizationGuideModelExecution",
    "AIPromptAPI",
    "AISummarizationAPI",
    "AIWriterAPI",
    "AIRewriterAPI",
    "AIProofreadingAPI",
];

/// Whoever starts the engine can't open it to others or weaken it. Chromium is given no arguments
/// from outside, so this only matters where it finds them by itself.
const NEVER: &[&str] = &[
    "allow-file-access-from-files",
    "disable-extensions-except",
    "disable-site-isolation-trials",
    "disable-web-security",
    "enable-features",
    "force-fieldtrials",
    "gpu-launcher",
    "host-resolver-rules",
    "ignore-certificate-errors",
    "in-process-gpu",
    "js-flags",
    "load-extension",
    "proxy-bypass-list",
    "proxy-pac-url",
    "proxy-server",
    "remote-debugging-io-pipes",
    "remote-debugging-pipe",
    "remote-debugging-port",
    "renderer-cmd-prefix",
    "single-process",
    "unsafely-treat-insecure-origin-as-secure",
    "user-data-dir",
    "utility-cmd-prefix",
    "variations-server-url",
];

/// More switches, for the system and what it draws with.
pub type Own = Arc<Vec<(&'static str, String)>>;

wrap_app! {
    pub struct Engine { own: Own }

    impl App {
        fn on_before_command_line_processing(&self, process: Option<&CefString>, line: Option<&mut CommandLine>) {
            // Every other process gets its line from this one.
            let Some(line) = line.filter(|_| text::given(process).is_empty()) else { return };
            for name in NEVER { line.remove_switch(Some(&text::cef(name))); }
            let own = self.own.iter().map(|(name, value)| (*name, value.as_str()));
            for (name, value) in SWITCHES.iter().copied().chain(own) {
                match value {
                    "" => line.append_switch(Some(&text::cef(name))),
                    value => line.append_switch_with_value(Some(&text::cef(name)), Some(&text::cef(value))),
                }
            }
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
