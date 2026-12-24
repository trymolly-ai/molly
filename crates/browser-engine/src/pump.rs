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

/// Chromium does work it doesn't announce. A page's first picture takes seconds longer when the
/// engine sleeps as long as it's told, so while something goes on it looks this often.
const BUSY_SLEEP: Duration = Duration::from_millis(10);
const IDLE_SLEEP: Duration = Duration::from_millis(100);
/// How long something goes on after Molly said anything.
const BUSY_FOR: Duration = Duration::from_secs(3);
/// Messages in one turn, so many don't hold up the pages.
const MESSAGES_A_TURN: usize = 64;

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
    let (messages, jobs) = {
        let mut inbox = inbox();
        let most = inbox.messages.len().min(MESSAGES_A_TURN);
        (inbox.messages.drain(..most).collect::<Vec<_>>(), std::mem::take(&mut inbox.jobs))
    };
    if !messages.is_empty() {
        BUSY_UNTIL.set(Some(Instant::now() + BUSY_FOR));
    }
    for (message, bytes) in messages {
        tabs::hear(message, bytes);
    }
    for job in jobs {
        job();
    }
    do_later();
    work();
    do_later();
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
    cef::do_message_loop_work();
    WORKING.set(None);
}

/// For a system's window that keeps Chromium's work from returning, as Windows' print window does:
/// it lets the other tabs go on from inside it.
#[cfg(windows)]
fn work_inside() {
    let Some(since) = WORKING.get() else { return };
    if since.elapsed() < Duration::from_millis(150) {
        return;
    }
    WORKING.set(None);
    turn();
    WORKING.set(Some(since));
}
