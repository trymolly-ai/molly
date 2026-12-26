//! The engine's main thread: what Molly says, what other threads hand over, and Chromium's own work
//! take turns on it.

use std::cell::{Cell, RefCell};
use std::collections::VecDeque;
use std::sync::{Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant};

use browser_shared::message::ToEngine;

use crate::tabs;

#[cfg(target_os = "linux")]
#[path = "pump_linux.rs"]
mod system;
#[cfg(target_os = "macos")]
#[path = "pump_mac.rs"]
mod system;
#[cfg(windows)]
#[path = "pump_windows.rs"]
mod system;

/// Chromium does work it doesn't announce, so the engine never sleeps as long as it's told: a new page
/// could take 3 seconds to be drawn. While something goes on it looks as often as CEF's own sample, whose
/// `kMaxTimerDelay` this is. Three times as often drew no page sooner.
const BUSY_SLEEP: Duration = Duration::from_millis(1000 / 30);
/// When nothing goes on. It wakes a laptop ten times a second for next to no work, and what comes this
/// late still seems to come at once.
const IDLE_SLEEP: Duration = Duration::from_millis(100);
/// How long something goes on after Molly said anything. By then a page that's opened counts as loading.
/// Without this one page in ten was drawn twice as late, and with three times as much none was sooner.
const BUSY_FOR: Duration = Duration::from_secs(1);
/// How long a turn listens to Molly before the pages get theirs: half a picture at 60 a second. Most
/// messages take a few thousandths of a millisecond, so it's only ever a flood that has to wait.
const HEARS_FOR: Duration = Duration::from_millis(8);
/// How long Chromium's work may take before it's taken for a system's window that keeps it. Its work
/// took up to 21 ms. Going in again during that could break it, and later the other tabs stand still.
#[cfg(windows)]
const KEPT: Duration = Duration::from_millis(150);

struct Inbox {
    messages: VecDeque<(ToEngine, Vec<u8>)>,
    jobs: Vec<Box<dyn FnOnce() + Send>>,
    work_at: Option<Instant>,
    ended: bool,
}

static INBOX: Mutex<Inbox> =
    Mutex::new(Inbox { messages: VecDeque::new(), jobs: Vec::new(), work_at: None, ended: false });

type Job = Box<dyn FnOnce()>;

thread_local! {
    static LATER: RefCell<Vec<(Instant, Job)>> = const { RefCell::new(Vec::new()) };
    static BUSY_UNTIL: Cell<Option<Instant>> = const { Cell::new(None) };
    /// Since when Chromium has been at work.
    static WORKING: Cell<Option<Instant>> = const { Cell::new(None) };
}

fn inbox() -> MutexGuard<'static, Inbox> {
    INBOX.lock().unwrap_or_else(PoisonError::into_inner)
}

/// Something a callback gave on one thread for the main thread to use.
pub struct Carry<T>(pub T);

// SAFETY: only CEF's reference counted objects and handles are carried. CEF counts them safely
// between threads, and only the thread they're carried to calls them.
unsafe impl<T> Send for Carry<T> {}

impl<T> Carry<T> {
    pub fn take(self) -> T {
        self.0
    }
}

/// Hands a job to the main thread, from any.
pub fn hand_over(job: impl FnOnce() + Send + 'static) {
    inbox().jobs.push(Box::new(job));
    system::wake();
}

/// Does something once Chromium's current work is done, for what can't be asked of it from inside
/// one of its callbacks. Only on the main thread.
pub fn later(job: impl FnOnce() + 'static) {
    after(Duration::ZERO, job);
}

pub fn after(time: Duration, job: impl FnOnce() + 'static) {
    LATER.with_borrow_mut(|jobs| jobs.push((Instant::now() + time, Box::new(job))));
}

/// A message from Molly.
pub fn hear(message: ToEngine, bytes: Vec<u8>) {
    inbox().messages.push_back((message, bytes));
    system::wake();
}

/// Ends `run`.
pub fn end() {
    inbox().ended = true;
    system::wake();
}

/// Chromium wants to work after `delay` milliseconds, instead of when it last said.
pub fn work_in(delay: i64) {
    // The engine looks again long before a minute is over. This only keeps the sum in bounds.
    let at = Instant::now() + Duration::from_millis(delay.clamp(0, 60_000) as u64);
    inbox().work_at = Some(at);
    if delay <= 0 {
        system::wake();
    }
}

pub fn run() {
    system::start();
    while !inbox().ended {
        turn();
        system::wait(sleep());
    }
}

/// Lets Chromium finish until `done`, or until `most` has passed.
pub fn run_until(done: impl Fn() -> bool, most: Duration) {
    let start = Instant::now();
    while !done() && start.elapsed() < most {
        work();
        do_later();
        system::wait(BUSY_SLEEP);
    }
}

fn turn() {
    let next = || inbox().messages.pop_front();
    if take_turns(HEARS_FOR, next, |(message, bytes)| tabs::hear(message, bytes)) {
        BUSY_UNTIL.set(Some(Instant::now() + BUSY_FOR));
    }
    let jobs = std::mem::take(&mut inbox().jobs);
    for job in jobs {
        job();
    }
    do_later();
    work();
    do_later();
}

/// Does `each` of what comes `next`, at least once and then until `most` has passed. Whether there was any.
fn take_turns<T>(most: Duration, next: impl Fn() -> Option<T>, each: impl Fn(T)) -> bool {
    let start = Instant::now();
    let mut any = false;
    while let Some(one) = next() {
        each(one);
        any = true;
        if start.elapsed() >= most {
            break;
        }
    }
    any
}

fn sleep() -> Duration {
    let now = Instant::now();
    let inbox = inbox();
    if inbox.ended || !inbox.messages.is_empty() || !inbox.jobs.is_empty() {
        return Duration::ZERO;
    }
    let busy = BUSY_UNTIL.get().is_some_and(|until| now < until) || tabs::any_loading();
    let most = if busy { BUSY_SLEEP } else { IDLE_SLEEP };
    let next = LATER.with_borrow(|jobs| jobs.iter().map(|(at, _)| *at).min());
    [inbox.work_at, next].into_iter().flatten().map(|at| at.saturating_duration_since(now)).fold(most, Duration::min)
}

fn do_later() {
    let now = Instant::now();
    let due: Vec<Job> =
        LATER.with_borrow_mut(|jobs| jobs.extract_if(.., |(at, _)| *at <= now).map(|(_, job)| job).collect());
    for job in due {
        job();
    }
}

/// Lets Chromium work once. It can't be asked again from inside that.
fn work() {
    if WORKING.get().is_some() {
        return;
    }
    inbox().work_at = None;
    WORKING.set(Some(Instant::now()));
    #[cfg(windows)]
    system::look_inside(true);
    cef::do_message_loop_work();
    #[cfg(windows)]
    system::look_inside(false);
    WORKING.set(None);
}

/// For a system's window that keeps Chromium's work from returning, as Windows' print window does:
/// it lets the other tabs go on from inside it.
#[cfg(windows)]
fn work_inside() {
    let Some(since) = WORKING.get() else { return };
    if since.elapsed() < KEPT {
        return;
    }
    WORKING.set(None);
    turn();
    WORKING.set(Some(since));
    // Chromium's work in that turn has ended it.
    system::look_inside(true);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_flood_waits_for_the_pages_and_one_thing_is_always_done() {
        let waiting = RefCell::new((0..1000).collect::<VecDeque<_>>());
        let done = Cell::new(0);
        let turn = |most, each: &dyn Fn()| {
            take_turns(
                most,
                || waiting.borrow_mut().pop_front(),
                |n| {
                    assert_eq!(n, done.replace(n + 1));
                    each();
                },
            )
        };
        assert!(turn(Duration::ZERO, &|| {}));
        assert_eq!(done.get(), 1);
        assert!(turn(Duration::from_millis(20), &|| std::thread::sleep(Duration::from_millis(5))));
        assert!((2..=5).contains(&done.get()), "{}", done.get());
        assert!(turn(Duration::from_secs(60), &|| {}));
        assert_eq!(done.get(), 1000);
        assert!(!turn(Duration::from_secs(60), &|| {}));
    }
}
