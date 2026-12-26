//! The channel to Molly: one thread reads it, one writes it.
//!
//! What's said goes before pictures, and of a tab's pictures only the newest waits, so a slow Molly
//! never gets a queue of old ones. The end of the channel is the end of the engine.

use std::collections::VecDeque;
use std::io::{ErrorKind, Read, Write};
use std::sync::{Condvar, Mutex, MutexGuard, PoisonError};
use std::time::Duration;

use browser_shared::message::{Carried, Layer, Tab, ToMolly};
use browser_shared::wire;

use crate::pump;

#[cfg(unix)]
#[path = "channel_unix.rs"]
mod system;
#[cfg(windows)]
#[path = "channel_windows.rs"]
mod system;

pub use system::take;

/// More than this waiting means nobody reads: Molly does so on a thread of its own, and cuts the engine
/// off when it has 20,000 waiting itself. Pages can't be let fill the memory.
const MOST_WAITING: usize = 50_000;

/// How long the engine may take to end by itself once Molly is gone. It took 0.2 seconds with 12 tabs.
/// This leaves room for `tabs::TIME_TO_CLOSE` and for Chromium to write down the last cookies.
const TIME_TO_END: Duration = Duration::from_secs(5);

struct Picture {
    tab: Tab,
    layer: Layer,
    message: ToMolly,
    bytes: Vec<u8>,
}

struct Waiting {
    messages: VecDeque<(ToMolly, Vec<u8>)>,
    pictures: VecDeque<Picture>,
    closing: bool,
    written: bool,
}

static WAITING: Mutex<Waiting> =
    Mutex::new(Waiting { messages: VecDeque::new(), pictures: VecDeque::new(), closing: false, written: false });
static CHANGED: Condvar = Condvar::new();

fn waiting() -> MutexGuard<'static, Waiting> {
    WAITING.lock().unwrap_or_else(PoisonError::into_inner)
}

pub fn say(message: ToMolly) {
    say_with(message, Vec::new());
}

pub fn say_with(message: ToMolly, bytes: Vec<u8>) {
    let mut waiting = waiting();
    waiting.messages.push_back((message, bytes));
    if waiting.messages.len() > MOST_WAITING {
        leave("Molly stopped reading");
    }
    CHANGED.notify_all();
}

/// A new picture. It takes the place of one still waiting.
pub fn show(tab: Tab, layer: Layer, n: u64, (w, h): (u32, u32), carried: Carried, bytes: Vec<u8>) {
    let mut waiting = waiting();
    waiting.pictures.retain(|p| (p.tab, p.layer) != (tab, layer));
    waiting.pictures.push_back(Picture { tab, layer, message: ToMolly::Frame { tab, n, w, h, layer, carried }, bytes });
    CHANGED.notify_all();
}

/// Forgets pictures that are waiting: the tab closed or hid, or its list did.
pub fn forget_pictures(tab: Tab, only: Option<Layer>) {
    waiting().pictures.retain(|p| p.tab != tab || only.is_some_and(|layer| p.layer != layer));
}

/// Starts both threads.
pub fn start(reader: impl Read + Send + 'static, writer: impl Write + Send + 'static) -> std::io::Result<()> {
    std::thread::Builder::new().name("channel-reader".into()).spawn(move || read(reader))?;
    std::thread::Builder::new().name("channel-writer".into()).spawn(move || write(writer))?;
    Ok(())
}

/// Lets the last words out before the engine ends. They're few and take no time. Only when Molly doesn't
/// read any more is this half second waited out.
pub fn finish() {
    let mut waiting = waiting();
    waiting.closing = true;
    waiting.pictures.clear();
    CHANGED.notify_all();
    let _ = CHANGED.wait_timeout_while(waiting, Duration::from_millis(500), |w| !w.written);
}

fn read(mut from: impl Read) {
    loop {
        match wire::read(&mut from) {
            Ok(Some((message, bytes))) => pump::hear(message, bytes),
            Ok(None) => eprintln!("a message that can't be read was skipped"),
            Err(_) => break,
        }
    }
    pump::end();
    // The main thread may be stuck in a page's or the system's hands. Nobody is left to notice.
    std::thread::sleep(TIME_TO_END);
    leave("ending took too long");
}

fn write(mut to: impl Write) {
    loop {
        let mut waiting = waiting();
        let (message, bytes) = loop {
            if let Some(next) = waiting.messages.pop_front() {
                break next;
            }
            if let Some(next) = waiting.pictures.pop_front() {
                break (next.message, next.bytes);
            }
            if waiting.closing {
                waiting.written = true;
                CHANGED.notify_all();
                return;
            }
            waiting = CHANGED.wait(waiting).unwrap_or_else(PoisonError::into_inner);
        };
        drop(waiting);
        match wire::write(&mut to, &message, &bytes) {
            Err(e) if e.kind() == ErrorKind::InvalidInput => eprintln!("a message was too long to send"),
            // The reader sees the end too, and ends the engine.
            Err(_) => return,
            Ok(()) => {}
        }
    }
}

fn leave(why: &str) -> ! {
    eprintln!("the engine leaves: {why}");
    std::process::exit(1)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn numbers() -> Vec<(Tab, u64)> {
        waiting()
            .pictures
            .iter()
            .filter_map(|p| match p.message {
                ToMolly::Frame { tab, n, .. } => Some((tab, n)),
                _ => None,
            })
            .collect()
    }

    #[test]
    fn only_the_newest_picture_of_a_tab_and_layer_waits() {
        for n in 1..=100 {
            show(1, Layer::Page, n, (1, 1), Carried::Bytes, vec![0; 4]);
        }
        show(1, Layer::List, 101, (1, 1), Carried::Bytes, vec![0; 4]);
        show(2, Layer::Page, 1, (1, 1), Carried::Bytes, vec![0; 4]);
        assert_eq!(numbers(), [(1, 100), (1, 101), (2, 1)]);
        forget_pictures(1, Some(Layer::List));
        assert_eq!(numbers(), [(1, 100), (2, 1)]);
        forget_pictures(1, None);
        assert_eq!(numbers(), [(2, 1)]);
        // What's said still goes first.
        say(ToMolly::Hello { revision: 1 });
        assert_eq!(waiting().messages.len(), 1);
    }
}
