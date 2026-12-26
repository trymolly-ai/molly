//! Windows: the main thread sleeps until it's woken or a window message comes, and passes those on.

use std::cell::Cell;
use std::sync::OnceLock;
use std::time::Duration;

use windows::Win32::Foundation::{HANDLE, HWND};
use windows::Win32::Media::{timeBeginPeriod, timeEndPeriod};
use windows::Win32::System::Threading::{CreateEventW, SetEvent};
use windows::Win32::UI::WindowsAndMessaging::{
    DispatchMessageW, KillTimer, MSG, MWMO_INPUTAVAILABLE, MsgWaitForMultipleObjectsEx, PM_REMOVE, PeekMessageW,
    QS_ALLINPUT, SetTimer, TranslateMessage,
};
use windows::core::PCWSTR;

/// A handle that any thread may use.
struct Event(HANDLE);

// SAFETY: an event belongs to the process, and the system takes calls on it from every thread.
unsafe impl Send for Event {}
// SAFETY: as above.
unsafe impl Sync for Event {}

static WAKER: OnceLock<Option<Event>> = OnceLock::new();

fn waker() -> Option<HANDLE> {
    // SAFETY: an event without a name, that goes back by itself.
    WAKER
        .get_or_init(|| unsafe { CreateEventW(None, false, false, PCWSTR::null()) }.ok().map(Event))
        .as_ref()
        .map(|e| e.0)
}

/// A system window that opens inside Chromium's work, such as the one for printing, passes on this
/// thread's timers. So one lets the engine go on from inside it.
extern "system" fn inside(_: HWND, _: u32, _: usize, _: u32) {
    super::work_inside();
}

pub fn start() {}

/// Only while Chromium works. A timer that's always there would also wake the engine when nothing goes on.
pub fn look_inside(on: bool) {
    thread_local! {
        static TIMER: Cell<usize> = const { Cell::new(0) };
    }
    // A picture's time at 60 a second, so the other tabs still move. Windows goes down to 10.
    // SAFETY: a timer of this thread, without a window. Only the one that was made here is ended.
    unsafe {
        let last = TIMER.replace(if on { SetTimer(None, 0, 16, Some(inside)) } else { 0 });
        if last != 0 {
            let _ = KillTimer(None, last);
        }
    }
}

pub fn wake() {
    // SAFETY: the event is never closed.
    if let Some(event) = waker() {
        let _ = unsafe { SetEvent(event) };
    }
}

thread_local! {
    /// Whether the system's clock was asked to be exact. Otherwise a sleep takes up to 16 ms longer
    /// than it should, which a page that moves shows.
    static EXACT: Cell<bool> = const { Cell::new(false) };
}

pub fn wait(most: Duration) {
    let exact = most <= super::BUSY_SLEEP;
    if exact != EXACT.replace(exact) {
        // SAFETY: each beginning gets its end with the same number.
        unsafe { if exact { timeBeginPeriod(1) } else { timeEndPeriod(1) } };
    }
    let events: Vec<HANDLE> = waker().into_iter().collect();
    // SAFETY: the event lives as long as the engine, and `message` is written before it's read.
    unsafe {
        MsgWaitForMultipleObjectsEx(Some(&events), most.as_millis() as u32, QS_ALLINPUT, MWMO_INPUTAVAILABLE);
        let mut message = MSG::default();
        // Not all at once, or a flood would keep the pages waiting. The rest comes with the next turn.
        for _ in 0..64 {
            if !PeekMessageW(&mut message, None, 0, 0, PM_REMOVE).as_bool() {
                break;
            }
            let _ = TranslateMessage(&message);
            DispatchMessageW(&message);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Instant;

    #[test]
    fn only_chromiums_work_has_a_timer() {
        let longest = |times: usize| {
            let sleep = || {
                let start = Instant::now();
                wait(Duration::from_millis(400));
                start.elapsed()
            };
            (0..times).map(|_| sleep()).max().unwrap()
        };
        look_inside(true);
        // Again from inside a window that's open.
        look_inside(true);
        assert!(longest(3) < Duration::from_millis(300));
        look_inside(false);
        // The first may still end with what the timer left.
        assert!(longest(2) > Duration::from_millis(300));
        assert!(longest(1) > Duration::from_millis(300));
    }
}
