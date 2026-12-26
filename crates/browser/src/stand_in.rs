//! An engine for tests, and for pictures of the app: whoever has it hears what Molly says and
//! answers for the pages.

use std::sync::Arc;
use std::sync::mpsc::Receiver;

use browser_shared::ENGINE_REVISION;
use browser_shared::message::{At, Carried, Layer, Rect, ToEngine, ToMolly};

use crate::engine::Engine;
use crate::pages::Pages;
use crate::{Event, TabId};

pub struct StandIn {
    said: Receiver<(ToEngine, Vec<u8>)>,
}

impl Pages {
    /// Has this run in place of an engine.
    pub fn stand_in(&mut self) -> StandIn {
        let (engine, said) = Engine::played(Arc::new(|| {}));
        self.greet(engine);
        self.patient = true;
        self.say(ToMolly::Hello { revision: ENGINE_REVISION });
        StandIn { said }
    }

    /// Hears `message` from the stand-in, and gives what the app has to do about it.
    pub fn say(&mut self, message: ToMolly) -> Vec<Event> {
        self.say_with(message, Vec::new())
    }

    pub fn say_with(&mut self, message: ToMolly, bytes: Vec<u8>) -> Vec<Event> {
        if let Some(engine) = &self.engine {
            engine.inbox.put(message, bytes);
        }
        self.news().events
    }

    /// The tab's page is `title` at `url`, and has loaded.
    pub fn say_at(&mut self, tab: TabId, url: &str, title: &str) {
        let at = At { url: url.to_owned(), title: title.to_owned(), ..At::default() };
        if let Some(tab) = self.engine_number(tab) {
            self.say(ToMolly::At { tab, at });
        }
    }

    /// The tab shows this picture: blue, green, red and alpha.
    pub fn say_picture(&mut self, tab: TabId, w: u32, h: u32, pixels: Vec<u8>) {
        let n = self.next();
        if let Some(tab) = self.engine_number(tab) {
            self.say_with(ToMolly::Frame { tab, n, w, h, layer: Layer::Page, carried: Carried::Bytes }, pixels);
        }
    }

    /// The tab's page opened a list there, which looks like this.
    pub fn say_list(&mut self, tab: TabId, at: Rect, w: u32, h: u32, pixels: Vec<u8>) {
        let n = self.next();
        let Some(tab) = self.engine_number(tab) else { return };
        self.say(ToMolly::List { tab, at: Some(at) });
        self.say_with(ToMolly::Frame { tab, n, w, h, layer: Layer::List, carried: Carried::Bytes }, pixels);
    }

    /// What the engine calls a tab, for messages about it.
    pub fn engine_number(&self, tab: TabId) -> Option<u64> {
        self.tab(tab).map(|tab| tab.number)
    }
}

impl StandIn {
    /// All that Molly said since the last time.
    pub fn heard(&self) -> Vec<ToEngine> {
        self.heard_whole().into_iter().map(|(message, _)| message).collect()
    }

    /// The same, with the bytes that came along.
    pub fn heard_whole(&self) -> Vec<(ToEngine, Vec<u8>)> {
        self.said.try_iter().filter(|(message, _)| *message != ToEngine::Ping).collect()
    }
}
