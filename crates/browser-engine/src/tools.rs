//! What the engine asks of a page through Chromium's own tools for developers: scripts and pictures
//! for Molly, the dark theme, stopping its clock, and whether it still answers. Molly names none of these methods, so nothing
//! else can be asked.

use std::cell::{Cell, RefCell};
use std::collections::{HashMap, HashSet};
use std::rc::Rc;
use std::time::Duration;

use base64::Engine as _;
use browser_shared::address;
use browser_shared::message::{Id, Rect, ToMolly};
use browser_shared::wire::LONGEST_MESSAGE;
use cef::*;
use serde_json::{Value as Json, json};

use crate::channel::{say, say_with};
use crate::pump;
use crate::tabs::{self, SETTINGS, Tab};
use crate::text;

pub const GONE: &str = "The page is gone.";
const NO_PAGE: &str = "This isn't a web page.";
const CHANGED: &str = "The page changed.";

/// A page chooses how much a script gives back, so it's checked before it's read. In the message to
/// Molly it's text again, where every quote and backslash takes room twice.
const LONGEST_ANSWER: usize = LONGEST_MESSAGE / 2;
/// A picture as text: 8 million pixels of noise.
const BIGGEST_PICTURE: usize = 64 << 20;

/// The most pixels of a copied picture. Chromium packs it on the engine's main thread, where every tab
/// waits: 3.4 seconds for this many. With half as many again Molly would soon say that the browser isn't
/// answering. Its sides don't matter.
const MOST_COPIED: usize = 16 << 20;

type Then = Box<dyn FnOnce(Result<Vec<u8>, String>)>;

#[derive(Default)]
pub struct Tools {
    last: Cell<i32>,
    waiting: RefCell<HashMap<i32, (usize, Then)>>,
    /// Chromium answers while this is kept.
    listening: RefCell<Option<Registration>>,
}

thread_local! {
    /// The scripts and pictures that Molly waits for.
    static WANTED: RefCell<HashSet<Id>> = RefCell::new(HashSet::new());
}

wrap_dev_tools_message_observer! {
    struct Answers { tab: u64 }

    impl DevToolsMessageObserver {
        fn on_dev_tools_method_result(&self, _browser: Option<&mut Browser>, number: i32, success: i32, result: Option<&[u8]>) {
            let Some(tab) = tabs::get(self.tab) else { return };
            let Some((most, then)) = tab.tools.waiting.borrow_mut().remove(&number) else { return };
            let result = result.unwrap_or_default();
            let answer = match success {
                _ if result.len() > most => Err("The answer is too long.".into()),
                // Chromium's words for that don't mean much to a person.
                0 if [&b"navigated"[..], b"Internal error"].iter().any(|words| result.windows(words.len()).any(|w| w == *words)) => Err(CHANGED.into()),
                0 => Err(serde_json::from_slice(result).ok().and_then(|e: Json| Some(e.get("message")?.as_str()?.into())).unwrap_or_else(|| CHANGED.into())),
                _ => Ok(result.to_vec()),
            };
            // Nothing may be asked from inside an answer.
            pump::later(move || then(answer));
        }

        fn on_dev_tools_event(&self, _browser: Option<&mut Browser>, method: Option<&CefString>, params: Option<&[u8]>) {
            crate::devices::heard(self.tab, &text::given(method), params.unwrap_or_default());
        }
    }
}

impl Tools {
    pub fn fail_all(&self, why: &str) {
        for (_, (_, then)) in self.waiting.take() {
            then(Err(why.into()));
        }
    }

    fn call(&self, tab: &Tab, method: &str, params: Json, most: usize, then: Then) {
        let Some(host) = tab.host() else { return then(Err(GONE.into())) };
        self.last.set(self.last.get() + 1);
        let number = self.last.get();
        self.waiting.borrow_mut().insert(number, (most, then));
        let message = json!({ "id": number, "method": method, "params": params }).to_string();
        if host.send_dev_tools_message(Some(message.as_bytes())) != 0 {
            return;
        }
        let unsent = self.waiting.borrow_mut().remove(&number);
        if let Some((_, then)) = unsent {
            then(Err(GONE.into()));
        }
    }
}

/// Asks for something whose answer nobody needs.
pub fn tell(tab: &Tab, method: &'static str, params: Json) {
    tab.tools.call(
        tab,
        method,
        params,
        // It's empty, or a few words on what went wrong.
        64 << 10,
        Box::new(move |answer| {
            if let Err(why) = answer
                && why != GONE
            {
                eprintln!("{method}: {why}");
            }
        }),
    );
}

/// Before the tab's first page. `then` comes when Chromium has the theme.
pub fn prepare(tab: &Tab, then: fn(&Tab)) {
    if let Some(host) = tab.host() {
        tab.tools.listening.replace(host.add_dev_tools_message_observer(Some(&mut Answers::new(tab.number))));
    }
    let number = tab.number;
    tab.tools.call(
        tab,
        SET_MEDIA,
        theme(),
        LONGEST_ANSWER,
        Box::new(move |_| {
            if let Some(tab) = tabs::get(number) {
                then(&tab);
            }
        }),
    );
    // Without a window Chromium can't show its question for a passkey, and the page would wait for
    // ever. On Windows the system draws one itself.
    if !cfg!(windows) || tab.preview.is_some() {
        tell(tab, "WebAuthn.enable", json!({ "enableUI": false }));
    }
    if tab.preview.is_none() {
        crate::devices::prepare(tab);
    }
}

/// Chromium's own theme doesn't reach pages without a window.
pub fn set_theme(tab: &Tab) {
    tell(tab, SET_MEDIA, theme());
}

const SET_MEDIA: &str = "Emulation.setEmulatedMedia";

fn theme() -> Json {
    let theme = if SETTINGS.with(|s| s.dark.get()) { "dark" } else { "light" };
    json!({ "features": [{ "name": "prefers-color-scheme", "value": theme }] })
}

/// Leaves only the page that's there.
pub fn forget_history(tab: &Tab) {
    tell(tab, "Page.resetNavigationHistory", json!({}));
}

pub fn set_frozen(tab: &Tab, frozen: bool) {
    tell(tab, "Page.setWebLifecycleState", json!({ "state": if frozen { "frozen" } else { "active" } }));
}

/// Asks the page for next to nothing. `then` hears whether it's stuck, which it is without an answer
/// after `patience`, unless it waits for the person's.
pub fn look_alive(tab: &Tab, patience: Duration, then: impl FnOnce(&Tab, bool) + 'static) {
    let (number, then) = (tab.number, Rc::new(Cell::new(Some(then))));
    let late = then.clone();
    tab.tools.call(
        tab,
        "Runtime.evaluate",
        json!({ "expression": "0" }),
        LONGEST_ANSWER,
        Box::new(move |_| {
            if let (Some(tab), Some(then)) = (tabs::get(number), then.take()) {
                then(&tab, false);
            }
        }),
    );
    pump::after(patience, move || {
        if let (Some(tab), Some(then)) = (tabs::get(number), late.take()) {
            then(&tab, !tab.asks.covers_page());
        }
    });
}

/// Ends the page's process.
pub fn end_page(tab: &Tab) {
    tell(tab, "Page.crash", json!({}));
}

/// Cuts off what the page is running. Chromium does that even in the middle of an endless loop.
pub fn stop_scripts(tab: &Tab) {
    tell(tab, "Runtime.terminateExecution", json!({}));
}

pub fn may_copy(width: usize, height: usize) -> bool {
    width.saturating_mul(height) <= MOST_COPIED
}

/// Goes on with `then` when a picture is small enough to copy. A hundred bytes can claim any size, and
/// drawing it first would take all memory. The page can't lie about it: the script runs beside the
/// page's own.
pub fn measure(tab: &Tab, picture: &str, then: impl FnOnce(&Tab) + 'static) {
    let script = format!(
        "new Promise((yes, no) => {{ const i = new Image; i.onload = () => yes(i.naturalWidth * i.naturalHeight <= {MOST_COPIED}); i.onerror = no; i.src = {} }})",
        json!(picture)
    );
    ask(tab, "Page.getFrameTree", json!({}), move |tab, tree| {
        let Some(frame) = tree.pointer("/frameTree/frame/id").cloned() else { return };
        ask(tab, "Page.createIsolatedWorld", json!({ "frameId": frame }), move |tab, world| {
            let Some(world) = world.get("executionContextId").cloned() else { return };
            ask(
                tab,
                "Runtime.evaluate",
                json!({ "expression": script, "contextId": world, "awaitPromise": true, "returnByValue": true }),
                move |tab, answer| {
                    if answer.pointer("/result/value") == Some(&Json::Bool(true)) {
                        then(tab);
                    }
                },
            );
        });
    });
}

/// Asks for something that only the engine wants to know.
pub fn ask(tab: &Tab, method: &str, params: Json, then: impl FnOnce(&Tab, Json) + 'static) {
    let number = tab.number;
    tab.tools.call(
        tab,
        method,
        params,
        LONGEST_ANSWER,
        Box::new(move |answer| {
            let answer = answer.ok().and_then(|a| serde_json::from_slice(&a).ok());
            if let (Some(tab), Some(answer)) = (tabs::get(number), answer) {
                then(&tab, answer);
            }
        }),
    );
}

/// Molly no longer waits for this one.
pub fn forget(id: Id) {
    WANTED.with_borrow_mut(|w| w.remove(&id));
}

fn wanted(id: Id) -> bool {
    WANTED.with_borrow_mut(|w| w.remove(&id))
}

/// Whether the tab shows a page that scripts are for, and not one of Chromium's own.
fn is_page(tab: &Tab) -> bool {
    if tab.empty() {
        return false;
    }
    let url = tab.browser().and_then(|b| b.main_frame()).map(|f| text::owned(f.url())).unwrap_or_default();
    match &tab.preview {
        Some(site) => site.may_show(&url, true),
        None => address::may_load(&url, address::Place::Page),
    }
}

pub fn run(tab: &Rc<Tab>, id: Id, function: &str) {
    if !is_page(tab) {
        return say(ToMolly::Ran { id, answer: Err(NO_PAGE.into()) });
    }
    // A PDF has a web address too, but the page around it is Chromium's own. The function is on lines
    // of its own, so a comment at its end can't swallow the rest.
    let script = format!(
        "document.contentType === 'application/pdf' ? Promise.reject({NO_PAGE:?}) : (\n{function}\n).call(document)"
    );
    let params = json!({ "expression": script, "awaitPromise": true, "returnByValue": true });
    work(tab, id, "Runtime.evaluate", params, LONGEST_ANSWER, move |answer| {
        let mut answer = answer.and_then(|bytes| value(&bytes));
        // As text inside a message every quote takes room twice. The rest of the message is short.
        if serde_json::to_vec(&answer).map_or(true, |all| all.len() > LONGEST_MESSAGE - 1024) {
            answer = Err("The answer is too long.".into());
        }
        say(ToMolly::Ran { id, answer });
    });
}

/// What a script gave back, as JSON, or the words of its error.
fn value(answer: &[u8]) -> Result<String, String> {
    let answer: Json = serde_json::from_slice(answer).map_err(|e| e.to_string())?;
    if let Some(error) = answer.get("exceptionDetails") {
        let words = error
            .pointer("/exception/description")
            .or_else(|| error.pointer("/exception/value"))
            .or_else(|| error.get("text"));
        return Err(words.map(|w| w.as_str().map_or_else(|| w.to_string(), String::from)).unwrap_or_default());
    }
    Ok(answer.pointer("/result/value").unwrap_or(&Json::Null).to_string())
}

pub fn picture(tab: &Rc<Tab>, id: Id, part: Option<Rect>, scale: f64) {
    let failed = |why: &str| say(ToMolly::Pictured { id, error: Some(why.into()) });
    if !is_page(tab) {
        return failed(NO_PAGE);
    }
    let size = tab.view.size();
    let part = part.unwrap_or(Rect { x: 0.0, y: 0.0, w: size.w.into(), h: size.h.into() });
    let sides = [part.w, part.h];
    // A picture of 8000 by 8000 took 0.8 seconds. The scale only has to be one that makes sense.
    if ![part.x, part.y, part.w, part.h, scale].iter().all(|n| n.is_finite())
        || sides.iter().any(|n| *n <= 0.0 || *n > 8000.0)
        || !(0.01..=16.0).contains(&scale)
        || part.w * part.h * scale * scale > 64e6
    {
        return failed("That part can't be drawn.");
    }
    // The part is of what's in view. Chromium counts from the top of the document.
    let asked = tab.clone();
    work(tab, id, "Page.getLayoutMetrics", json!({}), LONGEST_ANSWER, move |answer| {
        let metrics: Json = answer.ok().and_then(|a| serde_json::from_slice(&a).ok()).unwrap_or_default();
        let number = |at: &str, or: f64| metrics.pointer(at).and_then(Json::as_f64).unwrap_or(or);
        // The page tells how far it's scrolled in its own measure, which zooming changes.
        let zoom = asked.zoom();
        let (left, top) = (number("/cssVisualViewport/pageX", 0.0), number("/cssVisualViewport/pageY", 0.0));
        let clip = json!({ "x": part.x + left * zoom, "y": part.y + top * zoom, "width": part.w, "height": part.h, "scale": scale / size.scale });
        work(
            &asked,
            id,
            "Page.captureScreenshot",
            json!({ "format": "png", "clip": clip }),
            BIGGEST_PICTURE,
            move |answer| match answer.and_then(|bytes| png(&bytes)) {
                Ok(png) => say_with(ToMolly::Pictured { id, error: None }, png),
                Err(why) => say(ToMolly::Pictured { id, error: Some(why) }),
            },
        );
    });
}

fn png(answer: &[u8]) -> Result<Vec<u8>, String> {
    let answer: Json = serde_json::from_slice(answer).map_err(|e| e.to_string())?;
    let text = answer.get("data").and_then(Json::as_str).ok_or("There's no picture.")?;
    base64::engine::general_purpose::STANDARD.decode(text).map_err(|e| e.to_string())
}

/// Asks the page something that Molly waits for, and keeps it awake until it answers. An answer
/// from another document than the one asked is none.
fn work(
    tab: &Rc<Tab>,
    id: Id,
    method: &str,
    params: Json,
    most: usize,
    then: impl FnOnce(Result<Vec<u8>, String>) + 'static,
) {
    WANTED.with_borrow_mut(|w| w.insert(id));
    tab.work();
    let (after, start) = (tab.clone(), tab.documents.get());
    tab.tools.call(
        tab,
        method,
        params,
        most,
        Box::new(move |answer| {
            after.rest();
            if wanted(id) {
                then(if after.documents.get() == start { answer } else { Err(CHANGED.into()) });
            }
        }),
    );
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_scripts_answer_is_its_value_or_its_error() {
        assert_eq!(value(br#"{"result":{"type":"object","value":{"a":[1,"x"]}}}"#).unwrap(), r#"{"a":[1,"x"]}"#);
        assert_eq!(value(br#"{"result":{"type":"undefined"}}"#).unwrap(), "null");
        assert_eq!(
            value(br#"{"result":{},"exceptionDetails":{"text":"Uncaught","exception":{"description":"Error: no"}}}"#)
                .unwrap_err(),
            "Error: no"
        );
        assert_eq!(
            value(br#"{"result":{},"exceptionDetails":{"text":"Uncaught","exception":{"value":"why"}}}"#).unwrap_err(),
            "why"
        );
        assert!(value(b"nonsense").is_err());
    }
}
