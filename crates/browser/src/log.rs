//! A record of each run of the engine: when it started, what it wrote to its standard error, and how it
//! ended. It's for whoever looks into a failure: a person who sends it, or an agent.
//!
//! How a run began says what the engine found: the graphics card, the profile, the sandbox. How it ended
//! says what went wrong. What's between is seldom of use, and can be any amount. So the start and the
//! end are kept, and the middle goes. Molly starts a failed engine again by itself, or the person does
//! before they tell anyone, so the run before is kept as well.
//!
//! The engine gets a pipe and not the file, so nothing in it can fill the disk.

use std::collections::VecDeque;
use std::fs::{File, OpenOptions};
use std::io::Write;
use std::path::Path;

/// Beside Chromium's own `debug.log`, so the names say whose these are.
pub(crate) const THIS_RUN: &str = "molly-engine.log";
const RUN_BEFORE: &str = "molly-engine-before.log";

/// How much of a run's start is kept, and as much of its end. In 200 runs the engine wrote 5 KB as a
/// rule and never more than 22, so most are whole. Two runs of this size still go in a mail.
const PART: usize = 64 * 1024;

/// The most that goes with a failure, in characters: a few lines, to be read at a glance.
const LONGEST_REASON: usize = 500;

#[derive(Default)]
pub(crate) struct Log {
    file: Option<File>,
    /// The start, which is in the file too.
    start: Vec<u8>,
    /// The last that came after that, and how much was left out before it.
    end: VecDeque<u8>,
    left_out: usize,
}

impl Log {
    /// Begins a new file and keeps the one before. Without a file, only the end is remembered.
    pub fn begin(profile: &Path) -> Log {
        let path = profile.join(THIS_RUN);
        let _ = std::fs::rename(&path, profile.join(RUN_BEFORE));
        Log { file: open(&path).ok(), ..Log::default() }
    }

    /// Takes in what the engine wrote.
    pub fn take(&mut self, said: &[u8]) {
        let (start, rest) = said.split_at(said.len().min(PART - self.start.len()));
        self.start.extend_from_slice(start);
        self.write(start);
        self.end.extend(rest);
        let over = self.end.len().saturating_sub(PART);
        self.end.drain(..over);
        self.left_out += over;
    }

    /// A line of Molly's own, before the engine has written anything.
    pub fn note(&mut self, line: &str) {
        self.write(format!("molly: {line}\n").as_bytes());
    }

    /// The run is over. Its end goes into the file, with a line of Molly's own.
    pub fn finish(&mut self, line: &str) {
        if self.left_out > 0 {
            self.note(&format!("{} bytes are left out here", self.left_out));
        }
        let end = std::mem::take(&mut self.end);
        self.write(&Vec::from(end));
        self.note(line);
    }

    fn write(&mut self, bytes: &[u8]) {
        if let Some(file) = &mut self.file {
            let _ = file.write_all(bytes);
        }
    }

    /// The last the engine wrote, for a failure's own words. The same complaint is often there many times
    /// and would push the reason out, so each is there once.
    pub fn last(&self) -> String {
        let said: Vec<u8> = self.start.iter().chain(&self.end).copied().collect();
        let said = String::from_utf8_lossy(&said);
        let mut lines: Vec<&str> = Vec::new();
        let mut room = LONGEST_REASON;
        for line in said.lines().rev().map(|line| words(line.trim())).filter(|line| !line.is_empty()) {
            if lines.contains(&line) {
                continue;
            }
            let long = line.chars().count() + if lines.is_empty() { 0 } else { BETWEEN.len() };
            if long > room {
                // One that's too long by itself still says more than nothing.
                if lines.is_empty() {
                    lines.push(line.char_indices().nth(room).map_or(line, |(at, _)| &line[..at]));
                }
                break;
            }
            room -= long;
            lines.push(line);
        }
        lines.reverse();
        lines.join(BETWEEN)
    }
}

const BETWEEN: &str = " / ";

/// A line without what Chromium puts before each: the process, the thread and the time, as in
/// `[12:34:1225/183723.792223:ERROR:ui/gl/gl_display.cc:613] eglInitialize failed`.
fn words(line: &str) -> &str {
    let Some(head) = line.strip_prefix('[') else { return line };
    let level = ["FATAL:", "ERROR:", "WARNING:"].iter().find_map(|level| Some(head.find(level)? + level.len()));
    match level {
        Some(at) if head[..at].bytes().all(|b| b.is_ascii_digit() || b.is_ascii_uppercase() || b"/.:".contains(&b)) => {
            &head[at..]
        }
        _ => line,
    }
}

/// Never through a link, which could make Molly write over another file.
fn open(path: &Path) -> std::io::Result<File> {
    let mut how = OpenOptions::new();
    how.write(true).create(true).truncate(true);
    #[cfg(unix)]
    std::os::unix::fs::OpenOptionsExt::custom_flags(
        std::os::unix::fs::OpenOptionsExt::mode(&mut how, 0o600),
        libc::O_NOFOLLOW,
    );
    #[cfg(windows)]
    std::os::windows::fs::OpenOptionsExt::custom_flags(
        &mut how,
        windows_sys::Win32::Storage::FileSystem::FILE_FLAG_OPEN_REPARSE_POINT,
    );
    how.open(path)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn folder(named: &str) -> std::path::PathBuf {
        let folder = std::env::temp_dir().join(format!("molly-engine-log-{named}-{}", std::process::id()));
        std::fs::create_dir_all(&folder).unwrap();
        folder
    }

    #[test]
    fn a_long_run_keeps_its_start_and_its_end() {
        let folder = folder("long");
        let mut log = Log::begin(&folder);
        log.note("started");
        log.take(b"the start\n");
        for _ in 0..200 {
            log.take(&[b'x'; 5000]);
        }
        log.take(b"\nthe end\n");
        log.finish("stopped");
        let text = std::fs::read_to_string(folder.join(THIS_RUN)).unwrap();
        assert!(text.starts_with("molly: started\nthe start\nxxx") && text.ends_with("xxx\nthe end\nmolly: stopped\n"));
        assert!(text.contains(&format!("{} bytes are left out here", 10 + 1_000_000 + 9 - 2 * PART)));
        assert!(text.len() < 2 * PART + 200);
        std::fs::remove_dir_all(folder).unwrap();
    }

    #[test]
    fn a_short_run_is_whole_and_the_run_before_is_kept() {
        let folder = folder("short");
        for run in ["one", "two", "three"] {
            let mut log = Log::begin(&folder);
            log.take(run.as_bytes());
            log.take(b"\n");
            log.finish("left");
        }
        let read = |name| std::fs::read_to_string(folder.join(name)).unwrap();
        assert_eq!([read(THIS_RUN), read(RUN_BEFORE)], ["three\nmolly: left\n", "two\nmolly: left\n"]);
        assert_eq!(std::fs::read_dir(&folder).unwrap().count(), 2, "nothing else is left lying there");
        std::fs::remove_dir_all(folder).unwrap();
    }

    #[test]
    fn a_failure_goes_with_the_last_that_was_said() {
        let last = |said: &str| {
            let mut log = Log::default();
            log.take(said.as_bytes());
            log.last()
        };
        assert_eq!(last("first\n\nsecond\r\nthird"), "first / second / third");
        // The same again and again doesn't hide what was said once.
        let complaint = "[45:67:1225/183723.7922:ERROR:dbus/bus.cc:405] No bus.\n";
        let said = format!("the engine couldn't start: no room\n{}", complaint.repeat(50));
        assert_eq!(last(&said), "the engine couldn't start: no room / dbus/bus.cc:405] No bus.");
        assert_eq!(words("[a page's own ERROR: words]"), "[a page's own ERROR: words]");
        let long = "ö".repeat(900);
        assert_eq!(last(&long).chars().count(), LONGEST_REASON);
        assert_eq!(last(&format!("{long}\nshort")), "short");
        assert_eq!(last(""), "");
        // What was said after the start was full counts first.
        assert_eq!(last(&format!("{}\nthe reason\n", "x".repeat(2 * PART))), "the reason");
    }

    #[cfg(unix)]
    #[test]
    fn nothing_is_written_through_a_link() {
        let folder = std::env::temp_dir().join(format!("molly-engine-log-link-{}", std::process::id()));
        std::fs::create_dir_all(&folder).unwrap();
        std::fs::write(folder.join("mine"), "kept").unwrap();
        std::os::unix::fs::symlink(folder.join("mine"), folder.join("log")).unwrap();
        assert!(open(&folder.join("log")).is_err());
        assert_eq!(std::fs::read_to_string(folder.join("mine")).unwrap(), "kept");
        std::fs::remove_dir_all(folder).unwrap();
    }
}
