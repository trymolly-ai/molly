//! Crash logs: a panic on the UI thread (which ends Molly) writes its message and backtrace to
//! `<data>/logs/crash-<n>.log`, keeping the last five, and leaves a mark so the next launch says
//! Molly quit unexpectedly. Nothing from chats goes in: text a panic quotes is left out.

use std::fs;
use std::io;
use std::path::{Path, PathBuf};

const KEEP: usize = 5;
/// Left by a crash, taken by the next launch.
const PENDING: &str = "crash-pending";

/// Where crash logs go: `<data>/logs`.
pub fn logs_dir() -> Option<PathBuf> {
    rune::dirs::AppDirs::new(crate::store::APP_ID).map(|d| d.data().join("logs"))
}

/// Records UI-thread panics from now on (not in tests or headless runs).
pub fn install() {
    if cfg!(test) || rune::is_headless() {
        return;
    }
    let Some(dir) = logs_dir() else { return };
    let default = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |info| {
        if std::thread::current().name() == Some("main") {
            let message = info
                .payload()
                .downcast_ref::<&str>()
                .map(|s| (*s).to_owned())
                .or_else(|| info.payload().downcast_ref::<String>().cloned())
                .unwrap_or_default();
            let place = info.location().map(|l| format!("{}:{}", l.file(), l.line())).unwrap_or_default();
            if display_left(&place, &message) {
                return default(info);
            }
            let report = format!(
                "Molly {}\n{}\n\n{}\n\n{}\n",
                env!("CARGO_PKG_VERSION"),
                place,
                redact(&message),
                std::backtrace::Backtrace::force_capture()
            );
            let _ = write_log(&dir, &report);
        }
        default(info);
    }));
}

/// Whether this panic is only the X server going away under the window, as it does when someone logs
/// out: that ends every app, and Molly has nothing to be sorry for next time.
fn display_left(place: &str, message: &str) -> bool {
    place.contains("/linux/x11/") && message.contains("IoError(")
}

/// Whether the last run crashed; asking clears it.
pub fn take_pending() -> bool {
    if cfg!(test) || rune::is_headless() {
        return false;
    }
    logs_dir().is_some_and(|dir| fs::remove_file(dir.join(PENDING)).is_ok())
}

impl crate::state::Molly {
    /// Shows the logs folder in the file manager (Settings › General › Logs).
    pub fn show_logs(&mut self, tx: &mut rune::Tx) {
        let Some(dir) = logs_dir() else {
            self.notify("Couldn't find Molly's data folder.");
            return;
        };
        // An empty folder before the first crash, so there's something to show.
        if !cfg!(test) {
            let _ = fs::create_dir_all(&dir);
        }
        let _ = tx.reveal_path(&dir);
    }
}

/// The newest crash log in `dir`, if any.
pub fn newest_log(dir: &Path) -> Option<PathBuf> {
    numbered(dir).pop().map(|(_, path)| path)
}

/// A panic message with anything it quotes (between backticks, or in quotes) left out, and
/// at most 500 characters, so a string from a chat never reaches the log.
fn redact(message: &str) -> String {
    let mut out = String::new();
    let mut open: Option<char> = None;
    for ch in message.chars() {
        match open {
            Some(q) if ch == q => {
                out.push(ch);
                open = None;
            }
            Some(_) => {}
            None => {
                out.push(ch);
                if ch == '`' || ch == '"' {
                    out.push('…');
                    open = Some(ch);
                }
            }
        }
    }
    out.chars().take(500).collect()
}

/// Writes `report` as the next numbered log, drops all but the newest five, and marks the
/// crash for the next launch.
fn write_log(dir: &Path, report: &str) -> io::Result<PathBuf> {
    fs::create_dir_all(dir)?;
    let mut logs = numbered(dir);
    let next = logs.last().map_or(1, |(n, _)| n + 1);
    let path = dir.join(format!("crash-{next}.log"));
    fs::write(&path, report)?;
    logs.push((next, path.clone()));
    let extra = logs.len().saturating_sub(KEEP);
    for (_, old) in logs.drain(..extra) {
        let _ = fs::remove_file(old);
    }
    fs::write(dir.join(PENDING), b"")?;
    Ok(path)
}

/// The crash logs in `dir`, oldest first.
fn numbered(dir: &Path) -> Vec<(u64, PathBuf)> {
    let mut logs: Vec<(u64, PathBuf)> = fs::read_dir(dir)
        .into_iter()
        .flatten()
        .flatten()
        .filter_map(|e| {
            let name = e.file_name();
            let n = name.to_str()?.strip_prefix("crash-")?.strip_suffix(".log")?.parse().ok()?;
            Some((n, e.path()))
        })
        .collect();
    logs.sort();
    logs
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn keeps_the_last_five_logs_and_marks_the_crash() {
        let dir = std::env::temp_dir().join(format!("molly-crash-test-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        for i in 1..=7 {
            let path = write_log(&dir, &format!("report {i}")).unwrap();
            assert_eq!(path.file_name().unwrap().to_str().unwrap(), format!("crash-{i}.log"));
        }
        let kept: Vec<u64> = numbered(&dir).into_iter().map(|(n, _)| n).collect();
        assert_eq!(kept, vec![3, 4, 5, 6, 7]);
        assert_eq!(newest_log(&dir), Some(dir.join("crash-7.log")));
        assert_eq!(fs::read_to_string(dir.join("crash-7.log")).unwrap(), "report 7");
        assert!(dir.join(PENDING).exists());
        fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn logging_out_is_no_crash() {
        let x11 = "/winit/src/platform_impl/linux/x11/mod.rs:1002";
        let left =
            "Failed to update device event filter: Connection(IoError(Custom { kind: Other, error: UnknownError }))";
        assert!(display_left(x11, left));
        assert!(!display_left(x11, "Failed to query XRandR extension"));
        assert!(!display_left("src/store.rs:12", left));
    }

    #[test]
    fn leaves_quoted_text_out() {
        let m = "byte index 3 is not a char boundary; it is inside 'é' (bytes 2..4) of `my secret chat`";
        assert_eq!(redact(m), "byte index 3 is not a char boundary; it is inside 'é' (bytes 2..4) of `…`");
        assert_eq!(
            redact(r#"called `Result::unwrap()` on an `Err` value: Parse("hello there")"#),
            r#"called `…` on an `…` value: Parse("…")"#
        );
        assert_eq!(redact(&"x".repeat(900)).chars().count(), 500);
    }
}
