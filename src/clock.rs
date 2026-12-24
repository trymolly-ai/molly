//! Wall-clock time for Molly's timers: now, this Mac's time zone, the tick that resumes
//! chats once a usage limit resets (`limits.rs`), and the agent watchdog's wake-ups.

use std::time::Duration;

use rune::{Tx, WakeKey};

use crate::state::Molly;

/// The clock is read at least this often (sleep and clock changes).
const MAX_WAIT: i64 = 60;
const WAKE: WakeKey = WakeKey::new(0x5c4e_d01e);
const WATCH: WakeKey = WakeKey::new(0x5c4e_d01f);
const ELAPSED: WakeKey = WakeKey::new(0x5c4e_d021);
const TIMES: WakeKey = WakeKey::new(0x5c4e_d023);

/// Seconds since the Unix epoch.
pub fn now() -> i64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_secs() as i64)
}

/// A wall-clock reading. `day` may run past the month's end; `Zone::time` normalizes it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Civil {
    pub year: i32,
    pub month: u32,
    pub day: i32,
    pub hour: u32,
    pub minute: u32,
    pub second: u32,
    /// 0 is Sunday.
    pub weekday: u32,
}

/// Converts between instants and wall-clock time.
pub trait Zone {
    fn civil(&self, t: i64) -> Civil;
    /// The instant a wall-clock time names (`weekday` is ignored).
    fn time(&self, c: Civil) -> i64;
}

/// This Mac's time zone.
pub struct Local;

// Windows' C runtime keeps the local-time calls libc doesn't expose.
#[cfg(windows)]
unsafe extern "C" {
    fn localtime(time: *const libc::time_t) -> *mut libc::tm;
    fn mktime(tm: *mut libc::tm) -> libc::time_t;
}

impl Zone for Local {
    fn civil(&self, t: i64) -> Civil {
        let mut tm: libc::tm = unsafe { std::mem::zeroed() };
        let tt = t as libc::time_t;
        #[cfg(unix)]
        // SAFETY: `localtime_r` writes only into `tm`, which outlives the call.
        unsafe {
            libc::localtime_r(&tt, &mut tm);
        }
        #[cfg(windows)]
        // SAFETY: the C runtime's own buffer is copied out at once.
        unsafe {
            let p = localtime(&tt);
            if !p.is_null() {
                tm = *p;
            }
        }
        Civil {
            year: tm.tm_year + 1900,
            month: (tm.tm_mon + 1) as u32,
            day: tm.tm_mday,
            hour: tm.tm_hour as u32,
            minute: tm.tm_min as u32,
            second: tm.tm_sec as u32,
            weekday: tm.tm_wday as u32,
        }
    }

    fn time(&self, c: Civil) -> i64 {
        let mut tm: libc::tm = unsafe { std::mem::zeroed() };
        tm.tm_year = c.year - 1900;
        tm.tm_mon = c.month as i32 - 1;
        tm.tm_mday = c.day;
        tm.tm_hour = c.hour as i32;
        tm.tm_min = c.minute as i32;
        tm.tm_sec = c.second as i32;
        tm.tm_isdst = -1;
        #[cfg(unix)]
        // SAFETY: `mktime` reads and normalizes only `tm`, a local value.
        unsafe {
            libc::mktime(&mut tm) as i64
        }
        #[cfg(windows)]
        // SAFETY: `mktime` reads and normalizes only `tm`, a local value.
        unsafe {
            mktime(&mut tm) as i64
        }
    }
}

/// Called from `poll`: resumes chats whose usage limit reset, and wakes for the next. Never
/// runs in tests or headless renders.
pub fn tick(s: &mut Molly, tx: &mut Tx) -> bool {
    if cfg!(test) || rune::is_headless() {
        return false;
    }
    let now = now();
    let ran = s.reconnect_due(now, s.just_woke(now))
        | s.resume_tick(now, &Local)
        | s.wake_due(now)
        | s.watch_links(now)
        | s.watch_pr(now)
        | s.watch_prs(now)
        | s.workflow_tick(now);
    // A workflow waiting for its chat goes on with the event that frees it; this is a fallback.
    let waiting = s.workflow_waits(now).then(|| s.next_workflow_look(now));
    let next = [
        s.next_reconnect(),
        s.next_resume_due(),
        s.next_wake(),
        s.next_links_wake(now),
        s.next_pr_wake(now),
        s.next_prs_wake(now),
        s.next_workflow(now),
        waiting,
    ]
    .into_iter()
    .flatten()
    .min();
    match next {
        Some(next) => tx.wake_after_key(WAKE, Duration::from_secs((next - now).clamp(1, MAX_WAIT) as u64)),
        None => tx.cancel_wake(WAKE),
    }
    let (redraw, wake) = s.elapsed_tick(now);
    if wake {
        tx.wake_after_key(ELAPSED, Duration::from_secs(1));
    } else if s.elapsed_at.is_none() {
        tx.cancel_wake(ELAPSED);
    }
    let changed = s.times_tick(now);
    match s.times_change {
        Some(next) => tx.wake_after_key(TIMES, Duration::from_secs((next - now).clamp(1, MAX_WAIT) as u64)),
        None => tx.cancel_wake(TIMES),
    }
    ran || redraw || changed
}

impl Molly {
    /// Whether a time on a chat's row, like "5m" or "in 57m", says something else by now. Rows
    /// that aren't in sight wait until they are.
    fn times_tick(&mut self, now: i64) -> bool {
        let (list, board) = (self.sidebar_visible(), self.board_showing());
        let changed = (list || board) && self.times_change.is_some_and(|at| now >= at);
        self.times_change = self
            .threads
            .iter()
            .filter(|t| !t.archived && (board || list && self.chat_rows_seen.contains(&t.id)))
            .filter_map(|t| crate::sidebar::time_changes(t, now))
            .min();
        changed
    }

    fn elapsed_tick(&mut self, now: i64) -> (bool, bool) {
        use crate::thread::ThreadStatus;

        let visible = self.threads.iter().any(|t| {
            t.turn_since.is_some()
                && t.status == ThreadStatus::Working
                && (self.sidebar_visible() || self.board_showing())
        });
        let second = visible.then_some(now);
        let wake = visible && self.elapsed_at != second;
        let redraw = wake && self.elapsed_at.is_some();
        self.elapsed_at = second;
        (redraw, wake)
    }
}

/// Called from `poll`: ends agent turns that ignored Stop or went quiet, and agents idle too
/// long (`Molly::watch_agents`), and wakes for the next deadline while any agent runs.
pub fn watch_agents(s: &mut Molly, tx: &mut Tx) -> bool {
    let (ended, next) = s.watch_agents(std::time::Instant::now());
    match next {
        Some(next) => {
            tx.wake_after_key(WATCH, next.clamp(Duration::from_millis(50), Duration::from_secs(MAX_WAIT as u64)))
        }
        None => tx.cancel_wake(WATCH),
    }
    ended
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_visible_turn_timer_redraws_on_the_next_second_and_disarms_when_hidden() {
        let mut s = Molly::default();
        let mut chat = crate::thread::Thread::new(1, "Working chat".into(), None);
        chat.status = crate::thread::ThreadStatus::Working;
        chat.turn_since = Some(100);
        s.threads.push(chat);
        assert_eq!(s.elapsed_tick(100), (false, true));
        assert_eq!(s.elapsed_tick(100), (false, false));
        assert_eq!(s.elapsed_tick(101), (true, true));
        s.sidebar = s.sidebar.collapsed();
        assert_eq!(s.elapsed_tick(102), (false, false));
    }

    #[test]
    fn a_time_is_known_to_change_exactly_when_it_does() {
        use crate::{
            chat_org::{wakes_in, wakes_in_changes},
            pull_requests::{ago, ago_changes},
        };
        let check = |says: &dyn Fn(i64) -> String, next: &dyn Fn(i64) -> Option<i64>, from: i64, to: i64| {
            let mut now = from;
            while let Some(at) = next(now).filter(|at| *at < to) {
                assert!(at > now);
                assert_eq!(says(at - 1), says(now));
                assert_ne!(says(at), says(now), "at {at}");
                now = at;
            }
            now
        };
        let start = 1_790_000_000;
        assert_eq!(check(&|now| ago(start, now), &|now| ago_changes(start, now), start, i64::MAX), start + 604_800);
        let last =
            check(&|now| wakes_in(start, now), &|now| wakes_in_changes(start, now), start - 3 * 86_400 - 17, i64::MAX);
        assert_eq!((wakes_in(start, last), wakes_in(start, start)), ("in 1m".into(), "in 1m".into()));
    }

    #[test]
    fn the_times_beside_the_chats_go_on_while_nobody_touches_molly() {
        let mut s = Molly::default();
        for id in 1..=3 {
            let mut t = crate::thread::Thread::new(id, "Chat".into(), None);
            t.updated_at = 1_000 + id as u64;
            s.threads.push(t);
        }
        // The third is scrolled out of sight.
        s.chat_rows_seen.extend([1, 2]);
        assert!(!s.times_tick(1_010));
        assert_eq!(s.times_change, Some(1_061));
        assert!(!s.times_tick(1_060), "nothing says anything else yet");
        assert!(s.times_tick(1_061));
        assert_eq!(s.times_change, Some(1_062), "then the second chat's");
        s.threads[0].resume_at = Some(1_062 + 57 * 60);
        assert!(s.times_tick(1_062));
        assert_eq!(s.times_change, Some(1_063), "a wait for a usage limit counts down");
        s.sidebar = s.sidebar.collapsed();
        assert!(!s.times_tick(1_063) && s.times_change.is_none(), "with no list there's nothing to wake for");
    }
}
