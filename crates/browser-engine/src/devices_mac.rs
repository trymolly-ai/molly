//! macOS: Molly's question before the system's.
//!
//! A page that wants the camera or microphone makes Chromium open it before Chromium asks, so the
//! person would see the system's window first and Molly's question after. This holds the page's
//! call until Molly's question is answered. It's for the order alone. A page that gets around it still
//! meets the real question, in `permissions`, which knows the answer by then.

use std::cell::RefCell;
use std::collections::HashMap;

use serde_json::{Value as Json, json};

use browser_shared::message::Permission;

use crate::asks::Granting;
use crate::tabs::{self, Tab};
use crate::{permissions, pump, text, tools};

/// A page's calls that wait at once, and the longest message about one.
const MOST_WAITING: usize = 16;
const LONGEST: usize = 256;

/// Runs before any script of the page. `NAME` is a word the page can't guess, by which the script
/// tells the engine what's wanted. It takes the word away from the page, and puts there what the
/// engine answers with. A tab's very first page gets it a moment late. Who finds that can only let through a call that will be asked about again.
const SCRIPT: &str = r"(() => {
    const tell = self.NAME, origin = location.origin, waiting = new Map;
    delete self.NAME;
    if (!tell || self !== top || !navigator.mediaDevices) return;
    let last = 0;
    Object.defineProperty(self, 'NAME', { value: (id, yes) => { waiting.get(id)?.(yes); waiting.delete(id); } });
    const no = () => new DOMException('Permission denied', 'NotAllowedError');
    const held = wants => !wants?.audio && !wants?.video ? Promise.resolve(true)
        : new Promise(done => { waiting.set(++last, done); tell(`${last} ${+!!wants.audio}${+!!wants.video} ${origin}`); });
    const { getUserMedia } = MediaDevices.prototype;
    MediaDevices.prototype.getUserMedia = { async getUserMedia(wants) {
        if (!await held(wants)) throw no();
        return getUserMedia.call(this, wants);
    } }.getUserMedia;
    for (const name of ['getUserMedia', 'webkitGetUserMedia']) {
        const old = Navigator.prototype[name];
        if (old) Navigator.prototype[name] = { [name](wants, done, failed) {
            held(wants).then(yes => yes ? old.call(this, wants, done, failed) : failed?.(no()));
        } }[name];
    }
})()";

/// One call that waits.
pub struct Held {
    tab: u64,
    context: Json,
    id: u64,
}

struct Page {
    name: String,
    waiting: usize,
}

thread_local! { static PAGES: RefCell<HashMap<u64, Page>> = RefCell::new(HashMap::new()); }

pub fn prepare(tab: &Tab) {
    // Without a name nobody can guess the system's window comes first, and nothing else changes.
    let Ok(name) = text::random().map(|word| format!("_{word}")) else { return };
    // Without these two, the next page has neither the word nor the script.
    tools::tell(tab, "Page.enable", json!({}));
    tools::tell(tab, "Runtime.enable", json!({}));
    tools::tell(tab, "Runtime.addBinding", json!({ "name": name }));
    tools::tell(
        tab,
        "Page.addScriptToEvaluateOnNewDocument",
        json!({ "source": SCRIPT.replace("NAME", &name), "runImmediately": true }),
    );
    PAGES.with_borrow_mut(|pages| {
        pages.retain(|tab, _| tabs::get(*tab).is_some());
        pages.insert(tab.number, Page { name, waiting: 0 });
    });
}

pub fn heard(tab: u64, method: &str, params: &[u8]) {
    if method != "Runtime.bindingCalled" || params.len() > 8 * LONGEST {
        return;
    }
    let Ok(call) = serde_json::from_slice::<Json>(params) else { return };
    let ours = PAGES.with_borrow(|pages| {
        pages.get(&tab).is_some_and(|page| call.get("name").and_then(Json::as_str) == Some(&page.name))
    });
    let Some((id, wants, origin)) = call.get("payload").and_then(Json::as_str).filter(|_| ours).and_then(read) else {
        return;
    };
    let Some(context) = call.get("executionContextId").cloned() else { return };
    let many = PAGES.with_borrow_mut(|pages| {
        pages.get_mut(&tab).map_or(0, |page| {
            page.waiting += 1;
            page.waiting
        })
    });
    let held = Held { tab, context, id };
    // Not from inside Chromium's own call.
    pump::later(move || {
        if many > MOST_WAITING {
            held.answer(false);
        } else {
            permissions::ask(tab, &origin, Some(wants), Granting::Held(held));
        }
    });
}

fn read(message: &str) -> Option<(u64, Vec<Permission>, String)> {
    if message.len() > LONGEST {
        return None;
    }
    let mut words = message.splitn(3, ' ');
    let id = words.next()?.parse().ok()?;
    let wants = match words.next()? {
        "10" => vec![Permission::Microphone],
        "01" => vec![Permission::Camera],
        "11" => vec![Permission::Camera, Permission::Microphone],
        _ => return None,
    };
    Some((id, wants, words.next()?.into()))
}

impl Held {
    pub fn answer(self, yes: bool) {
        let Self { tab, context, id } = self;
        let name = PAGES.with_borrow_mut(|pages| {
            pages.get_mut(&tab).map(|page| {
                page.waiting = page.waiting.saturating_sub(1);
                page.name.clone()
            })
        });
        pump::later(move || {
            if let (Some(tab), Some(name)) = (tabs::get(tab), name) {
                // The page may be gone by now, which makes this an error nobody minds.
                tools::ask(
                    &tab,
                    "Runtime.evaluate",
                    json!({ "expression": format!("self.{name}?.({id}, {yes})"), "contextId": context }),
                    |_, _| {},
                );
            }
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_a_whole_message_is_a_question() {
        assert_eq!(
            read("3 11 https://a.com"),
            Some((3, vec![Permission::Camera, Permission::Microphone], "https://a.com".into()))
        );
        for bad in [
            "",
            "3",
            "3 11",
            "x 10 https://a.com",
            "3 00 https://a.com",
            "3 2 https://a.com",
            &format!("3 10 {}", "x".repeat(300)),
        ] {
            assert_eq!(read(bad), None);
        }
    }
}
