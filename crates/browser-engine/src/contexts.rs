//! Where a tab's cookies, storage and rules live. Web pages share the lasting ones. A preview has
//! its own in memory, gone with its tab.

use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::sync::Arc;

use browser_shared::message::{Tab as Number, ToMolly};
use cef::*;

use crate::requests::{self, Ground, Nothing};
use crate::tabs::{self, Tab};
use crate::{channel, permissions, preferences, preview, pump, text};

thread_local! {
    /// Whether the lasting storage has its rules.
    static READY: Cell<bool> = const { Cell::new(false) };
    /// Web tabs that wait for that.
    static WAITING: RefCell<Vec<Number>> = const { RefCell::new(Vec::new()) };
    static PREVIEWS: RefCell<HashMap<Number, RequestContext>> = RefCell::new(HashMap::new());
}

// Sets a context's rules as soon as it exists, and judges requests that no tab makes, such as a worker's.
wrap_request_context_handler! {
    struct Context { ground: Ground, tab: Option<Number> }

    impl RequestContextHandler {
        fn on_request_context_initialized(&self, context: Option<&mut RequestContext>) {
            // The lasting one never says so by itself.
            let (Some(context), Some(tab)) = (context, self.tab) else { return };
            preview_is_ready(tab, settle(context, &self.ground));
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
            Some(requests::guard(self.ground.clone(), None, text::given(initiator)))
        }
    }
}

/// Whether the lasting storage can be spoken to. Asking for it any earlier stops Chromium's start.
pub fn ready() -> bool {
    READY.get()
}

/// The rules of the lasting storage.
pub fn web() -> RequestContextHandler {
    Context::new(Ground::Web, None)
}

fn settle(context: &RequestContext, ground: &Ground) -> Result<(), String> {
    preferences::set(context, matches!(ground, Ground::Preview(_)))?;
    // No page reads the disk, whichever way it asks: a worker has no frame that could be judged.
    context.register_scheme_handler_factory(Some(&text::cef("file")), None, Some(&mut Nothing::new()));
    if let Ground::Preview(site) = ground {
        let (scheme, host) = (text::cef(preview::SCHEME), text::cef(site.host()));
        if context.register_scheme_handler_factory(
            Some(&scheme),
            Some(&host),
            Some(&mut preview::factory(site.clone())),
        ) == 0
        {
            return Err("its address couldn't be made".into());
        }
    }
    Ok(())
}

/// Chromium has its lasting storage, which gets its rules before any page.
pub fn web_is_there() {
    let settled = request_context_get_global_context()
        .ok_or_else(|| "there's no storage".to_string())
        .and_then(|context| settle(&context, &Ground::Web));
    if let Err(why) = settled {
        // Pages would get rights that Molly didn't mean them to have.
        eprintln!("the browser's settings didn't hold: {why}");
        return pump::end();
    }
    READY.set(true);
    permissions::apply_lasting();
    pump::later(|| {
        for tab in WAITING.take() {
            tabs::start(tab, None);
        }
    });
}

fn preview_is_ready(tab: Number, settled: Result<(), String>) {
    pump::later(move || {
        if let Err(why) = settled {
            let url = tabs::get(tab).and_then(|t| Some(t.preview.as_ref()?.shown(""))).unwrap_or_default();
            return channel::say(ToMolly::LoadFailed {
                tab,
                url,
                why: format!("The page couldn't be kept apart: {why}."),
            });
        }
        let context = PREVIEWS.with_borrow(|all| all.get(&tab).cloned());
        if let Some(mut context) = context {
            tabs::start(tab, Some(&mut context));
        }
    });
}

/// Starts the tab in its context, now or once that's ready.
pub fn ready_for(tab: &Tab) {
    let number = tab.number;
    let Some(site) = &tab.preview else {
        if READY.get() {
            tabs::start(number, None);
        } else {
            WAITING.with_borrow_mut(|w| w.push(number));
        }
        return;
    };
    // Without a folder it stays in memory. It keeps no cookies either.
    let settings = RequestContextSettings { cookieable_schemes_exclude_defaults: 1, ..Default::default() };
    let mut handler = Context::new(Ground::Preview(Arc::clone(site)), Some(number));
    match request_context_create_context(Some(&settings), Some(&mut handler)) {
        Some(context) => PREVIEWS.with_borrow_mut(|all| {
            all.insert(number, context);
        }),
        None => preview_is_ready(number, Err("no memory was given".into())),
    }
}

// CEF crashes when it has nobody to tell that connections are closed.
wrap_completion_callback! {
    struct Closed;
    impl CompletionCallback {}
}

/// The tab's browser is gone, and so is what it kept.
pub fn done_with(tab: Number) {
    WAITING.with_borrow_mut(|w| w.retain(|n| *n != tab));
    let Some(context) = PREVIEWS.with_borrow_mut(|all| all.remove(&tab)) else { return };
    context.clear_scheme_handler_factories();
    context.close_all_connections(Some(&mut Closed::new()));
}
